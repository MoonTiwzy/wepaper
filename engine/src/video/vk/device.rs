//! Vulkan 1.3 device, queue selection, DRM render-node matching, per-queue
//! submission locking, and tracked memory allocation for Vulkan Video decoding
//! and compute color conversion.

use std::ffi::{CStr, c_char, c_void};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::gpu::DrmDeviceId;
use crate::video::vk_sys as vk;

use super::VkCodec;

/// Khronos `VkDriverId` for Mesa RADV (AMD).
pub const VK_DRIVER_ID_MESA_RADV: i32 = 3;
/// Khronos `VkDriverId` for the NVIDIA proprietary driver.
pub const VK_DRIVER_ID_NVIDIA_PROPRIETARY: i32 = 4;
/// Khronos `VkDriverId` for Intel Mesa ANV.
pub const VK_DRIVER_ID_INTEL_OPEN_SOURCE_MESA: i32 = 6;

/// Bitmask of all four supported Vulkan Video decode codec operations.
pub const ALL_DECODE_CODEC_OPS: vk::VkFlags = vk::VK_VIDEO_CODEC_OPERATION_DECODE_H264_BIT_KHR
    | vk::VK_VIDEO_CODEC_OPERATION_DECODE_H265_BIT_KHR
    | vk::VK_VIDEO_CODEC_OPERATION_DECODE_AV1_BIT_KHR
    | vk::VK_VIDEO_CODEC_OPERATION_DECODE_VP9_BIT_KHR;

/// Check whether a Vulkan physical device's `VK_EXT_physical_device_drm` properties
/// match a requested [`DrmDeviceId`].
#[inline]
pub fn match_drm_device(props: &vk::VkPhysicalDeviceDrmPropertiesEXT, want: &DrmDeviceId) -> bool {
    want.matches_vk_drm(
        props.has_primary != 0,
        props.primary_major,
        props.primary_minor,
        props.has_render != 0,
        props.render_major,
        props.render_minor,
    )
}

/// Extract a [`DrmDeviceId`] from `VK_EXT_physical_device_drm` properties (preferring
/// the render node when advertised, otherwise the primary card node).
pub fn drm_device_id_from_vk_props(props: &vk::VkPhysicalDeviceDrmPropertiesEXT) -> Option<DrmDeviceId> {
    if props.has_render != 0 {
        Some(DrmDeviceId {
            render_node: None,
            major: props.render_major,
            minor: props.render_minor,
            is_render: true,
        })
    } else if props.has_primary != 0 {
        Some(DrmDeviceId {
            render_node: None,
            major: props.primary_major,
            minor: props.primary_minor,
            is_render: false,
        })
    } else {
        None
    }
}

/// Pure-CPU gate deciding whether a physical device may be considered given the
/// compositor's `preferred_drm` device identity.
///
/// Returns `(allowed, drm_matched)`. Rejects a physical device when `preferred_drm`
/// is `Some`, the device advertises `VK_EXT_physical_device_drm`, and its `(major, minor)`
/// does not match - preventing hybrid laptops with EGL on a non-video iGPU from waking
/// a sleeping dGPU for cross-GPU DMA-BUF export. Permits selection when `preferred_drm`
/// is `None` or when `VK_EXT_physical_device_drm` is absent.
#[inline]
pub fn drm_device_allowed(
    preferred_drm: Option<&DrmDeviceId>,
    has_drm_ext: bool,
    drm_props: &vk::VkPhysicalDeviceDrmPropertiesEXT,
) -> (bool, bool) {
    match (preferred_drm, has_drm_ext) {
        (Some(want), true) => {
            let matched = match_drm_device(drm_props, want);
            (matched, matched)
        }
        _ => (true, false),
    }
}

/// Enabled Vulkan device extensions and key features on a [`VkContext`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VkExtensions {
    /// `VK_KHR_video_queue` enabled.
    pub video_queue: bool,
    /// `VK_KHR_video_decode_queue` enabled.
    pub video_decode_queue: bool,
    /// `VK_KHR_video_decode_h264` enabled and supported on the chosen decode queue family.
    pub video_decode_h264: bool,
    /// `VK_KHR_video_decode_h265` enabled and supported on the chosen decode queue family.
    pub video_decode_h265: bool,
    /// `VK_KHR_video_decode_av1` enabled and supported on the chosen decode queue family.
    pub video_decode_av1: bool,
    /// `VK_KHR_video_decode_vp9` + `videoDecodeVP9` feature enabled and supported on the decode queue.
    pub video_decode_vp9: bool,
    /// `VK_KHR_video_maintenance1` + `videoMaintenance1` feature enabled.
    pub video_maintenance1: bool,
    /// `VK_KHR_video_maintenance2` + `videoMaintenance2` feature enabled (inline session params).
    pub video_maintenance2: bool,
    /// `VK_KHR_external_memory_fd` enabled.
    pub external_memory_fd: bool,
    /// `VK_EXT_external_memory_dma_buf` enabled.
    pub external_memory_dma_buf: bool,
    /// `VK_EXT_image_drm_format_modifier` enabled.
    pub image_drm_format_modifier: bool,
    /// `VK_EXT_queue_family_foreign` enabled.
    pub queue_family_foreign: bool,
    /// `VK_EXT_physical_device_drm` advertised by the chosen physical device.
    pub physical_device_drm: bool,
    /// `shaderStorageImageWriteWithoutFormat` core feature enabled.
    pub storage_write_without_format: bool,
}

/// Driver identification metadata queried from `VkPhysicalDeviceProperties2`.
#[derive(Clone, Default)]
pub struct VkDriverInfo {
    /// Khronos `VkDriverId`.
    pub driver_id: i32,
    /// Human-readable Vulkan driver name.
    pub driver_name: String,
    /// Driver version / build string.
    pub driver_info: String,
    /// Vulkan CTS conformance version reported by the driver.
    pub conformance_version: vk::VkConformanceVersion,
    /// Physical device marketing name.
    pub device_name: String,
    /// PCI vendor ID.
    pub vendor_id: u32,
    /// PCI device ID.
    pub device_id: u32,
}

impl std::fmt::Debug for VkDriverInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VkDriverInfo")
            .field("driver_id", &self.driver_id)
            .field("driver_name", &self.driver_name)
            .field("driver_info", &self.driver_info)
            .field(
                "conformance_version",
                &(
                    self.conformance_version.major,
                    self.conformance_version.minor,
                    self.conformance_version.subminor,
                    self.conformance_version.patch,
                ),
            )
            .field("device_name", &self.device_name)
            .field("vendor_id", &self.vendor_id)
            .field("device_id", &self.device_id)
            .finish()
    }
}

impl VkDriverInfo {
    /// Whether the driver requires the Vulkan Video AV1 `OrderHints` conformance
    /// workaround (conformance version strictly below `1.3.8.3`).
    #[inline]
    pub fn av1_order_hints_quirk(&self) -> bool {
        self.driver_id == VK_DRIVER_ID_NVIDIA_PROPRIETARY
            && (
                self.conformance_version.major,
                self.conformance_version.minor,
                self.conformance_version.subminor,
                self.conformance_version.patch,
            ) < (1, 3, 8, 3)
    }
}

/// Pure-CPU queue family summary used by [`select_queue_families`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueueFamilySummary {
    /// `VkQueueFamilyProperties::queueFlags`.
    pub queue_flags: vk::VkFlags,
    /// `VkQueueFamilyProperties::queueCount`.
    pub queue_count: u32,
    /// `VkQueueFamilyVideoPropertiesKHR::videoCodecOperations`.
    pub video_codec_ops: vk::VkFlags,
    /// `VkQueueFamilyQueryResultStatusPropertiesKHR::queryResultStatusSupport != 0`.
    pub query_result_status: bool,
}

/// Selected `(decode_qf, compute_qf)` pair from [`select_queue_families`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelectedQueues {
    /// Chosen `VIDEO_DECODE` queue family index.
    pub decode_qf: u32,
    /// Chosen `COMPUTE` queue family index.
    pub compute_qf: u32,
    /// Supported `VK_VIDEO_CODEC_OPERATION_DECODE_*` bitmask on `decode_qf`.
    pub decode_codec_ops: vk::VkFlags,
    /// Whether `decode_qf` supports `VK_QUERY_TYPE_RESULT_STATUS_ONLY_KHR`.
    pub decode_query_result_status: bool,
}

/// Select the best `VIDEO_DECODE` queue family supporting at least one codec in
/// `enabled_codec_ops` and a `COMPUTE` queue family from enumerated queue properties.
///
/// Decode family preference:
/// 1. Highest count of supported decode codecs in `enabled_codec_ops`.
/// 2. Unified `VIDEO_DECODE | COMPUTE` family (avoids queue-family ownership transfers).
/// 3. Supports `queryResultStatusSupport`.
///
/// Compute family preference:
/// 1. Same family as `decode_qf` (zero queue-family ownership transfers).
/// 2. Universal `GRAPHICS | COMPUTE` family (most widely tested for DRM modifiers & copies).
/// 3. Any `COMPUTE` family.
pub fn select_queue_families(
    families: &[QueueFamilySummary],
    enabled_codec_ops: vk::VkFlags,
) -> Option<SelectedQueues> {
    if enabled_codec_ops == 0 {
        return None;
    }

    let mut decode_pick: Option<(u32, QueueFamilySummary, u32)> = None;
    for (idx, fam) in families.iter().enumerate() {
        if fam.queue_count == 0 {
            continue;
        }
        let has_decode = (fam.queue_flags & vk::VK_QUEUE_VIDEO_DECODE_BIT_KHR) != 0;
        let matched_ops = fam.video_codec_ops & enabled_codec_ops;
        let matched_count = matched_ops.count_ones();
        if !has_decode || matched_count == 0 {
            continue;
        }
        let prefer = match decode_pick {
            None => true,
            Some((_, cur, cur_count)) => {
                if matched_count != cur_count {
                    matched_count > cur_count
                } else {
                    let cur_both = (cur.queue_flags & vk::VK_QUEUE_COMPUTE_BIT) != 0;
                    let new_both = (fam.queue_flags & vk::VK_QUEUE_COMPUTE_BIT) != 0;
                    (!cur_both && new_both)
                        || (cur_both == new_both && !cur.query_result_status && fam.query_result_status)
                }
            }
        };
        if prefer {
            decode_pick = Some((idx as u32, *fam, matched_count));
        }
    }
    let (decode_qf, decode_fam, _) = decode_pick?;

    let mut compute_qf: Option<u32> = None;
    let mut compute_rank: u8 = 0;
    for (idx, fam) in families.iter().enumerate() {
        if fam.queue_count == 0 || (fam.queue_flags & vk::VK_QUEUE_COMPUTE_BIT) == 0 {
            continue;
        }
        let qf = idx as u32;
        let rank = if qf == decode_qf {
            3
        } else if (fam.queue_flags & vk::VK_QUEUE_GRAPHICS_BIT) != 0 {
            2
        } else {
            1
        };
        if rank > compute_rank {
            compute_rank = rank;
            compute_qf = Some(qf);
        }
    }

    Some(SelectedQueues {
        decode_qf,
        compute_qf: compute_qf?,
        decode_codec_ops: decode_fam.video_codec_ops,
        decode_query_result_status: decode_fam.query_result_status,
    })
}

/// Pure-CPU ranking score for selecting a Vulkan Video physical device.
///
/// Matching `preferred_drm` strictly outranks any non-matching device; when unmatched
/// or `None`, prefers discrete > integrated > virtual > other, DMA-BUF export support,
/// and higher decode codec count.
pub fn score_physical_device(
    drm_matched: bool,
    device_type: vk::VkPhysicalDeviceType,
    supports_dmabuf: bool,
    codec_count: u32,
) -> u32 {
    let drm_score = if drm_matched { 1000 } else { 0 };
    let type_score = match device_type {
        vk::VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU => 300,
        vk::VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU => 200,
        vk::VK_PHYSICAL_DEVICE_TYPE_VIRTUAL_GPU => 100,
        _ => 10,
    };
    let dmabuf_score = if supports_dmabuf { 50 } else { 0 };
    let codec_score = codec_count.min(4) * 10;
    drm_score + type_score + dmabuf_score + codec_score
}

/// Pure-CPU memory-type search matching `type_bits` with `required` and `preferred` flags.
pub fn find_memory_type_in(
    mem_props: &vk::VkPhysicalDeviceMemoryProperties,
    type_bits: u32,
    required: vk::VkFlags,
    preferred: vk::VkFlags,
) -> Option<u32> {
    let count = (mem_props.memory_type_count as usize).min(vk::VK_MAX_MEMORY_TYPES);
    let want_both = required | preferred;
    if preferred != 0 {
        for (i, mt) in mem_props.memory_types.iter().enumerate().take(count) {
            if (type_bits & (1u32 << i)) != 0 && (mt.property_flags & want_both) == want_both {
                return Some(i as u32);
            }
        }
    }
    for (i, mt) in mem_props.memory_types.iter().enumerate().take(count) {
        if (type_bits & (1u32 << i)) != 0 && (mt.property_flags & required) == required {
            return Some(i as u32);
        }
    }
    None
}

/// Pure-CPU memory-type search matching `type_bits` with `required` flags, preferring
/// `preferred` flags while avoiding memory types that have any `avoided` flags set.
///
/// Falls back to types with `avoided` flags (e.g. unified-memory APUs where every
/// `HOST_VISIBLE` heap is also `DEVICE_LOCAL`) only when no non-avoided type matches.
pub fn find_memory_type_avoiding_in(
    mem_props: &vk::VkPhysicalDeviceMemoryProperties,
    type_bits: u32,
    required: vk::VkFlags,
    preferred: vk::VkFlags,
    avoided: vk::VkFlags,
) -> Option<u32> {
    let count = (mem_props.memory_type_count as usize).min(vk::VK_MAX_MEMORY_TYPES);
    let want_both = required | preferred;
    if avoided != 0 {
        if preferred != 0 {
            for (i, mt) in mem_props.memory_types.iter().enumerate().take(count) {
                if (type_bits & (1u32 << i)) != 0
                    && (mt.property_flags & want_both) == want_both
                    && (mt.property_flags & avoided) == 0
                {
                    return Some(i as u32);
                }
            }
        }
        for (i, mt) in mem_props.memory_types.iter().enumerate().take(count) {
            if (type_bits & (1u32 << i)) != 0
                && (mt.property_flags & required) == required
                && (mt.property_flags & avoided) == 0
            {
                return Some(i as u32);
            }
        }
    }
    find_memory_type_in(mem_props, type_bits, required, preferred)
}

/// Pure-CPU check whether `mem_type_idx` carries `VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT`.
#[inline]
pub fn is_memory_device_local_in(
    mem_props: &vk::VkPhysicalDeviceMemoryProperties,
    mem_type_idx: u32,
) -> bool {
    let idx = mem_type_idx as usize;
    idx < (mem_props.memory_type_count as usize).min(vk::VK_MAX_MEMORY_TYPES)
        && (mem_props.memory_types[idx].property_flags & vk::VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT) != 0
}

/// Immutable Vulkan compute objects shared across all compute pipelines on a [`VkContext`].
///
/// Created lazily on first stream use and destroyed inside [`VkContext::drop`] on the
/// non-EGL teardown helper thread before `vkDestroyDevice`.
#[derive(Clone, Copy, Debug)]
pub struct SharedComputeObjects {
    /// Immutable linear clamp-to-edge sampler for Y and UV plane reads.
    pub sampler: vk::VkSampler,
    /// Descriptor set layout (`binding 0/1 = combined image sampler`, `binding 2 = storage image`).
    pub set_layout: vk::VkDescriptorSetLayout,
    /// Compute pipeline layout with 128-byte push constants.
    pub pipe_layout: vk::VkPipelineLayout,
    /// Compiled `YUV_TO_RGB_RGBA8_SPV` compute pipeline.
    pub pipe_rgba8: vk::VkPipeline,
    /// Compiled `YUV_TO_RGB_FORMATLESS_SPV` compute pipeline when `shaderStorageImageWriteWithoutFormat` is enabled.
    pub pipe_formatless: Option<vk::VkPipeline>,
}

/// Live shared Vulkan 1.3 instance + logical device + synchronized decode/compute queues.
///
/// Designed to be shared across multiple concurrent decode streams via `Arc<VkContext>`.
/// Dropping the final `Arc<VkContext>` calls `vkDeviceWaitIdle`, `vkDestroyDevice`, and
/// `vkDestroyInstance` so drivers release all device and instance VRAM (`0 MiB` on idle).
pub struct VkContext {
    /// Owning `VkInstance`.
    pub instance: vk::VkInstance,
    /// Instance-level Vulkan dispatch table.
    pub inst_fn: vk::InstanceFn,
    /// Selected `VkPhysicalDevice`.
    pub phys: vk::VkPhysicalDevice,
    /// Owning logical `VkDevice`.
    pub device: vk::VkDevice,
    /// Device-level Vulkan dispatch table.
    pub dev_fn: vk::DeviceFn,
    /// Video decode queue family index.
    pub decode_qf: u32,
    /// Video decode queue handle (serialized by [`Self::submit_decode_queue`]).
    pub decode_queue: vk::VkQueue,
    /// Compute queue family index.
    pub compute_qf: u32,
    /// Compute queue handle (serialized by [`Self::submit_compute_queue`]).
    pub compute_queue: vk::VkQueue,
    /// Codec operations supported by `decode_qf`.
    pub decode_codec_ops: vk::VkFlags,
    /// Whether `decode_qf` supports query result status queries.
    pub decode_query_result_status: bool,
    /// Physical device memory properties snapshot.
    pub mem_props: vk::VkPhysicalDeviceMemoryProperties,
    /// Physical device limits snapshot.
    pub limits: vk::VkPhysicalDeviceLimits,
    /// Enabled extensions and core features.
    pub ext: VkExtensions,
    /// Physical device / driver metadata.
    pub driver: VkDriverInfo,
    drm_device: Option<DrmDeviceId>,
    decode_queue_lock: Mutex<()>,
    compute_queue_lock: Mutex<()>,
    shared_compute: Mutex<Option<SharedComputeObjects>>,
    vram_bytes: AtomicU64,
}

// SAFETY: `VkContext` owns immutable Vulkan handles; host queue access is externally
// synchronized via `decode_queue_lock`/`compute_queue_lock` and VRAM accounting uses `AtomicU64`.
unsafe impl Send for VkContext {}
// SAFETY: all interior mutation uses `Mutex<()>` (queue access) or `AtomicU64` (VRAM counter).
unsafe impl Sync for VkContext {}

struct InstanceGuard {
    instance: vk::VkInstance,
    destroy: Option<vk::PFN_vkDestroyInstance>,
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        if !self.instance.is_null()
            && let Some(destroy) = self.destroy
        {
            // SAFETY: `self.instance` was created by `vkCreateInstance` and ownership
            // was not transferred out before an error occurred.
            unsafe { destroy(self.instance, null()) };
        }
    }
}

struct DeviceGuard {
    device: vk::VkDevice,
    destroy: Option<vk::PFN_vkDestroyDevice>,
}

impl Drop for DeviceGuard {
    fn drop(&mut self) {
        if !self.device.is_null()
            && let Some(destroy) = self.destroy
        {
            // SAFETY: `self.device` was created by `vkCreateDevice` and ownership
            // was not transferred out before an error occurred.
            unsafe { destroy(self.device, null()) };
        }
    }
}

fn cstr_from_array(buf: &[c_char]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let bytes: Vec<u8> = buf[..len].iter().map(|&c| c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn has_ext(exts: &[vk::VkExtensionProperties], target: &CStr) -> bool {
    let want = target.to_bytes();
    exts.iter().any(|e| {
        let len = e.extension_name.iter().position(|&c| c == 0).unwrap_or(e.extension_name.len());
        len == want.len() && e.extension_name[..len].iter().zip(want.iter()).all(|(&a, &b)| (a as u8) == b)
    })
}

fn enumerate_device_exts(
    inst_fn: &vk::InstanceFn,
    phys: vk::VkPhysicalDevice,
) -> Result<Vec<vk::VkExtensionProperties>, String> {
    let mut count = 0u32;
    // SAFETY: valid physical device and count out-pointer.
    let r =
        unsafe { (inst_fn.enumerate_device_extension_properties)(phys, null(), &raw mut count, null_mut()) };
    vk::vk_ok(r)
        .map_err(|e| format!("vkEnumerateDeviceExtensionProperties count: {}", vk::vk_result_name(e)))?;
    if count == 0 {
        return Ok(Vec::new());
    }
    let mut out = vec![vk::VkExtensionProperties::default(); count as usize];
    // SAFETY: `out` has capacity `count` matching the prior count query.
    let r = unsafe {
        (inst_fn.enumerate_device_extension_properties)(phys, null(), &raw mut count, out.as_mut_ptr())
    };
    if r != vk::VK_SUCCESS && r != vk::VK_INCOMPLETE {
        return Err(format!("vkEnumerateDeviceExtensionProperties: {}", vk::vk_result_name(r)));
    }
    out.truncate(count as usize);
    Ok(out)
}

struct CandidateDevice {
    phys: vk::VkPhysicalDevice,
    score: u32,
    queues: SelectedQueues,
    driver: VkDriverInfo,
    limits: vk::VkPhysicalDeviceLimits,
    exts: Vec<vk::VkExtensionProperties>,
    has_drm_ext: bool,
    drm_device: Option<DrmDeviceId>,
    enable_h264: bool,
    enable_h265: bool,
    enable_av1: bool,
    enable_vp9: bool,
    enable_m1: bool,
    enable_m2: bool,
    enable_write_without_fmt: bool,
}

#[derive(Clone, Copy)]
struct VkTeardownHandles {
    instance: vk::VkInstance,
    destroy_instance: vk::PFN_vkDestroyInstance,
    device: vk::VkDevice,
    device_wait_idle: vk::PFN_vkDeviceWaitIdle,
    destroy_device: vk::PFN_vkDestroyDevice,
    shared_compute: Option<SharedComputeObjects>,
    destroy_pipeline: vk::PFN_vkDestroyPipeline,
    destroy_pipeline_layout: vk::PFN_vkDestroyPipelineLayout,
    destroy_descriptor_set_layout: vk::PFN_vkDestroyDescriptorSetLayout,
    destroy_sampler: vk::PFN_vkDestroySampler,
}

impl VkTeardownHandles {
    fn destroy(self) {
        // SAFETY: `VkContext::drop` runs only after the last `Arc<VkContext>` is released,
        // meaning all child Vulkan objects have already been destroyed. Shared immutable
        // compute objects are destroyed after `vkDeviceWaitIdle` and before `vkDestroyDevice`,
        // then both `VkDevice` and `VkInstance` are destroyed so drivers release all VRAM.
        unsafe {
            if !self.device.is_null() {
                let _ = (self.device_wait_idle)(self.device);
                if let Some(sc) = self.shared_compute {
                    if let Some(p) = sc.pipe_formatless
                        && !p.is_null()
                    {
                        (self.destroy_pipeline)(self.device, p, null());
                    }
                    if !sc.pipe_rgba8.is_null() {
                        (self.destroy_pipeline)(self.device, sc.pipe_rgba8, null());
                    }
                    if !sc.pipe_layout.is_null() {
                        (self.destroy_pipeline_layout)(self.device, sc.pipe_layout, null());
                    }
                    if !sc.set_layout.is_null() {
                        (self.destroy_descriptor_set_layout)(self.device, sc.set_layout, null());
                    }
                    if !sc.sampler.is_null() {
                        (self.destroy_sampler)(self.device, sc.sampler, null());
                    }
                }
                (self.destroy_device)(self.device, null());
            }
            if !self.instance.is_null() {
                (self.destroy_instance)(self.instance, null());
            }
        }
    }
}

impl VkContext {
    /// Create a shared Vulkan 1.3 Video context matching `preferred_drm` via
    /// `VK_EXT_physical_device_drm` when `Some` (rejecting known mismatched devices so
    /// hybrid systems do not wake an unrelated dGPU for cross-GPU DMA-BUF export, while
    /// still permitting devices when `preferred_drm` is `None` or the DRM extension is
    /// absent).
    ///
    /// Runs instance/device creation on a clean non-EGL helper thread so Vulkan ICDs that
    /// share thread-local state with EGL cannot disturb a live `EGLContext` bound on the
    /// caller's thread. Enables every decode codec extension (`H.264`, `H.265`, `AV1`,
    /// `VP9`) supported by the chosen device and its decode queue family.
    pub fn create(preferred_drm: Option<DrmDeviceId>) -> Result<Arc<Self>, String> {
        // Clone once so an inline fallback stays available only if OS thread creation fails.
        let fallback_drm = preferred_drm.clone();
        match std::thread::Builder::new()
            .name("vk-ctx".into())
            .spawn(move || Self::create_inline(preferred_drm))
        {
            Ok(handle) => match handle.join() {
                Ok(res) => res,
                Err(_) => Err("Vulkan context init helper thread panicked".to_owned()),
            },
            Err(_) => Self::create_inline(fallback_drm),
        }
    }

    fn create_inline(preferred_drm: Option<DrmDeviceId>) -> Result<Arc<Self>, String> {
        let lib = vk::VkLibrary::open()?;
        if let Some(enum_ver) = lib.enumerate_instance_version {
            let mut api_ver = 0u32;
            // SAFETY: valid out-pointer.
            let r = unsafe { enum_ver(&raw mut api_ver) };
            if r == vk::VK_SUCCESS && api_ver < vk::VK_API_VERSION_1_3 {
                return Err(format!(
                    "Vulkan loader API version 0x{api_ver:x} < 1.3 required for Vulkan Video"
                ));
            }
        }

        let app_info = vk::VkApplicationInfo {
            p_application_name: c"wepaper".as_ptr(),
            application_version: 1,
            p_engine_name: c"wepaper-vk-video".as_ptr(),
            engine_version: 1,
            api_version: vk::VK_API_VERSION_1_3,
            ..Default::default()
        };
        let inst_ci =
            vk::VkInstanceCreateInfo { p_application_info: &raw const app_info, ..Default::default() };
        let mut instance = vk::VkInstance::NULL;
        // SAFETY: `inst_ci` points to live stack `app_info`; no layers or WSI extensions.
        let r = unsafe { (lib.create_instance)(&raw const inst_ci, null(), &raw mut instance) };
        vk::vk_ok(r).map_err(|e| format!("vkCreateInstance: {}", vk::vk_result_name(e)))?;

        // SAFETY: `instance` was just created by `vkCreateInstance`.
        let inst_fn = unsafe { lib.load_instance(instance) }?;
        let mut inst_guard = InstanceGuard { instance, destroy: Some(inst_fn.destroy_instance) };

        if inst_fn.get_physical_device_video_capabilities_khr.is_none()
            || inst_fn.get_physical_device_video_format_properties_khr.is_none()
        {
            return Err("Vulkan instance missing KHR video capability entry points".to_owned());
        }

        let mut phys_count = 0u32;
        // SAFETY: live instance and valid count out-pointer.
        let r = unsafe { (inst_fn.enumerate_physical_devices)(instance, &raw mut phys_count, null_mut()) };
        vk::vk_ok(r).map_err(|e| format!("vkEnumeratePhysicalDevices count: {}", vk::vk_result_name(e)))?;
        if phys_count == 0 {
            return Err("no Vulkan physical devices found".to_owned());
        }
        let mut phys_list = vec![vk::VkPhysicalDevice::NULL; phys_count as usize];
        // SAFETY: `phys_list` has length `phys_count`.
        let r = unsafe {
            (inst_fn.enumerate_physical_devices)(instance, &raw mut phys_count, phys_list.as_mut_ptr())
        };
        if r != vk::VK_SUCCESS && r != vk::VK_INCOMPLETE {
            return Err(format!("vkEnumeratePhysicalDevices: {}", vk::vk_result_name(r)));
        }
        phys_list.truncate(phys_count as usize);

        let mut best: Option<CandidateDevice> = None;
        let mut last_skip_reason = String::new();

        for &phys in &phys_list {
            let mut base_props = vk::VkPhysicalDeviceProperties::default();
            // SAFETY: Vulkan 1.0 core query valid for any physical device.
            unsafe { (inst_fn.get_physical_device_properties)(phys, &raw mut base_props) };

            let dev_name = cstr_from_array(&base_props.device_name);
            if base_props.api_version < vk::VK_API_VERSION_1_3 {
                last_skip_reason = format!("{dev_name}: Vulkan API < 1.3");
                continue;
            }

            let exts = match enumerate_device_exts(&inst_fn, phys) {
                Ok(e) => e,
                Err(err) => {
                    last_skip_reason = err;
                    continue;
                }
            };

            let has_drm_ext = has_ext(&exts, vk::VK_EXT_PHYSICAL_DEVICE_DRM_EXTENSION_NAME);
            let has_drv_props = base_props.api_version >= vk::vk_make_api_version(0, 1, 2, 0)
                || has_ext(&exts, vk::VK_KHR_DRIVER_PROPERTIES_EXTENSION_NAME);
            let mut drm_props = vk::VkPhysicalDeviceDrmPropertiesEXT::default();
            let mut drv_props = vk::VkPhysicalDeviceDriverProperties::default();
            let mut props_next: *mut c_void = null_mut();
            if has_drm_ext {
                drm_props.p_next = props_next;
                props_next = (&raw mut drm_props).cast();
            }
            if has_drv_props {
                drv_props.p_next = props_next;
                props_next = (&raw mut drv_props).cast();
            }
            let mut props2 = vk::VkPhysicalDeviceProperties2 { p_next: props_next, ..Default::default() };
            if !props_next.is_null() {
                // SAFETY: `props2` chains only extensions/core-1.2 structs supported by `phys`.
                unsafe { (inst_fn.get_physical_device_properties2)(phys, &raw mut props2) };
            } else {
                props2.properties = base_props;
            }

            let (drm_allowed, drm_matched) =
                drm_device_allowed(preferred_drm.as_ref(), has_drm_ext, &drm_props);
            if !drm_allowed {
                last_skip_reason = format!("{dev_name}: DRM device mismatch");
                continue;
            }

            if !has_ext(&exts, vk::VK_KHR_VIDEO_QUEUE_EXTENSION_NAME)
                || !has_ext(&exts, vk::VK_KHR_VIDEO_DECODE_QUEUE_EXTENSION_NAME)
            {
                last_skip_reason = format!("{dev_name}: missing VK_KHR_video_decode_queue");
                continue;
            }

            let adv_h264 = has_ext(&exts, vk::VK_KHR_VIDEO_DECODE_H264_EXTENSION_NAME);
            let adv_h265 = has_ext(&exts, vk::VK_KHR_VIDEO_DECODE_H265_EXTENSION_NAME);
            let adv_av1 = has_ext(&exts, vk::VK_KHR_VIDEO_DECODE_AV1_EXTENSION_NAME);
            let adv_vp9 = has_ext(&exts, vk::VK_KHR_VIDEO_DECODE_VP9_EXTENSION_NAME);
            if !(adv_h264 || adv_h265 || adv_av1 || adv_vp9) {
                last_skip_reason = format!("{dev_name}: no Vulkan Video decode codec extensions");
                continue;
            }

            let adv_m1 = has_ext(&exts, vk::VK_KHR_VIDEO_MAINTENANCE_1_EXTENSION_NAME);
            let adv_m2 = has_ext(&exts, vk::VK_KHR_VIDEO_MAINTENANCE_2_EXTENSION_NAME);

            let mut feat13 = vk::VkPhysicalDeviceVulkan13Features::default();
            let mut feat_m1 = vk::VkPhysicalDeviceVideoMaintenance1FeaturesKHR::default();
            let mut feat_m2 = vk::VkPhysicalDeviceVideoMaintenance2FeaturesKHR::default();
            let mut feat_vp9 = vk::VkPhysicalDeviceVideoDecodeVP9FeaturesKHR::default();
            let mut tail: *mut c_void = (&raw mut feat13).cast();
            if adv_m1 {
                feat_m1.p_next = tail;
                tail = (&raw mut feat_m1).cast();
            }
            if adv_m2 {
                feat_m2.p_next = tail;
                tail = (&raw mut feat_m2).cast();
            }
            if adv_vp9 {
                feat_vp9.p_next = tail;
                tail = (&raw mut feat_vp9).cast();
            }
            let mut avail_feats2 = vk::VkPhysicalDeviceFeatures2 { p_next: tail, ..Default::default() };
            // SAFETY: `avail_feats2` chains only extensions advertised by `phys`.
            unsafe { (inst_fn.get_physical_device_features2)(phys, &raw mut avail_feats2) };

            if feat13.synchronization2 == 0 {
                last_skip_reason = format!("{dev_name}: synchronization2 feature unsupported");
                continue;
            }

            let feat_vp9_ok = adv_vp9 && feat_vp9.video_decode_vp9 != 0;
            let mut candidate_ops: vk::VkFlags = 0;
            if adv_h264 {
                candidate_ops |= vk::VK_VIDEO_CODEC_OPERATION_DECODE_H264_BIT_KHR;
            }
            if adv_h265 {
                candidate_ops |= vk::VK_VIDEO_CODEC_OPERATION_DECODE_H265_BIT_KHR;
            }
            if adv_av1 {
                candidate_ops |= vk::VK_VIDEO_CODEC_OPERATION_DECODE_AV1_BIT_KHR;
            }
            if feat_vp9_ok {
                candidate_ops |= vk::VK_VIDEO_CODEC_OPERATION_DECODE_VP9_BIT_KHR;
            }
            if candidate_ops == 0 {
                last_skip_reason = format!("{dev_name}: no enabled Vulkan Video decode codecs");
                continue;
            }

            let mut qf_count = 0u32;
            // SAFETY: live physical device and count out-pointer.
            unsafe {
                (inst_fn.get_physical_device_queue_family_properties2)(phys, &raw mut qf_count, null_mut());
            }
            if qf_count == 0 {
                continue;
            }
            let n = qf_count as usize;
            let mut qf_props2 = vec![vk::VkQueueFamilyProperties2::default(); n];
            let mut qf_video = vec![vk::VkQueueFamilyVideoPropertiesKHR::default(); n];
            let mut qf_status = vec![vk::VkQueueFamilyQueryResultStatusPropertiesKHR::default(); n];
            for i in 0..n {
                qf_video[i].p_next = (&raw mut qf_status[i]).cast();
                qf_props2[i].p_next = (&raw mut qf_video[i]).cast();
            }
            // SAFETY: each `qf_props2[i]` chains `qf_video[i] -> qf_status[i]` backed by live Vecs.
            unsafe {
                (inst_fn.get_physical_device_queue_family_properties2)(
                    phys,
                    &raw mut qf_count,
                    qf_props2.as_mut_ptr(),
                );
            }
            let summaries: Vec<QueueFamilySummary> = (0..n)
                .map(|i| QueueFamilySummary {
                    queue_flags: qf_props2[i].queue_family_properties.queue_flags,
                    queue_count: qf_props2[i].queue_family_properties.queue_count,
                    video_codec_ops: qf_video[i].video_codec_operations,
                    query_result_status: qf_status[i].query_result_status_support != 0,
                })
                .collect();

            let Some(queues) = select_queue_families(&summaries, candidate_ops) else {
                last_skip_reason = format!("{dev_name}: no queue family pair for video decode + compute");
                continue;
            };

            let matched_ops = queues.decode_codec_ops & candidate_ops;
            let enable_h264 = (matched_ops & vk::VK_VIDEO_CODEC_OPERATION_DECODE_H264_BIT_KHR) != 0;
            let enable_h265 = (matched_ops & vk::VK_VIDEO_CODEC_OPERATION_DECODE_H265_BIT_KHR) != 0;
            let enable_av1 = (matched_ops & vk::VK_VIDEO_CODEC_OPERATION_DECODE_AV1_BIT_KHR) != 0;
            let enable_vp9 = (matched_ops & vk::VK_VIDEO_CODEC_OPERATION_DECODE_VP9_BIT_KHR) != 0;
            let enable_m1 = adv_m1 && feat_m1.video_maintenance1 != 0;
            let enable_m2 = adv_m2 && feat_m2.video_maintenance2 != 0;
            let enable_write_without_fmt =
                avail_feats2.features.shader_storage_image_write_without_format != 0;

            let supports_dmabuf = has_ext(&exts, vk::VK_KHR_EXTERNAL_MEMORY_FD_EXTENSION_NAME)
                && has_ext(&exts, vk::VK_EXT_EXTERNAL_MEMORY_DMA_BUF_EXTENSION_NAME);

            let score = score_physical_device(
                drm_matched,
                props2.properties.device_type,
                supports_dmabuf,
                matched_ops.count_ones(),
            );
            if best.as_ref().is_none_or(|cur| score > cur.score) {
                let mut drm_device = if has_drm_ext { drm_device_id_from_vk_props(&drm_props) } else { None };
                if let (Some(dev), Some(pref)) = (drm_device.as_mut(), preferred_drm.as_ref())
                    && dev.is_render == pref.is_render
                    && dev.major == pref.major
                    && dev.minor == pref.minor
                {
                    dev.render_node = pref.render_node.clone();
                }

                let driver = VkDriverInfo {
                    driver_id: drv_props.driver_id,
                    driver_name: cstr_from_array(&drv_props.driver_name),
                    driver_info: cstr_from_array(&drv_props.driver_info),
                    conformance_version: drv_props.conformance_version,
                    device_name: dev_name,
                    vendor_id: props2.properties.vendor_id,
                    device_id: props2.properties.device_id,
                };
                best = Some(CandidateDevice {
                    phys,
                    score,
                    queues,
                    driver,
                    limits: props2.properties.limits,
                    exts,
                    has_drm_ext,
                    drm_device,
                    enable_h264,
                    enable_h265,
                    enable_av1,
                    enable_vp9,
                    enable_m1,
                    enable_m2,
                    enable_write_without_fmt,
                });
            }
        }

        let cand = best.ok_or_else(|| {
            if last_skip_reason.is_empty() {
                "no compatible Vulkan Video GPU found".to_owned()
            } else {
                format!("no compatible Vulkan Video GPU: {last_skip_reason}")
            }
        })?;

        let enable_ext_mem_fd = has_ext(&cand.exts, vk::VK_KHR_EXTERNAL_MEMORY_FD_EXTENSION_NAME);
        let enable_dma_buf =
            enable_ext_mem_fd && has_ext(&cand.exts, vk::VK_EXT_EXTERNAL_MEMORY_DMA_BUF_EXTENSION_NAME);
        let enable_drm_mod =
            enable_dma_buf && has_ext(&cand.exts, vk::VK_EXT_IMAGE_DRM_FORMAT_MODIFIER_EXTENSION_NAME);
        let enable_foreign = has_ext(&cand.exts, vk::VK_EXT_QUEUE_FAMILY_FOREIGN_EXTENSION_NAME);

        let mut enabled_ext_names: Vec<*const c_char> = Vec::with_capacity(14);
        enabled_ext_names.push(vk::VK_KHR_VIDEO_QUEUE_EXTENSION_NAME.as_ptr());
        enabled_ext_names.push(vk::VK_KHR_VIDEO_DECODE_QUEUE_EXTENSION_NAME.as_ptr());
        if cand.enable_h264 {
            enabled_ext_names.push(vk::VK_KHR_VIDEO_DECODE_H264_EXTENSION_NAME.as_ptr());
        }
        if cand.enable_h265 {
            enabled_ext_names.push(vk::VK_KHR_VIDEO_DECODE_H265_EXTENSION_NAME.as_ptr());
        }
        if cand.enable_av1 {
            enabled_ext_names.push(vk::VK_KHR_VIDEO_DECODE_AV1_EXTENSION_NAME.as_ptr());
        }
        if cand.enable_vp9 {
            enabled_ext_names.push(vk::VK_KHR_VIDEO_DECODE_VP9_EXTENSION_NAME.as_ptr());
        }
        if cand.enable_m1 {
            enabled_ext_names.push(vk::VK_KHR_VIDEO_MAINTENANCE_1_EXTENSION_NAME.as_ptr());
        }
        if cand.enable_m2 {
            enabled_ext_names.push(vk::VK_KHR_VIDEO_MAINTENANCE_2_EXTENSION_NAME.as_ptr());
        }
        if enable_ext_mem_fd {
            enabled_ext_names.push(vk::VK_KHR_EXTERNAL_MEMORY_FD_EXTENSION_NAME.as_ptr());
        }
        if enable_dma_buf {
            enabled_ext_names.push(vk::VK_EXT_EXTERNAL_MEMORY_DMA_BUF_EXTENSION_NAME.as_ptr());
        }
        if enable_drm_mod {
            enabled_ext_names.push(vk::VK_EXT_IMAGE_DRM_FORMAT_MODIFIER_EXTENSION_NAME.as_ptr());
        }
        if enable_foreign {
            enabled_ext_names.push(vk::VK_EXT_QUEUE_FAMILY_FOREIGN_EXTENSION_NAME.as_ptr());
        }

        let mut en_feat13 =
            vk::VkPhysicalDeviceVulkan13Features { synchronization2: vk::VK_TRUE, ..Default::default() };
        let mut en_m1 = vk::VkPhysicalDeviceVideoMaintenance1FeaturesKHR {
            video_maintenance1: vk::VK_TRUE,
            ..Default::default()
        };
        let mut en_m2 = vk::VkPhysicalDeviceVideoMaintenance2FeaturesKHR {
            video_maintenance2: vk::VK_TRUE,
            ..Default::default()
        };
        let mut en_vp9 = vk::VkPhysicalDeviceVideoDecodeVP9FeaturesKHR {
            video_decode_vp9: vk::VK_TRUE,
            ..Default::default()
        };
        let mut en_tail: *mut c_void = (&raw mut en_feat13).cast();
        if cand.enable_m1 {
            en_m1.p_next = en_tail;
            en_tail = (&raw mut en_m1).cast();
        }
        if cand.enable_m2 {
            en_m2.p_next = en_tail;
            en_tail = (&raw mut en_m2).cast();
        }
        if cand.enable_vp9 {
            en_vp9.p_next = en_tail;
            en_tail = (&raw mut en_vp9).cast();
        }
        let mut en_feats2 = vk::VkPhysicalDeviceFeatures2 { p_next: en_tail, ..Default::default() };
        if cand.enable_write_without_fmt {
            en_feats2.features.shader_storage_image_write_without_format = vk::VK_TRUE;
        }

        let priority = 1.0_f32;
        let mut queue_cis: [vk::VkDeviceQueueCreateInfo; 2] = [Default::default(); 2];
        let queue_ci_count = if cand.queues.decode_qf == cand.queues.compute_qf {
            queue_cis[0] = vk::VkDeviceQueueCreateInfo {
                queue_family_index: cand.queues.decode_qf,
                queue_count: 1,
                p_queue_priorities: &raw const priority,
                ..Default::default()
            };
            1
        } else {
            queue_cis[0] = vk::VkDeviceQueueCreateInfo {
                queue_family_index: cand.queues.decode_qf,
                queue_count: 1,
                p_queue_priorities: &raw const priority,
                ..Default::default()
            };
            queue_cis[1] = vk::VkDeviceQueueCreateInfo {
                queue_family_index: cand.queues.compute_qf,
                queue_count: 1,
                p_queue_priorities: &raw const priority,
                ..Default::default()
            };
            2
        };

        // Per VUID-VkDeviceCreateInfo-pNext-00373, `p_enabled_features` must be NULL
        // when `VkPhysicalDeviceFeatures2` is chained in `p_next`.
        let dev_ci = vk::VkDeviceCreateInfo {
            p_next: (&raw const en_feats2).cast(),
            queue_create_info_count: queue_ci_count,
            p_queue_create_infos: queue_cis.as_ptr(),
            enabled_extension_count: enabled_ext_names.len() as u32,
            pp_enabled_extension_names: enabled_ext_names.as_ptr(),
            p_enabled_features: null(),
            ..Default::default()
        };

        let mut device = vk::VkDevice::NULL;
        // SAFETY: `dev_ci` and all chained feature/queue/extension pointers stay live on stack.
        let r = unsafe { (inst_fn.create_device)(cand.phys, &raw const dev_ci, null(), &raw mut device) };
        vk::vk_ok(r).map_err(|e| {
            format!("vkCreateDevice ({}): {}", cand.driver.device_name, vk::vk_result_name(e))
        })?;

        // SAFETY: `device` was just created from `instance`.
        let dev_fn = unsafe { inst_fn.load_device(device) }?;
        let mut dev_guard = DeviceGuard { device, destroy: Some(dev_fn.destroy_device) };

        if !dev_fn.has_video_decode_fns() {
            return Err(format!(
                "{}: Vulkan Video decode device functions failed to resolve",
                cand.driver.device_name
            ));
        }

        let mut decode_queue = vk::VkQueue::NULL;
        let mut compute_queue = vk::VkQueue::NULL;
        // SAFETY: both queue families were created with `queue_count = 1`.
        unsafe {
            (dev_fn.get_device_queue)(device, cand.queues.decode_qf, 0, &raw mut decode_queue);
            (dev_fn.get_device_queue)(device, cand.queues.compute_qf, 0, &raw mut compute_queue);
        }

        let mut mem_props = vk::VkPhysicalDeviceMemoryProperties::default();
        // SAFETY: `cand.phys` is a valid physical device.
        unsafe { (inst_fn.get_physical_device_memory_properties)(cand.phys, &raw mut mem_props) };

        let ext = VkExtensions {
            video_queue: true,
            video_decode_queue: true,
            video_decode_h264: cand.enable_h264,
            video_decode_h265: cand.enable_h265,
            video_decode_av1: cand.enable_av1,
            video_decode_vp9: cand.enable_vp9,
            video_maintenance1: cand.enable_m1,
            video_maintenance2: cand.enable_m2,
            external_memory_fd: enable_ext_mem_fd,
            external_memory_dma_buf: enable_dma_buf,
            image_drm_format_modifier: enable_drm_mod,
            queue_family_foreign: enable_foreign,
            physical_device_drm: cand.has_drm_ext,
            storage_write_without_format: cand.enable_write_without_fmt,
        };

        // Transfer ownership out of guards into `VkContext`.
        dev_guard.device = vk::VkDevice::NULL;
        inst_guard.instance = vk::VkInstance::NULL;

        Ok(Arc::new(Self {
            instance,
            inst_fn,
            phys: cand.phys,
            device,
            dev_fn,
            decode_qf: cand.queues.decode_qf,
            decode_queue,
            compute_qf: cand.queues.compute_qf,
            compute_queue,
            decode_codec_ops: cand.queues.decode_codec_ops,
            decode_query_result_status: cand.queues.decode_query_result_status,
            mem_props,
            limits: cand.limits,
            ext,
            driver: cand.driver,
            drm_device: cand.drm_device,
            decode_queue_lock: Mutex::new(()),
            compute_queue_lock: Mutex::new(()),
            shared_compute: Mutex::new(None),
            vram_bytes: AtomicU64::new(0),
        }))
    }

    /// Whether this Vulkan device and decode queue family support `codec`.
    #[inline]
    pub fn supports_codec(&self, codec: VkCodec) -> bool {
        let ext_ok = match codec {
            VkCodec::H264 => self.ext.video_decode_h264,
            VkCodec::H265 => self.ext.video_decode_h265,
            VkCodec::Av1 => self.ext.video_decode_av1,
            VkCodec::Vp9 => self.ext.video_decode_vp9,
        };
        ext_ok && (self.decode_codec_ops & codec.codec_op()) != 0
    }

    /// DRM device identity reported by `VK_EXT_physical_device_drm` for this GPU, if available.
    #[inline]
    pub fn drm_device_id(&self) -> Option<DrmDeviceId> {
        self.drm_device.clone()
    }

    /// Submit one `VkSubmitInfo2` on `decode_queue` while holding the decode queue mutex.
    ///
    /// Releases the lock immediately after `vkQueueSubmit2` returns so concurrent streams
    /// overlap GPU execution while waiting on their own per-stream fences.
    ///
    /// # Safety
    /// All command buffers referenced by `submit` must be executable on `decode_qf` and
    /// `fence` must be an unsignaled, idle `VkFence` belonging to `self.device`.
    pub unsafe fn submit_decode_queue(&self, submit: &vk::VkSubmitInfo2, fence: vk::VkFence) -> vk::VkResult {
        let _guard = self.decode_queue_lock.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: caller guarantees `submit` and `fence` validity; queue access is serialized by `_guard`.
        unsafe { (self.dev_fn.queue_submit2)(self.decode_queue, 1, submit, fence) }
    }

    /// Submit one `VkSubmitInfo2` on `compute_queue` while holding the compute queue mutex
    /// (or the shared decode queue mutex when `decode_qf == compute_qf`).
    ///
    /// # Safety
    /// All command buffers referenced by `submit` must be executable on `compute_qf` and
    /// `fence` must be an unsignaled, idle `VkFence` belonging to `self.device`.
    pub unsafe fn submit_compute_queue(
        &self,
        submit: &vk::VkSubmitInfo2,
        fence: vk::VkFence,
    ) -> vk::VkResult {
        let lock = if self.decode_qf == self.compute_qf {
            &self.decode_queue_lock
        } else {
            &self.compute_queue_lock
        };
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: caller guarantees `submit` and `fence` validity; queue access is serialized by `_guard`.
        unsafe { (self.dev_fn.queue_submit2)(self.compute_queue, 1, submit, fence) }
    }

    /// Wait for `decode_queue` to become idle while holding its queue synchronization lock.
    pub fn wait_decode_queue_idle(&self) {
        let _guard = self.decode_queue_lock.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: `self.decode_queue` belongs to live `self.device` and is externally synchronized.
        unsafe {
            let _ = (self.dev_fn.queue_wait_idle)(self.decode_queue);
        }
    }

    /// Wait for `compute_queue` to become idle while holding its queue synchronization lock
    /// (sharing the decode lock when `decode_qf == compute_qf`).
    pub fn wait_compute_queue_idle(&self) {
        let lock = if self.decode_qf == self.compute_qf {
            &self.decode_queue_lock
        } else {
            &self.compute_queue_lock
        };
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: `self.compute_queue` belongs to live `self.device` and is externally synchronized.
        unsafe {
            let _ = (self.dev_fn.queue_wait_idle)(self.compute_queue);
        }
    }

    /// Return the device-shared immutable compute objects, initializing them once via `init`
    /// under an internal mutex so concurrent streams share a single compiled SPIR-V pipeline set.
    pub fn get_or_init_compute_objects(
        &self,
        init: impl FnOnce(&Self) -> Result<SharedComputeObjects, String>,
    ) -> Result<SharedComputeObjects, String> {
        let mut guard = self.shared_compute.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(objs) = *guard {
            return Ok(objs);
        }
        let objs = init(self)?;
        *guard = Some(objs);
        Ok(objs)
    }

    /// Find a memory type index matching `type_bits`, requiring `required` flags and
    /// preferring `preferred` flags when available.
    #[inline]
    pub fn find_memory_type(
        &self,
        type_bits: u32,
        required: vk::VkFlags,
        preferred: vk::VkFlags,
    ) -> Option<u32> {
        find_memory_type_in(&self.mem_props, type_bits, required, preferred)
    }

    /// Find a memory type index matching `type_bits` and `required` flags, preferring
    /// `preferred` flags while avoiding memory types carrying `avoided` flags (e.g.
    /// `DEVICE_LOCAL` on host-visible staging buffers) unless no other type matches.
    #[inline]
    pub fn find_memory_type_avoiding(
        &self,
        type_bits: u32,
        required: vk::VkFlags,
        preferred: vk::VkFlags,
        avoided: vk::VkFlags,
    ) -> Option<u32> {
        find_memory_type_avoiding_in(&self.mem_props, type_bits, required, preferred, avoided)
    }

    /// Whether memory type `mem_type_idx` is `DEVICE_LOCAL` (counted in [`Self::vram_bytes`]).
    #[inline]
    pub fn is_memory_device_local(&self, mem_type_idx: u32) -> bool {
        is_memory_device_local_in(&self.mem_props, mem_type_idx)
    }

    /// Whether memory type `mem_type_idx` is `HOST_COHERENT`.
    #[inline]
    pub fn is_memory_host_coherent(&self, mem_type_idx: u32) -> bool {
        let idx = mem_type_idx as usize;
        idx < (self.mem_props.memory_type_count as usize).min(vk::VK_MAX_MEMORY_TYPES)
            && (self.mem_props.memory_types[idx].property_flags & vk::VK_MEMORY_PROPERTY_HOST_COHERENT_BIT)
                != 0
    }

    /// Allocate `VkDeviceMemory` and account its size in [`Self::vram_bytes`] when the chosen
    /// memory type is `DEVICE_LOCAL`.
    pub fn alloc_memory(&self, info: &vk::VkMemoryAllocateInfo) -> Result<vk::VkDeviceMemory, String> {
        let mut mem = vk::VkDeviceMemory::NULL;
        // SAFETY: `self.device` is live and `info` is a valid `VkMemoryAllocateInfo`.
        let r = unsafe { (self.dev_fn.allocate_memory)(self.device, info, null(), &raw mut mem) };
        vk::vk_ok(r).map_err(|e| {
            format!(
                "vkAllocateMemory ({} bytes, type {}): {}",
                info.allocation_size,
                info.memory_type_index,
                vk::vk_result_name(e)
            )
        })?;
        if self.is_memory_device_local(info.memory_type_index) {
            self.vram_bytes.fetch_add(info.allocation_size, Ordering::Relaxed);
        }
        Ok(mem)
    }

    /// Free `VkDeviceMemory` previously allocated via [`Self::alloc_memory`], decrementing
    /// [`Self::vram_bytes`] only when `in_vram` is `true` (matching `DEVICE_LOCAL` at alloc time).
    pub fn free_memory_with_vram(&self, mem: vk::VkDeviceMemory, size: vk::VkDeviceSize, in_vram: bool) {
        if mem.is_null() {
            return;
        }
        // SAFETY: `mem` belongs to `self.device` and is no longer referenced by GPU work.
        unsafe { (self.dev_fn.free_memory)(self.device, mem, null()) };
        if !in_vram {
            return;
        }
        let mut cur = self.vram_bytes.load(Ordering::Relaxed);
        loop {
            let next = cur.saturating_sub(size);
            match self.vram_bytes.compare_exchange_weak(cur, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => break,
                Err(actual) => cur = actual,
            }
        }
    }

    /// Total `DEVICE_LOCAL` bytes currently allocated via [`Self::alloc_memory`] on this device.
    #[inline]
    pub fn vram_bytes(&self) -> u64 {
        self.vram_bytes.load(Ordering::Relaxed)
    }

    /// Whether the device can export Linux DMA-BUF fds from `VkDeviceMemory`.
    #[inline]
    pub fn supports_dmabuf_export(&self) -> bool {
        self.ext.external_memory_fd
            && self.ext.external_memory_dma_buf
            && self.dev_fn.get_memory_fd_khr.is_some()
    }

    /// Whether `decode_qf` and `compute_qf` are distinct queue families (requiring QFOT barriers).
    #[inline]
    pub fn needs_qf_transfer(&self) -> bool {
        self.decode_qf != self.compute_qf
    }
}

impl Drop for VkContext {
    fn drop(&mut self) {
        if self.device.is_null() && self.instance.is_null() {
            return;
        }
        let shared_compute = self.shared_compute.get_mut().unwrap_or_else(|e| e.into_inner()).take();
        let handles = VkTeardownHandles {
            instance: self.instance,
            destroy_instance: self.inst_fn.destroy_instance,
            device: self.device,
            device_wait_idle: self.dev_fn.device_wait_idle,
            destroy_device: self.dev_fn.destroy_device,
            shared_compute,
            destroy_pipeline: self.dev_fn.destroy_pipeline,
            destroy_pipeline_layout: self.dev_fn.destroy_pipeline_layout,
            destroy_descriptor_set_layout: self.dev_fn.destroy_descriptor_set_layout,
            destroy_sampler: self.dev_fn.destroy_sampler,
        };
        self.device = vk::VkDevice::NULL;
        self.instance = vk::VkInstance::NULL;

        // Destroy `VkDevice` + `VkInstance` on a clean non-EGL helper thread so drivers
        // sharing TLS between EGL and Vulkan never invalidate a live `EGLContext` on the
        // caller's thread. Join synchronously so `0 MiB` VRAM release completes before return.
        match std::thread::Builder::new().name("vk-ctx".into()).spawn(move || handles.destroy()) {
            Ok(handle) => {
                let _ = handle.join();
            }
            Err(_) => handles.destroy(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drm_device_matching_and_extraction() {
        let mut props = vk::VkPhysicalDeviceDrmPropertiesEXT {
            has_render: vk::VK_TRUE,
            render_major: 226,
            render_minor: 128,
            has_primary: vk::VK_TRUE,
            primary_major: 226,
            primary_minor: 0,
            ..Default::default()
        };

        let render = DrmDeviceId { render_node: None, major: 226, minor: 128, is_render: true };
        let primary = DrmDeviceId { render_node: None, major: 226, minor: 0, is_render: false };
        let other = DrmDeviceId { render_node: None, major: 226, minor: 129, is_render: true };
        assert!(match_drm_device(&props, &render));
        assert!(match_drm_device(&props, &primary));
        assert!(!match_drm_device(&props, &other));
        assert_eq!(drm_device_id_from_vk_props(&props), Some(render.clone()));

        props.has_render = vk::VK_FALSE;
        assert!(!match_drm_device(&props, &render));
        assert_eq!(drm_device_id_from_vk_props(&props), Some(primary));

        props.has_primary = vk::VK_FALSE;
        assert_eq!(drm_device_id_from_vk_props(&props), None);
    }

    #[test]
    fn drm_device_gate_rejects_known_mismatch_and_allows_none_or_missing_ext() {
        let props = vk::VkPhysicalDeviceDrmPropertiesEXT {
            has_render: vk::VK_TRUE,
            render_major: 226,
            render_minor: 128,
            has_primary: vk::VK_TRUE,
            primary_major: 226,
            primary_minor: 0,
            ..Default::default()
        };
        let same = DrmDeviceId { render_node: None, major: 226, minor: 128, is_render: true };
        let other = DrmDeviceId { render_node: None, major: 226, minor: 129, is_render: true };

        // Exact match on DRM-advertising GPU -> allowed + matched.
        assert_eq!(drm_device_allowed(Some(&same), true, &props), (true, true));
        // Hybrid GPU mismatch when VK_EXT_physical_device_drm is advertised -> rejected.
        assert_eq!(drm_device_allowed(Some(&other), true, &props), (false, false));
        // Device lacking VK_EXT_physical_device_drm -> still allowed (unmatched).
        assert_eq!(drm_device_allowed(Some(&other), false, &props), (true, false));
        // No preferred DRM device -> allowed (unmatched).
        assert_eq!(drm_device_allowed(None, true, &props), (true, false));
    }

    #[test]
    fn physical_device_scoring_prefers_drm_match_then_discrete_and_dmabuf() {
        let matched_igpu = score_physical_device(true, vk::VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU, true, 2);
        let unmatched_dgpu = score_physical_device(false, vk::VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU, true, 4);
        assert!(matched_igpu > unmatched_dgpu);

        let dgpu_dmabuf = score_physical_device(false, vk::VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU, true, 4);
        let igpu_dmabuf = score_physical_device(false, vk::VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU, true, 4);
        let dgpu_no_dmabuf = score_physical_device(false, vk::VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU, false, 4);
        assert!(dgpu_dmabuf > igpu_dmabuf);
        assert!(dgpu_dmabuf > dgpu_no_dmabuf);
    }

    #[test]
    fn queue_selection_prefers_richest_decode_family_and_universal_compute() {
        let fams = [
            QueueFamilySummary {
                queue_flags: vk::VK_QUEUE_GRAPHICS_BIT | vk::VK_QUEUE_COMPUTE_BIT | vk::VK_QUEUE_TRANSFER_BIT,
                queue_count: 16,
                video_codec_ops: 0,
                query_result_status: false,
            },
            QueueFamilySummary {
                queue_flags: vk::VK_QUEUE_VIDEO_DECODE_BIT_KHR,
                queue_count: 1,
                video_codec_ops: vk::VK_VIDEO_CODEC_OPERATION_DECODE_H264_BIT_KHR,
                query_result_status: true,
            },
            QueueFamilySummary {
                queue_flags: vk::VK_QUEUE_VIDEO_DECODE_BIT_KHR,
                queue_count: 1,
                video_codec_ops: vk::VK_VIDEO_CODEC_OPERATION_DECODE_H264_BIT_KHR
                    | vk::VK_VIDEO_CODEC_OPERATION_DECODE_H265_BIT_KHR
                    | vk::VK_VIDEO_CODEC_OPERATION_DECODE_AV1_BIT_KHR,
                query_result_status: true,
            },
        ];

        let sel = select_queue_families(&fams, ALL_DECODE_CODEC_OPS).expect("decode+compute queues");
        assert_eq!(sel.decode_qf, 2);
        assert_eq!(sel.compute_qf, 0);
        assert!(sel.decode_query_result_status);
        assert!(select_queue_families(&fams, vk::VK_VIDEO_CODEC_OPERATION_DECODE_VP9_BIT_KHR).is_none());
    }

    #[test]
    fn queue_selection_prefers_unified_decode_compute_family() {
        let fams = [
            QueueFamilySummary {
                queue_flags: vk::VK_QUEUE_GRAPHICS_BIT | vk::VK_QUEUE_COMPUTE_BIT,
                queue_count: 1,
                video_codec_ops: 0,
                query_result_status: false,
            },
            QueueFamilySummary {
                queue_flags: vk::VK_QUEUE_VIDEO_DECODE_BIT_KHR | vk::VK_QUEUE_COMPUTE_BIT,
                queue_count: 1,
                video_codec_ops: vk::VK_VIDEO_CODEC_OPERATION_DECODE_H264_BIT_KHR,
                query_result_status: true,
            },
        ];
        let sel = select_queue_families(&fams, ALL_DECODE_CODEC_OPS).expect("unified queue");
        assert_eq!(sel.decode_qf, 1);
        assert_eq!(sel.compute_qf, 1);
    }

    #[test]
    fn memory_type_selection_respects_required_and_preferred_fallback() {
        let mut mp = vk::VkPhysicalDeviceMemoryProperties { memory_type_count: 3, ..Default::default() };
        mp.memory_types[0].property_flags = vk::VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT;
        mp.memory_types[1].property_flags =
            vk::VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | vk::VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
        mp.memory_types[2].property_flags = vk::VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT
            | vk::VK_MEMORY_PROPERTY_HOST_COHERENT_BIT
            | vk::VK_MEMORY_PROPERTY_HOST_CACHED_BIT;

        assert_eq!(
            find_memory_type_in(
                &mp,
                0b111,
                vk::VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT,
                vk::VK_MEMORY_PROPERTY_HOST_CACHED_BIT | vk::VK_MEMORY_PROPERTY_HOST_COHERENT_BIT
            ),
            Some(2)
        );
        assert_eq!(
            find_memory_type_in(
                &mp,
                0b011,
                vk::VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT,
                vk::VK_MEMORY_PROPERTY_HOST_CACHED_BIT
            ),
            Some(1)
        );
        assert_eq!(find_memory_type_in(&mp, 0b010, 0, vk::VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT), Some(1));
    }

    #[test]
    fn memory_type_avoiding_prefers_system_ram_over_rebar_and_falls_back_on_apu() {
        // Discrete GPU with ReBAR type 0 (DEVICE_LOCAL | HOST_VISIBLE | HOST_COHERENT)
        // and system RAM type 1 (HOST_VISIBLE | HOST_COHERENT).
        let mut dgpu = vk::VkPhysicalDeviceMemoryProperties { memory_type_count: 3, ..Default::default() };
        dgpu.memory_types[0].property_flags = vk::VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT
            | vk::VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT
            | vk::VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
        dgpu.memory_types[1].property_flags =
            vk::VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | vk::VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
        dgpu.memory_types[2].property_flags = vk::VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT;

        assert_eq!(
            find_memory_type_avoiding_in(
                &dgpu,
                0b111,
                vk::VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT,
                vk::VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
                vk::VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,
            ),
            Some(1)
        );
        // If only type 0 (ReBAR) and type 2 (non-coherent sysram) are allowed, avoiding DEVICE_LOCAL
        // still picks type 2 over ReBAR.
        assert_eq!(
            find_memory_type_avoiding_in(
                &dgpu,
                0b101,
                vk::VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT,
                vk::VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
                vk::VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,
            ),
            Some(2)
        );
        assert!(is_memory_device_local_in(&dgpu, 0));
        assert!(!is_memory_device_local_in(&dgpu, 1));
        assert!(!is_memory_device_local_in(&dgpu, 99));

        // Unified-memory APU: every HOST_VISIBLE heap is also DEVICE_LOCAL -> clean fallback.
        let mut apu = vk::VkPhysicalDeviceMemoryProperties { memory_type_count: 1, ..Default::default() };
        apu.memory_types[0].property_flags = vk::VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT
            | vk::VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT
            | vk::VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
        assert_eq!(
            find_memory_type_avoiding_in(
                &apu,
                0b1,
                vk::VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT,
                vk::VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
                vk::VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,
            ),
            Some(0)
        );
    }

    #[test]
    fn av1_order_hints_quirk_version_boundary() {
        let mut drv = VkDriverInfo {
            driver_id: VK_DRIVER_ID_NVIDIA_PROPRIETARY,
            conformance_version: vk::VkConformanceVersion { major: 1, minor: 3, subminor: 8, patch: 2 },
            ..Default::default()
        };
        assert!(drv.av1_order_hints_quirk());
        drv.conformance_version.patch = 3;
        assert!(!drv.av1_order_hints_quirk());
        drv.conformance_version.patch = 0;
        drv.driver_id = VK_DRIVER_ID_MESA_RADV;
        assert!(!drv.av1_order_hints_quirk());
    }
}
