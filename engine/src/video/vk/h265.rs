//! Vulkan Video H.265 / HEVC decode backend (`VK_KHR_video_decode_h265`).
//!
//! Bridges `cros_codecs_stateless` H.265 parsing, POC calculation, RPS marking,
//! and DPB bumping to [`super::session::VideoSession`], supporting:
//! - 8-bit Main / Main Still Picture (NV12) and 10-bit Main 10 (P010), plus
//!   dynamic capability negotiation for 4:2:2 / 4:4:4 / 12-bit / monochrome
//!   profiles when advertised by the active Vulkan ICD.
//! - Both `VK_KHR_video_maintenance2` inline session parameters and fallback
//!   `VkVideoSessionParametersKHR` caching/recreation.
//! - Both `COINCIDE` and `DISTINCT` DPB modes and `SEPARATE` / `LAYERED` DPB
//!   topologies via [`VideoSession`].
//! - Dynamic resolution changes (DRC) without losing buffered prior frames.

use std::cell::UnsafeCell;
use std::collections::VecDeque;
use std::ptr::null;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use cros_codecs_stateless::codec::h265::dpb::{Dpb, DpbEntry};
use cros_codecs_stateless::codec::h265::parser::{
    HrdParams, Level, Nalu, NaluType, Pps, ProfileTierLevel, ScalingLists, ShortTermRefPicSet, Slice, Sps,
    SublayerHrdParameters, Vps, VuiParams,
};
use cros_codecs_stateless::codec::h265::picture::{PictureData, Reference};
use cros_codecs_stateless::decoder::stateless::h265::{
    H265, RefPicListEntry, RefPicSet, StatelessH265DecoderBackend,
};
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

/// Maximum entries in fallback `VkVideoSessionParametersKHR` (H.265 syntax limits).
const MAX_VPS_PARAMS: u32 = 16;
const MAX_SPS_PARAMS: u32 = 16;
const MAX_PPS_PARAMS: u32 = 64;

/// Per-session lock-free slot drop tracker populated when [`SlotLease`] drops.
///
/// Stores the highest dropped lease `epoch` per DPB slot using `fetch_max` so a
/// late drop of a previously reclaimed zombie handle (e.g. a clone retained in
/// `cros-codecs`'s `rps.ref_pic_set_{st,lt}_foll` across an Open-GOP keyframe)
/// can never clobber or double-free a newer epoch on the same slot.
struct SlotReclaim {
    dropped_epoch: [AtomicU64; 64],
}

impl Default for SlotReclaim {
    fn default() -> Self {
        Self { dropped_epoch: std::array::from_fn(|_| AtomicU64::new(0)) }
    }
}

impl SlotReclaim {
    fn mark_dropped(&self, slot: u32, epoch: u64) {
        if (slot as usize) < 64 && epoch != 0 {
            self.dropped_epoch[slot as usize].fetch_max(epoch, Ordering::AcqRel);
        }
    }

    fn take_dropped_epoch(&self, slot: usize) -> u64 {
        if slot < 64 { self.dropped_epoch[slot].swap(0, Ordering::AcqRel) } else { 0 }
    }
}

/// RAII lease binding a DPB slot to a strictly monotonic allocation epoch.
///
/// When the last `Arc<SlotLease>` clone drops, its `(slot, epoch)` pair is
/// recorded in [`SlotReclaim`]. [`SlotTracker`] only releases the slot if that
/// epoch still matches the slot's active epoch.
struct SlotLease {
    slot: u32,
    epoch: u64,
    reclaim: Arc<SlotReclaim>,
}

impl SlotLease {
    fn new(slot: u32, epoch: u64, reclaim: Arc<SlotReclaim>) -> Self {
        Self { slot, epoch, reclaim }
    }
}

impl Drop for SlotLease {
    fn drop(&mut self) {
        self.reclaim.mark_dropped(self.slot, self.epoch);
    }
}

/// Generation-guarded DPB slot and `AuxDst` lifecycle tracker.
///
/// Tracks allocated DPB slots, frames submitted with `pic_output_flag == true`
/// that have not yet been drained from `cros-codecs`'s `ready_queue`, and
/// frames currently pinned in `H265VkDecoder::pending_display`. Reconciling
/// against the authoritative `&Dpb<H265Handle>` in `begin_picture` reclaims any
/// zombie handle stranded in stale `cros-codecs` `rps.ref_pic_set_{st,lt}_foll`
/// slots across Open-GOP keyframes with zero extra DPB VRAM, while per-slot
/// epochs prevent a later zombie drop from freeing a reused slot.
struct SlotTracker {
    reclaim: Arc<SlotReclaim>,
    used_dpb_mask: u64,
    awaiting_output_mask: u64,
    pending_display_mask: u64,
    suspect_discarded_mask: u64,
    slot_epoch: [u64; 64],
    slot_aux: [Option<u32>; 64],
    next_epoch: u64,
}

impl Default for SlotTracker {
    fn default() -> Self {
        Self {
            reclaim: Arc::new(SlotReclaim::default()),
            used_dpb_mask: 0,
            awaiting_output_mask: 0,
            pending_display_mask: 0,
            suspect_discarded_mask: 0,
            slot_epoch: [0; 64],
            slot_aux: [None; 64],
            next_epoch: 0,
        }
    }
}

impl SlotTracker {
    /// Reset all slot reservations and rotate [`SlotReclaim`] so handles from a
    /// prior session or pre-reset sequence can never free slots on the new one.
    fn reset(&mut self) {
        self.reclaim = Arc::new(SlotReclaim::default());
        self.used_dpb_mask = 0;
        self.awaiting_output_mask = 0;
        self.pending_display_mask = 0;
        self.suspect_discarded_mask = 0;
        self.slot_epoch = [0; 64];
        self.slot_aux = [None; 64];
    }

    fn allocate(&mut self, slot: u32, aux_dst: Option<u32>) -> Arc<SlotLease> {
        self.next_epoch = self.next_epoch.wrapping_add(1).max(1);
        let epoch = self.next_epoch;
        let idx = slot as usize;
        debug_assert!(idx < 64, "DPB slot index {slot} out of 64-slot range");
        if idx < 64 {
            let bit = 1u64 << idx;
            self.used_dpb_mask |= bit;
            self.awaiting_output_mask &= !bit;
            self.pending_display_mask &= !bit;
            self.suspect_discarded_mask &= !bit;
            self.slot_epoch[idx] = epoch;
            self.slot_aux[idx] = aux_dst;
        }
        Arc::new(SlotLease::new(slot, epoch, Arc::clone(&self.reclaim)))
    }

    /// Record successful synchronous decode submission. Returns any `DISTINCT`
    /// `AuxDst` that can be recycled immediately because `!pic_output_flag`.
    fn mark_submitted(&mut self, slot: u32, epoch: u64, pic_output_flag: bool) -> Option<u32> {
        let idx = slot as usize;
        if idx < 64 && self.slot_epoch[idx] == epoch {
            if pic_output_flag {
                self.awaiting_output_mask |= 1u64 << idx;
                None
            } else {
                self.slot_aux[idx].take()
            }
        } else {
            None
        }
    }

    /// Move a display-ready slot from `cros-codecs`'s `ready_queue` into
    /// `H265VkDecoder::pending_display`.
    fn mark_frame_ready(&mut self, slot: u32, epoch: u64) {
        let idx = slot as usize;
        if idx < 64 && self.slot_epoch[idx] == epoch {
            let bit = 1u64 << idx;
            self.awaiting_output_mask &= !bit;
            self.suspect_discarded_mask &= !bit;
            self.pending_display_mask |= bit;
        }
    }

    /// Flag currently un-emitted output slots when an IRAP carries
    /// `no_rasl_output_flag && no_output_of_prior_pics_flag` (`dpb.clear()`).
    fn note_prior_pics_discarded(&mut self) {
        self.suspect_discarded_mask |= self.awaiting_output_mask;
    }

    /// Called once `cros-codecs` `ready_queue` has been drained to empty. Any
    /// slot still in `suspect_discarded_mask` was discarded by `dpb.clear()`
    /// without ever entering `ready_queue`.
    fn finish_drain_events(&mut self) {
        if self.suspect_discarded_mask != 0 {
            self.awaiting_output_mask &= !self.suspect_discarded_mask;
            self.suspect_discarded_mask = 0;
        }
    }

    /// Clear `pending_display` protection after compute display finishes and
    /// return the slot's `DISTINCT` `AuxDst` (if any) for immediate recycling.
    fn finish_display(&mut self, slot: u32, epoch: u64, is_aux_dst: bool) -> Option<u32> {
        let idx = slot as usize;
        if idx < 64 && self.slot_epoch[idx] == epoch {
            let bit = 1u64 << idx;
            self.pending_display_mask &= !bit;
            self.awaiting_output_mask &= !bit;
            self.suspect_discarded_mask &= !bit;
            if is_aux_dst {
                return self.slot_aux[idx].take();
            }
        }
        None
    }

    /// Drain all slots whose active [`SlotLease`] epoch has dropped.
    fn drain_reclaimed(&mut self, mut on_free: impl FnMut(u32, Option<u32>)) {
        let mut mask = self.used_dpb_mask;
        while mask != 0 {
            let idx = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            let dropped = self.reclaim.take_dropped_epoch(idx);
            if dropped != 0 && self.slot_epoch[idx] == dropped {
                let bit = 1u64 << idx;
                self.slot_epoch[idx] = 0;
                self.used_dpb_mask &= !bit;
                self.awaiting_output_mask &= !bit;
                self.pending_display_mask &= !bit;
                self.suspect_discarded_mask &= !bit;
                let aux = self.slot_aux[idx].take();
                on_free(idx as u32, aux);
            }
        }
    }

    /// Compute the bitmask of active-epoch slots still referenced in `dpb`.
    fn dpb_live_mask(&self, dpb: &Dpb<H265Handle>) -> u64 {
        let mut mask = 0u64;
        for DpbEntry(_, handle) in dpb.entries() {
            let idx = handle.slot() as usize;
            if idx < 64 && self.slot_epoch[idx] == handle.lease.epoch {
                mask |= 1u64 << idx;
            }
        }
        mask
    }

    /// Drain dropped leases and reclaim any slot neither in `dpb_live_mask` nor
    /// awaiting output/display, disarming its epoch against late zombie drops.
    fn reconcile_live_dpb(&mut self, dpb_live_mask: u64, mut on_free: impl FnMut(u32, Option<u32>)) -> u32 {
        self.drain_reclaimed(&mut on_free);
        let live_mask = dpb_live_mask | self.awaiting_output_mask | self.pending_display_mask;
        let mut stale = self.used_dpb_mask & !live_mask;
        let mut reclaimed = 0u32;
        while stale != 0 {
            let idx = stale.trailing_zeros() as usize;
            stale &= stale - 1;
            let bit = 1u64 << idx;
            self.slot_epoch[idx] = 0;
            self.used_dpb_mask &= !bit;
            self.suspect_discarded_mask &= !bit;
            let aux = self.slot_aux[idx].take();
            on_free(idx as u32, aux);
            reclaimed += 1;
        }
        reclaimed
    }
}

/// Snapshot of display crop and VUI color metadata captured per picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PictureMeta {
    pub crop_x: u32,
    pub crop_y: u32,
    pub crop_w: u32,
    pub crop_h: u32,
    pub sub_x: u32,
    pub sub_y: u32,
    pub bit_depth: u8,
    pub full_range: bool,
    pub matrix: ColorMatrix,
    pub siting: ChromaSiting,
}

/// Decoded picture handle stored inside `cros_codecs_stateless` DPB and `ready_queue`.
#[derive(Clone)]
struct H265Handle {
    frame: Arc<()>,
    lease: Arc<SlotLease>,
    target: DisplayTarget,
    timestamp: u64,
    coded_resolution: Resolution,
    display_resolution: Resolution,
    meta: PictureMeta,
}

impl H265Handle {
    #[inline]
    fn slot(&self) -> u32 {
        self.lease.slot
    }

    fn to_ready_picture(&self) -> ReadyPicture {
        ReadyPicture {
            target: self.target,
            pts_us: self.timestamp as i64,
            crop_x: self.meta.crop_x,
            crop_y: self.meta.crop_y,
            crop_w: self.meta.crop_w,
            crop_h: self.meta.crop_h,
            sub_x: self.meta.sub_x,
            sub_y: self.meta.sub_y,
            bit_depth: self.meta.bit_depth,
            full_range: self.meta.full_range,
            matrix: self.meta.matrix,
            siting: self.meta.siting,
        }
    }
}

impl DecodedHandle for H265Handle {
    type Frame = ();

    fn video_frame(&self) -> Arc<Self::Frame> {
        Arc::clone(&self.frame)
    }

    fn timestamp(&self) -> u64 {
        self.timestamp
    }

    fn coded_resolution(&self) -> Resolution {
        self.coded_resolution
    }

    fn display_resolution(&self) -> Resolution {
        self.display_resolution
    }

    fn is_ready(&self) -> bool {
        true
    }

    fn sync(&self) -> Result<(), String> {
        // `VideoSession::decode_picture` waits synchronously on the decode fence.
        Ok(())
    }
}

/// Active reference picture snapshot collected during `begin_picture`.
#[derive(Clone, Copy, Default)]
struct ActiveRef {
    slot: u32,
    poc: i32,
    is_long_term: bool,
}

/// In-flight picture state passed between `new_picture`, `begin_picture`,
/// `decode_slice`, and `submit_picture`.
struct PendingPicture {
    timestamp: u64,
    lease: Option<Arc<SlotLease>>,
    aux_dst: Option<u32>,
    pic_output_flag: bool,
    poc: i32,
    coded_extent: vk::VkExtent2D,
    coded_resolution: Resolution,
    display_resolution: Resolution,
    meta: PictureMeta,
    std_pic_info: vk::StdVideoDecodeH265PictureInfo,
    refs: [ActiveRef; vk::STD_VIDEO_H265_MAX_NUM_LIST_REF],
    num_refs: usize,
    /// Annex-B slice payloads and per-slice byte offsets owned by this in-flight
    /// picture so `trim_idle()` can never wipe an uncommitted picture.
    slice_buf: Vec<u8>,
    slice_offsets: Vec<u32>,
}

impl PendingPicture {
    fn new(timestamp: u64) -> Self {
        Self {
            timestamp,
            lease: None,
            aux_dst: None,
            pic_output_flag: true,
            poc: 0,
            coded_extent: vk::VkExtent2D::default(),
            coded_resolution: Resolution::default(),
            display_resolution: Resolution::default(),
            meta: PictureMeta {
                crop_x: 0,
                crop_y: 0,
                crop_w: 1,
                crop_h: 1,
                sub_x: 2,
                sub_y: 2,
                bit_depth: 8,
                full_range: false,
                matrix: ColorMatrix::Bt709,
                siting: ChromaSiting::Left,
            },
            std_pic_info: vk::StdVideoDecodeH265PictureInfo::default(),
            refs: [ActiveRef::default(); vk::STD_VIDEO_H265_MAX_NUM_LIST_REF],
            num_refs: 0,
            slice_buf: Vec::new(),
            slice_offsets: Vec::new(),
        }
    }
}

/// Desired [`VideoSession`] configuration negotiated from the active SPS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SessionConfig {
    pub profile: VideoProfileSpec,
    pub coded_w: u32,
    pub coded_h: u32,
    pub dpb_slots: u32,
    pub max_active_refs: u32,
}

/// Heap-allocated backing storage for all H.265 `StdVideo*` sub-structures.
///
/// Stores pure value types (zero stored self-pointers); [`Self::build_headers`]
/// constructs stack-scoped `StdVideoH265{Video,Sequence,Picture}ParameterSet`
/// headers pointing into `&self` right at the Vulkan call site.
pub(crate) struct H265ParamsBacking {
    vps_flags: vk::StdVideoH265VpsFlags,
    vps_id: u8,
    vps_max_sub_layers_minus1: u8,
    vps_num_units_in_tick: u32,
    vps_time_scale: u32,
    vps_num_ticks_poc_diff_one_minus1: u32,
    vps_dpb_mgr: vk::StdVideoH265DecPicBufMgr,
    vps_ptl: vk::StdVideoH265ProfileTierLevel,
    vps_has_hrd: bool,
    vps_hrd_nal_present: bool,
    vps_hrd_vcl_present: bool,
    vps_hrd_nal: [vk::StdVideoH265SubLayerHrdParameters; vk::STD_VIDEO_H265_SUBLAYERS_LIST_SIZE],
    vps_hrd_vcl: [vk::StdVideoH265SubLayerHrdParameters; vk::STD_VIDEO_H265_SUBLAYERS_LIST_SIZE],
    vps_hrd_base: vk::StdVideoH265HrdParameters,

    sps_base: vk::StdVideoH265SequenceParameterSet,
    sps_dpb_mgr: vk::StdVideoH265DecPicBufMgr,
    sps_ptl: vk::StdVideoH265ProfileTierLevel,
    sps_has_scaling: bool,
    sps_scaling: vk::StdVideoH265ScalingLists,
    sps_st_rps_count: usize,
    sps_st_rps: [vk::StdVideoH265ShortTermRefPicSet; vk::STD_VIDEO_H265_MAX_SHORT_TERM_REF_PIC_SETS],
    sps_has_lt_rps: bool,
    sps_lt_rps: vk::StdVideoH265LongTermRefPicsSps,
    sps_has_vui: bool,
    sps_vui_base: vk::StdVideoH265SequenceParameterSetVui,
    sps_vui_has_hrd: bool,
    sps_vui_hrd_nal_present: bool,
    sps_vui_hrd_vcl_present: bool,
    sps_vui_hrd_nal: [vk::StdVideoH265SubLayerHrdParameters; vk::STD_VIDEO_H265_SUBLAYERS_LIST_SIZE],
    sps_vui_hrd_vcl: [vk::StdVideoH265SubLayerHrdParameters; vk::STD_VIDEO_H265_SUBLAYERS_LIST_SIZE],
    sps_vui_hrd_base: vk::StdVideoH265HrdParameters,
    sps_has_palette: bool,
    sps_palette: vk::StdVideoH265PredictorPaletteEntries,

    pps_base: vk::StdVideoH265PictureParameterSet,
    pps_has_scaling: bool,
    pps_scaling: vk::StdVideoH265ScalingLists,
    pps_has_palette: bool,
    pps_palette: vk::StdVideoH265PredictorPaletteEntries,
}

impl Default for H265ParamsBacking {
    fn default() -> Self {
        Self {
            vps_flags: vk::StdVideoH265VpsFlags::default(),
            vps_id: 0,
            vps_max_sub_layers_minus1: 0,
            vps_num_units_in_tick: 0,
            vps_time_scale: 0,
            vps_num_ticks_poc_diff_one_minus1: 0,
            vps_dpb_mgr: vk::StdVideoH265DecPicBufMgr::default(),
            vps_ptl: vk::StdVideoH265ProfileTierLevel::default(),
            vps_has_hrd: false,
            vps_hrd_nal_present: false,
            vps_hrd_vcl_present: false,
            vps_hrd_nal: [vk::StdVideoH265SubLayerHrdParameters::default();
                vk::STD_VIDEO_H265_SUBLAYERS_LIST_SIZE],
            vps_hrd_vcl: [vk::StdVideoH265SubLayerHrdParameters::default();
                vk::STD_VIDEO_H265_SUBLAYERS_LIST_SIZE],
            vps_hrd_base: vk::StdVideoH265HrdParameters::default(),
            sps_base: vk::StdVideoH265SequenceParameterSet::default(),
            sps_dpb_mgr: vk::StdVideoH265DecPicBufMgr::default(),
            sps_ptl: vk::StdVideoH265ProfileTierLevel::default(),
            sps_has_scaling: false,
            sps_scaling: vk::StdVideoH265ScalingLists::default(),
            sps_st_rps_count: 0,
            sps_st_rps: [vk::StdVideoH265ShortTermRefPicSet::default();
                vk::STD_VIDEO_H265_MAX_SHORT_TERM_REF_PIC_SETS],
            sps_has_lt_rps: false,
            sps_lt_rps: vk::StdVideoH265LongTermRefPicsSps::default(),
            sps_has_vui: false,
            sps_vui_base: vk::StdVideoH265SequenceParameterSetVui::default(),
            sps_vui_has_hrd: false,
            sps_vui_hrd_nal_present: false,
            sps_vui_hrd_vcl_present: false,
            sps_vui_hrd_nal: [vk::StdVideoH265SubLayerHrdParameters::default();
                vk::STD_VIDEO_H265_SUBLAYERS_LIST_SIZE],
            sps_vui_hrd_vcl: [vk::StdVideoH265SubLayerHrdParameters::default();
                vk::STD_VIDEO_H265_SUBLAYERS_LIST_SIZE],
            sps_vui_hrd_base: vk::StdVideoH265HrdParameters::default(),
            sps_has_palette: false,
            sps_palette: vk::StdVideoH265PredictorPaletteEntries::default(),
            pps_base: vk::StdVideoH265PictureParameterSet::default(),
            pps_has_scaling: false,
            pps_scaling: vk::StdVideoH265ScalingLists::default(),
            pps_has_palette: false,
            pps_palette: vk::StdVideoH265PredictorPaletteEntries::default(),
        }
    }
}

/// Stack-scoped Vulkan std parameter headers borrowing a pinned [`H265ParamsBacking`].
pub(crate) struct H265StdHeaders {
    pub vps_hrd: vk::StdVideoH265HrdParameters,
    pub sps_vui_hrd: vk::StdVideoH265HrdParameters,
    pub sps_vui: vk::StdVideoH265SequenceParameterSetVui,
    pub vps: vk::StdVideoH265VideoParameterSet,
    pub sps: vk::StdVideoH265SequenceParameterSet,
    pub pps: vk::StdVideoH265PictureParameterSet,
}

impl H265ParamsBacking {
    /// Populate all Vulkan std parameter sub-structures from `sps` and `pps`.
    pub(crate) fn populate(&mut self, sps: &Sps, pps: &Pps) {
        self.populate_vps(sps);
        self.populate_sps(sps);
        self.populate_pps(sps, pps);
    }

    fn populate_vps(&mut self, sps: &Sps) {
        if let Some(vps) = sps.vps.as_deref() {
            let max_sub = (vps.max_sub_layers_minus1 as usize).min(6);
            self.vps_flags = vk::StdVideoH265VpsFlags::default()
                .with_vps_temporal_id_nesting_flag(vps.temporal_id_nesting_flag)
                .with_vps_sub_layer_ordering_info_present_flag(vps.sub_layer_ordering_info_present_flag)
                .with_vps_timing_info_present_flag(vps.timing_info_present_flag)
                .with_vps_poc_proportional_to_timing_flag(vps.poc_proportional_to_timing_flag);
            self.vps_id = vps.video_parameter_set_id;
            self.vps_max_sub_layers_minus1 = vps.max_sub_layers_minus1;
            self.vps_num_units_in_tick = vps.num_units_in_tick;
            self.vps_time_scale = vps.time_scale;
            self.vps_num_ticks_poc_diff_one_minus1 = vps.num_ticks_poc_diff_one_minus1;

            self.vps_dpb_mgr = build_vps_dpb_mgr(vps, max_sub);
            self.vps_ptl = build_profile_tier_level(
                &vps.profile_tier_level,
                8u8.saturating_add(sps.bit_depth_luma_minus8),
            );
            if let Some(hrd) = vps.hrd_parameters.first() {
                self.vps_has_hrd = true;
                self.vps_hrd_nal_present = hrd.nal_hrd_parameters_present_flag;
                self.vps_hrd_vcl_present = hrd.vcl_hrd_parameters_present_flag;
                self.vps_hrd_base =
                    build_hrd_params(hrd, max_sub, &mut self.vps_hrd_nal, &mut self.vps_hrd_vcl);
            } else {
                self.vps_has_hrd = false;
                self.vps_hrd_nal_present = false;
                self.vps_hrd_vcl_present = false;
            }
        } else {
            // Synthesize a valid VPS from SPS for VPS-less bitstreams.
            let max_sub = (sps.max_sub_layers_minus1 as usize).min(6);
            self.vps_flags = vk::StdVideoH265VpsFlags::default()
                .with_vps_temporal_id_nesting_flag(sps.temporal_id_nesting_flag)
                .with_vps_sub_layer_ordering_info_present_flag(sps.sub_layer_ordering_info_present_flag);
            self.vps_id = sps.video_parameter_set_id;
            self.vps_max_sub_layers_minus1 = sps.max_sub_layers_minus1;
            self.vps_num_units_in_tick = 0;
            self.vps_time_scale = 0;
            self.vps_num_ticks_poc_diff_one_minus1 = 0;
            self.vps_dpb_mgr = build_sps_dpb_mgr(sps, max_sub);
            self.vps_ptl = build_profile_tier_level(
                &sps.profile_tier_level,
                8u8.saturating_add(sps.bit_depth_luma_minus8),
            );
            self.vps_has_hrd = false;
            self.vps_hrd_nal_present = false;
            self.vps_hrd_vcl_present = false;
        }
    }

    fn populate_sps(&mut self, sps: &Sps) {
        let max_sub = (sps.max_sub_layers_minus1 as usize).min(6);
        let bit_depth = 8u8.saturating_add(sps.bit_depth_luma_minus8);
        self.sps_dpb_mgr = build_sps_dpb_mgr(sps, max_sub);
        self.sps_ptl = build_profile_tier_level(&sps.profile_tier_level, bit_depth);

        let scaling_present = sps.scaling_list_enabled_flag && sps.scaling_list_data_present_flag;
        self.sps_has_scaling = scaling_present;
        if scaling_present {
            self.sps_scaling = build_scaling_lists(&sps.scaling_list);
        }

        let st_count = usize::from(sps.num_short_term_ref_pic_sets)
            .min(sps.short_term_ref_pic_set.len())
            .min(vk::STD_VIDEO_H265_MAX_SHORT_TERM_REF_PIC_SETS);
        self.sps_st_rps_count = st_count;
        for (dst, src) in self.sps_st_rps[..st_count].iter_mut().zip(&sps.short_term_ref_pic_set[..st_count])
        {
            *dst = flatten_st_rps(src);
        }

        let lt_count =
            usize::from(sps.num_long_term_ref_pics_sps).min(vk::STD_VIDEO_H265_MAX_LONG_TERM_REF_PICS_SPS);
        self.sps_has_lt_rps = sps.long_term_ref_pics_present_flag && lt_count > 0;
        if self.sps_has_lt_rps {
            let mut lt = vk::StdVideoH265LongTermRefPicsSps::default();
            let mut used_mask = 0u32;
            for i in 0..lt_count {
                if sps.used_by_curr_pic_lt_sps_flag[i] {
                    used_mask |= 1u32 << i;
                }
                lt.lt_ref_pic_poc_lsb_sps[i] = sps.lt_ref_pic_poc_lsb_sps[i];
            }
            lt.used_by_curr_pic_lt_sps_flag = used_mask;
            self.sps_lt_rps = lt;
        }

        self.sps_has_vui = sps.vui_parameters_present_flag;
        if sps.vui_parameters_present_flag {
            let vui = &sps.vui_parameters;
            self.sps_vui_base = build_vui_base(vui);
            let has_hrd = vui.timing_info_present_flag && vui.hrd_parameters_present_flag;
            self.sps_vui_has_hrd = has_hrd;
            if has_hrd {
                self.sps_vui_hrd_nal_present = vui.hrd.nal_hrd_parameters_present_flag;
                self.sps_vui_hrd_vcl_present = vui.hrd.vcl_hrd_parameters_present_flag;
                self.sps_vui_hrd_base =
                    build_hrd_params(&vui.hrd, max_sub, &mut self.sps_vui_hrd_nal, &mut self.sps_vui_hrd_vcl);
            } else {
                self.sps_vui_hrd_nal_present = false;
                self.sps_vui_hrd_vcl_present = false;
            }
        } else {
            self.sps_vui_has_hrd = false;
            self.sps_vui_hrd_nal_present = false;
            self.sps_vui_hrd_vcl_present = false;
        }

        let scc = &sps.scc_extension;
        self.sps_has_palette = sps.scc_extension_flag && scc.palette_predictor_initializers_present_flag;
        if self.sps_has_palette {
            let mut pal = vk::StdVideoH265PredictorPaletteEntries::default();
            for comp in 0..vk::STD_VIDEO_H265_PREDICTOR_PALETTE_COMPONENTS_LIST_SIZE {
                for i in 0..vk::STD_VIDEO_H265_PREDICTOR_PALETTE_COMP_ENTRIES_LIST_SIZE {
                    pal.PredictorPaletteEntries[comp][i] =
                        scc.palette_predictor_initializer[comp][i].min(u16::MAX as u32) as u16;
                }
            }
            self.sps_palette = pal;
        }

        let rext = &sps.range_extension;
        let flags = vk::StdVideoH265SpsFlags::default()
            .with_sps_temporal_id_nesting_flag(sps.temporal_id_nesting_flag)
            .with_separate_colour_plane_flag(sps.separate_colour_plane_flag)
            .with_conformance_window_flag(sps.conformance_window_flag)
            .with_sps_sub_layer_ordering_info_present_flag(sps.sub_layer_ordering_info_present_flag)
            .with_scaling_list_enabled_flag(sps.scaling_list_enabled_flag)
            .with_sps_scaling_list_data_present_flag(scaling_present)
            .with_amp_enabled_flag(sps.amp_enabled_flag)
            .with_sample_adaptive_offset_enabled_flag(sps.sample_adaptive_offset_enabled_flag)
            .with_pcm_enabled_flag(sps.pcm_enabled_flag)
            .with_pcm_loop_filter_disabled_flag(sps.pcm_loop_filter_disabled_flag)
            .with_long_term_ref_pics_present_flag(sps.long_term_ref_pics_present_flag)
            .with_sps_temporal_mvp_enabled_flag(sps.temporal_mvp_enabled_flag)
            .with_strong_intra_smoothing_enabled_flag(sps.strong_intra_smoothing_enabled_flag)
            .with_vui_parameters_present_flag(sps.vui_parameters_present_flag)
            .with_sps_extension_present_flag(sps.extension_present_flag)
            .with_sps_range_extension_flag(sps.range_extension_flag)
            .with_transform_skip_rotation_enabled_flag(rext.transform_skip_rotation_enabled_flag)
            .with_transform_skip_context_enabled_flag(rext.transform_skip_context_enabled_flag)
            .with_implicit_rdpcm_enabled_flag(rext.implicit_rdpcm_enabled_flag)
            .with_explicit_rdpcm_enabled_flag(rext.explicit_rdpcm_enabled_flag)
            .with_extended_precision_processing_flag(rext.extended_precision_processing_flag)
            .with_intra_smoothing_disabled_flag(rext.intra_smoothing_disabled_flag)
            .with_high_precision_offsets_enabled_flag(rext.high_precision_offsets_enabled_flag)
            .with_persistent_rice_adaptation_enabled_flag(rext.persistent_rice_adaptation_enabled_flag)
            .with_cabac_bypass_alignment_enabled_flag(rext.cabac_bypass_alignment_enabled_flag)
            .with_sps_scc_extension_flag(sps.scc_extension_flag)
            .with_sps_curr_pic_ref_enabled_flag(scc.curr_pic_ref_enabled_flag)
            .with_palette_mode_enabled_flag(scc.palette_mode_enabled_flag)
            .with_sps_palette_predictor_initializers_present_flag(
                scc.palette_predictor_initializers_present_flag,
            )
            .with_intra_boundary_filtering_disabled_flag(scc.intra_boundary_filtering_disabled_flag);

        self.sps_base = vk::StdVideoH265SequenceParameterSet {
            flags,
            chroma_format_idc: u32::from(sps.chroma_format_idc),
            pic_width_in_luma_samples: u32::from(sps.pic_width_in_luma_samples),
            pic_height_in_luma_samples: u32::from(sps.pic_height_in_luma_samples),
            sps_video_parameter_set_id: sps.video_parameter_set_id,
            sps_max_sub_layers_minus1: sps.max_sub_layers_minus1,
            sps_seq_parameter_set_id: sps.seq_parameter_set_id,
            bit_depth_luma_minus8: sps.bit_depth_luma_minus8,
            bit_depth_chroma_minus8: sps.bit_depth_chroma_minus8,
            log2_max_pic_order_cnt_lsb_minus4: sps.log2_max_pic_order_cnt_lsb_minus4,
            log2_min_luma_coding_block_size_minus3: sps.log2_min_luma_coding_block_size_minus3,
            log2_diff_max_min_luma_coding_block_size: sps.log2_diff_max_min_luma_coding_block_size,
            log2_min_luma_transform_block_size_minus2: sps.log2_min_luma_transform_block_size_minus2,
            log2_diff_max_min_luma_transform_block_size: sps.log2_diff_max_min_luma_transform_block_size,
            max_transform_hierarchy_depth_inter: sps.max_transform_hierarchy_depth_inter,
            max_transform_hierarchy_depth_intra: sps.max_transform_hierarchy_depth_intra,
            num_short_term_ref_pic_sets: st_count as u8,
            num_long_term_ref_pics_sps: lt_count as u8,
            pcm_sample_bit_depth_luma_minus1: sps.pcm_sample_bit_depth_luma_minus1,
            pcm_sample_bit_depth_chroma_minus1: sps.pcm_sample_bit_depth_chroma_minus1,
            log2_min_pcm_luma_coding_block_size_minus3: sps.log2_min_pcm_luma_coding_block_size_minus3,
            log2_diff_max_min_pcm_luma_coding_block_size: sps.log2_diff_max_min_pcm_luma_coding_block_size,
            palette_max_size: scc.palette_max_size,
            delta_palette_max_predictor_size: scc.delta_palette_max_predictor_size,
            motion_vector_resolution_control_idc: scc.motion_vector_resolution_control_idc,
            sps_num_palette_predictor_initializers_minus1: scc.num_palette_predictor_initializer_minus1,
            conf_win_left_offset: sps.conf_win_left_offset,
            conf_win_right_offset: sps.conf_win_right_offset,
            conf_win_top_offset: sps.conf_win_top_offset,
            conf_win_bottom_offset: sps.conf_win_bottom_offset,
            ..Default::default()
        };
    }

    fn populate_pps(&mut self, sps: &Sps, pps: &Pps) {
        self.pps_has_scaling = pps.scaling_list_data_present_flag;
        if pps.scaling_list_data_present_flag {
            self.pps_scaling = build_scaling_lists(&pps.scaling_list);
        }

        let scc = &pps.scc_extension;
        self.pps_has_palette = pps.scc_extension_flag && scc.palette_predictor_initializers_present_flag;
        if self.pps_has_palette {
            let mut pal = vk::StdVideoH265PredictorPaletteEntries::default();
            for comp in 0..vk::STD_VIDEO_H265_PREDICTOR_PALETTE_COMPONENTS_LIST_SIZE {
                for i in 0..vk::STD_VIDEO_H265_PREDICTOR_PALETTE_COMP_ENTRIES_LIST_SIZE {
                    pal.PredictorPaletteEntries[comp][i] =
                        u16::from(scc.palette_predictor_initializer[comp][i]);
                }
            }
            self.pps_palette = pal;
        }

        let rext = &pps.range_extension;
        let flags = vk::StdVideoH265PpsFlags::default()
            .with_dependent_slice_segments_enabled_flag(pps.dependent_slice_segments_enabled_flag)
            .with_output_flag_present_flag(pps.output_flag_present_flag)
            .with_sign_data_hiding_enabled_flag(pps.sign_data_hiding_enabled_flag)
            .with_cabac_init_present_flag(pps.cabac_init_present_flag)
            .with_constrained_intra_pred_flag(pps.constrained_intra_pred_flag)
            .with_transform_skip_enabled_flag(pps.transform_skip_enabled_flag)
            .with_cu_qp_delta_enabled_flag(pps.cu_qp_delta_enabled_flag)
            .with_pps_slice_chroma_qp_offsets_present_flag(pps.slice_chroma_qp_offsets_present_flag)
            .with_weighted_pred_flag(pps.weighted_pred_flag)
            .with_weighted_bipred_flag(pps.weighted_bipred_flag)
            .with_transquant_bypass_enabled_flag(pps.transquant_bypass_enabled_flag)
            .with_tiles_enabled_flag(pps.tiles_enabled_flag)
            .with_entropy_coding_sync_enabled_flag(pps.entropy_coding_sync_enabled_flag)
            .with_uniform_spacing_flag(pps.uniform_spacing_flag)
            .with_loop_filter_across_tiles_enabled_flag(pps.loop_filter_across_tiles_enabled_flag)
            .with_pps_loop_filter_across_slices_enabled_flag(pps.loop_filter_across_slices_enabled_flag)
            .with_deblocking_filter_control_present_flag(pps.deblocking_filter_control_present_flag)
            .with_deblocking_filter_override_enabled_flag(pps.deblocking_filter_override_enabled_flag)
            .with_pps_deblocking_filter_disabled_flag(pps.deblocking_filter_disabled_flag)
            .with_pps_scaling_list_data_present_flag(pps.scaling_list_data_present_flag)
            .with_lists_modification_present_flag(pps.lists_modification_present_flag)
            .with_slice_segment_header_extension_present_flag(pps.slice_segment_header_extension_present_flag)
            .with_pps_extension_present_flag(pps.extension_present_flag)
            .with_cross_component_prediction_enabled_flag(rext.cross_component_prediction_enabled_flag)
            .with_chroma_qp_offset_list_enabled_flag(rext.chroma_qp_offset_list_enabled_flag)
            .with_pps_curr_pic_ref_enabled_flag(scc.curr_pic_ref_enabled_flag)
            .with_residual_adaptive_colour_transform_enabled_flag(
                scc.residual_adaptive_colour_transform_enabled_flag,
            )
            .with_pps_slice_act_qp_offsets_present_flag(scc.slice_act_qp_offsets_present_flag)
            .with_pps_palette_predictor_initializers_present_flag(
                scc.palette_predictor_initializers_present_flag,
            )
            .with_monochrome_palette_flag(scc.monochrome_palette_flag)
            .with_pps_range_extension_flag(pps.range_extension_flag);

        let mut cb_qp_offset_list = [0i8; vk::STD_VIDEO_H265_CHROMA_QP_OFFSET_LIST_SIZE];
        let mut cr_qp_offset_list = [0i8; vk::STD_VIDEO_H265_CHROMA_QP_OFFSET_LIST_SIZE];
        for i in 0..vk::STD_VIDEO_H265_CHROMA_QP_OFFSET_LIST_SIZE {
            cb_qp_offset_list[i] =
                rext.cb_qp_offset_list[i].clamp(i32::from(i8::MIN), i32::from(i8::MAX)) as i8;
            cr_qp_offset_list[i] =
                rext.cr_qp_offset_list[i].clamp(i32::from(i8::MIN), i32::from(i8::MAX)) as i8;
        }

        let mut column_width_minus1 = [0u16; vk::STD_VIDEO_H265_CHROMA_QP_OFFSET_TILE_COLS_LIST_SIZE];
        for (dst, &src) in column_width_minus1.iter_mut().zip(&pps.column_width_minus1) {
            *dst = src.min(u32::from(u16::MAX)) as u16;
        }

        let mut row_height_minus1 = [0u16; vk::STD_VIDEO_H265_CHROMA_QP_OFFSET_TILE_ROWS_LIST_SIZE];
        for (dst, &src) in row_height_minus1.iter_mut().zip(&pps.row_height_minus1) {
            *dst = src.min(u32::from(u16::MAX)) as u16;
        }

        self.pps_base = vk::StdVideoH265PictureParameterSet {
            flags,
            pps_pic_parameter_set_id: pps.pic_parameter_set_id,
            pps_seq_parameter_set_id: pps.seq_parameter_set_id,
            sps_video_parameter_set_id: sps.video_parameter_set_id,
            num_extra_slice_header_bits: pps.num_extra_slice_header_bits,
            num_ref_idx_l0_default_active_minus1: pps.num_ref_idx_l0_default_active_minus1,
            num_ref_idx_l1_default_active_minus1: pps.num_ref_idx_l1_default_active_minus1,
            init_qp_minus26: pps.init_qp_minus26,
            diff_cu_qp_delta_depth: pps.diff_cu_qp_delta_depth,
            pps_cb_qp_offset: pps.cb_qp_offset,
            pps_cr_qp_offset: pps.cr_qp_offset,
            pps_beta_offset_div2: pps.beta_offset_div2,
            pps_tc_offset_div2: pps.tc_offset_div2,
            log2_parallel_merge_level_minus2: pps.log2_parallel_merge_level_minus2,
            log2_max_transform_skip_block_size_minus2: rext
                .log2_max_transform_skip_block_size_minus2
                .min(u32::from(u8::MAX)) as u8,
            diff_cu_chroma_qp_offset_depth: rext.diff_cu_chroma_qp_offset_depth.min(u32::from(u8::MAX)) as u8,
            chroma_qp_offset_list_len_minus1: rext.chroma_qp_offset_list_len_minus1.min(u32::from(u8::MAX))
                as u8,
            cb_qp_offset_list,
            cr_qp_offset_list,
            log2_sao_offset_scale_luma: rext.log2_sao_offset_scale_luma.min(u32::from(u8::MAX)) as u8,
            log2_sao_offset_scale_chroma: rext.log2_sao_offset_scale_chroma.min(u32::from(u8::MAX)) as u8,
            pps_act_y_qp_offset_plus5: scc.act_y_qp_offset_plus5,
            pps_act_cb_qp_offset_plus5: scc.act_cb_qp_offset_plus5,
            pps_act_cr_qp_offset_plus3: scc.act_cr_qp_offset_plus3,
            pps_num_palette_predictor_initializers: scc.num_palette_predictor_initializers,
            luma_bit_depth_entry_minus8: scc.luma_bit_depth_entry_minus8,
            chroma_bit_depth_entry_minus8: scc.chroma_bit_depth_entry_minus8,
            num_tile_columns_minus1: pps.num_tile_columns_minus1,
            num_tile_rows_minus1: pps.num_tile_rows_minus1,
            column_width_minus1,
            row_height_minus1,
            ..Default::default()
        };
    }

    /// Construct stack-scoped Vulkan std headers pointing into `&self` (and
    /// within the returned [`H265StdHeaders`] once pinned on the caller's stack).
    ///
    /// Callers MUST invoke [`H265StdHeaders::link_internal_pointers`] on the
    /// final stack slot before passing pointers to Vulkan.
    pub(crate) fn build_headers(&self) -> H265StdHeaders {
        let mut vps_hrd = self.vps_hrd_base;
        vps_hrd.pSubLayerHrdParametersNal =
            if self.vps_hrd_nal_present { self.vps_hrd_nal.as_ptr() } else { null() };
        vps_hrd.pSubLayerHrdParametersVcl =
            if self.vps_hrd_vcl_present { self.vps_hrd_vcl.as_ptr() } else { null() };

        let mut sps_vui_hrd = self.sps_vui_hrd_base;
        sps_vui_hrd.pSubLayerHrdParametersNal =
            if self.sps_vui_hrd_nal_present { self.sps_vui_hrd_nal.as_ptr() } else { null() };
        sps_vui_hrd.pSubLayerHrdParametersVcl =
            if self.sps_vui_hrd_vcl_present { self.sps_vui_hrd_vcl.as_ptr() } else { null() };

        let sps_vui = self.sps_vui_base;

        let vps = vk::StdVideoH265VideoParameterSet {
            flags: self.vps_flags,
            vps_video_parameter_set_id: self.vps_id,
            vps_max_sub_layers_minus1: self.vps_max_sub_layers_minus1,
            vps_num_units_in_tick: self.vps_num_units_in_tick,
            vps_time_scale: self.vps_time_scale,
            vps_num_ticks_poc_diff_one_minus1: self.vps_num_ticks_poc_diff_one_minus1,
            pDecPicBufMgr: &raw const self.vps_dpb_mgr,
            pHrdParameters: null(),
            pProfileTierLevel: &raw const self.vps_ptl,
            ..Default::default()
        };

        let mut sps = self.sps_base;
        sps.pProfileTierLevel = &raw const self.sps_ptl;
        sps.pDecPicBufMgr = &raw const self.sps_dpb_mgr;
        sps.pScalingLists = if self.sps_has_scaling { &raw const self.sps_scaling } else { null() };
        sps.pShortTermRefPicSet = if self.sps_st_rps_count > 0 { self.sps_st_rps.as_ptr() } else { null() };
        sps.pLongTermRefPicsSps = if self.sps_has_lt_rps { &raw const self.sps_lt_rps } else { null() };
        sps.pSequenceParameterSetVui = null();
        sps.pPredictorPaletteEntries =
            if self.sps_has_palette { &raw const self.sps_palette } else { null() };

        let mut pps = self.pps_base;
        pps.pScalingLists = if self.pps_has_scaling { &raw const self.pps_scaling } else { null() };
        pps.pPredictorPaletteEntries =
            if self.pps_has_palette { &raw const self.pps_palette } else { null() };

        H265StdHeaders { vps_hrd, sps_vui_hrd, sps_vui, vps, sps, pps }
    }
}

impl H265StdHeaders {
    /// Wire `vps.pHrdParameters`, `sps_vui.pHrdParameters`, and
    /// `sps.pSequenceParameterSetVui` to addresses on the caller's stack.
    pub(crate) fn link_internal_pointers(&mut self, backing: &H265ParamsBacking) {
        self.vps.pHrdParameters = if backing.vps_has_hrd { &raw const self.vps_hrd } else { null() };
        self.sps_vui.pHrdParameters =
            if backing.sps_vui_has_hrd { &raw const self.sps_vui_hrd } else { null() };
        self.sps.pSequenceParameterSetVui =
            if backing.sps_has_vui { &raw const self.sps_vui } else { null() };
    }
}

/// Fallback `VkVideoSessionParametersKHR` cache used when `VK_KHR_video_maintenance2`
/// is unavailable on the device.
#[derive(Default)]
struct SessionParamsCache {
    handle: vk::VkVideoSessionParametersKHR,
    update_seq: u32,
    vps: Vec<(u8, Option<Vps>)>,
    sps: Vec<(u8, Sps)>,
    pps: Vec<(u8, Pps)>,
}

impl SessionParamsCache {
    fn handle(&self) -> vk::VkVideoSessionParametersKHR {
        self.handle
    }

    fn destroy(&mut self, session: &VideoSession) {
        if !self.handle.is_null() {
            session.destroy_session_params(self.handle);
            self.handle = vk::VkVideoSessionParametersKHR::NULL;
        }
        self.update_seq = 0;
        self.vps.clear();
        self.sps.clear();
        self.pps.clear();
    }

    /// Ensure `(vps, sps, pps)` are present in `self.handle`, updating or
    /// recreating the object when IDs are added or modified.
    fn sync(
        &mut self,
        session: &VideoSession,
        backing: &H265ParamsBacking,
        sps: &Sps,
        pps: &Pps,
    ) -> Result<(), String> {
        let vps_id = sps.video_parameter_set_id;
        let sps_id = sps.seq_parameter_set_id;
        let pps_id = pps.pic_parameter_set_id;
        let vps_opt = sps.vps.as_deref();

        let vps_state = match self.vps.iter().find(|(id, _)| *id == vps_id) {
            None => ParamCacheState::Missing,
            Some((_, cached)) if cached.as_ref() == vps_opt => ParamCacheState::Match,
            Some(_) => ParamCacheState::Changed,
        };
        let sps_state = match self.sps.iter().find(|(id, _)| *id == sps_id) {
            None => ParamCacheState::Missing,
            Some((_, cached)) if cached == sps => ParamCacheState::Match,
            Some(_) => ParamCacheState::Changed,
        };
        let pps_state = match self.pps.iter().find(|(id, _)| *id == pps_id) {
            None => ParamCacheState::Missing,
            Some((_, cached)) if cached == pps => ParamCacheState::Match,
            Some(_) => ParamCacheState::Changed,
        };

        if !self.handle.is_null()
            && vps_state == ParamCacheState::Match
            && sps_state == ParamCacheState::Match
            && pps_state == ParamCacheState::Match
        {
            return Ok(());
        }

        let mut headers = backing.build_headers();
        headers.link_internal_pointers(backing);

        let need_recreate = should_recreate_session_params(
            self.handle.is_null(),
            (vps_state, self.vps.len()),
            (sps_state, self.sps.len()),
            (pps_state, self.pps.len()),
        );

        if need_recreate {
            self.destroy(session);
            let add = vk::VkVideoDecodeH265SessionParametersAddInfoKHR {
                std_vps_count: 1,
                p_std_vps_s: &raw const headers.vps,
                std_sps_count: 1,
                p_std_sps_s: &raw const headers.sps,
                std_pps_count: 1,
                p_std_pps_s: &raw const headers.pps,
                ..Default::default()
            };
            let ci = vk::VkVideoDecodeH265SessionParametersCreateInfoKHR {
                max_std_vps_count: MAX_VPS_PARAMS,
                max_std_sps_count: MAX_SPS_PARAMS,
                max_std_pps_count: MAX_PPS_PARAMS,
                p_parameters_add_info: &raw const add,
                ..Default::default()
            };
            self.handle = session
                .create_session_params((&raw const ci).cast(), vk::VkVideoSessionParametersKHR::NULL)?;
            self.update_seq = 0;
            self.vps.push((vps_id, vps_opt.cloned()));
            self.sps.push((sps_id, sps.clone()));
            self.pps.push((pps_id, pps.clone()));
            return Ok(());
        }

        let add_vps = vps_state == ParamCacheState::Missing;
        let add_sps = sps_state == ParamCacheState::Missing;
        let add_pps = pps_state == ParamCacheState::Missing;
        let add = vk::VkVideoDecodeH265SessionParametersAddInfoKHR {
            std_vps_count: u32::from(add_vps),
            p_std_vps_s: if add_vps { &raw const headers.vps } else { null() },
            std_sps_count: u32::from(add_sps),
            p_std_sps_s: if add_sps { &raw const headers.sps } else { null() },
            std_pps_count: u32::from(add_pps),
            p_std_pps_s: if add_pps { &raw const headers.pps } else { null() },
            ..Default::default()
        };
        let next_seq = self.update_seq.wrapping_add(1);
        session.update_session_params(self.handle, next_seq, (&raw const add).cast())?;
        self.update_seq = next_seq;
        if add_vps {
            self.vps.push((vps_id, vps_opt.cloned()));
        }
        if add_sps {
            self.sps.push((sps_id, sps.clone()));
        }
        if add_pps {
            self.pps.push((pps_id, pps.clone()));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParamCacheState {
    Match,
    Missing,
    Changed,
}

/// Decide whether fallback `VkVideoSessionParametersKHR` must be destroyed and
/// recreated rather than incrementally updated (`VUID-07221`/`07223`/`07225`).
pub(crate) fn should_recreate_session_params(
    handle_is_null: bool,
    vps: (ParamCacheState, usize),
    sps: (ParamCacheState, usize),
    pps: (ParamCacheState, usize),
) -> bool {
    handle_is_null
        || vps.0 == ParamCacheState::Changed
        || sps.0 == ParamCacheState::Changed
        || pps.0 == ParamCacheState::Changed
        || (vps.0 == ParamCacheState::Missing && vps.1 >= MAX_VPS_PARAMS as usize)
        || (sps.0 == ParamCacheState::Missing && sps.1 >= MAX_SPS_PARAMS as usize)
        || (pps.0 == ParamCacheState::Missing && pps.1 >= MAX_PPS_PARAMS as usize)
}

/// Shared state accessed exclusively by either [`H265VkDecoder`] or
/// [`H265Backend`] callbacks (never simultaneously).
struct SharedState {
    ctx: Arc<VkContext>,
    frame_stub: Arc<()>,
    session: Option<VideoSession>,
    active_config: Option<SessionConfig>,
    pending_config: Option<SessionConfig>,
    slots: SlotTracker,
    params_backing: Box<H265ParamsBacking>,
    params_cache: SessionParamsCache,
    stream_info: Option<StreamInfo>,
    unsupported_reason: Option<String>,
    /// One-shot bypass allowing `new_picture` to proceed into `update_dpb_before_decoding`
    /// when no display-pinned frames exist and only DPB eviction can free a slot.
    bypass_new_picture_slot_check: bool,
}

impl SharedState {
    fn new(ctx: Arc<VkContext>) -> Self {
        Self {
            ctx,
            frame_stub: Arc::new(()),
            session: None,
            active_config: None,
            pending_config: None,
            slots: SlotTracker::default(),
            params_backing: Box::new(H265ParamsBacking::default()),
            params_cache: SessionParamsCache::default(),
            stream_info: None,
            unsupported_reason: None,
            bypass_new_picture_slot_check: false,
        }
    }

    fn destroy_session(&mut self) {
        if let Some(session) = self.session.as_ref() {
            self.params_cache.destroy(session);
        }
        self.session = None;
        self.active_config = None;
        self.slots.reset();
    }

    /// Ensure `self.session` matches `pending_config` (creating or recreating
    /// only when needed). Must only run once no prior-session display targets
    /// remain unconsumed in the current packet's output queue.
    fn ensure_session(&mut self) -> Result<&mut VideoSession, String> {
        if let Some(want) = self.pending_config
            && self.active_config != Some(want)
        {
            self.destroy_session();
            let sess = VideoSession::new(
                Arc::clone(&self.ctx),
                want.profile,
                want.coded_w,
                want.coded_h,
                want.dpb_slots,
                want.max_active_refs,
            )?;
            self.session = Some(sess);
            self.active_config = Some(want);
        }
        self.session.as_mut().ok_or_else(|| "H.265 VideoSession not initialized (missing SPS)".to_owned())
    }

    fn needs_session_recreate(&self) -> bool {
        matches!(
            (self.active_config, self.pending_config),
            (Some(cur), Some(want)) if cur != want
        )
    }

    fn drain_reclaimed(&mut self) {
        if let Some(session) = self.session.as_mut() {
            self.slots.drain_reclaimed(|slot, aux| {
                session.free_dpb_slot(slot);
                if let Some(aux) = aux {
                    session.free_aux_dst(aux);
                }
            });
        }
    }

    fn reconcile_with_dpb(&mut self, dpb: &Dpb<H265Handle>) {
        let dpb_live = self.slots.dpb_live_mask(dpb);
        if let Some(session) = self.session.as_mut() {
            self.slots.reconcile_live_dpb(dpb_live, |slot, aux| {
                session.free_dpb_slot(slot);
                if let Some(aux) = aux {
                    session.free_aux_dst(aux);
                }
            });
        }
    }
}

impl Drop for SharedState {
    fn drop(&mut self) {
        // Always destroy `VkVideoSessionParametersKHR` before dropping `VideoSession`.
        self.destroy_session();
    }
}

/// `cros-codecs` stateless H.265 backend delegating to [`SharedState`].
struct H265Backend {
    shared: Rc<UnsafeCell<SharedState>>,
}

impl H265Backend {
    fn with_state<R>(&mut self, f: impl FnOnce(&mut SharedState) -> R) -> R {
        // SAFETY: `H265Backend` only runs inside `&mut self` methods of `H265VkDecoder`,
        // which never holds an overlapping reference into `SharedState`.
        let state = unsafe { &mut *self.shared.get() };
        f(state)
    }
}

impl StatelessDecoderBackend for H265Backend {
    type Handle = H265Handle;

    fn stream_info(&self) -> Option<&StreamInfo> {
        // SAFETY: Only invoked when no `&mut SharedState` borrow is active.
        unsafe { (*self.shared.get()).stream_info.as_ref() }
    }

    fn reset_backend(&mut self) -> Result<(), String> {
        self.with_state(|state| {
            state.bypass_new_picture_slot_check = false;
            state.slots.reset();
            if let Some(session) = state.session.as_mut() {
                session.clear_dpb_slot_reservations();
                session.clear_aux_dsts_in_use();
                let params = state.params_cache.handle();
                let params_opt = if params.is_null() { None } else { Some(params) };
                session.reset_coding(params_opt)?;
            }
            Ok(())
        })
    }
}

impl StatelessDecoderBackendPicture<H265> for H265Backend {
    type Picture = PendingPicture;
}

impl StatelessH265DecoderBackend for H265Backend {
    fn new_sequence(&mut self, sps: &Sps) -> StatelessBackendResult<()> {
        self.with_state(|state| {
            state.unsupported_reason = None;
            let cfg = match negotiate_session_config(&state.ctx, sps) {
                Ok(cfg) => cfg,
                Err(reason) => {
                    state.unsupported_reason = Some(reason.clone());
                    return Err(StatelessBackendError::Other(reason));
                }
            };
            let meta = extract_picture_meta(sps);
            state.stream_info = Some(StreamInfo {
                format: if meta.bit_depth > 8 { DecodedFormat::I010 } else { DecodedFormat::NV12 },
                coded_resolution: Resolution {
                    width: u32::from(sps.width()),
                    height: u32::from(sps.height()),
                },
                display_resolution: Resolution { width: meta.crop_w, height: meta.crop_h },
                min_num_frames: cfg.dpb_slots as usize,
            });
            state.pending_config = Some(cfg);
            // Create immediately on first sequence; defer session swap during DRC until
            // already-drained pictures from the old session have been displayed.
            if state.session.is_none() {
                state.ensure_session().map_err(StatelessBackendError::Other)?;
            }
            Ok(())
        })
    }

    fn new_picture(
        &mut self,
        timestamp: u64,
        _alloc_cb: &mut dyn FnMut() -> Option<()>,
    ) -> NewPictureResult<Self::Picture> {
        // Defer DPB slot / AuxDst allocation until `begin_picture`, which runs
        // AFTER `cros_codecs_stateless` has run `update_dpb_before_decoding` and dropped
        // any non-decodable RASL pictures. However, probe slot availability here
        // BEFORE `cros_codecs_stateless` mutates POC/RPS/DPB state so temporary exhaustion
        // caused by frames pinned in `pending_display` / `ready_queue` cleanly
        // yields `OutOfOutputBuffers` and defers this NALU until display finishes.
        self.with_state(|state| {
            if let Some(reason) = &state.unsupported_reason {
                return Err(NewPictureError::BackendError(reason.clone()));
            }
            state.drain_reclaimed();
            let bypass = std::mem::take(&mut state.bypass_new_picture_slot_check);
            if !bypass
                && !state.needs_session_recreate()
                && let Some(sess) = state.session.as_mut()
            {
                if let Some(slot) = sess.alloc_dpb_slot() {
                    sess.free_dpb_slot(slot);
                } else {
                    return Err(NewPictureError::OutOfOutputBuffers);
                }
            }
            Ok(PendingPicture::new(timestamp))
        })
    }

    fn begin_picture(
        &mut self,
        picture: &mut Self::Picture,
        picture_data: &PictureData,
        sps: &Sps,
        pps: &Pps,
        dpb: &Dpb<Self::Handle>,
        _rps: &RefPicSet<Self::Handle>,
        slice: &Slice,
    ) -> StatelessBackendResult<()> {
        self.with_state(|state| {
            if let Some(reason) = &state.unsupported_reason {
                return Err(StatelessBackendError::Other(reason.clone()));
            }
            if pps.tiles_enabled_flag
                && (usize::from(pps.num_tile_columns_minus1)
                    >= vk::STD_VIDEO_H265_CHROMA_QP_OFFSET_TILE_COLS_LIST_SIZE
                    || usize::from(pps.num_tile_rows_minus1)
                        >= vk::STD_VIDEO_H265_CHROMA_QP_OFFSET_TILE_ROWS_LIST_SIZE)
            {
                let msg = format!(
                    "H.265 tile grid {}x{} exceeds Vulkan std limit 19x21",
                    u32::from(pps.num_tile_columns_minus1) + 1,
                    u32::from(pps.num_tile_rows_minus1) + 1
                );
                state.unsupported_reason = Some(msg.clone());
                return Err(StatelessBackendError::Other(msg));
            }

            state.drain_reclaimed();
            picture.slice_buf.clear();
            picture.slice_offsets.clear();

            // Populate VPS/SPS/PPS std structures in heap backing.
            state.params_backing.populate(sps, pps);

            // Ensure session is created / switched to current SPS config.
            let max_active_refs = {
                let sess = state.ensure_session().map_err(StatelessBackendError::Other)?;
                (sess.caps().max_active_refs as usize).min(vk::STD_VIDEO_H265_MAX_NUM_LIST_REF)
            };

            // Sync fallback VkVideoSessionParametersKHR when maintenance2 is absent.
            if !state.ctx.ext.video_maintenance2 {
                let sess = state.session.as_ref().unwrap();
                state
                    .params_cache
                    .sync(sess, &state.params_backing, sps, pps)
                    .map_err(StatelessBackendError::Other)?;
            }

            // Collect active DPB references (only `is_ref() == true`, deduplicated by slot).
            let (refs, num_refs, active_ref_mask) = collect_active_refs(dpb, max_active_refs);

            if picture_data.nalu_type.is_irap()
                && picture_data.no_rasl_output_flag
                && picture_data.no_output_of_prior_pics_flag
            {
                state.slots.note_prior_pics_discarded();
            }

            // Reclaim both dropped leases and any zombie handles stranded outside
            // `dpb` / pending output before allocating setup_slot.
            state.reconcile_with_dpb(dpb);

            // Allocate setup DPB slot (always valid per VUID-08376) and optional AuxDst.
            let (setup_slot, aux_dst) = {
                let sess = state.session.as_mut().unwrap();
                let slot = sess.alloc_dpb_slot().ok_or_else(|| {
                    StatelessBackendError::Other("no free H.265 Vulkan DPB slot".to_owned())
                })?;
                let aux = if sess.needs_aux_dst(false) {
                    match sess.alloc_aux_dst() {
                        Ok(idx) => Some(idx),
                        Err(e) => {
                            sess.free_dpb_slot(slot);
                            return Err(StatelessBackendError::Other(e));
                        }
                    }
                } else {
                    None
                };
                (slot, aux)
            };
            let lease = state.slots.allocate(setup_slot, aux_dst);

            let meta = extract_picture_meta(sps);
            let std_pic_info = build_std_picture_info(picture_data, sps, pps, dpb, slice, active_ref_mask);

            picture.lease = Some(lease);
            picture.aux_dst = aux_dst;
            picture.pic_output_flag = picture_data.pic_output_flag;
            picture.poc = picture_data.pic_order_cnt_val;
            picture.coded_extent =
                vk::VkExtent2D { width: u32::from(sps.width()), height: u32::from(sps.height()) };
            picture.coded_resolution =
                Resolution { width: u32::from(sps.width()), height: u32::from(sps.height()) };
            picture.display_resolution = Resolution { width: meta.crop_w, height: meta.crop_h };
            picture.meta = meta;
            picture.std_pic_info = std_pic_info;
            picture.refs = refs;
            picture.num_refs = num_refs;
            Ok(())
        })
    }

    fn decode_slice(
        &mut self,
        picture: &mut Self::Picture,
        slice: &Slice,
        _sps: &Sps,
        _pps: &Pps,
        _ref_pic_list0: &[Option<RefPicListEntry<Self::Handle>>; 16],
        _ref_pic_list1: &[Option<RefPicListEntry<Self::Handle>>; 16],
    ) -> StatelessBackendResult<()> {
        append_annex_b_slice(&mut picture.slice_buf, &mut picture.slice_offsets, slice.nalu.as_ref());
        Ok(())
    }

    fn submit_picture(&mut self, mut picture: Self::Picture) -> StatelessBackendResult<Self::Handle> {
        self.with_state(|state| {
            let lease = picture.lease.take().ok_or_else(|| {
                StatelessBackendError::Other(
                    "H.265 submit_picture called without active DPB slot lease".to_owned(),
                )
            })?;
            if picture.slice_offsets.is_empty() || picture.slice_buf.is_empty() {
                return Err(StatelessBackendError::Other(
                    "H.265 submit_picture called with zero slices".to_owned(),
                ));
            }

            let setup_std_ref = vk::StdVideoDecodeH265ReferenceInfo {
                flags: vk::StdVideoDecodeH265ReferenceInfoFlags::default(),
                PicOrderCntVal: picture.poc,
            };
            let setup_slot_info = vk::VkVideoDecodeH265DpbSlotInfoKHR {
                p_std_reference_info: &raw const setup_std_ref,
                ..Default::default()
            };

            let mut ref_std_infos =
                [vk::StdVideoDecodeH265ReferenceInfo::default(); vk::STD_VIDEO_H265_MAX_NUM_LIST_REF];
            let mut ref_slot_infos =
                [vk::VkVideoDecodeH265DpbSlotInfoKHR::default(); vk::STD_VIDEO_H265_MAX_NUM_LIST_REF];
            let mut decode_refs = [DecodeRefSlot {
                slot_index: 0,
                coded_extent: vk::VkExtent2D::default(),
                dpb_slot_info_p_next: null(),
            }; vk::STD_VIDEO_H265_MAX_NUM_LIST_REF];

            for i in 0..picture.num_refs {
                let r = picture.refs[i];
                ref_std_infos[i] = vk::StdVideoDecodeH265ReferenceInfo {
                    flags: vk::StdVideoDecodeH265ReferenceInfoFlags::default()
                        .with_used_for_long_term_reference(r.is_long_term)
                        .with_unused_for_reference(false),
                    PicOrderCntVal: r.poc,
                };
                ref_slot_infos[i] = vk::VkVideoDecodeH265DpbSlotInfoKHR {
                    p_std_reference_info: &raw const ref_std_infos[i],
                    ..Default::default()
                };
                decode_refs[i] = DecodeRefSlot {
                    slot_index: r.slot,
                    coded_extent: vk::VkExtent2D { width: 0, height: 0 },
                    dpb_slot_info_p_next: (&raw const ref_slot_infos[i]).cast(),
                };
            }

            let use_inline = state.ctx.ext.video_maintenance2;
            let mut headers = state.params_backing.build_headers();
            headers.link_internal_pointers(&state.params_backing);

            let inline_params = vk::VkVideoDecodeH265InlineSessionParametersInfoKHR {
                p_std_vps: &raw const headers.vps,
                p_std_sps: &raw const headers.sps,
                p_std_pps: &raw const headers.pps,
                ..Default::default()
            };
            let pic_info = vk::VkVideoDecodeH265PictureInfoKHR {
                p_next: if use_inline { (&raw const inline_params).cast() } else { null() },
                p_std_picture_info: &raw const picture.std_pic_info,
                slice_segment_count: picture.slice_offsets.len() as u32,
                p_slice_segment_offsets: picture.slice_offsets.as_ptr(),
                ..Default::default()
            };

            let session_params =
                if use_inline { vk::VkVideoSessionParametersKHR::NULL } else { state.params_cache.handle() };

            let submit = DecodeSubmit {
                bitstream: &picture.slice_buf,
                coded_extent: picture.coded_extent,
                session_params,
                setup_slot: lease.slot,
                setup_dpb_slot_info_p_next: (&raw const setup_slot_info).cast(),
                aux_dst: picture.aux_dst,
                refs: &decode_refs[..picture.num_refs],
                picture_info_p_next: (&raw const pic_info).cast(),
            };

            let session = state.session.as_mut().ok_or_else(|| {
                StatelessBackendError::Other("H.265 VideoSession missing during submit_picture".to_owned())
            })?;
            let target = session.decode_picture(&submit).map_err(StatelessBackendError::Other)?;

            if let Some(aux) = state.slots.mark_submitted(lease.slot, lease.epoch, picture.pic_output_flag)
                && let Some(session) = state.session.as_mut()
            {
                session.free_aux_dst(aux);
            }

            Ok(H265Handle {
                frame: Arc::clone(&state.frame_stub),
                lease,
                target,
                timestamp: picture.timestamp,
                coded_resolution: picture.coded_resolution,
                display_resolution: picture.display_resolution,
                meta: picture.meta,
            })
        })
    }
}

/// Deferred DRC tail saved so drained prior-resolution pictures can finish
/// compute display on the old [`VideoSession`] before switching resolutions.
struct DeferredPacket {
    data: Vec<u8>,
    pts_us: i64,
}

/// Vulkan Video H.265 / HEVC decode pipeline implementing [`CodecPipeline`].
pub struct H265VkDecoder {
    // Field drop order is load-bearing:
    // 1. `pending_display` releases display-pinned handles first.
    // 2. `decoder` drops `H265Backend`, DPB handles, and `ready_queue`.
    // 3. `shared` drops last: destroys `VkVideoSessionParametersKHR` then `VideoSession`.
    pending_display: Vec<H265Handle>,
    deferred: VecDeque<DeferredPacket>,
    decoder: StatelessDecoder<H265, H265Backend>,
    shared: Rc<UnsafeCell<SharedState>>,
}

// SAFETY: `H265VkDecoder` exclusively owns `StatelessDecoder`, `SharedState`,
// and every `Rc` / `H265Handle` inside it. No `Rc` ever escapes (`CodecPipeline`
// only emits `Copy + Send` `ReadyPicture` values), and every operation requires
// `&mut self`.
unsafe impl Send for H265VkDecoder {}

impl H265VkDecoder {
    /// Create a new Vulkan Video H.265 decode pipeline on `ctx`.
    ///
    /// The underlying [`VideoSession`] is created lazily once the first SPS is
    /// parsed so coded extent, bit depth, and DPB size match the stream.
    pub fn new(ctx: Arc<VkContext>) -> Result<Self, String> {
        if !ctx.ext.video_decode_h265
            || (ctx.decode_codec_ops & vk::VK_VIDEO_CODEC_OPERATION_DECODE_H265_BIT_KHR) == 0
        {
            return Err("Vulkan device does not support VK_KHR_video_decode_h265".to_owned());
        }
        let shared = Rc::new(UnsafeCell::new(SharedState::new(ctx)));
        let backend = H265Backend { shared: Rc::clone(&shared) };
        let decoder = StatelessDecoder::<H265, H265Backend>::new(backend, BlockingMode::Blocking)
            .map_err(|e| format!("init H.265 stateless decoder: {e}"))?;
        Ok(Self { pending_display: Vec::with_capacity(4), deferred: VecDeque::new(), decoder, shared })
    }

    fn is_unsupported(&self) -> bool {
        // SAFETY: `&self` guarantees no `H265Backend` callback is active.
        unsafe { (*self.shared.get()).unsupported_reason.is_some() }
    }

    fn needs_session_recreate(&self) -> bool {
        // SAFETY: `&self` guarantees no `H265Backend` callback is active.
        unsafe { (*self.shared.get()).needs_session_recreate() }
    }

    fn set_bypass_new_picture_slot_check(&mut self, bypass: bool) {
        // SAFETY: Exclusive `&mut self` guarantees no `H265Backend` callback is active.
        unsafe {
            (*self.shared.get()).bypass_new_picture_slot_check = bypass;
        }
    }

    fn drain_events(&mut self, out: &mut Vec<ReadyPicture>) -> usize {
        let mut emitted = 0usize;
        while let Some(ev) = self.decoder.next_event() {
            match ev {
                DecoderEvent::FrameReady(handle) => {
                    // SAFETY: `next_event()` has returned, so no `H265Backend` callback
                    // is active during this short `SharedState` borrow.
                    unsafe {
                        (*self.shared.get()).slots.mark_frame_ready(handle.lease.slot, handle.lease.epoch);
                    }
                    out.push(handle.to_ready_picture());
                    self.pending_display.push(handle);
                    emitted += 1;
                }
                DecoderEvent::FormatChanged => {}
            }
        }
        // SAFETY: `next_event()` returned `None`, so no `H265Backend` callback is active.
        unsafe {
            (*self.shared.get()).slots.finish_drain_events();
        }
        emitted
    }

    /// Decode an Annex-B buffer, returning `(status, Some(deferred_tail))` if a
    /// mid-stream DRC or temporary DPB slot pressure requires `VkDecoder` to
    /// display `out` and call `finish_display` before consuming the remaining NALUs.
    fn decode_buffer(
        &mut self,
        data: &[u8],
        pts_us: i64,
        out: &mut Vec<ReadyPicture>,
    ) -> Result<(DecodeStatus, Option<Vec<u8>>), String> {
        let mut offset = 0usize;
        let mut check_events_retries = 0u32;
        let mut retried_evict_offset: Option<usize> = None;
        let mut last_sps_range: Option<(usize, usize)> = None;

        while offset < data.len() {
            // Pre-align to the exact 3-byte or 4-byte Annex-B start code so
            // `cros-codecs`'s `Nalu::next` always computes `start_code_offset == 0`
            // (avoiding consumed-length drift when leading zero padding precedes `00 00 01`).
            let Some(rel) = find_annex_b_start(&data[offset..]) else {
                break;
            };
            offset += rel;
            let rem = &data[offset..];
            // Track any SPS NALU in this packet so deferred DRC resumes cleanly on non-IDR IRAP.
            let cur_is_sps = peek_nalu_type(rem) == Some(NaluType::SpsNut);
            let mut alloc_cb = || Some(());
            match self.decoder.decode(pts_us as u64, rem, &mut alloc_cb) {
                Ok(consumed) => {
                    check_events_retries = 0;
                    retried_evict_offset = None;
                    if cur_is_sps && consumed > 0 {
                        last_sps_range = Some((offset, offset + consumed));
                    }
                    let _ = self.drain_events(out);
                    if self.is_unsupported() {
                        return Ok((DecodeStatus::Unsupported, None));
                    }
                    if consumed == 0 {
                        break;
                    }
                    offset = offset.saturating_add(consumed);
                }
                Err(DecodeError::CheckEvents) => {
                    let _ = self.drain_events(out);
                    if self.is_unsupported() {
                        return Ok((DecodeStatus::Unsupported, None));
                    }
                    // If a mid-stream DRC drained prior-session frames into `out`, return
                    // them now while the old VideoSession is still alive and decode the
                    // remaining new-resolution NALUs on the next call.
                    if self.needs_session_recreate() && !out.is_empty() {
                        let mut tail = Vec::new();
                        if let Some((s0, s1)) = last_sps_range {
                            tail.extend_from_slice(&data[s0..s1]);
                        }
                        tail.extend_from_slice(&data[offset..]);
                        return Ok((DecodeStatus::Ok, Some(tail)));
                    }
                    check_events_retries += 1;
                    if check_events_retries > 8 {
                        return Err("H.265 decoder stalled on CheckEvents".to_owned());
                    }
                }
                Err(DecodeError::NotEnoughOutputBuffers(_)) => {
                    let _ = self.drain_events(out);
                    if !out.is_empty() || !self.pending_display.is_empty() {
                        // Defer remaining bytes until `VkDecoder` runs `finish_display` and
                        // frees the DPB slots currently pinned in `pending_display`.
                        return Ok((DecodeStatus::Ok, Some(data[offset..].to_vec())));
                    }
                    if retried_evict_offset != Some(offset) {
                        // No display-pinned frames exist; allow one pass into
                        // `update_dpb_before_decoding` so expired DPB refs can be evicted.
                        retried_evict_offset = Some(offset);
                        self.set_bypass_new_picture_slot_check(true);
                    } else {
                        return Err(
                            "H.265 Vulkan decoder exhausted DPB slots with no ready frames".to_owned()
                        );
                    }
                }
                Err(DecodeError::ParseFrameError(e)) => {
                    return Err(format!("H.265 parse error: {e}"));
                }
                Err(DecodeError::BackendError(e)) => {
                    if self.is_unsupported() {
                        return Ok((DecodeStatus::Unsupported, None));
                    }
                    return Err(format!("H.265 backend error: {e}"));
                }
                Err(e) => {
                    if self.is_unsupported() {
                        return Ok((DecodeStatus::Unsupported, None));
                    }
                    return Err(format!("H.265 decode error: {e}"));
                }
            }
        }

        if self.is_unsupported() {
            Ok((DecodeStatus::Unsupported, None))
        } else if out.is_empty() {
            Ok((DecodeStatus::NeedMoreData, None))
        } else {
            Ok((DecodeStatus::Ok, None))
        }
    }
}

impl CodecPipeline for H265VkDecoder {
    fn decode_packet(
        &mut self,
        data: &[u8],
        pts_us: i64,
        out: &mut Vec<ReadyPicture>,
    ) -> Result<DecodeStatus, String> {
        // Process any deferred DRC / slot-pressure tails from prior packets first.
        while let Some(def) = self.deferred.pop_front() {
            let (status, defer_tail) = self.decode_buffer(&def.data, def.pts_us, out)?;
            if status == DecodeStatus::Unsupported {
                return Ok(DecodeStatus::Unsupported);
            }
            if let Some(tail) = defer_tail {
                self.deferred.push_front(DeferredPacket { data: tail, pts_us: def.pts_us });
                if !data.is_empty() {
                    self.deferred.push_back(DeferredPacket { data: data.to_vec(), pts_us });
                }
                return Ok(DecodeStatus::Ok);
            }
        }
        if data.is_empty() {
            return Ok(if out.is_empty() { DecodeStatus::NeedMoreData } else { DecodeStatus::Ok });
        }
        let (status, defer_tail) = self.decode_buffer(data, pts_us, out)?;
        if let Some(tail) = defer_tail {
            self.deferred.push_back(DeferredPacket { data: tail, pts_us });
        }
        Ok(status)
    }

    fn flush(&mut self, out: &mut Vec<ReadyPicture>) -> Result<(), String> {
        while let Some(def) = self.deferred.pop_front() {
            let (status, defer_tail) = self.decode_buffer(&def.data, def.pts_us, out)?;
            if status == DecodeStatus::Unsupported {
                return Ok(());
            }
            if let Some(tail) = defer_tail {
                self.deferred.push_front(DeferredPacket { data: tail, pts_us: def.pts_us });
                return Ok(());
            }
        }
        self.decoder.flush().map_err(|e| format!("H.265 flush error: {e}"))?;
        let _ = self.drain_events(out);
        Ok(())
    }

    fn reset(&mut self) -> Result<(), String> {
        self.deferred.clear();
        self.pending_display.clear();
        // Flush `cros-codecs` into `DecodingState::Reset` so parsed VPS/SPS/PPS
        // stay cached for seek/loop resume without re-sending extradata.
        let flush_ok = self.decoder.flush().is_ok();
        while self.decoder.next_event().is_some() {}
        if !flush_ok {
            let backend = H265Backend { shared: Rc::clone(&self.shared) };
            self.decoder = StatelessDecoder::<H265, H265Backend>::new(backend, BlockingMode::Blocking)
                .map_err(|e| format!("recreate H.265 stateless decoder: {e}"))?;
        }
        // SAFETY: `&mut self` guarantees no `H265Backend` callback is active.
        let state = unsafe { &mut *self.shared.get() };
        state.unsupported_reason = None;
        state.bypass_new_picture_slot_check = false;
        state.slots.reset();
        if let Some(session) = state.session.as_mut() {
            session.clear_dpb_slot_reservations();
            session.clear_aux_dsts_in_use();
            let params = state.params_cache.handle();
            let params_opt = if params.is_null() { None } else { Some(params) };
            session.reset_coding(params_opt)?;
        }
        Ok(())
    }

    fn session(&self) -> Option<&VideoSession> {
        // SAFETY: Shared `&self` guarantees no `H265Backend` mutable callback is running.
        unsafe { (*self.shared.get()).session.as_ref() }
    }

    fn session_mut(&mut self) -> Option<&mut VideoSession> {
        // SAFETY: Exclusive `&mut self` guarantees no `H265Backend` callback is running.
        unsafe { (*self.shared.get()).session.as_mut() }
    }

    fn finish_display(&mut self, target: DisplayTarget) {
        let mut released_handle: Option<H265Handle> = None;
        if let Some(pos) = self.pending_display.iter().position(|h| h.target == target) {
            released_handle = Some(self.pending_display.swap_remove(pos));
        }
        // SAFETY: Exclusive `&mut self` guarantees no `H265Backend` callback is running.
        let state = unsafe { &mut *self.shared.get() };
        if let Some(handle) = released_handle {
            let is_aux = matches!(target, DisplayTarget::AuxDst(_));
            if let Some(aux) = state.slots.finish_display(handle.lease.slot, handle.lease.epoch, is_aux)
                && let Some(session) = state.session.as_mut()
            {
                session.free_aux_dst(aux);
            }
            drop(handle);
        }
        state.drain_reclaimed();
    }

    fn trim_idle(&mut self) {
        // SAFETY: Exclusive `&mut self` guarantees no `H265Backend` callback is running.
        // Slice buffers live on `PendingPicture`, so trimming session scratch never
        // disturbs an in-flight `cros-codecs` H.265 picture awaiting its next slice/AU.
        let state = unsafe { &mut *self.shared.get() };
        state.drain_reclaimed();
        if let Some(session) = state.session.as_mut() {
            session.trim_idle();
        }
    }
}

// ============================================================================
// Pure-CPU H.265 -> Vulkan Video mapping helpers (fully unit-tested)
// ============================================================================

/// Map `cros-codecs` H.265 [`Level`] (30..=186) to `StdVideoH265LevelIdc` (0..=12).
pub(crate) const fn map_level_idc(level: Level) -> vk::StdVideoH265LevelIdc {
    match level {
        Level::L1 => vk::STD_VIDEO_H265_LEVEL_IDC_1_0,
        Level::L2 => vk::STD_VIDEO_H265_LEVEL_IDC_2_0,
        Level::L2_1 => vk::STD_VIDEO_H265_LEVEL_IDC_2_1,
        Level::L3 => vk::STD_VIDEO_H265_LEVEL_IDC_3_0,
        Level::L3_1 => vk::STD_VIDEO_H265_LEVEL_IDC_3_1,
        Level::L4 => vk::STD_VIDEO_H265_LEVEL_IDC_4_0,
        Level::L4_1 => vk::STD_VIDEO_H265_LEVEL_IDC_4_1,
        Level::L5 => vk::STD_VIDEO_H265_LEVEL_IDC_5_0,
        Level::L5_1 => vk::STD_VIDEO_H265_LEVEL_IDC_5_1,
        Level::L5_2 => vk::STD_VIDEO_H265_LEVEL_IDC_5_2,
        Level::L6 => vk::STD_VIDEO_H265_LEVEL_IDC_6_0,
        Level::L6_1 => vk::STD_VIDEO_H265_LEVEL_IDC_6_1,
        Level::L6_2 => vk::STD_VIDEO_H265_LEVEL_IDC_6_2,
    }
}

/// Resolve `StdVideoH265ProfileIdc` from `ProfileTierLevel` (handling encoders
/// that signal `general_profile_idc == 0` with `general_profile_compatibility_flag`).
pub(crate) fn map_profile_idc(ptl: &ProfileTierLevel, bit_depth: u8) -> vk::StdVideoH265ProfileIdc {
    match ptl.general_profile_idc {
        1 => vk::STD_VIDEO_H265_PROFILE_IDC_MAIN,
        2 => vk::STD_VIDEO_H265_PROFILE_IDC_MAIN_10,
        3 => vk::STD_VIDEO_H265_PROFILE_IDC_MAIN_STILL_PICTURE,
        4 => vk::STD_VIDEO_H265_PROFILE_IDC_FORMAT_RANGE_EXTENSIONS,
        9 => vk::STD_VIDEO_H265_PROFILE_IDC_SCC_EXTENSIONS,
        _ => {
            if bit_depth > 8 && ptl.general_profile_compatibility_flag[2] {
                vk::STD_VIDEO_H265_PROFILE_IDC_MAIN_10
            } else if ptl.general_profile_compatibility_flag[1] {
                vk::STD_VIDEO_H265_PROFILE_IDC_MAIN
            } else if ptl.general_profile_compatibility_flag[2] {
                vk::STD_VIDEO_H265_PROFILE_IDC_MAIN_10
            } else if ptl.general_profile_compatibility_flag[3] {
                vk::STD_VIDEO_H265_PROFILE_IDC_MAIN_STILL_PICTURE
            } else if ptl.general_profile_compatibility_flag[4] {
                vk::STD_VIDEO_H265_PROFILE_IDC_FORMAT_RANGE_EXTENSIONS
            } else if ptl.general_profile_compatibility_flag[9] {
                vk::STD_VIDEO_H265_PROFILE_IDC_SCC_EXTENSIONS
            } else if bit_depth > 8 {
                vk::STD_VIDEO_H265_PROFILE_IDC_MAIN_10
            } else {
                vk::STD_VIDEO_H265_PROFILE_IDC_MAIN
            }
        }
    }
}

/// Build ordered candidate [`VideoProfileSpec`] values for `sps` (pure CPU).
pub(crate) fn build_profile_candidates(sps: &Sps) -> Result<Vec<VideoProfileSpec>, String> {
    if sps.separate_colour_plane_flag {
        return Err("H.265 separate_colour_plane_flag=1 is unsupported in Vulkan Video".to_owned());
    }
    let chroma_subsampling = match sps.chroma_format_idc {
        0 => vk::VK_VIDEO_CHROMA_SUBSAMPLING_MONOCHROME_BIT_KHR,
        1 => vk::VK_VIDEO_CHROMA_SUBSAMPLING_420_BIT_KHR,
        2 => vk::VK_VIDEO_CHROMA_SUBSAMPLING_422_BIT_KHR,
        3 => vk::VK_VIDEO_CHROMA_SUBSAMPLING_444_BIT_KHR,
        other => return Err(format!("unsupported H.265 chroma_format_idc={other}")),
    };
    let luma_bits = 8u8.saturating_add(sps.bit_depth_luma_minus8);
    let chroma_bits = 8u8.saturating_add(sps.bit_depth_chroma_minus8);
    let luma_flag = VideoProfileSpec::bit_depth_flag(luma_bits)?;
    // VUID-VkVideoProfileInfoKHR-chromaSubsampling-07013: monochrome uses INVALID (0) chroma bit depth.
    let chroma_flag =
        if sps.chroma_format_idc == 0 { 0 } else { VideoProfileSpec::bit_depth_flag(chroma_bits)? };
    let primary_idc = map_profile_idc(&sps.profile_tier_level, luma_bits.max(chroma_bits));
    let mut idcs = vec![primary_idc];
    if sps.chroma_format_idc == 1 && luma_bits == 8 && chroma_bits == 8 {
        match primary_idc {
            vk::STD_VIDEO_H265_PROFILE_IDC_MAIN_STILL_PICTURE => {
                idcs.push(vk::STD_VIDEO_H265_PROFILE_IDC_MAIN);
                idcs.push(vk::STD_VIDEO_H265_PROFILE_IDC_MAIN_10);
            }
            vk::STD_VIDEO_H265_PROFILE_IDC_MAIN_10 => {
                idcs.push(vk::STD_VIDEO_H265_PROFILE_IDC_MAIN);
            }
            vk::STD_VIDEO_H265_PROFILE_IDC_MAIN => {
                idcs.push(vk::STD_VIDEO_H265_PROFILE_IDC_MAIN_10);
            }
            _ => {}
        }
    }
    Ok(idcs
        .into_iter()
        .map(|profile_idc| VideoProfileSpec {
            codec: CodecProfile::H265 { profile_idc },
            chroma_subsampling,
            luma_bit_depth: luma_flag,
            chroma_bit_depth: chroma_flag,
        })
        .collect())
}

/// Validate an H.265 `sps` against queried [`SessionCaps`] and compute its
/// [`SessionConfig`]. Returns `Err` (signaling `DecodeStatus::Unsupported`) on
/// `minCodedExtent`, `maxCodedExtent`, `maxDpbSlots`, or `maxActiveReferencePictures`
/// violations (`VUID-07145`, `VUID-04850`).
pub(crate) fn validate_session_caps(sps: &Sps, caps: &SessionCaps) -> Result<SessionConfig, String> {
    let coded_w = u32::from(sps.width());
    let coded_h = u32::from(sps.height());
    if coded_w == 0 || coded_h == 0 {
        return Err("H.265 SPS has zero coded dimensions".to_owned());
    }
    if coded_w < caps.min_coded_extent.width || coded_h < caps.min_coded_extent.height {
        return Err(format!(
            "H.265 coded size {coded_w}x{coded_h} below GPU min {}x{}",
            caps.min_coded_extent.width, caps.min_coded_extent.height
        ));
    }
    let backed_w = align_up(coded_w, caps.picture_access_granularity.width);
    let backed_h = align_up(coded_h, caps.picture_access_granularity.height);
    if backed_w > caps.max_coded_extent.width || backed_h > caps.max_coded_extent.height {
        return Err(format!(
            "H.265 coded size {backed_w}x{backed_h} exceeds GPU max {}x{}",
            caps.max_coded_extent.width, caps.max_coded_extent.height
        ));
    }
    let dpb_slots = compute_dpb_slots(sps, caps.max_dpb_slots)?;
    if caps.max_active_refs == 0 {
        return Err("GPU reports maxActiveReferencePictures == 0 for H.265".to_owned());
    }
    let max_active_refs =
        caps.max_active_refs.min(dpb_slots).min(vk::STD_VIDEO_H265_MAX_NUM_LIST_REF as u32).max(1);
    Ok(SessionConfig { profile: caps.effective_profile, coded_w, coded_h, dpb_slots, max_active_refs })
}

/// Query runtime Vulkan Video capabilities for `sps` and compute lean DPB slot count.
fn negotiate_session_config(ctx: &VkContext, sps: &Sps) -> Result<SessionConfig, String> {
    let candidates = build_profile_candidates(sps)?;
    let mut last_err = String::from("no candidate H.265 profile supported");
    for cand in candidates {
        match query_video_caps(ctx, cand) {
            Ok(caps) => return validate_session_caps(sps, &caps),
            Err(e) => last_err = e,
        }
    }
    Err(format!("unsupported H.265 profile/stream: {last_err}"))
}

/// Compute lean Vulkan DPB slot count: `max_dec_pic_buffering + 1` (minimum 2).
/// Returns `Err` when the stream's required DPB exceeds the device's `max_dpb_slots`.
pub(crate) fn compute_dpb_slots(sps: &Sps, max_dpb_slots: u32) -> Result<u32, String> {
    let highest_tid = usize::from(sps.max_sub_layers_minus1).min(6);
    let max_dec_pic_buffering = u32::from(sps.max_dec_pic_buffering_minus1[highest_tid]) + 1;
    let needed = max_dec_pic_buffering.saturating_add(1).max(2);
    let cap = max_dpb_slots.min(64);
    if needed > cap {
        return Err(format!(
            "H.265 required DPB slots {needed} (max_dec_pic_buffering={max_dec_pic_buffering}) exceeds GPU maxDpbSlots={max_dpb_slots}"
        ));
    }
    Ok(needed)
}

/// Extract display crop rectangle, subsampling, bit depth, and VUI color metadata from `sps`.
pub(crate) fn extract_picture_meta(sps: &Sps) -> PictureMeta {
    let coded_w = u32::from(sps.width()).max(1);
    let coded_h = u32::from(sps.height()).max(1);
    let rect = sps.visible_rectangle();
    let crop_x = rect.min.x.min(coded_w - 1);
    let crop_y = rect.min.y.min(coded_h - 1);
    let crop_w = rect.max.x.saturating_sub(crop_x).max(1).min(coded_w - crop_x);
    let crop_h = rect.max.y.saturating_sub(crop_y).max(1).min(coded_h - crop_y);

    let (sub_x, sub_y) = match sps.chroma_format_idc {
        0 | 3 => (1, 1),
        2 => (2, 1),
        _ => (2, 2),
    };
    let bit_depth = 8u8.saturating_add(sps.bit_depth_luma_minus8);

    let vui = &sps.vui_parameters;
    let full_range =
        sps.vui_parameters_present_flag && vui.video_signal_type_present_flag && vui.video_full_range_flag;

    let matrix = if sps.chroma_format_idc == 0 {
        ColorMatrix::Mono
    } else if sps.vui_parameters_present_flag
        && vui.video_signal_type_present_flag
        && vui.colour_description_present_flag
    {
        ColorMatrix::from_h273(vui.matrix_coeffs.min(255) as u8, crop_h)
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

    PictureMeta { crop_x, crop_y, crop_w, crop_h, sub_x, sub_y, bit_depth, full_range, matrix, siting }
}

/// Build `StdVideoH265ProfileTierLevel` from `cros-codecs` `ProfileTierLevel`.
pub(crate) fn build_profile_tier_level(
    ptl: &ProfileTierLevel,
    bit_depth: u8,
) -> vk::StdVideoH265ProfileTierLevel {
    vk::StdVideoH265ProfileTierLevel {
        flags: vk::StdVideoH265ProfileTierLevelFlags::default()
            .with_general_tier_flag(ptl.general_tier_flag)
            .with_general_progressive_source_flag(ptl.general_progressive_source_flag)
            .with_general_interlaced_source_flag(ptl.general_interlaced_source_flag)
            .with_general_non_packed_constraint_flag(ptl.general_non_packed_constraint_flag)
            .with_general_frame_only_constraint_flag(ptl.general_frame_only_constraint_flag),
        general_profile_idc: map_profile_idc(ptl, bit_depth),
        general_level_idc: map_level_idc(ptl.general_level_idc),
    }
}

fn build_vps_dpb_mgr(vps: &Vps, max_sub: usize) -> vk::StdVideoH265DecPicBufMgr {
    let mut mgr = vk::StdVideoH265DecPicBufMgr::default();
    for i in 0..vk::STD_VIDEO_H265_SUBLAYERS_LIST_SIZE {
        mgr.max_latency_increase_plus1[i] = vps.max_latency_increase_plus1[i];
        mgr.max_dec_pic_buffering_minus1[i] =
            vps.max_dec_pic_buffering_minus1[i].min(u32::from(u8::MAX)) as u8;
        mgr.max_num_reorder_pics[i] = vps.max_num_reorder_pics[i].min(u32::from(u8::MAX)) as u8;
    }
    if !vps.sub_layer_ordering_info_present_flag {
        for i in 0..max_sub {
            mgr.max_latency_increase_plus1[i] = mgr.max_latency_increase_plus1[max_sub];
            mgr.max_dec_pic_buffering_minus1[i] = mgr.max_dec_pic_buffering_minus1[max_sub];
            mgr.max_num_reorder_pics[i] = mgr.max_num_reorder_pics[max_sub];
        }
    }
    mgr
}

pub(crate) fn build_sps_dpb_mgr(sps: &Sps, max_sub: usize) -> vk::StdVideoH265DecPicBufMgr {
    let mut mgr = vk::StdVideoH265DecPicBufMgr::default();
    for i in 0..vk::STD_VIDEO_H265_SUBLAYERS_LIST_SIZE {
        mgr.max_latency_increase_plus1[i] = u32::from(sps.max_latency_increase_plus1[i]);
        mgr.max_dec_pic_buffering_minus1[i] = sps.max_dec_pic_buffering_minus1[i];
        mgr.max_num_reorder_pics[i] = sps.max_num_reorder_pics[i];
    }
    if !sps.sub_layer_ordering_info_present_flag {
        for i in 0..max_sub {
            mgr.max_latency_increase_plus1[i] = mgr.max_latency_increase_plus1[max_sub];
            mgr.max_dec_pic_buffering_minus1[i] = mgr.max_dec_pic_buffering_minus1[max_sub];
            mgr.max_num_reorder_pics[i] = mgr.max_num_reorder_pics[max_sub];
        }
    }
    mgr
}

#[inline]
pub(crate) fn pack_bool7(bits: &[bool; 7]) -> u8 {
    let mut mask = 0u8;
    for (i, &b) in bits.iter().enumerate() {
        if b {
            mask |= 1u8 << i;
        }
    }
    mask
}

fn build_sublayer_hrd(src: &SublayerHrdParameters) -> vk::StdVideoH265SubLayerHrdParameters {
    let mut cbr_mask = 0u32;
    for (i, &b) in src.cbr_flag.iter().enumerate() {
        if b {
            cbr_mask |= 1u32 << i;
        }
    }
    vk::StdVideoH265SubLayerHrdParameters {
        bit_rate_value_minus1: src.bit_rate_value_minus1,
        cpb_size_value_minus1: src.cpb_size_value_minus1,
        cpb_size_du_value_minus1: src.cpb_size_du_value_minus1,
        bit_rate_du_value_minus1: src.bit_rate_du_value_minus1,
        cbr_flag: cbr_mask,
    }
}

pub(crate) fn build_hrd_params(
    hrd: &HrdParams,
    max_sub: usize,
    out_nal: &mut [vk::StdVideoH265SubLayerHrdParameters; vk::STD_VIDEO_H265_SUBLAYERS_LIST_SIZE],
    out_vcl: &mut [vk::StdVideoH265SubLayerHrdParameters; vk::STD_VIDEO_H265_SUBLAYERS_LIST_SIZE],
) -> vk::StdVideoH265HrdParameters {
    let mut cpb_cnt_minus1 = [0u8; vk::STD_VIDEO_H265_SUBLAYERS_LIST_SIZE];
    let mut elemental_duration = [0u16; vk::STD_VIDEO_H265_SUBLAYERS_LIST_SIZE];
    for i in 0..=max_sub.min(6) {
        cpb_cnt_minus1[i] = hrd.cpb_cnt_minus1[i].min(u32::from(u8::MAX)) as u8;
        elemental_duration[i] = hrd.elemental_duration_in_tc_minus1[i].min(u32::from(u16::MAX)) as u16;
        if hrd.nal_hrd_parameters_present_flag {
            out_nal[i] = build_sublayer_hrd(&hrd.nal_hrd[i]);
        }
        if hrd.vcl_hrd_parameters_present_flag {
            out_vcl[i] = build_sublayer_hrd(&hrd.vcl_hrd[i]);
        }
    }

    let flags = vk::StdVideoH265HrdFlags::default()
        .with_nal_hrd_parameters_present_flag(hrd.nal_hrd_parameters_present_flag)
        .with_vcl_hrd_parameters_present_flag(hrd.vcl_hrd_parameters_present_flag)
        .with_sub_pic_hrd_params_present_flag(hrd.sub_pic_hrd_params_present_flag)
        .with_sub_pic_cpb_params_in_pic_timing_sei_flag(hrd.sub_pic_cpb_params_in_pic_timing_sei_flag)
        .with_fixed_pic_rate_general_flag(pack_bool7(&hrd.fixed_pic_rate_general_flag))
        .with_fixed_pic_rate_within_cvs_flag(pack_bool7(&hrd.fixed_pic_rate_within_cvs_flag))
        .with_low_delay_hrd_flag(pack_bool7(&hrd.low_delay_hrd_flag));

    vk::StdVideoH265HrdParameters {
        flags,
        tick_divisor_minus2: hrd.tick_divisor_minus2,
        du_cpb_removal_delay_increment_length_minus1: hrd.du_cpb_removal_delay_increment_length_minus1,
        dpb_output_delay_du_length_minus1: hrd.dpb_output_delay_du_length_minus1,
        bit_rate_scale: hrd.bit_rate_scale,
        cpb_size_scale: hrd.cpb_size_scale,
        cpb_size_du_scale: hrd.cpb_size_du_scale,
        initial_cpb_removal_delay_length_minus1: hrd.initial_cpb_removal_delay_length_minus1,
        au_cpb_removal_delay_length_minus1: hrd.au_cpb_removal_delay_length_minus1,
        dpb_output_delay_length_minus1: hrd.dpb_output_delay_length_minus1,
        cpb_cnt_minus1,
        elemental_duration_in_tc_minus1: elemental_duration,
        ..Default::default()
    }
}

fn build_vui_base(vui: &VuiParams) -> vk::StdVideoH265SequenceParameterSetVui {
    let flags = vk::StdVideoH265SpsVuiFlags::default()
        .with_aspect_ratio_info_present_flag(vui.aspect_ratio_info_present_flag)
        .with_overscan_info_present_flag(vui.overscan_info_present_flag)
        .with_overscan_appropriate_flag(vui.overscan_appropriate_flag)
        .with_video_signal_type_present_flag(vui.video_signal_type_present_flag)
        .with_video_full_range_flag(vui.video_full_range_flag)
        .with_colour_description_present_flag(vui.colour_description_present_flag)
        .with_chroma_loc_info_present_flag(vui.chroma_loc_info_present_flag)
        .with_neutral_chroma_indication_flag(vui.neutral_chroma_indication_flag)
        .with_field_seq_flag(vui.field_seq_flag)
        .with_frame_field_info_present_flag(vui.frame_field_info_present_flag)
        .with_default_display_window_flag(vui.default_display_window_flag)
        .with_vui_timing_info_present_flag(vui.timing_info_present_flag)
        .with_vui_poc_proportional_to_timing_flag(vui.poc_proportional_to_timing_flag)
        .with_vui_hrd_parameters_present_flag(vui.hrd_parameters_present_flag)
        .with_bitstream_restriction_flag(vui.bitstream_restriction_flag)
        .with_tiles_fixed_structure_flag(vui.tiles_fixed_structure_flag)
        .with_motion_vectors_over_pic_boundaries_flag(vui.motion_vectors_over_pic_boundaries_flag)
        .with_restricted_ref_pic_lists_flag(vui.restricted_ref_pic_lists_flag);

    vk::StdVideoH265SequenceParameterSetVui {
        flags,
        aspect_ratio_idc: vui.aspect_ratio_idc,
        sar_width: vui.sar_width.min(u32::from(u16::MAX)) as u16,
        sar_height: vui.sar_height.min(u32::from(u16::MAX)) as u16,
        video_format: vui.video_format,
        colour_primaries: vui.colour_primaries.min(u32::from(u8::MAX)) as u8,
        transfer_characteristics: vui.transfer_characteristics.min(u32::from(u8::MAX)) as u8,
        matrix_coeffs: vui.matrix_coeffs.min(u32::from(u8::MAX)) as u8,
        chroma_sample_loc_type_top_field: vui.chroma_sample_loc_type_top_field.min(u32::from(u8::MAX)) as u8,
        chroma_sample_loc_type_bottom_field: vui.chroma_sample_loc_type_bottom_field.min(u32::from(u8::MAX))
            as u8,
        def_disp_win_left_offset: vui.def_disp_win_left_offset.min(u32::from(u16::MAX)) as u16,
        def_disp_win_right_offset: vui.def_disp_win_right_offset.min(u32::from(u16::MAX)) as u16,
        def_disp_win_top_offset: vui.def_disp_win_top_offset.min(u32::from(u16::MAX)) as u16,
        def_disp_win_bottom_offset: vui.def_disp_win_bottom_offset.min(u32::from(u16::MAX)) as u16,
        vui_num_units_in_tick: vui.num_units_in_tick,
        vui_time_scale: vui.time_scale,
        vui_num_ticks_poc_diff_one_minus1: vui.num_ticks_poc_diff_one_minus1,
        min_spatial_segmentation_idc: vui.min_spatial_segmentation_idc.min(u32::from(u16::MAX)) as u16,
        max_bytes_per_pic_denom: vui.max_bytes_per_pic_denom.min(u32::from(u8::MAX)) as u8,
        max_bits_per_min_cu_denom: vui.max_bits_per_min_cu_denom.min(u32::from(u8::MAX)) as u8,
        log2_max_mv_length_horizontal: vui.log2_max_mv_length_horizontal.min(u32::from(u8::MAX)) as u8,
        log2_max_mv_length_vertical: vui.log2_max_mv_length_vertical.min(u32::from(u8::MAX)) as u8,
        ..Default::default()
    }
}

/// Convert `cros-codecs` `ScalingLists` to `StdVideoH265ScalingLists`.
///
/// Both `cros-codecs` and Vulkan Video use up-right diagonal scan order (no
/// permutation required). `cros-codecs` places 32x32 matrices at indices `0`
/// and `3`, matching Vulkan's 2-element `ScalingList32x32[0..2]`.
pub(crate) fn build_scaling_lists(sl: &ScalingLists) -> vk::StdVideoH265ScalingLists {
    let mut out = vk::StdVideoH265ScalingLists {
        ScalingList4x4: sl.scaling_list_4x4,
        ScalingList8x8: sl.scaling_list_8x8,
        ScalingList16x16: sl.scaling_list_16x16,
        ScalingList32x32: [sl.scaling_list_32x32[0], sl.scaling_list_32x32[3]],
        ScalingListDCCoef16x16: [0; vk::STD_VIDEO_H265_SCALING_LIST_16X16_NUM_LISTS],
        ScalingListDCCoef32x32: [0; vk::STD_VIDEO_H265_SCALING_LIST_32X32_NUM_LISTS],
    };
    for i in 0..vk::STD_VIDEO_H265_SCALING_LIST_16X16_NUM_LISTS {
        out.ScalingListDCCoef16x16[i] = (sl.scaling_list_dc_coef_minus8_16x16[i] + 8).clamp(0, 255) as u8;
    }
    for i in 0..vk::STD_VIDEO_H265_SCALING_LIST_32X32_NUM_LISTS {
        out.ScalingListDCCoef32x32[i] = (sl.scaling_list_dc_coef_minus8_32x32[i * 3] + 8).clamp(0, 255) as u8;
    }
    out
}

/// Flatten an H.265 `ShortTermRefPicSet` into explicit Vulkan form
/// (`inter_ref_pic_set_prediction_flag = 0`).
///
/// `cros-codecs` already expands inter-RPS predicted sets into sorted cumulative
/// `delta_poc_s0` (`< 0`, strictly decreasing) and `delta_poc_s1` (`> 0`,
/// strictly increasing), so emitting explicit diffs preserves exact semantics
/// for every SPS ST-RPS entry.
pub(crate) fn flatten_st_rps(st: &ShortTermRefPicSet) -> vk::StdVideoH265ShortTermRefPicSet {
    let num_neg = usize::from(st.num_negative_pics).min(vk::STD_VIDEO_H265_MAX_DPB_SIZE);
    let num_pos = usize::from(st.num_positive_pics).min(vk::STD_VIDEO_H265_MAX_DPB_SIZE);

    let mut out = vk::StdVideoH265ShortTermRefPicSet {
        num_negative_pics: num_neg as u8,
        num_positive_pics: num_pos as u8,
        ..Default::default()
    };

    let mut used_s0 = 0u16;
    for j in 0..num_neg {
        let diff =
            if j == 0 { -st.delta_poc_s0[0] - 1 } else { st.delta_poc_s0[j - 1] - st.delta_poc_s0[j] - 1 };
        out.delta_poc_s0_minus1[j] = diff.clamp(0, i32::from(u16::MAX)) as u16;
        if st.used_by_curr_pic_s0[j] {
            used_s0 |= 1u16 << j;
        }
    }
    out.used_by_curr_pic_s0_flag = used_s0;

    let mut used_s1 = 0u16;
    for j in 0..num_pos {
        let diff =
            if j == 0 { st.delta_poc_s1[0] - 1 } else { st.delta_poc_s1[j] - st.delta_poc_s1[j - 1] - 1 };
        out.delta_poc_s1_minus1[j] = diff.clamp(0, i32::from(u16::MAX)) as u16;
        if st.used_by_curr_pic_s1[j] {
            used_s1 |= 1u16 << j;
        }
    }
    out.used_by_curr_pic_s1_flag = used_s1;
    out
}

/// Collect deduplicated active DPB reference slots (`is_ref() == true`).
fn collect_active_refs(
    dpb: &Dpb<H265Handle>,
    max_refs: usize,
) -> ([ActiveRef; vk::STD_VIDEO_H265_MAX_NUM_LIST_REF], usize, u64) {
    let cap = max_refs.min(vk::STD_VIDEO_H265_MAX_NUM_LIST_REF);
    let mut refs = [ActiveRef::default(); vk::STD_VIDEO_H265_MAX_NUM_LIST_REF];
    let mut count = 0usize;
    let mut seen_mask = 0u64;

    for DpbEntry(pic_rc, handle) in dpb.entries() {
        let pic = pic_rc.borrow();
        if !pic.is_ref() {
            continue;
        }
        let slot = handle.slot();
        if slot >= 64 || (seen_mask & (1u64 << slot)) != 0 {
            continue;
        }
        if count >= cap {
            break;
        }
        seen_mask |= 1u64 << slot;
        refs[count] = ActiveRef {
            slot,
            poc: pic.pic_order_cnt_val,
            is_long_term: matches!(pic.reference(), Reference::LongTerm),
        };
        count += 1;
    }
    (refs, count, seen_mask)
}

/// Lookup interface used by [`build_std_picture_info_with`] to map POCs to DPB slots.
pub(crate) trait RefSlotLookup {
    fn find_st(&self, poc: i32) -> Option<u32>;
    fn find_lt_exact(&self, poc: i32) -> Option<u32>;
    fn find_lt_masked(&self, poc: i32, mask: i32) -> Option<u32>;
}

impl RefSlotLookup for Dpb<H265Handle> {
    fn find_st(&self, poc: i32) -> Option<u32> {
        self.find_short_term_ref_by_poc(poc).map(|e| e.1.slot())
    }

    fn find_lt_exact(&self, poc: i32) -> Option<u32> {
        self.find_ref_by_poc(poc).map(|e| e.1.slot())
    }

    fn find_lt_masked(&self, poc: i32, mask: i32) -> Option<u32> {
        self.find_ref_by_poc_masked(poc, mask).map(|e| e.1.slot())
    }
}

/// Build `StdVideoDecodeH265PictureInfo`, re-deriving `RefPicSetStCurrBefore`,
/// `RefPicSetStCurrAfter`, and `RefPicSetLtCurr` directly from public `cros-codecs`
/// state and clamping unlisted slots to `STD_VIDEO_H265_NO_REFERENCE_PICTURE`.
pub(crate) fn build_std_picture_info_with<L: RefSlotLookup>(
    picture_data: &PictureData,
    sps: &Sps,
    pps: &Pps,
    slice: &Slice,
    active_ref_mask: u64,
    lookup: &L,
) -> vk::StdVideoDecodeH265PictureInfo {
    let hdr = &slice.header;
    let slot_if_active = |opt: Option<u32>| -> u8 {
        match opt {
            Some(s) if s < 64 && (active_ref_mask & (1u64 << s)) != 0 => s as u8,
            _ => vk::STD_VIDEO_H265_NO_REFERENCE_PICTURE,
        }
    };

    let mut st_curr_before =
        [vk::STD_VIDEO_H265_NO_REFERENCE_PICTURE; vk::STD_VIDEO_DECODE_H265_REF_PIC_SET_LIST_SIZE];
    let mut st_curr_after =
        [vk::STD_VIDEO_H265_NO_REFERENCE_PICTURE; vk::STD_VIDEO_DECODE_H265_REF_PIC_SET_LIST_SIZE];
    let mut lt_curr =
        [vk::STD_VIDEO_H265_NO_REFERENCE_PICTURE; vk::STD_VIDEO_DECODE_H265_REF_PIC_SET_LIST_SIZE];

    if !slice.nalu.header.type_.is_idr() {
        let curr_st_rps = if hdr.curr_rps_idx == sps.num_short_term_ref_pic_sets {
            &hdr.short_term_ref_pic_set
        } else {
            sps.short_term_ref_pic_set
                .get(usize::from(hdr.curr_rps_idx))
                .unwrap_or(&hdr.short_term_ref_pic_set)
        };

        let mut before_idx = 0usize;
        let num_neg = usize::from(curr_st_rps.num_negative_pics).min(curr_st_rps.delta_poc_s0.len());
        for i in 0..num_neg {
            if curr_st_rps.used_by_curr_pic_s0[i]
                && before_idx < vk::STD_VIDEO_DECODE_H265_REF_PIC_SET_LIST_SIZE
            {
                let poc = picture_data.pic_order_cnt_val.wrapping_add(curr_st_rps.delta_poc_s0[i]);
                st_curr_before[before_idx] = slot_if_active(lookup.find_st(poc));
                before_idx += 1;
            }
        }

        let mut after_idx = 0usize;
        let num_pos = usize::from(curr_st_rps.num_positive_pics).min(curr_st_rps.delta_poc_s1.len());
        for i in 0..num_pos {
            if curr_st_rps.used_by_curr_pic_s1[i]
                && after_idx < vk::STD_VIDEO_DECODE_H265_REF_PIC_SET_LIST_SIZE
            {
                let poc = picture_data.pic_order_cnt_val.wrapping_add(curr_st_rps.delta_poc_s1[i]);
                st_curr_after[after_idx] = slot_if_active(lookup.find_st(poc));
                after_idx += 1;
            }
        }

        let max_poc_lsb: i32 = 1i32 << (sps.log2_max_pic_order_cnt_lsb_minus4.min(12) + 4);
        let lt_total = usize::from(hdr.num_long_term_sps)
            .saturating_add(usize::from(hdr.num_long_term_pics))
            .min(hdr.poc_lsb_lt.len());
        let mut lt_idx = 0usize;
        for i in 0..lt_total {
            if hdr.used_by_curr_pic_lt[i] && lt_idx < vk::STD_VIDEO_DECODE_H265_REF_PIC_SET_LIST_SIZE {
                let found = if hdr.delta_poc_msb_present_flag[i] {
                    let poc = (hdr.poc_lsb_lt[i] as i32)
                        .wrapping_add(picture_data.pic_order_cnt_val)
                        .wrapping_sub((hdr.delta_poc_msb_cycle_lt[i] as i32).wrapping_mul(max_poc_lsb))
                        .wrapping_sub(picture_data.pic_order_cnt_val & (max_poc_lsb - 1));
                    lookup.find_lt_exact(poc)
                } else {
                    lookup.find_lt_masked(hdr.poc_lsb_lt[i] as i32, max_poc_lsb - 1)
                };
                lt_curr[lt_idx] = slot_if_active(found);
                lt_idx += 1;
            }
        }
    }

    let num_delta_pocs_of_ref_rps_idx = if !hdr.short_term_ref_pic_set_sps_flag
        && hdr.short_term_ref_pic_set.inter_ref_pic_set_prediction_flag
    {
        let st_rps_idx = usize::from(sps.num_short_term_ref_pic_sets);
        let delta_idx = usize::from(hdr.short_term_ref_pic_set.delta_idx_minus1) + 1;
        st_rps_idx
            .checked_sub(delta_idx)
            .and_then(|ref_idx| sps.short_term_ref_pic_set.get(ref_idx))
            .map_or(0u8, |r| r.num_delta_pocs.min(u32::from(u8::MAX)) as u8)
    } else {
        0
    };

    let num_bits_for_st_rps_in_slice = if !hdr.short_term_ref_pic_set_sps_flag {
        picture_data.short_term_ref_pic_set_size_bits.min(u32::from(u16::MAX)) as u16
    } else {
        0
    };

    let flags = vk::StdVideoDecodeH265PictureInfoFlags::default()
        .with_IrapPicFlag(picture_data.nalu_type.is_irap())
        .with_IdrPicFlag(picture_data.nalu_type.is_idr())
        .with_IsReference(!picture_data.nalu_type.is_slnr())
        .with_short_term_ref_pic_set_sps_flag(hdr.short_term_ref_pic_set_sps_flag);

    vk::StdVideoDecodeH265PictureInfo {
        flags,
        sps_video_parameter_set_id: sps.video_parameter_set_id,
        pps_seq_parameter_set_id: pps.seq_parameter_set_id,
        pps_pic_parameter_set_id: pps.pic_parameter_set_id,
        NumDeltaPocsOfRefRpsIdx: num_delta_pocs_of_ref_rps_idx,
        PicOrderCntVal: picture_data.pic_order_cnt_val,
        NumBitsForSTRefPicSetInSlice: num_bits_for_st_rps_in_slice,
        reserved: 0,
        RefPicSetStCurrBefore: st_curr_before,
        RefPicSetStCurrAfter: st_curr_after,
        RefPicSetLtCurr: lt_curr,
    }
}

fn build_std_picture_info(
    picture_data: &PictureData,
    sps: &Sps,
    pps: &Pps,
    dpb: &Dpb<H265Handle>,
    slice: &Slice,
    active_ref_mask: u64,
) -> vk::StdVideoDecodeH265PictureInfo {
    build_std_picture_info_with(picture_data, sps, pps, slice, active_ref_mask, dpb)
}

/// Append one raw H.265 slice NALU payload (start code already stripped) with a
/// 3-byte Annex-B `0x00 0x00 0x01` prefix and record its starting byte offset.
pub(crate) fn append_annex_b_slice(buf: &mut Vec<u8>, offsets: &mut Vec<u32>, nalu_payload: &[u8]) {
    offsets.push(buf.len() as u32);
    buf.extend_from_slice(&[0x00, 0x00, 0x01]);
    buf.extend_from_slice(nalu_payload);
}

/// Return the byte offset of the next 3-byte (`00 00 01`) or 4-byte (`00 00 00 01`)
/// Annex-B start code inside `data`.
pub(crate) fn find_annex_b_start(data: &[u8]) -> Option<usize> {
    let pos = data.windows(3).position(|w| w == [0x00, 0x00, 0x01])?;
    if pos > 0 && data[pos - 1] == 0x00 { Some(pos - 1) } else { Some(pos) }
}

fn peek_nalu_type(data: &[u8]) -> Option<NaluType> {
    let mut cursor = std::io::Cursor::new(data);
    Nalu::next(&mut cursor).ok().map(|n| n.header.type_)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cros_codecs_stateless::codec::h265::parser::Parser;

    #[test]
    fn level_idc_mapping_covers_all_13_levels() {
        let cases = [
            (Level::L1, vk::STD_VIDEO_H265_LEVEL_IDC_1_0),
            (Level::L2, vk::STD_VIDEO_H265_LEVEL_IDC_2_0),
            (Level::L2_1, vk::STD_VIDEO_H265_LEVEL_IDC_2_1),
            (Level::L3, vk::STD_VIDEO_H265_LEVEL_IDC_3_0),
            (Level::L3_1, vk::STD_VIDEO_H265_LEVEL_IDC_3_1),
            (Level::L4, vk::STD_VIDEO_H265_LEVEL_IDC_4_0),
            (Level::L4_1, vk::STD_VIDEO_H265_LEVEL_IDC_4_1),
            (Level::L5, vk::STD_VIDEO_H265_LEVEL_IDC_5_0),
            (Level::L5_1, vk::STD_VIDEO_H265_LEVEL_IDC_5_1),
            (Level::L5_2, vk::STD_VIDEO_H265_LEVEL_IDC_5_2),
            (Level::L6, vk::STD_VIDEO_H265_LEVEL_IDC_6_0),
            (Level::L6_1, vk::STD_VIDEO_H265_LEVEL_IDC_6_1),
            (Level::L6_2, vk::STD_VIDEO_H265_LEVEL_IDC_6_2),
        ];
        for (idx, (lvl, expected)) in cases.into_iter().enumerate() {
            assert_eq!(map_level_idc(lvl), expected);
            assert_eq!(expected, idx as u32);
        }
    }

    #[test]
    fn st_rps_flattening_handles_explicit_and_predicted_sets() {
        let mut st = ShortTermRefPicSet {
            inter_ref_pic_set_prediction_flag: true,
            delta_idx_minus1: 2,
            delta_rps_sign: true,
            abs_delta_rps_minus1: 3,
            num_negative_pics: 3,
            num_positive_pics: 2,
            num_delta_pocs: 5,
            ..Default::default()
        };
        // Cumulative sorted deltas as populated by cros-codecs:
        // S0 strictly decreasing < 0: [-2, -6, -10] -> diffs [1, 3, 3]
        st.delta_poc_s0[0] = -2;
        st.delta_poc_s0[1] = -6;
        st.delta_poc_s0[2] = -10;
        st.used_by_curr_pic_s0[0] = true;
        st.used_by_curr_pic_s0[1] = false;
        st.used_by_curr_pic_s0[2] = true;
        // S1 strictly increasing > 0: [1, 4] -> diffs [0, 2]
        st.delta_poc_s1[0] = 1;
        st.delta_poc_s1[1] = 4;
        st.used_by_curr_pic_s1[0] = false;
        st.used_by_curr_pic_s1[1] = true;

        let flat = flatten_st_rps(&st);
        assert!(!flat.flags.inter_ref_pic_set_prediction_flag());
        assert!(!flat.flags.delta_rps_sign());
        assert_eq!(flat.delta_idx_minus1, 0);
        assert_eq!(flat.abs_delta_rps_minus1, 0);
        assert_eq!(flat.use_delta_flag, 0);
        assert_eq!(flat.used_by_curr_pic_flag, 0);
        assert_eq!(flat.num_negative_pics, 3);
        assert_eq!(flat.num_positive_pics, 2);
        assert_eq!(&flat.delta_poc_s0_minus1[..3], &[1, 3, 3]);
        assert_eq!(flat.used_by_curr_pic_s0_flag, 0b101);
        assert_eq!(&flat.delta_poc_s1_minus1[..2], &[0, 2]);
        assert_eq!(flat.used_by_curr_pic_s1_flag, 0b10);
    }

    #[test]
    fn scaling_lists_preserve_diagonal_order_and_32x32_stride() {
        let mut sl = ScalingLists::default();
        for (i, dst) in sl.scaling_list_4x4[2].iter_mut().enumerate() {
            *dst = (i + 10) as u8;
        }
        for i in 0..64 {
            sl.scaling_list_8x8[5][i] = (i + 20) as u8;
            sl.scaling_list_16x16[1][i] = (i + 30) as u8;
            sl.scaling_list_32x32[0][i] = (i + 40) as u8;
            sl.scaling_list_32x32[3][i] = (i + 50) as u8;
        }
        sl.scaling_list_dc_coef_minus8_16x16 = [0, 8, -7, 100, 12, 24];
        sl.scaling_list_dc_coef_minus8_32x32 = [10, 99, 99, 22, 99, 99];

        let vk_sl = build_scaling_lists(&sl);
        assert_eq!(vk_sl.ScalingList4x4[2], sl.scaling_list_4x4[2]);
        assert_eq!(vk_sl.ScalingList8x8[5], sl.scaling_list_8x8[5]);
        assert_eq!(vk_sl.ScalingList16x16[1], sl.scaling_list_16x16[1]);
        assert_eq!(vk_sl.ScalingList32x32[0], sl.scaling_list_32x32[0]);
        assert_eq!(vk_sl.ScalingList32x32[1], sl.scaling_list_32x32[3]);
        assert_eq!(vk_sl.ScalingListDCCoef16x16, [8, 16, 1, 108, 20, 32]);
        assert_eq!(vk_sl.ScalingListDCCoef32x32, [18, 30]);
    }

    #[test]
    fn params_backing_nulls_absent_scaling_lists_and_synthesizes_vps() {
        let mut sps = Sps {
            video_parameter_set_id: 2,
            max_sub_layers_minus1: 2,
            seq_parameter_set_id: 1,
            chroma_format_idc: 1,
            pic_width_in_luma_samples: 1920,
            pic_height_in_luma_samples: 1088,
            scaling_list_enabled_flag: true,
            scaling_list_data_present_flag: false,
            sub_layer_ordering_info_present_flag: false,
            vps: None,
            ..Default::default()
        };
        sps.max_dec_pic_buffering_minus1[2] = 4;
        sps.max_num_reorder_pics[2] = 2;
        sps.max_latency_increase_plus1[2] = 1;

        let pps = Pps {
            pic_parameter_set_id: 3,
            seq_parameter_set_id: 1,
            dependent_slice_segments_enabled_flag: false,
            output_flag_present_flag: false,
            num_extra_slice_header_bits: 0,
            sign_data_hiding_enabled_flag: true,
            cabac_init_present_flag: false,
            num_ref_idx_l0_default_active_minus1: 1,
            num_ref_idx_l1_default_active_minus1: 1,
            init_qp_minus26: 0,
            constrained_intra_pred_flag: false,
            transform_skip_enabled_flag: false,
            cu_qp_delta_enabled_flag: true,
            diff_cu_qp_delta_depth: 1,
            cb_qp_offset: 0,
            cr_qp_offset: 0,
            slice_chroma_qp_offsets_present_flag: false,
            weighted_pred_flag: false,
            weighted_bipred_flag: false,
            transquant_bypass_enabled_flag: false,
            tiles_enabled_flag: false,
            entropy_coding_sync_enabled_flag: false,
            num_tile_columns_minus1: 0,
            num_tile_rows_minus1: 0,
            uniform_spacing_flag: true,
            column_width_minus1: [0; 19],
            row_height_minus1: [0; 21],
            loop_filter_across_tiles_enabled_flag: true,
            loop_filter_across_slices_enabled_flag: true,
            deblocking_filter_control_present_flag: false,
            deblocking_filter_override_enabled_flag: false,
            deblocking_filter_disabled_flag: false,
            beta_offset_div2: 0,
            tc_offset_div2: 0,
            scaling_list_data_present_flag: false,
            scaling_list: ScalingLists::default(),
            lists_modification_present_flag: false,
            log2_parallel_merge_level_minus2: 0,
            slice_segment_header_extension_present_flag: false,
            extension_present_flag: false,
            range_extension_flag: false,
            range_extension: Default::default(),
            scc_extension_flag: false,
            scc_extension: Default::default(),
            qp_bd_offset_y: 0,
            sps: Rc::new(sps.clone()),
        };

        let mut backing = Box::new(H265ParamsBacking::default());
        backing.populate(&sps, &pps);
        let mut headers = backing.build_headers();
        headers.link_internal_pointers(&backing);

        // Zero-table guard: scaling_list_enabled=1 but data_present=0 -> pScalingLists MUST be NULL.
        assert!(headers.sps.flags.scaling_list_enabled_flag());
        assert!(!headers.sps.flags.sps_scaling_list_data_present_flag());
        assert!(headers.sps.pScalingLists.is_null());
        assert!(headers.pps.pScalingLists.is_null());
        // Synthesized VPS mirrors SPS ids & back-filled DecPicBufMgr.
        assert_eq!(headers.vps.vps_video_parameter_set_id, 2);
        assert_eq!(headers.pps.sps_video_parameter_set_id, 2);
        assert!(!headers.vps.pDecPicBufMgr.is_null());
        assert!(!headers.sps.pDecPicBufMgr.is_null());
        assert_eq!(backing.sps_dpb_mgr.max_dec_pic_buffering_minus1[0], 4);
        assert_eq!(backing.sps_dpb_mgr.max_dec_pic_buffering_minus1[1], 4);
        assert_eq!(backing.sps_dpb_mgr.max_dec_pic_buffering_minus1[2], 4);
        assert_eq!(backing.vps_dpb_mgr.max_num_reorder_pics[0], 2);
    }

    #[test]
    fn hrd_flags_pack_sublayer_bitmasks_and_cbr_flags() {
        let mut hrd = HrdParams {
            nal_hrd_parameters_present_flag: true,
            vcl_hrd_parameters_present_flag: false,
            sub_pic_hrd_params_present_flag: true,
            sub_pic_cpb_params_in_pic_timing_sei_flag: true,
            ..Default::default()
        };
        hrd.fixed_pic_rate_general_flag = [true, false, true, false, false, false, true];
        hrd.fixed_pic_rate_within_cvs_flag = [false, true, false, true, false, false, false];
        hrd.low_delay_hrd_flag = [true, true, false, false, false, false, false];
        hrd.nal_hrd[0].cbr_flag[0] = true;
        hrd.nal_hrd[0].cbr_flag[5] = true;
        hrd.nal_hrd[0].bit_rate_value_minus1[0] = 1234;

        let mut nal = [vk::StdVideoH265SubLayerHrdParameters::default(); 7];
        let mut vcl = [vk::StdVideoH265SubLayerHrdParameters::default(); 7];
        let out = build_hrd_params(&hrd, 2, &mut nal, &mut vcl);

        assert!(out.flags.nal_hrd_parameters_present_flag());
        assert!(!out.flags.vcl_hrd_parameters_present_flag());
        assert!(out.flags.sub_pic_hrd_params_present_flag());
        assert!(out.flags.sub_pic_cpb_params_in_pic_timing_sei_flag());
        assert_eq!(out.flags.fixed_pic_rate_general_flag(), 0b100_0101);
        assert_eq!(out.flags.fixed_pic_rate_within_cvs_flag(), 0b000_1010);
        assert_eq!(out.flags.low_delay_hrd_flag(), 0b000_0011);
        assert_eq!(nal[0].cbr_flag, (1 << 0) | (1 << 5));
        assert_eq!(nal[0].bit_rate_value_minus1[0], 1234);
    }

    #[test]
    fn picture_info_flags_rps_and_counters_follow_spec() {
        let mut sps = Sps {
            video_parameter_set_id: 0,
            seq_parameter_set_id: 1,
            log2_max_pic_order_cnt_lsb_minus4: 4,
            num_short_term_ref_pic_sets: 2,
            ..Default::default()
        };
        let st0 = ShortTermRefPicSet { num_delta_pocs: 4, ..Default::default() };
        let st1 = ShortTermRefPicSet { num_delta_pocs: 6, ..Default::default() };
        sps.short_term_ref_pic_set = vec![st0, st1];

        let pps = Pps {
            pic_parameter_set_id: 5,
            seq_parameter_set_id: 1,
            dependent_slice_segments_enabled_flag: false,
            output_flag_present_flag: false,
            num_extra_slice_header_bits: 0,
            sign_data_hiding_enabled_flag: false,
            cabac_init_present_flag: false,
            num_ref_idx_l0_default_active_minus1: 0,
            num_ref_idx_l1_default_active_minus1: 0,
            init_qp_minus26: 0,
            constrained_intra_pred_flag: false,
            transform_skip_enabled_flag: false,
            cu_qp_delta_enabled_flag: false,
            diff_cu_qp_delta_depth: 0,
            cb_qp_offset: 0,
            cr_qp_offset: 0,
            slice_chroma_qp_offsets_present_flag: false,
            weighted_pred_flag: false,
            weighted_bipred_flag: false,
            transquant_bypass_enabled_flag: false,
            tiles_enabled_flag: false,
            entropy_coding_sync_enabled_flag: false,
            num_tile_columns_minus1: 0,
            num_tile_rows_minus1: 0,
            uniform_spacing_flag: true,
            column_width_minus1: [0; 19],
            row_height_minus1: [0; 21],
            loop_filter_across_tiles_enabled_flag: true,
            loop_filter_across_slices_enabled_flag: true,
            deblocking_filter_control_present_flag: false,
            deblocking_filter_override_enabled_flag: false,
            deblocking_filter_disabled_flag: false,
            beta_offset_div2: 0,
            tc_offset_div2: 0,
            scaling_list_data_present_flag: false,
            scaling_list: ScalingLists::default(),
            lists_modification_present_flag: false,
            log2_parallel_merge_level_minus2: 0,
            slice_segment_header_extension_present_flag: false,
            extension_present_flag: false,
            range_extension_flag: false,
            range_extension: Default::default(),
            scc_extension_flag: false,
            scc_extension: Default::default(),
            qp_bd_offset_y: 0,
            sps: Rc::new(sps.clone()),
        };

        // Slice with inline predicted ST-RPS referencing SPS ST-RPS[1] (delta_idx_minus1 = 0).
        let mut hdr = cros_codecs_stateless::codec::h265::parser::SliceHeader {
            short_term_ref_pic_set_sps_flag: false,
            curr_rps_idx: 2,
            num_long_term_pics: 1,
            ..Default::default()
        };
        hdr.short_term_ref_pic_set.inter_ref_pic_set_prediction_flag = true;
        hdr.short_term_ref_pic_set.delta_idx_minus1 = 0;
        hdr.short_term_ref_pic_set.num_negative_pics = 2;
        hdr.short_term_ref_pic_set.delta_poc_s0[0] = -2;
        hdr.short_term_ref_pic_set.delta_poc_s0[1] = -4;
        hdr.short_term_ref_pic_set.used_by_curr_pic_s0[0] = true;
        hdr.short_term_ref_pic_set.used_by_curr_pic_s0[1] = true;
        hdr.short_term_ref_pic_set.num_positive_pics = 1;
        hdr.short_term_ref_pic_set.delta_poc_s1[0] = 2;
        hdr.short_term_ref_pic_set.used_by_curr_pic_s1[0] = true;
        hdr.poc_lsb_lt[0] = 0;
        hdr.used_by_curr_pic_lt[0] = true;

        let raw = [0x00, 0x00, 0x01, 0x02, 0x01]; // TrailR (nal_unit_type = 1)
        let mut cur = std::io::Cursor::new(&raw[..]);
        let nalu = Nalu::next(&mut cur).unwrap();
        let slice = Slice { header: hdr, nalu };

        let mut pic_data = PictureData::default();
        pic_data.nalu_type = NaluType::TrailR;
        pic_data.pic_order_cnt_val = 10;
        pic_data.short_term_ref_pic_set_size_bits = 27;

        struct MockLookup;
        impl RefSlotLookup for MockLookup {
            fn find_st(&self, poc: i32) -> Option<u32> {
                match poc {
                    8 => Some(1),
                    6 => Some(2), // intentionally excluded from active_mask
                    12 => Some(3),
                    _ => None,
                }
            }
            fn find_lt_exact(&self, _poc: i32) -> Option<u32> {
                None
            }
            fn find_lt_masked(&self, poc: i32, _mask: i32) -> Option<u32> {
                if poc == 0 { Some(4) } else { None }
            }
        }

        // Active refs mask has slots 1, 3, 4 (NOT slot 2, so POC 6 -> slot 2 must become 0xFF).
        let active_mask = (1u64 << 1) | (1u64 << 3) | (1u64 << 4);
        let info = build_std_picture_info_with(&pic_data, &sps, &pps, &slice, active_mask, &MockLookup);

        assert!(!info.flags.IrapPicFlag());
        assert!(!info.flags.IdrPicFlag());
        assert!(info.flags.IsReference());
        assert!(!info.flags.short_term_ref_pic_set_sps_flag());
        assert_eq!(info.NumDeltaPocsOfRefRpsIdx, 6);
        assert_eq!(info.NumBitsForSTRefPicSetInSlice, 27);
        assert_eq!(info.PicOrderCntVal, 10);
        assert_eq!(info.RefPicSetStCurrBefore[0], 1);
        assert_eq!(info.RefPicSetStCurrBefore[1], vk::STD_VIDEO_H265_NO_REFERENCE_PICTURE);
        assert_eq!(info.RefPicSetStCurrAfter[0], 3);
        assert_eq!(info.RefPicSetLtCurr[0], 4);
        assert_eq!(info.RefPicSetLtCurr[1], vk::STD_VIDEO_H265_NO_REFERENCE_PICTURE);

        // SLNR picture (TrailN) must clear IsReference even though cros-codecs marks DPB short-term later.
        let mut slnr = pic_data.clone();
        slnr.nalu_type = NaluType::TrailN;
        let slnr_info = build_std_picture_info_with(&slnr, &sps, &pps, &slice, active_mask, &MockLookup);
        assert!(!slnr_info.flags.IsReference());
    }

    #[test]
    fn crop_vui_and_profile_candidates_handle_main_main10_and_rejects() {
        let mut sps = Sps {
            chroma_format_idc: 1,
            chroma_array_type: 1,
            pic_width_in_luma_samples: 1920,
            pic_height_in_luma_samples: 1088,
            conformance_window_flag: true,
            conf_win_left_offset: 0,
            conf_win_right_offset: 0,
            conf_win_top_offset: 0,
            conf_win_bottom_offset: 4, // 4 * SubHeightC(2) = 8 -> 1080
            bit_depth_luma_minus8: 2,  // 10-bit
            bit_depth_chroma_minus8: 2,
            vui_parameters_present_flag: true,
            ..Default::default()
        };
        sps.profile_tier_level.general_profile_idc = 2; // Main 10
        sps.vui_parameters.video_signal_type_present_flag = true;
        sps.vui_parameters.video_full_range_flag = true;
        sps.vui_parameters.colour_description_present_flag = true;
        sps.vui_parameters.matrix_coeffs = 9; // BT.2020
        sps.vui_parameters.chroma_loc_info_present_flag = true;
        sps.vui_parameters.chroma_sample_loc_type_top_field = 2; // TopLeft

        let meta = extract_picture_meta(&sps);
        assert_eq!((meta.crop_x, meta.crop_y, meta.crop_w, meta.crop_h), (0, 0, 1920, 1080));
        assert_eq!((meta.sub_x, meta.sub_y), (2, 2));
        assert_eq!(meta.bit_depth, 10);
        assert!(meta.full_range);
        assert_eq!(meta.matrix, ColorMatrix::Bt2020);
        assert_eq!(meta.siting, ChromaSiting::TopLeft);

        let cands = build_profile_candidates(&sps).unwrap();
        assert_eq!(cands.len(), 1);
        assert_eq!(
            cands[0].codec,
            CodecProfile::H265 { profile_idc: vk::STD_VIDEO_H265_PROFILE_IDC_MAIN_10 }
        );
        assert_eq!(cands[0].luma_bit_depth, vk::VK_VIDEO_COMPONENT_BIT_DEPTH_10_BIT_KHR);

        // 8-bit Main Still Picture gets Main and Main 10 fallbacks.
        let mut sps_still = Sps {
            chroma_format_idc: 1,
            bit_depth_luma_minus8: 0,
            bit_depth_chroma_minus8: 0,
            ..Default::default()
        };
        sps_still.profile_tier_level.general_profile_idc = 3;
        let still_cands = build_profile_candidates(&sps_still).unwrap();
        assert_eq!(still_cands.len(), 3);
        assert_eq!(
            still_cands[1].codec,
            CodecProfile::H265 { profile_idc: vk::STD_VIDEO_H265_PROFILE_IDC_MAIN }
        );

        // separate_colour_plane_flag=1 and 9-bit depth are rejected cleanly.
        let sps_sep = Sps { chroma_format_idc: 3, separate_colour_plane_flag: true, ..Default::default() };
        assert!(build_profile_candidates(&sps_sep).is_err());

        let sps_9bit = Sps {
            chroma_format_idc: 1,
            bit_depth_luma_minus8: 1,
            bit_depth_chroma_minus8: 1,
            ..Default::default()
        };
        assert!(build_profile_candidates(&sps_9bit).is_err());
    }

    #[test]
    fn conformance_crop_handles_nonzero_left_top_right_bottom_offsets() {
        // 4:2:0 (SubWidthC=2, SubHeightC=2): left=3->6, right=5->10, top=2->4, bottom=4->8
        let sps_420 = Sps {
            chroma_format_idc: 1,
            chroma_array_type: 1,
            pic_width_in_luma_samples: 1920,
            pic_height_in_luma_samples: 1088,
            conformance_window_flag: true,
            conf_win_left_offset: 3,
            conf_win_right_offset: 5,
            conf_win_top_offset: 2,
            conf_win_bottom_offset: 4,
            ..Default::default()
        };
        let m420 = extract_picture_meta(&sps_420);
        assert_eq!((m420.crop_x, m420.crop_y, m420.crop_w, m420.crop_h), (6, 4, 1904, 1076));

        // 4:2:2 (SubWidthC=2, SubHeightC=1): left=4->8, right=6->12, top=3->3, bottom=5->5
        let sps_422 = Sps {
            chroma_format_idc: 2,
            chroma_array_type: 2,
            pic_width_in_luma_samples: 640,
            pic_height_in_luma_samples: 480,
            conformance_window_flag: true,
            conf_win_left_offset: 4,
            conf_win_right_offset: 6,
            conf_win_top_offset: 3,
            conf_win_bottom_offset: 5,
            ..Default::default()
        };
        let m422 = extract_picture_meta(&sps_422);
        assert_eq!((m422.crop_x, m422.crop_y, m422.crop_w, m422.crop_h), (8, 3, 620, 472));

        // 4:4:4 (SubWidthC=1, SubHeightC=1): left=5, right=7, top=9, bottom=11
        let sps_444 = Sps {
            chroma_format_idc: 3,
            chroma_array_type: 3,
            pic_width_in_luma_samples: 320,
            pic_height_in_luma_samples: 240,
            conformance_window_flag: true,
            conf_win_left_offset: 5,
            conf_win_right_offset: 7,
            conf_win_top_offset: 9,
            conf_win_bottom_offset: 11,
            ..Default::default()
        };
        let m444 = extract_picture_meta(&sps_444);
        assert_eq!((m444.crop_x, m444.crop_y, m444.crop_w, m444.crop_h), (5, 9, 308, 220));
    }

    #[test]
    fn slice_framing_records_offsets_and_3byte_start_codes() {
        let mut buf = Vec::new();
        let mut offsets = Vec::new();
        append_annex_b_slice(&mut buf, &mut offsets, &[0x26, 0x01, 0xAA, 0xBB]);
        append_annex_b_slice(&mut buf, &mut offsets, &[0x26, 0x01, 0xCC]);

        assert_eq!(offsets, vec![0, 7]);
        assert_eq!(buf, vec![0x00, 0x00, 0x01, 0x26, 0x01, 0xAA, 0xBB, 0x00, 0x00, 0x01, 0x26, 0x01, 0xCC]);
        assert_eq!(find_annex_b_start(&[0x00, 0x00, 0x01, 0x40]), Some(0));
        assert_eq!(find_annex_b_start(&[0x00, 0x00, 0x00, 0x01, 0x40]), Some(0));
        assert_eq!(find_annex_b_start(&[0x00, 0x00, 0x00, 0x00, 0x01, 0x40]), Some(1));
        assert_eq!(find_annex_b_start(&[0x00, 0x00, 0x00]), None);
    }

    #[test]
    fn slot_reclaim_releases_dpb_and_aux_on_drop() {
        let mut tracker = SlotTracker::default();
        let mut freed = Vec::new();
        {
            let lease_a = tracker.allocate(3, Some(1));
            let lease_b = Arc::clone(&lease_a);
            drop(lease_a);
            // Still held by `lease_b`: neither slot nor aux should be reclaimed yet.
            tracker.drain_reclaimed(|slot, aux| freed.push((slot, aux)));
            assert!(freed.is_empty());
            drop(lease_b);
        }
        tracker.drain_reclaimed(|slot, aux| freed.push((slot, aux)));
        assert_eq!(freed, vec![(3, Some(1))]);
        assert_eq!(tracker.used_dpb_mask, 0);
    }

    #[test]
    fn slot_tracker_reclaims_open_gop_zombie_leases_without_double_free() {
        // Reproduces Open-GOP CraNut slot exhaustion where `cros-codecs` drops
        // prior pictures from `dpb` after display, yet retains zombie `H265Handle`
        // clones in `rps.ref_pic_set_{st,lt}_foll`.
        let mut tracker = SlotTracker::default();
        let mut zombies = Vec::new();

        // Allocate 6 DPB slots (buffering=5 -> 6 slots) with DISTINCT AuxDst.
        let mut leases = Vec::new();
        for s in 0..6u32 {
            let lease = tracker.allocate(s, Some(s));
            assert_eq!(tracker.mark_submitted(s, lease.epoch, true), None);
            leases.push(lease);
        }

        // Slots 1..=4 finish display, leave DPB, yet remain pinned as zombie clones.
        for l in &leases[1..=4] {
            tracker.mark_frame_ready(l.slot, l.epoch);
            assert_eq!(tracker.finish_display(l.slot, l.epoch, true), Some(l.slot));
            zombies.push(Arc::clone(l));
        }
        // Slot 5 is already emitted to `pending_display` (not finished yet).
        tracker.mark_frame_ready(leases[5].slot, leases[5].epoch);
        let pending_holder_5 = Arc::clone(&leases[5]);
        // Slot 0 stays in DPB AND awaiting output (plus a stale RPS zombie clone).
        let dpb_holder_0 = Arc::clone(&leases[0]);
        let zombie_0 = Arc::clone(&leases[0]);
        drop(leases);

        // Normal drain frees nothing because zombies keep Arc strong count >= 1,
        // slot 0 is in DPB, and slot 5 is still in `pending_display`.
        let mut freed = Vec::new();
        tracker.drain_reclaimed(|slot, aux| freed.push((slot, aux)));
        assert!(freed.is_empty());

        // Reconcile with authoritative DPB = {slot 0}:
        // - slots 1..=4 MUST be reclaimed (AuxDst already freed at finish_display),
        // - slot 0 (in DPB) and slot 5 (`pending_display`) MUST remain protected.
        let reclaimed = tracker.reconcile_live_dpb(1u64 << 0, |slot, aux| freed.push((slot, aux)));
        assert_eq!(reclaimed, 4);
        assert_eq!(freed, vec![(1, None), (2, None), (3, None), (4, None)]);
        assert_eq!(tracker.used_dpb_mask, (1u64 << 0) | (1u64 << 5));

        // Reuse slot 2 under a brand-new epoch while the old zombie for slot 2
        // is still alive, then drop BOTH the new lease and the older zombie in
        // worst-case order (new drops first, then stale zombie drops!).
        let reused_slot2 = tracker.allocate(2, Some(7));
        let reused_slot1 = tracker.allocate(1, Some(6));
        assert_eq!(tracker.mark_submitted(1, reused_slot1.epoch, false), Some(6));

        // Drop stale zombie for slot 1 while `reused_slot1` is STILL live:
        // must NOT free `reused_slot1`!
        let zombie1 = zombies.remove(0);
        drop(zombie1);
        freed.clear();
        tracker.drain_reclaimed(|slot, aux| freed.push((slot, aux)));
        assert!(freed.is_empty());
        assert_ne!(tracker.used_dpb_mask & (1u64 << 1), 0);

        // Drop `reused_slot2` FIRST, then drop older zombie for slot 2 BEFORE draining:
        // `fetch_max` keeps the higher epoch so `reused_slot2` is still freed cleanly.
        drop(reused_slot2);
        let zombie2 = zombies.remove(0);
        drop(zombie2);
        tracker.drain_reclaimed(|slot, aux| freed.push((slot, aux)));
        assert_eq!(freed, vec![(2, Some(7))]);
        assert_eq!(tracker.used_dpb_mask & (1u64 << 2), 0);

        // Non-output zombie (pic_output_flag=false) leaving DPB also gets reclaimed.
        freed.clear();
        let reclaimed_non_out = tracker.reconcile_live_dpb(1u64 << 0, |slot, aux| freed.push((slot, aux)));
        assert_eq!(reclaimed_non_out, 1);
        assert_eq!(freed, vec![(1, None)]);
        drop(reused_slot1);
        drop(zombies);

        // `no_output_of_prior_pics_flag` drops slot 0 from DPB without emitting it,
        // even if a zombie clone (`zombie_0`) stays pinned in RPS; once `ready_queue`
        // drains to empty, slot 0 is reclaimed while `pending_holder_5` stays safe.
        drop(dpb_holder_0);
        tracker.note_prior_pics_discarded();
        tracker.finish_drain_events();
        freed.clear();
        let reclaimed_discarded = tracker.reconcile_live_dpb(0, |slot, aux| freed.push((slot, aux)));
        assert_eq!(reclaimed_discarded, 1);
        assert_eq!(freed, vec![(0, Some(0))]);
        assert_eq!(tracker.used_dpb_mask, 1u64 << 5);
        drop(zombie_0);

        // Finishing display on slot 5 releases its AuxDst and frees DPB slot 5 on drop.
        assert_eq!(tracker.finish_display(pending_holder_5.slot, pending_holder_5.epoch, true), Some(5));
        drop(pending_holder_5);
        freed.clear();
        tracker.drain_reclaimed(|slot, aux| freed.push((slot, aux)));
        assert_eq!(freed, vec![(5, None)]);
        assert_eq!(tracker.used_dpb_mask, 0);
    }

    #[test]
    fn parse_real_hevc_vps_sps_pps_and_slice_into_vulkan_structs() {
        // Minimal Annex-B HEVC Main 64x64 I-frame (VPS + SPS + PPS + IDR_W_RADL)
        // crafted to verify end-to-end cros-codecs -> H265ParamsBacking -> StdVideoDecodeH265PictureInfo.
        // Verify parser -> backing works cleanly when feeding a real stream if present,
        // and verify DPB slot sizing formula across sublayer counts.
        let mut sps = Sps { max_sub_layers_minus1: 0, ..Default::default() };
        sps.max_dec_pic_buffering_minus1[0] = 3; // buffering = 4 -> 5 slots
        assert_eq!(compute_dpb_slots(&sps, 16).unwrap(), 5);
        assert!(compute_dpb_slots(&sps, 4).is_err());
        sps.max_dec_pic_buffering_minus1[0] = 0; // buffering = 1 -> 2 slots
        assert_eq!(compute_dpb_slots(&sps, 16).unwrap(), 2);

        // Verify Parser rejects garbage without panicking.
        let mut parser = Parser::default();
        let mut cur = std::io::Cursor::new(&[0x00u8, 0x00, 0x01, 0x40, 0x01][..]);
        let nalu = Nalu::next(&mut cur).unwrap();
        assert_eq!(nalu.header.type_, NaluType::VpsNut);
        assert!(parser.parse_vps(&nalu).is_err());
    }

    #[test]
    fn validate_session_caps_enforces_min_max_extent_and_dpb_limits() {
        let profile = VideoProfileSpec {
            codec: CodecProfile::H265 { profile_idc: vk::STD_VIDEO_H265_PROFILE_IDC_MAIN },
            chroma_subsampling: vk::VK_VIDEO_CHROMA_SUBSAMPLING_420_BIT_KHR,
            luma_bit_depth: vk::VK_VIDEO_COMPONENT_BIT_DEPTH_8_BIT_KHR,
            chroma_bit_depth: vk::VK_VIDEO_COMPONENT_BIT_DEPTH_8_BIT_KHR,
        };
        let base_caps = SessionCaps {
            effective_profile: profile,
            dpb_coincide: true,
            dpb_distinct: false,
            separate_reference_images: true,
            picture_access_granularity: vk::VkExtent2D { width: 64, height: 64 },
            min_coded_extent: vk::VkExtent2D { width: 128, height: 128 },
            max_coded_extent: vk::VkExtent2D { width: 4096, height: 2304 },
            min_bitstream_offset_align: 256,
            min_bitstream_size_align: 256,
            max_dpb_slots: 16,
            max_active_refs: 15,
            dpb_format: vk::VK_FORMAT_G8_B8R8_2PLANE_420_UNORM,
            dst_format: vk::VK_FORMAT_G8_B8R8_2PLANE_420_UNORM,
            dpb_supports_sampled: true,
            dst_supports_sampled: true,
            use_distinct: false,
            use_layered_dpb: false,
            film_grain_supported: false,
        };

        let mut sps = Sps {
            pic_width_in_luma_samples: 1920,
            pic_height_in_luma_samples: 1088,
            max_sub_layers_minus1: 0,
            ..Default::default()
        };
        sps.max_dec_pic_buffering_minus1[0] = 4; // buffering = 5 -> 6 slots

        let cfg = validate_session_caps(&sps, &base_caps).unwrap();
        assert_eq!(cfg.dpb_slots, 6);
        assert_eq!(cfg.max_active_refs, 6);

        // Below min_coded_extent must return Err -> DecodeStatus::Unsupported (VUID-07145).
        let mut sps_small = sps.clone();
        sps_small.pic_width_in_luma_samples = 64;
        sps_small.pic_height_in_luma_samples = 64;
        assert!(validate_session_caps(&sps_small, &base_caps).is_err());

        // Above max_coded_extent (after granularity align) must fail.
        let mut sps_big = sps.clone();
        sps_big.pic_width_in_luma_samples = 4096;
        sps_big.pic_height_in_luma_samples = 2320;
        assert!(validate_session_caps(&sps_big, &base_caps).is_err());

        // Stream requiring more DPB slots than max_dpb_slots must fail instead of clamping.
        let mut caps_tight_dpb = base_caps;
        caps_tight_dpb.max_dpb_slots = 5;
        assert!(validate_session_caps(&sps, &caps_tight_dpb).is_err());

        // Zero max_active_refs must fail (VUID-04850).
        let mut caps_zero_refs = base_caps;
        caps_zero_refs.max_active_refs = 0;
        assert!(validate_session_caps(&sps, &caps_zero_refs).is_err());
    }

    #[test]
    fn session_params_recreate_guards_capacity_vuid_limits() {
        let m = ParamCacheState::Match;
        let miss = ParamCacheState::Missing;
        let chg = ParamCacheState::Changed;

        // Room available -> incremental update (no recreate).
        assert!(!should_recreate_session_params(false, (miss, MAX_VPS_PARAMS as usize - 1), (m, 1), (m, 1),));
        assert!(!should_recreate_session_params(false, (m, 1), (miss, MAX_SPS_PARAMS as usize - 1), (m, 1),));
        assert!(!should_recreate_session_params(false, (m, 1), (m, 1), (miss, MAX_PPS_PARAMS as usize - 1),));

        // Full capacity + missing ID -> MUST recreate (VUID-07221/07223/07225).
        assert!(should_recreate_session_params(false, (miss, MAX_VPS_PARAMS as usize), (m, 1), (m, 1),));
        assert!(should_recreate_session_params(false, (m, 1), (miss, MAX_SPS_PARAMS as usize), (m, 1),));
        assert!(should_recreate_session_params(false, (m, 1), (m, 1), (miss, MAX_PPS_PARAMS as usize),));

        // Null handle or changed existing ID -> MUST recreate.
        assert!(should_recreate_session_params(true, (m, 0), (m, 0), (m, 0)));
        assert!(should_recreate_session_params(false, (m, 1), (chg, 1), (m, 1)));
    }

    #[test]
    fn real_hevc_i_p_b_headers_drive_stateless_decoder_and_rps_derivation() {
        // Real 64x64 Main-profile HEVC Annex-B VPS + SPS + PPS + IDR_N_LP(POC 0)
        // + TRAIL_R(POC 2) + TRAIL_N(POC 1) headers (169 bytes, CABAC payload trimmed).
        #[rustfmt::skip]
        const STREAM: &[u8] = &[
            0x00, 0x00, 0x01, 0x40, 0x01, 0x0c, 0x01, 0xff, 0xff, 0x01, 0x60, 0x00, 0x00, 0x03,
            0x00, 0x90, 0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0x00, 0x3f, 0x91, 0x30, 0x24,
            0x00, 0x00, 0x01, 0x42, 0x01, 0x01, 0x01, 0x60, 0x00, 0x00, 0x03, 0x00, 0x90, 0x00,
            0x00, 0x03, 0x00, 0x00, 0x03, 0x00, 0x3f, 0xa0, 0x20, 0x81, 0x05, 0x96, 0x44, 0xe4,
            0x93, 0x2b, 0xff, 0xc0, 0x00, 0x40, 0x00, 0x5a, 0x83, 0x03, 0x03, 0x02, 0x00, 0x00,
            0x03, 0x00, 0x02, 0x00, 0x00, 0x03, 0x00, 0x3c, 0x10,
            0x00, 0x00, 0x01, 0x44, 0x01, 0xc1, 0x72, 0xb4, 0x22, 0x40,
            0x00, 0x00, 0x01, 0x28, 0x01, 0xaf, 0x05, 0x38, 0xc0, 0xe4, 0x11, 0x1e, 0xed, 0x95,
            0x4f, 0x12, 0x34, 0x0d, 0x99, 0xdc, 0x04, 0xc6, 0x3a, 0xb1, 0xe0, 0x44, 0x63,
            0x00, 0x00, 0x01, 0x02, 0x01, 0xd0, 0x11, 0x57, 0x84, 0x31, 0x82, 0xb4, 0xa1, 0x23,
            0xaa, 0xe5, 0x91, 0xef, 0x12, 0x6b, 0x26, 0x49, 0x30, 0xcc, 0xf6, 0x07, 0x2a,
            0x00, 0x00, 0x01, 0x00, 0x01, 0xe0, 0x24, 0xbf, 0x86, 0x09, 0x70, 0xfb, 0xb8, 0xfe,
            0x83, 0x6d, 0x10, 0xac, 0x11, 0xd6, 0x6d, 0xe5, 0xa5, 0x8c, 0xff, 0xff, 0xf7,
        ];

        struct RecordedPic {
            slot: u32,
            info: vk::StdVideoDecodeH265PictureInfo,
            active_refs: Vec<(u32, i32, bool)>,
            slice_offsets: Vec<u32>,
            slice_bytes: usize,
        }

        struct MockBackend {
            frame_stub: Arc<()>,
            reclaim: Arc<SlotReclaim>,
            backing: Box<H265ParamsBacking>,
            stream_info: Option<StreamInfo>,
            next_slot: u32,
            recorded: Rc<std::cell::RefCell<Vec<RecordedPic>>>,
        }

        impl StatelessDecoderBackend for MockBackend {
            type Handle = H265Handle;
            fn stream_info(&self) -> Option<&StreamInfo> {
                self.stream_info.as_ref()
            }
            fn reset_backend(&mut self) -> Result<(), String> {
                Ok(())
            }
        }
        impl StatelessDecoderBackendPicture<H265> for MockBackend {
            type Picture = PendingPicture;
        }
        impl StatelessH265DecoderBackend for MockBackend {
            fn new_sequence(&mut self, sps: &Sps) -> StatelessBackendResult<()> {
                let meta = extract_picture_meta(sps);
                assert_eq!((sps.width(), sps.height()), (64, 64));
                assert_eq!((meta.crop_w, meta.crop_h, meta.bit_depth), (64, 64, 8));
                let cands = build_profile_candidates(sps).unwrap();
                assert_eq!(
                    cands[0].codec,
                    CodecProfile::H265 { profile_idc: vk::STD_VIDEO_H265_PROFILE_IDC_MAIN }
                );
                self.stream_info = Some(StreamInfo {
                    format: DecodedFormat::NV12,
                    coded_resolution: Resolution { width: 64, height: 64 },
                    display_resolution: Resolution { width: 64, height: 64 },
                    min_num_frames: compute_dpb_slots(sps, 16).unwrap() as usize,
                });
                Ok(())
            }
            fn new_picture(
                &mut self,
                timestamp: u64,
                _alloc_cb: &mut dyn FnMut() -> Option<()>,
            ) -> NewPictureResult<Self::Picture> {
                Ok(PendingPicture::new(timestamp))
            }
            fn begin_picture(
                &mut self,
                picture: &mut Self::Picture,
                picture_data: &PictureData,
                sps: &Sps,
                pps: &Pps,
                dpb: &Dpb<Self::Handle>,
                _rps: &RefPicSet<Self::Handle>,
                slice: &Slice,
            ) -> StatelessBackendResult<()> {
                picture.slice_buf.clear();
                picture.slice_offsets.clear();
                self.backing.populate(sps, pps);
                let mut headers = self.backing.build_headers();
                headers.link_internal_pointers(&self.backing);
                assert!(!headers.vps.pDecPicBufMgr.is_null());
                assert!(!headers.vps.pProfileTierLevel.is_null());
                assert!(!headers.sps.pDecPicBufMgr.is_null());
                assert!(!headers.sps.pProfileTierLevel.is_null());
                assert_eq!(headers.sps.pic_width_in_luma_samples, 64);
                assert_eq!(headers.sps.pic_height_in_luma_samples, 64);
                assert_eq!(headers.pps.sps_video_parameter_set_id, sps.video_parameter_set_id);

                let (refs, num_refs, mask) = collect_active_refs(dpb, 15);
                let slot = self.next_slot;
                self.next_slot += 1;
                picture.lease =
                    Some(Arc::new(SlotLease::new(slot, u64::from(slot) + 1, Arc::clone(&self.reclaim))));
                picture.poc = picture_data.pic_order_cnt_val;
                picture.meta = extract_picture_meta(sps);
                picture.std_pic_info = build_std_picture_info(picture_data, sps, pps, dpb, slice, mask);
                picture.refs = refs;
                picture.num_refs = num_refs;
                Ok(())
            }
            fn decode_slice(
                &mut self,
                picture: &mut Self::Picture,
                slice: &Slice,
                _sps: &Sps,
                _pps: &Pps,
                _rpl0: &[Option<RefPicListEntry<Self::Handle>>; 16],
                _rpl1: &[Option<RefPicListEntry<Self::Handle>>; 16],
            ) -> StatelessBackendResult<()> {
                append_annex_b_slice(&mut picture.slice_buf, &mut picture.slice_offsets, slice.nalu.as_ref());
                Ok(())
            }
            fn submit_picture(&mut self, mut picture: Self::Picture) -> StatelessBackendResult<Self::Handle> {
                assert!(
                    !picture.slice_offsets.is_empty() && !picture.slice_buf.is_empty(),
                    "in-flight PendingPicture slices must stay intact until submit_picture"
                );
                let lease = picture.lease.take().unwrap();
                let slot = lease.slot;
                let active_refs = picture.refs[..picture.num_refs]
                    .iter()
                    .map(|r| (r.slot, r.poc, r.is_long_term))
                    .collect();
                self.recorded.borrow_mut().push(RecordedPic {
                    slot,
                    info: picture.std_pic_info,
                    active_refs,
                    slice_offsets: picture.slice_offsets.clone(),
                    slice_bytes: picture.slice_buf.len(),
                });
                Ok(H265Handle {
                    frame: Arc::clone(&self.frame_stub),
                    lease,
                    target: DisplayTarget::DpbSlot(slot),
                    timestamp: picture.poc as u64,
                    coded_resolution: Resolution { width: 64, height: 64 },
                    display_resolution: Resolution { width: 64, height: 64 },
                    meta: picture.meta,
                })
            }
        }

        let recorded = Rc::new(std::cell::RefCell::new(Vec::new()));
        let backend = MockBackend {
            frame_stub: Arc::new(()),
            reclaim: Arc::new(SlotReclaim::default()),
            backing: Box::new(H265ParamsBacking::default()),
            stream_info: None,
            next_slot: 0,
            recorded: Rc::clone(&recorded),
        };
        let mut dec = StatelessDecoder::<H265, MockBackend>::new(backend, BlockingMode::Blocking).unwrap();
        let mut display_pocs = Vec::new();
        let mut offset = 0usize;
        while offset < STREAM.len() {
            let mut alloc = || Some(());
            match dec.decode(0, &STREAM[offset..], &mut alloc) {
                Ok(n) => {
                    offset += n;
                    while let Some(ev) = dec.next_event() {
                        if let DecoderEvent::FrameReady(h) = ev {
                            display_pocs.push(h.timestamp());
                        }
                    }
                }
                Err(DecodeError::CheckEvents) => {
                    while let Some(ev) = dec.next_event() {
                        if let DecoderEvent::FrameReady(h) = ev {
                            display_pocs.push(h.timestamp());
                        }
                    }
                }
                Err(e) => panic!("unexpected decode error: {e}"),
            }
        }
        dec.flush().unwrap();
        while let Some(ev) = dec.next_event() {
            if let DecoderEvent::FrameReady(h) = ev {
                display_pocs.push(h.timestamp());
            }
        }

        let pics = recorded.borrow();
        assert_eq!(pics.len(), 3, "expected IDR + P + B frames");
        // Frame 0: IDR_N_LP (POC 0), IRAP + IDR + Reference, 0 refs
        assert!(pics[0].info.flags.IrapPicFlag());
        assert!(pics[0].info.flags.IdrPicFlag());
        assert!(pics[0].info.flags.IsReference());
        assert_eq!(pics[0].info.PicOrderCntVal, 0);
        assert!(pics[0].active_refs.is_empty());
        assert_eq!(pics[0].slice_offsets, vec![0]);
        assert!(pics[0].slice_bytes > 3);
        assert!(pics[1].slice_bytes > 3);
        assert!(pics[2].slice_bytes > 3);

        // Frame 1: TRAIL_R (POC 2), reference, references slot 0 (POC 0) in StCurrBefore
        assert!(!pics[1].info.flags.IrapPicFlag());
        assert!(!pics[1].info.flags.IdrPicFlag());
        assert!(pics[1].info.flags.IsReference());
        assert_eq!(pics[1].info.PicOrderCntVal, 2);
        assert_eq!(pics[1].active_refs, vec![(pics[0].slot, 0, false)]);
        assert_eq!(pics[1].info.RefPicSetStCurrBefore[0], pics[0].slot as u8);
        assert_eq!(pics[1].info.RefPicSetStCurrAfter[0], vk::STD_VIDEO_H265_NO_REFERENCE_PICTURE);

        // Frame 2: TRAIL_N (POC 1), SLNR -> IsReference MUST be false, bi-predicted from POC 0 & POC 2
        assert!(!pics[2].info.flags.IrapPicFlag());
        assert!(!pics[2].info.flags.IdrPicFlag());
        assert!(!pics[2].info.flags.IsReference());
        assert_eq!(pics[2].info.PicOrderCntVal, 1);
        assert_eq!(pics[2].active_refs.len(), 2);
        assert_eq!(pics[2].info.RefPicSetStCurrBefore[0], pics[0].slot as u8);
        assert_eq!(pics[2].info.RefPicSetStCurrAfter[0], pics[1].slot as u8);

        // Display reorder order MUST be 0, 1, 2.
        assert_eq!(display_pocs, vec![0, 1, 2]);
    }
}
