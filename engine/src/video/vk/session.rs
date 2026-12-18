//! Vulkan Video decode session, DPB / auxiliary output surface management,
//! bitstream upload staging, and Sync2 / QFOT barrier state machine.
//!
//! Covers all four Vulkan Video decode codecs (H.264, H.265, AV1, VP9) across
//! COINCIDE (NVIDIA / Intel ANV), DISTINCT (AMD RADV), separate-image, and
//! layered-2D-array DPB topologies.

use std::ffi::{CStr, c_char, c_void};
use std::ptr::{null, null_mut};
use std::sync::Arc;

use crate::video::vk_sys as vk;

use super::device::VkContext;

/// Default initial bitstream staging buffer size (256 KiB; grows on demand, freed on idle).
const INITIAL_BITSTREAM_BYTES: u64 = 256 * 1024;
/// Allocation granularity for bitstream staging buffer growth and shrinking (64 KiB).
const BITSTREAM_ALLOC_GRANULARITY: u64 = 64 * 1024;
/// Number of consecutive low-utilization frames before shrinking an oversized bitstream buffer.
const BITSTREAM_SHRINK_FRAMES: u32 = 120;
const FENCE_TIMEOUT_NS: u64 = 5_000_000_000;

/// Round `v` up to a multiple of `align` (treats `align <= 1` as 1).
#[inline]
pub const fn align_up(v: u32, align: u32) -> u32 {
    if align <= 1 { v } else { v.div_ceil(align) * align }
}

/// Round `v` up to a multiple of `align` (treats `align <= 1` as 1).
#[inline]
pub const fn align_up_u64(v: u64, align: u64) -> u64 {
    if align <= 1 { v } else { v.div_ceil(align) * align }
}

/// Compute target bitstream staging capacity for `needed` bytes: `1.25x` headroom,
/// floored at `INITIAL_BITSTREAM_BYTES` (256 KiB) and aligned up to
/// `max(BITSTREAM_ALLOC_GRANULARITY, size_align)`.
pub const fn next_bitstream_capacity(needed: u64, size_align: u64) -> u64 {
    let with_headroom = needed.saturating_add(needed / 4);
    let floor = if with_headroom < INITIAL_BITSTREAM_BYTES { INITIAL_BITSTREAM_BYTES } else { with_headroom };
    let align =
        if size_align > BITSTREAM_ALLOC_GRANULARITY { size_align } else { BITSTREAM_ALLOC_GRANULARITY };
    align_up_u64(floor, align)
}

/// Pure-CPU hysteresis tracker that shrinks an oversized bitstream staging buffer
/// after `BITSTREAM_SHRINK_FRAMES` consecutive frames using `<= 25%` of current capacity.
#[derive(Clone, Copy, Debug, Default)]
pub struct BitstreamShrinkTracker {
    low_frames: u32,
    recent_peak: u64,
}

impl BitstreamShrinkTracker {
    /// Reset low-usage tracking after a buffer growth, shrink, or idle trim.
    pub fn reset(&mut self) {
        self.low_frames = 0;
        self.recent_peak = 0;
    }

    /// Observe one frame's aligned bitstream size against `cur_cap`.
    ///
    /// Returns `Some(new_cap)` once `cur_cap` has exceeded `4 * aligned_range` for
    /// `BITSTREAM_SHRINK_FRAMES` consecutive frames and shrinking reduces allocation size.
    pub fn observe(&mut self, aligned_range: u64, cur_cap: u64, size_align: u64) -> Option<u64> {
        if cur_cap <= INITIAL_BITSTREAM_BYTES || aligned_range.saturating_mul(4) > cur_cap {
            self.reset();
            return None;
        }
        self.low_frames = self.low_frames.saturating_add(1);
        self.recent_peak = self.recent_peak.max(aligned_range);
        if self.low_frames >= BITSTREAM_SHRINK_FRAMES {
            let target = next_bitstream_capacity(self.recent_peak, size_align);
            self.reset();
            if target < cur_cap {
                return Some(target);
            }
        }
        None
    }
}

/// Pure-CPU resize decision for the bitstream `VkBuffer` based strictly on its logical
/// `VkBufferCreateInfo::size` (`cur_buf_size`, never the driver-padded `VkDeviceMemory` size).
///
/// Returns `Some((new_buf_size, true))` when initial allocation or growth is required
/// (`cur_buf_size < aligned_range`), `Some((new_buf_size, false))` for best-effort shrink,
/// or `None` when the existing buffer should be reused unchanged.
pub fn plan_bitstream_resize(
    cur_buf_size: Option<u64>,
    aligned_range: u64,
    size_align: u64,
    shrink: &mut BitstreamShrinkTracker,
) -> Option<(u64, bool)> {
    match cur_buf_size {
        None => {
            shrink.reset();
            Some((next_bitstream_capacity(aligned_range, size_align), true))
        }
        Some(buf_size) if buf_size < aligned_range => {
            shrink.reset();
            Some((next_bitstream_capacity(aligned_range, size_align), true))
        }
        Some(buf_size) => shrink.observe(aligned_range, buf_size, size_align).map(|cap| (cap, false)),
    }
}

/// Resolved memory requirement for one `VkVideoSessionKHR` memory bind index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionMemReq {
    /// `VkVideoSessionMemoryRequirementsKHR::memoryBindIndex`.
    pub bind_index: u32,
    /// Resolved Vulkan memory type index.
    pub memory_type_index: u32,
    /// Required byte size (`>= 1`).
    pub size: u64,
    /// Required byte alignment (`>= 1`).
    pub alignment: u64,
}

/// One coalesced `VkDeviceMemory` slab covering all session bind indices sharing a memory type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionMemSlabPlan {
    /// Vulkan memory type index for this slab.
    pub memory_type_index: u32,
    /// Total slab allocation size in bytes.
    pub total_size: u64,
}

/// Suballocated bind placement inside a [`SessionMemSlabPlan`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionMemBindPlan {
    /// `VkVideoSessionMemoryRequirementsKHR::memoryBindIndex`.
    pub bind_index: u32,
    /// Index into the returned `Vec<SessionMemSlabPlan>`.
    pub slab_index: usize,
    /// Aligned byte offset inside the slab.
    pub offset: u64,
    /// Exact byte size bound for this index.
    pub size: u64,
}

/// Group `VkVideoSessionKHR` memory requirements by `memory_type_index` into one
/// `VkDeviceMemory` slab per memory type, packing larger alignments first to minimize
/// inter-bind padding while honoring every bind index's byte alignment.
pub fn plan_session_memory_suballoc(
    reqs: &[SessionMemReq],
) -> (Vec<SessionMemSlabPlan>, Vec<SessionMemBindPlan>) {
    let mut slabs: Vec<SessionMemSlabPlan> = Vec::new();
    let mut grouped: Vec<Vec<SessionMemReq>> = Vec::new();
    for &req in reqs {
        let slab_index =
            if let Some(idx) = slabs.iter().position(|s| s.memory_type_index == req.memory_type_index) {
                idx
            } else {
                slabs.push(SessionMemSlabPlan { memory_type_index: req.memory_type_index, total_size: 0 });
                grouped.push(Vec::new());
                slabs.len() - 1
            };
        grouped[slab_index].push(req);
    }

    let mut binds: Vec<SessionMemBindPlan> = Vec::with_capacity(reqs.len());
    for (slab_index, group) in grouped.iter_mut().enumerate() {
        group.sort_by_key(|a| std::cmp::Reverse(a.alignment.max(1)));
        for req in group.iter() {
            let size = req.size.max(1);
            let align = req.alignment.max(1);
            let offset = align_up_u64(slabs[slab_index].total_size, align);
            slabs[slab_index].total_size = offset.saturating_add(size);
            binds.push(SessionMemBindPlan { bind_index: req.bind_index, slab_index, offset, size });
        }
    }
    binds.sort_by_key(|b| b.bind_index);
    (slabs, binds)
}

/// Codec-specific profile parameters chained into `VkVideoProfileInfoKHR::p_next`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodecProfile {
    /// H.264 / AVC decode profile.
    H264 {
        /// `StdVideoH264ProfileIdc` profile value.
        profile_idc: vk::StdVideoH264ProfileIdc,
        /// `VkVideoDecodeH264PictureLayoutFlagBitsKHR` (progressive / interleaved / separate).
        picture_layout: i32,
    },
    /// H.265 / HEVC decode profile.
    H265 {
        /// `StdVideoH265ProfileIdc` profile value.
        profile_idc: vk::StdVideoH265ProfileIdc,
    },
    /// AV1 decode profile.
    Av1 {
        /// `StdVideoAV1Profile` profile value.
        profile: vk::StdVideoAV1Profile,
        /// Whether hardware film grain synthesis is requested.
        film_grain_support: bool,
    },
    /// VP9 decode profile.
    Vp9 {
        /// `StdVideoVP9Profile` profile value.
        profile: vk::StdVideoVP9Profile,
    },
}

/// Complete Vulkan Video profile description shared across caps query, session
/// creation, DPB/output images, and bitstream buffers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoProfileSpec {
    /// Codec-specific profile parameters.
    pub codec: CodecProfile,
    /// `VK_VIDEO_CHROMA_SUBSAMPLING_*_BIT_KHR`.
    pub chroma_subsampling: vk::VkFlags,
    /// `VK_VIDEO_COMPONENT_BIT_DEPTH_*_BIT_KHR` for luma.
    pub luma_bit_depth: vk::VkFlags,
    /// `VK_VIDEO_COMPONENT_BIT_DEPTH_*_BIT_KHR` for chroma.
    pub chroma_bit_depth: vk::VkFlags,
}

impl VideoProfileSpec {
    /// Convert sample bit depth (`8`, `10`, `12`) to the non-linear Khronos bitmask flag.
    pub fn bit_depth_flag(bits: u8) -> Result<vk::VkFlags, String> {
        match bits {
            8 => Ok(vk::VK_VIDEO_COMPONENT_BIT_DEPTH_8_BIT_KHR),
            10 => Ok(vk::VK_VIDEO_COMPONENT_BIT_DEPTH_10_BIT_KHR),
            12 => Ok(vk::VK_VIDEO_COMPONENT_BIT_DEPTH_12_BIT_KHR),
            _ => Err(format!("unsupported video bit depth: {bits}")),
        }
    }

    /// Corresponding `VK_VIDEO_CODEC_OPERATION_DECODE_*_BIT_KHR`.
    #[inline]
    pub const fn codec_op(&self) -> vk::VkFlags {
        match self.codec {
            CodecProfile::H264 { .. } => vk::VK_VIDEO_CODEC_OPERATION_DECODE_H264_BIT_KHR,
            CodecProfile::H265 { .. } => vk::VK_VIDEO_CODEC_OPERATION_DECODE_H265_BIT_KHR,
            CodecProfile::Av1 { .. } => vk::VK_VIDEO_CODEC_OPERATION_DECODE_AV1_BIT_KHR,
            CodecProfile::Vp9 { .. } => vk::VK_VIDEO_CODEC_OPERATION_DECODE_VP9_BIT_KHR,
        }
    }

    /// Numeric sample bit depth (`8`, `10`, or `12`).
    #[inline]
    pub const fn bit_depth(&self) -> u8 {
        match self.luma_bit_depth {
            vk::VK_VIDEO_COMPONENT_BIT_DEPTH_10_BIT_KHR => 10,
            vk::VK_VIDEO_COMPONENT_BIT_DEPTH_12_BIT_KHR => 12,
            _ => 8,
        }
    }

    /// Chroma subsampling divisors `(sub_x, sub_y)`: `(2, 2)` 4:2:0, `(2, 1)` 4:2:2, `(1, 1)` 4:4:4/Mono.
    #[inline]
    pub const fn subsampling_divisors(&self) -> (u32, u32) {
        match self.chroma_subsampling {
            vk::VK_VIDEO_CHROMA_SUBSAMPLING_422_BIT_KHR => (2, 1),
            vk::VK_VIDEO_CHROMA_SUBSAMPLING_444_BIT_KHR
            | vk::VK_VIDEO_CHROMA_SUBSAMPLING_MONOCHROME_BIT_KHR => (1, 1),
            _ => (2, 2),
        }
    }

    /// Whether the profile is 4:0:0 monochrome.
    #[inline]
    pub const fn is_monochrome(&self) -> bool {
        self.chroma_subsampling == vk::VK_VIDEO_CHROMA_SUBSAMPLING_MONOCHROME_BIT_KHR
    }

    /// Matching Khronos `vk_video` std header extension name + spec version.
    pub fn std_header_version(&self) -> vk::VkExtensionProperties {
        let (name, ver): (&CStr, u32) = match self.codec {
            CodecProfile::H264 { .. } => (
                vk::VK_STD_VULKAN_VIDEO_CODEC_H264_DECODE_EXTENSION_NAME,
                vk::VK_STD_VULKAN_VIDEO_CODEC_H264_DECODE_SPEC_VERSION,
            ),
            CodecProfile::H265 { .. } => (
                vk::VK_STD_VULKAN_VIDEO_CODEC_H265_DECODE_EXTENSION_NAME,
                vk::VK_STD_VULKAN_VIDEO_CODEC_H265_DECODE_SPEC_VERSION,
            ),
            CodecProfile::Av1 { .. } => (
                vk::VK_STD_VULKAN_VIDEO_CODEC_AV1_DECODE_EXTENSION_NAME,
                vk::VK_STD_VULKAN_VIDEO_CODEC_AV1_DECODE_SPEC_VERSION,
            ),
            CodecProfile::Vp9 { .. } => (
                vk::VK_STD_VULKAN_VIDEO_CODEC_VP9_DECODE_EXTENSION_NAME,
                vk::VK_STD_VULKAN_VIDEO_CODEC_VP9_DECODE_SPEC_VERSION,
            ),
        };
        let mut ext = vk::VkExtensionProperties { spec_version: ver, ..Default::default() };
        let bytes = name.to_bytes_with_nul();
        let n = bytes.len().min(ext.extension_name.len());
        for (dst, &src) in ext.extension_name[..n].iter_mut().zip(&bytes[..n]) {
            *dst = src as c_char;
        }
        ext
    }
}

/// Build a stack-scoped `VkVideoProfileInfoKHR -> VkVideoDecode*ProfileInfoKHR` chain
/// and pass it to `f` without any self-referential heap state.
pub fn with_vk_profile<R>(spec: &VideoProfileSpec, f: impl FnOnce(&vk::VkVideoProfileInfoKHR) -> R) -> R {
    let mut h264 = vk::VkVideoDecodeH264ProfileInfoKHR::default();
    let mut h265 = vk::VkVideoDecodeH265ProfileInfoKHR::default();
    let mut av1 = vk::VkVideoDecodeAV1ProfileInfoKHR::default();
    let mut vp9 = vk::VkVideoDecodeVP9ProfileInfoKHR::default();

    let p_next: *const c_void = match spec.codec {
        CodecProfile::H264 { profile_idc, picture_layout } => {
            h264.std_profile_idc = profile_idc;
            h264.picture_layout = picture_layout;
            (&raw const h264).cast()
        }
        CodecProfile::H265 { profile_idc } => {
            h265.std_profile_idc = profile_idc;
            (&raw const h265).cast()
        }
        CodecProfile::Av1 { profile, film_grain_support } => {
            av1.std_profile = profile;
            av1.film_grain_support = if film_grain_support { vk::VK_TRUE } else { vk::VK_FALSE };
            (&raw const av1).cast()
        }
        CodecProfile::Vp9 { profile } => {
            vp9.std_profile = profile;
            (&raw const vp9).cast()
        }
    };

    let profile = vk::VkVideoProfileInfoKHR {
        p_next,
        video_codec_operation: spec.codec_op(),
        chroma_subsampling: spec.chroma_subsampling,
        luma_bit_depth: spec.luma_bit_depth,
        chroma_bit_depth: spec.chroma_bit_depth,
        ..Default::default()
    };
    f(&profile)
}

/// Queried Vulkan Video decode capabilities and chosen DPB/output strategy.
#[derive(Clone, Copy)]
pub struct SessionCaps {
    /// Effective profile (may have `film_grain_support = false` after ANV retry).
    pub effective_profile: VideoProfileSpec,
    /// Driver advertises `VK_VIDEO_DECODE_CAPABILITY_DPB_AND_OUTPUT_COINCIDE_BIT_KHR`.
    pub dpb_coincide: bool,
    /// Driver advertises `VK_VIDEO_DECODE_CAPABILITY_DPB_AND_OUTPUT_DISTINCT_BIT_KHR`.
    pub dpb_distinct: bool,
    /// Driver advertises `VK_VIDEO_CAPABILITY_SEPARATE_REFERENCE_IMAGES_BIT_KHR`.
    pub separate_reference_images: bool,
    /// Required coded extent alignment granularity.
    pub picture_access_granularity: vk::VkExtent2D,
    /// Minimum supported coded extent.
    pub min_coded_extent: vk::VkExtent2D,
    /// Maximum supported coded extent.
    pub max_coded_extent: vk::VkExtent2D,
    /// Required bitstream buffer offset alignment in bytes.
    pub min_bitstream_offset_align: u64,
    /// Required bitstream buffer range size alignment in bytes.
    pub min_bitstream_size_align: u64,
    /// Maximum supported DPB slots.
    pub max_dpb_slots: u32,
    /// Maximum supported active reference pictures per decode.
    pub max_active_refs: u32,
    /// Selected `VkFormat` for DPB reference images.
    pub dpb_format: vk::VkFormat,
    /// Selected `VkFormat` for decode output (`AuxDst`) images.
    pub dst_format: vk::VkFormat,
    /// Whether DPB images can be sampled directly in compute shaders.
    pub dpb_supports_sampled: bool,
    /// Whether decode output images can be sampled directly in compute shaders.
    pub dst_supports_sampled: bool,
    /// Whether AV1 hardware film grain synthesis is enabled on the profile.
    pub film_grain_supported: bool,
    /// `true`: output must go to an `AuxDst` surface separate from DPB (e.g. RADV).
    pub use_distinct: bool,
    /// `true`: DPB slots share a single `2D_ARRAY` image (e.g. RADV VCN 1/2).
    pub use_layered_dpb: bool,
}

/// Pure-CPU decision for `(use_distinct, use_layered_dpb)` from driver capability flags.
pub fn choose_dpb_strategy(
    coincide: bool,
    distinct: bool,
    separate_refs: bool,
    dpb_sampled: bool,
    dst_sampled: bool,
) -> Result<(bool, bool), String> {
    let use_distinct = if coincide && (dpb_sampled || !distinct || !dst_sampled) {
        false
    } else if distinct {
        true
    } else if coincide {
        false
    } else {
        return Err("driver advertises neither COINCIDE nor DISTINCT decode capability".to_owned());
    };
    let use_layered_dpb = !separate_refs;
    Ok((use_distinct, use_layered_dpb))
}

/// Return preferred Vulkan decode image formats for `(chroma_subsampling, luma_bit_depth)`.
pub fn preferred_decode_formats(spec: &VideoProfileSpec) -> &'static [vk::VkFormat] {
    match (spec.chroma_subsampling, spec.luma_bit_depth) {
        (vk::VK_VIDEO_CHROMA_SUBSAMPLING_420_BIT_KHR, vk::VK_VIDEO_COMPONENT_BIT_DEPTH_8_BIT_KHR) => {
            &[vk::VK_FORMAT_G8_B8R8_2PLANE_420_UNORM]
        }
        (vk::VK_VIDEO_CHROMA_SUBSAMPLING_420_BIT_KHR, vk::VK_VIDEO_COMPONENT_BIT_DEPTH_10_BIT_KHR) => &[
            vk::VK_FORMAT_G10X6_B10X6R10X6_2PLANE_420_UNORM_3PACK16,
            vk::VK_FORMAT_G16_B16R16_2PLANE_420_UNORM,
        ],
        (vk::VK_VIDEO_CHROMA_SUBSAMPLING_420_BIT_KHR, vk::VK_VIDEO_COMPONENT_BIT_DEPTH_12_BIT_KHR) => &[
            vk::VK_FORMAT_G12X4_B12X4R12X4_2PLANE_420_UNORM_3PACK16,
            vk::VK_FORMAT_G16_B16R16_2PLANE_420_UNORM,
        ],
        (vk::VK_VIDEO_CHROMA_SUBSAMPLING_422_BIT_KHR, vk::VK_VIDEO_COMPONENT_BIT_DEPTH_8_BIT_KHR) => {
            &[vk::VK_FORMAT_G8_B8R8_2PLANE_422_UNORM]
        }
        (vk::VK_VIDEO_CHROMA_SUBSAMPLING_422_BIT_KHR, vk::VK_VIDEO_COMPONENT_BIT_DEPTH_10_BIT_KHR) => &[
            vk::VK_FORMAT_G10X6_B10X6R10X6_2PLANE_422_UNORM_3PACK16,
            vk::VK_FORMAT_G16_B16R16_2PLANE_422_UNORM,
        ],
        (vk::VK_VIDEO_CHROMA_SUBSAMPLING_422_BIT_KHR, vk::VK_VIDEO_COMPONENT_BIT_DEPTH_12_BIT_KHR) => &[
            vk::VK_FORMAT_G12X4_B12X4R12X4_2PLANE_422_UNORM_3PACK16,
            vk::VK_FORMAT_G16_B16R16_2PLANE_422_UNORM,
        ],
        (vk::VK_VIDEO_CHROMA_SUBSAMPLING_444_BIT_KHR, vk::VK_VIDEO_COMPONENT_BIT_DEPTH_8_BIT_KHR) => {
            &[vk::VK_FORMAT_G8_B8R8_2PLANE_444_UNORM]
        }
        (vk::VK_VIDEO_CHROMA_SUBSAMPLING_444_BIT_KHR, vk::VK_VIDEO_COMPONENT_BIT_DEPTH_10_BIT_KHR) => &[
            vk::VK_FORMAT_G10X6_B10X6R10X6_2PLANE_444_UNORM_3PACK16,
            vk::VK_FORMAT_G16_B16R16_2PLANE_444_UNORM,
        ],
        (vk::VK_VIDEO_CHROMA_SUBSAMPLING_444_BIT_KHR, vk::VK_VIDEO_COMPONENT_BIT_DEPTH_12_BIT_KHR) => &[
            vk::VK_FORMAT_G12X4_B12X4R12X4_2PLANE_444_UNORM_3PACK16,
            vk::VK_FORMAT_G16_B16R16_2PLANE_444_UNORM,
        ],
        (vk::VK_VIDEO_CHROMA_SUBSAMPLING_MONOCHROME_BIT_KHR, vk::VK_VIDEO_COMPONENT_BIT_DEPTH_8_BIT_KHR) => {
            &[vk::VK_FORMAT_R8_UNORM, vk::VK_FORMAT_G8_B8R8_2PLANE_420_UNORM]
        }
        (
            vk::VK_VIDEO_CHROMA_SUBSAMPLING_MONOCHROME_BIT_KHR,
            vk::VK_VIDEO_COMPONENT_BIT_DEPTH_10_BIT_KHR | vk::VK_VIDEO_COMPONENT_BIT_DEPTH_12_BIT_KHR,
        ) => &[
            vk::VK_FORMAT_R16_UNORM,
            vk::VK_FORMAT_G10X6_B10X6R10X6_2PLANE_420_UNORM_3PACK16,
            vk::VK_FORMAT_G16_B16R16_2PLANE_420_UNORM,
        ],
        _ => &[],
    }
}

/// Plane sampling view formats `(y_format, uv_format, is_single_plane)` for a decode `VkFormat`.
pub fn plane_view_formats(decode_fmt: vk::VkFormat) -> Result<(vk::VkFormat, vk::VkFormat, bool), String> {
    match decode_fmt {
        vk::VK_FORMAT_G8_B8R8_2PLANE_420_UNORM
        | vk::VK_FORMAT_G8_B8R8_2PLANE_422_UNORM
        | vk::VK_FORMAT_G8_B8R8_2PLANE_444_UNORM => {
            Ok((vk::VK_FORMAT_R8_UNORM, vk::VK_FORMAT_R8G8_UNORM, false))
        }
        vk::VK_FORMAT_G10X6_B10X6R10X6_2PLANE_420_UNORM_3PACK16
        | vk::VK_FORMAT_G10X6_B10X6R10X6_2PLANE_422_UNORM_3PACK16
        | vk::VK_FORMAT_G10X6_B10X6R10X6_2PLANE_444_UNORM_3PACK16
        | vk::VK_FORMAT_G12X4_B12X4R12X4_2PLANE_420_UNORM_3PACK16
        | vk::VK_FORMAT_G12X4_B12X4R12X4_2PLANE_422_UNORM_3PACK16
        | vk::VK_FORMAT_G12X4_B12X4R12X4_2PLANE_444_UNORM_3PACK16
        | vk::VK_FORMAT_G16_B16R16_2PLANE_420_UNORM
        | vk::VK_FORMAT_G16_B16R16_2PLANE_422_UNORM
        | vk::VK_FORMAT_G16_B16R16_2PLANE_444_UNORM => {
            Ok((vk::VK_FORMAT_R16_UNORM, vk::VK_FORMAT_R16G16_UNORM, false))
        }
        vk::VK_FORMAT_R8_UNORM => Ok((vk::VK_FORMAT_R8_UNORM, vk::VK_FORMAT_R8_UNORM, true)),
        vk::VK_FORMAT_R16_UNORM => Ok((vk::VK_FORMAT_R16_UNORM, vk::VK_FORMAT_R16_UNORM, true)),
        _ => Err(format!("unsupported decode VkFormat {decode_fmt}")),
    }
}

fn query_video_formats(
    ctx: &VkContext,
    profile: &VideoProfileSpec,
    usage: vk::VkFlags,
) -> Result<Vec<vk::VkVideoFormatPropertiesKHR>, String> {
    let get_fmts = ctx
        .inst_fn
        .get_physical_device_video_format_properties_khr
        .ok_or("missing vkGetPhysicalDeviceVideoFormatPropertiesKHR")?;

    with_vk_profile(profile, |vk_prof| {
        let prof_list =
            vk::VkVideoProfileListInfoKHR { profile_count: 1, p_profiles: vk_prof, ..Default::default() };
        let info = vk::VkPhysicalDeviceVideoFormatInfoKHR {
            p_next: (&raw const prof_list).cast(),
            image_usage: usage,
            ..Default::default()
        };
        let mut count = 0u32;
        // SAFETY: `info -> prof_list -> vk_prof` chain is valid on stack.
        let r = unsafe { get_fmts(ctx.phys, &raw const info, &raw mut count, null_mut()) };
        vk::vk_ok(r).map_err(|e| {
            format!("vkGetPhysicalDeviceVideoFormatPropertiesKHR count: {}", vk::vk_result_name(e))
        })?;
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut props = vec![vk::VkVideoFormatPropertiesKHR::default(); count as usize];
        // SAFETY: `props` has `count` elements.
        let r = unsafe { get_fmts(ctx.phys, &raw const info, &raw mut count, props.as_mut_ptr()) };
        if r != vk::VK_SUCCESS && r != vk::VK_INCOMPLETE {
            return Err(format!("vkGetPhysicalDeviceVideoFormatPropertiesKHR: {}", vk::vk_result_name(r)));
        }
        props.truncate(count as usize);
        Ok(props)
    })
}

const SAMPLED_VIDEO_CREATE_FLAGS: vk::VkFlags =
    vk::VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT | vk::VK_IMAGE_CREATE_EXTENDED_USAGE_BIT;

/// Pure-CPU check that a reported `VkVideoFormatPropertiesKHR` supports both `SAMPLED_BIT`
/// usage and the `MUTABLE_FORMAT | EXTENDED_USAGE` create flags required for plane views
/// (`VUID-VkImageCreateInfo-pNext-06811`).
#[inline]
pub const fn format_prop_supports_direct_sampling(p: &vk::VkVideoFormatPropertiesKHR) -> bool {
    (p.image_usage_flags & vk::VK_IMAGE_USAGE_SAMPLED_BIT) != 0
        && (p.image_create_flags & SAMPLED_VIDEO_CREATE_FLAGS) == SAMPLED_VIDEO_CREATE_FLAGS
}

/// Pure-CPU `VUID-VkVideoSessionCreateInfoKHR-maxDpbSlots-04850` validation and clamping:
/// when `dpb_slots > 0`, `maxActiveReferencePictures` must also be `>= 1`.
pub fn clamp_active_refs(
    requested_refs: u32,
    dpb_slots: u32,
    caps_max_active_refs: u32,
) -> Result<u32, String> {
    if caps_max_active_refs == 0 {
        return Err("GPU advertises maxActiveReferencePictures == 0".to_owned());
    }
    Ok(requested_refs.max(1).min(dpb_slots).min(caps_max_active_refs))
}

/// Build a valid non-NULL dummy AV1 sequence header + color config for `RESET_BIT`
/// session parameters on drivers without `VK_KHR_video_maintenance2`.
pub fn build_dummy_av1_seq_header(
    profile: &VideoProfileSpec,
    av1_profile: vk::StdVideoAV1Profile,
    backed_extent: vk::VkExtent2D,
) -> (vk::StdVideoAV1SequenceHeader, vk::StdVideoAV1ColorConfig) {
    let (sub_x, sub_y) = profile.subsampling_divisors();
    let mono = profile.is_monochrome();
    let color_cfg = vk::StdVideoAV1ColorConfig {
        flags: vk::StdVideoAV1ColorConfigFlags::default().with_mono_chrome(mono),
        BitDepth: profile.bit_depth(),
        subsampling_x: u8::from(!mono && sub_x == 2),
        subsampling_y: u8::from(!mono && sub_y == 2),
        ..Default::default()
    };
    let max_w_m1 = backed_extent.width.saturating_sub(1).clamp(15, u32::from(u16::MAX)) as u16;
    let max_h_m1 = backed_extent.height.saturating_sub(1).clamp(15, u32::from(u16::MAX)) as u16;
    let w_bits_m1 = (16 - max_w_m1.leading_zeros() - 1) as u8;
    let h_bits_m1 = (16 - max_h_m1.leading_zeros() - 1) as u8;
    let seq = vk::StdVideoAV1SequenceHeader {
        seq_profile: av1_profile,
        frame_width_bits_minus_1: w_bits_m1,
        frame_height_bits_minus_1: h_bits_m1,
        max_frame_width_minus_1: max_w_m1,
        max_frame_height_minus_1: max_h_m1,
        pColorConfig: null(),
        pTimingInfo: null(),
        ..Default::default()
    };
    (seq, color_cfg)
}

fn pick_video_format(
    ctx: &VkContext,
    spec: &VideoProfileSpec,
    props: &[vk::VkVideoFormatPropertiesKHR],
) -> Option<(vk::VkFormat, bool)> {
    let prefs = preferred_decode_formats(spec);
    for &want in prefs {
        if let Some(p) =
            props.iter().find(|p| p.format == want && p.image_tiling == vk::VK_IMAGE_TILING_OPTIMAL)
        {
            let sampled_ok =
                format_prop_supports_direct_sampling(p) && plane_formats_support_linear_sampling(ctx, want);
            return Some((want, sampled_ok));
        }
    }
    None
}

fn plane_formats_support_linear_sampling(ctx: &VkContext, decode_fmt: vk::VkFormat) -> bool {
    let Ok((y_fmt, uv_fmt, _)) = plane_view_formats(decode_fmt) else {
        return false;
    };
    let req = vk::VK_FORMAT_FEATURE_SAMPLED_IMAGE_BIT | vk::VK_FORMAT_FEATURE_SAMPLED_IMAGE_FILTER_LINEAR_BIT;
    for fmt in [y_fmt, uv_fmt] {
        let mut fp = vk::VkFormatProperties::default();
        // SAFETY: valid physical device and out-pointer.
        unsafe { (ctx.inst_fn.get_physical_device_format_properties)(ctx.phys, fmt, &raw mut fp) };
        if (fp.optimal_tiling_features & req) != req {
            return false;
        }
    }
    true
}

fn query_caps_once(
    ctx: &VkContext,
    profile: &VideoProfileSpec,
) -> Result<(vk::VkVideoCapabilitiesKHR, vk::VkVideoDecodeCapabilitiesKHR), vk::VkResult> {
    let get_caps =
        ctx.inst_fn.get_physical_device_video_capabilities_khr.ok_or(vk::VK_ERROR_EXTENSION_NOT_PRESENT)?;

    with_vk_profile(profile, |vk_prof| {
        let mut h264_caps = vk::VkVideoDecodeH264CapabilitiesKHR::default();
        let mut h265_caps = vk::VkVideoDecodeH265CapabilitiesKHR::default();
        let mut av1_caps = vk::VkVideoDecodeAV1CapabilitiesKHR::default();
        let mut vp9_caps = vk::VkVideoDecodeVP9CapabilitiesKHR::default();

        let codec_next: *mut c_void = match profile.codec {
            CodecProfile::H264 { .. } => (&raw mut h264_caps).cast(),
            CodecProfile::H265 { .. } => (&raw mut h265_caps).cast(),
            CodecProfile::Av1 { .. } => (&raw mut av1_caps).cast(),
            CodecProfile::Vp9 { .. } => (&raw mut vp9_caps).cast(),
        };
        let mut dec_caps = vk::VkVideoDecodeCapabilitiesKHR { p_next: codec_next, ..Default::default() };
        let mut caps =
            vk::VkVideoCapabilitiesKHR { p_next: (&raw mut dec_caps).cast(), ..Default::default() };
        // SAFETY: `vk_prof` and `caps -> dec_caps -> codec_caps` chains live on stack.
        let r = unsafe { get_caps(ctx.phys, vk_prof, &raw mut caps) };
        vk::vk_ok(r)?;
        Ok((caps, dec_caps))
    })
}

/// Query Vulkan Video decode capabilities and supported decode/DPB image formats.
///
/// Automatically handles drivers where AV1 `film_grain_support = true` returns
/// `VK_ERROR_VIDEO_PROFILE_OPERATION_NOT_SUPPORTED_KHR` by retrying with `false`.
pub fn query_video_caps(ctx: &VkContext, profile: VideoProfileSpec) -> Result<SessionCaps, String> {
    let mut eff = profile;
    let (caps, dec_caps) = match query_caps_once(ctx, &eff) {
        Ok(v) => v,
        Err(err) => {
            if let CodecProfile::Av1 { profile: av1_prof, film_grain_support: true } = eff.codec
                && matches!(
                    err,
                    vk::VK_ERROR_VIDEO_PROFILE_OPERATION_NOT_SUPPORTED_KHR
                        | vk::VK_ERROR_VIDEO_PROFILE_CODEC_NOT_SUPPORTED_KHR
                        | vk::VK_ERROR_FORMAT_NOT_SUPPORTED
                )
            {
                eff.codec = CodecProfile::Av1 { profile: av1_prof, film_grain_support: false };
                query_caps_once(ctx, &eff).map_err(|e| {
                    format!(
                        "vkGetPhysicalDeviceVideoCapabilitiesKHR (AV1 no-grain retry): {}",
                        vk::vk_result_name(e)
                    )
                })?
            } else {
                return Err(format!("vkGetPhysicalDeviceVideoCapabilitiesKHR: {}", vk::vk_result_name(err)));
            }
        }
    };

    let dpb_coincide = (dec_caps.flags & vk::VK_VIDEO_DECODE_CAPABILITY_DPB_AND_OUTPUT_COINCIDE_BIT_KHR) != 0;
    let dpb_distinct = (dec_caps.flags & vk::VK_VIDEO_DECODE_CAPABILITY_DPB_AND_OUTPUT_DISTINCT_BIT_KHR) != 0;
    let separate_refs = (caps.flags & vk::VK_VIDEO_CAPABILITY_SEPARATE_REFERENCE_IMAGES_BIT_KHR) != 0;
    let film_grain_supported = matches!(eff.codec, CodecProfile::Av1 { film_grain_support: true, .. });

    let coincide_pick = if dpb_coincide {
        let props = query_video_formats(
            ctx,
            &eff,
            vk::VK_IMAGE_USAGE_VIDEO_DECODE_DPB_BIT_KHR | vk::VK_IMAGE_USAGE_VIDEO_DECODE_DST_BIT_KHR,
        )?;
        pick_video_format(ctx, &eff, &props)
    } else {
        None
    };

    let dst_pick = if dpb_distinct || film_grain_supported || coincide_pick.is_none() {
        let props = query_video_formats(ctx, &eff, vk::VK_IMAGE_USAGE_VIDEO_DECODE_DST_BIT_KHR)?;
        pick_video_format(ctx, &eff, &props)
    } else {
        coincide_pick
    };

    let dpb_only_pick = if dpb_distinct || coincide_pick.is_none() {
        let props = query_video_formats(ctx, &eff, vk::VK_IMAGE_USAGE_VIDEO_DECODE_DPB_BIT_KHR)?;
        pick_video_format(ctx, &eff, &props)
    } else {
        coincide_pick
    };

    let dpb_sampled = coincide_pick.is_some_and(|(_, s)| s);
    let dst_sampled = dst_pick.is_some_and(|(_, s)| s);

    let (use_distinct, use_layered_dpb) = choose_dpb_strategy(
        dpb_coincide && coincide_pick.is_some(),
        dpb_distinct && dst_pick.is_some() && dpb_only_pick.is_some(),
        separate_refs,
        dpb_sampled,
        dst_sampled,
    )?;

    let (dpb_format, dst_format) = if use_distinct {
        let dpb_f = dpb_only_pick.ok_or("no supported DPB video format for DISTINCT mode")?.0;
        let dst_f = dst_pick.ok_or("no supported DST video format for DISTINCT mode")?.0;
        (dpb_f, dst_f)
    } else {
        let fmt = coincide_pick.ok_or("no supported COINCIDE video format")?.0;
        let dst_f = dst_pick.map_or(fmt, |(f, _)| f);
        (fmt, dst_f)
    };

    Ok(SessionCaps {
        effective_profile: eff,
        dpb_coincide,
        dpb_distinct,
        separate_reference_images: separate_refs,
        picture_access_granularity: vk::VkExtent2D {
            width: caps.picture_access_granularity.width.max(1),
            height: caps.picture_access_granularity.height.max(1),
        },
        min_coded_extent: caps.min_coded_extent,
        max_coded_extent: caps.max_coded_extent,
        min_bitstream_offset_align: caps.min_bitstream_buffer_offset_alignment.max(1),
        min_bitstream_size_align: caps.min_bitstream_buffer_size_alignment.max(1),
        max_dpb_slots: caps.max_dpb_slots,
        max_active_refs: caps.max_active_reference_pictures,
        dpb_format,
        dst_format,
        dpb_supports_sampled: dpb_sampled,
        dst_supports_sampled: dst_sampled,
        film_grain_supported,
        use_distinct,
        use_layered_dpb,
    })
}

/// Where a decoded picture's displayable pixels live inside [`VideoSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DisplayTarget {
    /// COINCIDE mode: displayable pixels live directly in DPB slot `slot_index`.
    DpbSlot(u32),
    /// DISTINCT mode or AV1 film grain: displayable pixels live in auxiliary dst `aux_index`.
    AuxDst(u32),
}

/// Active reference picture slot passed to [`VideoSession::decode_picture`].
#[derive(Clone, Copy)]
pub struct DecodeRefSlot {
    /// DPB slot index (`0..dpb_slot_count`).
    pub slot_index: u32,
    /// Coded extent of this reference picture. If `(0, 0)`, uses the extent recorded
    /// when `slot_index` was last written as a setup slot.
    pub coded_extent: vk::VkExtent2D,
    /// Codec-specific `VkVideoDecode{H264,H265,AV1}DpbSlotInfoKHR`, or NULL for VP9.
    pub dpb_slot_info_p_next: *const c_void,
}

/// Picture decode submission parameters for [`VideoSession::decode_picture`].
pub struct DecodeSubmit<'a> {
    /// Raw coded slice/tile bitstream bytes; codec offsets are relative to byte 0.
    pub bitstream: &'a [u8],
    /// Picture coded extent (`<= session.backed_extent()`).
    pub coded_extent: vk::VkExtent2D,
    /// Session parameters object (`VkVideoSessionParametersKHR::NULL` for VP9 or inline params).
    pub session_params: vk::VkVideoSessionParametersKHR,
    /// Reconstructed setup DPB slot index (`0..dpb_slot_count`).
    pub setup_slot: u32,
    /// Codec-specific `VkVideoDecode{H264,H265,AV1}DpbSlotInfoKHR` for setup slot, or NULL for VP9.
    pub setup_dpb_slot_info_p_next: *const c_void,
    /// Optional auxiliary decode dst slot (required when `caps.use_distinct` or AV1 `apply_grain`).
    pub aux_dst: Option<u32>,
    /// Active reference pictures referenced by this decode.
    pub refs: &'a [DecodeRefSlot],
    /// Codec-specific `VkVideoDecode{H264,H265,AV1,VP9}PictureInfoKHR` (may chain inline params).
    pub picture_info_p_next: *const c_void,
}

/// Pure-CPU tracked image layout and queue-family ownership state for Sync2/QFOT.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceSyncState {
    /// Fresh image in `VK_IMAGE_LAYOUT_UNDEFINED`.
    Undefined,
    /// Owned by `decode_qf` in the given `VkImageLayout`.
    OwnedByDecode(vk::VkImageLayout),
    /// Released from `decode_qf` to `compute_qf`; awaiting matching acquire on `compute_qf`.
    ReleasedToCompute {
        /// Barrier `oldLayout` recorded on release.
        old_layout: vk::VkImageLayout,
        /// Barrier `newLayout` recorded on release.
        new_layout: vk::VkImageLayout,
    },
    /// Owned by `compute_qf` in the given `VkImageLayout`.
    OwnedByCompute(vk::VkImageLayout),
    /// Released from `compute_qf` back to `decode_qf`; awaiting matching acquire on `decode_qf`.
    ReleasedToDecode {
        /// Barrier `oldLayout` recorded on return-release.
        old_layout: vk::VkImageLayout,
        /// Barrier `newLayout` recorded on return-release.
        new_layout: vk::VkImageLayout,
    },
}

/// Planned Sync2 barrier produced by pure-CPU QFOT state transitions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BarrierSpec {
    /// Source pipeline stage mask (`VkPipelineStageFlags2`).
    pub src_stage: vk::VkFlags64,
    /// Source access mask (`VkAccessFlags2`).
    pub src_access: vk::VkFlags64,
    /// Destination pipeline stage mask (`VkPipelineStageFlags2`).
    pub dst_stage: vk::VkFlags64,
    /// Destination access mask (`VkAccessFlags2`).
    pub dst_access: vk::VkFlags64,
    /// Image layout before the barrier.
    pub old_layout: vk::VkImageLayout,
    /// Image layout after the barrier.
    pub new_layout: vk::VkImageLayout,
    /// Source queue family index (or `VK_QUEUE_FAMILY_IGNORED`).
    pub src_qf: u32,
    /// Destination queue family index (or `VK_QUEUE_FAMILY_IGNORED`).
    pub dst_qf: u32,
}

impl BarrierSpec {
    fn into_vk(self, image: vk::VkImage, base_layer: u32) -> vk::VkImageMemoryBarrier2 {
        vk::VkImageMemoryBarrier2 {
            src_stage_mask: self.src_stage,
            src_access_mask: self.src_access,
            dst_stage_mask: self.dst_stage,
            dst_access_mask: self.dst_access,
            old_layout: self.old_layout,
            new_layout: self.new_layout,
            src_queue_family_index: self.src_qf,
            dst_queue_family_index: self.dst_qf,
            image,
            subresource_range: vk::VkImageSubresourceRange {
                aspect_mask: vk::VK_IMAGE_ASPECT_COLOR_BIT,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: base_layer,
                layer_count: 1,
            },
            ..Default::default()
        }
    }
}

/// Compute the barrier needed on `decode_qf` before reading or writing a DPB slot.
pub fn plan_decode_dpb_barrier(
    state: &mut SurfaceSyncState,
    is_write: bool,
    decode_qf: u32,
    compute_qf: u32,
) -> Option<BarrierSpec> {
    let dst_access = if is_write {
        vk::VK_ACCESS_2_VIDEO_DECODE_WRITE_BIT_KHR
    } else {
        vk::VK_ACCESS_2_VIDEO_DECODE_READ_BIT_KHR
    };
    let barrier = match *state {
        SurfaceSyncState::Undefined => Some(BarrierSpec {
            src_stage: vk::VK_PIPELINE_STAGE_2_NONE,
            src_access: vk::VK_ACCESS_2_NONE,
            dst_stage: vk::VK_PIPELINE_STAGE_2_VIDEO_DECODE_BIT_KHR,
            dst_access,
            old_layout: vk::VK_IMAGE_LAYOUT_UNDEFINED,
            new_layout: vk::VK_IMAGE_LAYOUT_VIDEO_DECODE_DPB_KHR,
            src_qf: vk::VK_QUEUE_FAMILY_IGNORED,
            dst_qf: vk::VK_QUEUE_FAMILY_IGNORED,
        }),
        SurfaceSyncState::OwnedByDecode(vk::VK_IMAGE_LAYOUT_VIDEO_DECODE_DPB_KHR) => {
            if is_write {
                Some(BarrierSpec {
                    src_stage: vk::VK_PIPELINE_STAGE_2_VIDEO_DECODE_BIT_KHR,
                    src_access: vk::VK_ACCESS_2_VIDEO_DECODE_READ_BIT_KHR
                        | vk::VK_ACCESS_2_VIDEO_DECODE_WRITE_BIT_KHR,
                    dst_stage: vk::VK_PIPELINE_STAGE_2_VIDEO_DECODE_BIT_KHR,
                    dst_access: vk::VK_ACCESS_2_VIDEO_DECODE_WRITE_BIT_KHR,
                    old_layout: vk::VK_IMAGE_LAYOUT_VIDEO_DECODE_DPB_KHR,
                    new_layout: vk::VK_IMAGE_LAYOUT_VIDEO_DECODE_DPB_KHR,
                    src_qf: vk::VK_QUEUE_FAMILY_IGNORED,
                    dst_qf: vk::VK_QUEUE_FAMILY_IGNORED,
                })
            } else {
                None
            }
        }
        SurfaceSyncState::OwnedByDecode(old_layout) => Some(BarrierSpec {
            src_stage: vk::VK_PIPELINE_STAGE_2_VIDEO_DECODE_BIT_KHR,
            src_access: vk::VK_ACCESS_2_VIDEO_DECODE_WRITE_BIT_KHR,
            dst_stage: vk::VK_PIPELINE_STAGE_2_VIDEO_DECODE_BIT_KHR,
            dst_access,
            old_layout,
            new_layout: vk::VK_IMAGE_LAYOUT_VIDEO_DECODE_DPB_KHR,
            src_qf: vk::VK_QUEUE_FAMILY_IGNORED,
            dst_qf: vk::VK_QUEUE_FAMILY_IGNORED,
        }),
        SurfaceSyncState::ReleasedToDecode { old_layout, new_layout } => Some(BarrierSpec {
            src_stage: vk::VK_PIPELINE_STAGE_2_NONE,
            src_access: vk::VK_ACCESS_2_NONE,
            dst_stage: vk::VK_PIPELINE_STAGE_2_VIDEO_DECODE_BIT_KHR,
            dst_access,
            old_layout,
            new_layout,
            src_qf: compute_qf,
            dst_qf: decode_qf,
        }),
        SurfaceSyncState::OwnedByCompute(old_layout) => Some(BarrierSpec {
            src_stage: if decode_qf == compute_qf {
                vk::VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT
            } else {
                vk::VK_PIPELINE_STAGE_2_NONE
            },
            src_access: if decode_qf == compute_qf {
                vk::VK_ACCESS_2_SHADER_SAMPLED_READ_BIT
            } else {
                vk::VK_ACCESS_2_NONE
            },
            dst_stage: vk::VK_PIPELINE_STAGE_2_VIDEO_DECODE_BIT_KHR,
            dst_access,
            old_layout: if is_write { vk::VK_IMAGE_LAYOUT_UNDEFINED } else { old_layout },
            new_layout: vk::VK_IMAGE_LAYOUT_VIDEO_DECODE_DPB_KHR,
            src_qf: vk::VK_QUEUE_FAMILY_IGNORED,
            dst_qf: vk::VK_QUEUE_FAMILY_IGNORED,
        }),
        SurfaceSyncState::ReleasedToCompute { .. } => Some(BarrierSpec {
            src_stage: vk::VK_PIPELINE_STAGE_2_NONE,
            src_access: vk::VK_ACCESS_2_NONE,
            dst_stage: vk::VK_PIPELINE_STAGE_2_VIDEO_DECODE_BIT_KHR,
            dst_access,
            old_layout: vk::VK_IMAGE_LAYOUT_UNDEFINED,
            new_layout: vk::VK_IMAGE_LAYOUT_VIDEO_DECODE_DPB_KHR,
            src_qf: vk::VK_QUEUE_FAMILY_IGNORED,
            dst_qf: vk::VK_QUEUE_FAMILY_IGNORED,
        }),
    };
    *state = SurfaceSyncState::OwnedByDecode(vk::VK_IMAGE_LAYOUT_VIDEO_DECODE_DPB_KHR);
    barrier
}

/// Compute the release barrier emitted at the end of `decode_picture` for an `AuxDst` image.
pub fn plan_aux_post_decode_barrier(
    state: &mut SurfaceSyncState,
    direct_sampled: bool,
    decode_qf: u32,
    compute_qf: u32,
) -> BarrierSpec {
    let comp_layout = if direct_sampled {
        vk::VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL
    } else {
        vk::VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL
    };
    if decode_qf != compute_qf {
        *state = SurfaceSyncState::ReleasedToCompute {
            old_layout: vk::VK_IMAGE_LAYOUT_VIDEO_DECODE_DST_KHR,
            new_layout: comp_layout,
        };
        BarrierSpec {
            src_stage: vk::VK_PIPELINE_STAGE_2_VIDEO_DECODE_BIT_KHR,
            src_access: vk::VK_ACCESS_2_VIDEO_DECODE_WRITE_BIT_KHR,
            dst_stage: vk::VK_PIPELINE_STAGE_2_NONE,
            dst_access: vk::VK_ACCESS_2_NONE,
            old_layout: vk::VK_IMAGE_LAYOUT_VIDEO_DECODE_DST_KHR,
            new_layout: comp_layout,
            src_qf: decode_qf,
            dst_qf: compute_qf,
        }
    } else {
        *state = SurfaceSyncState::OwnedByCompute(comp_layout);
        BarrierSpec {
            src_stage: vk::VK_PIPELINE_STAGE_2_VIDEO_DECODE_BIT_KHR,
            src_access: vk::VK_ACCESS_2_VIDEO_DECODE_WRITE_BIT_KHR,
            dst_stage: if direct_sampled {
                vk::VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT
            } else {
                vk::VK_PIPELINE_STAGE_2_COPY_BIT
            },
            dst_access: if direct_sampled {
                vk::VK_ACCESS_2_SHADER_SAMPLED_READ_BIT
            } else {
                vk::VK_ACCESS_2_TRANSFER_READ_BIT
            },
            old_layout: vk::VK_IMAGE_LAYOUT_VIDEO_DECODE_DST_KHR,
            new_layout: comp_layout,
            src_qf: vk::VK_QUEUE_FAMILY_IGNORED,
            dst_qf: vk::VK_QUEUE_FAMILY_IGNORED,
        }
    }
}

/// Planned barriers for reading a `DisplayTarget` on `compute_qf` (and returning COINCIDE DPB slots).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ComputeHandoffPlan {
    /// Barriers to submit on `decode_qf` first (0, 1, or 2 barriers; only non-empty for COINCIDE QFOT).
    pub decode_barriers: [Option<BarrierSpec>; 2],
    /// Acquire barrier to record at the beginning of the compute command buffer.
    pub compute_acquire: Option<BarrierSpec>,
    /// Return-release barrier to record at the end of the compute command buffer (COINCIDE only).
    pub compute_release: Option<BarrierSpec>,
}

/// Pure-CPU planner for transitioning a `DisplayTarget` into compute-readable state and
/// returning COINCIDE DPB slots back to decode ownership.
pub fn plan_compute_handoff(
    state: &mut SurfaceSyncState,
    is_dpb_slot: bool,
    direct_sampled: bool,
    decode_qf: u32,
    compute_qf: u32,
) -> ComputeHandoffPlan {
    let comp_layout = if direct_sampled {
        vk::VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL
    } else {
        vk::VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL
    };
    let (comp_stage, comp_access) = if direct_sampled {
        (vk::VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT, vk::VK_ACCESS_2_SHADER_SAMPLED_READ_BIT)
    } else {
        (vk::VK_PIPELINE_STAGE_2_COPY_BIT, vk::VK_ACCESS_2_TRANSFER_READ_BIT)
    };

    if !is_dpb_slot {
        match *state {
            SurfaceSyncState::ReleasedToCompute { old_layout, new_layout } => {
                *state = SurfaceSyncState::OwnedByCompute(new_layout);
                ComputeHandoffPlan {
                    decode_barriers: [None, None],
                    compute_acquire: Some(BarrierSpec {
                        src_stage: vk::VK_PIPELINE_STAGE_2_NONE,
                        src_access: vk::VK_ACCESS_2_NONE,
                        dst_stage: comp_stage,
                        dst_access: comp_access,
                        old_layout,
                        new_layout,
                        src_qf: decode_qf,
                        dst_qf: compute_qf,
                    }),
                    compute_release: None,
                }
            }
            _ => ComputeHandoffPlan {
                decode_barriers: [None, None],
                compute_acquire: None,
                compute_release: None,
            },
        }
    } else if decode_qf != compute_qf {
        let mut decode_barriers = [None, None];
        let mut idx = 0;
        if let SurfaceSyncState::ReleasedToDecode { old_layout, new_layout } = *state {
            decode_barriers[idx] = Some(BarrierSpec {
                src_stage: vk::VK_PIPELINE_STAGE_2_NONE,
                src_access: vk::VK_ACCESS_2_NONE,
                dst_stage: vk::VK_PIPELINE_STAGE_2_VIDEO_DECODE_BIT_KHR,
                dst_access: vk::VK_ACCESS_2_VIDEO_DECODE_READ_BIT_KHR,
                old_layout,
                new_layout,
                src_qf: compute_qf,
                dst_qf: decode_qf,
            });
            idx += 1;
        }
        decode_barriers[idx] = Some(BarrierSpec {
            src_stage: vk::VK_PIPELINE_STAGE_2_VIDEO_DECODE_BIT_KHR,
            src_access: vk::VK_ACCESS_2_VIDEO_DECODE_WRITE_BIT_KHR,
            dst_stage: vk::VK_PIPELINE_STAGE_2_NONE,
            dst_access: vk::VK_ACCESS_2_NONE,
            old_layout: vk::VK_IMAGE_LAYOUT_VIDEO_DECODE_DPB_KHR,
            new_layout: comp_layout,
            src_qf: decode_qf,
            dst_qf: compute_qf,
        });
        *state = SurfaceSyncState::ReleasedToDecode {
            old_layout: comp_layout,
            new_layout: vk::VK_IMAGE_LAYOUT_VIDEO_DECODE_DPB_KHR,
        };
        ComputeHandoffPlan {
            decode_barriers,
            compute_acquire: Some(BarrierSpec {
                src_stage: vk::VK_PIPELINE_STAGE_2_NONE,
                src_access: vk::VK_ACCESS_2_NONE,
                dst_stage: comp_stage,
                dst_access: comp_access,
                old_layout: vk::VK_IMAGE_LAYOUT_VIDEO_DECODE_DPB_KHR,
                new_layout: comp_layout,
                src_qf: decode_qf,
                dst_qf: compute_qf,
            }),
            compute_release: Some(BarrierSpec {
                src_stage: comp_stage,
                src_access: comp_access,
                dst_stage: vk::VK_PIPELINE_STAGE_2_NONE,
                dst_access: vk::VK_ACCESS_2_NONE,
                old_layout: comp_layout,
                new_layout: vk::VK_IMAGE_LAYOUT_VIDEO_DECODE_DPB_KHR,
                src_qf: compute_qf,
                dst_qf: decode_qf,
            }),
        }
    } else {
        *state = SurfaceSyncState::OwnedByDecode(vk::VK_IMAGE_LAYOUT_VIDEO_DECODE_DPB_KHR);
        ComputeHandoffPlan {
            decode_barriers: [None, None],
            compute_acquire: Some(BarrierSpec {
                src_stage: vk::VK_PIPELINE_STAGE_2_VIDEO_DECODE_BIT_KHR,
                src_access: vk::VK_ACCESS_2_VIDEO_DECODE_WRITE_BIT_KHR,
                dst_stage: comp_stage,
                dst_access: comp_access,
                old_layout: vk::VK_IMAGE_LAYOUT_VIDEO_DECODE_DPB_KHR,
                new_layout: comp_layout,
                src_qf: vk::VK_QUEUE_FAMILY_IGNORED,
                dst_qf: vk::VK_QUEUE_FAMILY_IGNORED,
            }),
            compute_release: Some(BarrierSpec {
                src_stage: comp_stage,
                src_access: comp_access,
                dst_stage: vk::VK_PIPELINE_STAGE_2_VIDEO_DECODE_BIT_KHR,
                dst_access: vk::VK_ACCESS_2_VIDEO_DECODE_READ_BIT_KHR
                    | vk::VK_ACCESS_2_VIDEO_DECODE_WRITE_BIT_KHR,
                old_layout: comp_layout,
                new_layout: vk::VK_IMAGE_LAYOUT_VIDEO_DECODE_DPB_KHR,
                src_qf: vk::VK_QUEUE_FAMILY_IGNORED,
                dst_qf: vk::VK_QUEUE_FAMILY_IGNORED,
            }),
        }
    }
}

/// Resources handed to [`super::compute::ComputePipeline`] for reading one decoded picture.
pub struct ComputeReadInfo {
    /// Plane 0 (luma) `VkImageView` ready for `COMBINED_IMAGE_SAMPLER` binding 0.
    pub y_view: vk::VkImageView,
    /// Plane 1 (chroma UV, or luma alias for Mono) `VkImageView` for binding 1.
    pub uv_view: vk::VkImageView,
    /// Optional barrier to emit at the start of the compute command buffer.
    pub acquire_barrier: Option<vk::VkImageMemoryBarrier2>,
    /// Optional return-release barrier to emit at the end of the compute command buffer.
    pub release_barrier: Option<vk::VkImageMemoryBarrier2>,
    /// Present only on rare ICDs where decode images lack `SAMPLED_BIT` and must be copied
    /// into a sampleable optimal staging image on the compute queue first.
    pub staging_copy: Option<StagingCopyInfo>,
}

/// Fallback GPU-to-GPU YCbCr copy descriptor used only when a driver omits `SAMPLED_BIT`
/// from video decode output images.
#[derive(Clone, Copy)]
pub struct StagingCopyInfo {
    /// Source non-sampleable decoded image.
    pub src_image: vk::VkImage,
    /// Array layer index in `src_image` (non-zero for layered DPB).
    pub src_layer: u32,
    /// Destination sampleable optimal YCbCr staging image.
    pub dst_image: vk::VkImage,
    /// Backed coded extent of both images.
    pub extent: vk::VkExtent2D,
    /// Horizontal chroma subsampling divisor (`1` or `2`).
    pub sub_x: u32,
    /// Vertical chroma subsampling divisor (`1` or `2`).
    pub sub_y: u32,
    /// `true` for single-plane monochrome formats (`R8_UNORM` / `R16_UNORM`).
    pub is_single_plane: bool,
}

struct ImageAlloc {
    image: vk::VkImage,
    mem: vk::VkDeviceMemory,
    mem_size: vk::VkDeviceSize,
    in_vram: bool,
    video_view: vk::VkImageView,
}

impl ImageAlloc {
    fn destroy(&mut self, ctx: &VkContext) {
        // SAFETY: handles belong to `ctx.device` and GPU work is idle before destruction.
        unsafe {
            if !self.video_view.is_null() {
                (ctx.dev_fn.destroy_image_view)(ctx.device, self.video_view, null());
                self.video_view = vk::VkImageView::NULL;
            }
            if !self.image.is_null() {
                (ctx.dev_fn.destroy_image)(ctx.device, self.image, null());
                self.image = vk::VkImage::NULL;
            }
        }
        ctx.free_memory_with_vram(self.mem, self.mem_size, self.in_vram);
        self.mem = vk::VkDeviceMemory::NULL;
        self.mem_size = 0;
        self.in_vram = false;
    }
}

#[derive(Clone, Copy, Default)]
struct PlaneViews {
    y: vk::VkImageView,
    uv: vk::VkImageView,
    aliased: bool,
}

impl PlaneViews {
    fn destroy(&mut self, ctx: &VkContext) {
        // SAFETY: views belong to `ctx.device` and are not in flight.
        unsafe {
            if !self.uv.is_null() && !self.aliased {
                (ctx.dev_fn.destroy_image_view)(ctx.device, self.uv, null());
            }
            if !self.y.is_null() {
                (ctx.dev_fn.destroy_image_view)(ctx.device, self.y, null());
            }
        }
        self.y = vk::VkImageView::NULL;
        self.uv = vk::VkImageView::NULL;
        self.aliased = false;
    }
}

struct AuxSurface {
    alloc: ImageAlloc,
    planes: PlaneViews,
    state: SurfaceSyncState,
    in_use: bool,
}

impl AuxSurface {
    fn destroy(&mut self, ctx: &VkContext) {
        self.planes.destroy(ctx);
        self.alloc.destroy(ctx);
    }
}

struct BitstreamBuf {
    buffer: vk::VkBuffer,
    mem: vk::VkDeviceMemory,
    buf_size: u64,
    mem_size: u64,
    in_vram: bool,
    mapped: *mut u8,
    host_coherent: bool,
}

// SAFETY: `BitstreamBuf` is owned by `VideoSession` on the decode thread; mapped host memory
// stays valid until `unmap_memory` / `free_memory` in `destroy`.
unsafe impl Send for BitstreamBuf {}

impl BitstreamBuf {
    fn destroy(&mut self, ctx: &VkContext) {
        // SAFETY: `self.buffer` and `self.mem` belong to `ctx.device` and decode queue is idle.
        unsafe {
            if !self.mapped.is_null() && !self.mem.is_null() {
                (ctx.dev_fn.unmap_memory)(ctx.device, self.mem);
                self.mapped = null_mut();
            }
            if !self.buffer.is_null() {
                (ctx.dev_fn.destroy_buffer)(ctx.device, self.buffer, null());
                self.buffer = vk::VkBuffer::NULL;
            }
        }
        ctx.free_memory_with_vram(self.mem, self.mem_size, self.in_vram);
        self.mem = vk::VkDeviceMemory::NULL;
        self.buf_size = 0;
        self.mem_size = 0;
        self.in_vram = false;
    }
}

struct FallbackCopyImage {
    alloc: ImageAlloc,
    planes: PlaneViews,
    is_single_plane: bool,
}

impl FallbackCopyImage {
    fn destroy(&mut self, ctx: &VkContext) {
        self.planes.destroy(ctx);
        self.alloc.destroy(ctx);
    }
}

enum DpbStorage {
    Separate(Vec<Option<ImageAlloc>>),
    Layered(ImageAlloc),
}

/// Live Vulkan Video decode session managing lazy per-slot DPB surfaces, lazy auxiliary
/// decode targets, bitstream upload buffer, command buffer, and Sync2 / QFOT state.
pub struct VideoSession {
    ctx: Arc<VkContext>,
    caps: SessionCaps,
    backed_extent: vk::VkExtent2D,
    dpb_slot_count: u32,
    dpb_video_usage: vk::VkFlags,
    dpb_compute_usage: vk::VkFlags,
    session: vk::VkVideoSessionKHR,
    session_mems: Vec<(vk::VkDeviceMemory, vk::VkDeviceSize, bool)>,
    dummy_params: vk::VkVideoSessionParametersKHR,
    dpb: DpbStorage,
    dpb_planes: Vec<Option<PlaneViews>>,
    dpb_states: Vec<SurfaceSyncState>,
    dpb_coded_extents: Vec<vk::VkExtent2D>,
    dpb_used_mask: u64,
    aux_dsts: Vec<AuxSurface>,
    bitstream: Option<BitstreamBuf>,
    bitstream_shrink: BitstreamShrinkTracker,
    fallback_copy: Option<FallbackCopyImage>,
    cmd_pool: vk::VkCommandPool,
    cmd_buf: vk::VkCommandBuffer,
    fence: vk::VkFence,
}

// SAFETY: `VideoSession` owns its Vulkan objects and is synchronized externally on the decode thread.
unsafe impl Send for VideoSession {}

impl VideoSession {
    /// Create a Vulkan Video decode session, bind session memory, allocate DPB images,
    /// and execute the mandatory initial `VK_VIDEO_CODING_CONTROL_RESET_BIT_KHR`.
    pub fn new(
        ctx: Arc<VkContext>,
        profile: VideoProfileSpec,
        coded_w: u32,
        coded_h: u32,
        dpb_slots: u32,
        max_active_refs: u32,
    ) -> Result<Self, String> {
        let caps = query_video_caps(&ctx, profile)?;
        if dpb_slots == 0 || dpb_slots > caps.max_dpb_slots || dpb_slots > 64 {
            return Err(format!(
                "requested dpb_slots={dpb_slots} outside 1..={} (cap=64)",
                caps.max_dpb_slots
            ));
        }

        let backed_w =
            align_up(coded_w.max(caps.min_coded_extent.width).max(16), caps.picture_access_granularity.width);
        let backed_h = align_up(
            coded_h.max(caps.min_coded_extent.height).max(16),
            caps.picture_access_granularity.height,
        );
        if backed_w > caps.max_coded_extent.width || backed_h > caps.max_coded_extent.height {
            return Err(format!(
                "coded extent {backed_w}x{backed_h} exceeds GPU max {}x{}",
                caps.max_coded_extent.width, caps.max_coded_extent.height
            ));
        }
        let backed_extent = vk::VkExtent2D { width: backed_w, height: backed_h };
        let active_refs = clamp_active_refs(max_active_refs, dpb_slots, caps.max_active_refs)?;
        let std_hdr_ver = caps.effective_profile.std_header_version();

        let create_session = ctx.dev_fn.create_video_session_khr.ok_or("missing vkCreateVideoSessionKHR")?;
        let get_reqs = ctx
            .dev_fn
            .get_video_session_memory_requirements_khr
            .ok_or("missing vkGetVideoSessionMemoryRequirementsKHR")?;
        let bind_mem =
            ctx.dev_fn.bind_video_session_memory_khr.ok_or("missing vkBindVideoSessionMemoryKHR")?;

        let mut session = vk::VkVideoSessionKHR::NULL;
        let session_flags = if ctx.ext.video_maintenance2 {
            vk::VK_VIDEO_SESSION_CREATE_INLINE_SESSION_PARAMETERS_BIT_KHR
        } else {
            0
        };
        with_vk_profile(&caps.effective_profile, |vk_prof| {
            let ci = vk::VkVideoSessionCreateInfoKHR {
                queue_family_index: ctx.decode_qf,
                flags: session_flags,
                p_video_profile: vk_prof,
                picture_format: caps.dst_format,
                max_coded_extent: backed_extent,
                reference_picture_format: caps.dpb_format,
                max_dpb_slots: dpb_slots,
                max_active_reference_pictures: active_refs,
                p_std_header_version: &raw const std_hdr_ver,
                ..Default::default()
            };
            // SAFETY: `ci -> vk_prof` and `std_hdr_ver` are valid on the stack.
            let r = unsafe { create_session(ctx.device, &raw const ci, null(), &raw mut session) };
            vk::vk_ok(r).map_err(|e| format!("vkCreateVideoSessionKHR: {}", vk::vk_result_name(e)))
        })?;

        let dpb_video_usage = if caps.use_distinct {
            vk::VK_IMAGE_USAGE_VIDEO_DECODE_DPB_BIT_KHR
        } else {
            vk::VK_IMAGE_USAGE_VIDEO_DECODE_DPB_BIT_KHR | vk::VK_IMAGE_USAGE_VIDEO_DECODE_DST_BIT_KHR
        };
        let dpb_compute_usage = if caps.use_distinct {
            0
        } else if caps.dpb_supports_sampled {
            vk::VK_IMAGE_USAGE_SAMPLED_BIT
        } else {
            vk::VK_IMAGE_USAGE_TRANSFER_SRC_BIT
        };

        let mut this = Self {
            ctx: Arc::clone(&ctx),
            caps,
            backed_extent,
            dpb_slot_count: dpb_slots,
            dpb_video_usage,
            dpb_compute_usage,
            session,
            session_mems: Vec::new(),
            dummy_params: vk::VkVideoSessionParametersKHR::NULL,
            dpb: DpbStorage::Separate(Vec::new()),
            dpb_planes: Vec::new(),
            dpb_states: vec![SurfaceSyncState::Undefined; dpb_slots as usize],
            dpb_coded_extents: vec![vk::VkExtent2D { width: coded_w, height: coded_h }; dpb_slots as usize],
            dpb_used_mask: 0,
            aux_dsts: Vec::new(),
            bitstream: None,
            bitstream_shrink: BitstreamShrinkTracker::default(),
            fallback_copy: None,
            cmd_pool: vk::VkCommandPool::NULL,
            cmd_buf: vk::VkCommandBuffer::NULL,
            fence: vk::VkFence::NULL,
        };

        let mut req_count = 0u32;
        // SAFETY: live session and valid count out-pointer.
        let r = unsafe { get_reqs(ctx.device, session, &raw mut req_count, null_mut()) };
        vk::vk_ok(r).map_err(|e| {
            format!("vkGetVideoSessionMemoryRequirementsKHR count: {}", vk::vk_result_name(e))
        })?;
        if req_count > 0 {
            let mut reqs = vec![vk::VkVideoSessionMemoryRequirementsKHR::default(); req_count as usize];
            // SAFETY: `reqs` has `req_count` entries.
            let r = unsafe { get_reqs(ctx.device, session, &raw mut req_count, reqs.as_mut_ptr()) };
            if r != vk::VK_SUCCESS && r != vk::VK_INCOMPLETE {
                return Err(format!("vkGetVideoSessionMemoryRequirementsKHR: {}", vk::vk_result_name(r)));
            }
            reqs.truncate(req_count as usize);

            let mut resolved_reqs = Vec::with_capacity(reqs.len());
            for req in &reqs {
                let size = req.memory_requirements.size.max(1);
                let mem_type = ctx
                    .find_memory_type(
                        req.memory_requirements.memory_type_bits,
                        0,
                        vk::VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,
                    )
                    .ok_or_else(|| {
                        format!(
                            "no memory type for video session bind index {} (bits=0x{:x})",
                            req.memory_bind_index, req.memory_requirements.memory_type_bits
                        )
                    })?;
                resolved_reqs.push(SessionMemReq {
                    bind_index: req.memory_bind_index,
                    memory_type_index: mem_type,
                    size,
                    alignment: req.memory_requirements.alignment.max(1),
                });
            }

            let (slab_plans, bind_plans) = plan_session_memory_suballoc(&resolved_reqs);
            this.session_mems.reserve(slab_plans.len());
            for slab in &slab_plans {
                let in_vram = ctx.is_memory_device_local(slab.memory_type_index);
                let alloc_info = vk::VkMemoryAllocateInfo {
                    allocation_size: slab.total_size,
                    memory_type_index: slab.memory_type_index,
                    ..Default::default()
                };
                let mem = ctx.alloc_memory(&alloc_info)?;
                this.session_mems.push((mem, slab.total_size, in_vram));
            }
            let binds: Vec<vk::VkBindVideoSessionMemoryInfoKHR> = bind_plans
                .iter()
                .map(|b| vk::VkBindVideoSessionMemoryInfoKHR {
                    memory_bind_index: b.bind_index,
                    memory: this.session_mems[b.slab_index].0,
                    memory_offset: b.offset,
                    memory_size: b.size,
                    ..Default::default()
                })
                .collect();
            // SAFETY: `binds` references live slab allocations at aligned non-overlapping offsets.
            let r = unsafe { bind_mem(ctx.device, session, binds.len() as u32, binds.as_ptr()) };
            vk::vk_ok(r).map_err(|e| format!("vkBindVideoSessionMemoryKHR: {}", vk::vk_result_name(e)))?;
        }

        let pool_ci = vk::VkCommandPoolCreateInfo {
            flags: vk::VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT
                | vk::VK_COMMAND_POOL_CREATE_TRANSIENT_BIT,
            queue_family_index: ctx.decode_qf,
            ..Default::default()
        };
        // SAFETY: live device and valid `pool_ci`.
        let r = unsafe {
            (ctx.dev_fn.create_command_pool)(ctx.device, &raw const pool_ci, null(), &raw mut this.cmd_pool)
        };
        vk::vk_ok(r).map_err(|e| format!("vkCreateCommandPool (decode): {}", vk::vk_result_name(e)))?;

        let cb_ai = vk::VkCommandBufferAllocateInfo {
            command_pool: this.cmd_pool,
            level: vk::VK_COMMAND_BUFFER_LEVEL_PRIMARY,
            command_buffer_count: 1,
            ..Default::default()
        };
        // SAFETY: live command pool.
        let r = unsafe {
            (ctx.dev_fn.allocate_command_buffers)(ctx.device, &raw const cb_ai, &raw mut this.cmd_buf)
        };
        vk::vk_ok(r).map_err(|e| format!("vkAllocateCommandBuffers (decode): {}", vk::vk_result_name(e)))?;

        let fence_ci = vk::VkFenceCreateInfo::default();
        // SAFETY: live device.
        let r = unsafe {
            (ctx.dev_fn.create_fence)(ctx.device, &raw const fence_ci, null(), &raw mut this.fence)
        };
        vk::vk_ok(r).map_err(|e| format!("vkCreateFence (decode): {}", vk::vk_result_name(e)))?;

        if caps.use_layered_dpb {
            let alloc = create_video_image(
                &ctx,
                &caps.effective_profile,
                caps.dpb_format,
                backed_extent,
                dpb_slots,
                dpb_video_usage,
                dpb_compute_usage,
            )?;
            let img = alloc.image;
            this.dpb = DpbStorage::Layered(alloc);
            if !caps.use_distinct && caps.dpb_supports_sampled {
                for layer in 0..dpb_slots {
                    this.dpb_planes.push(Some(create_plane_views(&ctx, img, caps.dpb_format, layer)?));
                }
            }
        } else {
            // Separate DPB slots are allocated lazily on first decode targeting each slot,
            // so streams with small actual DPB depth never pay VRAM for unused upper slots.
            this.dpb = DpbStorage::Separate((0..dpb_slots).map(|_| None).collect());
            if !caps.use_distinct && caps.dpb_supports_sampled {
                this.dpb_planes = vec![None; dpb_slots as usize];
            }
        }

        if !ctx.ext.video_maintenance2 {
            this.dummy_params =
                create_dummy_session_params(&ctx, session, &caps.effective_profile, backed_extent)?;
        }

        // VUID-07011: mandatory RESET_BIT control before first decode.
        this.reset_coding(None)?;
        Ok(this)
    }

    /// Borrow the owning shared [`VkContext`].
    #[inline]
    pub fn ctx(&self) -> &Arc<VkContext> {
        &self.ctx
    }

    /// Underlying `VkVideoSessionKHR` handle.
    #[inline]
    pub fn handle(&self) -> vk::VkVideoSessionKHR {
        self.session
    }

    /// Queried session capabilities and chosen DPB/output strategy.
    #[inline]
    pub fn caps(&self) -> &SessionCaps {
        &self.caps
    }

    /// Effective Vulkan Video profile active on this session.
    #[inline]
    pub fn profile(&self) -> VideoProfileSpec {
        self.caps.effective_profile
    }

    /// Aligned coded extent backing the session's DPB and auxiliary surfaces.
    #[inline]
    pub fn backed_extent(&self) -> vk::VkExtent2D {
        self.backed_extent
    }

    /// Number of allocated DPB slots (`1..=64`).
    #[inline]
    pub fn dpb_slot_count(&self) -> u32 {
        self.dpb_slot_count
    }

    /// Total `DEVICE_LOCAL` `VkDeviceMemory` bytes currently allocated by this session
    /// (video session bindings, allocated DPB images, auxiliary decode targets, bitstream
    /// staging buffer if `DEVICE_LOCAL`, and any non-sampleable fallback copy image).
    pub fn vram_bytes(&self) -> u64 {
        let session_bytes: u64 =
            self.session_mems.iter().filter(|&&(_, _, in_vram)| in_vram).map(|&(_, sz, _)| sz).sum();
        let dpb_bytes: u64 = match &self.dpb {
            DpbStorage::Separate(v) => v.iter().flatten().filter(|a| a.in_vram).map(|a| a.mem_size).sum(),
            DpbStorage::Layered(a) => {
                if a.in_vram {
                    a.mem_size
                } else {
                    0
                }
            }
        };
        let aux_bytes: u64 = self.aux_dsts.iter().filter(|a| a.alloc.in_vram).map(|a| a.alloc.mem_size).sum();
        let bs_bytes: u64 = self.bitstream.as_ref().filter(|b| b.in_vram).map_or(0, |b| b.mem_size);
        let fc_bytes: u64 =
            self.fallback_copy.as_ref().filter(|f| f.alloc.in_vram).map_or(0, |f| f.alloc.mem_size);
        session_bytes
            .saturating_add(dpb_bytes)
            .saturating_add(aux_bytes)
            .saturating_add(bs_bytes)
            .saturating_add(fc_bytes)
    }

    /// Whether a decode needs an `AuxDst` target (`true` on DISTINCT GPUs or when
    /// `force_distinct` is set, e.g. AV1 `apply_grain = true`).
    #[inline]
    pub fn needs_aux_dst(&self, force_distinct: bool) -> bool {
        self.caps.use_distinct || force_distinct
    }

    /// Convenience bitmask DPB slot allocator (optional; codecs may also manage slot
    /// indices `0..dpb_slot_count` directly).
    pub fn alloc_dpb_slot(&mut self) -> Option<u32> {
        for s in 0..self.dpb_slot_count {
            if (self.dpb_used_mask & (1u64 << s)) == 0 {
                self.dpb_used_mask |= 1u64 << s;
                return Some(s);
            }
        }
        None
    }

    /// Release a slot previously acquired with [`Self::alloc_dpb_slot`].
    pub fn free_dpb_slot(&mut self, slot: u32) {
        if slot < self.dpb_slot_count {
            self.dpb_used_mask &= !(1u64 << slot);
        }
    }

    /// Clear all bitmask DPB reservations (e.g. on reset/seek).
    pub fn clear_dpb_slot_reservations(&mut self) {
        self.dpb_used_mask = 0;
    }

    /// Lazily allocate or reuse an auxiliary decode dst surface (`AuxDst`).
    pub fn alloc_aux_dst(&mut self) -> Result<u32, String> {
        for (i, aux) in self.aux_dsts.iter_mut().enumerate() {
            if !aux.in_use {
                aux.in_use = true;
                return Ok(i as u32);
            }
        }
        let compute_usage = if self.caps.dst_supports_sampled {
            vk::VK_IMAGE_USAGE_SAMPLED_BIT
        } else {
            vk::VK_IMAGE_USAGE_TRANSFER_SRC_BIT
        };
        let mut alloc = create_video_image(
            &self.ctx,
            &self.caps.effective_profile,
            self.caps.dst_format,
            self.backed_extent,
            1,
            vk::VK_IMAGE_USAGE_VIDEO_DECODE_DST_BIT_KHR,
            compute_usage,
        )?;
        let planes = if self.caps.dst_supports_sampled {
            match create_plane_views(&self.ctx, alloc.image, self.caps.dst_format, 0) {
                Ok(p) => p,
                Err(err) => {
                    alloc.destroy(&self.ctx);
                    return Err(err);
                }
            }
        } else {
            PlaneViews::default()
        };
        let idx = self.aux_dsts.len() as u32;
        self.aux_dsts.push(AuxSurface { alloc, planes, state: SurfaceSyncState::Undefined, in_use: true });
        Ok(idx)
    }

    /// Return an `AuxDst` surface to the free pool once no longer needed for display.
    pub fn free_aux_dst(&mut self, aux: u32) {
        if let Some(slot) = self.aux_dsts.get_mut(aux as usize) {
            slot.in_use = false;
        }
    }

    /// Mark all `AuxDst` slots free (e.g. on seek/reset).
    pub fn clear_aux_dsts_in_use(&mut self) {
        for aux in &mut self.aux_dsts {
            aux.in_use = false;
        }
    }

    /// Free transient bitstream staging, unused trailing `AuxDst` surfaces, and fallback
    /// copy image during soft idle while keeping `VkVideoSessionKHR` and DPB slots intact.
    pub fn trim_idle(&mut self) {
        if let Some(mut bs) = self.bitstream.take() {
            bs.destroy(&self.ctx);
        }
        self.bitstream_shrink.reset();
        if let Some(mut fc) = self.fallback_copy.take() {
            fc.destroy(&self.ctx);
        }
        while let Some(last) = self.aux_dsts.last() {
            if last.in_use {
                break;
            }
            if let Some(mut popped) = self.aux_dsts.pop() {
                popped.destroy(&self.ctx);
            }
        }
    }

    /// Create a `VkVideoSessionParametersKHR` chaining `codec_create_info_p_next`.
    pub fn create_session_params(
        &self,
        codec_create_info_p_next: *const c_void,
        template: vk::VkVideoSessionParametersKHR,
    ) -> Result<vk::VkVideoSessionParametersKHR, String> {
        let create_fn = self
            .ctx
            .dev_fn
            .create_video_session_parameters_khr
            .ok_or("missing vkCreateVideoSessionParametersKHR")?;
        let ci = vk::VkVideoSessionParametersCreateInfoKHR {
            p_next: codec_create_info_p_next,
            video_session_parameters_template: template,
            video_session: self.session,
            ..Default::default()
        };
        let mut out = vk::VkVideoSessionParametersKHR::NULL;
        // SAFETY: `self.session` is live and `codec_create_info_p_next` is caller-provided valid chain.
        let r = unsafe { create_fn(self.ctx.device, &raw const ci, null(), &raw mut out) };
        vk::vk_ok(r).map_err(|e| format!("vkCreateVideoSessionParametersKHR: {}", vk::vk_result_name(e)))?;
        Ok(out)
    }

    /// Update an existing `VkVideoSessionParametersKHR` with additional SPS/PPS/VPS entries.
    pub fn update_session_params(
        &self,
        params: vk::VkVideoSessionParametersKHR,
        update_sequence_count: u32,
        codec_add_info_p_next: *const c_void,
    ) -> Result<(), String> {
        let update_fn = self
            .ctx
            .dev_fn
            .update_video_session_parameters_khr
            .ok_or("missing vkUpdateVideoSessionParametersKHR")?;
        let info = vk::VkVideoSessionParametersUpdateInfoKHR {
            p_next: codec_add_info_p_next,
            update_sequence_count,
            ..Default::default()
        };
        // SAFETY: `params` is live and `codec_add_info_p_next` is caller-provided valid chain.
        let r = unsafe { update_fn(self.ctx.device, params, &raw const info) };
        vk::vk_ok(r).map_err(|e| format!("vkUpdateVideoSessionParametersKHR: {}", vk::vk_result_name(e)))
    }

    /// Destroy a `VkVideoSessionParametersKHR` created via [`Self::create_session_params`].
    pub fn destroy_session_params(&self, params: vk::VkVideoSessionParametersKHR) {
        if params.is_null() {
            return;
        }
        if let Some(destroy_fn) = self.ctx.dev_fn.destroy_video_session_parameters_khr {
            // SAFETY: `params` belongs to `self.ctx.device` and is no longer referenced in flight.
            unsafe { destroy_fn(self.ctx.device, params, null()) };
        }
    }

    /// Issue `VK_VIDEO_CODING_CONTROL_RESET_BIT_KHR` on the decode queue and wait for completion.
    pub fn reset_coding(&mut self, params: Option<vk::VkVideoSessionParametersKHR>) -> Result<(), String> {
        let begin_video =
            self.ctx.dev_fn.cmd_begin_video_coding_khr.ok_or("missing vkCmdBeginVideoCodingKHR")?;
        let ctrl_video =
            self.ctx.dev_fn.cmd_control_video_coding_khr.ok_or("missing vkCmdControlVideoCodingKHR")?;
        let end_video = self.ctx.dev_fn.cmd_end_video_coding_khr.ok_or("missing vkCmdEndVideoCodingKHR")?;

        let bound_params = params.unwrap_or(self.dummy_params);

        self.begin_decode_cmd()?;
        let begin_info = vk::VkVideoBeginCodingInfoKHR {
            video_session: self.session,
            video_session_parameters: bound_params,
            ..Default::default()
        };
        let ctrl_info = vk::VkVideoCodingControlInfoKHR {
            flags: vk::VK_VIDEO_CODING_CONTROL_RESET_BIT_KHR,
            ..Default::default()
        };
        let end_info = vk::VkVideoEndCodingInfoKHR::default();
        // SAFETY: `self.cmd_buf` is recording on `decode_qf`; all infos live on stack.
        unsafe {
            begin_video(self.cmd_buf, &raw const begin_info);
            ctrl_video(self.cmd_buf, &raw const ctrl_info);
            end_video(self.cmd_buf, &raw const end_info);
        }
        self.submit_decode_cmd_and_wait()
    }

    /// Upload `submit.bitstream`, transition reference/setup/dst barriers, record
    /// `BeginVideoCoding -> DecodeVideo -> EndVideoCoding` (plus `AuxDst` QFOT release),
    /// submit on `decode_queue`, and wait on the decode fence.
    pub fn decode_picture(&mut self, submit: &DecodeSubmit<'_>) -> Result<DisplayTarget, String> {
        if submit.setup_slot >= self.dpb_slot_count {
            return Err(format!(
                "setup_slot {} >= dpb_slot_count {}",
                submit.setup_slot, self.dpb_slot_count
            ));
        }
        if submit.bitstream.is_empty() {
            return Err("empty bitstream submitted to decode_picture".to_owned());
        }
        if let Some(aux_idx) = submit.aux_dst
            && (aux_idx as usize) >= self.aux_dsts.len()
        {
            return Err(format!("invalid aux_dst index {aux_idx}"));
        }
        if submit.aux_dst.is_none() && self.caps.use_distinct {
            return Err("DISTINCT decode session requires aux_dst to be Some".to_owned());
        }

        let begin_video =
            self.ctx.dev_fn.cmd_begin_video_coding_khr.ok_or("missing vkCmdBeginVideoCodingKHR")?;
        let decode_video = self.ctx.dev_fn.cmd_decode_video_khr.ok_or("missing vkCmdDecodeVideoKHR")?;
        let end_video = self.ctx.dev_fn.cmd_end_video_coding_khr.ok_or("missing vkCmdEndVideoCodingKHR")?;

        let (src_buffer, aligned_range) = self.upload_bitstream(submit.bitstream)?;
        self.ensure_dpb_slot(submit.setup_slot)?;

        // Pre-validate every reference slot before mutating `self.dpb_states` so an invalid
        // or unallocated reference never leaves partial sync-state transitions behind.
        for r in submit.refs {
            if r.slot_index >= self.dpb_slot_count {
                return Err(format!("ref slot {} >= dpb_slot_count {}", r.slot_index, self.dpb_slot_count));
            }
            let _ = self.dpb_image_and_layer(r.slot_index)?;
        }

        let mut pre_barriers: Vec<vk::VkImageMemoryBarrier2> = Vec::with_capacity(submit.refs.len() + 2);
        let decode_qf = self.ctx.decode_qf;
        let compute_qf = self.ctx.compute_qf;

        let mut setup_in_refs = false;
        let mut ref_resources: Vec<vk::VkVideoPictureResourceInfoKHR> = Vec::with_capacity(submit.refs.len());

        for r in submit.refs {
            if r.slot_index == submit.setup_slot {
                setup_in_refs = true;
            }
            let (img, layer) = self.dpb_image_and_layer(r.slot_index)?;
            let is_write = r.slot_index == submit.setup_slot;
            if let Some(spec) = plan_decode_dpb_barrier(
                &mut self.dpb_states[r.slot_index as usize],
                is_write,
                decode_qf,
                compute_qf,
            ) {
                pre_barriers.push(spec.into_vk(img, layer));
            }
            let ext = if r.coded_extent.width > 0 && r.coded_extent.height > 0 {
                r.coded_extent
            } else {
                self.dpb_coded_extents[r.slot_index as usize]
            };
            ref_resources.push(self.dpb_picture_resource(r.slot_index, ext)?);
        }

        if !setup_in_refs {
            let (img, layer) = self.dpb_image_and_layer(submit.setup_slot)?;
            if let Some(spec) = plan_decode_dpb_barrier(
                &mut self.dpb_states[submit.setup_slot as usize],
                true,
                decode_qf,
                compute_qf,
            ) {
                pre_barriers.push(spec.into_vk(img, layer));
            }
        }

        let setup_res = self.dpb_picture_resource(submit.setup_slot, submit.coded_extent)?;
        self.dpb_coded_extents[submit.setup_slot as usize] = submit.coded_extent;

        let dst_res = if let Some(aux_idx) = submit.aux_dst {
            let aux = &mut self.aux_dsts[aux_idx as usize];
            pre_barriers.push(
                BarrierSpec {
                    src_stage: vk::VK_PIPELINE_STAGE_2_NONE,
                    src_access: vk::VK_ACCESS_2_NONE,
                    dst_stage: vk::VK_PIPELINE_STAGE_2_VIDEO_DECODE_BIT_KHR,
                    dst_access: vk::VK_ACCESS_2_VIDEO_DECODE_WRITE_BIT_KHR,
                    old_layout: vk::VK_IMAGE_LAYOUT_UNDEFINED,
                    new_layout: vk::VK_IMAGE_LAYOUT_VIDEO_DECODE_DST_KHR,
                    src_qf: vk::VK_QUEUE_FAMILY_IGNORED,
                    dst_qf: vk::VK_QUEUE_FAMILY_IGNORED,
                }
                .into_vk(aux.alloc.image, 0),
            );
            aux.state = SurfaceSyncState::OwnedByDecode(vk::VK_IMAGE_LAYOUT_VIDEO_DECODE_DST_KHR);
            vk::VkVideoPictureResourceInfoKHR {
                coded_offset: vk::VkOffset2D { x: 0, y: 0 },
                coded_extent: submit.coded_extent,
                base_array_layer: 0,
                image_view_binding: aux.alloc.video_view,
                ..Default::default()
            }
        } else {
            setup_res
        };

        let mut begin_slots: Vec<vk::VkVideoReferenceSlotInfoKHR> =
            Vec::with_capacity(submit.refs.len() + usize::from(!setup_in_refs));
        let mut decode_ref_slots: Vec<vk::VkVideoReferenceSlotInfoKHR> =
            Vec::with_capacity(submit.refs.len());

        for (i, r) in submit.refs.iter().enumerate() {
            let p_res: *const vk::VkVideoPictureResourceInfoKHR = &raw const ref_resources[i];
            begin_slots.push(vk::VkVideoReferenceSlotInfoKHR {
                p_next: null(),
                slot_index: r.slot_index as i32,
                p_picture_resource: p_res,
                ..Default::default()
            });
            decode_ref_slots.push(vk::VkVideoReferenceSlotInfoKHR {
                p_next: r.dpb_slot_info_p_next,
                slot_index: r.slot_index as i32,
                p_picture_resource: p_res,
                ..Default::default()
            });
        }
        if !setup_in_refs {
            begin_slots.push(vk::VkVideoReferenceSlotInfoKHR {
                p_next: null(),
                slot_index: -1,
                p_picture_resource: &raw const setup_res,
                ..Default::default()
            });
        }

        let setup_ref_slot = vk::VkVideoReferenceSlotInfoKHR {
            p_next: submit.setup_dpb_slot_info_p_next,
            slot_index: submit.setup_slot as i32,
            p_picture_resource: &raw const setup_res,
            ..Default::default()
        };

        let begin_info = vk::VkVideoBeginCodingInfoKHR {
            video_session: self.session,
            video_session_parameters: submit.session_params,
            reference_slot_count: begin_slots.len() as u32,
            p_reference_slots: if begin_slots.is_empty() { null() } else { begin_slots.as_ptr() },
            ..Default::default()
        };
        let decode_info = vk::VkVideoDecodeInfoKHR {
            p_next: submit.picture_info_p_next,
            src_buffer,
            src_buffer_offset: 0,
            src_buffer_range: aligned_range,
            dst_picture_resource: dst_res,
            p_setup_reference_slot: &raw const setup_ref_slot,
            reference_slot_count: decode_ref_slots.len() as u32,
            p_reference_slots: if decode_ref_slots.is_empty() { null() } else { decode_ref_slots.as_ptr() },
            ..Default::default()
        };
        let end_info = vk::VkVideoEndCodingInfoKHR::default();

        self.begin_decode_cmd()?;
        if !pre_barriers.is_empty() {
            let dep = vk::VkDependencyInfo {
                image_memory_barrier_count: pre_barriers.len() as u32,
                p_image_memory_barriers: pre_barriers.as_ptr(),
                ..Default::default()
            };
            // SAFETY: `self.cmd_buf` is recording; `pre_barriers` lives for the call.
            unsafe { (self.ctx.dev_fn.cmd_pipeline_barrier2)(self.cmd_buf, &raw const dep) };
        }
        // SAFETY: `self.cmd_buf` is recording on `decode_qf`; all structs/slices stay alive.
        unsafe {
            begin_video(self.cmd_buf, &raw const begin_info);
            decode_video(self.cmd_buf, &raw const decode_info);
            end_video(self.cmd_buf, &raw const end_info);
        }

        if let Some(aux_idx) = submit.aux_dst {
            let aux = &mut self.aux_dsts[aux_idx as usize];
            let post = plan_aux_post_decode_barrier(
                &mut aux.state,
                self.caps.dst_supports_sampled,
                decode_qf,
                compute_qf,
            )
            .into_vk(aux.alloc.image, 0);
            let dep = vk::VkDependencyInfo {
                image_memory_barrier_count: 1,
                p_image_memory_barriers: &raw const post,
                ..Default::default()
            };
            // SAFETY: `self.cmd_buf` is recording; `post` lives on stack.
            unsafe { (self.ctx.dev_fn.cmd_pipeline_barrier2)(self.cmd_buf, &raw const dep) };
        }

        self.submit_decode_cmd_and_wait()?;

        Ok(match submit.aux_dst {
            Some(aux_idx) => DisplayTarget::AuxDst(aux_idx),
            None => DisplayTarget::DpbSlot(submit.setup_slot),
        })
    }

    /// Prepare `target` to be sampled by [`super::compute::ComputePipeline`].
    ///
    /// For COINCIDE DPB slots across distinct queue families, emits the required
    /// `decode_qf -> compute_qf` release barrier on `decode_queue` and waits for completion
    /// before returning the compute-side acquire and return-release barriers.
    pub fn prepare_for_compute(&mut self, target: DisplayTarget) -> Result<ComputeReadInfo, String> {
        let decode_qf = self.ctx.decode_qf;
        let compute_qf = self.ctx.compute_qf;

        let (image, layer, direct_sampled, is_dpb, direct_views, cur_state) = match target {
            DisplayTarget::DpbSlot(slot) => {
                if slot >= self.dpb_slot_count {
                    return Err(format!("invalid DpbSlot({slot})"));
                }
                if self.caps.use_distinct {
                    return Err(format!("cannot display DpbSlot({slot}) in DISTINCT mode (use AuxDst)"));
                }
                let (img, base_layer) = self.dpb_image_and_layer(slot)?;
                let sampled = self.caps.dpb_supports_sampled;
                let views = if sampled {
                    self.dpb_planes[slot as usize]
                        .ok_or_else(|| format!("DPB slot {slot} plane views not allocated"))?
                } else {
                    PlaneViews::default()
                };
                (img, base_layer, sampled, true, views, self.dpb_states[slot as usize])
            }
            DisplayTarget::AuxDst(aux_idx) => {
                let aux = self
                    .aux_dsts
                    .get(aux_idx as usize)
                    .ok_or_else(|| format!("invalid AuxDst({aux_idx})"))?;
                (aux.alloc.image, 0, self.caps.dst_supports_sampled, false, aux.planes, aux.state)
            }
        };

        if !direct_sampled {
            let fmt = if is_dpb { self.caps.dpb_format } else { self.caps.dst_format };
            let _ = self.ensure_fallback_copy_image(fmt)?;
        }

        let mut next_state = cur_state;
        let plan = plan_compute_handoff(&mut next_state, is_dpb, direct_sampled, decode_qf, compute_qf);

        let mut dec_bars = [vk::VkImageMemoryBarrier2::default(); 2];
        let mut dec_count = 0usize;
        for b in plan.decode_barriers.into_iter().flatten() {
            dec_bars[dec_count] = b.into_vk(image, layer);
            dec_count += 1;
        }
        if dec_count > 0 {
            self.begin_decode_cmd()?;
            let dep = vk::VkDependencyInfo {
                image_memory_barrier_count: dec_count as u32,
                p_image_memory_barriers: dec_bars.as_ptr(),
                ..Default::default()
            };
            // SAFETY: `self.cmd_buf` is recording on `decode_qf`; `dec_bars` lives on stack.
            unsafe { (self.ctx.dev_fn.cmd_pipeline_barrier2)(self.cmd_buf, &raw const dep) };
            self.submit_decode_cmd_and_wait()?;
        }

        match target {
            DisplayTarget::DpbSlot(slot) => self.dpb_states[slot as usize] = next_state,
            DisplayTarget::AuxDst(aux_idx) => self.aux_dsts[aux_idx as usize].state = next_state,
        }

        let acquire_barrier = plan.compute_acquire.map(|b| b.into_vk(image, layer));
        let release_barrier = plan.compute_release.map(|b| b.into_vk(image, layer));

        if direct_sampled {
            Ok(ComputeReadInfo {
                y_view: direct_views.y,
                uv_view: direct_views.uv,
                acquire_barrier,
                release_barrier,
                staging_copy: None,
            })
        } else {
            let (sub_x, sub_y) = self.caps.effective_profile.subsampling_divisors();
            let extent = self.backed_extent;
            let fc = self.fallback_copy.as_ref().unwrap();
            Ok(ComputeReadInfo {
                y_view: fc.planes.y,
                uv_view: fc.planes.uv,
                acquire_barrier,
                release_barrier,
                staging_copy: Some(StagingCopyInfo {
                    src_image: image,
                    src_layer: layer,
                    dst_image: fc.alloc.image,
                    extent,
                    sub_x,
                    sub_y,
                    is_single_plane: fc.is_single_plane,
                }),
            })
        }
    }

    fn ensure_fallback_copy_image(&mut self, format: vk::VkFormat) -> Result<&FallbackCopyImage, String> {
        if self.fallback_copy.is_none() {
            let (_, _, is_single_plane) = plane_view_formats(format)?;
            let mut alloc = create_plain_optimal_image(
                &self.ctx,
                format,
                self.backed_extent,
                vk::VK_IMAGE_USAGE_TRANSFER_DST_BIT | vk::VK_IMAGE_USAGE_SAMPLED_BIT,
                vk::VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT | vk::VK_IMAGE_CREATE_EXTENDED_USAGE_BIT,
            )?;
            let planes = match create_plane_views(&self.ctx, alloc.image, format, 0) {
                Ok(p) => p,
                Err(err) => {
                    alloc.destroy(&self.ctx);
                    return Err(err);
                }
            };
            self.fallback_copy = Some(FallbackCopyImage { alloc, planes, is_single_plane });
        }
        Ok(self.fallback_copy.as_ref().unwrap())
    }

    fn ensure_dpb_slot(&mut self, slot: u32) -> Result<(), String> {
        let idx = slot as usize;
        if let DpbStorage::Separate(slots) = &mut self.dpb {
            if idx >= slots.len() {
                return Err(format!("dpb slot {slot} >= dpb_slot_count {}", self.dpb_slot_count));
            }
            if slots[idx].is_none() {
                let mut alloc = create_video_image(
                    &self.ctx,
                    &self.caps.effective_profile,
                    self.caps.dpb_format,
                    self.backed_extent,
                    1,
                    self.dpb_video_usage,
                    self.dpb_compute_usage,
                )?;
                if !self.caps.use_distinct && self.caps.dpb_supports_sampled {
                    match create_plane_views(&self.ctx, alloc.image, self.caps.dpb_format, 0) {
                        Ok(pv) => self.dpb_planes[idx] = Some(pv),
                        Err(err) => {
                            alloc.destroy(&self.ctx);
                            return Err(err);
                        }
                    }
                }
                slots[idx] = Some(alloc);
            }
        }
        Ok(())
    }

    fn dpb_image_and_layer(&self, slot: u32) -> Result<(vk::VkImage, u32), String> {
        match &self.dpb {
            DpbStorage::Separate(v) => v
                .get(slot as usize)
                .and_then(|opt| opt.as_ref())
                .map(|a| (a.image, 0))
                .ok_or_else(|| format!("DPB slot {slot} is not allocated")),
            DpbStorage::Layered(a) => Ok((a.image, slot)),
        }
    }

    fn dpb_picture_resource(
        &self,
        slot: u32,
        coded_extent: vk::VkExtent2D,
    ) -> Result<vk::VkVideoPictureResourceInfoKHR, String> {
        let (view, base_array_layer) = match &self.dpb {
            DpbStorage::Separate(v) => v
                .get(slot as usize)
                .and_then(|opt| opt.as_ref())
                .map(|a| (a.video_view, 0))
                .ok_or_else(|| format!("DPB slot {slot} is not allocated"))?,
            DpbStorage::Layered(a) => (a.video_view, slot),
        };
        Ok(vk::VkVideoPictureResourceInfoKHR {
            coded_offset: vk::VkOffset2D { x: 0, y: 0 },
            coded_extent,
            base_array_layer,
            image_view_binding: view,
            ..Default::default()
        })
    }

    fn upload_bitstream(&mut self, data: &[u8]) -> Result<(vk::VkBuffer, u64), String> {
        let aligned_range = align_up_u64(data.len() as u64, self.caps.min_bitstream_size_align);
        let cur_buf_size = self.bitstream.as_ref().map(|b| b.buf_size);
        if let Some((new_cap, required)) = plan_bitstream_resize(
            cur_buf_size,
            aligned_range,
            self.caps.min_bitstream_size_align,
            &mut self.bitstream_shrink,
        ) {
            if required {
                if let Some(mut old) = self.bitstream.take() {
                    old.destroy(&self.ctx);
                }
                self.bitstream =
                    Some(create_bitstream_buffer(&self.ctx, &self.caps.effective_profile, new_cap)?);
            } else if let Ok(shrunk) =
                create_bitstream_buffer(&self.ctx, &self.caps.effective_profile, new_cap)
                && let Some(mut old) = self.bitstream.replace(shrunk)
            {
                old.destroy(&self.ctx);
            }
        }
        let bs = self.bitstream.as_mut().unwrap();
        // SAFETY: `bs.mapped` is persistently mapped for `bs.mem_size >= bs.buf_size >= aligned_range >= data.len()`.
        unsafe {
            std::ptr::copy_nonoverlapping(data.as_ptr(), bs.mapped, data.len());
            let pad = (aligned_range as usize).saturating_sub(data.len());
            if pad > 0 {
                std::ptr::write_bytes(bs.mapped.add(data.len()), 0, pad);
            }
        }
        if !bs.host_coherent {
            let flush_size =
                align_up_u64(aligned_range, self.ctx.limits.non_coherent_atom_size.max(1)).min(bs.mem_size);
            let range =
                vk::VkMappedMemoryRange { memory: bs.mem, offset: 0, size: flush_size, ..Default::default() };
            // SAFETY: `bs.mem` is mapped and `[0, flush_size)` is atom-aligned (or whole size).
            let r =
                unsafe { (self.ctx.dev_fn.flush_mapped_memory_ranges)(self.ctx.device, 1, &raw const range) };
            vk::vk_ok(r)
                .map_err(|e| format!("vkFlushMappedMemoryRanges (bitstream): {}", vk::vk_result_name(e)))?;
        }
        Ok((bs.buffer, aligned_range))
    }

    fn begin_decode_cmd(&self) -> Result<(), String> {
        // SAFETY: prior decode submit already waited on `self.fence`, so `self.cmd_buf` is idle.
        let r = unsafe { (self.ctx.dev_fn.reset_command_buffer)(self.cmd_buf, 0) };
        vk::vk_ok(r).map_err(|e| format!("vkResetCommandBuffer (decode): {}", vk::vk_result_name(e)))?;
        let bi = vk::VkCommandBufferBeginInfo {
            flags: vk::VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
            ..Default::default()
        };
        // SAFETY: `self.cmd_buf` was just reset.
        let r = unsafe { (self.ctx.dev_fn.begin_command_buffer)(self.cmd_buf, &raw const bi) };
        vk::vk_ok(r).map_err(|e| format!("vkBeginCommandBuffer (decode): {}", vk::vk_result_name(e)))
    }

    fn submit_decode_cmd_and_wait(&self) -> Result<(), String> {
        // SAFETY: `self.cmd_buf` is in recording state.
        let r = unsafe { (self.ctx.dev_fn.end_command_buffer)(self.cmd_buf) };
        vk::vk_ok(r).map_err(|e| format!("vkEndCommandBuffer (decode): {}", vk::vk_result_name(e)))?;

        // SAFETY: `self.fence` is idle.
        let r = unsafe { (self.ctx.dev_fn.reset_fences)(self.ctx.device, 1, &raw const self.fence) };
        vk::vk_ok(r).map_err(|e| format!("vkResetFences (decode): {}", vk::vk_result_name(e)))?;

        let cb_info = vk::VkCommandBufferSubmitInfo { command_buffer: self.cmd_buf, ..Default::default() };
        let submit = vk::VkSubmitInfo2 {
            command_buffer_info_count: 1,
            p_command_buffer_infos: &raw const cb_info,
            ..Default::default()
        };
        // SAFETY: `self.cmd_buf` is executable on `decode_qf` and `self.fence` is unsignaled.
        let r = unsafe { self.ctx.submit_decode_queue(&submit, self.fence) };
        vk::vk_ok(r).map_err(|e| format!("vkQueueSubmit2 (decode): {}", vk::vk_result_name(e)))?;

        // SAFETY: `self.fence` was just submitted on `decode_queue`.
        let r = unsafe {
            (self.ctx.dev_fn.wait_for_fences)(
                self.ctx.device,
                1,
                &raw const self.fence,
                vk::VK_TRUE,
                FENCE_TIMEOUT_NS,
            )
        };
        vk::vk_ok(r).map_err(|e| format!("vkWaitForFences (decode): {}", vk::vk_result_name(e)))
    }
}

impl Drop for VideoSession {
    fn drop(&mut self) {
        self.ctx.wait_decode_queue_idle();
        if let Some(mut bs) = self.bitstream.take() {
            bs.destroy(&self.ctx);
        }
        if let Some(mut fc) = self.fallback_copy.take() {
            fc.destroy(&self.ctx);
        }
        for aux in &mut self.aux_dsts {
            aux.destroy(&self.ctx);
        }
        self.aux_dsts.clear();
        for pv in self.dpb_planes.iter_mut().flatten() {
            pv.destroy(&self.ctx);
        }
        self.dpb_planes.clear();
        match &mut self.dpb {
            DpbStorage::Separate(v) => {
                for a in v.iter_mut().flatten() {
                    a.destroy(&self.ctx);
                }
                v.clear();
            }
            DpbStorage::Layered(a) => a.destroy(&self.ctx),
        }
        self.destroy_session_params(self.dummy_params);
        self.dummy_params = vk::VkVideoSessionParametersKHR::NULL;

        // SAFETY: all handles belong to `self.ctx.device` and `decode_queue` is idle.
        unsafe {
            if !self.fence.is_null() {
                (self.ctx.dev_fn.destroy_fence)(self.ctx.device, self.fence, null());
            }
            if !self.cmd_pool.is_null() {
                (self.ctx.dev_fn.destroy_command_pool)(self.ctx.device, self.cmd_pool, null());
            }
            if !self.session.is_null()
                && let Some(destroy_sess) = self.ctx.dev_fn.destroy_video_session_khr
            {
                destroy_sess(self.ctx.device, self.session, null());
            }
        }
        for (mem, size, in_vram) in self.session_mems.drain(..) {
            self.ctx.free_memory_with_vram(mem, size, in_vram);
        }
    }
}

fn create_dummy_session_params(
    ctx: &VkContext,
    session: vk::VkVideoSessionKHR,
    profile: &VideoProfileSpec,
    backed_extent: vk::VkExtent2D,
) -> Result<vk::VkVideoSessionParametersKHR, String> {
    let create_fn =
        ctx.dev_fn.create_video_session_parameters_khr.ok_or("missing vkCreateVideoSessionParametersKHR")?;
    let mut out = vk::VkVideoSessionParametersKHR::NULL;
    let r = match profile.codec {
        CodecProfile::Vp9 { .. } => return Ok(vk::VkVideoSessionParametersKHR::NULL),
        CodecProfile::H264 { .. } => {
            let h264 = vk::VkVideoDecodeH264SessionParametersCreateInfoKHR {
                max_std_sps_count: 1,
                max_std_pps_count: 1,
                p_parameters_add_info: null(),
                ..Default::default()
            };
            let ci = vk::VkVideoSessionParametersCreateInfoKHR {
                p_next: (&raw const h264).cast(),
                video_session: session,
                ..Default::default()
            };
            // SAFETY: `ci -> h264` lives on stack and `session` is live.
            unsafe { create_fn(ctx.device, &raw const ci, null(), &raw mut out) }
        }
        CodecProfile::H265 { .. } => {
            let h265 = vk::VkVideoDecodeH265SessionParametersCreateInfoKHR {
                max_std_vps_count: 1,
                max_std_sps_count: 1,
                max_std_pps_count: 1,
                p_parameters_add_info: null(),
                ..Default::default()
            };
            let ci = vk::VkVideoSessionParametersCreateInfoKHR {
                p_next: (&raw const h265).cast(),
                video_session: session,
                ..Default::default()
            };
            // SAFETY: `ci -> h265` lives on stack and `session` is live.
            unsafe { create_fn(ctx.device, &raw const ci, null(), &raw mut out) }
        }
        CodecProfile::Av1 { profile: av1_profile, .. } => {
            // VUID-VkVideoDecodeAV1SessionParametersCreateInfoKHR-pStdSequenceHeader-parameter:
            // non-NULL `pStdSequenceHeader` and non-NULL `pColorConfig` required on drivers
            // without `VK_KHR_video_maintenance2`.
            let (mut seq, color_cfg) = build_dummy_av1_seq_header(profile, av1_profile, backed_extent);
            seq.pColorConfig = &raw const color_cfg;
            let av1 = vk::VkVideoDecodeAV1SessionParametersCreateInfoKHR {
                p_std_sequence_header: &raw const seq,
                ..Default::default()
            };
            let ci = vk::VkVideoSessionParametersCreateInfoKHR {
                p_next: (&raw const av1).cast(),
                video_session: session,
                ..Default::default()
            };
            // SAFETY: `ci -> av1 -> seq -> color_cfg` lives on stack and `session` is live.
            unsafe { create_fn(ctx.device, &raw const ci, null(), &raw mut out) }
        }
    };
    vk::vk_ok(r)
        .map_err(|e| format!("vkCreateVideoSessionParametersKHR (dummy reset): {}", vk::vk_result_name(e)))?;
    Ok(out)
}

fn create_video_image(
    ctx: &VkContext,
    profile: &VideoProfileSpec,
    format: vk::VkFormat,
    extent: vk::VkExtent2D,
    array_layers: u32,
    video_usage: vk::VkFlags,
    extra_usage: vk::VkFlags,
) -> Result<ImageAlloc, String> {
    let mut flags = 0;
    if (extra_usage & vk::VK_IMAGE_USAGE_SAMPLED_BIT) != 0 {
        // Required to create R8/R8G8 (or R16/R16G16) plane views on multi-planar decode images.
        // VUID-10062: NEVER chain VkImageFormatListCreateInfo on multi-planar images.
        // VUID-08329: NEVER set VIDEO_PROFILE_INDEPENDENT_BIT on DPB images; always chain profile list.
        flags |= vk::VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT | vk::VK_IMAGE_CREATE_EXTENDED_USAGE_BIT;
    }

    let mut image = vk::VkImage::NULL;
    with_vk_profile(profile, |vk_prof| {
        let prof_list =
            vk::VkVideoProfileListInfoKHR { profile_count: 1, p_profiles: vk_prof, ..Default::default() };
        let ci = vk::VkImageCreateInfo {
            p_next: (&raw const prof_list).cast(),
            flags,
            image_type: vk::VK_IMAGE_TYPE_2D,
            format,
            extent: vk::VkExtent3D { width: extent.width, height: extent.height, depth: 1 },
            mip_levels: 1,
            array_layers,
            samples: vk::VK_SAMPLE_COUNT_1_BIT,
            tiling: vk::VK_IMAGE_TILING_OPTIMAL,
            usage: video_usage | extra_usage,
            sharing_mode: vk::VK_SHARING_MODE_EXCLUSIVE,
            initial_layout: vk::VK_IMAGE_LAYOUT_UNDEFINED,
            ..Default::default()
        };
        // SAFETY: `ci -> prof_list -> vk_prof` lives on stack.
        let r = unsafe { (ctx.dev_fn.create_image)(ctx.device, &raw const ci, null(), &raw mut image) };
        vk::vk_ok(r).map_err(|e| format!("vkCreateImage (video): {}", vk::vk_result_name(e)))
    })?;

    let (mem, mem_size, in_vram) = match alloc_and_bind_image_memory(ctx, image) {
        Ok(m) => m,
        Err(err) => {
            // SAFETY: `image` was just created and failed memory binding.
            unsafe { (ctx.dev_fn.destroy_image)(ctx.device, image, null()) };
            return Err(err);
        }
    };

    // VUID-06415 / 08333 / 08334: restrict video decode view usage to video decode usage only.
    let view_usage = vk::VkImageViewUsageCreateInfo { usage: video_usage, ..Default::default() };
    let view_ci = vk::VkImageViewCreateInfo {
        p_next: (&raw const view_usage).cast(),
        image,
        view_type: if array_layers > 1 { vk::VK_IMAGE_VIEW_TYPE_2D_ARRAY } else { vk::VK_IMAGE_VIEW_TYPE_2D },
        format,
        subresource_range: vk::VkImageSubresourceRange {
            aspect_mask: vk::VK_IMAGE_ASPECT_COLOR_BIT,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: array_layers,
        },
        ..Default::default()
    };
    let mut video_view = vk::VkImageView::NULL;
    // SAFETY: `image` is bound to `mem`; `view_ci -> view_usage` lives on stack.
    let r = unsafe {
        (ctx.dev_fn.create_image_view)(ctx.device, &raw const view_ci, null(), &raw mut video_view)
    };
    if let Err(e) = vk::vk_ok(r) {
        // SAFETY: cleanup on view error.
        unsafe { (ctx.dev_fn.destroy_image)(ctx.device, image, null()) };
        ctx.free_memory_with_vram(mem, mem_size, in_vram);
        return Err(format!("vkCreateImageView (video): {}", vk::vk_result_name(e)));
    }

    Ok(ImageAlloc { image, mem, mem_size, in_vram, video_view })
}

fn create_plain_optimal_image(
    ctx: &VkContext,
    format: vk::VkFormat,
    extent: vk::VkExtent2D,
    usage: vk::VkFlags,
    flags: vk::VkFlags,
) -> Result<ImageAlloc, String> {
    let ci = vk::VkImageCreateInfo {
        flags,
        image_type: vk::VK_IMAGE_TYPE_2D,
        format,
        extent: vk::VkExtent3D { width: extent.width, height: extent.height, depth: 1 },
        mip_levels: 1,
        array_layers: 1,
        samples: vk::VK_SAMPLE_COUNT_1_BIT,
        tiling: vk::VK_IMAGE_TILING_OPTIMAL,
        usage,
        sharing_mode: vk::VK_SHARING_MODE_EXCLUSIVE,
        initial_layout: vk::VK_IMAGE_LAYOUT_UNDEFINED,
        ..Default::default()
    };
    let mut image = vk::VkImage::NULL;
    // SAFETY: valid `ci` on stack.
    let r = unsafe { (ctx.dev_fn.create_image)(ctx.device, &raw const ci, null(), &raw mut image) };
    vk::vk_ok(r).map_err(|e| format!("vkCreateImage (staging): {}", vk::vk_result_name(e)))?;

    let (mem, mem_size, in_vram) = match alloc_and_bind_image_memory(ctx, image) {
        Ok(m) => m,
        Err(err) => {
            // SAFETY: cleanup on error.
            unsafe { (ctx.dev_fn.destroy_image)(ctx.device, image, null()) };
            return Err(err);
        }
    };

    Ok(ImageAlloc { image, mem, mem_size, in_vram, video_view: vk::VkImageView::NULL })
}

fn alloc_and_bind_image_memory(
    ctx: &VkContext,
    image: vk::VkImage,
) -> Result<(vk::VkDeviceMemory, vk::VkDeviceSize, bool), String> {
    let req_info = vk::VkImageMemoryRequirementsInfo2 { image, ..Default::default() };
    let mut ded_req = vk::VkMemoryDedicatedRequirements::default();
    let mut req2 = vk::VkMemoryRequirements2 { p_next: (&raw mut ded_req).cast(), ..Default::default() };
    // SAFETY: `image` is live and `req2 -> ded_req` lives on stack.
    unsafe { (ctx.dev_fn.get_image_memory_requirements2)(ctx.device, &raw const req_info, &raw mut req2) };

    let size = req2.memory_requirements.size.max(1);
    let mem_type = ctx
        .find_memory_type(
            req2.memory_requirements.memory_type_bits,
            0,
            vk::VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,
        )
        .ok_or("no memory type for video decode image")?;
    let in_vram = ctx.is_memory_device_local(mem_type);

    let use_dedicated =
        ded_req.prefers_dedicated_allocation != 0 || ded_req.requires_dedicated_allocation != 0;
    let ded_ai =
        vk::VkMemoryDedicatedAllocateInfo { image, buffer: vk::VkBuffer::NULL, ..Default::default() };
    let alloc_info = vk::VkMemoryAllocateInfo {
        p_next: if use_dedicated { (&raw const ded_ai).cast() } else { null() },
        allocation_size: size,
        memory_type_index: mem_type,
        ..Default::default()
    };
    let mem = ctx.alloc_memory(&alloc_info)?;
    // SAFETY: `image` and `mem` are live and unbound.
    let r = unsafe { (ctx.dev_fn.bind_image_memory)(ctx.device, image, mem, 0) };
    if let Err(e) = vk::vk_ok(r) {
        ctx.free_memory_with_vram(mem, size, in_vram);
        return Err(format!("vkBindImageMemory (video): {}", vk::vk_result_name(e)));
    }
    Ok((mem, size, in_vram))
}

fn create_plane_views(
    ctx: &VkContext,
    image: vk::VkImage,
    decode_fmt: vk::VkFormat,
    base_array_layer: u32,
) -> Result<PlaneViews, String> {
    let (y_fmt, uv_fmt, is_single_plane) = plane_view_formats(decode_fmt)?;
    let usage_ci =
        vk::VkImageViewUsageCreateInfo { usage: vk::VK_IMAGE_USAGE_SAMPLED_BIT, ..Default::default() };

    let y_ci = vk::VkImageViewCreateInfo {
        p_next: (&raw const usage_ci).cast(),
        image,
        view_type: vk::VK_IMAGE_VIEW_TYPE_2D,
        format: y_fmt,
        subresource_range: vk::VkImageSubresourceRange {
            aspect_mask: if is_single_plane {
                vk::VK_IMAGE_ASPECT_COLOR_BIT
            } else {
                vk::VK_IMAGE_ASPECT_PLANE_0_BIT
            },
            base_mip_level: 0,
            level_count: 1,
            base_array_layer,
            layer_count: 1,
        },
        ..Default::default()
    };
    let mut y = vk::VkImageView::NULL;
    // SAFETY: `image` is live and `y_ci -> usage_ci` lives on stack.
    let r = unsafe { (ctx.dev_fn.create_image_view)(ctx.device, &raw const y_ci, null(), &raw mut y) };
    vk::vk_ok(r).map_err(|e| format!("vkCreateImageView (Y plane): {}", vk::vk_result_name(e)))?;

    if is_single_plane {
        return Ok(PlaneViews { y, uv: y, aliased: true });
    }

    let uv_ci = vk::VkImageViewCreateInfo {
        p_next: (&raw const usage_ci).cast(),
        image,
        view_type: vk::VK_IMAGE_VIEW_TYPE_2D,
        format: uv_fmt,
        subresource_range: vk::VkImageSubresourceRange {
            aspect_mask: vk::VK_IMAGE_ASPECT_PLANE_1_BIT,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer,
            layer_count: 1,
        },
        ..Default::default()
    };
    let mut uv = vk::VkImageView::NULL;
    // SAFETY: `image` is live and `uv_ci -> usage_ci` lives on stack.
    let r = unsafe { (ctx.dev_fn.create_image_view)(ctx.device, &raw const uv_ci, null(), &raw mut uv) };
    if let Err(e) = vk::vk_ok(r) {
        // SAFETY: destroy `y` on UV view creation error.
        unsafe { (ctx.dev_fn.destroy_image_view)(ctx.device, y, null()) };
        return Err(format!("vkCreateImageView (UV plane): {}", vk::vk_result_name(e)));
    }

    Ok(PlaneViews { y, uv, aliased: false })
}

fn create_bitstream_buffer(
    ctx: &VkContext,
    profile: &VideoProfileSpec,
    size: u64,
) -> Result<BitstreamBuf, String> {
    let mut buffer = vk::VkBuffer::NULL;
    with_vk_profile(profile, |vk_prof| {
        let prof_list =
            vk::VkVideoProfileListInfoKHR { profile_count: 1, p_profiles: vk_prof, ..Default::default() };
        let ci = vk::VkBufferCreateInfo {
            p_next: (&raw const prof_list).cast(),
            size,
            usage: vk::VK_BUFFER_USAGE_VIDEO_DECODE_SRC_BIT_KHR,
            sharing_mode: vk::VK_SHARING_MODE_EXCLUSIVE,
            ..Default::default()
        };
        // SAFETY: `ci -> prof_list -> vk_prof` lives on stack.
        let r = unsafe { (ctx.dev_fn.create_buffer)(ctx.device, &raw const ci, null(), &raw mut buffer) };
        vk::vk_ok(r).map_err(|e| format!("vkCreateBuffer (bitstream): {}", vk::vk_result_name(e)))
    })?;

    let mut req = vk::VkMemoryRequirements::default();
    // SAFETY: `buffer` is live.
    unsafe { (ctx.dev_fn.get_buffer_memory_requirements)(ctx.device, buffer, &raw mut req) };

    let Some(mem_type) = ctx.find_memory_type_avoiding(
        req.memory_type_bits,
        vk::VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT,
        vk::VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
        vk::VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,
    ) else {
        // SAFETY: destroy buffer on failure.
        unsafe { (ctx.dev_fn.destroy_buffer)(ctx.device, buffer, null()) };
        return Err("no HOST_VISIBLE memory type for bitstream buffer".to_owned());
    };
    let host_coherent = ctx.is_memory_host_coherent(mem_type);
    let in_vram = ctx.is_memory_device_local(mem_type);
    let alloc_size = req.size.max(size);
    let ai = vk::VkMemoryAllocateInfo {
        allocation_size: alloc_size,
        memory_type_index: mem_type,
        ..Default::default()
    };
    let mem = match ctx.alloc_memory(&ai) {
        Ok(m) => m,
        Err(err) => {
            // SAFETY: destroy buffer on failure.
            unsafe { (ctx.dev_fn.destroy_buffer)(ctx.device, buffer, null()) };
            return Err(err);
        }
    };
    // SAFETY: `buffer` and `mem` are live and unbound.
    let r = unsafe { (ctx.dev_fn.bind_buffer_memory)(ctx.device, buffer, mem, 0) };
    if let Err(e) = vk::vk_ok(r) {
        // SAFETY: cleanup on failure.
        unsafe { (ctx.dev_fn.destroy_buffer)(ctx.device, buffer, null()) };
        ctx.free_memory_with_vram(mem, alloc_size, in_vram);
        return Err(format!("vkBindBufferMemory (bitstream): {}", vk::vk_result_name(e)));
    }

    let mut mapped_void: *mut c_void = null_mut();
    // SAFETY: `mem` is `HOST_VISIBLE` with size `alloc_size`.
    let r = unsafe { (ctx.dev_fn.map_memory)(ctx.device, mem, 0, alloc_size, 0, &raw mut mapped_void) };
    if let Err(e) = vk::vk_ok(r) {
        // SAFETY: cleanup on failure.
        unsafe { (ctx.dev_fn.destroy_buffer)(ctx.device, buffer, null()) };
        ctx.free_memory_with_vram(mem, alloc_size, in_vram);
        return Err(format!("vkMapMemory (bitstream): {}", vk::vk_result_name(e)));
    }

    Ok(BitstreamBuf {
        buffer,
        mem,
        buf_size: size,
        mem_size: alloc_size,
        in_vram,
        mapped: mapped_void.cast(),
        host_coherent,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alignment_helpers_handle_zero_and_granularity() {
        assert_eq!(align_up(1920, 0), 1920);
        assert_eq!(align_up(1920, 1), 1920);
        assert_eq!(align_up(1080, 16), 1088);
        assert_eq!(align_up(1080, 64), 1088);
        assert_eq!(align_up(1089, 64), 1152);
        assert_eq!(align_up_u64(13, 4096), 4096);
        assert_eq!(align_up_u64(4096, 4096), 4096);
    }

    #[test]
    fn dpb_strategy_covers_coincide_distinct_and_layered_topologies() {
        assert_eq!(choose_dpb_strategy(true, false, true, true, true).unwrap(), (false, false));
        assert_eq!(choose_dpb_strategy(false, true, true, false, true).unwrap(), (true, false));
        assert_eq!(choose_dpb_strategy(false, true, false, false, true).unwrap(), (true, true));
        assert_eq!(choose_dpb_strategy(true, true, true, false, true).unwrap(), (true, false));
        assert!(choose_dpb_strategy(false, false, true, true, true).is_err());
    }

    #[test]
    fn qfot_coincide_cycle_and_double_display_stay_vuid_clean() {
        let dec_qf = 3;
        let cmp_qf = 0;
        let mut st = SurfaceSyncState::Undefined;

        let b1 = plan_decode_dpb_barrier(&mut st, true, dec_qf, cmp_qf).unwrap();
        assert_eq!(b1.old_layout, vk::VK_IMAGE_LAYOUT_UNDEFINED);
        assert_eq!(b1.new_layout, vk::VK_IMAGE_LAYOUT_VIDEO_DECODE_DPB_KHR);
        assert_eq!(b1.src_qf, vk::VK_QUEUE_FAMILY_IGNORED);
        assert_eq!(st, SurfaceSyncState::OwnedByDecode(vk::VK_IMAGE_LAYOUT_VIDEO_DECODE_DPB_KHR));

        let h1 = plan_compute_handoff(&mut st, true, true, dec_qf, cmp_qf);
        let rel = h1.decode_barriers[0].unwrap();
        assert!(h1.decode_barriers[1].is_none());
        assert_eq!(rel.src_qf, dec_qf);
        assert_eq!(rel.dst_qf, cmp_qf);
        assert_eq!(rel.dst_stage, vk::VK_PIPELINE_STAGE_2_NONE);
        assert_eq!(rel.dst_access, vk::VK_ACCESS_2_NONE);

        let acq = h1.compute_acquire.unwrap();
        assert_eq!(acq.src_qf, dec_qf);
        assert_eq!(acq.dst_qf, cmp_qf);
        assert_eq!(acq.src_stage, vk::VK_PIPELINE_STAGE_2_NONE);
        assert_eq!(acq.dst_stage, vk::VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT);

        let ret = h1.compute_release.unwrap();
        assert_eq!(ret.src_qf, cmp_qf);
        assert_eq!(ret.dst_qf, dec_qf);
        assert_eq!(ret.dst_stage, vk::VK_PIPELINE_STAGE_2_NONE);
        assert!(matches!(st, SurfaceSyncState::ReleasedToDecode { .. }));

        let h2 = plan_compute_handoff(&mut st, true, true, dec_qf, cmp_qf);
        let pair_acq = h2.decode_barriers[0].unwrap();
        let pair_rel = h2.decode_barriers[1].unwrap();
        assert_eq!(pair_acq.src_qf, cmp_qf);
        assert_eq!(pair_acq.dst_qf, dec_qf);
        assert_eq!(pair_rel.src_qf, dec_qf);
        assert_eq!(pair_rel.dst_qf, cmp_qf);

        let b_ref = plan_decode_dpb_barrier(&mut st, false, dec_qf, cmp_qf).unwrap();
        assert_eq!(b_ref.src_qf, cmp_qf);
        assert_eq!(b_ref.dst_qf, dec_qf);
        assert_eq!(b_ref.src_stage, vk::VK_PIPELINE_STAGE_2_NONE);
        assert_eq!(b_ref.dst_stage, vk::VK_PIPELINE_STAGE_2_VIDEO_DECODE_BIT_KHR);
        assert_eq!(st, SurfaceSyncState::OwnedByDecode(vk::VK_IMAGE_LAYOUT_VIDEO_DECODE_DPB_KHR));
    }

    #[test]
    fn qfot_aux_dst_releases_once_and_reuses_without_reacquire() {
        let dec_qf = 2;
        let cmp_qf = 0;
        let mut st = SurfaceSyncState::OwnedByDecode(vk::VK_IMAGE_LAYOUT_VIDEO_DECODE_DST_KHR);

        let post = plan_aux_post_decode_barrier(&mut st, true, dec_qf, cmp_qf);
        assert_eq!(post.src_qf, dec_qf);
        assert_eq!(post.dst_qf, cmp_qf);
        assert_eq!(post.dst_stage, vk::VK_PIPELINE_STAGE_2_NONE);

        let h1 = plan_compute_handoff(&mut st, false, true, dec_qf, cmp_qf);
        assert!(h1.decode_barriers[0].is_none());
        assert!(h1.compute_acquire.is_some());
        assert!(h1.compute_release.is_none());

        let h2 = plan_compute_handoff(&mut st, false, true, dec_qf, cmp_qf);
        assert!(h2.decode_barriers[0].is_none());
        assert!(h2.compute_acquire.is_none());
        assert!(h2.compute_release.is_none());
    }

    #[test]
    fn active_refs_clamp_enforces_vuid_04850() {
        assert_eq!(clamp_active_refs(0, 2, 16).unwrap(), 1);
        assert_eq!(clamp_active_refs(4, 5, 16).unwrap(), 4);
        assert_eq!(clamp_active_refs(16, 4, 16).unwrap(), 4);
        assert_eq!(clamp_active_refs(16, 17, 8).unwrap(), 8);
        assert!(clamp_active_refs(1, 2, 0).is_err());
    }

    #[test]
    fn format_prop_direct_sampling_requires_mutable_and_extended_usage() {
        let mut prop = vk::VkVideoFormatPropertiesKHR {
            image_usage_flags: vk::VK_IMAGE_USAGE_SAMPLED_BIT,
            image_create_flags: vk::VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT,
            ..Default::default()
        };
        assert!(!format_prop_supports_direct_sampling(&prop));

        prop.image_create_flags =
            vk::VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT | vk::VK_IMAGE_CREATE_EXTENDED_USAGE_BIT;
        assert!(format_prop_supports_direct_sampling(&prop));

        prop.image_usage_flags = 0;
        assert!(!format_prop_supports_direct_sampling(&prop));
    }

    #[test]
    fn dummy_av1_seq_header_populates_valid_color_config_and_dimensions() {
        let spec = VideoProfileSpec {
            codec: CodecProfile::Av1 { profile: vk::STD_VIDEO_AV1_PROFILE_MAIN, film_grain_support: false },
            chroma_subsampling: vk::VK_VIDEO_CHROMA_SUBSAMPLING_420_BIT_KHR,
            luma_bit_depth: vk::VK_VIDEO_COMPONENT_BIT_DEPTH_10_BIT_KHR,
            chroma_bit_depth: vk::VK_VIDEO_COMPONENT_BIT_DEPTH_10_BIT_KHR,
        };
        let (seq, cfg) = build_dummy_av1_seq_header(
            &spec,
            vk::STD_VIDEO_AV1_PROFILE_MAIN,
            vk::VkExtent2D { width: 1920, height: 1088 },
        );
        assert_eq!(cfg.BitDepth, 10);
        assert_eq!(cfg.subsampling_x, 1);
        assert_eq!(cfg.subsampling_y, 1);
        assert!(!cfg.flags.mono_chrome());
        assert_eq!(seq.max_frame_width_minus_1, 1919);
        assert_eq!(seq.max_frame_height_minus_1, 1087);
        assert!(seq.frame_width_bits_minus_1 <= 15);
        assert!(seq.frame_height_bits_minus_1 <= 15);
        assert!((1u32 << (seq.frame_width_bits_minus_1 + 1)) > u32::from(seq.max_frame_width_minus_1));
        assert!((1u32 << (seq.frame_height_bits_minus_1 + 1)) > u32::from(seq.max_frame_height_minus_1));
        assert!(seq.pTimingInfo.is_null());
    }

    #[test]
    fn session_memory_suballoc_coalesces_by_type_and_honors_alignment() {
        let reqs = [
            SessionMemReq { bind_index: 0, memory_type_index: 1, size: 4096, alignment: 256 },
            SessionMemReq { bind_index: 1, memory_type_index: 2, size: 8192, alignment: 4096 },
            SessionMemReq { bind_index: 2, memory_type_index: 1, size: 12000, alignment: 65536 },
            SessionMemReq { bind_index: 3, memory_type_index: 1, size: 1024, alignment: 512 },
            SessionMemReq { bind_index: 4, memory_type_index: 2, size: 2048, alignment: 4096 },
        ];
        let (slabs, binds) = plan_session_memory_suballoc(&reqs);
        assert_eq!(slabs.len(), 2);
        // Slab 0 packs descending alignment: bind 2 (align 65536, 12000 B) @ 0,
        // bind 3 (align 512, 1024 B) @ 12288, bind 0 (align 256, 4096 B) @ 13312 -> 17408 B total.
        assert_eq!(slabs[0], SessionMemSlabPlan { memory_type_index: 1, total_size: 12288 + 1024 + 4096 });
        assert_eq!(slabs[1], SessionMemSlabPlan { memory_type_index: 2, total_size: 8192 + 2048 });

        assert_eq!(binds.len(), 5);
        assert_eq!(binds[0], SessionMemBindPlan { bind_index: 0, slab_index: 0, offset: 13312, size: 4096 });
        assert_eq!(binds[1], SessionMemBindPlan { bind_index: 1, slab_index: 1, offset: 0, size: 8192 });
        assert_eq!(binds[2], SessionMemBindPlan { bind_index: 2, slab_index: 0, offset: 0, size: 12000 });
        assert_eq!(binds[3], SessionMemBindPlan { bind_index: 3, slab_index: 0, offset: 12288, size: 1024 });
        assert_eq!(binds[4], SessionMemBindPlan { bind_index: 4, slab_index: 1, offset: 8192, size: 2048 });
    }

    #[test]
    fn bitstream_resize_uses_logical_buf_size_not_padded_mem_size() {
        let mut shrink = BitstreamShrinkTracker::default();
        // Simulate an ICD padding VkDeviceMemory (`mem_size = 512 KiB`) above logical
        // `VkBufferCreateInfo::size` (`buf_size = 256 KiB`).
        let logical_buf_size = INITIAL_BITSTREAM_BYTES;
        let _padded_mem_size = INITIAL_BITSTREAM_BYTES * 2;

        // 1. A 300 KiB packet exceeds `buf_size` (even though <= `padded_mem_size`) and MUST grow,
        // preventing VUID-VkVideoDecodeInfoKHR-srcBufferRange-07166.
        assert_eq!(
            plan_bitstream_resize(Some(logical_buf_size), 300 * 1024, 4096, &mut shrink),
            Some((384 * 1024, true))
        );

        // 2. Sustained small packets against `logical_buf_size == INITIAL_BITSTREAM_BYTES` MUST NOT
        // trigger an endless 120-frame shrink/reallocate loop despite `padded_mem_size > 256 KiB`.
        for _ in 0..250 {
            assert_eq!(plan_bitstream_resize(Some(logical_buf_size), 32 * 1024, 4096, &mut shrink), None);
        }
    }

    #[test]
    fn bitstream_capacity_grows_by_quarter_and_aligns_to_64k_or_driver_align() {
        assert_eq!(next_bitstream_capacity(1024, 4096), 256 * 1024);
        // 300 KiB * 1.25 = 375 KiB -> aligned up to 64 KiB = 384 KiB (not 512 KiB!).
        assert_eq!(next_bitstream_capacity(300 * 1024, 4096), 384 * 1024);
        // 1 MiB * 1.25 = 1280 KiB (aligned to 64 KiB, vs 2 MiB with power-of-two).
        assert_eq!(next_bitstream_capacity(1024 * 1024, 4096), 1280 * 1024);
        // Respects larger driver min_bitstream_size_align.
        assert_eq!(next_bitstream_capacity(300 * 1024, 256 * 1024), 512 * 1024);
    }

    #[test]
    fn bitstream_shrink_tracker_requires_120_low_frames_and_resets_on_spike() {
        let mut tracker = BitstreamShrinkTracker::default();
        let cap = 2 * 1024 * 1024;
        for _ in 0..119 {
            assert_eq!(tracker.observe(64 * 1024, cap, 4096), None);
        }
        // A single spike > 25% resets the counter.
        assert_eq!(tracker.observe(600 * 1024, cap, 4096), None);
        for _ in 0..119 {
            assert_eq!(tracker.observe(128 * 1024, cap, 4096), None);
        }
        // 120th low frame shrinks back to 256 KiB floor (128 KiB * 1.25 = 160 KiB -> floor 256 KiB).
        assert_eq!(tracker.observe(128 * 1024, cap, 4096), Some(256 * 1024));
        // Already at floor -> never emits shrink.
        for _ in 0..150 {
            assert_eq!(tracker.observe(32 * 1024, 256 * 1024, 4096), None);
        }
    }
}
