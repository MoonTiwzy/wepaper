//! Vulkan Video AV1 (`VK_KHR_video_decode_av1`) stateless decoder pipeline.
//!
//! Drives `cros_codecs_stateless::codec::av1::parser::Parser` directly (avoiding
//! epoll/eventfd and frame-stub overhead), manages the AV1 DPB plus auxiliary display
//! targets for DISTINCT GPUs and film grain synthesis across `show_existing_frame`,
//! and maps every parsed AV1 syntax element to Khronos `vk_video` standard structs.

use std::ptr::null;
use std::rc::Rc;
use std::sync::Arc;

use cros_codecs_stateless::codec::av1::parser::{
    self as av1p, BitDepth, ChromaSamplePosition, FrameHeaderObu, FrameType, Obu, ObuAction, ObuType,
    ParsedObu, Parser, Profile, SequenceHeaderObu, TileGroupObu,
};

use super::device::VkContext;
use super::session::{
    self, CodecProfile, DecodeRefSlot, DecodeSubmit, DisplayTarget, SessionCaps, VideoProfileSpec,
    VideoSession, align_up,
};
use super::shader::{ChromaSiting, ColorMatrix};
use super::{CodecPipeline, DecodeStatus, ReadyPicture};
use crate::video::vk_sys as vk;

/// AV1 has 8 logical reference slots (`NUM_REF_FRAMES`) plus 1 active setup slot (minimum 9).
/// When the GPU advertises `max_dpb_slots >= 10`, allocate 10 slots so a multi-shown-frame
/// temporal unit with 8 active references can still decode without colliding with a queued
/// display picture.
const AV1_MIN_DPB_SLOTS: usize = av1p::NUM_REF_FRAMES + 1;
const AV1_MAX_DPB_SLOTS: usize = AV1_MIN_DPB_SLOTS + 1;
const AV1_MAX_ACTIVE_REFS: u32 = av1p::REFS_PER_FRAME as u32;

/// Exclusive-ownership wrapper around `cros_codecs_stateless::codec::av1::parser::Parser`.
///
/// `Parser` is `!Send` solely because of `sequence_header: Option<Rc<SequenceHeaderObu>>`.
/// This wrapper guarantees no `Rc` clone ever escapes a `&mut self` method, keeping the
/// reference count strictly 1 whenever the wrapper can be moved across threads.
#[derive(Default)]
struct SendParser(Parser);

// SAFETY: `SendParser` never exposes or retains any external `Rc<SequenceHeaderObu>` clone;
// all parsed sequence headers are immediately deep-cloned into owned `SequenceHeaderObu` values.
unsafe impl Send for SendParser {}

impl SendParser {
    fn read_obu<'a>(&mut self, data: &'a [u8]) -> Result<ObuAction<'a>, String> {
        self.0.read_obu(data)
    }

    fn parse_obu<'a>(&mut self, obu: Obu<'a>) -> Result<ParsedObu<'a>, String> {
        self.0.parse_obu(obu)
    }

    fn ref_frame_update(&mut self, fh: &FrameHeaderObu) -> Result<(), String> {
        self.0.ref_frame_update(fh)
    }

    fn highest_operating_point(&self) -> Option<u32> {
        self.0.highest_operating_point()
    }

    /// Probe whether `obu` is a standalone keyframe without mutating parser state.
    fn probe_is_keyframe(&self, obu: &Obu<'_>) -> bool {
        if !matches!(obu.header.obu_type, ObuType::Frame | ObuType::FrameHeader) {
            return false;
        }
        let mut probe = self.0.clone();
        matches!(
            probe.parse_frame_header_obu(obu),
            Ok(fh) if fh.frame_type == FrameType::KeyFrame && !fh.show_existing_frame
        )
    }

    /// Reset parser DPB and frame state for a seek while preserving the active sequence header.
    fn reset_preserving_sequence(&mut self, seq: Option<&SequenceHeaderObu>) {
        let mut fresh = Parser::default();
        if let Some(s) = seq {
            fresh.sequence_header = Some(Rc::new(s.clone()));
        }
        self.0 = fresh;
    }
}

/// Per-frame color metadata carried on DPB slots for delayed `show_existing_frame` output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FrameColorMeta {
    sub_x: u32,
    sub_y: u32,
    bit_depth: u8,
    full_range: bool,
    matrix: ColorMatrix,
    siting: ChromaSiting,
}

/// State tracked for each physical Vulkan DPB slot (`0..AV1_DPB_SLOTS`).
#[derive(Clone, Copy)]
struct SlotState {
    /// Pinned auxiliary output surface when `use_distinct || apply_grain` and the frame
    /// may be shown later via `show_existing_frame`.
    aux_dst: Option<u32>,
    /// Upscaled coded extent `(upscaled_width, frame_height)` written to this DPB slot.
    coded_extent: vk::VkExtent2D,
    /// `current_frame_id` captured when this slot was decoded (for `expectedFrameId`).
    current_frame_id: u32,
    /// Pre-built Vulkan reference info passed in `VkVideoDecodeAV1DpbSlotInfoKHR`.
    vk_ref_info: vk::StdVideoDecodeAV1ReferenceInfo,
    /// Colorimetry metadata for emitting `ReadyPicture` on `show_existing_frame`.
    color_meta: FrameColorMeta,
}

/// Accumulates frame header and 1..N `TileGroup` OBUs belonging to a single AV1 frame.
struct PendingFrame {
    header: FrameHeaderObu,
    pts_us: i64,
    bitstream: Vec<u8>,
    tile_offsets: Vec<u32>,
    tile_sizes: Vec<u32>,
    /// Highest `tg_end` seen so far (used to detect completion of multi-group frames).
    last_tg_end: Option<u32>,
}

impl PendingFrame {
    fn new(header: FrameHeaderObu, pts_us: i64) -> Self {
        let num_tiles = header.tile_info.tile_cols.saturating_mul(header.tile_info.tile_rows) as usize;
        Self {
            header,
            pts_us,
            bitstream: Vec::new(),
            tile_offsets: Vec::with_capacity(num_tiles.min(64)),
            tile_sizes: Vec::with_capacity(num_tiles.min(64)),
            last_tg_end: None,
        }
    }

    fn expected_tiles(&self) -> usize {
        self.header.tile_info.tile_cols.saturating_mul(self.header.tile_info.tile_rows) as usize
    }

    fn append_tile_group(&mut self, tg: &TileGroupObu<'_>) -> Result<(), String> {
        let raw = tg.obu.as_ref();
        for tile in &tg.tiles {
            let start = tile.tile_offset as usize;
            let len = tile.tile_size as usize;
            let end = start.checked_add(len).ok_or_else(|| "AV1 tile offset overflow".to_owned())?;
            if end > raw.len() {
                return Err(format!("AV1 tile payload [{start}..{end}) exceeds OBU length {}", raw.len()));
            }
            let dst_off = u32::try_from(self.bitstream.len())
                .map_err(|_| "AV1 frame bitstream exceeds u32 offset".to_owned())?;
            self.tile_offsets.push(dst_off);
            self.tile_sizes.push(tile.tile_size);
            self.bitstream.extend_from_slice(&raw[start..end]);
        }
        self.last_tg_end = Some(tg.tg_end);
        Ok(())
    }

    fn is_complete(&self) -> bool {
        let expected = self.expected_tiles();
        expected > 0
            && self.tile_sizes.len() >= expected
            && self.last_tg_end.is_some_and(|e| e as usize + 1 >= expected)
    }
}

/// Stack-owned backing arrays referenced by `StdVideoAV1TileInfo` raw pointers.
#[derive(Clone, Copy)]
struct TileInfoStorage {
    mi_col_starts: [u16; vk::STD_VIDEO_AV1_MAX_TILE_COLS + 1],
    mi_row_starts: [u16; vk::STD_VIDEO_AV1_MAX_TILE_ROWS + 1],
    width_in_sbs_minus_1: [u16; vk::STD_VIDEO_AV1_MAX_TILE_COLS],
    height_in_sbs_minus_1: [u16; vk::STD_VIDEO_AV1_MAX_TILE_ROWS],
}

impl Default for TileInfoStorage {
    fn default() -> Self {
        Self {
            mi_col_starts: [0; vk::STD_VIDEO_AV1_MAX_TILE_COLS + 1],
            mi_row_starts: [0; vk::STD_VIDEO_AV1_MAX_TILE_ROWS + 1],
            width_in_sbs_minus_1: [0; vk::STD_VIDEO_AV1_MAX_TILE_COLS],
            height_in_sbs_minus_1: [0; vk::STD_VIDEO_AV1_MAX_TILE_ROWS],
        }
    }
}

/// Owned `StdVideoAV1SequenceHeader` backing structs (color config + timing info).
#[derive(Clone, Copy)]
struct OwnedStdSeqHeader {
    color_config: vk::StdVideoAV1ColorConfig,
    timing_info: vk::StdVideoAV1TimingInfo,
    header_base: vk::StdVideoAV1SequenceHeader,
}

impl OwnedStdSeqHeader {
    fn from_obu(seq: &SequenceHeaderObu) -> Self {
        let color_config = build_color_config(seq);
        let timing_info = build_timing_info(seq);
        let header_base = build_sequence_header_base(seq);
        Self { color_config, timing_info, header_base }
    }

    /// Materialize a `StdVideoAV1SequenceHeader` borrowing `self.color_config` and
    /// `self.timing_info` (when `timing_info_present_flag` is set) for a Vulkan call.
    fn as_vk(&self) -> vk::StdVideoAV1SequenceHeader {
        vk::StdVideoAV1SequenceHeader {
            pColorConfig: &raw const self.color_config,
            pTimingInfo: if self.header_base.flags.timing_info_present_flag() {
                &raw const self.timing_info
            } else {
                null()
            },
            ..self.header_base
        }
    }
}

/// Vulkan Video AV1 stateless decoder pipeline implementing [`CodecPipeline`].
pub struct Av1VkDecoder {
    ctx: Arc<VkContext>,
    parser: SendParser,
    seq_header: Option<SequenceHeaderObu>,
    std_seq: Option<OwnedStdSeqHeader>,
    requested_profile: Option<VideoProfileSpec>,
    highest_spatial_layer: Option<u32>,
    /// Non-NULL only when `!ctx.ext.video_maintenance2`; destroyed before `session` drops.
    session_params: vk::VkVideoSessionParametersKHR,
    session: Option<VideoSession>,
    /// Active DPB slot count allocated on `session` (`AV1_MIN_DPB_SLOTS..=AV1_MAX_DPB_SLOTS`).
    dpb_slot_count: usize,
    /// Maps AV1 logical reference slot `0..8` to physical Vulkan DPB slot `0..dpb_slot_count`.
    ref_map: [Option<u32>; av1p::NUM_REF_FRAMES],
    /// State for each physical Vulkan DPB slot `0..dpb_slot_count`.
    slots: [Option<SlotState>; AV1_MAX_DPB_SLOTS],
    /// Number of queued `ReadyPicture`s not yet finished by compute per DPB slot.
    dpb_display_pending: [u32; AV1_MAX_DPB_SLOTS],
    /// Number of queued `ReadyPicture`s not yet finished by compute per `AuxDst` index.
    aux_display_pending: Vec<u32>,
    /// In-progress frame accumulating `TileGroup` OBUs.
    pending: Option<PendingFrame>,
    /// Skip non-keyframes after `reset()`.
    awaiting_keyframe: bool,
    /// Set when the active sequence header is unsupported by the Vulkan GPU.
    unsupported: bool,
}

// SAFETY: `Av1VkDecoder` owns its `SendParser`, `VideoSession`, and `VkVideoSessionParametersKHR`
// exclusively; Vulkan calls are serialized by `&mut self` on the decoder thread.
unsafe impl Send for Av1VkDecoder {}

impl Av1VkDecoder {
    /// Create a new AV1 Vulkan Video decoder pipeline sharing `ctx`.
    pub fn new(ctx: Arc<VkContext>) -> Result<Self, String> {
        if !ctx.ext.video_decode_av1 {
            return Err("Vulkan device lacks VK_KHR_video_decode_av1".to_owned());
        }
        Ok(Self {
            ctx,
            parser: SendParser::default(),
            seq_header: None,
            std_seq: None,
            requested_profile: None,
            highest_spatial_layer: None,
            session_params: vk::VkVideoSessionParametersKHR::NULL,
            session: None,
            dpb_slot_count: AV1_MIN_DPB_SLOTS,
            ref_map: [None; av1p::NUM_REF_FRAMES],
            slots: [None; AV1_MAX_DPB_SLOTS],
            dpb_display_pending: [0; AV1_MAX_DPB_SLOTS],
            aux_display_pending: Vec::new(),
            pending: None,
            awaiting_keyframe: false,
            unsupported: false,
        })
    }

    fn destroy_session_params(&mut self) {
        if !self.session_params.is_null() {
            if let Some(sess) = &self.session {
                sess.destroy_session_params(self.session_params);
            }
            self.session_params = vk::VkVideoSessionParametersKHR::NULL;
        }
    }

    fn recreate_session_params(&mut self) -> Result<(), String> {
        self.destroy_session_params();
        if self.ctx.ext.video_maintenance2 {
            return Ok(());
        }
        let Some(sess) = &self.session else {
            return Ok(());
        };
        let Some(std_seq) = &self.std_seq else {
            return Ok(());
        };
        let vk_seq = std_seq.as_vk();
        let av1_ci = vk::VkVideoDecodeAV1SessionParametersCreateInfoKHR {
            p_std_sequence_header: &raw const vk_seq,
            ..Default::default()
        };
        // VUID-09258 / 09259 / 09260: AV1 session params always use NULL template and
        // are destroyed + recreated on sequence change (never vkUpdateVideoSessionParametersKHR).
        self.session_params =
            sess.create_session_params((&raw const av1_ci).cast(), vk::VkVideoSessionParametersKHR::NULL)?;
        Ok(())
    }

    /// Process a parsed `SequenceHeaderObu`. Returns `Ok(true)` if supported and ready,
    /// or `Ok(false)` if unsupported by this GPU (caller returns `DecodeStatus::Unsupported`).
    fn handle_sequence_header(&mut self, seq: SequenceHeaderObu) -> Result<bool, String> {
        let Some(req_profile) = build_profile_spec(&seq) else {
            self.unsupported = true;
            return Ok(false);
        };
        let max_w = seq.max_frame_width_minus_1 as u32 + 1;
        let max_h = seq.max_frame_height_minus_1 as u32 + 1;
        let seq_unchanged = self.seq_header.as_ref().is_some_and(|old| *old == seq);

        self.highest_spatial_layer = self.parser.highest_operating_point();

        if seq_unchanged && self.session.is_some() && !self.unsupported {
            return Ok(true);
        }

        let reuse_session = self.session.as_ref().is_some_and(|sess| {
            let backed = sess.backed_extent();
            let caps = sess.caps();
            self.requested_profile == Some(req_profile)
                && max_w >= caps.min_coded_extent.width
                && max_h >= caps.min_coded_extent.height
                && max_w <= backed.width
                && max_h <= backed.height
        });

        let owned_std = OwnedStdSeqHeader::from_obu(&seq);

        if reuse_session {
            self.seq_header = Some(seq);
            self.std_seq = Some(owned_std);
            self.unsupported = false;
            if !seq_unchanged {
                self.recreate_session_params()?;
            }
            return Ok(true);
        }

        let caps = match session::query_video_caps(&self.ctx, req_profile) {
            Ok(c) => c,
            Err(_) => {
                self.unsupported = true;
                return Ok(false);
            }
        };
        if !caps_support_av1_sequence(&caps, max_w, max_h) {
            self.unsupported = true;
            return Ok(false);
        }

        // Destroy old session parameters before dropping the old session.
        self.destroy_session_params();
        self.session = None;
        self.clear_dpb_tracking();

        let dpb_slots = select_av1_dpb_slots(&caps);
        let new_session = VideoSession::new(
            Arc::clone(&self.ctx),
            req_profile,
            max_w,
            max_h,
            dpb_slots,
            AV1_MAX_ACTIVE_REFS,
        )?;
        self.dpb_slot_count = new_session.dpb_slot_count() as usize;
        self.session = Some(new_session);
        self.requested_profile = Some(req_profile);
        self.seq_header = Some(seq);
        self.std_seq = Some(owned_std);
        self.unsupported = false;
        self.recreate_session_params()?;
        Ok(true)
    }

    fn clear_dpb_tracking(&mut self) {
        self.ref_map = [None; av1p::NUM_REF_FRAMES];
        self.slots = [None; AV1_MAX_DPB_SLOTS];
        self.dpb_display_pending = [0; AV1_MAX_DPB_SLOTS];
        self.aux_display_pending.clear();
    }

    fn is_dpb_slot_referenced(&self, slot: u32) -> bool {
        self.ref_map.contains(&Some(slot))
    }

    fn aux_pending_count(&self, aux_idx: u32) -> u32 {
        self.aux_display_pending.get(aux_idx as usize).copied().unwrap_or(0)
    }

    fn inc_aux_pending(&mut self, aux_idx: u32) {
        let idx = aux_idx as usize;
        if idx >= self.aux_display_pending.len() {
            self.aux_display_pending.resize(idx + 1, 0);
        }
        self.aux_display_pending[idx] += 1;
    }

    fn is_aux_owned_by_live_slot(&self, aux_idx: u32) -> bool {
        self.slots.iter().enumerate().any(|(slot, st)| {
            st.as_ref().is_some_and(|s| s.aux_dst == Some(aux_idx))
                && self.is_dpb_slot_referenced(slot as u32)
        })
    }

    fn maybe_free_aux_dst(&mut self, aux_idx: u32) {
        if self.aux_pending_count(aux_idx) == 0
            && !self.is_aux_owned_by_live_slot(aux_idx)
            && let Some(sess) = self.session.as_mut()
        {
            sess.free_aux_dst(aux_idx);
        }
    }

    /// Evict any `SlotState` no longer referenced by `ref_map`, freeing its `AuxDst` if not
    /// queued for compute display.
    fn reclaim_unreferenced_slots(&mut self) {
        let limit = self.dpb_slot_count.min(AV1_MAX_DPB_SLOTS);
        for slot in 0..limit {
            if !self.is_dpb_slot_referenced(slot as u32)
                && let Some(evicted) = self.slots[slot].take()
                && let Some(aux_idx) = evicted.aux_dst
            {
                self.maybe_free_aux_dst(aux_idx);
            }
        }
    }

    /// Update `ref_map` slots selected by `refresh_frame_flags` to point to `slot` and
    /// release any previously referenced slots whose reference count drops to zero.
    fn apply_ref_map_refresh(&mut self, refresh_frame_flags: u32, slot: u32) {
        if refresh_frame_flags == 0 {
            return;
        }
        for (i, entry) in self.ref_map.iter_mut().enumerate() {
            if ((refresh_frame_flags >> i) & 1) != 0 {
                *entry = Some(slot);
            }
        }
        self.reclaim_unreferenced_slots();
    }

    fn should_emit_spatial_layer(&self, spatial_id: u32) -> bool {
        self.highest_spatial_layer.is_none_or(|highest| spatial_id >= highest)
    }

    fn push_ready_picture(
        &mut self,
        target: DisplayTarget,
        pts_us: i64,
        coded_extent: vk::VkExtent2D,
        meta: FrameColorMeta,
        out: &mut Vec<ReadyPicture>,
    ) {
        match target {
            DisplayTarget::DpbSlot(slot) => {
                if let Some(cnt) = self.dpb_display_pending.get_mut(slot as usize) {
                    *cnt += 1;
                }
            }
            DisplayTarget::AuxDst(aux_idx) => {
                self.inc_aux_pending(aux_idx);
            }
        }
        out.push(ReadyPicture {
            target,
            pts_us,
            crop_x: 0,
            crop_y: 0,
            crop_w: coded_extent.width,
            crop_h: coded_extent.height,
            sub_x: meta.sub_x,
            sub_y: meta.sub_y,
            bit_depth: meta.bit_depth,
            full_range: meta.full_range,
            matrix: meta.matrix,
            siting: meta.siting,
        });
    }

    fn handle_show_existing_frame(
        &mut self,
        fh: &FrameHeaderObu,
        pts_us: i64,
        out: &mut Vec<ReadyPicture>,
    ) -> Result<(), String> {
        let map_idx = fh.frame_to_show_map_idx as usize;
        let Some(dpb_slot) = self.ref_map.get(map_idx).copied().flatten() else {
            return Err(format!("AV1 show_existing_frame references empty slot {map_idx}"));
        };
        let Some(slot_state) = self.slots[dpb_slot as usize] else {
            return Err(format!("AV1 show_existing_frame DPB slot {dpb_slot} missing state"));
        };

        let target = match slot_state.aux_dst {
            Some(aux_idx) => DisplayTarget::AuxDst(aux_idx),
            None => DisplayTarget::DpbSlot(dpb_slot),
        };
        if self.should_emit_spatial_layer(fh.obu_header.spatial_id) {
            self.push_ready_picture(target, pts_us, slot_state.coded_extent, slot_state.color_meta, out);
        }

        // Delayed random-access KeyFrame refreshes all 8 reference slots to itself.
        if fh.frame_type == FrameType::KeyFrame {
            self.apply_ref_map_refresh(fh.refresh_frame_flags, dpb_slot);
        }
        self.parser.ref_frame_update(fh)?;
        Ok(())
    }

    /// Submit `frame` to the active `VideoSession`, update DPB & parser reference state,
    /// and push a [`ReadyPicture`] when `show_frame` is set.
    fn submit_pending_frame(
        &mut self,
        frame: PendingFrame,
        out: &mut Vec<ReadyPicture>,
    ) -> Result<DecodeStatus, String> {
        let Some(seq) = self.seq_header.as_ref() else {
            return Ok(DecodeStatus::NeedMoreData);
        };
        let Some(std_seq) = self.std_seq.as_ref() else {
            return Ok(DecodeStatus::NeedMoreData);
        };
        let Some(sess) = self.session.as_mut() else {
            return Ok(DecodeStatus::NeedMoreData);
        };

        let hdr = &frame.header;
        let expected_tiles = frame.expected_tiles();
        if expected_tiles == 0 || frame.tile_sizes.len() != expected_tiles || frame.bitstream.is_empty() {
            return Err(format!(
                "AV1 incomplete tile data: got {} tiles (expected {expected_tiles}), {} bytes",
                frame.tile_sizes.len(),
                frame.bitstream.len()
            ));
        }

        // VUID-VkVideoPictureResourceInfoKHR-codedExtent-07140: upscaled coded extent must fit
        // within [min_coded_extent, backed_extent].
        let coded_extent = vk::VkExtent2D { width: hdr.upscaled_width, height: hdr.frame_height };
        let caps = *sess.caps();
        let backed = sess.backed_extent();
        if coded_extent.width < caps.min_coded_extent.width
            || coded_extent.height < caps.min_coded_extent.height
            || coded_extent.width > backed.width
            || coded_extent.height > backed.height
        {
            return Ok(DecodeStatus::Unsupported);
        }

        // Always allocate a setup DPB slot disjoint from all active reference frames and
        // any queued display picture (prevents RADV slot-0 overwrite when
        // refresh_frame_flags == 0, satisfies VUID-08376, and never clobbers pending COINCIDE output).
        let setup_slot = pick_free_dpb_slot(&self.ref_map, &self.dpb_display_pending, self.dpb_slot_count)
            .ok_or_else(|| {
                format!("AV1 DPB exhausted (all {} slots referenced or pending display)", self.dpb_slot_count)
            })?;

        // VUID-09248: apply_grain MUST be 0 if session lacks filmGrainSupport.
        let apply_grain = hdr.film_grain_params.apply_grain && caps.film_grain_supported;
        // VUID-09249: apply_grain requires a distinct dst surface even on COINCIDE GPUs.
        let needs_aux = sess.needs_aux_dst(apply_grain);
        let aux_dst = if needs_aux { Some(sess.alloc_aux_dst()?) } else { None };

        let order_hints_quirk = self.ctx.driver.av1_order_hints_quirk();
        let (ref_name_slot_indices, unique_ref_slots, ref_count) =
            build_active_refs(hdr.frame_is_intra, &hdr.ref_frame_idx, &self.ref_map);

        let mut expected_frame_id = [0u32; vk::STD_VIDEO_AV1_NUM_REF_FRAMES];
        if seq.frame_id_numbers_present_flag && !hdr.frame_is_intra {
            for i in 0..av1p::REFS_PER_FRAME {
                if let Some(dpb_slot) = self.ref_map[hdr.ref_frame_idx[i] as usize]
                    && let Some(st) = self.slots[dpb_slot as usize]
                {
                    expected_frame_id[i + 1] = st.current_frame_id;
                }
            }
        }

        // Build all standard AV1 parameter structs on the stack for the duration of decode_picture.
        let tile_storage = build_tile_info_storage(&hdr.tile_info);
        let tile_info = build_tile_info(&hdr.tile_info, &tile_storage);
        let quantization = build_quantization(&hdr.quantization_params);
        let segmentation = build_segmentation(&hdr.segmentation_params);
        let loop_filter = build_loop_filter(&hdr.loop_filter_params);
        let cdef = build_cdef(&hdr.cdef_params);
        let loop_restoration = build_loop_restoration(&hdr.loop_restoration_params);
        let global_motion = build_global_motion(&hdr.global_motion_params);
        let film_grain = build_film_grain(&hdr.film_grain_params);

        let std_pic = build_picture_info(
            hdr,
            apply_grain,
            order_hints_quirk,
            expected_frame_id,
            &tile_info,
            &quantization,
            if hdr.segmentation_params.segmentation_enabled { &raw const segmentation } else { null() },
            &loop_filter,
            &cdef,
            &loop_restoration,
            &global_motion,
            if apply_grain { &raw const film_grain } else { null() },
        );

        let setup_ref_info = build_reference_info(hdr, order_hints_quirk);
        let setup_dpb_info = vk::VkVideoDecodeAV1DpbSlotInfoKHR {
            p_std_reference_info: &raw const setup_ref_info,
            ..Default::default()
        };

        // Per-active-reference VkVideoDecodeAV1DpbSlotInfoKHR backed by stack arrays.
        let mut ref_infos = [vk::StdVideoDecodeAV1ReferenceInfo::default(); av1p::REFS_PER_FRAME];
        let mut ref_dpb_infos = [vk::VkVideoDecodeAV1DpbSlotInfoKHR::default(); av1p::REFS_PER_FRAME];
        let mut decode_refs = [DecodeRefSlot {
            slot_index: 0,
            coded_extent: vk::VkExtent2D::default(),
            dpb_slot_info_p_next: null(),
        }; av1p::REFS_PER_FRAME];

        for i in 0..ref_count {
            let slot = unique_ref_slots[i];
            let st = self.slots[slot as usize]
                .ok_or_else(|| format!("AV1 reference DPB slot {slot} missing state during submit"))?;
            ref_infos[i] = st.vk_ref_info;
            ref_dpb_infos[i] = vk::VkVideoDecodeAV1DpbSlotInfoKHR {
                p_std_reference_info: &raw const ref_infos[i],
                ..Default::default()
            };
            decode_refs[i] = DecodeRefSlot {
                slot_index: slot,
                coded_extent: st.coded_extent,
                dpb_slot_info_p_next: (&raw const ref_dpb_infos[i]).cast(),
            };
        }

        let vk_seq = std_seq.as_vk();
        let inline_params = vk::VkVideoDecodeAV1InlineSessionParametersInfoKHR {
            p_std_sequence_header: &raw const vk_seq,
            ..Default::default()
        };
        let pic_info = vk::VkVideoDecodeAV1PictureInfoKHR {
            p_next: if self.ctx.ext.video_maintenance2 { (&raw const inline_params).cast() } else { null() },
            p_std_picture_info: &raw const std_pic,
            reference_name_slot_indices: ref_name_slot_indices,
            frame_header_offset: 0,
            tile_count: frame.tile_sizes.len() as u32,
            p_tile_offsets: frame.tile_offsets.as_ptr(),
            p_tile_sizes: frame.tile_sizes.as_ptr(),
            ..Default::default()
        };

        let submit = DecodeSubmit {
            bitstream: &frame.bitstream,
            coded_extent,
            session_params: if self.ctx.ext.video_maintenance2 {
                vk::VkVideoSessionParametersKHR::NULL
            } else {
                self.session_params
            },
            setup_slot,
            setup_dpb_slot_info_p_next: (&raw const setup_dpb_info).cast(),
            aux_dst,
            refs: &decode_refs[..ref_count],
            picture_info_p_next: (&raw const pic_info).cast(),
        };

        let decode_res = sess.decode_picture(&submit);
        let target = match decode_res {
            Ok(t) => t,
            Err(e) => {
                if let Some(aux_idx) = aux_dst {
                    sess.free_aux_dst(aux_idx);
                }
                return Err(e);
            }
        };

        let color_meta = build_frame_color_meta(seq, hdr.frame_height);
        let pin_aux_on_ref = hdr.showable_frame && hdr.refresh_frame_flags != 0;

        if hdr.refresh_frame_flags != 0 {
            self.slots[setup_slot as usize] = Some(SlotState {
                aux_dst: if pin_aux_on_ref { aux_dst } else { None },
                coded_extent,
                current_frame_id: hdr.current_frame_id,
                vk_ref_info: setup_ref_info,
                color_meta,
            });
            self.apply_ref_map_refresh(hdr.refresh_frame_flags, setup_slot);
        }

        let will_show = hdr.show_frame && self.should_emit_spatial_layer(hdr.obu_header.spatial_id);
        if will_show {
            self.push_ready_picture(target, frame.pts_us, coded_extent, color_meta, out);
        } else if let Some(aux_idx) = aux_dst
            && !pin_aux_on_ref
        {
            // Hidden non-showable frame (or skipped spatial layer) on DISTINCT/grain:
            // recycle AuxDst immediately.
            self.maybe_free_aux_dst(aux_idx);
        }

        self.parser.ref_frame_update(hdr)?;
        Ok(DecodeStatus::Ok)
    }
}

impl Drop for Av1VkDecoder {
    fn drop(&mut self) {
        // Destroy VkVideoSessionParametersKHR before dropping VideoSession (VUID-07192).
        self.destroy_session_params();
    }
}

impl CodecPipeline for Av1VkDecoder {
    fn decode_packet(
        &mut self,
        data: &[u8],
        pts_us: i64,
        out: &mut Vec<ReadyPicture>,
    ) -> Result<DecodeStatus, String> {
        if data.is_empty() {
            return Ok(DecodeStatus::NeedMoreData);
        }

        let start_out = out.len();
        let mut decoded_any = false;
        let mut offset = 0usize;

        while offset < data.len() {
            let obu = match self.parser.read_obu(&data[offset..])? {
                ObuAction::Process(o) => o,
                ObuAction::Drop(n) => {
                    let step = n as usize;
                    if step == 0 {
                        break;
                    }
                    offset = offset.saturating_add(step);
                    continue;
                }
            };
            let bytes_used = obu.bytes_used;
            if bytes_used == 0 {
                break;
            }
            offset = offset.saturating_add(bytes_used);

            let obu_type = obu.header.obu_type;
            let is_decode_obu =
                matches!(obu_type, ObuType::Frame | ObuType::FrameHeader | ObuType::TileGroup);

            if is_decode_obu {
                if self.unsupported {
                    return Ok(DecodeStatus::Unsupported);
                }
                if self.seq_header.is_none() {
                    continue;
                }
                if self.awaiting_keyframe {
                    if self.parser.probe_is_keyframe(&obu) {
                        self.awaiting_keyframe = false;
                    } else {
                        continue;
                    }
                }
            }

            match self.parser.parse_obu(obu)? {
                ParsedObu::SequenceHeader(rc_seq) => {
                    // Deep-clone out of Rc immediately so SendParser keeps refcount == 1.
                    let seq = (*rc_seq).clone();
                    drop(rc_seq);

                    if let Some(prev) = self.pending.take()
                        && !prev.tile_sizes.is_empty()
                    {
                        if self.submit_pending_frame(prev, out)? == DecodeStatus::Unsupported {
                            self.unsupported = true;
                            return Ok(DecodeStatus::Unsupported);
                        }
                        decoded_any = true;
                    }
                    if !self.handle_sequence_header(seq)? {
                        return Ok(DecodeStatus::Unsupported);
                    }
                }
                ParsedObu::TemporalDelimiter => {
                    if let Some(prev) = self.pending.take()
                        && !prev.tile_sizes.is_empty()
                    {
                        if self.submit_pending_frame(prev, out)? == DecodeStatus::Unsupported {
                            self.unsupported = true;
                            return Ok(DecodeStatus::Unsupported);
                        }
                        decoded_any = true;
                    }
                }
                ParsedObu::FrameHeader(fh) => {
                    if let Some(prev) = self.pending.take()
                        && !prev.tile_sizes.is_empty()
                    {
                        if self.submit_pending_frame(prev, out)? == DecodeStatus::Unsupported {
                            self.unsupported = true;
                            return Ok(DecodeStatus::Unsupported);
                        }
                        decoded_any = true;
                    }
                    if fh.show_existing_frame {
                        self.handle_show_existing_frame(&fh, pts_us, out)?;
                        decoded_any = true;
                    } else {
                        self.pending = Some(PendingFrame::new(fh, pts_us));
                    }
                }
                ParsedObu::TileGroup(tg) => {
                    let Some(cur) = self.pending.as_mut() else {
                        return Err("AV1 TileGroup OBU received without active FrameHeader".to_owned());
                    };
                    cur.append_tile_group(&tg)?;
                    if cur.is_complete() {
                        let done = self.pending.take().unwrap();
                        if self.submit_pending_frame(done, out)? == DecodeStatus::Unsupported {
                            self.unsupported = true;
                            return Ok(DecodeStatus::Unsupported);
                        }
                        decoded_any = true;
                    }
                }
                ParsedObu::Frame(frame) => {
                    if let Some(prev) = self.pending.take()
                        && !prev.tile_sizes.is_empty()
                        && self.submit_pending_frame(prev, out)? == DecodeStatus::Unsupported
                    {
                        self.unsupported = true;
                        return Ok(DecodeStatus::Unsupported);
                    }
                    let mut pf = PendingFrame::new(frame.header, pts_us);
                    pf.append_tile_group(&frame.tile_group)?;
                    if self.submit_pending_frame(pf, out)? == DecodeStatus::Unsupported {
                        self.unsupported = true;
                        return Ok(DecodeStatus::Unsupported);
                    }
                    decoded_any = true;
                }
                ParsedObu::TileList => {
                    self.unsupported = true;
                    return Ok(DecodeStatus::Unsupported);
                }
                ParsedObu::Metadata
                | ParsedObu::RedundantFrameHeader
                | ParsedObu::Padding
                | ParsedObu::Reserved
                | ParsedObu::Reserved2
                | ParsedObu::Reserved3
                | ParsedObu::Reserved4
                | ParsedObu::Reserved5
                | ParsedObu::Reserved6
                | ParsedObu::Reserved7 => {}
            }
        }

        // Keep any incomplete FrameHeader / multi-TileGroup frame across packet boundaries;
        // complete frames are submitted immediately upon the final TileGroup, Frame OBU, or
        // next frame/temporal/sequence boundary.

        if self.unsupported {
            Ok(DecodeStatus::Unsupported)
        } else if out.len() > start_out || decoded_any {
            Ok(DecodeStatus::Ok)
        } else {
            Ok(DecodeStatus::NeedMoreData)
        }
    }

    fn flush(&mut self, out: &mut Vec<ReadyPicture>) -> Result<(), String> {
        if let Some(rem) = self.pending.take()
            && !rem.tile_sizes.is_empty()
        {
            let _ = self.submit_pending_frame(rem, out)?;
        }
        Ok(())
    }

    fn reset(&mut self) -> Result<(), String> {
        self.pending = None;
        self.clear_dpb_tracking();
        self.awaiting_keyframe = true;
        self.unsupported = false;
        self.parser.reset_preserving_sequence(self.seq_header.as_ref());

        let reset_params = if self.ctx.ext.video_maintenance2 || self.session_params.is_null() {
            None
        } else {
            Some(self.session_params)
        };
        if let Some(sess) = self.session.as_mut() {
            sess.clear_dpb_slot_reservations();
            sess.clear_aux_dsts_in_use();
            sess.reset_coding(reset_params)?;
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
        match target {
            DisplayTarget::DpbSlot(slot) => {
                if let Some(cnt) = self.dpb_display_pending.get_mut(slot as usize) {
                    *cnt = cnt.saturating_sub(1);
                }
            }
            DisplayTarget::AuxDst(aux_idx) => {
                if let Some(cnt) = self.aux_display_pending.get_mut(aux_idx as usize) {
                    *cnt = cnt.saturating_sub(1);
                }
                self.maybe_free_aux_dst(aux_idx);
            }
        }
    }
}

// ============================================================================
// Pure-CPU AV1 -> Vulkan Video mapping helpers (unit-tested without a GPU)
// ============================================================================

#[inline]
const fn bit_depth_value(bd: BitDepth) -> u8 {
    match bd {
        BitDepth::Depth8 => 8,
        BitDepth::Depth10 => 10,
        BitDepth::Depth12 => 12,
    }
}

#[inline]
const fn map_av1_profile(profile: Profile) -> vk::StdVideoAV1Profile {
    match profile {
        Profile::Profile0 => vk::STD_VIDEO_AV1_PROFILE_MAIN,
        Profile::Profile1 => vk::STD_VIDEO_AV1_PROFILE_HIGH,
        Profile::Profile2 => vk::STD_VIDEO_AV1_PROFILE_PROFESSIONAL,
    }
}

/// Build the Vulkan [`VideoProfileSpec`] for a parsed AV1 [`SequenceHeaderObu`].
fn build_profile_spec(seq: &SequenceHeaderObu) -> Option<VideoProfileSpec> {
    let cc = &seq.color_config;
    let chroma_subsampling = if cc.mono_chrome {
        vk::VK_VIDEO_CHROMA_SUBSAMPLING_MONOCHROME_BIT_KHR
    } else {
        match (cc.subsampling_x, cc.subsampling_y) {
            (true, true) => vk::VK_VIDEO_CHROMA_SUBSAMPLING_420_BIT_KHR,
            (true, false) => vk::VK_VIDEO_CHROMA_SUBSAMPLING_422_BIT_KHR,
            (false, false) => vk::VK_VIDEO_CHROMA_SUBSAMPLING_444_BIT_KHR,
            (false, true) => return None,
        }
    };
    let bd_flag = VideoProfileSpec::bit_depth_flag(bit_depth_value(seq.bit_depth)).ok()?;
    Some(VideoProfileSpec {
        codec: CodecProfile::Av1 {
            profile: map_av1_profile(seq.seq_profile),
            film_grain_support: seq.film_grain_params_present,
        },
        chroma_subsampling,
        luma_bit_depth: bd_flag,
        chroma_bit_depth: bd_flag,
    })
}

/// Select physical AV1 DPB slot count: `10` in COINCIDE mode when the GPU advertises
/// `>= 10` slots (spare slot for multi-shown-frame TUs), and `9` in DISTINCT mode
/// (where display lives in `AuxDst`) or on 9-slot GPUs.
#[inline]
const fn select_av1_dpb_slots(caps: &SessionCaps) -> u32 {
    if !caps.use_distinct && caps.max_dpb_slots >= AV1_MAX_DPB_SLOTS as u32 {
        AV1_MAX_DPB_SLOTS as u32
    } else {
        AV1_MIN_DPB_SLOTS as u32
    }
}

/// Check whether queried [`SessionCaps`] can decode an AV1 sequence of `(max_w, max_h)`.
fn caps_support_av1_sequence(caps: &SessionCaps, max_w: u32, max_h: u32) -> bool {
    if caps.max_dpb_slots < AV1_MIN_DPB_SLOTS as u32 || caps.max_active_refs < AV1_MAX_ACTIVE_REFS {
        return false;
    }
    if max_w < caps.min_coded_extent.width || max_h < caps.min_coded_extent.height {
        return false;
    }
    let aligned_w =
        align_up(max_w.max(caps.min_coded_extent.width).max(16), caps.picture_access_granularity.width);
    let aligned_h =
        align_up(max_h.max(caps.min_coded_extent.height).max(16), caps.picture_access_granularity.height);
    aligned_w <= caps.max_coded_extent.width && aligned_h <= caps.max_coded_extent.height
}

fn build_frame_color_meta(seq: &SequenceHeaderObu, frame_height: u32) -> FrameColorMeta {
    let cc = &seq.color_config;
    let (sub_x, sub_y) = if cc.mono_chrome {
        (1, 1)
    } else {
        (if cc.subsampling_x { 2 } else { 1 }, if cc.subsampling_y { 2 } else { 1 })
    };
    let matrix = if cc.mono_chrome {
        ColorMatrix::Mono
    } else {
        ColorMatrix::from_h273(cc.matrix_coefficients as u8, frame_height)
    };
    let siting = match cc.chroma_sample_position {
        ChromaSamplePosition::Colocated => ChromaSiting::TopLeft,
        ChromaSamplePosition::Vertical | ChromaSamplePosition::Unknown | ChromaSamplePosition::Reserved => {
            ChromaSiting::Left
        }
    };
    FrameColorMeta {
        sub_x,
        sub_y,
        bit_depth: bit_depth_value(seq.bit_depth),
        full_range: cc.color_range,
        matrix,
        siting,
    }
}

fn build_color_config(seq: &SequenceHeaderObu) -> vk::StdVideoAV1ColorConfig {
    let cc = &seq.color_config;
    let flags = vk::StdVideoAV1ColorConfigFlags::default()
        .with_mono_chrome(cc.mono_chrome)
        .with_color_range(cc.color_range)
        .with_separate_uv_delta_q(cc.separate_uv_delta_q)
        .with_color_description_present_flag(cc.color_description_present_flag);
    vk::StdVideoAV1ColorConfig {
        flags,
        BitDepth: bit_depth_value(seq.bit_depth),
        subsampling_x: u8::from(cc.subsampling_x),
        subsampling_y: u8::from(cc.subsampling_y),
        reserved1: 0,
        color_primaries: cc.color_primaries as vk::StdVideoAV1ColorPrimaries,
        transfer_characteristics: cc.transfer_characteristics as vk::StdVideoAV1TransferCharacteristics,
        matrix_coefficients: cc.matrix_coefficients as vk::StdVideoAV1MatrixCoefficients,
        chroma_sample_position: cc.chroma_sample_position as vk::StdVideoAV1ChromaSamplePosition,
    }
}

fn build_timing_info(seq: &SequenceHeaderObu) -> vk::StdVideoAV1TimingInfo {
    if !seq.timing_info_present_flag {
        return vk::StdVideoAV1TimingInfo::default();
    }
    let ti = &seq.timing_info;
    vk::StdVideoAV1TimingInfo {
        flags: vk::StdVideoAV1TimingInfoFlags::default()
            .with_equal_picture_interval(ti.equal_picture_interval),
        num_units_in_display_tick: ti.num_units_in_display_tick,
        time_scale: ti.time_scale,
        num_ticks_per_picture_minus_1: ti.num_ticks_per_picture_minus_1,
    }
}

fn build_sequence_header_base(seq: &SequenceHeaderObu) -> vk::StdVideoAV1SequenceHeader {
    let flags = vk::StdVideoAV1SequenceHeaderFlags::default()
        .with_still_picture(seq.still_picture)
        .with_reduced_still_picture_header(seq.reduced_still_picture_header)
        .with_use_128x128_superblock(seq.use_128x128_superblock)
        .with_enable_filter_intra(seq.enable_filter_intra)
        .with_enable_intra_edge_filter(seq.enable_intra_edge_filter)
        .with_enable_interintra_compound(seq.enable_interintra_compound)
        .with_enable_masked_compound(seq.enable_masked_compound)
        .with_enable_warped_motion(seq.enable_warped_motion)
        .with_enable_dual_filter(seq.enable_dual_filter)
        .with_enable_order_hint(seq.enable_order_hint)
        .with_enable_jnt_comp(seq.enable_jnt_comp)
        .with_enable_ref_frame_mvs(seq.enable_ref_frame_mvs)
        .with_frame_id_numbers_present_flag(seq.frame_id_numbers_present_flag)
        .with_enable_superres(seq.enable_superres)
        .with_enable_cdef(seq.enable_cdef)
        .with_enable_restoration(seq.enable_restoration)
        .with_film_grain_params_present(seq.film_grain_params_present)
        .with_timing_info_present_flag(seq.timing_info_present_flag)
        .with_initial_display_delay_present_flag(seq.initial_display_delay_present_flag);

    // cros-codecs stores -1i32 when !enable_order_hint; Vulkan expects 0.
    let order_hint_bits_minus_1 =
        if seq.enable_order_hint { seq.order_hint_bits_minus_1.max(0) as u8 } else { 0 };

    vk::StdVideoAV1SequenceHeader {
        flags,
        seq_profile: map_av1_profile(seq.seq_profile),
        frame_width_bits_minus_1: seq.frame_width_bits_minus_1,
        frame_height_bits_minus_1: seq.frame_height_bits_minus_1,
        max_frame_width_minus_1: seq.max_frame_width_minus_1,
        max_frame_height_minus_1: seq.max_frame_height_minus_1,
        delta_frame_id_length_minus_2: seq.delta_frame_id_length_minus_2 as u8,
        additional_frame_id_length_minus_1: seq.additional_frame_id_length_minus_1 as u8,
        order_hint_bits_minus_1,
        seq_force_integer_mv: seq.seq_force_integer_mv as u8,
        seq_force_screen_content_tools: seq.seq_force_screen_content_tools as u8,
        reserved1: [0; 5],
        pColorConfig: null(),
        pTimingInfo: null(),
    }
}

fn build_tile_info_storage(ti: &av1p::TileInfo) -> TileInfoStorage {
    let mut storage = TileInfoStorage::default();
    let cols = (ti.tile_cols as usize).min(vk::STD_VIDEO_AV1_MAX_TILE_COLS);
    let rows = (ti.tile_rows as usize).min(vk::STD_VIDEO_AV1_MAX_TILE_ROWS);
    for i in 0..=cols {
        storage.mi_col_starts[i] = ti.mi_col_starts[i] as u16;
    }
    for i in 0..=rows {
        storage.mi_row_starts[i] = ti.mi_row_starts[i] as u16;
    }
    for i in 0..cols {
        storage.width_in_sbs_minus_1[i] = ti.width_in_sbs_minus_1[i] as u16;
    }
    for i in 0..rows {
        storage.height_in_sbs_minus_1[i] = ti.height_in_sbs_minus_1[i] as u16;
    }
    storage
}

fn build_tile_info(ti: &av1p::TileInfo, storage: &TileInfoStorage) -> vk::StdVideoAV1TileInfo {
    // cros-codecs leaves tile_size_bytes stale or 0 on single-tile frames; clamp to 0.
    let tile_size_bytes_minus_1 = if ti.tile_cols.saturating_mul(ti.tile_rows) > 1 {
        ti.tile_size_bytes.saturating_sub(1) as u8
    } else {
        0
    };
    vk::StdVideoAV1TileInfo {
        flags: vk::StdVideoAV1TileInfoFlags::default()
            .with_uniform_tile_spacing_flag(ti.uniform_tile_spacing_flag),
        TileCols: ti.tile_cols as u8,
        TileRows: ti.tile_rows as u8,
        context_update_tile_id: ti.context_update_tile_id as u16,
        tile_size_bytes_minus_1,
        reserved1: [0; 7],
        pMiColStarts: storage.mi_col_starts.as_ptr(),
        pMiRowStarts: storage.mi_row_starts.as_ptr(),
        pWidthInSbsMinus1: storage.width_in_sbs_minus_1.as_ptr(),
        pHeightInSbsMinus1: storage.height_in_sbs_minus_1.as_ptr(),
    }
}

fn build_quantization(q: &av1p::QuantizationParams) -> vk::StdVideoAV1Quantization {
    vk::StdVideoAV1Quantization {
        flags: vk::StdVideoAV1QuantizationFlags::default()
            .with_using_qmatrix(q.using_qmatrix)
            .with_diff_uv_delta(q.diff_uv_delta),
        base_q_idx: q.base_q_idx as u8,
        DeltaQYDc: q.delta_q_y_dc as i8,
        DeltaQUDc: q.delta_q_u_dc as i8,
        DeltaQUAc: q.delta_q_u_ac as i8,
        DeltaQVDc: q.delta_q_v_dc as i8,
        DeltaQVAc: q.delta_q_v_ac as i8,
        qm_y: q.qm_y as u8,
        qm_u: q.qm_u as u8,
        qm_v: q.qm_v as u8,
    }
}

fn build_segmentation(seg: &av1p::SegmentationParams) -> vk::StdVideoAV1Segmentation {
    let mut out = vk::StdVideoAV1Segmentation::default();
    for i in 0..vk::STD_VIDEO_AV1_MAX_SEGMENTS {
        let mut mask = 0u8;
        for j in 0..vk::STD_VIDEO_AV1_SEG_LVL_MAX {
            if seg.feature_enabled[i][j] {
                mask |= 1u8 << j;
            }
            out.FeatureData[i][j] = seg.feature_data[i][j];
        }
        out.FeatureEnabled[i] = mask;
    }
    out
}

fn build_loop_filter(lf: &av1p::LoopFilterParams) -> vk::StdVideoAV1LoopFilter {
    // cros-codecs resolves all ref/mode deltas into their final effective arrays rather than
    // exposing per-entry update masks; mark all slots when loop_filter_delta_update is set.
    let (update_ref_delta, update_mode_delta) =
        if lf.loop_filter_delta_update { (0xFFu8, 0x03u8) } else { (0, 0) };
    vk::StdVideoAV1LoopFilter {
        flags: vk::StdVideoAV1LoopFilterFlags::default()
            .with_loop_filter_delta_enabled(lf.loop_filter_delta_enabled)
            .with_loop_filter_delta_update(lf.loop_filter_delta_update),
        loop_filter_level: lf.loop_filter_level,
        loop_filter_sharpness: lf.loop_filter_sharpness,
        update_ref_delta,
        loop_filter_ref_deltas: lf.loop_filter_ref_deltas,
        update_mode_delta,
        loop_filter_mode_deltas: lf.loop_filter_mode_deltas,
    }
}

/// Undo cros-codecs' `3 -> 4` secondary CDEF strength expansion back to raw 2-bit `0..=3`.
#[inline]
const fn unmap_cdef_sec_strength(v: u32) -> u8 {
    if v >= 4 { 3 } else { v as u8 }
}

fn build_cdef(cdef: &av1p::CdefParams) -> vk::StdVideoAV1CDEF {
    let mut out = vk::StdVideoAV1CDEF {
        cdef_damping_minus_3: cdef.cdef_damping.saturating_sub(3) as u8,
        cdef_bits: cdef.cdef_bits as u8,
        ..Default::default()
    };
    let count = (1usize << cdef.cdef_bits.min(3)).min(vk::STD_VIDEO_AV1_MAX_CDEF_FILTER_STRENGTHS);
    for i in 0..count {
        out.cdef_y_pri_strength[i] = cdef.cdef_y_pri_strength[i] as u8;
        out.cdef_y_sec_strength[i] = unmap_cdef_sec_strength(cdef.cdef_y_sec_strength[i]);
        out.cdef_uv_pri_strength[i] = cdef.cdef_uv_pri_strength[i] as u8;
        out.cdef_uv_sec_strength[i] = unmap_cdef_sec_strength(cdef.cdef_uv_sec_strength[i]);
    }
    out
}

fn build_loop_restoration(lr: &av1p::LoopRestorationParams) -> vk::StdVideoAV1LoopRestoration {
    let frame_restoration_type = [
        lr.frame_restoration_type[0] as vk::StdVideoAV1FrameRestorationType,
        lr.frame_restoration_type[1] as vk::StdVideoAV1FrameRestorationType,
        lr.frame_restoration_type[2] as vk::StdVideoAV1FrameRestorationType,
    ];
    // Vulkan Video encodes LoopRestorationSize as log2(size_px) - 5 (0=32, 1=64, 2=128, 3=256),
    // NOT raw pixel sizes from cros-codecs' lr.loop_restoration_size.
    let loop_restoration_size = if lr.uses_lr {
        let luma = (1u16 + lr.lr_unit_shift as u16).min(3);
        let chroma = luma.saturating_sub(lr.lr_uv_shift as u16);
        [luma, chroma, chroma]
    } else {
        [3, 3, 3]
    };
    vk::StdVideoAV1LoopRestoration {
        FrameRestorationType: frame_restoration_type,
        LoopRestorationSize: loop_restoration_size,
    }
}

fn build_global_motion(gm: &av1p::GlobalMotionParams) -> vk::StdVideoAV1GlobalMotion {
    let mut out = vk::StdVideoAV1GlobalMotion::default();
    for i in 0..vk::STD_VIDEO_AV1_NUM_REF_FRAMES {
        out.GmType[i] = gm.gm_type[i] as u8;
        out.gm_params[i] = gm.gm_params[i];
    }
    out
}

fn build_film_grain(fg: &av1p::FilmGrainParams) -> vk::StdVideoAV1FilmGrain {
    let mut out = vk::StdVideoAV1FilmGrain {
        flags: vk::StdVideoAV1FilmGrainFlags::default()
            .with_chroma_scaling_from_luma(fg.chroma_scaling_from_luma)
            .with_overlap_flag(fg.overlap_flag)
            .with_clip_to_restricted_range(fg.clip_to_restricted_range)
            .with_update_grain(fg.update_grain),
        grain_scaling_minus_8: fg.grain_scaling_minus_8,
        ar_coeff_lag: fg.ar_coeff_lag as u8,
        ar_coeff_shift_minus_6: fg.ar_coeff_shift_minus_6,
        grain_scale_shift: fg.grain_scale_shift,
        grain_seed: fg.grain_seed,
        film_grain_params_ref_idx: fg.film_grain_params_ref_idx,
        num_y_points: fg.num_y_points.min(vk::STD_VIDEO_AV1_MAX_NUM_Y_POINTS as u8),
        num_cb_points: fg.num_cb_points.min(vk::STD_VIDEO_AV1_MAX_NUM_CB_POINTS as u8),
        num_cr_points: fg.num_cr_points.min(vk::STD_VIDEO_AV1_MAX_NUM_CR_POINTS as u8),
        cb_mult: fg.cb_mult,
        cb_luma_mult: fg.cb_luma_mult,
        cb_offset: fg.cb_offset,
        cr_mult: fg.cr_mult,
        cr_luma_mult: fg.cr_luma_mult,
        cr_offset: fg.cr_offset,
        ..Default::default()
    };

    out.point_y_value.copy_from_slice(&fg.point_y_value[..vk::STD_VIDEO_AV1_MAX_NUM_Y_POINTS]);
    out.point_y_scaling.copy_from_slice(&fg.point_y_scaling[..vk::STD_VIDEO_AV1_MAX_NUM_Y_POINTS]);
    out.point_cb_value.copy_from_slice(&fg.point_cb_value[..vk::STD_VIDEO_AV1_MAX_NUM_CB_POINTS]);
    out.point_cb_scaling.copy_from_slice(&fg.point_cb_scaling[..vk::STD_VIDEO_AV1_MAX_NUM_CB_POINTS]);
    out.point_cr_value.copy_from_slice(&fg.point_cr_value[..vk::STD_VIDEO_AV1_MAX_NUM_CR_POINTS]);
    out.point_cr_scaling.copy_from_slice(&fg.point_cr_scaling[..vk::STD_VIDEO_AV1_MAX_NUM_CR_POINTS]);

    // Vulkan expects raw 0..=255 bitstream values bit-cast into i8 (NO -128 subtraction).
    for i in 0..vk::STD_VIDEO_AV1_MAX_NUM_POS_LUMA {
        out.ar_coeffs_y_plus_128[i] = fg.ar_coeffs_y_plus_128[i] as i8;
    }
    for i in 0..vk::STD_VIDEO_AV1_MAX_NUM_POS_CHROMA {
        out.ar_coeffs_cb_plus_128[i] = fg.ar_coeffs_cb_plus_128[i] as i8;
        out.ar_coeffs_cr_plus_128[i] = fg.ar_coeffs_cr_plus_128[i] as i8;
    }
    out
}

/// Encode `OrderHints[8]` / `SavedOrderHints[8]`, applying the documented Vulkan conformance
/// workaround on legacy drivers that expect `[LAST..ALTREF, 0]` instead of `[0, LAST..ALTREF]`.
fn encode_order_hints(hdr: &FrameHeaderObu, shift_left_quirk: bool) -> [u8; 8] {
    let mut out = [0u8; 8];
    if hdr.frame_is_intra {
        return out;
    }
    if shift_left_quirk {
        for i in 1..vk::STD_VIDEO_AV1_NUM_REF_FRAMES {
            out[i - 1] = hdr.order_hints[i] as u8;
        }
    } else {
        for i in 1..vk::STD_VIDEO_AV1_NUM_REF_FRAMES {
            out[i] = hdr.order_hints[i] as u8;
        }
    }
    out
}

/// Encode `StdVideoDecodeAV1ReferenceInfo.RefFrameSignBias` bitmask.
///
/// `cros-codecs` stores `hdr.ref_frame_sign_bias` 0-based (`0..7`), whereas Vulkan indexes
/// bits by `StdVideoAV1ReferenceName` (`1=LAST .. 7=ALTREF`).
fn encode_ref_frame_sign_bias(hdr: &FrameHeaderObu) -> u8 {
    if hdr.frame_is_intra {
        return 0;
    }
    let mut mask = 0u8;
    for (i, &biased) in hdr.ref_frame_sign_bias.iter().enumerate().take(av1p::REFS_PER_FRAME) {
        if biased {
            mask |= 1u8 << (i + 1);
        }
    }
    mask
}

fn build_reference_info(hdr: &FrameHeaderObu, order_hints_quirk: bool) -> vk::StdVideoDecodeAV1ReferenceInfo {
    vk::StdVideoDecodeAV1ReferenceInfo {
        flags: vk::StdVideoDecodeAV1ReferenceInfoFlags::default()
            .with_disable_frame_end_update_cdf(hdr.disable_frame_end_update_cdf)
            .with_segmentation_enabled(hdr.segmentation_params.segmentation_enabled),
        frame_type: hdr.frame_type as u8,
        RefFrameSignBias: encode_ref_frame_sign_bias(hdr),
        OrderHint: hdr.order_hint as u8,
        SavedOrderHints: encode_order_hints(hdr, order_hints_quirk),
    }
}

#[allow(clippy::too_many_arguments)]
fn build_picture_info(
    hdr: &FrameHeaderObu,
    apply_grain: bool,
    order_hints_quirk: bool,
    expected_frame_id: [u32; vk::STD_VIDEO_AV1_NUM_REF_FRAMES],
    tile_info: &vk::StdVideoAV1TileInfo,
    quantization: &vk::StdVideoAV1Quantization,
    p_segmentation: *const vk::StdVideoAV1Segmentation,
    loop_filter: &vk::StdVideoAV1LoopFilter,
    cdef: &vk::StdVideoAV1CDEF,
    loop_restoration: &vk::StdVideoAV1LoopRestoration,
    global_motion: &vk::StdVideoAV1GlobalMotion,
    p_film_grain: *const vk::StdVideoAV1FilmGrain,
) -> vk::StdVideoDecodeAV1PictureInfo {
    let flags = vk::StdVideoDecodeAV1PictureInfoFlags::default()
        .with_error_resilient_mode(hdr.error_resilient_mode)
        .with_disable_cdf_update(hdr.disable_cdf_update)
        .with_use_superres(hdr.use_superres)
        .with_render_and_frame_size_different(hdr.render_and_frame_size_different)
        .with_allow_screen_content_tools(hdr.allow_screen_content_tools != 0)
        .with_is_filter_switchable(hdr.is_filter_switchable)
        .with_force_integer_mv(hdr.force_integer_mv != 0)
        .with_frame_size_override_flag(hdr.frame_size_override_flag)
        .with_buffer_removal_time_present_flag(hdr.buffer_removal_time_present_flag)
        .with_allow_intrabc(hdr.allow_intrabc)
        .with_frame_refs_short_signaling(hdr.frame_refs_short_signaling)
        .with_allow_high_precision_mv(hdr.allow_high_precision_mv)
        .with_is_motion_mode_switchable(hdr.is_motion_mode_switchable)
        .with_use_ref_frame_mvs(hdr.use_ref_frame_mvs)
        .with_disable_frame_end_update_cdf(hdr.disable_frame_end_update_cdf)
        .with_allow_warped_motion(hdr.allow_warped_motion)
        .with_reduced_tx_set(hdr.reduced_tx_set)
        .with_reference_select(hdr.reference_select)
        .with_skip_mode_present(hdr.skip_mode_present)
        .with_delta_q_present(hdr.quantization_params.delta_q_present)
        .with_delta_lf_present(hdr.loop_filter_params.delta_lf_present)
        .with_delta_lf_multi(hdr.loop_filter_params.delta_lf_multi)
        .with_segmentation_enabled(hdr.segmentation_params.segmentation_enabled)
        .with_segmentation_update_map(hdr.segmentation_params.segmentation_update_map)
        .with_segmentation_temporal_update(hdr.segmentation_params.segmentation_temporal_update)
        .with_segmentation_update_data(hdr.segmentation_params.segmentation_update_data)
        .with_UsesLr(hdr.loop_restoration_params.uses_lr)
        .with_usesChromaLr(hdr.loop_restoration_params.uses_chroma_lr)
        .with_apply_grain(apply_grain);

    let skip_mode_frame = if hdr.skip_mode_present {
        [hdr.skip_mode_frame[0] as u8, hdr.skip_mode_frame[1] as u8]
    } else {
        [0, 0]
    };

    let coded_denom = if hdr.use_superres {
        hdr.superres_denom.saturating_sub(av1p::SUPERRES_DENOM_MIN as u32) as u8
    } else {
        0
    };

    vk::StdVideoDecodeAV1PictureInfo {
        flags,
        frame_type: hdr.frame_type as vk::StdVideoAV1FrameType,
        current_frame_id: hdr.current_frame_id,
        OrderHint: hdr.order_hint as u8,
        primary_ref_frame: hdr.primary_ref_frame as u8,
        refresh_frame_flags: hdr.refresh_frame_flags as u8,
        reserved1: 0,
        interpolation_filter: hdr.interpolation_filter as vk::StdVideoAV1InterpolationFilter,
        TxMode: hdr.tx_mode as vk::StdVideoAV1TxMode,
        delta_q_res: hdr.quantization_params.delta_q_res as u8,
        delta_lf_res: hdr.loop_filter_params.delta_lf_res,
        SkipModeFrame: skip_mode_frame,
        coded_denom,
        reserved2: [0; 3],
        OrderHints: encode_order_hints(hdr, order_hints_quirk),
        expectedFrameId: expected_frame_id,
        pTileInfo: tile_info,
        pQuantization: quantization,
        pSegmentation: p_segmentation,
        pLoopFilter: loop_filter,
        pCDEF: cdef,
        pLoopRestoration: loop_restoration,
        pGlobalMotion: global_motion,
        pFilmGrain: p_film_grain,
    }
}

/// Pick a physical DPB slot `0..slot_count` disjoint from all active `ref_map` slots
/// and not currently queued for compute display (`dpb_display_pending == 0`).
fn pick_free_dpb_slot(
    ref_map: &[Option<u32>; av1p::NUM_REF_FRAMES],
    dpb_display_pending: &[u32; AV1_MAX_DPB_SLOTS],
    slot_count: usize,
) -> Option<u32> {
    let limit = slot_count.min(AV1_MAX_DPB_SLOTS) as u32;
    (0..limit).find(|&slot| !ref_map.contains(&Some(slot)) && dpb_display_pending[slot as usize] == 0)
}

/// Build `reference_name_slot_indices[7]` and the deduplicated active DPB slot list
/// satisfying the strict bijection required by `VUID-09262` and `VUID-09263`.
fn build_active_refs(
    frame_is_intra: bool,
    ref_frame_idx: &[u8; av1p::REFS_PER_FRAME],
    ref_map: &[Option<u32>; av1p::NUM_REF_FRAMES],
) -> ([i32; vk::VK_MAX_VIDEO_AV1_REFERENCES_PER_FRAME_KHR], [u32; av1p::REFS_PER_FRAME], usize) {
    let mut slot_indices = [-1i32; vk::VK_MAX_VIDEO_AV1_REFERENCES_PER_FRAME_KHR];
    let mut unique_slots = [0u32; av1p::REFS_PER_FRAME];
    let mut unique_count = 0usize;

    if frame_is_intra {
        return (slot_indices, unique_slots, 0);
    }

    for i in 0..av1p::REFS_PER_FRAME {
        let ref_idx = ref_frame_idx[i] as usize;
        if let Some(dpb_slot) = ref_map.get(ref_idx).copied().flatten() {
            slot_indices[i] = dpb_slot as i32;
            if !unique_slots[..unique_count].contains(&dpb_slot) {
                unique_slots[unique_count] = dpb_slot;
                unique_count += 1;
            }
        }
    }

    (slot_indices, unique_slots, unique_count)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal MSB-first AV1 bit writer for synthesizing valid LowOverhead OBUs in CPU tests.
    struct BitWriter {
        bytes: Vec<u8>,
        cur: u8,
        bits_in_cur: u8,
    }

    impl BitWriter {
        fn new() -> Self {
            Self { bytes: Vec::new(), cur: 0, bits_in_cur: 0 }
        }

        fn write_bit(&mut self, v: bool) {
            self.cur = (self.cur << 1) | u8::from(v);
            self.bits_in_cur += 1;
            if self.bits_in_cur == 8 {
                self.bytes.push(self.cur);
                self.cur = 0;
                self.bits_in_cur = 0;
            }
        }

        fn write_bits(&mut self, val: u32, n: u8) {
            for shift in (0..n).rev() {
                self.write_bit(((val >> shift) & 1) != 0);
            }
        }

        fn trailing_bits(&mut self) {
            self.write_bit(true);
            while self.bits_in_cur != 0 {
                self.write_bit(false);
            }
        }

        fn byte_align(&mut self) {
            while self.bits_in_cur != 0 {
                self.write_bit(false);
            }
        }

        fn into_bytes(mut self) -> Vec<u8> {
            self.byte_align();
            self.bytes
        }
    }

    fn wrap_obu(obu_type: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(2 + payload.len());
        // forbidden=0 | type<<3 | ext=0 | has_size=1 | reserved=0
        out.push((obu_type << 3) | 0b10);
        // LEB128 payload size
        let mut sz = payload.len();
        loop {
            let mut b = (sz & 0x7F) as u8;
            sz >>= 7;
            if sz != 0 {
                b |= 0x80;
            }
            out.push(b);
            if sz == 0 {
                break;
            }
        }
        out.extend_from_slice(payload);
        out
    }

    /// Build a valid AV1 Sequence Header OBU (Main/High profile, 8/10-bit, optional tools).
    #[allow(clippy::too_many_arguments)]
    fn synth_sequence_header_obu(
        profile: u8,
        width: u32,
        height: u32,
        ten_bit: bool,
        enable_order_hint: bool,
        enable_superres: bool,
        enable_cdef: bool,
        enable_restoration: bool,
        film_grain: bool,
    ) -> Vec<u8> {
        let mut w = BitWriter::new();
        w.write_bits(profile as u32, 3); // seq_profile
        w.write_bit(false); // still_picture
        w.write_bit(false); // reduced_still_picture_header
        w.write_bit(false); // timing_info_present_flag
        w.write_bit(false); // initial_display_delay_present_flag
        w.write_bits(0, 5); // operating_points_cnt_minus_1 = 0
        w.write_bits(0, 12); // operating_point_idc[0]
        w.write_bits(8, 5); // seq_level_idx[0] = 4.0
        w.write_bit(false); // seq_tier[0]
        // frame_width_bits_minus_1 = 15, frame_height_bits_minus_1 = 15
        w.write_bits(15, 4);
        w.write_bits(15, 4);
        w.write_bits(width - 1, 16);
        w.write_bits(height - 1, 16);
        w.write_bit(false); // frame_id_numbers_present_flag
        w.write_bit(false); // use_128x128_superblock (64x64)
        w.write_bit(true); // enable_filter_intra
        w.write_bit(true); // enable_intra_edge_filter
        w.write_bit(true); // enable_interintra_compound
        w.write_bit(true); // enable_masked_compound
        w.write_bit(true); // enable_warped_motion
        w.write_bit(true); // enable_dual_filter
        w.write_bit(enable_order_hint);
        if enable_order_hint {
            w.write_bit(true); // enable_jnt_comp
            w.write_bit(true); // enable_ref_frame_mvs
        }
        w.write_bit(true); // seq_choose_screen_content_tools
        w.write_bit(true); // seq_choose_integer_mv
        if enable_order_hint {
            w.write_bits(6, 3); // order_hint_bits_minus_1 = 6 (7 bits)
        }
        w.write_bit(enable_superres);
        w.write_bit(enable_cdef);
        w.write_bit(enable_restoration);
        // color_config
        w.write_bit(ten_bit); // high_bitdepth
        if profile == 2 && ten_bit {
            w.write_bit(false); // twelve_bit
        }
        if profile != 1 {
            w.write_bit(false); // mono_chrome
        }
        w.write_bit(true); // color_description_present_flag
        w.write_bits(1, 8); // BT.709 primaries
        w.write_bits(1, 8); // BT.709 transfer
        w.write_bits(1, 8); // BT.709 matrix
        w.write_bit(false); // color_range (studio/limited)
        if profile == 0 {
            w.write_bits(1, 2); // chroma_sample_position = Vertical (Left)
        }
        w.write_bit(false); // separate_uv_delta_q
        w.write_bit(film_grain); // film_grain_params_present
        w.trailing_bits();
        wrap_obu(1, &w.into_bytes())
    }

    #[test]
    fn loop_restoration_size_encodes_log2_minus_5_not_pixels() {
        // Disabled -> [3, 3, 3] (log2(256) - 5 = 3).
        let mut lr = av1p::LoopRestorationParams { uses_lr: false, ..Default::default() };
        let disabled = build_loop_restoration(&lr);
        assert_eq!(disabled.LoopRestorationSize, [3, 3, 3]);
        assert_eq!(
            disabled.FrameRestorationType,
            [
                vk::STD_VIDEO_AV1_FRAME_RESTORATION_TYPE_NONE,
                vk::STD_VIDEO_AV1_FRAME_RESTORATION_TYPE_NONE,
                vk::STD_VIDEO_AV1_FRAME_RESTORATION_TYPE_NONE,
            ]
        );

        // Enabled: 64x64 luma (lr_unit_shift=0 -> 1) + 32x32 chroma (lr_uv_shift=1 -> 0).
        lr.uses_lr = true;
        lr.lr_unit_shift = 0;
        lr.lr_uv_shift = 1;
        lr.loop_restoration_size = [64, 32, 32]; // pixel values must NOT be copied verbatim
        lr.frame_restoration_type = [
            av1p::FrameRestorationType::Wiener,
            av1p::FrameRestorationType::Sgrproj,
            av1p::FrameRestorationType::Switchable,
        ];
        let enabled = build_loop_restoration(&lr);
        assert_eq!(enabled.LoopRestorationSize, [1, 0, 0]);
        assert_eq!(
            enabled.FrameRestorationType,
            [
                vk::STD_VIDEO_AV1_FRAME_RESTORATION_TYPE_WIENER,
                vk::STD_VIDEO_AV1_FRAME_RESTORATION_TYPE_SGRPROJ,
                vk::STD_VIDEO_AV1_FRAME_RESTORATION_TYPE_SWITCHABLE,
            ]
        );

        // 256x256 luma (lr_unit_shift=2 -> 3) + 128x128 chroma (lr_uv_shift=1 -> 2).
        lr.lr_unit_shift = 2;
        lr.lr_uv_shift = 1;
        lr.loop_restoration_size = [256, 128, 128];
        let large = build_loop_restoration(&lr);
        assert_eq!(large.LoopRestorationSize, [3, 2, 2]);
    }

    #[test]
    fn cdef_sec_strength_unmaps_4_back_to_3_and_damping_minus_3() {
        let mut cdef = av1p::CdefParams {
            cdef_damping: 5,
            cdef_bits: 2, // 4 entries
            ..Default::default()
        };
        cdef.cdef_y_pri_strength[..4].copy_from_slice(&[1, 7, 12, 15]);
        // cros-codecs maps raw 3 -> 4; Vulkan expects raw 2-bit 0..=3.
        cdef.cdef_y_sec_strength[..4].copy_from_slice(&[0, 1, 2, 4]);
        cdef.cdef_uv_pri_strength[..4].copy_from_slice(&[2, 5, 9, 14]);
        cdef.cdef_uv_sec_strength[..4].copy_from_slice(&[4, 2, 1, 0]);

        let vk_cdef = build_cdef(&cdef);
        assert_eq!(vk_cdef.cdef_damping_minus_3, 2);
        assert_eq!(vk_cdef.cdef_bits, 2);
        assert_eq!(vk_cdef.cdef_y_pri_strength, [1, 7, 12, 15, 0, 0, 0, 0]);
        assert_eq!(vk_cdef.cdef_y_sec_strength, [0, 1, 2, 3, 0, 0, 0, 0]);
        assert_eq!(vk_cdef.cdef_uv_pri_strength, [2, 5, 9, 14, 0, 0, 0, 0]);
        assert_eq!(vk_cdef.cdef_uv_sec_strength, [3, 2, 1, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn film_grain_ar_coeffs_preserve_raw_u8_bitcast_without_sub_128() {
        let mut fg = av1p::FilmGrainParams {
            apply_grain: true,
            update_grain: true,
            grain_seed: 0x1234,
            num_y_points: 14,
            num_cb_points: 10,
            num_cr_points: 10,
            ar_coeff_lag: 3,
            grain_scaling_minus_8: 2,
            ar_coeff_shift_minus_6: 1,
            grain_scale_shift: 3,
            chroma_scaling_from_luma: true,
            overlap_flag: true,
            clip_to_restricted_range: false,
            cb_mult: 128,
            cb_luma_mult: 192,
            cb_offset: 256,
            cr_mult: 128,
            cr_luma_mult: 192,
            cr_offset: 256,
            ..Default::default()
        };
        fg.ar_coeffs_y_plus_128[0] = 0;
        fg.ar_coeffs_y_plus_128[1] = 127;
        fg.ar_coeffs_y_plus_128[2] = 128;
        fg.ar_coeffs_y_plus_128[23] = 255;
        fg.ar_coeffs_cb_plus_128[24] = 200;
        fg.ar_coeffs_cr_plus_128[24] = 129;

        let vk_fg = build_film_grain(&fg);
        assert_eq!(vk_fg.ar_coeffs_y_plus_128[0] as u8, 0);
        assert_eq!(vk_fg.ar_coeffs_y_plus_128[1] as u8, 127);
        assert_eq!(vk_fg.ar_coeffs_y_plus_128[2] as u8, 128);
        assert_eq!(vk_fg.ar_coeffs_y_plus_128[2], -128i8);
        assert_eq!(vk_fg.ar_coeffs_y_plus_128[23] as u8, 255);
        assert_eq!(vk_fg.ar_coeffs_y_plus_128[23], -1i8);
        assert_eq!(vk_fg.ar_coeffs_cb_plus_128[24] as u8, 200);
        assert_eq!(vk_fg.ar_coeffs_cr_plus_128[24] as u8, 129);
        assert!(vk_fg.flags.chroma_scaling_from_luma());
        assert!(vk_fg.flags.overlap_flag());
        assert!(!vk_fg.flags.clip_to_restricted_range());
        assert!(vk_fg.flags.update_grain());
    }

    #[test]
    fn ref_frame_sign_bias_shifts_to_1_based_reference_names_and_clears_on_intra() {
        let mut hdr =
            FrameHeaderObu { frame_type: FrameType::InterFrame, frame_is_intra: false, ..Default::default() };
        // cros-codecs 0-based: index 0 (LAST), index 4 (BWDREF), index 6 (ALTREF).
        hdr.ref_frame_sign_bias = [true, false, false, false, true, false, true, false];
        let mask = encode_ref_frame_sign_bias(&hdr);
        assert_eq!(mask, (1 << 1) | (1 << 5) | (1 << 7));

        hdr.frame_is_intra = true;
        assert_eq!(encode_ref_frame_sign_bias(&hdr), 0);
    }

    #[test]
    fn order_hints_standard_vs_legacy_driver_shift_quirk() {
        let mut hdr = FrameHeaderObu {
            frame_is_intra: false,
            order_hints: [0, 10, 20, 30, 40, 50, 60, 70],
            ..Default::default()
        };
        assert_eq!(encode_order_hints(&hdr, false), [0, 10, 20, 30, 40, 50, 60, 70]);
        assert_eq!(encode_order_hints(&hdr, true), [10, 20, 30, 40, 50, 60, 70, 0]);

        hdr.frame_is_intra = true;
        assert_eq!(encode_order_hints(&hdr, false), [0; 8]);
        assert_eq!(encode_order_hints(&hdr, true), [0; 8]);
    }

    #[test]
    fn sequence_header_clamps_negative_order_hint_bits_and_maps_bit_depth_literally() {
        let mut seq = SequenceHeaderObu {
            enable_order_hint: false,
            order_hint_bits_minus_1: -1, // cros-codecs sentinel
            bit_depth: BitDepth::Depth10,
            seq_profile: Profile::Profile0,
            ..Default::default()
        };
        let owned = OwnedStdSeqHeader::from_obu(&seq);
        let vk_seq = owned.as_vk();
        assert_eq!(vk_seq.order_hint_bits_minus_1, 0);
        assert_eq!(owned.color_config.BitDepth, 10);
        assert!(!vk_seq.pColorConfig.is_null());
        assert!(vk_seq.pTimingInfo.is_null());

        seq.enable_order_hint = true;
        seq.order_hint_bits_minus_1 = 6;
        seq.bit_depth = BitDepth::Depth12;
        seq.timing_info_present_flag = true;
        seq.timing_info.num_units_in_display_tick = 1;
        seq.timing_info.time_scale = 60;
        let owned12 = OwnedStdSeqHeader::from_obu(&seq);
        let vk_seq12 = owned12.as_vk();
        assert_eq!(vk_seq12.order_hint_bits_minus_1, 6);
        assert_eq!(owned12.color_config.BitDepth, 12);
        assert!(!vk_seq12.pTimingInfo.is_null());
        assert_eq!(owned12.timing_info.time_scale, 60);
    }

    #[test]
    fn tile_info_single_tile_clamps_tile_size_bytes_minus_1_to_zero() {
        let mut ti = av1p::TileInfo {
            tile_cols: 1,
            tile_rows: 1,
            tile_size_bytes: 0, // cros-codecs single-tile value
            ..Default::default()
        };
        ti.mi_col_starts[0] = 0;
        ti.mi_col_starts[1] = 480;
        ti.mi_row_starts[0] = 0;
        ti.mi_row_starts[1] = 270;
        let storage = build_tile_info_storage(&ti);
        let vk_ti = build_tile_info(&ti, &storage);
        assert_eq!(vk_ti.tile_size_bytes_minus_1, 0);
        assert_eq!(vk_ti.TileCols, 1);
        assert_eq!(vk_ti.TileRows, 1);

        // Multi-tile: tile_size_bytes=4 -> tile_size_bytes_minus_1=3.
        ti.tile_cols = 2;
        ti.tile_rows = 2;
        ti.tile_size_bytes = 4;
        let storage2 = build_tile_info_storage(&ti);
        let vk_ti2 = build_tile_info(&ti, &storage2);
        assert_eq!(vk_ti2.tile_size_bytes_minus_1, 3);
    }

    #[test]
    fn picture_info_superres_coded_denom_and_skip_mode_guard() {
        let mut hdr = FrameHeaderObu {
            use_superres: true,
            superres_denom: 13, // 13 - 9 = 4
            skip_mode_present: false,
            skip_mode_frame: [1, 4], // must zero when !skip_mode_present
            ..Default::default()
        };
        let ts = TileInfoStorage::default();
        let ti = build_tile_info(&hdr.tile_info, &ts);
        let q = build_quantization(&hdr.quantization_params);
        let lf = build_loop_filter(&hdr.loop_filter_params);
        let cdef = build_cdef(&hdr.cdef_params);
        let lr = build_loop_restoration(&hdr.loop_restoration_params);
        let gm = build_global_motion(&hdr.global_motion_params);

        let pic =
            build_picture_info(&hdr, false, false, [0; 8], &ti, &q, null(), &lf, &cdef, &lr, &gm, null());
        assert_eq!(pic.coded_denom, 4);
        assert_eq!(pic.SkipModeFrame, [0, 0]);
        assert!(pic.flags.use_superres());
        assert!(!pic.flags.apply_grain());
        assert!(pic.pFilmGrain.is_null());

        hdr.use_superres = false;
        hdr.superres_denom = 8;
        hdr.skip_mode_present = true;
        let pic2 =
            build_picture_info(&hdr, false, false, [0; 8], &ti, &q, null(), &lf, &cdef, &lr, &gm, null());
        assert_eq!(pic2.coded_denom, 0);
        assert_eq!(pic2.SkipModeFrame, [1, 4]);
    }

    #[test]
    fn active_refs_bijection_and_intra_only_clears_refs() {
        let ref_map = [Some(2), Some(2), Some(5), Some(7), Some(2), None, Some(1), Some(8)];
        let ref_idx = [0, 1, 2, 3, 4, 5, 6];

        // Intra-only frame MUST clear all refs even when ref_map is populated.
        let (intra_slots, _, intra_cnt) = build_active_refs(true, &ref_idx, &ref_map);
        assert_eq!(intra_slots, [-1; 7]);
        assert_eq!(intra_cnt, 0);

        // Inter frame deduplicates aliased slots (2 appears 3 times -> listed once) and skips None.
        let (inter_slots, unique, cnt) = build_active_refs(false, &ref_idx, &ref_map);
        assert_eq!(inter_slots, [2, 2, 5, 7, 2, -1, 1]);
        assert_eq!(&unique[..cnt], &[2, 5, 7, 1]);

        // Every non-negative slot_index appears in unique_slots and vice versa (VUID-09262/09263).
        for &s in &inter_slots {
            if s >= 0 {
                assert!(unique[..cnt].contains(&(s as u32)));
            }
        }
        for &u in &unique[..cnt] {
            assert!(inter_slots.contains(&(u as i32)));
        }
    }

    #[test]
    fn free_dpb_slot_is_always_disjoint_from_refs_and_never_clobbers_pending_display() {
        // 8 distinct slots occupied (0..8) -> must pick slot 8.
        let ref_map = [Some(0), Some(1), Some(2), Some(3), Some(4), Some(5), Some(6), Some(7)];
        let mut pending = [0u32; AV1_MAX_DPB_SLOTS];
        assert_eq!(pick_free_dpb_slot(&ref_map, &pending, 9), Some(8));

        // Slot 8 pending display on 9-slot GPU -> must refuse (None) instead of clobbering it;
        // on 10-slot GPU -> picks idle slot 9 cleanly.
        pending[8] = 1;
        assert_eq!(pick_free_dpb_slot(&ref_map, &pending, 9), None);
        assert_eq!(pick_free_dpb_slot(&ref_map, &pending, 10), Some(9));

        // Slot 0 and 1 free, slot 0 pending display -> picks idle slot 1.
        let ref_map2 = [Some(2); 8];
        let mut pending2 = [0u32; AV1_MAX_DPB_SLOTS];
        pending2[0] = 1;
        assert_eq!(pick_free_dpb_slot(&ref_map2, &pending2, 9), Some(1));
    }

    #[test]
    fn profile_and_color_meta_handle_8bit_10bit_mono_and_siting() {
        let mut seq = SequenceHeaderObu {
            seq_profile: Profile::Profile0,
            bit_depth: BitDepth::Depth10,
            film_grain_params_present: true,
            ..Default::default()
        };
        seq.color_config.subsampling_x = true;
        seq.color_config.subsampling_y = true;
        seq.color_config.color_range = true;
        seq.color_config.matrix_coefficients = av1p::MatrixCoefficients::Bt2020Ncl;
        seq.color_config.chroma_sample_position = ChromaSamplePosition::Colocated;

        let spec = build_profile_spec(&seq).expect("10-bit 4:2:0 profile");
        assert_eq!(
            spec.codec,
            CodecProfile::Av1 { profile: vk::STD_VIDEO_AV1_PROFILE_MAIN, film_grain_support: true }
        );
        assert_eq!(spec.chroma_subsampling, vk::VK_VIDEO_CHROMA_SUBSAMPLING_420_BIT_KHR);
        assert_eq!(spec.luma_bit_depth, vk::VK_VIDEO_COMPONENT_BIT_DEPTH_10_BIT_KHR);

        let meta = build_frame_color_meta(&seq, 2160);
        assert_eq!(meta.sub_x, 2);
        assert_eq!(meta.sub_y, 2);
        assert_eq!(meta.bit_depth, 10);
        assert!(meta.full_range);
        assert_eq!(meta.matrix, ColorMatrix::Bt2020);
        assert_eq!(meta.siting, ChromaSiting::TopLeft);

        // Monochrome takes precedence over subsampling_x/y = true.
        seq.color_config.mono_chrome = true;
        let mono_spec = build_profile_spec(&seq).expect("mono profile");
        assert_eq!(mono_spec.chroma_subsampling, vk::VK_VIDEO_CHROMA_SUBSAMPLING_MONOCHROME_BIT_KHR);
        let mono_meta = build_frame_color_meta(&seq, 1080);
        assert_eq!(mono_meta.sub_x, 1);
        assert_eq!(mono_meta.sub_y, 1);
        assert_eq!(mono_meta.matrix, ColorMatrix::Mono);
    }

    #[test]
    fn parser_roundtrip_synthetic_sequence_header_populates_vulkan_structs() {
        let obu_bytes = synth_sequence_header_obu(0, 1920, 1080, true, false, true, true, true, true);
        let mut parser = SendParser::default();
        let ObuAction::Process(obu) = parser.read_obu(&obu_bytes).expect("read seq OBU") else {
            panic!("expected Process");
        };
        assert_eq!(obu.bytes_used, obu_bytes.len());
        let ParsedObu::SequenceHeader(rc_seq) = parser.parse_obu(obu).expect("parse seq OBU") else {
            panic!("expected SequenceHeader");
        };
        let seq = (*rc_seq).clone();
        drop(rc_seq);

        let owned = OwnedStdSeqHeader::from_obu(&seq);
        let vk_seq = owned.as_vk();
        assert_eq!(vk_seq.seq_profile, vk::STD_VIDEO_AV1_PROFILE_MAIN);
        assert_eq!(vk_seq.max_frame_width_minus_1, 1919);
        assert_eq!(vk_seq.max_frame_height_minus_1, 1079);
        assert_eq!(vk_seq.order_hint_bits_minus_1, 0);
        assert!(vk_seq.flags.enable_superres());
        assert!(vk_seq.flags.enable_cdef());
        assert!(vk_seq.flags.enable_restoration());
        assert!(vk_seq.flags.film_grain_params_present());
        assert_eq!(owned.color_config.BitDepth, 10);
        assert_eq!(owned.color_config.subsampling_x, 1);
        assert_eq!(owned.color_config.subsampling_y, 1);
        assert_eq!(owned.color_config.matrix_coefficients, vk::STD_VIDEO_AV1_MATRIX_COEFFICIENTS_BT_709);
        assert_eq!(
            owned.color_config.chroma_sample_position,
            vk::STD_VIDEO_AV1_CHROMA_SAMPLE_POSITION_VERTICAL
        );

        // Verify SendParser reset preserves sequence header cleanly.
        parser.reset_preserving_sequence(Some(&seq));
        assert!(parser.0.sequence_header.is_some());
    }

    #[test]
    fn segmentation_bitmask_packing_matches_vulkan_layout() {
        let mut seg = av1p::SegmentationParams { segmentation_enabled: true, ..Default::default() };
        seg.feature_enabled[0][0] = true; // ALT_Q
        seg.feature_enabled[0][5] = true; // REF_FRAME
        seg.feature_data[0][0] = -42;
        seg.feature_data[0][5] = 3;
        seg.feature_enabled[7][7] = true; // GLOBAL_MV
        seg.feature_data[7][7] = 1;

        let vk_seg = build_segmentation(&seg);
        assert_eq!(vk_seg.FeatureEnabled[0], (1 << 0) | (1 << 5));
        assert_eq!(vk_seg.FeatureData[0][0], -42);
        assert_eq!(vk_seg.FeatureData[0][5], 3);
        assert_eq!(vk_seg.FeatureEnabled[7], 1 << 7);
        assert_eq!(vk_seg.FeatureData[7][7], 1);
    }

    #[test]
    fn caps_validation_enforces_dpb_slots_active_refs_and_extents() {
        let mut caps = SessionCaps {
            effective_profile: VideoProfileSpec {
                codec: CodecProfile::Av1 {
                    profile: vk::STD_VIDEO_AV1_PROFILE_MAIN,
                    film_grain_support: true,
                },
                chroma_subsampling: vk::VK_VIDEO_CHROMA_SUBSAMPLING_420_BIT_KHR,
                luma_bit_depth: vk::VK_VIDEO_COMPONENT_BIT_DEPTH_8_BIT_KHR,
                chroma_bit_depth: vk::VK_VIDEO_COMPONENT_BIT_DEPTH_8_BIT_KHR,
            },
            dpb_coincide: true,
            dpb_distinct: false,
            separate_reference_images: true,
            picture_access_granularity: vk::VkExtent2D { width: 64, height: 64 },
            min_coded_extent: vk::VkExtent2D { width: 64, height: 64 },
            max_coded_extent: vk::VkExtent2D { width: 4096, height: 2304 },
            min_bitstream_offset_align: 256,
            min_bitstream_size_align: 256,
            max_dpb_slots: 9,
            max_active_refs: 7,
            dpb_format: vk::VK_FORMAT_G8_B8R8_2PLANE_420_UNORM,
            dst_format: vk::VK_FORMAT_G8_B8R8_2PLANE_420_UNORM,
            dpb_supports_sampled: true,
            dst_supports_sampled: true,
            film_grain_supported: true,
            use_distinct: false,
            use_layered_dpb: false,
        };

        assert!(caps_support_av1_sequence(&caps, 1920, 1080));
        assert_eq!(select_av1_dpb_slots(&caps), 9);
        caps.max_dpb_slots = 17;
        assert_eq!(select_av1_dpb_slots(&caps), 10);
        caps.use_distinct = true;
        assert_eq!(select_av1_dpb_slots(&caps), 9);
        caps.use_distinct = false;
        caps.max_dpb_slots = 9;
        assert!(caps_support_av1_sequence(&caps, 3840, 2160));
        // Below min_coded_extent -> unsupported.
        assert!(!caps_support_av1_sequence(&caps, 32, 32));
        // Above max_coded_extent -> unsupported.
        assert!(!caps_support_av1_sequence(&caps, 7680, 4320));
        // Insufficient DPB slots -> unsupported.
        caps.max_dpb_slots = 8;
        assert!(!caps_support_av1_sequence(&caps, 1920, 1080));
    }

    #[test]
    fn av1_vk_decoder_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<Av1VkDecoder>();
    }

    /// Synthesize a minimal valid AV1 KeyFrame OBU (64x64, single tile, CDEF + LR enabled)
    /// and verify full `SendParser` -> `PendingFrame` -> Vulkan struct mapping end-to-end.
    #[test]
    fn end_to_end_synthetic_keyframe_and_show_existing_frame_parse_cleanly() {
        // Sequence header: Profile 0, 64x64, 8-bit, order_hint enabled, superres=false,
        // cdef=true, restoration=true, film_grain=false.
        let seq_obu = synth_sequence_header_obu(0, 64, 64, false, true, false, true, true, false);

        // Hidden showable KeyFrame (FrameHeader OBU + separate TileGroup OBU) so we can test
        // FrameHeader + TileGroup split AND show_existing_frame right after it.
        let mut fh_w = BitWriter::new();
        fh_w.write_bit(false); // show_existing_frame = 0
        fh_w.write_bits(0, 2); // frame_type = KEY_FRAME (0)
        fh_w.write_bit(false); // show_frame = 0 (hidden keyframe)
        fh_w.write_bit(true); // showable_frame = 1
        fh_w.write_bit(false); // error_resilient_mode = 0
        fh_w.write_bit(false); // disable_cdf_update = 0
        fh_w.write_bit(false); // allow_screen_content_tools = 0
        fh_w.write_bit(false); // frame_size_override_flag = 0 (64x64)
        fh_w.write_bits(5, 7); // order_hint = 5 (7 bits)
        fh_w.write_bits(0x01, 8); // refresh_frame_flags = slot 0
        // render_size()
        fh_w.write_bit(false); // render_and_frame_size_different = 0
        fh_w.write_bit(false); // disable_frame_end_update_cdf = 0
        // tile_info(): 64x64 = 1x1 superblock -> single tile, uniform_tile_spacing_flag = 1
        fh_w.write_bit(true);
        // quantization_params(): base_q_idx=100, all delta_q=0, using_qmatrix=0
        fh_w.write_bits(100, 8);
        fh_w.write_bit(false); // delta_q_y_dc present=0
        fh_w.write_bit(false); // delta_q_u_dc present=0
        fh_w.write_bit(false); // delta_q_u_ac present=0
        fh_w.write_bit(false); // using_qmatrix = 0
        // segmentation_params(): disabled
        fh_w.write_bit(false);
        // delta_q_params(): delta_q_present = 0
        fh_w.write_bit(false);
        // loop_filter_params(): level[0]=10, level[1]=12, level[2]=4, level[3]=6, sharpness=2, delta_enabled=0
        fh_w.write_bits(10, 6);
        fh_w.write_bits(12, 6);
        fh_w.write_bits(4, 6);
        fh_w.write_bits(6, 6);
        fh_w.write_bits(2, 3);
        fh_w.write_bit(false);
        // cdef_params(): damping_minus_3=2, cdef_bits=0 (1 entry), y_pri=9, y_sec=3 (cros->4!), uv_pri=5, uv_sec=3
        fh_w.write_bits(2, 2);
        fh_w.write_bits(0, 2);
        fh_w.write_bits(9, 4);
        fh_w.write_bits(3, 2);
        fh_w.write_bits(5, 4);
        fh_w.write_bits(3, 2);
        // lr_params(): Y=Wiener (raw 2), U=Sgrproj (raw 3), V=None (raw 0),
        // 64x64 SB -> lr_unit_shift=0 (bit=0), 4:2:0 + chroma_lr -> lr_uv_shift=1 (bit=1)
        fh_w.write_bits(2, 2);
        fh_w.write_bits(3, 2);
        fh_w.write_bits(0, 2);
        fh_w.write_bit(false); // lr_unit_shift = 0 (64x64 -> log2-5 = 1)
        fh_w.write_bit(true); // lr_uv_shift = 1 (32x32 -> log2-5 = 0)
        // tx_mode(): tx_mode_select = 1 (Select)
        fh_w.write_bit(true);
        // skip_mode_params(): intra -> skipped
        // allow_warped_motion: intra -> skipped
        fh_w.write_bit(false); // reduced_tx_set = 0
        fh_w.trailing_bits();
        let fh_obu = wrap_obu(3, &fh_w.into_bytes());

        // TileGroup OBU (type 4): single tile payload [0xDE, 0xAD, 0xBE, 0xEF]
        let tile_payload = [0xDEu8, 0xAD, 0xBE, 0xEF];
        let tg_obu = wrap_obu(4, &tile_payload);

        // show_existing_frame OBU (type 3): show_existing_frame=1, frame_to_show_map_idx=0
        let mut sef_w = BitWriter::new();
        sef_w.write_bit(true);
        sef_w.write_bits(0, 3);
        sef_w.trailing_bits();
        let sef_obu = wrap_obu(3, &sef_w.into_bytes());

        let mut parser = SendParser::default();

        // 1. Parse SequenceHeader
        let ObuAction::Process(o1) = parser.read_obu(&seq_obu).unwrap() else {
            panic!("seq");
        };
        let ParsedObu::SequenceHeader(rc_seq) = parser.parse_obu(o1).unwrap() else {
            panic!("seq parsed");
        };
        let seq = (*rc_seq).clone();
        drop(rc_seq);

        // 2. Probe keyframe + parse FrameHeader
        let ObuAction::Process(o2) = parser.read_obu(&fh_obu).unwrap() else {
            panic!("fh");
        };
        assert!(parser.probe_is_keyframe(&o2));
        let ParsedObu::FrameHeader(fh) = parser.parse_obu(o2).unwrap() else {
            panic!("fh parsed");
        };
        assert_eq!(fh.frame_type, FrameType::KeyFrame);
        assert!(!fh.show_frame);
        assert!(fh.showable_frame);
        assert_eq!(fh.order_hint, 5);
        assert_eq!(fh.cdef_params.cdef_y_sec_strength[0], 4); // cros-codecs expanded 3 -> 4

        // 3. Parse TileGroup & build PendingFrame
        let ObuAction::Process(o3) = parser.read_obu(&tg_obu).unwrap() else {
            panic!("tg");
        };
        let ParsedObu::TileGroup(tg) = parser.parse_obu(o3).unwrap() else {
            panic!("tg parsed");
        };
        let mut pf = PendingFrame::new(fh.clone(), 40_000);
        pf.append_tile_group(&tg).unwrap();
        assert!(pf.is_complete());
        assert_eq!(pf.bitstream, tile_payload);
        assert_eq!(pf.tile_offsets, vec![0]);
        assert_eq!(pf.tile_sizes, vec![4]);

        // 4. Verify Vulkan CDEF + LoopRestoration + TileInfo + PictureInfo + RefInfo
        let vk_cdef = build_cdef(&fh.cdef_params);
        assert_eq!(vk_cdef.cdef_damping_minus_3, 2);
        assert_eq!(vk_cdef.cdef_y_pri_strength[0], 9);
        assert_eq!(vk_cdef.cdef_y_sec_strength[0], 3); // unmapped back to 3!
        assert_eq!(vk_cdef.cdef_uv_sec_strength[0], 3);

        let vk_lr = build_loop_restoration(&fh.loop_restoration_params);
        assert_eq!(
            vk_lr.FrameRestorationType,
            [
                vk::STD_VIDEO_AV1_FRAME_RESTORATION_TYPE_WIENER,
                vk::STD_VIDEO_AV1_FRAME_RESTORATION_TYPE_SGRPROJ,
                vk::STD_VIDEO_AV1_FRAME_RESTORATION_TYPE_NONE,
            ]
        );
        assert_eq!(vk_lr.LoopRestorationSize, [1, 0, 0]);

        let ts = build_tile_info_storage(&fh.tile_info);
        let vk_ti = build_tile_info(&fh.tile_info, &ts);
        assert_eq!(vk_ti.TileCols, 1);
        assert_eq!(vk_ti.TileRows, 1);
        assert_eq!(vk_ti.tile_size_bytes_minus_1, 0);

        let vk_ref = build_reference_info(&fh, false);
        assert_eq!(vk_ref.frame_type, vk::STD_VIDEO_AV1_FRAME_TYPE_KEY as u8);
        assert_eq!(vk_ref.OrderHint, 5);
        assert_eq!(vk_ref.RefFrameSignBias, 0);

        // Update parser reference state and parse show_existing_frame
        parser.ref_frame_update(&fh).unwrap();
        let ObuAction::Process(o4) = parser.read_obu(&sef_obu).unwrap() else {
            panic!("sef");
        };
        // show_existing_frame MUST NOT pass probe_is_keyframe after reset
        assert!(!parser.probe_is_keyframe(&o4));
        let ParsedObu::FrameHeader(sef) = parser.parse_obu(o4).unwrap() else {
            panic!("sef parsed");
        };
        assert!(sef.show_existing_frame);
        assert_eq!(sef.frame_to_show_map_idx, 0);
        assert_eq!(sef.frame_type, FrameType::KeyFrame);
        assert_eq!(sef.refresh_frame_flags, 0xFF);
        assert_eq!(build_frame_color_meta(&seq, fh.frame_height).bit_depth, 8);
    }

    #[test]
    fn pending_frame_accumulates_multiple_tile_groups_in_order() {
        // 128x64 with 64x64 superblocks = 2x1 superblocks -> 2 tiles split across 2 TileGroup OBUs.
        let seq_obu = synth_sequence_header_obu(0, 128, 64, false, false, false, false, false, false);

        let mut fh_w = BitWriter::new();
        fh_w.write_bit(false); // show_existing_frame = 0
        fh_w.write_bits(0, 2); // KEY_FRAME
        fh_w.write_bit(true); // show_frame = 1 (error_resilient=1, refresh=0xFF)
        fh_w.write_bit(false); // disable_cdf_update = 0
        fh_w.write_bit(false); // allow_screen_content_tools = 0
        fh_w.write_bit(false); // frame_size_override_flag = 0 (128x64)
        // order_hint: 0 bits (disabled)
        // render_size()
        fh_w.write_bit(false); // render_and_frame_size_different = 0
        fh_w.write_bit(false); // disable_frame_end_update_cdf = 0
        // tile_info(): 2x1 SBs -> uniform_tile_spacing_flag = 1, increment_tile_cols_log2 = 1 (cols_log2=1 -> 2 cols)
        fh_w.write_bit(true); // uniform_tile_spacing_flag = 1
        fh_w.write_bit(true); // increment_tile_cols_log2 = 1 (now tile_cols_log2 == max_log2_tile_cols == 1)
        // tile_rows_log2 == max_log2_tile_rows == 0 -> no row bits
        fh_w.write_bits(1, 1); // context_update_tile_id = 1 (1 bit)
        fh_w.write_bits(1, 2); // tile_size_bytes_minus_1 = 1 (2 bytes)
        // quantization_params(): base_q_idx=50, all deltas 0, using_qmatrix=0
        fh_w.write_bits(50, 8);
        fh_w.write_bit(false);
        fh_w.write_bit(false);
        fh_w.write_bit(false);
        fh_w.write_bit(false);
        // segmentation_params(): disabled
        fh_w.write_bit(false);
        // delta_q_params(): delta_q_present = 0
        fh_w.write_bit(false);
        // loop_filter_params(): level[0]=0, level[1]=0, sharpness=0, delta_enabled=0
        fh_w.write_bits(0, 6);
        fh_w.write_bits(0, 6);
        fh_w.write_bits(0, 3);
        fh_w.write_bit(false);
        // cdef / lr: disabled in seq header
        // tx_mode(): tx_mode_select = 0 (Largest)
        fh_w.write_bit(false);
        fh_w.write_bit(false); // reduced_tx_set = 0
        fh_w.trailing_bits();
        let fh_obu = wrap_obu(3, &fh_w.into_bytes());

        // TileGroup 0: tile_start_and_end_present=1, tg_start=0 (1b), tg_end=0 (1b), align, payload=[0x11, 0x22]
        let mut tg0_w = BitWriter::new();
        tg0_w.write_bit(true);
        tg0_w.write_bits(0, 1);
        tg0_w.write_bits(0, 1);
        let mut tg0_bytes = tg0_w.into_bytes();
        tg0_bytes.extend_from_slice(&[0x11, 0x22]);
        let tg0_obu = wrap_obu(4, &tg0_bytes);

        // TileGroup 1: tile_start_and_end_present=1, tg_start=1 (1b), tg_end=1 (1b), align, payload=[0x33, 0x44, 0x55]
        let mut tg1_w = BitWriter::new();
        tg1_w.write_bit(true);
        tg1_w.write_bits(1, 1);
        tg1_w.write_bits(1, 1);
        let mut tg1_bytes = tg1_w.into_bytes();
        tg1_bytes.extend_from_slice(&[0x33, 0x44, 0x55]);
        let tg1_obu = wrap_obu(4, &tg1_bytes);

        let mut parser = SendParser::default();
        let ObuAction::Process(o_seq) = parser.read_obu(&seq_obu).unwrap() else {
            panic!("seq");
        };
        let _ = parser.parse_obu(o_seq).unwrap();

        let ObuAction::Process(o_fh) = parser.read_obu(&fh_obu).unwrap() else {
            panic!("fh");
        };
        let ParsedObu::FrameHeader(fh) = parser.parse_obu(o_fh).unwrap() else {
            panic!("fh parsed");
        };
        assert_eq!(fh.tile_info.tile_cols, 2);
        assert_eq!(fh.tile_info.tile_rows, 1);
        assert_eq!(fh.tile_info.context_update_tile_id, 1);
        assert_eq!(fh.tile_info.tile_size_bytes, 2);

        let ts = build_tile_info_storage(&fh.tile_info);
        let vk_ti = build_tile_info(&fh.tile_info, &ts);
        assert_eq!(vk_ti.TileCols, 2);
        assert_eq!(vk_ti.TileRows, 1);
        assert_eq!(vk_ti.context_update_tile_id, 1);
        assert_eq!(vk_ti.tile_size_bytes_minus_1, 1);

        let mut pf = PendingFrame::new(fh, 80_000);
        let ObuAction::Process(o_tg0) = parser.read_obu(&tg0_obu).unwrap() else {
            panic!("tg0");
        };
        let ParsedObu::TileGroup(tg0) = parser.parse_obu(o_tg0).unwrap() else {
            panic!("tg0 parsed");
        };
        pf.append_tile_group(&tg0).unwrap();
        assert!(!pf.is_complete());
        assert_eq!(pf.tile_offsets, vec![0]);
        assert_eq!(pf.tile_sizes, vec![2]);

        let ObuAction::Process(o_tg1) = parser.read_obu(&tg1_obu).unwrap() else {
            panic!("tg1");
        };
        let ParsedObu::TileGroup(tg1) = parser.parse_obu(o_tg1).unwrap() else {
            panic!("tg1 parsed");
        };
        pf.append_tile_group(&tg1).unwrap();
        assert!(pf.is_complete());
        assert_eq!(pf.bitstream, vec![0x11, 0x22, 0x33, 0x44, 0x55]);
        assert_eq!(pf.tile_offsets, vec![0, 2]);
        assert_eq!(pf.tile_sizes, vec![2, 3]);
    }
}
