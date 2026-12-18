//! Vulkan Video (`VK_KHR_video_decode_h264`) stateless H.264 decoder backend.
//!
//! Bridges `cros_codecs_stateless::decoder::stateless::h264` (`StatelessDecoder<H264, _>`)
//! into [`super::session::VideoSession`], supporting:
//! - Baseline, Main, constrained Extended, High, High 10, High 4:2:2, and High 4:4:4 Predictive.
//! - Progressive, MBAFF frame-coded interlaced, and PAFF complementary field pairs.
//! - Dual parameter-set transport: `VK_KHR_video_maintenance2` inline SPS/PPS (preferred)
//!   and `VkVideoSessionParametersKHR` create/update/recreate fallback.
//! - Both COINCIDE (`DpbSlot`) and DISTINCT (`AuxDst`) decode topologies via [`VideoSession`].
//! - Graceful `DecodeStatus::Unsupported` signaling on profiles, formats, or extents outside
//!   hardware capabilities so callers fall back cleanly.

use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::ptr::{NonNull, null};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use cros_codecs_stateless::codec::h264::dpb::{Dpb, DpbEntry};
use cros_codecs_stateless::codec::h264::parser::{HrdParams, Level, Pps, Slice, SliceHeader, SliceType, Sps};
use cros_codecs_stateless::codec::h264::picture::{Field, IsIdr, PictureData, Reference};
use cros_codecs_stateless::decoder::stateless::h264::{H264, StatelessH264DecoderBackend};
use cros_codecs_stateless::decoder::stateless::{
    DecodeError, NewPictureError, NewPictureResult, StatelessBackendError, StatelessBackendResult,
    StatelessDecoder, StatelessDecoderBackend, StatelessDecoderBackendPicture, StatelessVideoDecoder,
};
use cros_codecs_stateless::decoder::{DecodedHandle, DecoderEvent, StreamInfo};
use cros_codecs_stateless::{BlockingMode, DecodedFormat, Resolution};

use super::device::VkContext;
use super::session::{
    CodecProfile, DecodeRefSlot, DecodeSubmit, DisplayTarget, SessionCaps, VideoProfileSpec, VideoSession,
    align_up, query_video_caps,
};
use super::shader::{ChromaSiting, ColorMatrix};
use super::{CodecPipeline, DecodeStatus, ReadyPicture};
use crate::video::vk_sys as vk;

/// Annex-B 3-byte start code prepended to each slice NALU (`cros_codecs_stateless` strips start codes).
const ANNEXB_START_CODE: [u8; 3] = [0x00, 0x00, 0x01];

/// Spec maximum H.264 SPS IDs (`0..=31`) and PPS IDs (`0..=255`) for `VkVideoSessionParametersKHR`.
const MAX_H264_SPS_SLOTS: u32 = 32;
const MAX_H264_PPS_SLOTS: u32 = 256;

/// Lock-free atomic bitmask allocator for DPB slots (`0..dpb_slot_count`, max 64).
///
/// Using an atomic pool guarantees that `H264Handle::drop` (invoked from inside
/// `StatelessDecoder` on DPB eviction) never aliases `&mut H264Shared`.
struct SlotPool {
    used_mask: AtomicU64,
    slot_count: u32,
}

impl SlotPool {
    fn new(slot_count: u32) -> Self {
        Self { used_mask: AtomicU64::new(0), slot_count: slot_count.min(64) }
    }

    fn alloc(self: &Arc<Self>) -> Option<Arc<SlotLease>> {
        loop {
            let cur = self.used_mask.load(Ordering::Acquire);
            let mut free_slot = None;
            for s in 0..self.slot_count {
                if (cur & (1u64 << s)) == 0 {
                    free_slot = Some(s);
                    break;
                }
            }
            let slot = free_slot?;
            let next = cur | (1u64 << slot);
            if self.used_mask.compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                return Some(Arc::new(SlotLease { slot, pool: Arc::clone(self) }));
            }
        }
    }

    fn release(&self, slot: u32) {
        if slot < self.slot_count {
            self.used_mask.fetch_and(!(1u64 << slot), Ordering::AcqRel);
        }
    }

    #[cfg(test)]
    fn used_mask(&self) -> u64 {
        self.used_mask.load(Ordering::Acquire)
    }
}

struct SlotLease {
    slot: u32,
    pool: Arc<SlotPool>,
}

impl Drop for SlotLease {
    fn drop(&mut self) {
        self.pool.release(self.slot);
    }
}

/// Lock-free tracker for `AuxDst` indices freed by dropped handles (e.g. unpaired fields,
/// flushed pictures, or post-display teardown) so `VideoSession::free_aux_dst` never leaks.
struct AuxFreeTracker {
    freed_mask: AtomicU64,
}

impl AuxFreeTracker {
    fn new() -> Self {
        Self { freed_mask: AtomicU64::new(0) }
    }

    fn mark_freed(&self, aux: u32) {
        if aux < 64 {
            self.freed_mask.fetch_or(1u64 << aux, Ordering::Release);
        }
    }

    fn drain_into(&self, session: &mut VideoSession) {
        let mut mask = self.freed_mask.swap(0, Ordering::AcqRel);
        while mask != 0 {
            let idx = mask.trailing_zeros();
            session.free_aux_dst(idx);
            mask &= mask - 1;
        }
    }
}

const NO_AUX_DST: u32 = u32::MAX;

struct AuxLease {
    aux: AtomicU32,
    tracker: Arc<AuxFreeTracker>,
}

impl AuxLease {
    fn new(aux: u32, tracker: Arc<AuxFreeTracker>) -> Self {
        Self { aux: AtomicU32::new(aux), tracker }
    }

    #[inline]
    fn get(&self) -> u32 {
        self.aux.load(Ordering::Acquire)
    }

    /// Release the `AuxDst` slot back to `session` immediately, disarming `Drop` so a handle
    /// still kept in the DPB as a reference cannot double-free a reallocated `AuxDst` later.
    fn release_now(&self, session: &mut VideoSession) {
        let idx = self.aux.swap(NO_AUX_DST, Ordering::AcqRel);
        if idx != NO_AUX_DST {
            session.free_aux_dst(idx);
        }
    }

    #[cfg(test)]
    fn take_for_test(&self) -> u32 {
        self.aux.swap(NO_AUX_DST, Ordering::AcqRel)
    }
}

impl Drop for AuxLease {
    fn drop(&mut self) {
        let idx = self.aux.swap(NO_AUX_DST, Ordering::AcqRel);
        if idx != NO_AUX_DST {
            self.tracker.mark_freed(idx);
        }
    }
}

/// How the picture occupying a DPB slot was coded (distinct from `cros_codecs_stateless` MBAFF frame splitting).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CodedKind {
    Frame,
    TopField,
    BottomField,
    FieldPair,
}

/// Color and crop metadata extracted from the active SPS at decode time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ColorMeta {
    crop_x: u32,
    crop_y: u32,
    crop_w: u32,
    crop_h: u32,
    sub_x: u32,
    sub_y: u32,
    bit_depth: u8,
    full_range: bool,
    matrix: ColorMatrix,
    siting: ChromaSiting,
}

/// Shared picture metadata carried by [`H264Handle`] through `cros_codecs_stateless`'s DPB and ready queue.
struct H264HandleInner {
    slot_lease: Arc<SlotLease>,
    aux_lease: Option<Arc<AuxLease>>,
    target: DisplayTarget,
    timestamp: u64,
    coded_res: Resolution,
    display_res: Resolution,
    coded_kind: CodedKind,
    color: ColorMeta,
    dummy_frame: Arc<()>,
}

#[derive(Clone)]
struct H264Handle {
    inner: Arc<H264HandleInner>,
}

impl H264Handle {
    #[inline]
    fn dpb_slot(&self) -> u32 {
        self.inner.slot_lease.slot
    }

    #[inline]
    fn coded_kind(&self) -> CodedKind {
        self.inner.coded_kind
    }

    fn to_ready_picture(&self) -> ReadyPicture {
        let c = self.inner.color;
        ReadyPicture {
            target: self.inner.target,
            pts_us: self.inner.timestamp as i64,
            crop_x: c.crop_x,
            crop_y: c.crop_y,
            crop_w: c.crop_w,
            crop_h: c.crop_h,
            sub_x: c.sub_x,
            sub_y: c.sub_y,
            bit_depth: c.bit_depth,
            full_range: c.full_range,
            matrix: c.matrix,
            siting: c.siting,
        }
    }
}

impl DecodedHandle for H264Handle {
    type Frame = ();

    fn video_frame(&self) -> Arc<Self::Frame> {
        Arc::clone(&self.inner.dummy_frame)
    }

    fn timestamp(&self) -> u64 {
        self.inner.timestamp
    }

    fn coded_resolution(&self) -> Resolution {
        self.inner.coded_res
    }

    fn display_resolution(&self) -> Resolution {
        self.inner.display_res
    }

    fn is_ready(&self) -> bool {
        true
    }

    fn sync(&self) -> Result<(), String> {
        // `VideoSession::decode_picture` waits on the decode fence synchronously before returning.
        Ok(())
    }
}

/// Value-owned H.264 SPS payload with no self-referential raw pointers.
///
/// Implements `PartialEq` so `SessionParamsState` detects unchanged, added, and modified
/// SPS IDs cleanly without leaking stale pointers.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SpsPayload {
    flags: vk::StdVideoH264SpsFlags,
    profile_idc: vk::StdVideoH264ProfileIdc,
    level_idc: vk::StdVideoH264LevelIdc,
    chroma_format_idc: vk::StdVideoH264ChromaFormatIdc,
    seq_parameter_set_id: u8,
    bit_depth_luma_minus8: u8,
    bit_depth_chroma_minus8: u8,
    log2_max_frame_num_minus4: u8,
    pic_order_cnt_type: vk::StdVideoH264PocType,
    offset_for_non_ref_pic: i32,
    offset_for_top_to_bottom_field: i32,
    log2_max_pic_order_cnt_lsb_minus4: u8,
    num_ref_frames_in_pic_order_cnt_cycle: u8,
    max_num_ref_frames: u8,
    pic_width_in_mbs_minus1: u32,
    pic_height_in_map_units_minus1: u32,
    frame_crop_left_offset: u32,
    frame_crop_right_offset: u32,
    frame_crop_top_offset: u32,
    frame_crop_bottom_offset: u32,
    offset_for_ref_frame: Vec<i32>,
    scaling_lists: Option<ScalingListsPayload>,
    vui: Option<VuiPayload>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ScalingListsPayload {
    present_mask: u16,
    use_default_mask: u16,
    list_4x4: [[u8; vk::STD_VIDEO_H264_SCALING_LIST_4X4_NUM_ELEMENTS];
        vk::STD_VIDEO_H264_SCALING_LIST_4X4_NUM_LISTS],
    list_8x8: [[u8; vk::STD_VIDEO_H264_SCALING_LIST_8X8_NUM_ELEMENTS];
        vk::STD_VIDEO_H264_SCALING_LIST_8X8_NUM_LISTS],
}

impl ScalingListsPayload {
    fn to_std(&self) -> vk::StdVideoH264ScalingLists {
        vk::StdVideoH264ScalingLists {
            scaling_list_present_mask: self.present_mask,
            use_default_scaling_matrix_mask: self.use_default_mask,
            ScalingList4x4: self.list_4x4,
            ScalingList8x8: self.list_8x8,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct HrdPayload {
    cpb_cnt_minus1: u8,
    bit_rate_scale: u8,
    cpb_size_scale: u8,
    bit_rate_value_minus1: [u32; vk::STD_VIDEO_H264_CPB_CNT_LIST_SIZE],
    cpb_size_value_minus1: [u32; vk::STD_VIDEO_H264_CPB_CNT_LIST_SIZE],
    cbr_flag: [u8; vk::STD_VIDEO_H264_CPB_CNT_LIST_SIZE],
    initial_cpb_removal_delay_length_minus1: u32,
    cpb_removal_delay_length_minus1: u32,
    dpb_output_delay_length_minus1: u32,
    time_offset_length: u32,
}

impl HrdPayload {
    fn from_hrd(h: &HrdParams) -> Self {
        let mut cbr = [0u8; vk::STD_VIDEO_H264_CPB_CNT_LIST_SIZE];
        for (dst, &src) in cbr.iter_mut().zip(h.cbr_flag.iter()) {
            *dst = u8::from(src);
        }
        Self {
            cpb_cnt_minus1: h.cpb_cnt_minus1,
            bit_rate_scale: h.bit_rate_scale,
            cpb_size_scale: h.cpb_size_scale,
            bit_rate_value_minus1: h.bit_rate_value_minus1,
            cpb_size_value_minus1: h.cpb_size_value_minus1,
            cbr_flag: cbr,
            initial_cpb_removal_delay_length_minus1: u32::from(h.initial_cpb_removal_delay_length_minus1),
            cpb_removal_delay_length_minus1: u32::from(h.cpb_removal_delay_length_minus1),
            dpb_output_delay_length_minus1: u32::from(h.dpb_output_delay_length_minus1),
            time_offset_length: u32::from(h.time_offset_length),
        }
    }

    fn to_std(&self) -> vk::StdVideoH264HrdParameters {
        vk::StdVideoH264HrdParameters {
            cpb_cnt_minus1: self.cpb_cnt_minus1,
            bit_rate_scale: self.bit_rate_scale,
            cpb_size_scale: self.cpb_size_scale,
            reserved1: 0,
            bit_rate_value_minus1: self.bit_rate_value_minus1,
            cpb_size_value_minus1: self.cpb_size_value_minus1,
            cbr_flag: self.cbr_flag,
            initial_cpb_removal_delay_length_minus1: self.initial_cpb_removal_delay_length_minus1,
            cpb_removal_delay_length_minus1: self.cpb_removal_delay_length_minus1,
            dpb_output_delay_length_minus1: self.dpb_output_delay_length_minus1,
            time_offset_length: self.time_offset_length,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct VuiPayload {
    flags: vk::StdVideoH264SpsVuiFlags,
    aspect_ratio_idc: vk::StdVideoH264AspectRatioIdc,
    sar_width: u16,
    sar_height: u16,
    video_format: u8,
    colour_primaries: u8,
    transfer_characteristics: u8,
    matrix_coefficients: u8,
    num_units_in_tick: u32,
    time_scale: u32,
    max_num_reorder_frames: u8,
    max_dec_frame_buffering: u8,
    chroma_sample_loc_type_top_field: u8,
    chroma_sample_loc_type_bottom_field: u8,
    hrd: Option<HrdPayload>,
}

/// Value-owned H.264 PPS payload with no self-referential raw pointers.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PpsPayload {
    flags: vk::StdVideoH264PpsFlags,
    seq_parameter_set_id: u8,
    pic_parameter_set_id: u8,
    num_ref_idx_l0_default_active_minus1: u8,
    num_ref_idx_l1_default_active_minus1: u8,
    weighted_bipred_idc: vk::StdVideoH264WeightedBipredIdc,
    pic_init_qp_minus26: i8,
    pic_init_qs_minus26: i8,
    chroma_qp_index_offset: i8,
    second_chroma_qp_index_offset: i8,
    scaling_lists: Option<ScalingListsPayload>,
}

/// Materialized `StdVideoH264SequenceParameterSet` arena keeping all pointed-to sub-structs
/// alive at stable addresses for the duration of a single Vulkan FFI call.
struct MaterializedSps {
    scaling: Box<Option<vk::StdVideoH264ScalingLists>>,
    hrd: Box<Option<vk::StdVideoH264HrdParameters>>,
    vui: Box<Option<vk::StdVideoH264SequenceParameterSetVui>>,
    offsets: Vec<i32>,
    std_sps: vk::StdVideoH264SequenceParameterSet,
}

impl SpsPayload {
    fn from_sps(sps: &Sps) -> Result<Self, String> {
        let profile_idc = map_profile_idc(sps.profile_idc, sps.constraint_set1_flag)?;
        let level_idc = map_level_idc(sps.level_idc);
        let chroma_format_idc = map_std_chroma_format(sps.chroma_format_idc)?;
        let constraint_set3 =
            sps.constraint_set3_flag || (sps.level_idc == Level::L1B && matches!(sps.profile_idc, 66 | 77));

        let flags = vk::StdVideoH264SpsFlags::default()
            .with_constraint_set0_flag(sps.constraint_set0_flag)
            .with_constraint_set1_flag(sps.constraint_set1_flag)
            .with_constraint_set2_flag(sps.constraint_set2_flag)
            .with_constraint_set3_flag(constraint_set3)
            .with_constraint_set4_flag(sps.constraint_set4_flag)
            .with_constraint_set5_flag(sps.constraint_set5_flag)
            .with_direct_8x8_inference_flag(sps.direct_8x8_inference_flag)
            .with_mb_adaptive_frame_field_flag(sps.mb_adaptive_frame_field_flag)
            .with_frame_mbs_only_flag(sps.frame_mbs_only_flag)
            .with_delta_pic_order_always_zero_flag(sps.delta_pic_order_always_zero_flag)
            .with_separate_colour_plane_flag(sps.separate_colour_plane_flag)
            .with_gaps_in_frame_num_value_allowed_flag(sps.gaps_in_frame_num_value_allowed_flag)
            .with_qpprime_y_zero_transform_bypass_flag(sps.qpprime_y_zero_transform_bypass_flag)
            .with_frame_cropping_flag(sps.frame_cropping_flag)
            .with_seq_scaling_matrix_present_flag(sps.seq_scaling_matrix_present_flag)
            .with_vui_parameters_present_flag(sps.vui_parameters_present_flag);

        // `cros_codecs_stateless` already resolves Table 7-2 fallback rules and stores scaling lists
        // in bitstream zigzag order (matching Vulkan Video directly - do NOT raster-convert).
        let scaling_lists = if sps.seq_scaling_matrix_present_flag {
            let present_mask = if sps.chroma_format_idc == 3 { 0x0FFF } else { 0x00FF };
            Some(ScalingListsPayload {
                present_mask,
                use_default_mask: 0,
                list_4x4: sps.scaling_lists_4x4,
                list_8x8: sps.scaling_lists_8x8,
            })
        } else {
            None
        };

        let vui = if sps.vui_parameters_present_flag {
            let v = &sps.vui_parameters;
            let vui_flags = vk::StdVideoH264SpsVuiFlags::default()
                .with_aspect_ratio_info_present_flag(v.aspect_ratio_info_present_flag)
                .with_overscan_info_present_flag(v.overscan_info_present_flag)
                .with_overscan_appropriate_flag(v.overscan_appropriate_flag)
                .with_video_signal_type_present_flag(v.video_signal_type_present_flag)
                .with_video_full_range_flag(v.video_full_range_flag)
                .with_color_description_present_flag(v.colour_description_present_flag)
                .with_chroma_loc_info_present_flag(v.chroma_loc_info_present_flag)
                .with_timing_info_present_flag(v.timing_info_present_flag)
                .with_fixed_frame_rate_flag(v.fixed_frame_rate_flag)
                .with_bitstream_restriction_flag(v.bitstream_restriction_flag)
                .with_nal_hrd_parameters_present_flag(v.nal_hrd_parameters_present_flag)
                .with_vcl_hrd_parameters_present_flag(v.vcl_hrd_parameters_present_flag);
            let hrd = if v.nal_hrd_parameters_present_flag {
                Some(HrdPayload::from_hrd(&v.nal_hrd_parameters))
            } else if v.vcl_hrd_parameters_present_flag {
                Some(HrdPayload::from_hrd(&v.vcl_hrd_parameters))
            } else {
                None
            };
            Some(VuiPayload {
                flags: vui_flags,
                aspect_ratio_idc: u32::from(v.aspect_ratio_idc),
                sar_width: v.sar_width,
                sar_height: v.sar_height,
                video_format: v.video_format,
                colour_primaries: v.colour_primaries,
                transfer_characteristics: v.transfer_characteristics,
                matrix_coefficients: v.matrix_coefficients,
                num_units_in_tick: v.num_units_in_tick,
                time_scale: v.time_scale,
                max_num_reorder_frames: v.max_num_reorder_frames.min(u32::from(u8::MAX)) as u8,
                max_dec_frame_buffering: v.max_dec_frame_buffering.min(u32::from(u8::MAX)) as u8,
                chroma_sample_loc_type_top_field: v.chroma_sample_loc_type_top_field,
                chroma_sample_loc_type_bottom_field: v.chroma_sample_loc_type_bottom_field,
                hrd,
            })
        } else {
            None
        };

        let cycle_len =
            usize::from(sps.num_ref_frames_in_pic_order_cnt_cycle).min(sps.offset_for_ref_frame.len());
        let offset_for_ref_frame = if sps.pic_order_cnt_type == 1 && cycle_len > 0 {
            sps.offset_for_ref_frame[..cycle_len].to_vec()
        } else {
            Vec::new()
        };

        Ok(Self {
            flags,
            profile_idc,
            level_idc,
            chroma_format_idc,
            seq_parameter_set_id: sps.seq_parameter_set_id,
            bit_depth_luma_minus8: sps.bit_depth_luma_minus8,
            bit_depth_chroma_minus8: sps.bit_depth_chroma_minus8,
            log2_max_frame_num_minus4: sps.log2_max_frame_num_minus4,
            pic_order_cnt_type: u32::from(sps.pic_order_cnt_type),
            offset_for_non_ref_pic: sps.offset_for_non_ref_pic,
            offset_for_top_to_bottom_field: sps.offset_for_top_to_bottom_field,
            log2_max_pic_order_cnt_lsb_minus4: sps.log2_max_pic_order_cnt_lsb_minus4,
            num_ref_frames_in_pic_order_cnt_cycle: cycle_len as u8,
            max_num_ref_frames: sps.max_num_ref_frames,
            pic_width_in_mbs_minus1: u32::from(sps.pic_width_in_mbs_minus1),
            // Raw bitstream value (must not be doubled for interlaced frames).
            pic_height_in_map_units_minus1: u32::from(sps.pic_height_in_map_units_minus1),
            frame_crop_left_offset: sps.frame_crop_left_offset,
            frame_crop_right_offset: sps.frame_crop_right_offset,
            frame_crop_top_offset: sps.frame_crop_top_offset,
            frame_crop_bottom_offset: sps.frame_crop_bottom_offset,
            offset_for_ref_frame,
            scaling_lists,
            vui,
        })
    }

    fn materialize(&self) -> MaterializedSps {
        let scaling = Box::new(self.scaling_lists.as_ref().map(ScalingListsPayload::to_std));
        let hrd = Box::new(self.vui.as_ref().and_then(|v| v.hrd.as_ref()).map(HrdPayload::to_std));
        let p_hrd: *const vk::StdVideoH264HrdParameters =
            hrd.as_ref().as_ref().map_or(null(), |h| &raw const *h);
        let vui = Box::new(self.vui.as_ref().map(|v| vk::StdVideoH264SequenceParameterSetVui {
            flags: v.flags,
            aspect_ratio_idc: v.aspect_ratio_idc,
            sar_width: v.sar_width,
            sar_height: v.sar_height,
            video_format: v.video_format,
            colour_primaries: v.colour_primaries,
            transfer_characteristics: v.transfer_characteristics,
            matrix_coefficients: v.matrix_coefficients,
            num_units_in_tick: v.num_units_in_tick,
            time_scale: v.time_scale,
            max_num_reorder_frames: v.max_num_reorder_frames,
            max_dec_frame_buffering: v.max_dec_frame_buffering,
            chroma_sample_loc_type_top_field: v.chroma_sample_loc_type_top_field,
            chroma_sample_loc_type_bottom_field: v.chroma_sample_loc_type_bottom_field,
            reserved1: 0,
            pHrdParameters: p_hrd,
        }));
        let offsets = self.offset_for_ref_frame.clone();
        let p_offsets = if offsets.is_empty() { null() } else { offsets.as_ptr() };
        let p_scaling: *const vk::StdVideoH264ScalingLists =
            scaling.as_ref().as_ref().map_or(null(), |s| &raw const *s);
        let p_vui: *const vk::StdVideoH264SequenceParameterSetVui =
            vui.as_ref().as_ref().map_or(null(), |v| &raw const *v);

        let std_sps = vk::StdVideoH264SequenceParameterSet {
            flags: self.flags,
            profile_idc: self.profile_idc,
            level_idc: self.level_idc,
            chroma_format_idc: self.chroma_format_idc,
            seq_parameter_set_id: self.seq_parameter_set_id,
            bit_depth_luma_minus8: self.bit_depth_luma_minus8,
            bit_depth_chroma_minus8: self.bit_depth_chroma_minus8,
            log2_max_frame_num_minus4: self.log2_max_frame_num_minus4,
            pic_order_cnt_type: self.pic_order_cnt_type,
            offset_for_non_ref_pic: self.offset_for_non_ref_pic,
            offset_for_top_to_bottom_field: self.offset_for_top_to_bottom_field,
            log2_max_pic_order_cnt_lsb_minus4: self.log2_max_pic_order_cnt_lsb_minus4,
            num_ref_frames_in_pic_order_cnt_cycle: self.num_ref_frames_in_pic_order_cnt_cycle,
            max_num_ref_frames: self.max_num_ref_frames,
            reserved1: 0,
            pic_width_in_mbs_minus1: self.pic_width_in_mbs_minus1,
            pic_height_in_map_units_minus1: self.pic_height_in_map_units_minus1,
            frame_crop_left_offset: self.frame_crop_left_offset,
            frame_crop_right_offset: self.frame_crop_right_offset,
            frame_crop_top_offset: self.frame_crop_top_offset,
            frame_crop_bottom_offset: self.frame_crop_bottom_offset,
            reserved2: 0,
            pOffsetForRefFrame: p_offsets,
            pScalingLists: p_scaling,
            pSequenceParameterSetVui: p_vui,
        };
        MaterializedSps { scaling, hrd, vui, offsets, std_sps }
    }
}

/// Materialized `StdVideoH264PictureParameterSet` arena keeping scaling lists at a stable address.
struct MaterializedPps {
    scaling: Box<Option<vk::StdVideoH264ScalingLists>>,
    std_pps: vk::StdVideoH264PictureParameterSet,
}

impl PpsPayload {
    fn from_pps(pps: &Pps) -> Self {
        let flags = vk::StdVideoH264PpsFlags::default()
            .with_transform_8x8_mode_flag(pps.transform_8x8_mode_flag)
            .with_redundant_pic_cnt_present_flag(pps.redundant_pic_cnt_present_flag)
            .with_constrained_intra_pred_flag(pps.constrained_intra_pred_flag)
            .with_deblocking_filter_control_present_flag(pps.deblocking_filter_control_present_flag)
            .with_weighted_pred_flag(pps.weighted_pred_flag)
            .with_bottom_field_pic_order_in_frame_present_flag(
                pps.bottom_field_pic_order_in_frame_present_flag,
            )
            .with_entropy_coding_mode_flag(pps.entropy_coding_mode_flag)
            .with_pic_scaling_matrix_present_flag(pps.pic_scaling_matrix_present_flag);

        // When `pic_scaling_matrix_present_flag && !transform_8x8_mode_flag`, `cros_codecs_stateless`
        // leaves `pps.scaling_lists_8x8` all-zero, so bits 6..11 MUST remain 0.
        let scaling_lists = if pps.pic_scaling_matrix_present_flag {
            let mask_8x8 = if pps.transform_8x8_mode_flag {
                if pps.sps.chroma_format_idc == 3 { 0x0FC0 } else { 0x00C0 }
            } else {
                0
            };
            Some(ScalingListsPayload {
                present_mask: 0x003F | mask_8x8,
                use_default_mask: 0,
                list_4x4: pps.scaling_lists_4x4,
                list_8x8: pps.scaling_lists_8x8,
            })
        } else {
            None
        };

        Self {
            flags,
            seq_parameter_set_id: pps.seq_parameter_set_id,
            pic_parameter_set_id: pps.pic_parameter_set_id,
            num_ref_idx_l0_default_active_minus1: pps.num_ref_idx_l0_default_active_minus1,
            num_ref_idx_l1_default_active_minus1: pps.num_ref_idx_l1_default_active_minus1,
            weighted_bipred_idc: u32::from(pps.weighted_bipred_idc),
            pic_init_qp_minus26: pps.pic_init_qp_minus26,
            pic_init_qs_minus26: pps.pic_init_qs_minus26,
            chroma_qp_index_offset: pps.chroma_qp_index_offset,
            second_chroma_qp_index_offset: pps.second_chroma_qp_index_offset,
            scaling_lists,
        }
    }

    fn materialize(&self) -> MaterializedPps {
        let scaling = Box::new(self.scaling_lists.as_ref().map(ScalingListsPayload::to_std));
        let p_scaling: *const vk::StdVideoH264ScalingLists =
            scaling.as_ref().as_ref().map_or(null(), |s| &raw const *s);
        let std_pps = vk::StdVideoH264PictureParameterSet {
            flags: self.flags,
            seq_parameter_set_id: self.seq_parameter_set_id,
            pic_parameter_set_id: self.pic_parameter_set_id,
            num_ref_idx_l0_default_active_minus1: self.num_ref_idx_l0_default_active_minus1,
            num_ref_idx_l1_default_active_minus1: self.num_ref_idx_l1_default_active_minus1,
            weighted_bipred_idc: self.weighted_bipred_idc,
            pic_init_qp_minus26: self.pic_init_qp_minus26,
            pic_init_qs_minus26: self.pic_init_qs_minus26,
            chroma_qp_index_offset: self.chroma_qp_index_offset,
            second_chroma_qp_index_offset: self.second_chroma_qp_index_offset,
            pScalingLists: p_scaling,
        };
        MaterializedPps { scaling, std_pps }
    }
}

/// Pure-CPU decision for `VkVideoSessionParametersKHR` updates when `video_maintenance2` is absent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ParamsAction {
    /// Handle already contains identical SPS and PPS payloads.
    Reuse,
    /// No `VkVideoSessionParametersKHR` created yet; create with the active SPS + PPS.
    CreateInitial,
    /// Only unseen IDs need adding via `vkUpdateVideoSessionParametersKHR`.
    Update { add_sps: bool, add_pps: bool },
    /// An already-uploaded SPS or PPS ID changed payload; destroy & recreate with full cache.
    RecreateAll,
}

#[derive(Default)]
struct SessionParamsCache {
    handle: vk::VkVideoSessionParametersKHR,
    update_seq: u32,
    sps: HashMap<u8, SpsPayload>,
    pps: HashMap<u8, PpsPayload>,
}

impl SessionParamsCache {
    fn plan(&self, sps: &SpsPayload, pps: &PpsPayload) -> ParamsAction {
        if self.handle.is_null() {
            return ParamsAction::CreateInitial;
        }
        let sps_state = match self.sps.get(&sps.seq_parameter_set_id) {
            None => 1,                    // unseen
            Some(old) if old == sps => 0, // unchanged
            Some(_) => 2,                 // modified
        };
        let pps_state = match self.pps.get(&pps.pic_parameter_set_id) {
            None => 1,
            Some(old) if old == pps => 0,
            Some(_) => 2,
        };
        if sps_state == 0 && pps_state == 0 {
            ParamsAction::Reuse
        } else if sps_state == 2
            || pps_state == 2
            || (sps_state == 1 && self.sps.len() >= MAX_H264_SPS_SLOTS as usize)
            || (pps_state == 1 && self.pps.len() >= MAX_H264_PPS_SLOTS as usize)
        {
            ParamsAction::RecreateAll
        } else {
            ParamsAction::Update { add_sps: sps_state == 1, add_pps: pps_state == 1 }
        }
    }

    fn ensure_synced(
        &mut self,
        session: &VideoSession,
        sps: &SpsPayload,
        pps: &PpsPayload,
    ) -> Result<vk::VkVideoSessionParametersKHR, String> {
        match self.plan(sps, pps) {
            ParamsAction::Reuse => Ok(self.handle),
            ParamsAction::CreateInitial => {
                let m_sps = sps.materialize();
                let m_pps = pps.materialize();
                let add = vk::VkVideoDecodeH264SessionParametersAddInfoKHR {
                    std_sps_count: 1,
                    p_std_sps_s: &raw const m_sps.std_sps,
                    std_pps_count: 1,
                    p_std_pps_s: &raw const m_pps.std_pps,
                    ..Default::default()
                };
                let ci = vk::VkVideoDecodeH264SessionParametersCreateInfoKHR {
                    max_std_sps_count: MAX_H264_SPS_SLOTS,
                    max_std_pps_count: MAX_H264_PPS_SLOTS,
                    p_parameters_add_info: &raw const add,
                    ..Default::default()
                };
                let handle = session
                    .create_session_params((&raw const ci).cast(), vk::VkVideoSessionParametersKHR::NULL)?;
                self.handle = handle;
                self.update_seq = 0;
                self.sps.clear();
                self.pps.clear();
                self.sps.insert(sps.seq_parameter_set_id, sps.clone());
                self.pps.insert(pps.pic_parameter_set_id, pps.clone());
                // Keep materialized arenas alive past `create_session_params`.
                let _ = (&m_sps.scaling, &m_sps.hrd, &m_sps.vui, &m_sps.offsets);
                let _ = &m_pps.scaling;
                Ok(handle)
            }
            ParamsAction::Update { add_sps, add_pps } => {
                let m_sps = add_sps.then(|| sps.materialize());
                let m_pps = add_pps.then(|| pps.materialize());
                let add = vk::VkVideoDecodeH264SessionParametersAddInfoKHR {
                    std_sps_count: u32::from(add_sps),
                    p_std_sps_s: m_sps.as_ref().map_or(null(), |m| &raw const m.std_sps),
                    std_pps_count: u32::from(add_pps),
                    p_std_pps_s: m_pps.as_ref().map_or(null(), |m| &raw const m.std_pps),
                    ..Default::default()
                };
                let next_seq = self.update_seq.wrapping_add(1);
                session.update_session_params(self.handle, next_seq, (&raw const add).cast())?;
                self.update_seq = next_seq;
                if add_sps {
                    self.sps.insert(sps.seq_parameter_set_id, sps.clone());
                }
                if add_pps {
                    self.pps.insert(pps.pic_parameter_set_id, pps.clone());
                }
                Ok(self.handle)
            }
            ParamsAction::RecreateAll => {
                self.sps.insert(sps.seq_parameter_set_id, sps.clone());
                self.pps.insert(pps.pic_parameter_set_id, pps.clone());
                let old = self.handle;
                let mat_sps: Vec<MaterializedSps> = self.sps.values().map(SpsPayload::materialize).collect();
                let mat_pps: Vec<MaterializedPps> = self.pps.values().map(PpsPayload::materialize).collect();
                let std_sps_vec: Vec<vk::StdVideoH264SequenceParameterSet> =
                    mat_sps.iter().map(|m| m.std_sps).collect();
                let std_pps_vec: Vec<vk::StdVideoH264PictureParameterSet> =
                    mat_pps.iter().map(|m| m.std_pps).collect();
                let add = vk::VkVideoDecodeH264SessionParametersAddInfoKHR {
                    std_sps_count: std_sps_vec.len() as u32,
                    p_std_sps_s: std_sps_vec.as_ptr(),
                    std_pps_count: std_pps_vec.len() as u32,
                    p_std_pps_s: std_pps_vec.as_ptr(),
                    ..Default::default()
                };
                let ci = vk::VkVideoDecodeH264SessionParametersCreateInfoKHR {
                    max_std_sps_count: MAX_H264_SPS_SLOTS.max(std_sps_vec.len() as u32),
                    max_std_pps_count: MAX_H264_PPS_SLOTS.max(std_pps_vec.len() as u32),
                    p_parameters_add_info: &raw const add,
                    ..Default::default()
                };
                let new_handle = session
                    .create_session_params((&raw const ci).cast(), vk::VkVideoSessionParametersKHR::NULL)?;
                session.destroy_session_params(old);
                self.handle = new_handle;
                self.update_seq = 0;
                // Keep materialized arenas alive past `create_session_params`.
                drop(std_sps_vec);
                drop(std_pps_vec);
                drop(mat_sps);
                drop(mat_pps);
                Ok(new_handle)
            }
        }
    }

    fn bound_handle(&self) -> Option<vk::VkVideoSessionParametersKHR> {
        (!self.handle.is_null()).then_some(self.handle)
    }

    fn destroy_with(&mut self, session: Option<&VideoSession>) {
        if !self.handle.is_null() {
            if let Some(sess) = session {
                sess.destroy_session_params(self.handle);
            }
            self.handle = vk::VkVideoSessionParametersKHR::NULL;
        }
        self.update_seq = 0;
        self.sps.clear();
        self.pps.clear();
    }
}

/// Active sequence configuration key determining when `VideoSession` must be recreated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SequenceKey {
    profile: VideoProfileSpec,
    coded_w: u32,
    coded_h: u32,
    dpb_slots: u32,
    max_active_refs: u32,
}

/// One active DPB reference slot prepared for `VkVideoDecodeInfoKHR::pReferenceSlots`.
#[derive(Clone, Copy)]
struct PreparedRef {
    slot_index: u32,
    coded_extent: vk::VkExtent2D,
    ref_info: vk::StdVideoDecodeH264ReferenceInfo,
}

/// Per-picture decode state accumulated across `new_picture -> start_picture -> decode_slice* -> submit_picture`.
struct PendingPicture {
    timestamp: u64,
    slot_lease: Arc<SlotLease>,
    is_second_field: bool,
    coded_res: Resolution,
    display_res: Resolution,
    coded_kind: CodedKind,
    color: ColorMeta,
    sps: Option<SpsPayload>,
    pps: Option<PpsPayload>,
    pic_info: vk::StdVideoDecodeH264PictureInfo,
    setup_ref_info: vk::StdVideoDecodeH264ReferenceInfo,
    refs: Vec<PreparedRef>,
    /// True until any non-I/SI slice is seen (works around `cros_codecs_stateless` leaving `pic.type_ = P`).
    is_intra: bool,
    slice_count: u32,
    bitstream: Vec<u8>,
    slice_offsets: Vec<u32>,
}

/// Shared Vulkan state owned exclusively by [`H264VkDecoder`] and borrowed by [`H264Backend`]
/// strictly during `StatelessDecoder` calls (zero overlapping `&mut` borrows).
struct H264Shared {
    ctx: Arc<VkContext>,
    session: Option<VideoSession>,
    slot_pool: Option<Arc<SlotPool>>,
    aux_tracker: Arc<AuxFreeTracker>,
    params: SessionParamsCache,
    stream_info: Option<StreamInfo>,
    seq_key: Option<SequenceKey>,
    /// Validated sequence waiting to replace `session` on the next `new_picture()` once
    /// any previously drained frames have been displayed.
    pending_seq: Option<SequenceKey>,
    /// Set when `new_sequence` rejects an unsupported profile/format/resolution so
    /// `decode_packet` returns `Ok(DecodeStatus::Unsupported)`.
    unsupported_reason: Option<String>,
    /// Reusable placeholder `Arc<()>` so `H264Handle` never allocates per picture.
    dummy_frame: Arc<()>,
}

impl H264Shared {
    fn teardown_session(&mut self) {
        // VUID-vkDestroyVideoSessionKHR-videoSession-07192: destroy params BEFORE session.
        self.params.destroy_with(self.session.as_ref());
        self.session = None;
        self.slot_pool = None;
        self.seq_key = None;
        self.aux_tracker = Arc::new(AuxFreeTracker::new());
    }

    fn ensure_session(&mut self) -> Result<&mut VideoSession, String> {
        if let Some(next_key) = self.pending_seq.take()
            && (self.session.is_none() || self.seq_key != Some(next_key))
        {
            self.teardown_session();
            let sess = VideoSession::new(
                Arc::clone(&self.ctx),
                next_key.profile,
                next_key.coded_w,
                next_key.coded_h,
                next_key.dpb_slots,
                next_key.max_active_refs,
            )?;
            self.slot_pool = Some(Arc::new(SlotPool::new(sess.dpb_slot_count())));
            self.aux_tracker = Arc::new(AuxFreeTracker::new());
            self.seq_key = Some(next_key);
            self.session = Some(sess);
        }
        self.session
            .as_mut()
            .ok_or_else(|| "H.264 Vulkan VideoSession not initialized (missing SPS)".to_owned())
    }
}

impl Drop for H264Shared {
    fn drop(&mut self) {
        self.teardown_session();
    }
}

/// `cros_codecs_stateless` stateless H.264 backend delegating into [`H264Shared`].
struct H264Backend {
    shared: NonNull<H264Shared>,
}

impl H264Backend {
    #[inline]
    fn shared(&self) -> &H264Shared {
        // SAFETY: `H264Backend` lives strictly inside `H264VkDecoder`, which drops `decoder`
        // before freeing `shared` and never creates an aliasing `&mut` during decoder calls.
        unsafe { self.shared.as_ref() }
    }

    #[inline]
    fn shared_mut(&mut self) -> &mut H264Shared {
        // SAFETY: exclusive `&mut self` on `H264Backend` inside `&mut H264VkDecoder`.
        unsafe { self.shared.as_mut() }
    }
}

impl StatelessDecoderBackend for H264Backend {
    type Handle = H264Handle;

    fn stream_info(&self) -> Option<&StreamInfo> {
        self.shared().stream_info.as_ref()
    }

    fn reset_backend(&mut self) -> Result<(), String> {
        let shared = self.shared_mut();
        shared.teardown_session();
        Ok(())
    }
}

impl StatelessDecoderBackendPicture<H264> for H264Backend {
    type Picture = PendingPicture;
}

impl StatelessH264DecoderBackend for H264Backend {
    fn new_sequence(&mut self, sps: &Rc<Sps>) -> StatelessBackendResult<()> {
        let shared = self.shared_mut();
        shared.unsupported_reason = None;

        let profile = match build_profile_spec(sps) {
            Ok(p) => p,
            Err(reason) => {
                shared.unsupported_reason = Some(reason.clone());
                return Err(StatelessBackendError::Other(reason));
            }
        };

        let caps = match query_video_caps(&shared.ctx, profile) {
            Ok(c) => c,
            Err(reason) => {
                shared.unsupported_reason = Some(reason.clone());
                return Err(StatelessBackendError::Other(reason));
            }
        };

        let key = match validate_sequence_against_caps(sps, &caps) {
            Ok(k) => k,
            Err(reason) => {
                shared.unsupported_reason = Some(reason.clone());
                return Err(StatelessBackendError::Other(reason));
            }
        };

        let (_, _, crop_w, crop_h) = compute_crop_rect(sps);
        let bit_depth = sps.bit_depth_luma_minus8.saturating_add(8);
        shared.stream_info = Some(StreamInfo {
            format: decoded_format_for_sps(sps.chroma_format_idc, bit_depth),
            coded_resolution: Resolution::from((key.coded_w, key.coded_h)),
            display_resolution: Resolution::from((crop_w, crop_h)),
            min_num_frames: key.dpb_slots as usize,
        });
        // Defer session creation/replacement until `new_picture()` so any frames drained
        // into `ready_queue` by `renegotiate_if_needed()` keep their live session intact.
        shared.pending_seq = Some(key);
        Ok(())
    }

    fn new_picture(
        &mut self,
        timestamp: u64,
        _alloc_cb: &mut dyn FnMut() -> Option<()>,
    ) -> NewPictureResult<Self::Picture> {
        let shared = self.shared_mut();
        shared.ensure_session().map_err(NewPictureError::BackendError)?;
        let pool = shared
            .slot_pool
            .as_ref()
            .ok_or_else(|| NewPictureError::BackendError("missing DPB slot pool".to_owned()))?;
        let Some(slot_lease) = pool.alloc() else {
            return Err(NewPictureError::OutOfOutputBuffers);
        };
        Ok(PendingPicture {
            timestamp,
            slot_lease,
            is_second_field: false,
            coded_res: Resolution::default(),
            display_res: Resolution::default(),
            coded_kind: CodedKind::Frame,
            color: ColorMeta {
                crop_x: 0,
                crop_y: 0,
                crop_w: 0,
                crop_h: 0,
                sub_x: 2,
                sub_y: 2,
                bit_depth: 8,
                full_range: false,
                matrix: ColorMatrix::Bt709,
                siting: ChromaSiting::Left,
            },
            sps: None,
            pps: None,
            pic_info: vk::StdVideoDecodeH264PictureInfo::default(),
            setup_ref_info: vk::StdVideoDecodeH264ReferenceInfo::default(),
            refs: Vec::with_capacity(16),
            is_intra: true,
            slice_count: 0,
            bitstream: Vec::with_capacity(16 * 1024),
            slice_offsets: Vec::with_capacity(4),
        })
    }

    fn new_field_picture(
        &mut self,
        timestamp: u64,
        first_field: &Self::Handle,
    ) -> NewPictureResult<Self::Picture> {
        let shared = self.shared_mut();
        shared.ensure_session().map_err(NewPictureError::BackendError)?;
        Ok(PendingPicture {
            timestamp,
            slot_lease: Arc::clone(&first_field.inner.slot_lease),
            is_second_field: true,
            coded_res: first_field.inner.coded_res,
            display_res: first_field.inner.display_res,
            coded_kind: CodedKind::FieldPair,
            color: first_field.inner.color,
            sps: None,
            pps: None,
            pic_info: vk::StdVideoDecodeH264PictureInfo::default(),
            setup_ref_info: vk::StdVideoDecodeH264ReferenceInfo::default(),
            refs: Vec::with_capacity(16),
            is_intra: true,
            slice_count: 0,
            bitstream: Vec::with_capacity(16 * 1024),
            slice_offsets: Vec::with_capacity(4),
        })
    }

    fn start_picture(
        &mut self,
        picture: &mut Self::Picture,
        picture_data: &PictureData,
        sps: &Sps,
        pps: &Pps,
        dpb: &Dpb<Self::Handle>,
        _hdr: &SliceHeader,
    ) -> StatelessBackendResult<()> {
        let sps_payload = SpsPayload::from_sps(sps).map_err(StatelessBackendError::Other)?;
        let pps_payload = PpsPayload::from_pps(pps);
        let color = extract_color_meta(sps);

        picture.coded_res = Resolution::from((sps.width(), sps.height()));
        picture.display_res = Resolution::from((color.crop_w, color.crop_h));
        picture.coded_kind = match (picture.is_second_field, picture_data.field) {
            (_, Field::Frame) => CodedKind::Frame,
            (true, _) => CodedKind::FieldPair,
            (false, Field::Top) => CodedKind::TopField,
            (false, Field::Bottom) => CodedKind::BottomField,
        };
        picture.color = color;
        picture.pic_info = build_picture_info(picture_data, sps, pps, true);
        picture.setup_ref_info = build_setup_ref_info(picture_data);
        picture.refs = collect_dpb_refs(dpb);
        picture.sps = Some(sps_payload);
        picture.pps = Some(pps_payload);
        picture.is_intra = true;
        picture.slice_count = 0;
        picture.bitstream.clear();
        picture.slice_offsets.clear();
        Ok(())
    }

    fn decode_slice(
        &mut self,
        picture: &mut Self::Picture,
        slice: &Slice,
        _sps: &Sps,
        _pps: &Pps,
        _ref_pic_list0: &[&DpbEntry<Self::Handle>],
        _ref_pic_list1: &[&DpbEntry<Self::Handle>],
    ) -> StatelessBackendResult<()> {
        let raw = slice.nalu.as_ref();
        if raw.is_empty() {
            return Err(StatelessBackendError::Other("empty H.264 slice NALU".to_owned()));
        }
        // `cros_codecs_stateless` never populates `PictureData::type_` (leaves it `SliceType::P`),
        // so derive `is_intra` accurately across every slice in the picture.
        picture.is_intra &= matches!(slice.header.slice_type, SliceType::I | SliceType::Si);
        append_annexb_slice(&mut picture.bitstream, &mut picture.slice_offsets, raw)
            .map_err(StatelessBackendError::Other)?;
        picture.slice_count = picture.slice_count.saturating_add(1);
        Ok(())
    }

    fn submit_picture(&mut self, mut picture: Self::Picture) -> StatelessBackendResult<Self::Handle> {
        if picture.slice_offsets.is_empty() || picture.bitstream.is_empty() {
            return Err(StatelessBackendError::Other("submit_picture called with zero slices".to_owned()));
        }
        let sps_payload = picture
            .sps
            .take()
            .ok_or_else(|| StatelessBackendError::Other("missing SPS in submit_picture".to_owned()))?;
        let pps_payload = picture
            .pps
            .take()
            .ok_or_else(|| StatelessBackendError::Other("missing PPS in submit_picture".to_owned()))?;

        picture.pic_info.flags = picture.pic_info.flags.with_is_intra(picture.is_intra);

        let shared = self.shared_mut();
        let use_inline = shared.ctx.ext.video_maintenance2;
        let aux_tracker = Arc::clone(&shared.aux_tracker);
        let dummy_frame = Arc::clone(&shared.dummy_frame);

        // Drain any `AuxDst` indices freed by dropped handles before allocating.
        {
            let sess = shared
                .session
                .as_mut()
                .ok_or_else(|| StatelessBackendError::Other("no VideoSession".to_owned()))?;
            aux_tracker.drain_into(sess);
        }

        let max_active_refs = shared.session.as_ref().map_or(16, |s| s.caps().max_active_refs as usize);
        if picture.refs.len() > max_active_refs {
            picture.refs.truncate(max_active_refs);
        }

        // Sync `VkVideoSessionParametersKHR` when `video_maintenance2` is unavailable.
        let session_params = if use_inline {
            vk::VkVideoSessionParametersKHR::NULL
        } else {
            let sess = shared
                .session
                .as_ref()
                .ok_or_else(|| StatelessBackendError::Other("no VideoSession".to_owned()))?;
            shared
                .params
                .ensure_synced(sess, &sps_payload, &pps_payload)
                .map_err(StatelessBackendError::Other)?
        };

        let sess = shared
            .session
            .as_mut()
            .ok_or_else(|| StatelessBackendError::Other("no VideoSession".to_owned()))?;

        let aux_lease = if sess.needs_aux_dst(false) {
            let idx = sess.alloc_aux_dst().map_err(StatelessBackendError::Other)?;
            Some(Arc::new(AuxLease::new(idx, aux_tracker)))
        } else {
            None
        };

        // Materialize inline SPS/PPS structs on stack if `video_maintenance2` is enabled.
        let inline_sps = use_inline.then(|| sps_payload.materialize());
        let inline_pps = use_inline.then(|| pps_payload.materialize());
        let inline_info = vk::VkVideoDecodeH264InlineSessionParametersInfoKHR {
            p_std_sps: inline_sps.as_ref().map_or(null(), |m| &raw const m.std_sps),
            p_std_pps: inline_pps.as_ref().map_or(null(), |m| &raw const m.std_pps),
            ..Default::default()
        };

        let vk_pic_info = vk::VkVideoDecodeH264PictureInfoKHR {
            p_next: if use_inline { (&raw const inline_info).cast() } else { null() },
            p_std_picture_info: &raw const picture.pic_info,
            slice_count: picture.slice_offsets.len() as u32,
            p_slice_offsets: picture.slice_offsets.as_ptr(),
            ..Default::default()
        };

        let setup_slot_info = vk::VkVideoDecodeH264DpbSlotInfoKHR {
            p_std_reference_info: &raw const picture.setup_ref_info,
            ..Default::default()
        };

        // Build per-reference `VkVideoDecodeH264DpbSlotInfoKHR` array with stable addresses.
        let ref_slot_infos: Vec<vk::VkVideoDecodeH264DpbSlotInfoKHR> = picture
            .refs
            .iter()
            .map(|r| vk::VkVideoDecodeH264DpbSlotInfoKHR {
                p_std_reference_info: &raw const r.ref_info,
                ..Default::default()
            })
            .collect();
        let decode_refs: Vec<DecodeRefSlot> = picture
            .refs
            .iter()
            .zip(ref_slot_infos.iter())
            .map(|(r, info)| DecodeRefSlot {
                slot_index: r.slot_index,
                coded_extent: r.coded_extent,
                dpb_slot_info_p_next: (&raw const *info).cast(),
            })
            .collect();

        let submit = DecodeSubmit {
            bitstream: &picture.bitstream,
            coded_extent: vk::VkExtent2D { width: picture.coded_res.width, height: picture.coded_res.height },
            session_params,
            setup_slot: picture.slot_lease.slot,
            setup_dpb_slot_info_p_next: (&raw const setup_slot_info).cast(),
            aux_dst: aux_lease.as_ref().map(|a| a.get()),
            refs: &decode_refs,
            picture_info_p_next: (&raw const vk_pic_info).cast(),
        };

        let target = sess.decode_picture(&submit).map_err(StatelessBackendError::Other)?;

        // Keep stack/arena references alive past `decode_picture`.
        drop(decode_refs);
        drop(ref_slot_infos);
        drop(inline_sps);
        drop(inline_pps);

        Ok(H264Handle {
            inner: Arc::new(H264HandleInner {
                slot_lease: picture.slot_lease,
                aux_lease,
                target,
                timestamp: picture.timestamp,
                coded_res: picture.coded_res,
                display_res: picture.display_res,
                coded_kind: picture.coded_kind,
                color: picture.color,
                dummy_frame,
            }),
        })
    }
}

/// Complete Vulkan Video H.264 stateless decoder implementing [`CodecPipeline`].
pub struct H264VkDecoder {
    /// Dropped BEFORE `state` in `Drop` so every DPB handle and backend drops first.
    decoder: ManuallyDrop<StatelessDecoder<H264, H264Backend>>,
    /// Heap-allocated [`H264Shared`] with stable address shared exclusively with `H264Backend`.
    state: NonNull<H264Shared>,
    /// Leases pinned for frames returned in `out` until [`Self::finish_display`] runs.
    pending_display: Vec<(DisplayTarget, Arc<SlotLease>, Option<Arc<AuxLease>>)>,
    /// Remaining unprocessed bytes of an access unit deferred across a DRC flush or slot pressure
    /// so `VkDecoder::emit_pictures` converts old-session frames before the session is replaced.
    deferred: Option<(Vec<u8>, i64)>,
}

// SAFETY: `H264VkDecoder` exclusively owns `decoder` (whose internal `Rc`s never escape it)
// and exclusively owns the heap allocation at `state`. It is `!Sync`, so all mutation occurs
// on a single owner thread via `&mut self`.
unsafe impl Send for H264VkDecoder {}

impl H264VkDecoder {
    /// Construct a new H.264 Vulkan Video decoder bound to `ctx`.
    pub fn new(ctx: Arc<VkContext>) -> Result<Self, String> {
        if !ctx.ext.video_decode_h264
            || (ctx.decode_codec_ops & vk::VK_VIDEO_CODEC_OPERATION_DECODE_H264_BIT_KHR) == 0
        {
            return Err("Vulkan device does not support VK_KHR_video_decode_h264".to_owned());
        }
        let shared = Box::new(H264Shared {
            ctx,
            session: None,
            slot_pool: None,
            aux_tracker: Arc::new(AuxFreeTracker::new()),
            params: SessionParamsCache::default(),
            stream_info: None,
            seq_key: None,
            pending_seq: None,
            unsupported_reason: None,
            dummy_frame: Arc::new(()),
        });
        let state = NonNull::from(Box::leak(shared));
        let backend = H264Backend { shared: state };
        let decoder = match StatelessDecoder::<H264, H264Backend>::new(backend, BlockingMode::Blocking) {
            Ok(d) => d,
            Err(e) => {
                // SAFETY: `backend` was dropped on error; reclaim `state` cleanly.
                unsafe {
                    drop(Box::from_raw(state.as_ptr()));
                }
                return Err(format!("H.264 StatelessDecoder init: {e}"));
            }
        };
        Ok(Self {
            decoder: ManuallyDrop::new(decoder),
            state,
            pending_display: Vec::with_capacity(8),
            deferred: None,
        })
    }

    #[inline]
    fn shared(&self) -> &H264Shared {
        // SAFETY: called only outside `self.decoder.*` calls while `&self` holds shared access.
        unsafe { self.state.as_ref() }
    }

    #[inline]
    fn shared_mut(&mut self) -> &mut H264Shared {
        // SAFETY: called only outside `self.decoder.*` calls while `&mut self` holds exclusive access.
        unsafe { self.state.as_mut() }
    }

    fn take_unsupported(&mut self) -> Option<String> {
        self.shared_mut().unsupported_reason.take()
    }

    /// Drain all pending `FrameReady` and `FormatChanged` events from `self.decoder`.
    ///
    /// Returns `(made_progress, emitted_frames)`.
    fn drain_events(&mut self, out: &mut Vec<ReadyPicture>) -> (bool, usize) {
        let mut progress = false;
        let mut emitted = 0usize;
        while let Some(ev) = self.decoder.next_event() {
            progress = true;
            match ev {
                DecoderEvent::FormatChanged => {
                    // `apply_sps` already ran inside `next_event()`; session creation/swap
                    // happens lazily in `new_picture()` once old frames are displayed.
                }
                DecoderEvent::FrameReady(handle) => {
                    let pic = handle.to_ready_picture();
                    self.pending_display.push((
                        pic.target,
                        Arc::clone(&handle.inner.slot_lease),
                        handle.inner.aux_lease.clone(),
                    ));
                    out.push(pic);
                    emitted += 1;
                }
            }
        }
        (progress, emitted)
    }

    /// Feed Annex-B bytes `data` at `pts_us` through `StatelessDecoder`.
    ///
    /// Returns `Ok((status, defer_from_offset))` where `defer_from_offset` is `Some(off)` when
    /// remaining bytes must wait until `VkDecoder::emit_pictures` converts the frames already
    /// pushed into `out` (preventing DRC teardown or slot exhaustion from invalidating `out`).
    fn decode_slice_annexb(
        &mut self,
        data: &[u8],
        pts_us: i64,
        out: &mut Vec<ReadyPicture>,
    ) -> Result<(DecodeStatus, Option<usize>), String> {
        let ts = pts_us as u64;
        let mut off = 0usize;
        let mut stalls = 0u32;

        while off < data.len() {
            let Some(rel) = next_start_code_offset(&data[off..]) else {
                // Only trailing zero/padding bytes remain; packet complete.
                break;
            };
            off += rel;

            match self.decoder.decode(ts, &data[off..], &mut || None) {
                Ok(0) => break,
                Ok(consumed) => {
                    off += consumed;
                    stalls = 0;
                    // Drain any ready frames emitted by this NALU (e.g., IDR or P-frame bump).
                    let _ = self.drain_events(out);
                }
                Err(DecodeError::CheckEvents) => {
                    if self.take_unsupported().is_some() {
                        return Ok((DecodeStatus::Unsupported, None));
                    }
                    let (progress, emitted) = self.drain_events(out);
                    if emitted > 0 {
                        // A DRC flush or format event drained frames belonging to the current
                        // VideoSession. Defer the remaining NALUs so `VkDecoder` converts and
                        // displays `out` BEFORE the next call tears down/recreates the session.
                        return Ok((DecodeStatus::Ok, Some(off)));
                    }
                    if !progress {
                        stalls += 1;
                        if stalls > 4 {
                            return Err("H.264 decoder stalled on CheckEvents".to_owned());
                        }
                    } else {
                        stalls = 0;
                    }
                }
                Err(DecodeError::NotEnoughOutputBuffers(_)) => {
                    let (progress, emitted) = self.drain_events(out);
                    if !out.is_empty() {
                        // Defer remaining bytes until `VkDecoder` runs `finish_display` and
                        // frees the DPB slots currently pinned in `pending_display`.
                        return Ok((DecodeStatus::Ok, Some(off)));
                    }
                    if !progress && emitted == 0 {
                        stalls += 1;
                        if stalls > 4 {
                            return Err(
                                "H.264 Vulkan decoder exhausted DPB slots with no ready frames".to_owned()
                            );
                        }
                    } else {
                        stalls = 0;
                    }
                }
                Err(DecodeError::BackendError(e)) => {
                    if self.take_unsupported().is_some() {
                        return Ok((DecodeStatus::Unsupported, None));
                    }
                    return Err(format!("H.264 Vulkan backend error: {e}"));
                }
                Err(DecodeError::ParseFrameError(e)) => {
                    return Err(format!("H.264 bitstream parse error: {e}"));
                }
                Err(DecodeError::DecoderError(e)) => {
                    if self.take_unsupported().is_some() {
                        return Ok((DecodeStatus::Unsupported, None));
                    }
                    return Err(format!("H.264 decoder error: {e}"));
                }
            }
        }

        let _ = self.drain_events(out);
        let status = if out.is_empty() { DecodeStatus::NeedMoreData } else { DecodeStatus::Ok };
        Ok((status, None))
    }
}

impl CodecPipeline for H264VkDecoder {
    fn decode_packet(
        &mut self,
        data: &[u8],
        pts_us: i64,
        out: &mut Vec<ReadyPicture>,
    ) -> Result<DecodeStatus, String> {
        // Process any deferred DRC / slot-pressure tail from the previous packet first.
        if let Some((prev_data, prev_pts)) = self.deferred.take() {
            let (status, defer_off) = self.decode_slice_annexb(&prev_data, prev_pts, out)?;
            if status == DecodeStatus::Unsupported {
                return Ok(DecodeStatus::Unsupported);
            }
            if let Some(rem) = defer_off {
                let mut merged = prev_data[rem..].to_vec();
                merged.extend_from_slice(data);
                self.deferred = Some((merged, pts_us));
                return Ok(DecodeStatus::Ok);
            }
        }

        let (status, defer_off) = self.decode_slice_annexb(data, pts_us, out)?;
        if let Some(rem) = defer_off {
            self.deferred = Some((data[rem..].to_vec(), pts_us));
        }
        Ok(status)
    }

    fn flush(&mut self, out: &mut Vec<ReadyPicture>) -> Result<(), String> {
        if let Some((prev_data, prev_pts)) = self.deferred.take() {
            let (status, defer_off) = self.decode_slice_annexb(&prev_data, prev_pts, out)?;
            if status == DecodeStatus::Unsupported {
                return Ok(());
            }
            if let Some(rem) = defer_off {
                // Keep any remaining tail only if DRC drained old frames; cannot decode
                // across two distinct VideoSessions within a single `out` batch.
                self.deferred = Some((prev_data[rem..].to_vec(), prev_pts));
                return Ok(());
            }
        }

        self.decoder.flush().map_err(|e| format!("H.264 Vulkan flush: {e}"))?;
        let _ = self.drain_events(out);
        Ok(())
    }

    fn reset(&mut self) -> Result<(), String> {
        self.deferred = None;
        let _ = self.decoder.flush();
        while self.decoder.next_event().is_some() {}
        self.pending_display.clear();

        let shared = self.shared_mut();
        shared.unsupported_reason = None;
        let bound_params =
            if shared.ctx.ext.video_maintenance2 { None } else { shared.params.bound_handle() };
        let tracker = Arc::clone(&shared.aux_tracker);
        if let Some(sess) = shared.session.as_mut() {
            tracker.drain_into(sess);
            sess.clear_aux_dsts_in_use();
            sess.reset_coding(bound_params)?;
        }
        Ok(())
    }

    fn session(&self) -> Option<&VideoSession> {
        self.shared().session.as_ref()
    }

    fn session_mut(&mut self) -> Option<&mut VideoSession> {
        self.shared_mut().session.as_mut()
    }

    fn finish_display(&mut self, target: DisplayTarget) {
        let removed_aux = self
            .pending_display
            .iter()
            .position(|(t, _, _)| *t == target)
            .and_then(|pos| self.pending_display.swap_remove(pos).2);
        let shared = self.shared_mut();
        let tracker = Arc::clone(&shared.aux_tracker);
        if let Some(sess) = shared.session.as_mut() {
            tracker.drain_into(sess);
            if let Some(aux_lease) = removed_aux {
                aux_lease.release_now(sess);
            }
        }
    }

    fn trim_idle(&mut self) {
        let shared = self.shared_mut();
        let tracker = Arc::clone(&shared.aux_tracker);
        if let Some(sess) = shared.session.as_mut() {
            tracker.drain_into(sess);
            sess.trim_idle();
        }
    }
}

impl Drop for H264VkDecoder {
    fn drop(&mut self) {
        self.pending_display.clear();
        self.deferred = None;
        // SAFETY: drop `decoder` (and its `H264Backend` + all `H264Handle`s) BEFORE freeing `state`.
        unsafe {
            ManuallyDrop::drop(&mut self.decoder);
            drop(Box::from_raw(self.state.as_ptr()));
        }
    }
}

// Pure-CPU mapping and helper functions (unit-tested below without any GPU / DRI calls).

/// Map raw ITU-T H.264 `profile_idc` (+ `constraint_set1_flag` for Extended) to Vulkan `StdVideoH264ProfileIdc`.
fn map_profile_idc(
    profile_idc: u8,
    constraint_set1_flag: bool,
) -> Result<vk::StdVideoH264ProfileIdc, String> {
    match profile_idc {
        66 => Ok(vk::STD_VIDEO_H264_PROFILE_IDC_BASELINE),
        77 => Ok(vk::STD_VIDEO_H264_PROFILE_IDC_MAIN),
        88 if constraint_set1_flag => Ok(vk::STD_VIDEO_H264_PROFILE_IDC_MAIN),
        100 => Ok(vk::STD_VIDEO_H264_PROFILE_IDC_HIGH),
        110 => Ok(vk::STD_VIDEO_H264_PROFILE_IDC_HIGH_10),
        122 => Ok(vk::STD_VIDEO_H264_PROFILE_IDC_HIGH_422),
        244 => Ok(vk::STD_VIDEO_H264_PROFILE_IDC_HIGH_444_PREDICTIVE),
        _ => Err(format!("unsupported H.264 profile_idc {profile_idc}")),
    }
}

/// Map `cros_codecs_stateless::Level` (ITU-T integer values `9..=62`) to sequential Vulkan `StdVideoH264LevelIdc` (`0..=18`).
const fn map_level_idc(level: Level) -> vk::StdVideoH264LevelIdc {
    match level {
        Level::L1 => vk::STD_VIDEO_H264_LEVEL_IDC_1_0,
        Level::L1B | Level::L1_1 => vk::STD_VIDEO_H264_LEVEL_IDC_1_1,
        Level::L1_2 => vk::STD_VIDEO_H264_LEVEL_IDC_1_2,
        Level::L1_3 => vk::STD_VIDEO_H264_LEVEL_IDC_1_3,
        Level::L2_0 => vk::STD_VIDEO_H264_LEVEL_IDC_2_0,
        Level::L2_1 => vk::STD_VIDEO_H264_LEVEL_IDC_2_1,
        Level::L2_2 => vk::STD_VIDEO_H264_LEVEL_IDC_2_2,
        Level::L3 => vk::STD_VIDEO_H264_LEVEL_IDC_3_0,
        Level::L3_1 => vk::STD_VIDEO_H264_LEVEL_IDC_3_1,
        Level::L3_2 => vk::STD_VIDEO_H264_LEVEL_IDC_3_2,
        Level::L4 => vk::STD_VIDEO_H264_LEVEL_IDC_4_0,
        Level::L4_1 => vk::STD_VIDEO_H264_LEVEL_IDC_4_1,
        Level::L4_2 => vk::STD_VIDEO_H264_LEVEL_IDC_4_2,
        Level::L5 => vk::STD_VIDEO_H264_LEVEL_IDC_5_0,
        Level::L5_1 => vk::STD_VIDEO_H264_LEVEL_IDC_5_1,
        Level::L5_2 => vk::STD_VIDEO_H264_LEVEL_IDC_5_2,
        Level::L6 => vk::STD_VIDEO_H264_LEVEL_IDC_6_0,
        Level::L6_1 => vk::STD_VIDEO_H264_LEVEL_IDC_6_1,
        Level::L6_2 => vk::STD_VIDEO_H264_LEVEL_IDC_6_2,
    }
}

fn map_std_chroma_format(chroma_format_idc: u8) -> Result<vk::StdVideoH264ChromaFormatIdc, String> {
    match chroma_format_idc {
        0 => Ok(vk::STD_VIDEO_H264_CHROMA_FORMAT_IDC_MONOCHROME),
        1 => Ok(vk::STD_VIDEO_H264_CHROMA_FORMAT_IDC_420),
        2 => Ok(vk::STD_VIDEO_H264_CHROMA_FORMAT_IDC_422),
        3 => Ok(vk::STD_VIDEO_H264_CHROMA_FORMAT_IDC_444),
        _ => Err(format!("invalid H.264 chroma_format_idc {chroma_format_idc}")),
    }
}

fn map_chroma_subsampling(chroma_format_idc: u8) -> Result<vk::VkFlags, String> {
    match chroma_format_idc {
        0 => Ok(vk::VK_VIDEO_CHROMA_SUBSAMPLING_MONOCHROME_BIT_KHR),
        1 => Ok(vk::VK_VIDEO_CHROMA_SUBSAMPLING_420_BIT_KHR),
        2 => Ok(vk::VK_VIDEO_CHROMA_SUBSAMPLING_422_BIT_KHR),
        3 => Ok(vk::VK_VIDEO_CHROMA_SUBSAMPLING_444_BIT_KHR),
        _ => Err(format!("unsupported H.264 chroma_format_idc {chroma_format_idc}")),
    }
}

fn build_profile_spec(sps: &Sps) -> Result<VideoProfileSpec, String> {
    if sps.width() == 0 || sps.height() == 0 {
        return Err("H.264 SPS has zero coded dimensions".to_owned());
    }
    let profile_idc = map_profile_idc(sps.profile_idc, sps.constraint_set1_flag)?;
    let chroma_subsampling = map_chroma_subsampling(sps.chroma_format_idc)?;
    // Read luma and chroma bit depths independently per Vulkan Video specification.
    let luma_bit_depth = VideoProfileSpec::bit_depth_flag(sps.bit_depth_luma_minus8.saturating_add(8))?;
    let chroma_bit_depth = VideoProfileSpec::bit_depth_flag(sps.bit_depth_chroma_minus8.saturating_add(8))?;
    let picture_layout = if sps.frame_mbs_only_flag {
        vk::VK_VIDEO_DECODE_H264_PICTURE_LAYOUT_PROGRESSIVE_KHR as i32
    } else {
        vk::VK_VIDEO_DECODE_H264_PICTURE_LAYOUT_INTERLACED_INTERLEAVED_LINES_BIT_KHR as i32
    };
    Ok(VideoProfileSpec {
        codec: CodecProfile::H264 { profile_idc, picture_layout },
        chroma_subsampling,
        luma_bit_depth,
        chroma_bit_depth,
    })
}

fn validate_sequence_against_caps(sps: &Sps, caps: &SessionCaps) -> Result<SequenceKey, String> {
    let coded_w = sps.width();
    let coded_h = sps.height();
    if coded_w < caps.min_coded_extent.width || coded_h < caps.min_coded_extent.height {
        return Err(format!(
            "H.264 coded extent {coded_w}x{coded_h} below GPU min {}x{}",
            caps.min_coded_extent.width, caps.min_coded_extent.height
        ));
    }
    let backed_w = align_up(coded_w, caps.picture_access_granularity.width);
    let backed_h = align_up(coded_h, caps.picture_access_granularity.height);
    if backed_w > caps.max_coded_extent.width || backed_h > caps.max_coded_extent.height {
        return Err(format!(
            "H.264 coded extent {backed_w}x{backed_h} exceeds GPU max {}x{}",
            caps.max_coded_extent.width, caps.max_coded_extent.height
        ));
    }

    if caps.max_dpb_slots < 2 || caps.max_active_refs == 0 {
        return Err(format!(
            "H.264 GPU caps insufficient (maxDpbSlots={}, maxActiveRefs={})",
            caps.max_dpb_slots, caps.max_active_refs
        ));
    }
    let min_required_refs = u32::from(sps.max_num_ref_frames);
    if min_required_refs > caps.max_active_refs || min_required_refs + 1 > caps.max_dpb_slots {
        return Err(format!(
            "H.264 max_num_ref_frames={min_required_refs} exceeds GPU caps (maxDpbSlots={}, maxActiveRefs={})",
            caps.max_dpb_slots, caps.max_active_refs
        ));
    }

    // Reserve `max_dpb_frames + 1` slots (`+1` mandatory setup/reconstruct slot per VUID-08376),
    // clamped to the driver's `max_dpb_slots` ceiling (at least `min_required_refs + 1`).
    // VUID-VkVideoSessionCreateInfoKHR-maxDpbSlots-04850: `maxActiveReferencePictures` MUST be >= 1
    // whenever `maxDpbSlots > 0` (covers all-intra streams with `max_num_ref_frames == 0`).
    let want_dpb_frames = sps.max_dpb_frames().max(usize::from(sps.max_num_ref_frames)) as u32;
    let max_slots = caps.max_dpb_slots.min(64);
    let dpb_slots = want_dpb_frames.saturating_add(1).clamp(2, max_slots);
    let max_active_refs = want_dpb_frames.max(1).min(caps.max_active_refs).min(dpb_slots);

    Ok(SequenceKey { profile: caps.effective_profile, coded_w, coded_h, dpb_slots, max_active_refs })
}

const fn decoded_format_for_sps(chroma_format_idc: u8, bit_depth: u8) -> DecodedFormat {
    match (chroma_format_idc, bit_depth) {
        (2, 10) => DecodedFormat::I210,
        (2, 12) => DecodedFormat::I212,
        (2, _) => DecodedFormat::I422,
        (3, 10) => DecodedFormat::I410,
        (3, 12) => DecodedFormat::I412,
        (3, _) => DecodedFormat::I444,
        (_, 10) => DecodedFormat::I010,
        (_, 12) => DecodedFormat::I012,
        _ => DecodedFormat::NV12,
    }
}

/// Compute exact visible display crop `(x, y, w, h)` directly from SPS crop offsets
/// and chroma subsampling units, clamping invalid overspecified crops back to the full frame.
fn compute_crop_rect(sps: &Sps) -> (u32, u32, u32, u32) {
    let coded_w = sps.width();
    let coded_h = sps.height();
    if !sps.frame_cropping_flag {
        return (0, 0, coded_w, coded_h);
    }
    let chroma_array_type = sps.chroma_array_type();
    let (sub_w, sub_h) = match chroma_array_type {
        1 => (2u32, 2u32),
        2 => (2u32, 1u32),
        _ => (1u32, 1u32),
    };
    let frame_mul = 2 - u32::from(sps.frame_mbs_only_flag);
    let (unit_x, unit_y) = if chroma_array_type == 0 { (1, frame_mul) } else { (sub_w, sub_h * frame_mul) };
    let left = sps.frame_crop_left_offset.saturating_mul(unit_x);
    let right = sps.frame_crop_right_offset.saturating_mul(unit_x);
    let top = sps.frame_crop_top_offset.saturating_mul(unit_y);
    let bottom = sps.frame_crop_bottom_offset.saturating_mul(unit_y);
    if left.saturating_add(right) >= coded_w || top.saturating_add(bottom) >= coded_h {
        return (0, 0, coded_w, coded_h);
    }
    (left, top, coded_w - left - right, coded_h - top - bottom)
}

fn extract_color_meta(sps: &Sps) -> ColorMeta {
    let (crop_x, crop_y, crop_w, crop_h) = compute_crop_rect(sps);
    let (sub_x, sub_y) = match sps.chroma_format_idc {
        0 | 3 => (1, 1),
        2 => (2, 1),
        _ => (2, 2),
    };
    let bit_depth = sps.bit_depth_luma_minus8.saturating_add(8);
    let vui = &sps.vui_parameters;
    let sig_present = sps.vui_parameters_present_flag && vui.video_signal_type_present_flag;
    let full_range = sig_present && vui.video_full_range_flag;
    let matrix = if sps.chroma_format_idc == 0 {
        ColorMatrix::Mono
    } else if sig_present && vui.colour_description_present_flag {
        ColorMatrix::from_h273(vui.matrix_coefficients, crop_h)
    } else {
        ColorMatrix::from_h273(2, crop_h)
    };
    let siting = if sps.vui_parameters_present_flag && vui.chroma_loc_info_present_flag {
        match vui.chroma_sample_loc_type_top_field {
            1 => ChromaSiting::Center,
            2 => ChromaSiting::TopLeft,
            _ => ChromaSiting::Left,
        }
    } else {
        ChromaSiting::Left
    };
    ColorMeta { crop_x, crop_y, crop_w, crop_h, sub_x, sub_y, bit_depth, full_range, matrix, siting }
}

fn build_picture_info(
    pic: &PictureData,
    sps: &Sps,
    pps: &Pps,
    is_intra: bool,
) -> vk::StdVideoDecodeH264PictureInfo {
    let is_field = pic.field != Field::Frame;
    let (is_idr, idr_pic_id) = match pic.is_idr {
        IsIdr::Yes { idr_pic_id } => (true, idr_pic_id),
        IsIdr::No => (false, 0),
    };
    let flags = vk::StdVideoDecodeH264PictureInfoFlags::default()
        .with_field_pic_flag(is_field)
        .with_is_intra(is_intra)
        .with_IdrPicFlag(is_idr)
        .with_bottom_field_flag(pic.field == Field::Bottom)
        .with_is_reference(pic.nal_ref_idc != 0)
        .with_complementary_field_pair(is_field && pic.is_second_field());

    let poc = match pic.field {
        Field::Frame => [pic.top_field_order_cnt, pic.bottom_field_order_cnt],
        Field::Top => [pic.top_field_order_cnt, 0],
        Field::Bottom => [0, pic.bottom_field_order_cnt],
    };

    vk::StdVideoDecodeH264PictureInfo {
        flags,
        seq_parameter_set_id: sps.seq_parameter_set_id,
        pic_parameter_set_id: pps.pic_parameter_set_id,
        reserved1: 0,
        reserved2: 0,
        frame_num: pic.frame_num as u16,
        idr_pic_id,
        PicOrderCnt: poc,
    }
}

fn build_setup_ref_info(pic: &PictureData) -> vk::StdVideoDecodeH264ReferenceInfo {
    let (top_flag, bot_flag, poc) = match pic.field {
        Field::Frame => (false, false, [pic.top_field_order_cnt, pic.bottom_field_order_cnt]),
        Field::Top => (true, false, [pic.top_field_order_cnt, 0]),
        Field::Bottom => (false, true, [0, pic.bottom_field_order_cnt]),
    };
    let flags = vk::StdVideoDecodeH264ReferenceInfoFlags::default()
        .with_top_field_flag(top_flag)
        .with_bottom_field_flag(bot_flag)
        .with_used_for_long_term_reference(false)
        .with_is_non_existing(false);

    vk::StdVideoDecodeH264ReferenceInfo {
        flags,
        FrameNum: pic.frame_num as u16,
        reserved: 0,
        PicOrderCnt: poc,
    }
}

/// Pure-CPU snapshot of a single DPB entry used to build deduplicated Vulkan reference slots.
#[derive(Clone, Copy)]
struct DpbEntrySnapshot {
    slot_index: u32,
    coded_kind: CodedKind,
    coded_extent: vk::VkExtent2D,
    field: Field,
    is_long_term: bool,
    frame_num: u16,
    long_term_frame_idx: u16,
    top_poc: i32,
    bottom_poc: i32,
    other_top_poc: Option<i32>,
    other_bottom_poc: Option<i32>,
}

fn collect_dpb_refs(dpb: &Dpb<H264Handle>) -> Vec<PreparedRef> {
    let mut snaps = Vec::with_capacity(dpb.entries().len());
    for entry in dpb.entries() {
        // VUID-07172 / VUID-07151: skip non-existing frame_num gap entries (no GPU picture resource).
        let Some(handle) = entry.reference.as_ref() else {
            continue;
        };
        let pic = entry.pic.borrow();
        if pic.nonexisting || matches!(pic.reference(), Reference::None) {
            continue;
        }
        let (other_top_poc, other_bottom_poc) = match pic.other_field() {
            Some(other_rc) => {
                let other = other_rc.borrow();
                (Some(other.top_field_order_cnt), Some(other.bottom_field_order_cnt))
            }
            None => (None, None),
        };
        snaps.push(DpbEntrySnapshot {
            slot_index: handle.dpb_slot(),
            coded_kind: handle.coded_kind(),
            coded_extent: vk::VkExtent2D {
                width: handle.inner.coded_res.width,
                height: handle.inner.coded_res.height,
            },
            field: pic.field,
            is_long_term: matches!(pic.reference(), Reference::LongTerm),
            frame_num: pic.frame_num as u16,
            long_term_frame_idx: pic.long_term_frame_idx as u16,
            top_poc: pic.top_field_order_cnt,
            bottom_poc: pic.bottom_field_order_cnt,
            other_top_poc,
            other_bottom_poc,
        });
    }
    build_dpb_refs_from_snapshots(&snaps)
}

/// Deduplicate DPB snapshots by `slot_index` (`VUID-07264`), preserving frame vs field semantics
/// (`VUID-07260..07268`) even when `cros_codecs_stateless` splits MBAFF frames into two DPB entries.
fn build_dpb_refs_from_snapshots(snaps: &[DpbEntrySnapshot]) -> Vec<PreparedRef> {
    let mut out: Vec<PreparedRef> = Vec::with_capacity(snaps.len());
    for s in snaps {
        if let Some(existing) = out.iter_mut().find(|r| r.slot_index == s.slot_index) {
            // Merge second DPB entry sharing the same DPB slot (MBAFF split frame or field pair).
            let lt = existing.ref_info.flags.used_for_long_term_reference() || s.is_long_term;
            let mut flags = existing.ref_info.flags.with_used_for_long_term_reference(lt);
            if s.coded_kind != CodedKind::Frame {
                match s.field {
                    Field::Top => {
                        flags = flags.with_top_field_flag(true);
                        existing.ref_info.PicOrderCnt[0] = s.top_poc;
                    }
                    Field::Bottom => {
                        flags = flags.with_bottom_field_flag(true);
                        existing.ref_info.PicOrderCnt[1] = s.bottom_poc;
                    }
                    Field::Frame => {}
                }
            } else {
                // MBAFF frame split into Top + Bottom entries: keep (0, 0) flags and merge both POCs.
                match s.field {
                    Field::Top => existing.ref_info.PicOrderCnt[0] = s.top_poc,
                    Field::Bottom => existing.ref_info.PicOrderCnt[1] = s.bottom_poc,
                    Field::Frame => {
                        existing.ref_info.PicOrderCnt = [s.top_poc, s.bottom_poc];
                    }
                }
            }
            existing.ref_info.flags = flags;
            if lt {
                existing.ref_info.FrameNum = s.long_term_frame_idx;
            }
            continue;
        }

        let (top_flag, bot_flag, poc) = if s.coded_kind == CodedKind::Frame {
            // VUID-07266: frame-coded pictures MUST emit (0, 0), even when split for MBAFF.
            let poc = match s.field {
                Field::Frame => [s.top_poc, s.bottom_poc],
                Field::Top => [s.top_poc, s.other_bottom_poc.unwrap_or(s.bottom_poc)],
                Field::Bottom => [s.other_top_poc.unwrap_or(s.top_poc), s.bottom_poc],
            };
            (false, false, poc)
        } else {
            match s.field {
                Field::Top => (true, false, [s.top_poc, s.other_bottom_poc.unwrap_or(0)]),
                Field::Bottom => (false, true, [s.other_top_poc.unwrap_or(0), s.bottom_poc]),
                Field::Frame => (false, false, [s.top_poc, s.bottom_poc]),
            }
        };

        let frame_num = if s.is_long_term { s.long_term_frame_idx } else { s.frame_num };
        let flags = vk::StdVideoDecodeH264ReferenceInfoFlags::default()
            .with_top_field_flag(top_flag)
            .with_bottom_field_flag(bot_flag)
            .with_used_for_long_term_reference(s.is_long_term)
            .with_is_non_existing(false);

        out.push(PreparedRef {
            slot_index: s.slot_index,
            coded_extent: s.coded_extent,
            ref_info: vk::StdVideoDecodeH264ReferenceInfo {
                flags,
                FrameNum: frame_num,
                reserved: 0,
                PicOrderCnt: poc,
            },
        });
    }
    out
}

/// Append `[0x00, 0x00, 0x01]` + raw slice NALU bytes to `bitstream` and record its byte offset.
fn append_annexb_slice(
    bitstream: &mut Vec<u8>,
    slice_offsets: &mut Vec<u32>,
    slice_nalu_without_start_code: &[u8],
) -> Result<(), String> {
    let off =
        u32::try_from(bitstream.len()).map_err(|_| "H.264 picture bitstream exceeds 4 GiB".to_owned())?;
    slice_offsets.push(off);
    bitstream.reserve(ANNEXB_START_CODE.len() + slice_nalu_without_start_code.len());
    bitstream.extend_from_slice(&ANNEXB_START_CODE);
    bitstream.extend_from_slice(slice_nalu_without_start_code);
    Ok(())
}

/// Locate the start of the next Annex-B start code (`00 00 01` or `00 00 00 01`) in `data`.
fn next_start_code_offset(data: &[u8]) -> Option<usize> {
    let pos = data.windows(3).position(|w| w == ANNEXB_START_CODE)?;
    Some(if pos > 0 && data[pos - 1] == 0x00 { pos - 1 } else { pos })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cros_codecs_stateless::codec::h264::parser::{Parser, Profile, SpsBuilder};

    fn make_caps(max_w: u32, max_h: u32, max_dpb_slots: u32, max_active_refs: u32) -> SessionCaps {
        SessionCaps {
            effective_profile: VideoProfileSpec {
                codec: CodecProfile::H264 {
                    profile_idc: vk::STD_VIDEO_H264_PROFILE_IDC_HIGH,
                    picture_layout: vk::VK_VIDEO_DECODE_H264_PICTURE_LAYOUT_PROGRESSIVE_KHR as i32,
                },
                chroma_subsampling: vk::VK_VIDEO_CHROMA_SUBSAMPLING_420_BIT_KHR,
                luma_bit_depth: vk::VK_VIDEO_COMPONENT_BIT_DEPTH_8_BIT_KHR,
                chroma_bit_depth: vk::VK_VIDEO_COMPONENT_BIT_DEPTH_8_BIT_KHR,
            },
            dpb_coincide: true,
            dpb_distinct: false,
            separate_reference_images: true,
            picture_access_granularity: vk::VkExtent2D { width: 16, height: 16 },
            min_coded_extent: vk::VkExtent2D { width: 48, height: 64 },
            max_coded_extent: vk::VkExtent2D { width: max_w, height: max_h },
            min_bitstream_offset_align: 256,
            min_bitstream_size_align: 256,
            max_dpb_slots,
            max_active_refs,
            dpb_format: vk::VK_FORMAT_G8_B8R8_2PLANE_420_UNORM,
            dst_format: vk::VK_FORMAT_G8_B8R8_2PLANE_420_UNORM,
            dpb_supports_sampled: true,
            dst_supports_sampled: true,
            film_grain_supported: false,
            use_distinct: false,
            use_layered_dpb: false,
        }
    }

    #[test]
    fn profile_and_level_mapping_cover_all_spec_values() {
        assert_eq!(map_profile_idc(66, false).unwrap(), vk::STD_VIDEO_H264_PROFILE_IDC_BASELINE);
        assert_eq!(map_profile_idc(77, false).unwrap(), vk::STD_VIDEO_H264_PROFILE_IDC_MAIN);
        assert_eq!(map_profile_idc(88, true).unwrap(), vk::STD_VIDEO_H264_PROFILE_IDC_MAIN);
        assert!(map_profile_idc(88, false).is_err());
        assert_eq!(map_profile_idc(100, false).unwrap(), vk::STD_VIDEO_H264_PROFILE_IDC_HIGH);
        assert_eq!(map_profile_idc(110, false).unwrap(), vk::STD_VIDEO_H264_PROFILE_IDC_HIGH_10);
        assert_eq!(map_profile_idc(122, false).unwrap(), vk::STD_VIDEO_H264_PROFILE_IDC_HIGH_422);
        assert_eq!(map_profile_idc(244, false).unwrap(), vk::STD_VIDEO_H264_PROFILE_IDC_HIGH_444_PREDICTIVE);
        assert!(map_profile_idc(44, false).is_err());

        // Vulkan StdVideoH264LevelIdc is sequential 0..=18, NOT ITU-T integers 9..=62.
        let pairs = [
            (Level::L1, 0),
            (Level::L1B, 1),
            (Level::L1_1, 1),
            (Level::L1_2, 2),
            (Level::L1_3, 3),
            (Level::L2_0, 4),
            (Level::L2_1, 5),
            (Level::L2_2, 6),
            (Level::L3, 7),
            (Level::L3_1, 8),
            (Level::L3_2, 9),
            (Level::L4, 10),
            (Level::L4_1, 11),
            (Level::L4_2, 12),
            (Level::L5, 13),
            (Level::L5_1, 14),
            (Level::L5_2, 15),
            (Level::L6, 16),
            (Level::L6_1, 17),
            (Level::L6_2, 18),
        ];
        for (lvl, want) in pairs {
            assert_eq!(map_level_idc(lvl), want, "level {lvl:?}");
        }
    }

    #[test]
    fn independent_luma_chroma_bit_depth_and_interlaced_layout() {
        let sps = Sps {
            profile_idc: 110,
            chroma_format_idc: 1,
            bit_depth_luma_minus8: 2,   // 10-bit luma
            bit_depth_chroma_minus8: 0, // 8-bit chroma
            pic_width_in_mbs_minus1: 119,
            pic_height_in_map_units_minus1: 33, // 34 * 16 * 2 = 1088 interlaced
            frame_mbs_only_flag: false,
            ..Default::default()
        };

        let spec = build_profile_spec(&sps).unwrap();
        assert_eq!(spec.luma_bit_depth, vk::VK_VIDEO_COMPONENT_BIT_DEPTH_10_BIT_KHR);
        assert_eq!(spec.chroma_bit_depth, vk::VK_VIDEO_COMPONENT_BIT_DEPTH_8_BIT_KHR);
        assert_eq!(
            spec.codec,
            CodecProfile::H264 {
                profile_idc: vk::STD_VIDEO_H264_PROFILE_IDC_HIGH_10,
                picture_layout: vk::VK_VIDEO_DECODE_H264_PICTURE_LAYOUT_INTERLACED_INTERLEAVED_LINES_BIT_KHR
                    as i32,
            }
        );

        // Raw pic_height_in_map_units_minus1 MUST NOT be doubled for interlaced frames.
        let payload = SpsPayload::from_sps(&sps).unwrap();
        let mat = payload.materialize();
        assert_eq!(mat.std_sps.pic_height_in_map_units_minus1, 33);
        assert_eq!(mat.std_sps.bit_depth_luma_minus8, 2);
        assert_eq!(mat.std_sps.bit_depth_chroma_minus8, 0);
    }

    #[test]
    fn scaling_lists_preserve_zigzag_order_and_exact_present_masks() {
        let mut sps = Sps {
            profile_idc: 100,
            chroma_format_idc: 1,
            frame_mbs_only_flag: true,
            pic_width_in_mbs_minus1: 3,
            pic_height_in_map_units_minus1: 3,
            seq_scaling_matrix_present_flag: true,
            ..Default::default()
        };
        for (i, dst) in sps.scaling_lists_4x4[0].iter_mut().enumerate() {
            *dst = (i as u8) + 10;
        }
        for (i, dst) in sps.scaling_lists_8x8[1].iter_mut().enumerate() {
            *dst = (i as u8) + 20;
        }

        let sps_payload = SpsPayload::from_sps(&sps).unwrap();
        let mat_sps = sps_payload.materialize();
        assert!(!mat_sps.std_sps.pScalingLists.is_null());
        // SAFETY: pointer points to `mat_sps.scaling` live on stack.
        let sl = unsafe { &*mat_sps.std_sps.pScalingLists };
        assert_eq!(sl.scaling_list_present_mask, 0x00FF);
        assert_eq!(sl.use_default_scaling_matrix_mask, 0);
        // 1:1 zigzag order (NOT raster-permuted).
        assert_eq!(sl.ScalingList4x4[0], sps.scaling_lists_4x4[0]);
        assert_eq!(sl.ScalingList8x8[1], sps.scaling_lists_8x8[1]);

        // SPS 4:4:4 sets all 12 bits (0x0FFF).
        sps.chroma_format_idc = 3;
        let sps_444 = SpsPayload::from_sps(&sps).unwrap();
        assert_eq!(sps_444.scaling_lists.as_ref().unwrap().present_mask, 0x0FFF);

        // PPS with `transform_8x8_mode_flag = false` MUST mask off bits 6..11 (0x003F).
        let sps_rc = Rc::new(sps);
        let mut pps = Pps {
            pic_parameter_set_id: 2,
            seq_parameter_set_id: 0,
            entropy_coding_mode_flag: true,
            bottom_field_pic_order_in_frame_present_flag: false,
            num_slice_groups_minus1: 0,
            num_ref_idx_l0_default_active_minus1: 3,
            num_ref_idx_l1_default_active_minus1: 1,
            weighted_pred_flag: true,
            weighted_bipred_idc: 2,
            pic_init_qp_minus26: -4,
            pic_init_qs_minus26: 0,
            chroma_qp_index_offset: -2,
            deblocking_filter_control_present_flag: true,
            constrained_intra_pred_flag: false,
            redundant_pic_cnt_present_flag: false,
            transform_8x8_mode_flag: false,
            pic_scaling_matrix_present_flag: true,
            scaling_lists_4x4: [[16; 16]; 6],
            scaling_lists_8x8: [[0; 64]; 6],
            second_chroma_qp_index_offset: -2,
            sps: Rc::clone(&sps_rc),
        };
        let pps_no8 = PpsPayload::from_pps(&pps);
        assert_eq!(pps_no8.scaling_lists.as_ref().unwrap().present_mask, 0x003F);

        pps.transform_8x8_mode_flag = true;
        let pps_444 = PpsPayload::from_pps(&pps);
        assert_eq!(pps_444.scaling_lists.as_ref().unwrap().present_mask, 0x0FFF);
    }

    #[test]
    fn crop_rect_handles_nonzero_crop_left_and_interlaced() {
        // 1920x1088 coded with left=4px (offset=2), right=6px (offset=3), top=2px (offset=1), bottom=8px (offset=4).
        let mut sps = Sps {
            chroma_format_idc: 1,
            frame_mbs_only_flag: true,
            pic_width_in_mbs_minus1: 119,       // 1920
            pic_height_in_map_units_minus1: 67, // 1088
            frame_cropping_flag: true,
            frame_crop_left_offset: 2,
            frame_crop_right_offset: 3,
            frame_crop_top_offset: 1,
            frame_crop_bottom_offset: 4,
            ..Default::default()
        };

        // Visible width is 1920 - 4 - 6 = 1910, height is 1088 - 2 - 8 = 1078.
        assert_eq!(compute_crop_rect(&sps), (4, 2, 1910, 1078));

        // Interlaced 4:2:0 doubles crop_unit_y (4px per unit).
        sps.frame_mbs_only_flag = false;
        sps.pic_height_in_map_units_minus1 = 33; // 34 * 16 * 2 = 1088
        sps.frame_crop_top_offset = 1; // 4px
        sps.frame_crop_bottom_offset = 2; // 8px
        assert_eq!(compute_crop_rect(&sps), (4, 4, 1910, 1076));
    }

    #[test]
    fn vui_hrd_and_color_meta_mapping() {
        let mut sps = Sps {
            profile_idc: 100,
            level_idc: Level::L1B,
            chroma_format_idc: 1,
            frame_mbs_only_flag: true,
            pic_width_in_mbs_minus1: 79,        // 1280
            pic_height_in_map_units_minus1: 44, // 720
            pic_order_cnt_type: 1,
            num_ref_frames_in_pic_order_cnt_cycle: 2,
            vui_parameters_present_flag: true,
            ..Default::default()
        };
        sps.offset_for_ref_frame[0] = 2;
        sps.offset_for_ref_frame[1] = -2;
        sps.vui_parameters.video_signal_type_present_flag = true;
        sps.vui_parameters.video_full_range_flag = true;
        sps.vui_parameters.colour_description_present_flag = true;
        sps.vui_parameters.matrix_coefficients = 9; // BT.2020
        sps.vui_parameters.chroma_loc_info_present_flag = true;
        sps.vui_parameters.chroma_sample_loc_type_top_field = 2; // TopLeft
        sps.vui_parameters.vcl_hrd_parameters_present_flag = true;
        sps.vui_parameters.vcl_hrd_parameters.cpb_cnt_minus1 = 0;
        sps.vui_parameters.vcl_hrd_parameters.cbr_flag[0] = true;
        sps.vui_parameters.vcl_hrd_parameters.time_offset_length = 24;

        let payload = SpsPayload::from_sps(&sps).unwrap();
        let mat = payload.materialize();
        assert!(!mat.std_sps.pOffsetForRefFrame.is_null());
        assert!(!mat.std_sps.pSequenceParameterSetVui.is_null());
        // SAFETY: pointers refer to fields inside `mat`.
        unsafe {
            assert_eq!(*mat.std_sps.pOffsetForRefFrame, 2);
            assert_eq!(*mat.std_sps.pOffsetForRefFrame.add(1), -2);
            let vui = &*mat.std_sps.pSequenceParameterSetVui;
            assert!(vui.flags.color_description_present_flag());
            assert!(vui.flags.video_full_range_flag());
            assert!(vui.flags.vcl_hrd_parameters_present_flag());
            assert!(!vui.pHrdParameters.is_null());
            let hrd = &*vui.pHrdParameters;
            assert_eq!(hrd.cbr_flag[0], 1);
            assert_eq!(hrd.time_offset_length, 24);
        }

        let meta = extract_color_meta(&sps);
        assert!(meta.full_range);
        assert_eq!(meta.matrix, ColorMatrix::Bt2020);
        assert_eq!(meta.siting, ChromaSiting::TopLeft);
    }

    #[test]
    fn dpb_ref_dedup_handles_mbaff_split_frames_long_term_and_field_pairs() {
        let ext = vk::VkExtent2D { width: 1920, height: 1088 };
        let snaps = [
            // MBAFF split frame sharing slot 2: MUST keep (top=false, bottom=false) per VUID-07266.
            DpbEntrySnapshot {
                slot_index: 2,
                coded_kind: CodedKind::Frame,
                coded_extent: ext,
                field: Field::Top,
                is_long_term: false,
                frame_num: 10,
                long_term_frame_idx: 0,
                top_poc: 20,
                bottom_poc: 0,
                other_top_poc: None,
                other_bottom_poc: Some(21),
            },
            DpbEntrySnapshot {
                slot_index: 2,
                coded_kind: CodedKind::Frame,
                coded_extent: ext,
                field: Field::Bottom,
                is_long_term: false,
                frame_num: 10,
                long_term_frame_idx: 0,
                top_poc: 0,
                bottom_poc: 21,
                other_top_poc: Some(20),
                other_bottom_poc: None,
            },
            // Long-term progressive frame: FrameNum MUST use long_term_frame_idx (3), NOT frame_num (99).
            DpbEntrySnapshot {
                slot_index: 4,
                coded_kind: CodedKind::Frame,
                coded_extent: ext,
                field: Field::Frame,
                is_long_term: true,
                frame_num: 99,
                long_term_frame_idx: 3,
                top_poc: 8,
                bottom_poc: 8,
                other_top_poc: None,
                other_bottom_poc: None,
            },
            // PAFF complementary field pair sharing slot 5: both fields are refs -> (top=true, bot=true).
            DpbEntrySnapshot {
                slot_index: 5,
                coded_kind: CodedKind::FieldPair,
                coded_extent: ext,
                field: Field::Top,
                is_long_term: false,
                frame_num: 11,
                long_term_frame_idx: 0,
                top_poc: 22,
                bottom_poc: 0,
                other_top_poc: None,
                other_bottom_poc: Some(23),
            },
            DpbEntrySnapshot {
                slot_index: 5,
                coded_kind: CodedKind::FieldPair,
                coded_extent: ext,
                field: Field::Bottom,
                is_long_term: false,
                frame_num: 11,
                long_term_frame_idx: 0,
                top_poc: 0,
                bottom_poc: 23,
                other_top_poc: Some(22),
                other_bottom_poc: None,
            },
            // Unpaired bottom field on slot 6: (top=false, bot=true).
            DpbEntrySnapshot {
                slot_index: 6,
                coded_kind: CodedKind::BottomField,
                coded_extent: ext,
                field: Field::Bottom,
                is_long_term: false,
                frame_num: 12,
                long_term_frame_idx: 0,
                top_poc: 0,
                bottom_poc: 25,
                other_top_poc: None,
                other_bottom_poc: None,
            },
        ];

        let refs = build_dpb_refs_from_snapshots(&snaps);
        assert_eq!(refs.len(), 4);

        // Slot 2 (MBAFF frame): (0, 0), FrameNum=10, POC=[20, 21].
        assert_eq!(refs[0].slot_index, 2);
        assert!(!refs[0].ref_info.flags.top_field_flag());
        assert!(!refs[0].ref_info.flags.bottom_field_flag());
        assert!(!refs[0].ref_info.flags.used_for_long_term_reference());
        assert_eq!(refs[0].ref_info.FrameNum, 10);
        assert_eq!(refs[0].ref_info.PicOrderCnt, [20, 21]);

        // Slot 4 (long-term frame): FrameNum=3 (long_term_frame_idx).
        assert_eq!(refs[1].slot_index, 4);
        assert!(refs[1].ref_info.flags.used_for_long_term_reference());
        assert_eq!(refs[1].ref_info.FrameNum, 3);

        // Slot 5 (field pair): (1, 1), POC=[22, 23].
        assert_eq!(refs[2].slot_index, 5);
        assert!(refs[2].ref_info.flags.top_field_flag());
        assert!(refs[2].ref_info.flags.bottom_field_flag());
        assert_eq!(refs[2].ref_info.PicOrderCnt, [22, 23]);

        // Slot 6 (unpaired bottom field): (0, 1), POC=[0, 25].
        assert_eq!(refs[3].slot_index, 6);
        assert!(!refs[3].ref_info.flags.top_field_flag());
        assert!(refs[3].ref_info.flags.bottom_field_flag());
        assert_eq!(refs[3].ref_info.PicOrderCnt, [0, 25]);
    }

    #[test]
    fn annexb_slice_framing_and_start_code_scanning() {
        let mut bs = Vec::new();
        let mut offs = Vec::new();
        append_annexb_slice(&mut bs, &mut offs, &[0x65, 0x88, 0x84]).unwrap();
        append_annexb_slice(&mut bs, &mut offs, &[0x65, 0x99]).unwrap();
        assert_eq!(offs, vec![0, 6]);
        assert_eq!(bs, vec![0, 0, 1, 0x65, 0x88, 0x84, 0, 0, 1, 0x65, 0x99]);

        assert_eq!(next_start_code_offset(&[0, 0, 1, 0x67]), Some(0));
        assert_eq!(next_start_code_offset(&[0, 0, 0, 1, 0x67]), Some(0));
        assert_eq!(next_start_code_offset(&[0, 0, 0, 0, 1, 0x67]), Some(1));
        assert_eq!(next_start_code_offset(&[0, 0, 0, 0]), None);
        assert_eq!(next_start_code_offset(&[]), None);
    }

    #[test]
    fn slot_pool_and_session_params_plan_transitions() {
        let pool = Arc::new(SlotPool::new(3));
        let l0 = pool.alloc().unwrap();
        let l1 = pool.alloc().unwrap();
        let l2 = pool.alloc().unwrap();
        assert_eq!((l0.slot, l1.slot, l2.slot), (0, 1, 2));
        assert!(pool.alloc().is_none());
        assert_eq!(pool.used_mask(), 0b111);

        let l1_clone = Arc::clone(&l1);
        drop(l1);
        assert_eq!(pool.used_mask(), 0b111); // Still pinned by clone.
        drop(l1_clone);
        assert_eq!(pool.used_mask(), 0b101);
        let l1_reused = pool.alloc().unwrap();
        assert_eq!(l1_reused.slot, 1);

        // SessionParamsCache state machine (CreateInitial -> Reuse -> Update -> RecreateAll).
        let sps0_rc = SpsBuilder::new()
            .seq_parameter_set_id(0)
            .profile_idc(Profile::High)
            .level_idc(Level::L4_1)
            .chroma_format_idc(1)
            .frame_mbs_only_flag(true)
            .resolution(1920, 1080)
            .build();
        let sps0 = SpsPayload::from_sps(&sps0_rc).unwrap();
        let mut sps0_mod = sps0.clone();
        sps0_mod.max_num_ref_frames = sps0.max_num_ref_frames.wrapping_add(1);
        let mut sps1 = sps0.clone();
        sps1.seq_parameter_set_id = 1;

        let pps0 = PpsPayload {
            flags: vk::StdVideoH264PpsFlags::default(),
            seq_parameter_set_id: 0,
            pic_parameter_set_id: 0,
            num_ref_idx_l0_default_active_minus1: 0,
            num_ref_idx_l1_default_active_minus1: 0,
            weighted_bipred_idc: 0,
            pic_init_qp_minus26: 0,
            pic_init_qs_minus26: 0,
            chroma_qp_index_offset: 0,
            second_chroma_qp_index_offset: 0,
            scaling_lists: None,
        };
        let mut pps1 = pps0.clone();
        pps1.pic_parameter_set_id = 1;

        let mut cache = SessionParamsCache::default();
        assert_eq!(cache.plan(&sps0, &pps0), ParamsAction::CreateInitial);

        // Simulate created handle with (sps0, pps0) cached.
        cache.handle = vk::VkVideoSessionParametersKHR(1);
        cache.sps.insert(0, sps0.clone());
        cache.pps.insert(0, pps0.clone());
        assert_eq!(cache.plan(&sps0, &pps0), ParamsAction::Reuse);
        assert_eq!(cache.plan(&sps1, &pps0), ParamsAction::Update { add_sps: true, add_pps: false });
        assert_eq!(cache.plan(&sps0, &pps1), ParamsAction::Update { add_sps: false, add_pps: true });
        assert_eq!(cache.plan(&sps0_mod, &pps0), ParamsAction::RecreateAll);
    }

    #[test]
    fn sequence_caps_validation_gates_8k_and_tiny_streams() {
        let sps_8k = SpsBuilder::new()
            .profile_idc(Profile::High)
            .level_idc(Level::L6)
            .chroma_format_idc(1)
            .frame_mbs_only_flag(true)
            .resolution(7680, 4320)
            .build();
        // 4K-capped GPU rejects 8K cleanly; 8K-capable GPU accepts it.
        assert!(validate_sequence_against_caps(&sps_8k, &make_caps(4096, 4096, 17, 16)).is_err());
        let ok_8k = validate_sequence_against_caps(&sps_8k, &make_caps(8192, 8192, 17, 16)).unwrap();
        assert_eq!((ok_8k.coded_w, ok_8k.coded_h), (7680, 4320));

        // 32x32 below minCodedExtent 48x64 rejects cleanly.
        let sps_tiny = SpsBuilder::new()
            .profile_idc(Profile::Baseline)
            .level_idc(Level::L1)
            .chroma_format_idc(1)
            .frame_mbs_only_flag(true)
            .resolution(32, 32)
            .build();
        assert!(validate_sequence_against_caps(&sps_tiny, &make_caps(8192, 8192, 17, 16)).is_err());

        // VUID-04850: all-intra stream (`max_num_ref_frames == 0`, `max_dpb_frames == 0`) must
        // request `max_active_refs >= 1` whenever `dpb_slots > 0`, and reject `max_active_refs == 0`.
        let sps_intra = Sps {
            profile_idc: 100,
            level_idc: Level::L1,
            chroma_format_idc: 1,
            frame_mbs_only_flag: true,
            pic_width_in_mbs_minus1: 119, // 1920x1088 -> max_dpb_mbs(396)/(120*68) == 0
            pic_height_in_map_units_minus1: 67,
            max_num_ref_frames: 0,
            ..Default::default()
        };
        assert_eq!(sps_intra.max_dpb_frames(), 0);
        let intra_key = validate_sequence_against_caps(&sps_intra, &make_caps(8192, 8192, 17, 16)).unwrap();
        assert!(intra_key.dpb_slots >= 2);
        assert!(intra_key.max_active_refs >= 1);
        assert!(validate_sequence_against_caps(&sps_intra, &make_caps(8192, 8192, 17, 0)).is_err());
        assert!(validate_sequence_against_caps(&sps_intra, &make_caps(8192, 8192, 1, 1)).is_err());
    }

    #[test]
    fn aux_lease_disarms_drop_after_immediate_release() {
        let tracker = Arc::new(AuxFreeTracker::new());

        // Displayed reference frame: `release_now` disarms `Drop` even while DPB still holds a clone.
        let lease_dpb = Arc::new(AuxLease::new(3, Arc::clone(&tracker)));
        let lease_display = Arc::clone(&lease_dpb);
        assert_eq!(lease_display.take_for_test(), 3);
        assert_eq!(lease_display.take_for_test(), NO_AUX_DST);
        drop(lease_display);
        drop(lease_dpb);
        assert_eq!(tracker.freed_mask.load(Ordering::Acquire), 0);

        // Undisplayed frame (e.g. unpaired field / reset): `Drop` marks slot for deferred free.
        let undisplayed = Arc::new(AuxLease::new(5, Arc::clone(&tracker)));
        drop(undisplayed);
        assert_eq!(tracker.freed_mask.load(Ordering::Acquire), 1u64 << 5);
    }

    #[test]
    fn parses_real_annexb_sps_pps_and_slice_into_valid_vk_structs() {
        // Minimal Annex-B 64x64 Baseline SPS + PPS + IDR slice from H.264 spec / x264.
        let bitstream: &[u8] = &[
            // SPS (64x64 Baseline L1.0, progressive, 4:2:0)
            0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xC0, 0x0A, 0xD9, 0x01, 0x11, 0xFE, 0xBF, 0x01, 0x10, 0x00,
            0x00, 0x03, 0x00, 0x10, 0x00, 0x00, 0x03, 0x03, 0x20, 0xF1, 0x42, 0x99,
            0x60, // PPS (id=0, sps=0, CAVLC)
            0x00, 0x00, 0x00, 0x01, 0x68, 0xCB, 0x8C, 0xB2,
        ];
        let mut parser = Parser::default();
        let mut cursor = std::io::Cursor::new(bitstream);
        let nalu1 = cros_codecs_stateless::codec::h264::parser::Nalu::next(&mut cursor).unwrap();
        let sps = Rc::clone(parser.parse_sps(&nalu1).unwrap());
        let nalu2 = cros_codecs_stateless::codec::h264::parser::Nalu::next(&mut cursor).unwrap();
        let pps = parser.parse_pps(&nalu2).unwrap();

        let sps_payload = SpsPayload::from_sps(&sps).unwrap();
        let pps_payload = PpsPayload::from_pps(pps);
        let mat_sps = sps_payload.materialize();
        let mat_pps = pps_payload.materialize();

        assert_eq!(mat_sps.std_sps.profile_idc, vk::STD_VIDEO_H264_PROFILE_IDC_BASELINE);
        assert_eq!(mat_sps.std_sps.level_idc, vk::STD_VIDEO_H264_LEVEL_IDC_1_0);
        assert_eq!(mat_sps.std_sps.seq_parameter_set_id, 0);
        assert!(mat_sps.std_sps.flags.frame_mbs_only_flag());
        assert_eq!(mat_pps.std_pps.pic_parameter_set_id, 0);
        assert_eq!(mat_pps.std_pps.seq_parameter_set_id, 0);
        assert!(!mat_pps.std_pps.flags.entropy_coding_mode_flag());

        // Verify `build_picture_info` & `build_setup_ref_info` across IDR frame, non-ref B-frame,
        // and top/bottom fields (verifying explicit `is_intra` overrides `PictureData::type_`).
        let mut idr_pic = PictureData::default();
        idr_pic.top_field_order_cnt = 0;
        idr_pic.bottom_field_order_cnt = 0;
        idr_pic.frame_num = 0;
        idr_pic.nal_ref_idc = 3;
        idr_pic.is_idr = IsIdr::Yes { idr_pic_id: 7 };
        idr_pic.field = Field::Frame;
        // `cros_codecs_stateless` leaves `idr_pic.type_` as `SliceType::P`, yet our `is_intra` param sets bit 1.
        assert_eq!(idr_pic.type_, SliceType::P);
        let vk_idr = build_picture_info(&idr_pic, &sps, pps, true);
        assert!(vk_idr.flags.is_intra());
        assert!(vk_idr.flags.IdrPicFlag());
        assert!(vk_idr.flags.is_reference());
        assert!(!vk_idr.flags.field_pic_flag());
        assert_eq!(vk_idr.idr_pic_id, 7);

        let setup_frame = build_setup_ref_info(&idr_pic);
        assert!(!setup_frame.flags.top_field_flag());
        assert!(!setup_frame.flags.bottom_field_flag());
        assert!(!setup_frame.flags.is_non_existing());

        let mut non_ref_b = PictureData::default();
        non_ref_b.top_field_order_cnt = 4;
        non_ref_b.bottom_field_order_cnt = 4;
        non_ref_b.frame_num = 2;
        non_ref_b.nal_ref_idc = 0;
        non_ref_b.is_idr = IsIdr::No;
        non_ref_b.field = Field::Frame;
        let vk_b = build_picture_info(&non_ref_b, &sps, pps, false);
        assert!(!vk_b.flags.is_intra());
        assert!(!vk_b.flags.IdrPicFlag());
        assert!(!vk_b.flags.is_reference());
        assert_eq!(vk_b.frame_num, 2);
        assert_eq!(vk_b.PicOrderCnt, [4, 4]);

        let mut bot_field = PictureData::default();
        bot_field.top_field_order_cnt = 99;
        bot_field.bottom_field_order_cnt = 11;
        bot_field.frame_num = 5;
        bot_field.nal_ref_idc = 2;
        bot_field.is_idr = IsIdr::No;
        bot_field.field = Field::Bottom;
        let vk_bot = build_picture_info(&bot_field, &sps, pps, false);
        assert!(vk_bot.flags.field_pic_flag());
        assert!(vk_bot.flags.bottom_field_flag());
        assert_eq!(vk_bot.PicOrderCnt, [0, 11]);
        let setup_bot = build_setup_ref_info(&bot_field);
        assert!(!setup_bot.flags.top_field_flag());
        assert!(setup_bot.flags.bottom_field_flag());
        assert_eq!(setup_bot.PicOrderCnt, [0, 11]);
    }
}
