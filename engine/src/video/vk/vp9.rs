//! Stateless Vulkan Video VP9 decoder (`VK_KHR_video_decode_vp9`).
//!
//! Wires the pure-Rust Annex B superframe splitter and Section 6.2 header parser
//! in [`super::vp9_parser`] to [`super::session::VideoSession`] with zero external
//! parser dependencies.
//!
//! Key Vulkan Video VP9 invariants enforced here:
//! - `VkVideoSessionParametersKHR::NULL` everywhere (`VUID-10794`: VP9 has no session params).
//! - No `DpbSlotInfo` `pNext` chain on setup or reference slots.
//! - 9-10 physical DPB slots (`0..slot_count`) backing VP9's 8 logical `ref_frame_map` slots plus
//!   1 setup slot (10 in COINCIDE mode when `max_dpb_slots >= 10` so multi-visible superframes
//!   never collide with queued display slots), with non-NULL `pSetupReferenceSlot` even when
//!   `refresh_frame_flags == 0` (`VUID-08376`).
//! - Strict bijection between non-negative `referenceNameSlotIndices` and deduplicated
//!   `pReferenceSlots` (`VUID-10809` / `VUID-10810`), carrying per-reference coded extents
//!   for mid-GOP spatial scaling without recreating `VkVideoSessionKHR`.
//! - Safe `show_existing_frame` display in both COINCIDE (`DpbSlot`) and DISTINCT (`AuxDst`)
//!   modes, pinning `AuxDst` surfaces referenced by `ref_map` until evicted and displayed.

use std::ptr::null;
use std::sync::Arc;

use super::device::VkContext;
use super::session::{
    CodecProfile, DecodeRefSlot, DecodeSubmit, DisplayTarget, SessionCaps, VideoProfileSpec, VideoSession,
    align_up, align_up_u64, query_video_caps,
};
use super::shader::{ChromaSiting, ColorMatrix};
use super::vp9_parser::{
    LOOP_FILTER_ADJUSTMENTS, MAX_FRAMES_IN_SUPERFRAME, MAX_REF_FRAMES, MAX_SEGMENTATION_PRED_PROB,
    MAX_SEGMENTATION_TREE_PROBS, MAX_SEGMENTS, NUM_REF_FRAMES, REFS_PER_FRAME, SEG_LVL_MAX,
    Vp9ChromaSubsampling, Vp9ColorConfig, Vp9ColorSpace, Vp9Frame, Vp9FrameHeader, Vp9FrameType,
    Vp9InterpolationFilter, Vp9LoopFilter, Vp9Parser, Vp9Profile, Vp9Segmentation, split_superframe_into,
};
use super::{CodecPipeline, DecodeStatus, ReadyPicture};
use crate::video::vk_sys as vk;

/// Minimum physical DPB slot count: 8 logical VP9 reference frames plus 1 current setup slot.
const VP9_MIN_DPB_SLOTS: u32 = (NUM_REF_FRAMES + 1) as u32;
/// Preferred COINCIDE physical DPB slot count when `max_dpb_slots >= 10`: gives 1 extra spare
/// slot so rare multi-shown-frame superframes never collide with queued `DpbSlot` displays.
const VP9_COINCIDE_DPB_SLOTS: u32 = (NUM_REF_FRAMES + 2) as u32;
/// Maximum active reference frames per VP9 inter picture (`LAST`, `GOLDEN`, `ALTREF`).
const VP9_MAX_ACTIVE_REFS: u32 = REFS_PER_FRAME as u32;

// Verify compile-time 1:1 array dimension match between `vp9_parser` and Khronos `vk_video` std headers.
const _: () = {
    assert!(NUM_REF_FRAMES == vk::STD_VIDEO_VP9_NUM_REF_FRAMES);
    assert!(REFS_PER_FRAME == vk::STD_VIDEO_VP9_REFS_PER_FRAME);
    assert!(REFS_PER_FRAME == vk::VK_MAX_VIDEO_VP9_REFERENCES_PER_FRAME_KHR);
    assert!(MAX_REF_FRAMES == vk::STD_VIDEO_VP9_MAX_REF_FRAMES);
    assert!(LOOP_FILTER_ADJUSTMENTS == vk::STD_VIDEO_VP9_LOOP_FILTER_ADJUSTMENTS);
    assert!(MAX_SEGMENTS == vk::STD_VIDEO_VP9_MAX_SEGMENTS);
    assert!(SEG_LVL_MAX == vk::STD_VIDEO_VP9_SEG_LVL_MAX);
    assert!(MAX_SEGMENTATION_TREE_PROBS == vk::STD_VIDEO_VP9_MAX_SEGMENTATION_TREE_PROBS);
    assert!(MAX_SEGMENTATION_PRED_PROB == vk::STD_VIDEO_VP9_MAX_SEGMENTATION_PRED_PROB);
};

/// Metadata stored for each of the 8 logical VP9 reference slots (`ref_frame_map[0..8]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RefEntry {
    dpb_slot: u32,
    width: u32,
    height: u32,
    sub_x: u32,
    sub_y: u32,
    bit_depth: u8,
    full_range: bool,
    matrix: ColorMatrix,
    /// Pinned `AuxDst` surface index in DISTINCT mode (`None` in COINCIDE mode).
    aux_dst: Option<u32>,
}

impl RefEntry {
    fn to_ready_picture(self, pts_us: i64) -> ReadyPicture {
        ReadyPicture {
            target: match self.aux_dst {
                Some(aux) => DisplayTarget::AuxDst(aux),
                None => DisplayTarget::DpbSlot(self.dpb_slot),
            },
            pts_us,
            crop_x: 0,
            crop_y: 0,
            crop_w: self.width,
            crop_h: self.height,
            sub_x: self.sub_x,
            sub_y: self.sub_y,
            bit_depth: self.bit_depth,
            full_range: self.full_range,
            matrix: self.matrix,
            siting: ChromaSiting::Center,
        }
    }
}

/// Stack-allocated list of up to 9 `AuxDst` indices freed by a single DPB refresh.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct FreedAuxList {
    slots: [u32; VP9_MIN_DPB_SLOTS as usize],
    len: usize,
}

impl FreedAuxList {
    fn push_unique(&mut self, aux: u32) {
        if !self.slots[..self.len].contains(&aux) && self.len < self.slots.len() {
            self.slots[self.len] = aux;
            self.len += 1;
        }
    }

    fn as_slice(&self) -> &[u32] {
        &self.slots[..self.len]
    }
}

/// Pure-CPU VP9 DPB slot allocator, 8->9/10 logical-to-physical mapping, and `AuxDst`
/// lifetime tracker (COINCIDE + DISTINCT + `show_existing_frame`).
#[derive(Clone, Debug)]
struct Vp9DpbState {
    slot_count: u32,
    seen_intra: bool,
    ref_map: [Option<RefEntry>; NUM_REF_FRAMES],
    pending_dpb_display: [u16; VP9_COINCIDE_DPB_SLOTS as usize],
    pending_aux_display: Vec<u16>,
}

impl Vp9DpbState {
    fn new() -> Self {
        Self {
            slot_count: VP9_MIN_DPB_SLOTS,
            seen_intra: false,
            ref_map: [None; NUM_REF_FRAMES],
            pending_dpb_display: [0; VP9_COINCIDE_DPB_SLOTS as usize],
            pending_aux_display: Vec::new(),
        }
    }

    fn set_slot_count(&mut self, slot_count: u32) {
        self.slot_count = slot_count.clamp(VP9_MIN_DPB_SLOTS, VP9_COINCIDE_DPB_SLOTS);
    }

    fn reset(&mut self) {
        self.seen_intra = false;
        self.ref_map = [None; NUM_REF_FRAMES];
        self.pending_dpb_display = [0; VP9_COINCIDE_DPB_SLOTS as usize];
        self.pending_aux_display.clear();
    }

    /// Pick a physical DPB slot `0..self.slot_count` that is neither referenced by any of
    /// the 8 logical `ref_map` slots nor awaiting compute display in `out`.
    fn pick_free_slot(&self) -> Result<u32, String> {
        let mut ref_used_mask = 0u16;
        for entry in self.ref_map.iter().flatten() {
            if entry.dpb_slot < self.slot_count {
                ref_used_mask |= 1u16 << entry.dpb_slot;
            }
        }
        for s in 0..self.slot_count {
            if (ref_used_mask & (1u16 << s)) == 0 && self.pending_dpb_display[s as usize] == 0 {
                return Ok(s);
            }
        }
        Err(format!(
            "all {} VP9 DPB slots are occupied by active references or pending display frames",
            self.slot_count
        ))
    }

    /// Build `referenceNameSlotIndices` and deduplicated `DecodeRefSlot` list satisfying
    /// `VUID-10809` / `VUID-10810` bijection without heap allocation.
    fn build_refs(&self, hdr: &Vp9FrameHeader) -> Result<([i32; 3], [DecodeRefSlot; 3], usize), String> {
        let dummy = DecodeRefSlot {
            slot_index: 0,
            coded_extent: vk::VkExtent2D { width: 0, height: 0 },
            dpb_slot_info_p_next: null(),
        };
        let mut ref_name_slots = [-1i32; REFS_PER_FRAME];
        let mut ref_slots = [dummy; REFS_PER_FRAME];
        let mut ref_count = 0usize;

        if hdr.is_intra() {
            return Ok((ref_name_slots, ref_slots, 0));
        }

        for k in 0..REFS_PER_FRAME {
            let logical = usize::from(hdr.ref_frame_idx[k]);
            let entry = self.ref_map.get(logical).copied().flatten().ok_or_else(|| {
                format!("VP9 inter frame references unpopulated logical ref slot {logical}")
            })?;
            ref_name_slots[k] = entry.dpb_slot as i32;

            let already_listed = ref_slots[..ref_count].iter().any(|slot| slot.slot_index == entry.dpb_slot);
            if !already_listed {
                ref_slots[ref_count] = DecodeRefSlot {
                    slot_index: entry.dpb_slot,
                    coded_extent: vk::VkExtent2D { width: entry.width, height: entry.height },
                    dpb_slot_info_p_next: null(),
                };
                ref_count += 1;
            }
        }

        Ok((ref_name_slots, ref_slots, ref_count))
    }

    /// Commit a successfully decoded picture into `ref_map` (according to `refresh_frame_flags`),
    /// track pending display if `shown`, and return any `AuxDst` surfaces that are now both
    /// unreferenced by `ref_map` and not pending display.
    fn commit_decoded(
        &mut self,
        is_intra: bool,
        refresh_frame_flags: u8,
        entry: RefEntry,
        shown: bool,
    ) -> FreedAuxList {
        if is_intra {
            self.seen_intra = true;
        }
        if shown {
            self.mark_pending_display(entry);
        }

        let mut evicted_aux = [None::<u32>; NUM_REF_FRAMES];
        for (i, slot) in self.ref_map.iter_mut().enumerate() {
            if (refresh_frame_flags & (1u8 << i)) != 0 {
                evicted_aux[i] = slot.and_then(|old| old.aux_dst);
                *slot = Some(entry);
            }
        }

        let mut freed = FreedAuxList::default();
        // Discardable invisible frame in DISTINCT mode: neither shown nor stored in `ref_map`.
        if let Some(aux) = entry.aux_dst
            && refresh_frame_flags == 0
            && !shown
        {
            freed.push_unique(aux);
        }
        for old_aux in evicted_aux.into_iter().flatten() {
            if !self.is_aux_in_refs(old_aux) && self.pending_aux_count(old_aux) == 0 {
                freed.push_unique(old_aux);
            }
        }
        freed
    }

    /// Look up and pin a logical reference slot for `show_existing_frame == 1`.
    fn mark_show_existing(&mut self, idx: u8) -> Option<RefEntry> {
        let entry = self.ref_map.get(usize::from(idx)).copied().flatten()?;
        self.mark_pending_display(entry);
        Some(entry)
    }

    /// Release one pending display reference after compute conversion finishes.
    /// Returns `Some(aux)` when an `AuxDst` surface can now be recycled to `VideoSession`.
    fn finish_display(&mut self, target: DisplayTarget) -> Option<u32> {
        match target {
            DisplayTarget::DpbSlot(slot) => {
                if let Some(cnt) = self.pending_dpb_display.get_mut(slot as usize) {
                    *cnt = cnt.saturating_sub(1);
                }
                None
            }
            DisplayTarget::AuxDst(aux) => {
                if let Some(cnt) = self.pending_aux_display.get_mut(aux as usize) {
                    *cnt = cnt.saturating_sub(1);
                }
                if self.pending_aux_count(aux) == 0 && !self.is_aux_in_refs(aux) { Some(aux) } else { None }
            }
        }
    }

    fn mark_pending_display(&mut self, entry: RefEntry) {
        if let Some(aux) = entry.aux_dst {
            let idx = aux as usize;
            if self.pending_aux_display.len() <= idx {
                self.pending_aux_display.resize(idx + 1, 0);
            }
            self.pending_aux_display[idx] = self.pending_aux_display[idx].saturating_add(1);
        } else if let Some(cnt) = self.pending_dpb_display.get_mut(entry.dpb_slot as usize) {
            *cnt = cnt.saturating_add(1);
        }
    }

    fn is_aux_in_refs(&self, aux: u32) -> bool {
        self.ref_map.iter().flatten().any(|e| e.aux_dst == Some(aux))
    }

    fn pending_aux_count(&self, aux: u32) -> u16 {
        self.pending_aux_display.get(aux as usize).copied().unwrap_or(0)
    }
}

/// Pure-CPU session action decision for an incoming coded VP9 frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SessionAction {
    /// Existing `VideoSession` covers profile and coded extent (supports mid-GOP scaling).
    Reuse,
    /// Create initial `VideoSession` (or recreate cleanly on an intra frame).
    CreateOrRecreate,
    /// Frame cannot be decoded in Vulkan Video (below `minCodedExtent`, or inter-frame
    /// upscale/profile change requiring session recreation that would destroy active DPB).
    Unsupported,
}

fn decide_session_action(
    existing: Option<(VideoProfileSpec, vk::VkExtent2D, vk::VkExtent2D)>,
    want_profile: VideoProfileSpec,
    width: u32,
    height: u32,
    is_intra: bool,
) -> SessionAction {
    let Some((cur_profile, backed_extent, min_extent)) = existing else {
        return SessionAction::CreateOrRecreate;
    };
    if cur_profile == want_profile && width <= backed_extent.width && height <= backed_extent.height {
        if width < min_extent.width || height < min_extent.height {
            return SessionAction::Unsupported;
        }
        return SessionAction::Reuse;
    }
    if is_intra { SessionAction::CreateOrRecreate } else { SessionAction::Unsupported }
}

/// Check whether queried Vulkan Video capabilities can decode VP9 frames of `(width, height)`.
fn validate_session_caps(caps: &SessionCaps, width: u32, height: u32) -> bool {
    if caps.max_dpb_slots < VP9_MIN_DPB_SLOTS || caps.max_active_refs < VP9_MAX_ACTIVE_REFS {
        return false;
    }
    if width == 0 || height == 0 {
        return false;
    }
    if width < caps.min_coded_extent.width || height < caps.min_coded_extent.height {
        return false;
    }
    let aligned_w = align_up(width.max(16), caps.picture_access_granularity.width);
    let aligned_h = align_up(height.max(16), caps.picture_access_granularity.height);
    aligned_w <= caps.max_coded_extent.width && aligned_h <= caps.max_coded_extent.height
}

/// Choose physical DPB slot count (`10` in COINCIDE mode when `max_dpb_slots >= 10`, else `9`).
fn choose_dpb_slots(caps: &SessionCaps) -> u32 {
    if !caps.use_distinct && caps.max_dpb_slots >= VP9_COINCIDE_DPB_SLOTS {
        VP9_COINCIDE_DPB_SLOTS
    } else {
        VP9_MIN_DPB_SLOTS
    }
}

/// Map parsed VP9 header fields to a Vulkan Video profile specification.
fn build_profile_spec(hdr: &Vp9FrameHeader) -> Result<VideoProfileSpec, String> {
    let chroma = match hdr.color_config.chroma_subsampling()? {
        Vp9ChromaSubsampling::Yuv420 => vk::VK_VIDEO_CHROMA_SUBSAMPLING_420_BIT_KHR,
        Vp9ChromaSubsampling::Yuv422 => vk::VK_VIDEO_CHROMA_SUBSAMPLING_422_BIT_KHR,
        Vp9ChromaSubsampling::Yuv444 => vk::VK_VIDEO_CHROMA_SUBSAMPLING_444_BIT_KHR,
    };
    let bit_depth = VideoProfileSpec::bit_depth_flag(hdr.color_config.bit_depth)?;
    Ok(VideoProfileSpec {
        codec: CodecProfile::Vp9 { profile: map_vp9_profile(hdr.profile) },
        chroma_subsampling: chroma,
        luma_bit_depth: bit_depth,
        chroma_bit_depth: bit_depth,
    })
}

/// Validate bitstream slice offsets against `VUID-10806` / `10807` / `10808`.
///
/// `VideoSession::decode_picture` stages the unpacked frame starting at offset `0` and
/// sets `srcBufferRange = align_up_u64(frame_len, min_bitstream_size_align)`.
fn validate_bitstream_offsets(
    hdr: &Vp9FrameHeader,
    frame_len: usize,
    min_bitstream_size_align: u64,
) -> Result<(u32, u32, u32), String> {
    if frame_len == 0 {
        return Err("empty VP9 subframe".to_owned());
    }
    let uncompressed_off = 0u32;
    let compressed_off = hdr.uncompressed_header_size;
    let tiles_off = hdr.tiles_offset;
    if compressed_off > tiles_off {
        return Err(format!("VP9 compressed_header_offset ({compressed_off}) > tiles_offset ({tiles_off})"));
    }
    if (tiles_off as usize) > frame_len {
        return Err(format!("VP9 tiles_offset ({tiles_off}) exceeds subframe length ({frame_len})"));
    }
    let src_range = align_up_u64(frame_len as u64, min_bitstream_size_align);
    if u64::from(uncompressed_off) >= src_range
        || u64::from(compressed_off) >= src_range
        || u64::from(tiles_off) >= src_range
    {
        return Err(format!(
            "VP9 header/tile offsets ({uncompressed_off}, {compressed_off}, {tiles_off}) must be < srcBufferRange ({src_range})"
        ));
    }
    Ok((uncompressed_off, compressed_off, tiles_off))
}

#[inline]
const fn map_vp9_profile(profile: Vp9Profile) -> vk::StdVideoVP9Profile {
    match profile {
        Vp9Profile::Profile0 => vk::STD_VIDEO_VP9_PROFILE_0,
        Vp9Profile::Profile1 => vk::STD_VIDEO_VP9_PROFILE_1,
        Vp9Profile::Profile2 => vk::STD_VIDEO_VP9_PROFILE_2,
        Vp9Profile::Profile3 => vk::STD_VIDEO_VP9_PROFILE_3,
    }
}

#[inline]
const fn map_vp9_frame_type(frame_type: Vp9FrameType) -> vk::StdVideoVP9FrameType {
    match frame_type {
        Vp9FrameType::Key => vk::STD_VIDEO_VP9_FRAME_TYPE_KEY,
        Vp9FrameType::NonKey => vk::STD_VIDEO_VP9_FRAME_TYPE_NON_KEY,
    }
}

#[inline]
const fn map_vp9_color_space(cs: Vp9ColorSpace) -> vk::StdVideoVP9ColorSpace {
    match cs {
        Vp9ColorSpace::Unknown => vk::STD_VIDEO_VP9_COLOR_SPACE_UNKNOWN,
        Vp9ColorSpace::Bt601 => vk::STD_VIDEO_VP9_COLOR_SPACE_BT_601,
        Vp9ColorSpace::Bt709 => vk::STD_VIDEO_VP9_COLOR_SPACE_BT_709,
        Vp9ColorSpace::Smpte170 => vk::STD_VIDEO_VP9_COLOR_SPACE_SMPTE_170,
        Vp9ColorSpace::Smpte240 => vk::STD_VIDEO_VP9_COLOR_SPACE_SMPTE_240,
        Vp9ColorSpace::Bt2020 => vk::STD_VIDEO_VP9_COLOR_SPACE_BT_2020,
        Vp9ColorSpace::Reserved => vk::STD_VIDEO_VP9_COLOR_SPACE_RESERVED,
        Vp9ColorSpace::Rgb => vk::STD_VIDEO_VP9_COLOR_SPACE_RGB,
    }
}

#[inline]
const fn map_vp9_interp_filter(f: Vp9InterpolationFilter) -> vk::StdVideoVP9InterpolationFilter {
    match f {
        Vp9InterpolationFilter::EightTap => vk::STD_VIDEO_VP9_INTERPOLATION_FILTER_EIGHTTAP,
        Vp9InterpolationFilter::EightTapSmooth => vk::STD_VIDEO_VP9_INTERPOLATION_FILTER_EIGHTTAP_SMOOTH,
        Vp9InterpolationFilter::EightTapSharp => vk::STD_VIDEO_VP9_INTERPOLATION_FILTER_EIGHTTAP_SHARP,
        Vp9InterpolationFilter::Bilinear => vk::STD_VIDEO_VP9_INTERPOLATION_FILTER_BILINEAR,
        Vp9InterpolationFilter::Switchable => vk::STD_VIDEO_VP9_INTERPOLATION_FILTER_SWITCHABLE,
    }
}

#[inline]
const fn color_matrix_for(cs: Vp9ColorSpace, height: u32) -> ColorMatrix {
    match cs {
        Vp9ColorSpace::Bt601 | Vp9ColorSpace::Smpte170 | Vp9ColorSpace::Smpte240 => ColorMatrix::Bt601,
        Vp9ColorSpace::Bt709 => ColorMatrix::Bt709,
        Vp9ColorSpace::Bt2020 => ColorMatrix::Bt2020,
        Vp9ColorSpace::Rgb => ColorMatrix::Identity,
        Vp9ColorSpace::Unknown | Vp9ColorSpace::Reserved => {
            if height >= 720 {
                ColorMatrix::Bt709
            } else {
                ColorMatrix::Bt601
            }
        }
    }
}

#[inline]
const fn subsampling_divisors(cc: &Vp9ColorConfig) -> (u32, u32) {
    (if cc.subsampling_x { 2 } else { 1 }, if cc.subsampling_y { 2 } else { 1 })
}

fn build_std_color_config(cc: &Vp9ColorConfig) -> vk::StdVideoVP9ColorConfig {
    vk::StdVideoVP9ColorConfig {
        flags: vk::StdVideoVP9ColorConfigFlags::default().with_color_range(cc.color_range),
        BitDepth: cc.bit_depth,
        subsampling_x: u8::from(cc.subsampling_x),
        subsampling_y: u8::from(cc.subsampling_y),
        reserved1: 0,
        color_space: map_vp9_color_space(cc.color_space),
    }
}

fn build_std_loop_filter(lf: &Vp9LoopFilter) -> vk::StdVideoVP9LoopFilter {
    vk::StdVideoVP9LoopFilter {
        flags: vk::StdVideoVP9LoopFilterFlags::default()
            .with_loop_filter_delta_enabled(lf.delta_enabled)
            .with_loop_filter_delta_update(lf.delta_update),
        loop_filter_level: lf.level,
        loop_filter_sharpness: lf.sharpness,
        update_ref_delta: lf.update_ref_delta_mask,
        loop_filter_ref_deltas: lf.ref_deltas,
        update_mode_delta: lf.update_mode_delta_mask,
        loop_filter_mode_deltas: lf.mode_deltas,
    }
}

fn build_std_segmentation(seg: &Vp9Segmentation) -> vk::StdVideoVP9Segmentation {
    vk::StdVideoVP9Segmentation {
        flags: vk::StdVideoVP9SegmentationFlags::default()
            .with_segmentation_update_map(seg.update_map)
            .with_segmentation_temporal_update(seg.temporal_update)
            .with_segmentation_update_data(seg.update_data)
            .with_segmentation_abs_or_delta_update(seg.abs_or_delta_update),
        segmentation_tree_probs: seg.tree_probs,
        segmentation_pred_prob: seg.pred_probs,
        FeatureEnabled: seg.feature_enabled_mask,
        FeatureData: seg.feature_data,
    }
}

fn build_std_picture_info(
    hdr: &Vp9FrameHeader,
    p_color_config: *const vk::StdVideoVP9ColorConfig,
    p_loop_filter: *const vk::StdVideoVP9LoopFilter,
    p_segmentation: *const vk::StdVideoVP9Segmentation,
) -> vk::StdVideoDecodeVP9PictureInfo {
    vk::StdVideoDecodeVP9PictureInfo {
        flags: vk::StdVideoDecodeVP9PictureInfoFlags::default()
            .with_error_resilient_mode(hdr.error_resilient_mode)
            .with_intra_only(hdr.intra_only)
            .with_allow_high_precision_mv(hdr.allow_high_precision_mv)
            .with_refresh_frame_context(hdr.refresh_frame_context)
            .with_frame_parallel_decoding_mode(hdr.frame_parallel_decoding_mode)
            .with_segmentation_enabled(hdr.segmentation_enabled)
            .with_show_frame(hdr.show_frame)
            .with_UsePrevFrameMvs(hdr.use_prev_frame_mvs),
        profile: map_vp9_profile(hdr.profile),
        frame_type: map_vp9_frame_type(hdr.frame_type),
        frame_context_idx: hdr.frame_context_idx,
        reset_frame_context: hdr.reset_frame_context,
        refresh_frame_flags: hdr.refresh_frame_flags,
        ref_frame_sign_bias_mask: hdr.ref_frame_sign_bias_mask,
        interpolation_filter: map_vp9_interp_filter(hdr.interpolation_filter),
        base_q_idx: hdr.base_q_idx,
        delta_q_y_dc: hdr.delta_q_y_dc,
        delta_q_uv_dc: hdr.delta_q_uv_dc,
        delta_q_uv_ac: hdr.delta_q_uv_ac,
        tile_cols_log2: hdr.tile_cols_log2,
        tile_rows_log2: hdr.tile_rows_log2,
        reserved1: [0; 3],
        pColorConfig: p_color_config,
        pLoopFilter: p_loop_filter,
        pSegmentation: p_segmentation,
    }
}

/// Stateless Vulkan Video VP9 decoder implementing [`CodecPipeline`].
pub struct Vp9VkDecoder {
    ctx: Arc<VkContext>,
    parser: Vp9Parser,
    dpb: Vp9DpbState,
    session: Option<VideoSession>,
}

impl Vp9VkDecoder {
    /// Create a VP9 Vulkan Video decoder bound to `ctx`.
    ///
    /// Lazily defers `VkVideoSessionKHR` allocation until the first intra frame
    /// reveals stream profile, chroma subsampling, bit depth, and coded extent.
    pub fn new(ctx: Arc<VkContext>) -> Result<Self, String> {
        if !ctx.ext.video_decode_vp9
            || (ctx.decode_codec_ops & vk::VK_VIDEO_CODEC_OPERATION_DECODE_VP9_BIT_KHR) == 0
        {
            return Err("Vulkan device does not support VK_KHR_video_decode_vp9".to_owned());
        }
        Ok(Self { ctx, parser: Vp9Parser::new(), dpb: Vp9DpbState::new(), session: None })
    }

    /// Ensure `self.session` is ready for `(spec, width, height)`.
    ///
    /// Returns `Ok(true)` if the session is ready, `Ok(false)` if the stream is
    /// unsupported by this GPU (caller should return [`DecodeStatus::Unsupported`]),
    /// and `Err` on a runtime Vulkan allocation failure.
    fn ensure_session(
        &mut self,
        spec: VideoProfileSpec,
        width: u32,
        height: u32,
        is_intra: bool,
        out: &mut Vec<ReadyPicture>,
        out_start: usize,
    ) -> Result<bool, String> {
        let existing =
            self.session.as_ref().map(|s| (s.profile(), s.backed_extent(), s.caps().min_coded_extent));
        match decide_session_action(existing, spec, width, height, is_intra) {
            SessionAction::Reuse => return Ok(true),
            SessionAction::Unsupported => return Ok(false),
            SessionAction::CreateOrRecreate => {}
        }

        let Ok(caps) = query_video_caps(&self.ctx, spec) else {
            return Ok(false);
        };
        if !validate_session_caps(&caps, width, height) {
            return Ok(false);
        }

        // Release old session VRAM before allocating the new one. If an earlier subframe
        // inside the same superframe already queued display targets from the old session,
        // drop those stale targets so compute never reads from a newly created session.
        if self.session.take().is_some() {
            out.truncate(out_start);
            self.dpb.reset();
        }

        let dpb_slots = choose_dpb_slots(&caps);
        let sess =
            VideoSession::new(Arc::clone(&self.ctx), spec, width, height, dpb_slots, VP9_MAX_ACTIVE_REFS)?;
        self.dpb.set_slot_count(dpb_slots);
        self.session = Some(sess);
        Ok(true)
    }

    fn decode_coded_subframe(
        &mut self,
        subframe: &[u8],
        hdr: &Vp9FrameHeader,
        pts_us: i64,
        out: &mut Vec<ReadyPicture>,
        out_start: usize,
    ) -> Result<DecodeStatus, String> {
        let Ok(spec) = build_profile_spec(hdr) else {
            return Ok(DecodeStatus::Unsupported);
        };
        if !self.ensure_session(spec, hdr.width, hdr.height, hdr.is_intra(), out, out_start)? {
            return Ok(DecodeStatus::Unsupported);
        }

        let setup_slot = self.dpb.pick_free_slot()?;
        let (ref_name_slots, ref_slots, ref_count) = self.dpb.build_refs(hdr)?;

        let sess = self.session.as_mut().ok_or("VP9 VideoSession missing after ensure_session")?;

        let (uncompressed_off, compressed_off, tiles_off) =
            validate_bitstream_offsets(hdr, subframe.len(), sess.caps().min_bitstream_size_align)?;

        let aux_dst = if sess.needs_aux_dst(false) { Some(sess.alloc_aux_dst()?) } else { None };

        let std_color = build_std_color_config(&hdr.color_config);
        let std_lf = build_std_loop_filter(&hdr.loop_filter);
        let std_seg = build_std_segmentation(&hdr.segmentation);
        let std_pic =
            build_std_picture_info(hdr, &raw const std_color, &raw const std_lf, &raw const std_seg);
        let vp9_pic_info = vk::VkVideoDecodeVP9PictureInfoKHR {
            p_std_picture_info: &raw const std_pic,
            reference_name_slot_indices: ref_name_slots,
            uncompressed_header_offset: uncompressed_off,
            compressed_header_offset: compressed_off,
            tiles_offset: tiles_off,
            ..Default::default()
        };

        let submit = DecodeSubmit {
            bitstream: subframe,
            coded_extent: vk::VkExtent2D { width: hdr.width, height: hdr.height },
            session_params: vk::VkVideoSessionParametersKHR::NULL,
            setup_slot,
            setup_dpb_slot_info_p_next: null(),
            aux_dst,
            refs: &ref_slots[..ref_count],
            picture_info_p_next: (&raw const vp9_pic_info).cast(),
        };

        if let Err(err) = sess.decode_picture(&submit) {
            if let Some(aux) = aux_dst {
                sess.free_aux_dst(aux);
            }
            return Err(err);
        }

        let (sub_x, sub_y) = subsampling_divisors(&hdr.color_config);
        let entry = RefEntry {
            dpb_slot: setup_slot,
            width: hdr.width,
            height: hdr.height,
            sub_x,
            sub_y,
            bit_depth: hdr.color_config.bit_depth,
            full_range: hdr.color_config.color_range,
            matrix: color_matrix_for(hdr.color_config.color_space, hdr.height),
            aux_dst,
        };

        let freed = self.dpb.commit_decoded(hdr.is_intra(), hdr.refresh_frame_flags, entry, hdr.show_frame);
        for old_aux in freed.as_slice() {
            sess.free_aux_dst(*old_aux);
        }

        if hdr.show_frame {
            out.push(entry.to_ready_picture(pts_us));
        }

        Ok(DecodeStatus::Ok)
    }
}

impl CodecPipeline for Vp9VkDecoder {
    fn decode_packet(
        &mut self,
        data: &[u8],
        pts_us: i64,
        out: &mut Vec<ReadyPicture>,
    ) -> Result<DecodeStatus, String> {
        if data.is_empty() {
            return Ok(DecodeStatus::NeedMoreData);
        }

        let mut subframes: Vec<&[u8]> = Vec::with_capacity(MAX_FRAMES_IN_SUPERFRAME);
        split_superframe_into(data, &mut subframes)?;

        let out_start = out.len();
        let mut decoded_any = false;

        for subframe in subframes {
            let parsed = match self.parser.parse_frame(subframe) {
                Ok(frame) => frame,
                Err(err) => {
                    if err.contains("4:4:0") {
                        return Ok(DecodeStatus::Unsupported);
                    }
                    if !self.dpb.seen_intra && err.contains("unpopulated ref slot") {
                        continue;
                    }
                    return Err(err);
                }
            };

            match parsed {
                Vp9Frame::ShowExisting { frame_to_show_map_idx } => {
                    if !self.dpb.seen_intra || self.session.is_none() {
                        continue;
                    }
                    let Some(entry) = self.dpb.mark_show_existing(frame_to_show_map_idx) else {
                        return Err(format!(
                            "VP9 show_existing_frame references unpopulated slot {frame_to_show_map_idx}"
                        ));
                    };
                    out.push(entry.to_ready_picture(pts_us));
                    decoded_any = true;
                }
                Vp9Frame::Coded(hdr) => {
                    if !self.dpb.seen_intra && !hdr.is_intra() {
                        // Discard leading inter frames before the first keyframe / intra-only
                        // frame and keep parser state clean for the upcoming intra frame.
                        self.parser.reset();
                        continue;
                    }
                    let status = self.decode_coded_subframe(subframe, &hdr, pts_us, out, out_start)?;
                    if status == DecodeStatus::Unsupported {
                        return Ok(DecodeStatus::Unsupported);
                    }
                    decoded_any = true;
                }
            }
        }

        if decoded_any { Ok(DecodeStatus::Ok) } else { Ok(DecodeStatus::NeedMoreData) }
    }

    fn flush(&mut self, _out: &mut Vec<ReadyPicture>) -> Result<(), String> {
        // VP9 has no display reorder buffer; invisible altref frames are displayed
        // explicitly by subsequent `show_existing_frame` packets.
        Ok(())
    }

    fn reset(&mut self) -> Result<(), String> {
        self.parser.reset();
        self.dpb.reset();
        if let Some(sess) = self.session.as_mut() {
            sess.clear_aux_dsts_in_use();
            sess.reset_coding(None)?;
        }
        Ok(())
    }

    fn session(&self) -> Option<&VideoSession> {
        self.session.as_ref()
    }

    fn session_mut(&mut self) -> Option<&mut VideoSession> {
        self.session.as_mut()
    }

    fn finish_display(&mut self, target: DisplayTarget) {
        if let Some(aux) = self.dpb.finish_display(target)
            && let Some(sess) = self.session.as_mut()
        {
            sess.free_aux_dst(aux);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_header() -> Vp9FrameHeader {
        Vp9FrameHeader {
            profile: Vp9Profile::Profile0,
            frame_type: Vp9FrameType::Key,
            show_frame: true,
            error_resilient_mode: false,
            intra_only: false,
            allow_high_precision_mv: false,
            refresh_frame_context: true,
            frame_parallel_decoding_mode: true,
            segmentation_enabled: false,
            use_prev_frame_mvs: false,
            width: 1920,
            height: 1080,
            render_width: 1920,
            render_height: 1080,
            frame_context_idx: 0,
            reset_frame_context: 0,
            refresh_frame_flags: 0xFF,
            ref_frame_idx: [0, 0, 0],
            ref_frame_sign_bias_mask: 0,
            interpolation_filter: Vp9InterpolationFilter::EightTap,
            base_q_idx: 128,
            delta_q_y_dc: 0,
            delta_q_uv_dc: 0,
            delta_q_uv_ac: 0,
            tile_cols_log2: 2,
            tile_rows_log2: 0,
            lossless: false,
            uncompressed_header_size: 18,
            compressed_header_size: 24,
            tiles_offset: 42,
            color_config: Vp9ColorConfig::default(),
            loop_filter: Vp9LoopFilter::default(),
            segmentation: Vp9Segmentation::default(),
        }
    }

    fn sample_caps(max_w: u32, max_h: u32, min_w: u32, min_h: u32) -> SessionCaps {
        SessionCaps {
            effective_profile: VideoProfileSpec {
                codec: CodecProfile::Vp9 { profile: vk::STD_VIDEO_VP9_PROFILE_0 },
                chroma_subsampling: vk::VK_VIDEO_CHROMA_SUBSAMPLING_420_BIT_KHR,
                luma_bit_depth: vk::VK_VIDEO_COMPONENT_BIT_DEPTH_8_BIT_KHR,
                chroma_bit_depth: vk::VK_VIDEO_COMPONENT_BIT_DEPTH_8_BIT_KHR,
            },
            dpb_coincide: true,
            dpb_distinct: false,
            separate_reference_images: true,
            picture_access_granularity: vk::VkExtent2D { width: 64, height: 64 },
            min_coded_extent: vk::VkExtent2D { width: min_w, height: min_h },
            max_coded_extent: vk::VkExtent2D { width: max_w, height: max_h },
            min_bitstream_offset_align: 256,
            min_bitstream_size_align: 256,
            max_dpb_slots: 9,
            max_active_refs: 3,
            dpb_format: vk::VK_FORMAT_G8_B8R8_2PLANE_420_UNORM,
            dst_format: vk::VK_FORMAT_G8_B8R8_2PLANE_420_UNORM,
            dpb_supports_sampled: true,
            dst_supports_sampled: true,
            film_grain_supported: false,
            use_distinct: false,
            use_layered_dpb: false,
        }
    }

    fn make_entry(dpb_slot: u32, width: u32, height: u32, aux_dst: Option<u32>) -> RefEntry {
        RefEntry {
            dpb_slot,
            width,
            height,
            sub_x: 2,
            sub_y: 2,
            bit_depth: 8,
            full_range: false,
            matrix: ColorMatrix::Bt709,
            aux_dst,
        }
    }

    /// Minimal MSB-first bit writer for building real VP9 Section 6.2 test frames.
    struct BitWriter {
        bytes: Vec<u8>,
        cur: u8,
        used: u8,
    }

    impl BitWriter {
        fn new() -> Self {
            Self { bytes: Vec::new(), cur: 0, used: 0 }
        }

        fn write_bit(&mut self, b: bool) {
            self.cur = (self.cur << 1) | u8::from(b);
            self.used += 1;
            if self.used == 8 {
                self.bytes.push(self.cur);
                self.cur = 0;
                self.used = 0;
            }
        }

        fn write_bits(&mut self, val: u32, n: u8) {
            for shift in (0..n).rev() {
                self.write_bit(((val >> shift) & 1) != 0);
            }
        }

        fn byte_align(&mut self) {
            if self.used > 0 {
                self.cur <<= 8 - self.used;
                self.bytes.push(self.cur);
                self.cur = 0;
                self.used = 0;
            }
        }

        fn finish(mut self) -> Vec<u8> {
            self.byte_align();
            self.bytes
        }
    }

    /// Build a valid VP9 Profile 0 or Profile 2 keyframe with compressed header + tile payload.
    #[allow(clippy::too_many_arguments)]
    fn build_vp9_keyframe(
        profile: u8,
        ten_bit: bool,
        color_space: u32,
        full_range: bool,
        width: u32,
        height: u32,
        compressed_hdr_len: u16,
        tile_payload_len: usize,
    ) -> Vec<u8> {
        let mut w = BitWriter::new();
        w.write_bits(0x2, 2); // frame_marker
        w.write_bit((profile & 1) != 0); // profile_low_bit
        w.write_bit(((profile >> 1) & 1) != 0); // profile_high_bit
        if profile == 3 {
            w.write_bit(false); // reserved_zero
        }
        w.write_bit(false); // show_existing_frame
        w.write_bit(false); // frame_type = KEY
        w.write_bit(true); // show_frame
        w.write_bit(false); // error_resilient_mode

        // frame_sync_code
        w.write_bits(0x49, 8);
        w.write_bits(0x83, 8);
        w.write_bits(0x42, 8);

        // color_config
        if profile >= 2 {
            w.write_bit(!ten_bit); // ten_or_twelve_bit: 0 => 10-bit, 1 => 12-bit
        }
        w.write_bits(color_space, 3);
        w.write_bit(full_range);
        if profile == 1 || profile == 3 {
            w.write_bit(true); // subsampling_x
            w.write_bit(true); // subsampling_y
            w.write_bit(false); // reserved_zero
        }

        // frame_size
        w.write_bits(width - 1, 16);
        w.write_bits(height - 1, 16);
        w.write_bit(false); // render_and_frame_size_different

        w.write_bit(true); // refresh_frame_context
        w.write_bit(false); // frame_parallel_decoding_mode
        w.write_bits(0, 2); // frame_context_idx

        // loop_filter_params
        w.write_bits(16, 6); // level
        w.write_bits(2, 3); // sharpness
        w.write_bit(true); // delta_enabled
        w.write_bit(false); // delta_update

        // quantization_params
        w.write_bits(96, 8); // base_q_idx
        w.write_bit(false); // delta_q_y_dc
        w.write_bit(false); // delta_q_uv_dc
        w.write_bit(false); // delta_q_uv_ac

        // segmentation_params
        w.write_bit(false); // segmentation_enabled

        // tile_info (min_log2 = 0 for <= 256*64, write 0 increments)
        w.write_bit(false); // tile_cols_log2 increment
        w.write_bit(false); // tile_rows_log2 increment

        // header_size_in_bytes
        w.write_bits(u32::from(compressed_hdr_len), 16);

        let mut bytes = w.finish();
        bytes.resize(bytes.len() + usize::from(compressed_hdr_len) + tile_payload_len, 0xAA);
        bytes
    }

    /// Build a valid VP9 Profile 0 inter frame referencing `[last, golden, altref]` with explicit size.
    #[allow(clippy::too_many_arguments)]
    fn build_vp9_inter_frame(
        show_frame: bool,
        refresh_flags: u8,
        ref_idx: [u8; 3],
        sign_bias: [bool; 3],
        width: u32,
        height: u32,
        compressed_hdr_len: u16,
        tile_payload_len: usize,
    ) -> Vec<u8> {
        let mut w = BitWriter::new();
        w.write_bits(0x2, 2); // frame_marker
        w.write_bit(false); // profile_low_bit
        w.write_bit(false); // profile_high_bit
        w.write_bit(false); // show_existing_frame
        w.write_bit(true); // frame_type = NON_KEY
        w.write_bit(show_frame);
        w.write_bit(false); // error_resilient_mode
        if !show_frame {
            w.write_bit(false); // intra_only
        }
        w.write_bits(0, 2); // reset_frame_context
        w.write_bits(u32::from(refresh_flags), 8);
        for k in 0..3 {
            w.write_bits(u32::from(ref_idx[k]), 3);
            w.write_bit(sign_bias[k]);
        }
        // frame_size_with_refs: 3x `found_ref = 0`, then explicit width/height.
        w.write_bit(false);
        w.write_bit(false);
        w.write_bit(false);
        w.write_bits(width - 1, 16);
        w.write_bits(height - 1, 16);
        w.write_bit(false); // render_and_frame_size_different

        w.write_bit(true); // allow_high_precision_mv
        w.write_bit(true); // is_filter_switchable

        w.write_bit(true); // refresh_frame_context
        w.write_bit(true); // frame_parallel_decoding_mode
        w.write_bits(1, 2); // frame_context_idx

        // loop_filter_params
        w.write_bits(20, 6);
        w.write_bits(1, 3);
        w.write_bit(false); // delta_enabled

        // quantization_params
        w.write_bits(110, 8);
        w.write_bit(false);
        w.write_bit(false);
        w.write_bit(false);

        // segmentation_params
        w.write_bit(false);

        // tile_info
        w.write_bit(false);
        w.write_bit(false);

        // header_size_in_bytes
        w.write_bits(u32::from(compressed_hdr_len), 16);

        let mut bytes = w.finish();
        bytes.resize(bytes.len() + usize::from(compressed_hdr_len) + tile_payload_len, 0x55);
        bytes
    }

    fn build_vp9_show_existing(slot_idx: u8) -> Vec<u8> {
        let mut w = BitWriter::new();
        w.write_bits(0x2, 2); // frame_marker
        w.write_bit(false); // profile 0
        w.write_bit(false);
        w.write_bit(true); // show_existing_frame = 1
        w.write_bits(u32::from(slot_idx), 3);
        w.finish()
    }

    fn pack_superframe(frames: &[&[u8]]) -> Vec<u8> {
        assert!((1..=8).contains(&frames.len()));
        let mut out = Vec::new();
        for f in frames {
            out.extend_from_slice(f);
        }
        // 2-byte little-endian sizes (bytes_per_size = 2 => bits 4..3 = 0b01).
        let marker = 0xC0 | (1u8 << 3) | ((frames.len() - 1) as u8);
        out.push(marker);
        for f in frames {
            out.extend_from_slice(&(f.len() as u16).to_le_bytes());
        }
        out.push(marker);
        out
    }

    #[test]
    fn profile_spec_mapping_and_440_rejection() {
        let mut hdr = sample_header();

        // Profile 0: 8-bit 4:2:0
        let spec0 = build_profile_spec(&hdr).unwrap();
        assert_eq!(
            spec0,
            VideoProfileSpec {
                codec: CodecProfile::Vp9 { profile: vk::STD_VIDEO_VP9_PROFILE_0 },
                chroma_subsampling: vk::VK_VIDEO_CHROMA_SUBSAMPLING_420_BIT_KHR,
                luma_bit_depth: vk::VK_VIDEO_COMPONENT_BIT_DEPTH_8_BIT_KHR,
                chroma_bit_depth: vk::VK_VIDEO_COMPONENT_BIT_DEPTH_8_BIT_KHR,
            }
        );

        // Profile 1: 8-bit 4:2:2
        hdr.profile = Vp9Profile::Profile1;
        hdr.color_config.subsampling_x = true;
        hdr.color_config.subsampling_y = false;
        let spec1 = build_profile_spec(&hdr).unwrap();
        assert_eq!(spec1.codec, CodecProfile::Vp9 { profile: vk::STD_VIDEO_VP9_PROFILE_1 });
        assert_eq!(spec1.chroma_subsampling, vk::VK_VIDEO_CHROMA_SUBSAMPLING_422_BIT_KHR);

        // Profile 2: 10-bit 4:2:0
        hdr.profile = Vp9Profile::Profile2;
        hdr.color_config.bit_depth = 10;
        hdr.color_config.subsampling_x = true;
        hdr.color_config.subsampling_y = true;
        let spec2 = build_profile_spec(&hdr).unwrap();
        assert_eq!(spec2.codec, CodecProfile::Vp9 { profile: vk::STD_VIDEO_VP9_PROFILE_2 });
        assert_eq!(spec2.luma_bit_depth, vk::VK_VIDEO_COMPONENT_BIT_DEPTH_10_BIT_KHR);
        assert_eq!(spec2.chroma_bit_depth, vk::VK_VIDEO_COMPONENT_BIT_DEPTH_10_BIT_KHR);

        // Profile 3: 12-bit 4:4:4
        hdr.profile = Vp9Profile::Profile3;
        hdr.color_config.bit_depth = 12;
        hdr.color_config.subsampling_x = false;
        hdr.color_config.subsampling_y = false;
        let spec3 = build_profile_spec(&hdr).unwrap();
        assert_eq!(spec3.codec, CodecProfile::Vp9 { profile: vk::STD_VIDEO_VP9_PROFILE_3 });
        assert_eq!(spec3.chroma_subsampling, vk::VK_VIDEO_CHROMA_SUBSAMPLING_444_BIT_KHR);
        assert_eq!(spec3.luma_bit_depth, vk::VK_VIDEO_COMPONENT_BIT_DEPTH_12_BIT_KHR);

        // 4:4:0 rejected cleanly (no Vulkan Video representation)
        hdr.color_config.subsampling_x = false;
        hdr.color_config.subsampling_y = true;
        assert!(build_profile_spec(&hdr).is_err());

        // Unsupported bit depth rejected
        hdr.color_config.subsampling_x = true;
        hdr.color_config.bit_depth = 9;
        assert!(build_profile_spec(&hdr).is_err());
    }

    #[test]
    fn color_matrix_and_subsampling_mapping() {
        assert_eq!(color_matrix_for(Vp9ColorSpace::Bt601, 1080), ColorMatrix::Bt601);
        assert_eq!(color_matrix_for(Vp9ColorSpace::Smpte170, 1080), ColorMatrix::Bt601);
        assert_eq!(color_matrix_for(Vp9ColorSpace::Smpte240, 1080), ColorMatrix::Bt601);
        assert_eq!(color_matrix_for(Vp9ColorSpace::Bt709, 480), ColorMatrix::Bt709);
        assert_eq!(color_matrix_for(Vp9ColorSpace::Bt2020, 480), ColorMatrix::Bt2020);
        assert_eq!(color_matrix_for(Vp9ColorSpace::Rgb, 1080), ColorMatrix::Identity);
        assert_eq!(color_matrix_for(Vp9ColorSpace::Unknown, 480), ColorMatrix::Bt601);
        assert_eq!(color_matrix_for(Vp9ColorSpace::Unknown, 720), ColorMatrix::Bt709);
        assert_eq!(color_matrix_for(Vp9ColorSpace::Reserved, 1080), ColorMatrix::Bt709);

        let cc420 = Vp9ColorConfig { subsampling_x: true, subsampling_y: true, ..Default::default() };
        let cc422 = Vp9ColorConfig { subsampling_x: true, subsampling_y: false, ..Default::default() };
        let cc444 = Vp9ColorConfig { subsampling_x: false, subsampling_y: false, ..Default::default() };
        assert_eq!(subsampling_divisors(&cc420), (2, 2));
        assert_eq!(subsampling_divisors(&cc422), (2, 1));
        assert_eq!(subsampling_divisors(&cc444), (1, 1));
    }

    #[test]
    fn vk_picture_structs_match_header_fields_1_to_1() {
        let mut hdr = sample_header();
        hdr.profile = Vp9Profile::Profile2;
        hdr.frame_type = Vp9FrameType::NonKey;
        hdr.show_frame = false;
        hdr.error_resilient_mode = true;
        hdr.intra_only = false;
        hdr.allow_high_precision_mv = true;
        hdr.refresh_frame_context = false;
        hdr.frame_parallel_decoding_mode = true;
        hdr.segmentation_enabled = true;
        hdr.use_prev_frame_mvs = true;
        hdr.frame_context_idx = 2;
        hdr.reset_frame_context = 3;
        hdr.refresh_frame_flags = 0x15;
        hdr.ref_frame_sign_bias_mask = 0b1010;
        hdr.interpolation_filter = Vp9InterpolationFilter::Switchable;
        hdr.base_q_idx = 180;
        hdr.delta_q_y_dc = -7;
        hdr.delta_q_uv_dc = 4;
        hdr.delta_q_uv_ac = -12;
        hdr.tile_cols_log2 = 3;
        hdr.tile_rows_log2 = 1;
        hdr.uncompressed_header_size = 27;
        hdr.compressed_header_size = 53;
        hdr.tiles_offset = 80;
        hdr.color_config = Vp9ColorConfig {
            color_range: true,
            bit_depth: 10,
            subsampling_x: true,
            subsampling_y: true,
            color_space: Vp9ColorSpace::Bt2020,
        };
        hdr.loop_filter = Vp9LoopFilter {
            delta_enabled: true,
            delta_update: true,
            level: 31,
            sharpness: 5,
            update_ref_delta_mask: 0b1011,
            ref_deltas: [2, -3, 4, -5],
            update_mode_delta_mask: 0b10,
            mode_deltas: [-6, 7],
        };
        hdr.segmentation = Vp9Segmentation {
            update_map: true,
            temporal_update: true,
            update_data: true,
            abs_or_delta_update: true,
            tree_probs: [10, 20, 30, 40, 50, 60, 70],
            pred_probs: [111, 222, 255],
            feature_enabled_mask: [0b0001, 0b0011, 0b0101, 0b1001, 0, 0, 0, 0b1111],
            feature_data: [
                [-12, 0, 0, 0],
                [15, -8, 0, 0],
                [0, 0, 2, 0],
                [42, 0, 0, 1],
                [0; 4],
                [0; 4],
                [0; 4],
                [-200, 30, 3, 1],
            ],
        };

        let std_color = build_std_color_config(&hdr.color_config);
        assert!(std_color.flags.color_range());
        assert_eq!(std_color.BitDepth, 10);
        assert_eq!(std_color.subsampling_x, 1);
        assert_eq!(std_color.subsampling_y, 1);
        assert_eq!(std_color.reserved1, 0);
        assert_eq!(std_color.color_space, vk::STD_VIDEO_VP9_COLOR_SPACE_BT_2020);

        let std_lf = build_std_loop_filter(&hdr.loop_filter);
        assert!(std_lf.flags.loop_filter_delta_enabled());
        assert!(std_lf.flags.loop_filter_delta_update());
        assert_eq!(std_lf.loop_filter_level, 31);
        assert_eq!(std_lf.loop_filter_sharpness, 5);
        assert_eq!(std_lf.update_ref_delta, 0b1011);
        assert_eq!(std_lf.loop_filter_ref_deltas, [2, -3, 4, -5]);
        assert_eq!(std_lf.update_mode_delta, 0b10);
        assert_eq!(std_lf.loop_filter_mode_deltas, [-6, 7]);

        let std_seg = build_std_segmentation(&hdr.segmentation);
        assert!(std_seg.flags.segmentation_update_map());
        assert!(std_seg.flags.segmentation_temporal_update());
        assert!(std_seg.flags.segmentation_update_data());
        assert!(std_seg.flags.segmentation_abs_or_delta_update());
        assert_eq!(std_seg.segmentation_tree_probs, [10, 20, 30, 40, 50, 60, 70]);
        assert_eq!(std_seg.segmentation_pred_prob, [111, 222, 255]);
        assert_eq!(std_seg.FeatureEnabled, [0b0001, 0b0011, 0b0101, 0b1001, 0, 0, 0, 0b1111]);
        assert_eq!(std_seg.FeatureData[0], [-12, 0, 0, 0]);
        assert_eq!(std_seg.FeatureData[7], [-200, 30, 3, 1]);

        let std_pic =
            build_std_picture_info(&hdr, &raw const std_color, &raw const std_lf, &raw const std_seg);
        assert!(std_pic.flags.error_resilient_mode());
        assert!(!std_pic.flags.intra_only());
        assert!(std_pic.flags.allow_high_precision_mv());
        assert!(!std_pic.flags.refresh_frame_context());
        assert!(std_pic.flags.frame_parallel_decoding_mode());
        assert!(std_pic.flags.segmentation_enabled());
        assert!(!std_pic.flags.show_frame());
        assert!(std_pic.flags.UsePrevFrameMvs());
        assert_eq!(std_pic.profile, vk::STD_VIDEO_VP9_PROFILE_2);
        assert_eq!(std_pic.frame_type, vk::STD_VIDEO_VP9_FRAME_TYPE_NON_KEY);
        assert_eq!(std_pic.frame_context_idx, 2);
        assert_eq!(std_pic.reset_frame_context, 3);
        assert_eq!(std_pic.refresh_frame_flags, 0x15);
        assert_eq!(std_pic.ref_frame_sign_bias_mask, 0b1010);
        assert_eq!(std_pic.interpolation_filter, vk::STD_VIDEO_VP9_INTERPOLATION_FILTER_SWITCHABLE);
        assert_eq!(std_pic.base_q_idx, 180);
        assert_eq!(std_pic.delta_q_y_dc, -7);
        assert_eq!(std_pic.delta_q_uv_dc, 4);
        assert_eq!(std_pic.delta_q_uv_ac, -12);
        assert_eq!(std_pic.tile_cols_log2, 3);
        assert_eq!(std_pic.tile_rows_log2, 1);
        assert_eq!(std_pic.reserved1, [0; 3]);
        assert!(!std_pic.pColorConfig.is_null());
        assert!(!std_pic.pLoopFilter.is_null());
        assert!(!std_pic.pSegmentation.is_null());

        let vk_pic = vk::VkVideoDecodeVP9PictureInfoKHR {
            p_std_picture_info: &raw const std_pic,
            reference_name_slot_indices: [0, 3, 5],
            uncompressed_header_offset: 0,
            compressed_header_offset: hdr.uncompressed_header_size,
            tiles_offset: hdr.tiles_offset,
            ..Default::default()
        };
        assert_eq!(vk_pic.s_type, vk::VK_STRUCTURE_TYPE_VIDEO_DECODE_VP9_PICTURE_INFO_KHR);
        assert!(vk_pic.p_next.is_null());
        assert_eq!(vk_pic.reference_name_slot_indices, [0, 3, 5]);
        assert_eq!(vk_pic.uncompressed_header_offset, 0);
        assert_eq!(vk_pic.compressed_header_offset, 27);
        assert_eq!(vk_pic.tiles_offset, 80);
    }

    #[test]
    fn bitstream_offset_validation_enforces_vuids() {
        let mut hdr = sample_header();
        hdr.uncompressed_header_size = 18;
        hdr.compressed_header_size = 24;
        hdr.tiles_offset = 42;

        // Normal frame with align=1 and align=256
        assert_eq!(validate_bitstream_offsets(&hdr, 100, 1).unwrap(), (0, 18, 42));
        assert_eq!(validate_bitstream_offsets(&hdr, 100, 256).unwrap(), (0, 18, 42));

        // Empty frame rejected
        assert!(validate_bitstream_offsets(&hdr, 0, 256).is_err());

        // tiles_offset > frame_len rejected
        assert!(validate_bitstream_offsets(&hdr, 41, 256).is_err());

        // VUID-10808: tiles_offset == srcBufferRange (with align=1) MUST be rejected
        assert!(validate_bitstream_offsets(&hdr, 42, 1).is_err());

        // Inverted compressed_header_offset > tiles_offset rejected
        hdr.uncompressed_header_size = 50;
        assert!(validate_bitstream_offsets(&hdr, 100, 256).is_err());
    }

    #[test]
    fn session_caps_and_reuse_decisions() {
        let mut caps = sample_caps(4096, 2304, 64, 64);
        assert!(validate_session_caps(&caps, 1920, 1080));
        assert!(validate_session_caps(&caps, 4096, 2304));
        assert!(!validate_session_caps(&caps, 4097, 1080));
        assert!(!validate_session_caps(&caps, 32, 64));
        assert!(!validate_session_caps(&caps, 0, 1080));

        caps.max_dpb_slots = 8;
        assert!(!validate_session_caps(&caps, 1920, 1080));
        caps.max_dpb_slots = 9;
        caps.max_active_refs = 2;
        assert!(!validate_session_caps(&caps, 1920, 1080));

        let spec0 = caps.effective_profile;
        let mut spec2 = spec0;
        spec2.codec = CodecProfile::Vp9 { profile: vk::STD_VIDEO_VP9_PROFILE_2 };
        let backed = vk::VkExtent2D { width: 1920, height: 1088 };
        let min_ext = vk::VkExtent2D { width: 64, height: 64 };

        // Initial session creation
        assert_eq!(decide_session_action(None, spec0, 1920, 1080, true), SessionAction::CreateOrRecreate);
        // Mid-GOP spatial downscale reuses existing session without DPB loss
        assert_eq!(
            decide_session_action(Some((spec0, backed, min_ext)), spec0, 640, 360, false),
            SessionAction::Reuse
        );
        // Mid-GOP spatial upscale back within backed_extent reuses existing session
        assert_eq!(
            decide_session_action(Some((spec0, backed, min_ext)), spec0, 1920, 1080, false),
            SessionAction::Reuse
        );
        // Below min_coded_extent -> Unsupported
        assert_eq!(
            decide_session_action(Some((spec0, backed, min_ext)), spec0, 32, 32, false),
            SessionAction::Unsupported
        );
        // Exceeding backed_extent on intra frame -> Recreate
        assert_eq!(
            decide_session_action(Some((spec0, backed, min_ext)), spec0, 3840, 2160, true),
            SessionAction::CreateOrRecreate
        );
        // Exceeding backed_extent on inter frame -> Unsupported (would destroy active DPB)
        assert_eq!(
            decide_session_action(Some((spec0, backed, min_ext)), spec0, 3840, 2160, false),
            SessionAction::Unsupported
        );
        // Profile change on intra -> Recreate; on inter -> Unsupported
        assert_eq!(
            decide_session_action(Some((spec0, backed, min_ext)), spec2, 1920, 1080, true),
            SessionAction::CreateOrRecreate
        );
        assert_eq!(
            decide_session_action(Some((spec0, backed, min_ext)), spec2, 1920, 1080, false),
            SessionAction::Unsupported
        );
    }

    #[test]
    fn dpb_coincide_keyframe_inter_scaling_and_show_existing() {
        let mut dpb = Vp9DpbState::new();

        // 1. Keyframe (1920x1080): populates all 8 logical slots aliasing DPB slot 0.
        let s0 = dpb.pick_free_slot().unwrap();
        assert_eq!(s0, 0);
        let key_hdr = sample_header();
        let (idx0, _, cnt0) = dpb.build_refs(&key_hdr).unwrap();
        assert_eq!(idx0, [-1, -1, -1]);
        assert_eq!(cnt0, 0);
        let freed = dpb.commit_decoded(true, 0xFF, make_entry(s0, 1920, 1080, None), true);
        assert!(freed.as_slice().is_empty());
        assert!(dpb.seen_intra);
        assert_eq!(dpb.finish_display(DisplayTarget::DpbSlot(s0)), None);

        // 2. Invisible scaled altref (1280x720) refreshing logical slot 2 -> picks DPB slot 1.
        let s1 = dpb.pick_free_slot().unwrap();
        assert_eq!(s1, 1);
        dpb.commit_decoded(false, 1 << 2, make_entry(s1, 1280, 720, None), false);

        // 3. Inter frame referencing [LAST=0, GOLDEN=1, ALTREF=2] where logical 0 & 1 both
        //    alias DPB slot 0 and logical 2 is DPB slot 1 (1280x720).
        let mut inter_hdr = sample_header();
        inter_hdr.frame_type = Vp9FrameType::NonKey;
        inter_hdr.ref_frame_idx = [0, 1, 2];
        let (ref_indices, ref_slots, ref_cnt) = dpb.build_refs(&inter_hdr).unwrap();
        assert_eq!(ref_indices, [0, 0, 1]);
        assert_eq!(ref_cnt, 2);
        assert_eq!(ref_slots[0].slot_index, 0);
        assert_eq!(ref_slots[0].coded_extent.width, 1920);
        assert_eq!(ref_slots[0].coded_extent.height, 1080);
        assert!(ref_slots[0].dpb_slot_info_p_next.is_null());
        assert_eq!(ref_slots[1].slot_index, 1);
        assert_eq!(ref_slots[1].coded_extent.width, 1280);
        assert_eq!(ref_slots[1].coded_extent.height, 720);
        assert!(ref_slots[1].dpb_slot_info_p_next.is_null());

        // 4. Non-refresh visible frame (refresh_frame_flags == 0) in a superframe gets slot 2
        //    and queues pending display; second subframe in same superframe MUST NOT reuse slot 2!
        let s2 = dpb.pick_free_slot().unwrap();
        assert_eq!(s2, 2);
        dpb.commit_decoded(false, 0x00, make_entry(s2, 1920, 1080, None), true);
        let s3 = dpb.pick_free_slot().unwrap();
        assert_ne!(s3, s2);
        assert_eq!(s3, 3);
        dpb.finish_display(DisplayTarget::DpbSlot(s2));

        // 5. ShowExisting(2) emits DPB slot 1 with its own 1280x720 crop and does not mutate ref_map.
        let shown = dpb.mark_show_existing(2).unwrap();
        assert_eq!(shown.dpb_slot, 1);
        assert_eq!((shown.width, shown.height), (1280, 720));
        let pic = shown.to_ready_picture(42_000);
        assert_eq!(pic.target, DisplayTarget::DpbSlot(1));
        assert_eq!(pic.pts_us, 42_000);
        assert_eq!((pic.crop_x, pic.crop_y, pic.crop_w, pic.crop_h), (0, 0, 1280, 720));
        assert_eq!(pic.siting, ChromaSiting::Center);
        dpb.finish_display(pic.target);

        // 6. Saturate all 8 logical slots with distinct DPB slots 0..8 -> pick_free_slot picks 8.
        for (i, slot) in dpb.ref_map.iter_mut().enumerate() {
            *slot = Some(make_entry(i as u32, 1920, 1080, None));
        }
        assert_eq!(dpb.pick_free_slot().unwrap(), 8);
    }

    #[test]
    fn dpb_distinct_aux_pinning_show_existing_and_eviction() {
        let mut dpb = Vp9DpbState::new();

        // 1. Keyframe (show=true, refresh=0xFF, aux=0): stays pinned after finish_display.
        let s0 = dpb.pick_free_slot().unwrap();
        let freed = dpb.commit_decoded(true, 0xFF, make_entry(s0, 1920, 1080, Some(0)), true);
        assert!(freed.as_slice().is_empty());
        assert_eq!(dpb.finish_display(DisplayTarget::AuxDst(0)), None);

        // 2. Invisible altref (show=false, refresh=1<<2, aux=1): pinned for future ShowExisting.
        let s1 = dpb.pick_free_slot().unwrap();
        let freed = dpb.commit_decoded(false, 1 << 2, make_entry(s1, 1920, 1080, Some(1)), false);
        assert!(freed.as_slice().is_empty());

        // 3. Non-ref visible frame (show=true, refresh=0, aux=2): freed on finish_display.
        let s2 = dpb.pick_free_slot().unwrap();
        let freed = dpb.commit_decoded(false, 0x00, make_entry(s2, 1920, 1080, Some(2)), true);
        assert!(freed.as_slice().is_empty());
        assert_eq!(dpb.finish_display(DisplayTarget::AuxDst(2)), Some(2));

        // 4. Discardable invisible frame (show=false, refresh=0, aux=3): freed immediately.
        let s3 = dpb.pick_free_slot().unwrap();
        let freed = dpb.commit_decoded(false, 0x00, make_entry(s3, 1920, 1080, Some(3)), false);
        assert_eq!(freed.as_slice(), &[3]);

        // 5. ShowExisting(2) displays pinned AuxDst(1) twice without freeing while still in ref_map.
        for _ in 0..2 {
            let e = dpb.mark_show_existing(2).unwrap();
            assert_eq!(e.aux_dst, Some(1));
            assert_eq!(dpb.finish_display(DisplayTarget::AuxDst(1)), None);
        }

        // 6. Superframe edge case: subframe A shows aux=5 & refreshes slot 0; subframe B overwrites
        //    slot 0 with aux=6 BEFORE finish_display(AuxDst(5)) runs.
        let s4 = dpb.pick_free_slot().unwrap();
        let freed = dpb.commit_decoded(false, 1 << 0, make_entry(s4, 1920, 1080, Some(5)), true);
        assert!(freed.as_slice().is_empty());
        let s5 = dpb.pick_free_slot().unwrap();
        let freed = dpb.commit_decoded(false, 1 << 0, make_entry(s5, 1920, 1080, Some(6)), false);
        // aux=5 is still pending display, so it MUST NOT be freed yet!
        assert!(freed.as_slice().is_empty());
        // Once compute finishes displaying aux=5, it is freed immediately.
        assert_eq!(dpb.finish_display(DisplayTarget::AuxDst(5)), Some(5));

        // 7. New keyframe (show=true, refresh=0xFF, aux=7) evicts aux=0, aux=1, and aux=6 cleanly.
        let s6 = dpb.pick_free_slot().unwrap();
        let freed = dpb.commit_decoded(true, 0xFF, make_entry(s6, 1920, 1080, Some(7)), true);
        let mut sorted: Vec<u32> = freed.as_slice().to_vec();
        sorted.sort_unstable();
        assert_eq!(sorted, vec![0, 1, 6]);
    }

    #[test]
    fn end_to_end_real_superframe_and_profile2_pipeline() {
        let mut parser = Vp9Parser::new();
        let mut dpb = Vp9DpbState::new();

        // Packet 1: Profile 0 1920x1080 BT.709 keyframe
        let key_bytes = build_vp9_keyframe(0, false, 2, false, 1920, 1080, 16, 40);
        let mut subframes = Vec::new();
        split_superframe_into(&key_bytes, &mut subframes).unwrap();
        assert_eq!(subframes.len(), 1);
        let Vp9Frame::Coded(key_hdr) = parser.parse_frame(subframes[0]).unwrap() else {
            panic!("expected Coded keyframe");
        };
        let key_spec = build_profile_spec(&key_hdr).unwrap();
        assert_eq!(key_spec.codec, CodecProfile::Vp9 { profile: vk::STD_VIDEO_VP9_PROFILE_0 });
        let (u_off, c_off, t_off) = validate_bitstream_offsets(&key_hdr, subframes[0].len(), 256).unwrap();
        assert_eq!(u_off, 0);
        assert_eq!(c_off, key_hdr.uncompressed_header_size);
        assert_eq!(t_off, key_hdr.uncompressed_header_size + 16);
        let s0 = dpb.pick_free_slot().unwrap();
        dpb.commit_decoded(
            true,
            key_hdr.refresh_frame_flags,
            RefEntry {
                dpb_slot: s0,
                width: key_hdr.width,
                height: key_hdr.height,
                sub_x: 2,
                sub_y: 2,
                bit_depth: 8,
                full_range: key_hdr.color_config.color_range,
                matrix: color_matrix_for(key_hdr.color_config.color_space, key_hdr.height),
                aux_dst: None,
            },
            key_hdr.show_frame,
        );
        dpb.finish_display(DisplayTarget::DpbSlot(s0));

        // Packet 2: Annex B superframe = [invisible altref (1280x720 -> slot 2), visible inter (1920x1080 -> slot 0)]
        let altref = build_vp9_inter_frame(false, 1 << 2, [0, 0, 0], [false, false, false], 1280, 720, 8, 24);
        let inter = build_vp9_inter_frame(true, 1 << 0, [0, 1, 2], [false, true, true], 1920, 1080, 10, 30);
        let superframe = pack_superframe(&[&altref, &inter]);
        split_superframe_into(&superframe, &mut subframes).unwrap();
        assert_eq!(subframes.len(), 2);

        let Vp9Frame::Coded(alt_hdr) = parser.parse_frame(subframes[0]).unwrap() else {
            panic!("expected Coded altref");
        };
        assert!(!alt_hdr.show_frame);
        assert!(!alt_hdr.use_prev_frame_mvs); // different dimensions (1280x720 != 1920x1080)
        let s1 = dpb.pick_free_slot().unwrap();
        assert_eq!(s1, 1);
        dpb.commit_decoded(
            false,
            alt_hdr.refresh_frame_flags,
            make_entry(s1, alt_hdr.width, alt_hdr.height, None),
            alt_hdr.show_frame,
        );

        let Vp9Frame::Coded(inter_hdr) = parser.parse_frame(subframes[1]).unwrap() else {
            panic!("expected Coded inter");
        };
        assert!(inter_hdr.show_frame);
        assert_eq!(inter_hdr.ref_frame_sign_bias_mask, 0b1100);
        assert!(!inter_hdr.use_prev_frame_mvs); // prev_decoded was invisible altref!
        let (ref_indices, ref_slots, ref_cnt) = dpb.build_refs(&inter_hdr).unwrap();
        assert_eq!(ref_indices, [0, 0, 1]);
        assert_eq!(ref_cnt, 2);
        assert_eq!(ref_slots[0].coded_extent.width, 1920);
        assert_eq!(ref_slots[1].coded_extent.width, 1280);

        let std_color = build_std_color_config(&inter_hdr.color_config);
        let std_lf = build_std_loop_filter(&inter_hdr.loop_filter);
        let std_seg = build_std_segmentation(&inter_hdr.segmentation);
        let std_pic =
            build_std_picture_info(&inter_hdr, &raw const std_color, &raw const std_lf, &raw const std_seg);
        assert_eq!(std_pic.ref_frame_sign_bias_mask, 0b1100);
        assert!(!std_pic.flags.UsePrevFrameMvs());
        assert!(std_pic.flags.allow_high_precision_mv());
        assert_eq!(std_pic.interpolation_filter, vk::STD_VIDEO_VP9_INTERPOLATION_FILTER_SWITCHABLE);

        let s2 = dpb.pick_free_slot().unwrap();
        assert_eq!(s2, 2);
        dpb.commit_decoded(
            false,
            inter_hdr.refresh_frame_flags,
            make_entry(s2, inter_hdr.width, inter_hdr.height, None),
            inter_hdr.show_frame,
        );
        dpb.finish_display(DisplayTarget::DpbSlot(s2));

        // Packet 3: ShowExisting for logical slot 2 (the 1280x720 altref)
        let show_bytes = build_vp9_show_existing(2);
        split_superframe_into(&show_bytes, &mut subframes).unwrap();
        assert_eq!(
            parser.parse_frame(subframes[0]).unwrap(),
            Vp9Frame::ShowExisting { frame_to_show_map_idx: 2 }
        );
        let shown = dpb.mark_show_existing(2).unwrap();
        assert_eq!(shown.dpb_slot, 1);
        assert_eq!((shown.width, shown.height), (1280, 720));

        // Packet 4: Profile 2 10-bit BT.2020 full-range keyframe
        let hdr10 = build_vp9_keyframe(2, true, 5, true, 3840, 2160, 20, 64);
        let Vp9Frame::Coded(p2_hdr) = parser.parse_frame(&hdr10).unwrap() else {
            panic!("expected Coded Profile 2 keyframe");
        };
        let p2_spec = build_profile_spec(&p2_hdr).unwrap();
        assert_eq!(p2_spec.codec, CodecProfile::Vp9 { profile: vk::STD_VIDEO_VP9_PROFILE_2 });
        assert_eq!(p2_spec.luma_bit_depth, vk::VK_VIDEO_COMPONENT_BIT_DEPTH_10_BIT_KHR);
        assert_eq!(color_matrix_for(p2_hdr.color_config.color_space, p2_hdr.height), ColorMatrix::Bt2020);
        let p2_cc = build_std_color_config(&p2_hdr.color_config);
        assert_eq!(p2_cc.BitDepth, 10);
        assert!(p2_cc.flags.color_range());
        assert_eq!(p2_cc.color_space, vk::STD_VIDEO_VP9_COLOR_SPACE_BT_2020);
    }

    #[test]
    fn intra_only_frame_and_parser_error_contracts() {
        // 1. Real VP9 Profile 0 intra_only frame (frame_type=NonKey, show_frame=false, intra_only=true).
        let mut w = BitWriter::new();
        w.write_bits(0x2, 2); // frame_marker
        w.write_bit(false); // profile 0
        w.write_bit(false);
        w.write_bit(false); // show_existing_frame
        w.write_bit(true); // frame_type = NON_KEY
        w.write_bit(false); // show_frame = 0
        w.write_bit(false); // error_resilient_mode
        w.write_bit(true); // intra_only = 1
        w.write_bits(0, 2); // reset_frame_context
        w.write_bits(0x49, 8); // sync code
        w.write_bits(0x83, 8);
        w.write_bits(0x42, 8);
        w.write_bits(0x05, 8); // refresh_frame_flags = slots 0 and 2 only
        w.write_bits(640 - 1, 16);
        w.write_bits(360 - 1, 16);
        w.write_bit(false); // render_and_frame_size_different
        w.write_bit(false); // refresh_frame_context
        w.write_bit(true); // frame_parallel_decoding_mode
        w.write_bits(3, 2); // frame_context_idx (must be forced to 0 by parser for intra_only)
        w.write_bits(0, 6); // loop_filter_level
        w.write_bits(0, 3); // sharpness
        w.write_bit(false); // delta_enabled
        w.write_bits(64, 8); // base_q_idx
        w.write_bit(false); // delta_q_y_dc
        w.write_bit(false); // delta_q_uv_dc
        w.write_bit(false); // delta_q_uv_ac
        w.write_bit(false); // segmentation_enabled
        w.write_bit(false); // tile_cols_log2
        w.write_bit(false); // tile_rows_log2
        w.write_bits(4, 16); // compressed_header_size
        let mut intra_only_bytes = w.finish();
        intra_only_bytes.resize(intra_only_bytes.len() + 4 + 16, 0xCC);

        let mut parser = Vp9Parser::new();
        let Vp9Frame::Coded(hdr) = parser.parse_frame(&intra_only_bytes).unwrap() else {
            panic!("expected Coded intra_only frame");
        };
        assert!(hdr.is_intra());
        assert!(hdr.intra_only);
        assert_eq!(hdr.frame_type, Vp9FrameType::NonKey);
        assert!(!hdr.show_frame);
        assert_eq!(hdr.frame_context_idx, 0);

        let mut dpb = Vp9DpbState::new();
        let (ref_indices, _, ref_cnt) = dpb.build_refs(&hdr).unwrap();
        assert_eq!(ref_indices, [-1, -1, -1]);
        assert_eq!(ref_cnt, 0);

        let std_c = build_std_color_config(&hdr.color_config);
        let std_l = build_std_loop_filter(&hdr.loop_filter);
        let std_s = build_std_segmentation(&hdr.segmentation);
        let std_pic = build_std_picture_info(&hdr, &raw const std_c, &raw const std_l, &raw const std_s);
        assert_eq!(std_pic.frame_type, vk::STD_VIDEO_VP9_FRAME_TYPE_NON_KEY);
        assert!(std_pic.flags.intra_only());
        assert!(!std_pic.flags.show_frame());
        assert_eq!(std_pic.refresh_frame_flags, 0x05);

        let slot = dpb.pick_free_slot().unwrap();
        dpb.commit_decoded(true, hdr.refresh_frame_flags, make_entry(slot, 640, 360, None), false);
        assert!(dpb.seen_intra);
        assert!(dpb.ref_map[0].is_some());
        assert!(dpb.ref_map[1].is_none());
        assert!(dpb.ref_map[2].is_some());

        // Inter referencing unpopulated slot 1 must return clean Err.
        let mut bad_inter = sample_header();
        bad_inter.frame_type = Vp9FrameType::NonKey;
        bad_inter.ref_frame_idx = [0, 1, 2];
        assert!(dpb.build_refs(&bad_inter).is_err());

        // 2. Verify parser error contract for 4:4:0 chroma (mapped to DecodeStatus::Unsupported).
        let mut w440 = BitWriter::new();
        w440.write_bits(0x2, 2);
        w440.write_bit(true); // profile 1
        w440.write_bit(false);
        w440.write_bit(false); // show_existing_frame
        w440.write_bit(false); // KEY
        w440.write_bit(true); // show_frame
        w440.write_bit(false); // error_resilient
        w440.write_bits(0x49, 8);
        w440.write_bits(0x83, 8);
        w440.write_bits(0x42, 8);
        w440.write_bits(2, 3); // BT.709
        w440.write_bit(false); // studio range
        w440.write_bit(false); // subsampling_x = 0
        w440.write_bit(true); // subsampling_y = 1 => 4:4:0!
        w440.write_bit(false); // reserved_zero
        w440.write_bits(63, 16);
        w440.write_bits(63, 16);
        w440.write_bit(false);
        let bytes440 = w440.finish();
        let err440 = Vp9Parser::new().parse_frame(&bytes440).unwrap_err();
        assert!(err440.contains("4:4:0"), "unexpected 4:4:0 error: {err440}");

        // 3. Verify parser error contract for pre-keyframe inter referencing unpopulated slot.
        let mut wi = BitWriter::new();
        wi.write_bits(0x2, 2);
        wi.write_bit(false);
        wi.write_bit(false);
        wi.write_bit(false); // show_existing_frame
        wi.write_bit(true); // NON_KEY
        wi.write_bit(true); // show_frame
        wi.write_bit(false); // error_resilient
        wi.write_bits(0, 2); // reset_frame_context
        wi.write_bits(1, 8); // refresh_frame_flags
        for _ in 0..3 {
            wi.write_bits(0, 3);
            wi.write_bit(false);
        }
        wi.write_bit(true); // found_ref = 1 -> looks up ref_dims[0] which is None
        let inter_pre = wi.finish();
        let err_pre = Vp9Parser::new().parse_frame(&inter_pre).unwrap_err();
        assert!(err_pre.contains("unpopulated ref slot"), "unexpected pre-keyframe error: {err_pre}");
    }

    #[test]
    fn dpb_slot_sizing_and_pending_display_guard() {
        // COINCIDE with max_dpb_slots == 9 -> 9 slots; >= 10 -> 10 slots.
        let mut caps = sample_caps(4096, 2304, 64, 64);
        caps.use_distinct = false;
        caps.max_dpb_slots = 9;
        assert_eq!(choose_dpb_slots(&caps), 9);
        caps.max_dpb_slots = 10;
        assert_eq!(choose_dpb_slots(&caps), 10);
        caps.max_dpb_slots = 17;
        assert_eq!(choose_dpb_slots(&caps), 10);

        // DISTINCT never displays from DPB slots, so it keeps the lean 9-slot DPB.
        caps.use_distinct = true;
        assert_eq!(choose_dpb_slots(&caps), 9);

        // 9-slot session: 8 distinct refs (0..8) + slot 8 pending display -> MUST refuse
        // to overwrite slot 8 until finish_display clears it.
        let mut dpb = Vp9DpbState::new();
        dpb.set_slot_count(9);
        for (i, slot) in dpb.ref_map.iter_mut().enumerate() {
            *slot = Some(make_entry(i as u32, 1920, 1080, None));
        }
        assert_eq!(dpb.pick_free_slot().unwrap(), 8);
        dpb.commit_decoded(false, 0x00, make_entry(8, 1920, 1080, None), true);
        let err = dpb.pick_free_slot().unwrap_err();
        assert!(err.contains("pending display"), "unexpected err: {err}");
        assert_eq!(dpb.finish_display(DisplayTarget::DpbSlot(8)), None);
        assert_eq!(dpb.pick_free_slot().unwrap(), 8);

        // 10-slot COINCIDE session: 8 distinct refs (0..8) + slot 8 pending display ->
        // cleanly picks spare slot 9; only refuses when slot 9 is also pending display.
        dpb.set_slot_count(10);
        dpb.commit_decoded(false, 0x00, make_entry(8, 1920, 1080, None), true);
        assert_eq!(dpb.pick_free_slot().unwrap(), 9);
        dpb.commit_decoded(false, 0x00, make_entry(9, 1920, 1080, None), true);
        assert!(dpb.pick_free_slot().is_err());
        dpb.finish_display(DisplayTarget::DpbSlot(8));
        assert_eq!(dpb.pick_free_slot().unwrap(), 8);
        dpb.finish_display(DisplayTarget::DpbSlot(9));

        // reset() clears references and pending counters while preserving slot_count.
        dpb.reset();
        assert_eq!(dpb.slot_count, 10);
        assert_eq!(dpb.pick_free_slot().unwrap(), 0);
    }
}
