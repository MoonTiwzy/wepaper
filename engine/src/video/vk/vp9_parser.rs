//! Zero-dependency pure-Rust VP9 Annex B superframe splitter and Section 6.2
//! uncompressed frame header parser, structured directly for `VK_KHR_video_decode_vp9`.
//!
//! Self-contained without pulling in `cros-codecs` or Vulkan FFI types.

pub const NUM_REF_FRAMES: usize = 8;
pub const REFS_PER_FRAME: usize = 3;
pub const MAX_REF_FRAMES: usize = 4;
pub const LOOP_FILTER_ADJUSTMENTS: usize = 2;
pub const MAX_SEGMENTS: usize = 8;
pub const SEG_LVL_MAX: usize = 4;
pub const MAX_SEGMENTATION_TREE_PROBS: usize = 7;
pub const MAX_SEGMENTATION_PRED_PROB: usize = 3;
#[allow(dead_code)]
pub const MAX_FRAMES_IN_SUPERFRAME: usize = 8;

const FRAME_MARKER: u32 = 0x02;
const SYNC_CODE: u32 = 0x49_83_42;
const SUPERFRAME_MARKER_MASK: u8 = 0xE0;
const SUPERFRAME_MARKER: u8 = 0xC0;
const MIN_TILE_WIDTH_B64: u32 = 4;
const MAX_TILE_WIDTH_B64: u32 = 64;
const DEFAULT_REF_DELTAS: [i8; MAX_REF_FRAMES] = [1, 0, -1, -1];

/// VP9 profile (`StdVideoVP9Profile` 1:1 discriminants).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum Vp9Profile {
    #[default]
    Profile0 = 0,
    Profile1 = 1,
    Profile2 = 2,
    Profile3 = 3,
}

/// VP9 frame type (`StdVideoVP9FrameType` 1:1 discriminants).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum Vp9FrameType {
    #[default]
    Key = 0,
    NonKey = 1,
}

/// VP9 interpolation filter (`StdVideoVP9InterpolationFilter` 1:1 discriminants).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum Vp9InterpolationFilter {
    #[default]
    EightTap = 0,
    EightTapSmooth = 1,
    EightTapSharp = 2,
    Bilinear = 3,
    Switchable = 4,
}

/// VP9 color space (`StdVideoVP9ColorSpace` 1:1 discriminants).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum Vp9ColorSpace {
    #[default]
    Unknown = 0,
    Bt601 = 1,
    Bt709 = 2,
    Smpte170 = 3,
    Smpte240 = 4,
    Bt2020 = 5,
    Reserved = 6,
    Rgb = 7,
}

/// Vulkan-supported VP9 chroma subsampling (VP9 4:4:0 has no Vulkan representation).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Vp9ChromaSubsampling {
    #[default]
    Yuv420 = 1,
    Yuv422 = 2,
    Yuv444 = 3,
}

/// Maps 1:1 to `StdVideoVP9ColorConfig`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Vp9ColorConfig {
    /// `false` = studio/limited range (16-235), `true` = full range (0-255).
    pub color_range: bool,
    /// Sample bit depth: `8`, `10`, or `12`.
    pub bit_depth: u8,
    pub subsampling_x: bool,
    pub subsampling_y: bool,
    pub color_space: Vp9ColorSpace,
}

impl Default for Vp9ColorConfig {
    fn default() -> Self {
        Self {
            color_range: false,
            bit_depth: 8,
            subsampling_x: true,
            subsampling_y: true,
            color_space: Vp9ColorSpace::Unknown,
        }
    }
}

impl Vp9ColorConfig {
    /// Return the Vulkan-supported chroma subsampling, rejecting 4:4:0 (`!x && y`).
    pub fn chroma_subsampling(&self) -> Result<Vp9ChromaSubsampling, String> {
        match (self.subsampling_x, self.subsampling_y) {
            (true, true) => Ok(Vp9ChromaSubsampling::Yuv420),
            (true, false) => Ok(Vp9ChromaSubsampling::Yuv422),
            (false, false) => Ok(Vp9ChromaSubsampling::Yuv444),
            (false, true) => Err("VP9 4:4:0 chroma subsampling is not supported by Vulkan Video".into()),
        }
    }
}

/// Maps 1:1 to `StdVideoVP9LoopFilter`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Vp9LoopFilter {
    pub delta_enabled: bool,
    /// True only when both `delta_enabled` and `delta_update` are set in this frame.
    pub delta_update: bool,
    pub level: u8,
    pub sharpness: u8,
    /// Bitmask for this frame's syntax: bit `i` (`0..4`) = `update_ref_delta[i]`.
    pub update_ref_delta_mask: u8,
    /// Current persisted effective reference deltas (`[1, 0, -1, -1]` after reset).
    pub ref_deltas: [i8; MAX_REF_FRAMES],
    /// Bitmask for this frame's syntax: bit `i` (`0..2`) = `update_mode_delta[i]`.
    pub update_mode_delta_mask: u8,
    /// Current persisted effective mode deltas (`[0, 0]` after reset).
    pub mode_deltas: [i8; LOOP_FILTER_ADJUSTMENTS],
}

impl Default for Vp9LoopFilter {
    fn default() -> Self {
        Self {
            delta_enabled: false,
            delta_update: false,
            level: 0,
            sharpness: 0,
            update_ref_delta_mask: 0,
            ref_deltas: DEFAULT_REF_DELTAS,
            update_mode_delta_mask: 0,
            mode_deltas: [0; LOOP_FILTER_ADJUSTMENTS],
        }
    }
}

/// Maps 1:1 to `StdVideoVP9Segmentation`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Vp9Segmentation {
    /// True only when `segmentation_enabled && segmentation_update_map`.
    pub update_map: bool,
    /// True only when `segmentation_enabled && segmentation_update_map && segmentation_temporal_update`.
    pub temporal_update: bool,
    /// True only when `segmentation_enabled && segmentation_update_data`.
    pub update_data: bool,
    /// Persisted `segmentation_abs_or_delta_update` (cleared on `setup_past_independence`).
    pub abs_or_delta_update: bool,
    /// Persisted segmentation tree probabilities (`[255; 7]` default).
    pub tree_probs: [u8; MAX_SEGMENTATION_TREE_PROBS],
    /// Persisted segmentation prediction probabilities (`[255; 3]` default).
    pub pred_probs: [u8; MAX_SEGMENTATION_PRED_PROB],
    /// Bitmask per segment `i in 0..8`: bit `j in 0..4` (`AltQ=0, AltL=1, RefFrame=2, LvlSkip=3`).
    pub feature_enabled_mask: [u8; MAX_SEGMENTS],
    /// Signed parsed feature data (`0` whenever the corresponding `feature_enabled_mask` bit is 0).
    pub feature_data: [[i16; SEG_LVL_MAX]; MAX_SEGMENTS],
}

impl Default for Vp9Segmentation {
    fn default() -> Self {
        Self {
            update_map: false,
            temporal_update: false,
            update_data: false,
            abs_or_delta_update: false,
            tree_probs: [255; MAX_SEGMENTATION_TREE_PROBS],
            pred_probs: [255; MAX_SEGMENTATION_PRED_PROB],
            feature_enabled_mask: [0; MAX_SEGMENTS],
            feature_data: [[0; SEG_LVL_MAX]; MAX_SEGMENTS],
        }
    }
}

/// Parsed VP9 Section 6.2 uncompressed frame header with all Vulkan Video derived fields.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Vp9FrameHeader {
    pub profile: Vp9Profile,
    pub frame_type: Vp9FrameType,
    pub show_frame: bool,
    pub error_resilient_mode: bool,
    pub intra_only: bool,
    pub allow_high_precision_mv: bool,
    pub refresh_frame_context: bool,
    pub frame_parallel_decoding_mode: bool,
    pub segmentation_enabled: bool,
    /// Derived per VP9 Section 7.2.6 (`StdVideoDecodeVP9PictureInfoFlags::UsePrevFrameMvs`).
    pub use_prev_frame_mvs: bool,

    pub width: u32,
    pub height: u32,
    pub render_width: u32,
    pub render_height: u32,

    /// Forced to `0` when `is_intra() || error_resilient_mode` per VP9 Section 7.2.
    pub frame_context_idx: u8,
    pub reset_frame_context: u8,
    pub refresh_frame_flags: u8,
    /// Logical reference slot indices (`0..8`) for `[LAST, GOLDEN, ALTREF]`.
    pub ref_frame_idx: [u8; REFS_PER_FRAME],
    /// Exact `StdVideoDecodeVP9PictureInfo::ref_frame_sign_bias_mask`:
    /// bit 0 = 0 (`INTRA`), bit 1 = `LAST`, bit 2 = `GOLDEN`, bit 3 = `ALTREF`.
    pub ref_frame_sign_bias_mask: u8,
    pub interpolation_filter: Vp9InterpolationFilter,

    pub base_q_idx: u8,
    pub delta_q_y_dc: i8,
    pub delta_q_uv_dc: i8,
    pub delta_q_uv_ac: i8,
    pub tile_cols_log2: u8,
    pub tile_rows_log2: u8,
    pub lossless: bool,

    /// Byte length of Section 6.2 uncompressed header (`compressedHeaderOffset` relative to frame start).
    pub uncompressed_header_size: u32,
    /// Byte length of Section 6.3 compressed header (`header_size_in_bytes`).
    pub compressed_header_size: u32,
    /// Byte offset of Section 6.4 tile data relative to frame start (`uncompressed + compressed`).
    pub tiles_offset: u32,

    pub color_config: Vp9ColorConfig,
    pub loop_filter: Vp9LoopFilter,
    pub segmentation: Vp9Segmentation,
}

impl Vp9FrameHeader {
    pub fn is_intra(&self) -> bool {
        self.frame_type == Vp9FrameType::Key || self.intra_only
    }
}

/// Result of parsing one unpacked VP9 frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Vp9Frame {
    /// `show_existing_frame == 1`: display the existing picture in logical ref slot `0..8`
    /// without invoking `vkCmdDecodeVideoKHR` or updating parser DPB / `prev_decoded` state.
    ShowExisting { frame_to_show_map_idx: u8 },
    /// Normal coded frame ready for `vkCmdDecodeVideoKHR`.
    Coded(Box<Vp9FrameHeader>),
}

/// Split a VP9 container packet into individual frame slices per Annex B (superframe index).
/// Non-superframe packets return a single slice equal to `packet`.
pub fn split_superframe(packet: &[u8]) -> Result<Vec<&[u8]>, String> {
    let mut frames = Vec::new();
    split_superframe_into(packet, &mut frames)?;
    Ok(frames)
}

/// Zero-allocation reusable-`Vec` variant of [`split_superframe`].
#[allow(dead_code)]
pub fn split_superframe_into<'a>(packet: &'a [u8], out: &mut Vec<&'a [u8]>) -> Result<(), String> {
    out.clear();
    let Some(&marker) = packet.last() else {
        return Err("empty VP9 packet".into());
    };
    if (marker & SUPERFRAME_MARKER_MASK) != SUPERFRAME_MARKER {
        out.push(packet);
        return Ok(());
    }
    let bytes_per_size = usize::from(((marker >> 3) & 0x03) + 1);
    let count = usize::from((marker & 0x07) + 1);
    let index_size = 2 + bytes_per_size * count;
    if packet.len() < index_size || packet[packet.len() - index_size] != marker {
        // False-positive trailing byte on a regular single frame.
        out.push(packet);
        return Ok(());
    }
    let payload_end = packet.len() - index_size;
    let index_bytes = &packet[payload_end + 1..packet.len() - 1];
    let mut offset = 0usize;
    out.reserve(count);
    for i in 0..count {
        let mut frame_size = 0usize;
        for j in 0..bytes_per_size {
            frame_size |= usize::from(index_bytes[i * bytes_per_size + j]) << (j * 8);
        }
        if frame_size == 0 {
            return Err(format!("VP9 superframe contains zero-length frame at index {i}"));
        }
        let end = offset
            .checked_add(frame_size)
            .filter(|&e| e <= payload_end)
            .ok_or_else(|| format!("VP9 superframe frame {i} size {frame_size} exceeds packet payload"))?;
        out.push(&packet[offset..end]);
        offset = end;
    }
    Ok(())
}

/// Stateful VP9 Section 6.2 header parser tracking cross-frame loop filter deltas,
/// segmentation tables, 8 logical reference dimensions, and `UsePrevFrameMvs`.
#[derive(Clone, Debug)]
pub struct Vp9Parser {
    color_config: Vp9ColorConfig,
    lf_ref_deltas: [i8; MAX_REF_FRAMES],
    lf_mode_deltas: [i8; LOOP_FILTER_ADJUSTMENTS],
    seg: Vp9Segmentation,
    ref_dims: [Option<(u32, u32)>; NUM_REF_FRAMES],
    /// `(width, height, show_frame)` of the previously decoded (non-`show_existing_frame`) picture.
    prev_decoded: Option<(u32, u32, bool)>,
}

impl Default for Vp9Parser {
    fn default() -> Self {
        Self::new()
    }
}

impl Vp9Parser {
    pub fn new() -> Self {
        Self {
            color_config: Vp9ColorConfig::default(),
            lf_ref_deltas: DEFAULT_REF_DELTAS,
            lf_mode_deltas: [0; LOOP_FILTER_ADJUSTMENTS],
            seg: Vp9Segmentation::default(),
            ref_dims: [None; NUM_REF_FRAMES],
            prev_decoded: None,
        }
    }

    /// Clear all cross-frame state (call on seek, stream switch, or discontinuity).
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Coded `(width, height)` currently tracked for each of the 8 logical VP9 ref slots.
    #[allow(dead_code)]
    pub fn ref_dims(&self) -> &[Option<(u32, u32)>; NUM_REF_FRAMES] {
        &self.ref_dims
    }

    /// Parse a single unpacked VP9 frame (after [`split_superframe`]).
    /// Transactional: on `Err`, internal parser state is left unmodified.
    pub fn parse_frame(&mut self, data: &[u8]) -> Result<Vp9Frame, String> {
        let mut r = BitReader::new(data);

        let marker = r.read_bits(2)?;
        if marker != FRAME_MARKER {
            return Err(format!("invalid VP9 frame marker: {marker:#x}"));
        }

        let profile_low = r.read_bits(1)?;
        let profile_high = r.read_bits(1)?;
        let profile = match (profile_high << 1) | profile_low {
            0 => Vp9Profile::Profile0,
            1 => Vp9Profile::Profile1,
            2 => Vp9Profile::Profile2,
            3 => {
                if r.read_bit()? {
                    return Err("invalid VP9 profile 3 reserved_zero bit".into());
                }
                Vp9Profile::Profile3
            }
            _ => unreachable!(),
        };

        if r.read_bit()? {
            let idx = r.read_bits(3)? as u8;
            return Ok(Vp9Frame::ShowExisting { frame_to_show_map_idx: idx });
        }

        let frame_type = if r.read_bit()? { Vp9FrameType::NonKey } else { Vp9FrameType::Key };
        let show_frame = r.read_bit()?;
        let error_resilient_mode = r.read_bit()?;

        // Work on local copies so malformed packets never corrupt persisted state.
        let mut color = self.color_config;
        let mut lf_ref = self.lf_ref_deltas;
        let mut lf_mode = self.lf_mode_deltas;
        let mut seg = self.seg;

        let mut intra_only = false;
        let mut reset_frame_context = 0u8;
        let refresh_frame_flags: u8;
        let mut ref_frame_idx = [0u8; REFS_PER_FRAME];
        let mut ref_frame_sign_bias_mask = 0u8;
        let mut allow_high_precision_mv = false;
        let mut interpolation_filter = Vp9InterpolationFilter::EightTap;
        let width: u32;
        let height: u32;
        let render_width: u32;
        let render_height: u32;

        if frame_type == Vp9FrameType::Key {
            check_sync_code(&mut r)?;
            parse_color_config(&mut r, profile, &mut color)?;
            (width, height) = read_frame_size(&mut r)?;
            (render_width, render_height) = read_render_size(&mut r, width, height)?;
            refresh_frame_flags = 0xFF;
        } else {
            if !show_frame {
                intra_only = r.read_bit()?;
            }
            if !error_resilient_mode {
                reset_frame_context = r.read_bits(2)? as u8;
            }
            if intra_only {
                check_sync_code(&mut r)?;
                if profile != Vp9Profile::Profile0 {
                    parse_color_config(&mut r, profile, &mut color)?;
                } else {
                    color = Vp9ColorConfig {
                        color_range: false,
                        bit_depth: 8,
                        subsampling_x: true,
                        subsampling_y: true,
                        color_space: Vp9ColorSpace::Bt601,
                    };
                }
                refresh_frame_flags = r.read_bits(8)? as u8;
                (width, height) = read_frame_size(&mut r)?;
                (render_width, render_height) = read_render_size(&mut r, width, height)?;
            } else {
                refresh_frame_flags = r.read_bits(8)? as u8;
                for (i, slot) in ref_frame_idx.iter_mut().enumerate() {
                    *slot = r.read_bits(3)? as u8;
                    let bias = r.read_bits(1)? as u8;
                    ref_frame_sign_bias_mask |= bias << (i + 1);
                }
                (width, height) = self.read_frame_size_with_refs(&mut r, &ref_frame_idx)?;
                (render_width, render_height) = read_render_size(&mut r, width, height)?;
                allow_high_precision_mv = r.read_bit()?;
                interpolation_filter = read_interpolation_filter(&mut r)?;
            }
        }

        // Reject 4:4:0 cleanly: Vulkan Video has no 4:4:0 chroma subsampling format.
        color.chroma_subsampling()?;

        let (refresh_frame_context, frame_parallel_decoding_mode) =
            if !error_resilient_mode { (r.read_bit()?, r.read_bit()?) } else { (false, true) };

        let mut frame_context_idx = r.read_bits(2)? as u8;
        let is_intra = frame_type == Vp9FrameType::Key || intra_only;

        // VP9 Section 7.2 setup_past_independence().
        if is_intra || error_resilient_mode {
            frame_context_idx = 0;
            lf_ref = DEFAULT_REF_DELTAS;
            lf_mode = [0; LOOP_FILTER_ADJUSTMENTS];
            seg = Vp9Segmentation::default();
        }

        // VP9 Section 6.2.8 loop_filter_params().
        let loop_filter = parse_loop_filter(&mut r, &mut lf_ref, &mut lf_mode)?;

        // VP9 Section 6.2.9 quantization_params().
        let base_q_idx = r.read_bits(8)? as u8;
        let delta_q_y_dc = read_delta_q(&mut r)?;
        let delta_q_uv_dc = read_delta_q(&mut r)?;
        let delta_q_uv_ac = read_delta_q(&mut r)?;
        let lossless = base_q_idx == 0 && delta_q_y_dc == 0 && delta_q_uv_dc == 0 && delta_q_uv_ac == 0;

        // VP9 Section 6.2.10 segmentation_params().
        let segmentation_enabled = parse_segmentation(&mut r, &mut seg)?;

        // VP9 Section 6.2.12 tile_info().
        let (tile_cols_log2, tile_rows_log2) = parse_tile_info(&mut r, width)?;

        let compressed_header_size = r.read_bits(16)?;
        let uncompressed_header_size = r.bytes_consumed();
        let tiles_offset = uncompressed_header_size
            .checked_add(compressed_header_size)
            .ok_or_else(|| "VP9 header offset overflow".to_owned())?;

        if tiles_offset as usize > data.len() {
            return Err(format!(
                "VP9 frame truncated: tiles_offset ({tiles_offset}) exceeds frame length ({})",
                data.len()
            ));
        }

        // VP9 Section 7.2.6 compute_image_size() -> UsePrevFrameMvs.
        let use_prev_frame_mvs =
            self.prev_decoded.is_some_and(|(pw, ph, prev_show)| prev_show && pw == width && ph == height)
                && !error_resilient_mode
                && !is_intra;

        // Commit state only after full header validation succeeds.
        self.color_config = color;
        self.lf_ref_deltas = lf_ref;
        self.lf_mode_deltas = lf_mode;
        self.seg = seg;
        for (i, slot) in self.ref_dims.iter_mut().enumerate() {
            if (refresh_frame_flags & (1u8 << i)) != 0 {
                *slot = Some((width, height));
            }
        }
        self.prev_decoded = Some((width, height, show_frame));

        Ok(Vp9Frame::Coded(Box::new(Vp9FrameHeader {
            profile,
            frame_type,
            show_frame,
            error_resilient_mode,
            intra_only,
            allow_high_precision_mv,
            refresh_frame_context,
            frame_parallel_decoding_mode,
            segmentation_enabled,
            use_prev_frame_mvs,
            width,
            height,
            render_width,
            render_height,
            frame_context_idx,
            reset_frame_context,
            refresh_frame_flags,
            ref_frame_idx,
            ref_frame_sign_bias_mask,
            interpolation_filter,
            base_q_idx,
            delta_q_y_dc,
            delta_q_uv_dc,
            delta_q_uv_ac,
            tile_cols_log2,
            tile_rows_log2,
            lossless,
            uncompressed_header_size,
            compressed_header_size,
            tiles_offset,
            color_config: color,
            loop_filter,
            segmentation: seg,
        })))
    }

    fn read_frame_size_with_refs(
        &self,
        r: &mut BitReader<'_>,
        ref_frame_idx: &[u8; REFS_PER_FRAME],
    ) -> Result<(u32, u32), String> {
        for &idx in ref_frame_idx {
            if r.read_bit()? {
                return self.ref_dims[usize::from(idx)]
                    .ok_or_else(|| format!("VP9 inter frame references unpopulated ref slot {idx}"));
            }
        }
        read_frame_size(r)
    }
}

fn check_sync_code(r: &mut BitReader<'_>) -> Result<(), String> {
    let sync = r.read_bits(24)?;
    if sync != SYNC_CODE {
        return Err(format!("invalid VP9 sync code: {sync:#08x}"));
    }
    Ok(())
}

fn parse_color_config(
    r: &mut BitReader<'_>,
    profile: Vp9Profile,
    color: &mut Vp9ColorConfig,
) -> Result<(), String> {
    color.bit_depth = match profile {
        Vp9Profile::Profile2 | Vp9Profile::Profile3 => {
            if r.read_bit()? {
                12
            } else {
                10
            }
        }
        Vp9Profile::Profile0 | Vp9Profile::Profile1 => 8,
    };

    color.color_space = match r.read_bits(3)? {
        0 => Vp9ColorSpace::Unknown,
        1 => Vp9ColorSpace::Bt601,
        2 => Vp9ColorSpace::Bt709,
        3 => Vp9ColorSpace::Smpte170,
        4 => Vp9ColorSpace::Smpte240,
        5 => Vp9ColorSpace::Bt2020,
        6 => Vp9ColorSpace::Reserved,
        7 => Vp9ColorSpace::Rgb,
        _ => unreachable!(),
    };

    if color.color_space != Vp9ColorSpace::Rgb {
        color.color_range = r.read_bit()?;
        if matches!(profile, Vp9Profile::Profile1 | Vp9Profile::Profile3) {
            color.subsampling_x = r.read_bit()?;
            color.subsampling_y = r.read_bit()?;
            if r.read_bit()? {
                return Err("invalid VP9 color_config reserved_zero bit".into());
            }
        } else {
            color.subsampling_x = true;
            color.subsampling_y = true;
        }
    } else {
        color.color_range = true;
        if matches!(profile, Vp9Profile::Profile1 | Vp9Profile::Profile3) {
            color.subsampling_x = false;
            color.subsampling_y = false;
            if r.read_bit()? {
                return Err("invalid VP9 RGB color_config reserved_zero bit".into());
            }
        } else {
            return Err("VP9 RGB color space requires profile 1 or 3".into());
        }
    }

    Ok(())
}

fn read_frame_size(r: &mut BitReader<'_>) -> Result<(u32, u32), String> {
    let width = r.read_bits(16)? + 1;
    let height = r.read_bits(16)? + 1;
    Ok((width, height))
}

fn read_render_size(r: &mut BitReader<'_>, width: u32, height: u32) -> Result<(u32, u32), String> {
    if r.read_bit()? { Ok((r.read_bits(16)? + 1, r.read_bits(16)? + 1)) } else { Ok((width, height)) }
}

fn read_interpolation_filter(r: &mut BitReader<'_>) -> Result<Vp9InterpolationFilter, String> {
    const LITERAL_TO_TYPE: [Vp9InterpolationFilter; 4] = [
        Vp9InterpolationFilter::EightTapSmooth,
        Vp9InterpolationFilter::EightTap,
        Vp9InterpolationFilter::EightTapSharp,
        Vp9InterpolationFilter::Bilinear,
    ];
    if r.read_bit()? {
        Ok(Vp9InterpolationFilter::Switchable)
    } else {
        Ok(LITERAL_TO_TYPE[r.read_bits(2)? as usize])
    }
}

fn parse_loop_filter(
    r: &mut BitReader<'_>,
    ref_deltas: &mut [i8; MAX_REF_FRAMES],
    mode_deltas: &mut [i8; LOOP_FILTER_ADJUSTMENTS],
) -> Result<Vp9LoopFilter, String> {
    let level = r.read_bits(6)? as u8;
    let sharpness = r.read_bits(3)? as u8;
    let delta_enabled = r.read_bit()?;
    let mut delta_update = false;
    let mut update_ref_delta_mask = 0u8;
    let mut update_mode_delta_mask = 0u8;

    if delta_enabled {
        delta_update = r.read_bit()?;
        if delta_update {
            for (i, delta) in ref_deltas.iter_mut().enumerate() {
                if r.read_bit()? {
                    update_ref_delta_mask |= 1u8 << i;
                    *delta = r.read_signed(6)? as i8;
                }
            }
            for (i, delta) in mode_deltas.iter_mut().enumerate() {
                if r.read_bit()? {
                    update_mode_delta_mask |= 1u8 << i;
                    *delta = r.read_signed(6)? as i8;
                }
            }
        }
    }

    Ok(Vp9LoopFilter {
        delta_enabled,
        delta_update,
        level,
        sharpness,
        update_ref_delta_mask,
        ref_deltas: *ref_deltas,
        update_mode_delta_mask,
        mode_deltas: *mode_deltas,
    })
}

fn read_delta_q(r: &mut BitReader<'_>) -> Result<i8, String> {
    if r.read_bit()? { Ok(r.read_signed(4)? as i8) } else { Ok(0) }
}

fn read_prob(r: &mut BitReader<'_>) -> Result<u8, String> {
    if r.read_bit()? { Ok(r.read_bits(8)? as u8) } else { Ok(255) }
}

fn parse_segmentation(r: &mut BitReader<'_>, seg: &mut Vp9Segmentation) -> Result<bool, String> {
    const FEATURE_BITS: [usize; SEG_LVL_MAX] = [8, 6, 2, 0];
    const FEATURE_SIGNED: [bool; SEG_LVL_MAX] = [true, true, false, false];

    seg.update_map = false;
    seg.temporal_update = false;
    seg.update_data = false;

    let enabled = r.read_bit()?;
    if !enabled {
        return Ok(false);
    }

    seg.update_map = r.read_bit()?;
    if seg.update_map {
        for prob in &mut seg.tree_probs {
            *prob = read_prob(r)?;
        }
        seg.temporal_update = r.read_bit()?;
        for prob in &mut seg.pred_probs {
            *prob = if seg.temporal_update { read_prob(r)? } else { 255 };
        }
    }

    seg.update_data = r.read_bit()?;
    if seg.update_data {
        seg.abs_or_delta_update = r.read_bit()?;
        seg.feature_enabled_mask = [0; MAX_SEGMENTS];
        seg.feature_data = [[0; SEG_LVL_MAX]; MAX_SEGMENTS];

        for i in 0..MAX_SEGMENTS {
            for j in 0..SEG_LVL_MAX {
                if r.read_bit()? {
                    seg.feature_enabled_mask[i] |= 1u8 << j;
                    let mut val = r.read_bits(FEATURE_BITS[j])? as i16;
                    if FEATURE_SIGNED[j] && r.read_bit()? {
                        val = -val;
                    }
                    seg.feature_data[i][j] = val;
                }
            }
        }
    }

    Ok(true)
}

fn parse_tile_info(r: &mut BitReader<'_>, width: u32) -> Result<(u8, u8), String> {
    let mi_cols = (width + 7) >> 3;
    let sb64_cols = (mi_cols + 7) >> 3;

    let mut min_log2 = 0u8;
    while (MAX_TILE_WIDTH_B64 << min_log2) < sb64_cols {
        min_log2 += 1;
    }

    let mut max_log2 = 1u8;
    while (sb64_cols >> max_log2) >= MIN_TILE_WIDTH_B64 {
        max_log2 += 1;
    }
    max_log2 -= 1;

    let mut tile_cols_log2 = min_log2;
    while tile_cols_log2 < max_log2 {
        if r.read_bit()? {
            tile_cols_log2 += 1;
        } else {
            break;
        }
    }

    let mut tile_rows_log2 = r.read_bits(1)? as u8;
    if tile_rows_log2 != 0 {
        tile_rows_log2 += r.read_bits(1)? as u8;
    }

    Ok((tile_cols_log2, tile_rows_log2))
}

struct BitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, bit_pos: 0 }
    }

    fn read_bit(&mut self) -> Result<bool, String> {
        let byte_idx = self.bit_pos >> 3;
        if byte_idx >= self.data.len() {
            return Err("unexpected EOF while reading VP9 uncompressed header".into());
        }
        let shift = 7 - (self.bit_pos & 7);
        let bit = (self.data[byte_idx] >> shift) & 1 != 0;
        self.bit_pos += 1;
        Ok(bit)
    }

    fn read_bits(&mut self, n: usize) -> Result<u32, String> {
        debug_assert!(n <= 32);
        if n == 0 {
            return Ok(0);
        }
        let total_bits = self.data.len().saturating_mul(8);
        if self.bit_pos.saturating_add(n) > total_bits {
            return Err("unexpected EOF while reading VP9 uncompressed header".into());
        }
        let mut out = 0u32;
        let mut remaining = n;
        while remaining > 0 {
            let byte_idx = self.bit_pos >> 3;
            let bit_in_byte = self.bit_pos & 7;
            let avail = 8 - bit_in_byte;
            let take = remaining.min(avail);
            let shift = avail - take;
            let mask = ((1u16 << take) - 1) as u8;
            let chunk = (self.data[byte_idx] >> shift) & mask;
            out = (out << take) | u32::from(chunk);
            self.bit_pos += take;
            remaining -= take;
        }
        Ok(out)
    }

    /// Sign-magnitude integer (`f(magnitude_bits)` followed by 1 sign bit).
    fn read_signed(&mut self, magnitude_bits: usize) -> Result<i16, String> {
        let mag = self.read_bits(magnitude_bits)? as i16;
        if self.read_bit()? { Ok(-mag) } else { Ok(mag) }
    }

    fn bytes_consumed(&self) -> u32 {
        self.bit_pos.div_ceil(8) as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// MSB-first bit writer for constructing synthetic VP9 frames in unit tests.
    struct BitWriter {
        bytes: Vec<u8>,
        bit_pos: usize,
    }

    impl BitWriter {
        fn new() -> Self {
            Self { bytes: Vec::new(), bit_pos: 0 }
        }

        fn put_bit(&mut self, bit: bool) {
            if self.bit_pos.is_multiple_of(8) {
                self.bytes.push(0);
            }
            if bit {
                let shift = 7 - (self.bit_pos & 7);
                *self.bytes.last_mut().unwrap() |= 1u8 << shift;
            }
            self.bit_pos += 1;
        }

        fn put_bits(&mut self, value: u32, n: usize) {
            for i in (0..n).rev() {
                self.put_bit(((value >> i) & 1) != 0);
            }
        }

        fn put_signed(&mut self, value: i16, magnitude_bits: usize) {
            let neg = value < 0;
            let mag = value.unsigned_abs();
            self.put_bits(u32::from(mag), magnitude_bits);
            self.put_bit(neg);
        }

        fn finish_with_payload(mut self, compressed_header: &[u8], tile_data: &[u8]) -> Vec<u8> {
            self.put_bits(compressed_header.len() as u32, 16);
            self.bytes.extend_from_slice(compressed_header);
            self.bytes.extend_from_slice(tile_data);
            self.bytes
        }
    }

    fn write_profile(w: &mut BitWriter, profile: u32) {
        w.put_bits(FRAME_MARKER, 2);
        w.put_bits(profile & 1, 1);
        w.put_bits((profile >> 1) & 1, 1);
        if profile == 3 {
            w.put_bit(false);
        }
    }

    fn make_keyframe(profile: u32, w_px: u32, h_px: u32, show: bool, err_res: bool, ctx_idx: u32) -> Vec<u8> {
        let mut w = BitWriter::new();
        write_profile(&mut w, profile);
        w.put_bit(false); // show_existing_frame
        w.put_bit(false); // keyframe
        w.put_bit(show);
        w.put_bit(err_res);
        w.put_bits(SYNC_CODE, 24);
        if profile >= 2 {
            w.put_bit(false); // 10-bit
        }
        w.put_bits(2, 3); // BT.709
        w.put_bit(false); // studio range
        if profile == 1 || profile == 3 {
            w.put_bit(true); // subsampling_x
            w.put_bit(false); // subsampling_y -> 4:2:2
            w.put_bit(false); // reserved_zero
        }
        w.put_bits(w_px - 1, 16);
        w.put_bits(h_px - 1, 16);
        w.put_bit(false); // render_and_frame_size_different
        if !err_res {
            w.put_bit(true); // refresh_frame_context
            w.put_bit(true); // frame_parallel_decoding_mode
        }
        w.put_bits(ctx_idx, 2);
        // Loop filter: level=12, sharpness=1, delta_enabled=1, delta_update=1
        w.put_bits(12, 6);
        w.put_bits(1, 3);
        w.put_bit(true); // delta_enabled
        w.put_bit(true); // delta_update
        // ref_deltas: update slots 0, 2, 3 (mask = 0b1101)
        w.put_bit(true);
        w.put_signed(2, 6);
        w.put_bit(false);
        w.put_bit(true);
        w.put_signed(-3, 6);
        w.put_bit(true);
        w.put_signed(-4, 6);
        // mode_deltas: update slot 1 only (mask = 0b10)
        w.put_bit(false);
        w.put_bit(true);
        w.put_signed(5, 6);
        // Quant: base=64, y_dc=-2, uv_dc=0, uv_ac=+3
        w.put_bits(64, 8);
        w.put_bit(true);
        w.put_signed(-2, 4);
        w.put_bit(false);
        w.put_bit(true);
        w.put_signed(3, 4);
        // Segmentation disabled
        w.put_bit(false);
        // Tile info (for width <= 512: max_log2=0 -> 0 col bits; rows: 0)
        w.put_bit(false);
        w.finish_with_payload(&[0xAA; 4], &[0xBB; 8])
    }

    #[test]
    fn superframe_splitting_handles_regular_false_positive_and_multi_frame() {
        // Regular frame (last byte not 0b110xxxxx).
        let single = [0x82u8, 0x49, 0x83, 0x42, 0x10];
        assert_eq!(split_superframe(&single).unwrap(), vec![&single[..]]);

        // False-positive trailing byte matching 0xC0..0xDF without matching first marker.
        let false_pos = [0x82u8, 0x00, 0x01, 0x02, 0xC1];
        assert_eq!(split_superframe(&false_pos).unwrap(), vec![&false_pos[..]]);

        // Valid 2-frame superframe with 2-byte little-endian sizes (bytes_per_size=2 -> 0xC9).
        let f0 = [1u8; 300];
        let f1 = [2u8; 17];
        let mut pkt = Vec::new();
        pkt.extend_from_slice(&f0);
        pkt.extend_from_slice(&f1);
        let marker = 0xC0 | (1 << 3) | 1; // 2 bytes/size, 2 frames
        pkt.push(marker);
        pkt.extend_from_slice(&(f0.len() as u16).to_le_bytes());
        pkt.extend_from_slice(&(f1.len() as u16).to_le_bytes());
        pkt.push(marker);
        let parts = split_superframe(&pkt).unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0], &f0[..]);
        assert_eq!(parts[1], &f1[..]);

        // Reject empty packet and zero-length / oversized superframe entries.
        assert!(split_superframe(&[]).is_err());
        let bad_zero = [0xC0u8, 0x00, 0xC0];
        assert!(split_superframe(&bad_zero).is_err());
        let bad_big = [0xAA, 0xC0, 0x05, 0xC0];
        assert!(split_superframe(&bad_big).is_err());
    }

    #[test]
    fn segmentation_high_magnitudes_and_skip_do_not_panic_or_corrupt() {
        // Directly tests the cros-codecs 0.0.6 parser.rs:969 bugs:
        // AltQ=+/-200 (bit 7 set), AltL=+/-50 (bit 5 set), RefFrame=2/3 (bit 1 set), LvlSkip (0 bits).
        let mut w = BitWriter::new();
        write_profile(&mut w, 0);
        w.put_bit(false); // show_existing_frame
        w.put_bit(false); // keyframe
        w.put_bit(true); // show_frame
        w.put_bit(false); // error_resilient_mode
        w.put_bits(SYNC_CODE, 24);
        w.put_bits(1, 3); // BT.601
        w.put_bit(true); // full range
        w.put_bits(319, 16);
        w.put_bits(239, 16);
        w.put_bit(false); // render size same
        w.put_bit(true);
        w.put_bit(false);
        w.put_bits(3, 2); // coded frame_context_idx=3 -> must be forced to 0 on keyframe
        // Loop filter: level=0, sharpness=0, delta_enabled=0
        w.put_bits(0, 6);
        w.put_bits(0, 3);
        w.put_bit(false);
        // Quant: lossless
        w.put_bits(0, 8);
        w.put_bit(false);
        w.put_bit(false);
        w.put_bit(false);
        // Segmentation enabled!
        w.put_bit(true); // enabled
        w.put_bit(true); // update_map
        for i in 0..7u32 {
            if i == 0 {
                w.put_bit(true);
                w.put_bits(128, 8);
            } else {
                w.put_bit(false); // defaults to 255
            }
        }
        w.put_bit(true); // temporal_update
        w.put_bit(true);
        w.put_bits(42, 8);
        w.put_bit(false); // 255
        w.put_bit(false); // 255
        w.put_bit(true); // update_data
        w.put_bit(true); // abs_or_delta_update = abs
        // Segment 0: AltQ=+200, AltL=+50, RefFrame=2 (GOLDEN), LvlSkip=1
        w.put_bit(true);
        w.put_signed(200, 8);
        w.put_bit(true);
        w.put_signed(50, 6);
        w.put_bit(true);
        w.put_bits(2, 2);
        w.put_bit(true); // LvlSkip (0 bits)
        // Segment 1: AltQ=-200, AltL=-50, RefFrame=3 (ALTREF), LvlSkip=0
        w.put_bit(true);
        w.put_signed(-200, 8);
        w.put_bit(true);
        w.put_signed(-50, 6);
        w.put_bit(true);
        w.put_bits(3, 2);
        w.put_bit(false);
        // Segments 2..8: disabled
        for _ in 2..8 {
            for _ in 0..4 {
                w.put_bit(false);
            }
        }
        // Tile rows = 0
        w.put_bit(false);
        let frame = w.finish_with_payload(&[0x11; 6], &[0x22; 10]);

        let mut parser = Vp9Parser::new();
        let Vp9Frame::Coded(hdr) = parser.parse_frame(&frame).unwrap() else {
            panic!("expected coded keyframe");
        };
        assert_eq!(hdr.frame_context_idx, 0);
        assert!(hdr.lossless);
        assert!(hdr.segmentation_enabled);
        assert!(hdr.segmentation.update_map);
        assert!(hdr.segmentation.temporal_update);
        assert!(hdr.segmentation.update_data);
        assert!(hdr.segmentation.abs_or_delta_update);
        assert_eq!(hdr.segmentation.tree_probs, [128, 255, 255, 255, 255, 255, 255]);
        assert_eq!(hdr.segmentation.pred_probs, [42, 255, 255]);
        assert_eq!(hdr.segmentation.feature_enabled_mask[0], 0b1111);
        assert_eq!(hdr.segmentation.feature_data[0], [200, 50, 2, 0]);
        assert_eq!(hdr.segmentation.feature_enabled_mask[1], 0b0111);
        assert_eq!(hdr.segmentation.feature_data[1], [-200, -50, 3, 0]);
        assert_eq!(hdr.compressed_header_size, 6);
        assert_eq!(hdr.tiles_offset, hdr.uncompressed_header_size + 6);
        assert_eq!(frame.len() - hdr.tiles_offset as usize, 10);
    }

    #[test]
    fn use_prev_frame_mvs_stale_lf_seg_flags_sign_bias_and_spatial_scaling() {
        let mut parser = Vp9Parser::new();

        // Frame 0: keyframe 320x240, show=true, ctx_idx coded as 2 -> forced 0.
        let kf = make_keyframe(0, 320, 240, true, false, 2);
        let Vp9Frame::Coded(h0) = parser.parse_frame(&kf).unwrap() else {
            panic!("expected keyframe");
        };
        assert!(!h0.use_prev_frame_mvs);
        assert_eq!(h0.frame_context_idx, 0);
        assert_eq!(h0.loop_filter.update_ref_delta_mask, 0b1101);
        assert_eq!(h0.loop_filter.ref_deltas, [2, 0, -3, -4]);
        assert_eq!(h0.loop_filter.update_mode_delta_mask, 0b10);
        assert_eq!(h0.loop_filter.mode_deltas, [0, 5]);
        assert_eq!(h0.delta_q_y_dc, -2);
        assert_eq!(h0.delta_q_uv_dc, 0);
        assert_eq!(h0.delta_q_uv_ac, 3);

        // Frame 1: invisible inter 320x240 (prev shown & same size -> UsePrevFrameMvs=true).
        // Loop filter delta_enabled=1, delta_update=0 -> masks MUST be 0 while deltas persist!
        // Sign bias: LAST=0, GOLDEN=1, ALTREF=1 -> mask = 0b1100.
        let mut w = BitWriter::new();
        write_profile(&mut w, 0);
        w.put_bit(false); // show_existing
        w.put_bit(true); // non-key
        w.put_bit(false); // show_frame = false (invisible)
        w.put_bit(false); // error_resilient = false
        w.put_bit(false); // intra_only = false
        w.put_bits(0, 2); // reset_frame_context
        w.put_bits(0b0000_0100, 8); // refresh slot 2
        // refs: LAST=0 (bias=0), GOLDEN=1 (bias=1), ALTREF=2 (bias=1)
        w.put_bits(0, 3);
        w.put_bit(false);
        w.put_bits(1, 3);
        w.put_bit(true);
        w.put_bits(2, 3);
        w.put_bit(true);
        w.put_bit(true); // found_ref[0] -> inherit 320x240
        w.put_bit(false); // render size same
        w.put_bit(true); // allow_high_precision_mv
        w.put_bit(false); // not switchable
        w.put_bits(0, 2); // literal 0 -> EightTapSmooth
        w.put_bit(true); // refresh_frame_context
        w.put_bit(false); // frame_parallel
        w.put_bits(1, 2); // frame_context_idx = 1
        // Loop filter: delta_enabled=1, delta_update=0
        w.put_bits(15, 6);
        w.put_bits(2, 3);
        w.put_bit(true);
        w.put_bit(false);
        // Quant
        w.put_bits(80, 8);
        w.put_bit(false);
        w.put_bit(false);
        w.put_bit(false);
        // Seg disabled
        w.put_bit(false);
        // Tile rows = 0
        w.put_bit(false);
        let f1 = w.finish_with_payload(&[0; 2], &[0; 4]);
        let Vp9Frame::Coded(h1) = parser.parse_frame(&f1).unwrap() else {
            panic!("expected inter frame");
        };
        assert!(h1.use_prev_frame_mvs);
        assert!(!h1.show_frame);
        assert_eq!(h1.frame_context_idx, 1);
        assert_eq!(h1.ref_frame_idx, [0, 1, 2]);
        assert_eq!(h1.ref_frame_sign_bias_mask, 0b1100);
        assert_eq!(h1.interpolation_filter, Vp9InterpolationFilter::EightTapSmooth);
        assert!(h1.loop_filter.delta_enabled);
        assert!(!h1.loop_filter.delta_update);
        assert_eq!(h1.loop_filter.update_ref_delta_mask, 0);
        assert_eq!(h1.loop_filter.update_mode_delta_mask, 0);
        assert_eq!(h1.loop_filter.ref_deltas, [2, 0, -3, -4]);
        assert_eq!(h1.loop_filter.mode_deltas, [0, 5]);

        // Frame 2: inter 320x240, show=true -> prev (Frame 1) was invisible -> UsePrevFrameMvs=false!
        // Also tests mid-GOP downscale to 160x120 and ShowExisting preserving prev_decoded.
        let mut w2 = BitWriter::new();
        write_profile(&mut w2, 0);
        w2.put_bit(false); // show_existing
        w2.put_bit(true); // non-key
        w2.put_bit(true); // show_frame = true
        w2.put_bit(false); // error_resilient
        w2.put_bits(0, 2); // reset_frame_context
        w2.put_bits(0b0000_0001, 8); // refresh slot 0
        for r_idx in 0..3u32 {
            w2.put_bits(r_idx, 3);
            w2.put_bit(false);
        }
        // found_ref all false -> explicit new size 160x120 (mid-GOP downscale!)
        w2.put_bit(false);
        w2.put_bit(false);
        w2.put_bit(false);
        w2.put_bits(159, 16);
        w2.put_bits(119, 16);
        w2.put_bit(false); // render size same
        w2.put_bit(false); // high prec mv
        w2.put_bit(true); // switchable interp
        w2.put_bit(true);
        w2.put_bit(true);
        w2.put_bits(0, 2);
        // Loop filter: delta_enabled=0 -> delta_update MUST be false
        w2.put_bits(5, 6);
        w2.put_bits(0, 3);
        w2.put_bit(false);
        w2.put_bits(50, 8);
        w2.put_bit(false);
        w2.put_bit(false);
        w2.put_bit(false);
        w2.put_bit(false);
        w2.put_bit(false);
        let f2 = w2.finish_with_payload(&[0; 2], &[0; 4]);
        let Vp9Frame::Coded(h2) = parser.parse_frame(&f2).unwrap() else {
            panic!("expected inter frame");
        };
        assert!(!h2.use_prev_frame_mvs);
        assert_eq!((h2.width, h2.height), (160, 120));
        assert_eq!(h2.interpolation_filter, Vp9InterpolationFilter::Switchable);
        assert!(!h2.loop_filter.delta_enabled && !h2.loop_filter.delta_update);
        assert_eq!(parser.ref_dims()[0], Some((160, 120)));
        assert_eq!(parser.ref_dims()[1], Some((320, 240)));

        // Frame 3: show_existing_frame(slot 2) -> must NOT overwrite prev_decoded (160x120, show=true).
        let mut w3 = BitWriter::new();
        write_profile(&mut w3, 0);
        w3.put_bit(true); // show_existing
        w3.put_bits(2, 3);
        let f3 = w3.bytes;
        assert_eq!(parser.parse_frame(&f3).unwrap(), Vp9Frame::ShowExisting { frame_to_show_map_idx: 2 });

        // Frame 4: inter inheriting slot 0's 160x120 -> prev_decoded was Frame 2 (160x120, show=true) -> UsePrevFrameMvs=true!
        let mut w4 = BitWriter::new();
        write_profile(&mut w4, 0);
        w4.put_bit(false);
        w4.put_bit(true);
        w4.put_bit(true);
        w4.put_bit(false);
        w4.put_bits(0, 2);
        w4.put_bits(0, 8); // refresh_frame_flags = 0 (non-ref frame)
        for _ in 0..3 {
            w4.put_bits(0, 3);
            w4.put_bit(false);
        }
        w4.put_bit(true); // inherit slot 0 (160x120)
        w4.put_bit(false);
        w4.put_bit(false);
        w4.put_bit(false);
        w4.put_bits(1, 2); // literal 1 -> EightTap
        w4.put_bit(true);
        w4.put_bit(true);
        w4.put_bits(0, 2);
        w4.put_bits(5, 6);
        w4.put_bits(0, 3);
        w4.put_bit(false);
        w4.put_bits(50, 8);
        w4.put_bit(false);
        w4.put_bit(false);
        w4.put_bit(false);
        w4.put_bit(false);
        w4.put_bit(false);
        let f4 = w4.finish_with_payload(&[0; 2], &[0; 4]);
        let Vp9Frame::Coded(h4) = parser.parse_frame(&f4).unwrap() else {
            panic!("expected inter frame");
        };
        assert!(h4.use_prev_frame_mvs);
        assert_eq!((h4.width, h4.height), (160, 120));
        assert_eq!(h4.refresh_frame_flags, 0);
        assert_eq!(h4.interpolation_filter, Vp9InterpolationFilter::EightTap);
    }

    #[test]
    fn profiles_subsampling_440_rejection_and_malformed_transactionality() {
        // Profile 2 (10-bit 4:2:0) parses cleanly.
        let mut parser = Vp9Parser::new();
        let kf_p2 = make_keyframe(2, 320, 240, true, true, 3);
        let Vp9Frame::Coded(h) = parser.parse_frame(&kf_p2).unwrap() else {
            panic!("expected profile 2 keyframe");
        };
        assert_eq!(h.profile, Vp9Profile::Profile2);
        assert_eq!(h.color_config.bit_depth, 10);
        assert_eq!(h.color_config.chroma_subsampling().unwrap(), Vp9ChromaSubsampling::Yuv420);
        assert_eq!(h.frame_context_idx, 0);
        assert!(!h.refresh_frame_context);
        assert!(h.frame_parallel_decoding_mode);

        // Profile 1 with 4:4:0 (subsampling_x=false, subsampling_y=true) is rejected cleanly.
        let mut w = BitWriter::new();
        write_profile(&mut w, 1);
        w.put_bit(false);
        w.put_bit(false);
        w.put_bit(true);
        w.put_bit(false);
        w.put_bits(SYNC_CODE, 24);
        w.put_bits(2, 3); // BT.709
        w.put_bit(false);
        w.put_bit(false); // subsampling_x = 0
        w.put_bit(true); // subsampling_y = 1 -> 4:4:0!
        w.put_bit(false); // reserved_zero
        w.put_bits(63, 16);
        w.put_bits(63, 16);
        w.put_bit(false);
        let bad_440 = w.finish_with_payload(&[0; 2], &[0; 2]);
        let before_dims = *parser.ref_dims();
        assert!(parser.parse_frame(&bad_440).is_err());
        // Transactional: failed parse did not touch parser state.
        assert_eq!(*parser.ref_dims(), before_dims);

        // Truncated & corrupt inputs never panic.
        assert!(parser.parse_frame(&[]).is_err());
        assert!(parser.parse_frame(&[0x00]).is_err());
        assert!(parser.parse_frame(&kf_p2[..6]).is_err());
    }

    #[test]
    fn parses_cros_codecs_real_vp9_vectors_if_present() {
        let Some(home) = std::env::var_os("HOME") else {
            return;
        };
        let cache = std::path::PathBuf::from(home).join(".cargo/registry/src");
        let Ok(registries) = std::fs::read_dir(cache) else {
            return;
        };
        let mut data_dir = None;
        for reg in registries.flatten() {
            let candidate = reg.path().join("cros-codecs-0.0.6/src/codec/vp9/test_data");
            if candidate.is_dir() {
                data_dir = Some(candidate);
                break;
            }
        }
        let Some(dir) = data_dir else {
            return;
        };

        // 1. Raw superframe vector.
        let sf = std::fs::read(dir.join("vp9-superframe.bin")).unwrap();
        let parts = split_superframe(&sf).unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].len(), 1333);
        assert_eq!(parts[1].len(), 214);

        // 2. IVF helper to verify every frame of all 4 real VP9 IVF streams.
        fn parse_ivf_packets(ivf: &[u8]) -> Vec<&[u8]> {
            assert_eq!(&ivf[0..4], b"DKIF");
            let mut pos = 32usize;
            let mut pkts = Vec::new();
            while pos + 12 <= ivf.len() {
                let sz = u32::from_le_bytes(ivf[pos..pos + 4].try_into().unwrap()) as usize;
                pos += 12;
                assert!(pos + sz <= ivf.len());
                pkts.push(&ivf[pos..pos + sz]);
                pos += sz;
            }
            pkts
        }

        // Exact cross-check against cros-codecs test_parse_test25fps ground truth.
        let t25 = std::fs::read(dir.join("test-25fps.vp9")).unwrap();
        let mut parser = Vp9Parser::new();
        let pkts = parse_ivf_packets(&t25);
        assert!(!pkts.is_empty());

        let p0 = split_superframe(pkts[0]).unwrap();
        assert_eq!(p0.len(), 1);
        let Vp9Frame::Coded(f0) = parser.parse_frame(p0[0]).unwrap() else {
            panic!("frame 0 must be coded");
        };
        assert_eq!((f0.width, f0.height), (320, 240));
        assert_eq!(f0.frame_type, Vp9FrameType::Key);
        assert_eq!(f0.refresh_frame_flags, 0xFF);
        assert_eq!(f0.base_q_idx, 65);
        assert_eq!(f0.uncompressed_header_size, 18);
        assert_eq!(f0.compressed_header_size, 120);
        assert_eq!(f0.tiles_offset, 138);
        assert_eq!(f0.loop_filter.level, 9);
        assert_eq!(f0.loop_filter.update_ref_delta_mask, 0b1101);
        assert_eq!(f0.loop_filter.ref_deltas, [1, 0, -1, -1]);
        assert!(!f0.use_prev_frame_mvs);

        let p1 = split_superframe(pkts[1]).unwrap();
        assert_eq!(p1.len(), 2);
        let Vp9Frame::Coded(f1a) = parser.parse_frame(p1[0]).unwrap() else {
            panic!("frame 1a must be coded");
        };
        assert!(!f1a.show_frame);
        assert!(f1a.use_prev_frame_mvs);
        assert_eq!(f1a.refresh_frame_flags, 4);
        assert_eq!(f1a.uncompressed_header_size, 11);
        assert_eq!(f1a.compressed_header_size, 48);
        assert_eq!(f1a.loop_filter.update_ref_delta_mask, 0); // NOT stale 0b1101!

        let Vp9Frame::Coded(f1b) = parser.parse_frame(p1[1]).unwrap() else {
            panic!("frame 1b must be coded");
        };
        assert!(f1b.show_frame);
        assert!(!f1b.use_prev_frame_mvs); // f1a was invisible!
        assert_eq!(f1b.ref_frame_sign_bias_mask, 0b1000); // ALTREF sign bias = 1
        assert_eq!(f1b.uncompressed_header_size, 10);
        assert_eq!(f1b.compressed_header_size, 9);

        // Parse every remaining packet across test-25fps, show-existing-frame{,2}, and resolution_change_500frames!
        for pkt in &pkts[2..] {
            for sub in split_superframe(pkt).unwrap() {
                parser.parse_frame(sub).unwrap();
            }
        }
        for name in [
            "vp90-2-10-show-existing-frame.vp9.ivf",
            "vp90-2-10-show-existing-frame2.vp9.ivf",
            "resolution_change_500frames-vp9.ivf",
        ] {
            let bytes = std::fs::read(dir.join(name)).unwrap();
            let mut p = Vp9Parser::new();
            let mut saw_coded = 0usize;
            let mut saw_existing = 0usize;
            for pkt in parse_ivf_packets(&bytes) {
                for sub in split_superframe(pkt).unwrap() {
                    match p.parse_frame(sub).unwrap() {
                        Vp9Frame::Coded(_) => saw_coded += 1,
                        Vp9Frame::ShowExisting { frame_to_show_map_idx } => {
                            assert!(frame_to_show_map_idx < 8);
                            saw_existing += 1;
                        }
                    }
                }
            }
            assert!(saw_coded > 0, "{name} decoded 0 coded frames");
            if name.contains("show-existing") {
                assert!(saw_existing > 0, "{name} expected ShowExisting frames");
            }
        }
    }
}
