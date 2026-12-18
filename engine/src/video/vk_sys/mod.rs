//! Minimal, zero-dependency Vulkan 1.4.370 + Vulkan Video FFI bindings.
//!
//! Loaded lazily at runtime via `libc::dlopen("libvulkan.so.1", RTLD_NOW | RTLD_LOCAL | RTLD_NODELETE)`
//! with zero system Vulkan headers and zero external crates beyond `libc`.
//! Every struct layout (`size_of`, `align_of`, and every field `offset_of`) and
//! every `StdVideo*Flags` bitfield mask is verified at compile time against the
//! official Khronos Vulkan 1.4.370 LP64 C ABI.

#![allow(non_camel_case_types, non_snake_case, dead_code)]

pub mod codecs;
pub mod core;
pub mod video;

#[allow(unused_imports)]
pub use codecs::*;
#[allow(unused_imports)]
pub use core::*;
#[allow(unused_imports)]
pub use video::*;

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr::null_mut;

// ---------------------------------------------------------------------------
// Scalar aliases & API version helpers
// ---------------------------------------------------------------------------

pub type VkBool32 = u32;
pub type VkFlags = u32;
pub type VkFlags64 = u64;
pub type VkDeviceSize = u64;
pub type VkDeviceAddress = u64;
pub type VkResult = i32;
pub type VkStructureType = i32;
pub type VkFormat = i32;
pub type VkImageLayout = i32;
pub type VkImageTiling = i32;
pub type VkImageType = i32;
pub type VkImageViewType = i32;
pub type VkComponentSwizzle = i32;
pub type VkSharingMode = i32;
pub type VkFilter = i32;
pub type VkSamplerMipmapMode = i32;
pub type VkSamplerAddressMode = i32;
pub type VkBorderColor = i32;
pub type VkDescriptorType = i32;
pub type VkCommandBufferLevel = i32;
pub type VkPhysicalDeviceType = i32;
pub type VkQueryType = i32;
pub type VkObjectType = i32;

pub const VK_FALSE: VkBool32 = 0;
pub const VK_TRUE: VkBool32 = 1;

pub const VK_WHOLE_SIZE: VkDeviceSize = u64::MAX;
pub const VK_REMAINING_MIP_LEVELS: u32 = u32::MAX;
pub const VK_REMAINING_ARRAY_LAYERS: u32 = u32::MAX;
pub const VK_QUEUE_FAMILY_IGNORED: u32 = u32::MAX;
pub const VK_QUEUE_FAMILY_EXTERNAL: u32 = u32::MAX - 1;
pub const VK_QUEUE_FAMILY_FOREIGN_EXT: u32 = u32::MAX - 2;

pub const VK_MAX_PHYSICAL_DEVICE_NAME_SIZE: usize = 256;
pub const VK_UUID_SIZE: usize = 16;
pub const VK_MAX_EXTENSION_NAME_SIZE: usize = 256;
pub const VK_MAX_MEMORY_TYPES: usize = 32;
pub const VK_MAX_MEMORY_HEAPS: usize = 16;
pub const VK_MAX_DRIVER_NAME_SIZE: usize = 256;
pub const VK_MAX_DRIVER_INFO_SIZE: usize = 256;

#[inline]
pub const fn vk_make_api_version(variant: u32, major: u32, minor: u32, patch: u32) -> u32 {
    (variant << 29) | (major << 22) | (minor << 12) | patch
}

pub const VK_API_VERSION_1_3: u32 = vk_make_api_version(0, 1, 3, 0);
pub const VK_API_VERSION_1_4: u32 = vk_make_api_version(0, 1, 4, 0);

#[inline]
pub const fn vk_make_video_std_version(major: u32, minor: u32, patch: u32) -> u32 {
    (major << 22) | (minor << 12) | patch
}

// ---------------------------------------------------------------------------
// Extension name constants
// ---------------------------------------------------------------------------

pub const VK_KHR_VIDEO_QUEUE_EXTENSION_NAME: &CStr = c"VK_KHR_video_queue";
pub const VK_KHR_VIDEO_DECODE_QUEUE_EXTENSION_NAME: &CStr = c"VK_KHR_video_decode_queue";
pub const VK_KHR_VIDEO_DECODE_H264_EXTENSION_NAME: &CStr = c"VK_KHR_video_decode_h264";
pub const VK_KHR_VIDEO_DECODE_H265_EXTENSION_NAME: &CStr = c"VK_KHR_video_decode_h265";
pub const VK_KHR_VIDEO_DECODE_AV1_EXTENSION_NAME: &CStr = c"VK_KHR_video_decode_av1";
pub const VK_KHR_VIDEO_DECODE_VP9_EXTENSION_NAME: &CStr = c"VK_KHR_video_decode_vp9";
pub const VK_KHR_VIDEO_MAINTENANCE_1_EXTENSION_NAME: &CStr = c"VK_KHR_video_maintenance1";
pub const VK_KHR_VIDEO_MAINTENANCE_2_EXTENSION_NAME: &CStr = c"VK_KHR_video_maintenance2";
pub const VK_KHR_EXTERNAL_MEMORY_FD_EXTENSION_NAME: &CStr = c"VK_KHR_external_memory_fd";
pub const VK_KHR_EXTERNAL_SEMAPHORE_FD_EXTENSION_NAME: &CStr = c"VK_KHR_external_semaphore_fd";
pub const VK_KHR_SAMPLER_YCBCR_CONVERSION_EXTENSION_NAME: &CStr = c"VK_KHR_sampler_ycbcr_conversion";
pub const VK_KHR_DRIVER_PROPERTIES_EXTENSION_NAME: &CStr = c"VK_KHR_driver_properties";
pub const VK_KHR_SYNCHRONIZATION_2_EXTENSION_NAME: &CStr = c"VK_KHR_synchronization2";
pub const VK_KHR_IMAGE_FORMAT_LIST_EXTENSION_NAME: &CStr = c"VK_KHR_image_format_list";
pub const VK_EXT_EXTERNAL_MEMORY_DMA_BUF_EXTENSION_NAME: &CStr = c"VK_EXT_external_memory_dma_buf";
pub const VK_EXT_IMAGE_DRM_FORMAT_MODIFIER_EXTENSION_NAME: &CStr = c"VK_EXT_image_drm_format_modifier";
pub const VK_EXT_PHYSICAL_DEVICE_DRM_EXTENSION_NAME: &CStr = c"VK_EXT_physical_device_drm";
pub const VK_EXT_QUEUE_FAMILY_FOREIGN_EXTENSION_NAME: &CStr = c"VK_EXT_queue_family_foreign";

// ---------------------------------------------------------------------------
// Opaque Vulkan handle newtypes
// ---------------------------------------------------------------------------

macro_rules! dispatchable_handle {
    ($name:ident) => {
        #[repr(transparent)]
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        pub struct $name(pub *mut c_void);

        impl $name {
            pub const NULL: Self = Self(null_mut());

            #[inline]
            pub const fn is_null(self) -> bool {
                self.0.is_null()
            }
        }

        impl Default for $name {
            #[inline]
            fn default() -> Self {
                Self::NULL
            }
        }

        // SAFETY: Vulkan dispatchable handles are opaque driver pointers synchronized
        // externally by the caller per the Vulkan threading specification.
        unsafe impl Send for $name {}
        // SAFETY: same as `Send`.
        unsafe impl Sync for $name {}
    };
}

macro_rules! non_dispatchable_handle {
    ($name:ident) => {
        #[repr(transparent)]
        #[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Debug)]
        pub struct $name(pub u64);

        impl $name {
            pub const NULL: Self = Self(0);

            #[inline]
            pub const fn is_null(self) -> bool {
                self.0 == 0
            }
        }
    };
}

dispatchable_handle!(VkInstance);
dispatchable_handle!(VkPhysicalDevice);
dispatchable_handle!(VkDevice);
dispatchable_handle!(VkQueue);
dispatchable_handle!(VkCommandBuffer);

non_dispatchable_handle!(VkDeviceMemory);
non_dispatchable_handle!(VkBuffer);
non_dispatchable_handle!(VkBufferView);
non_dispatchable_handle!(VkImage);
non_dispatchable_handle!(VkImageView);
non_dispatchable_handle!(VkSampler);
non_dispatchable_handle!(VkShaderModule);
non_dispatchable_handle!(VkPipeline);
non_dispatchable_handle!(VkPipelineLayout);
non_dispatchable_handle!(VkPipelineCache);
non_dispatchable_handle!(VkDescriptorSetLayout);
non_dispatchable_handle!(VkDescriptorPool);
non_dispatchable_handle!(VkDescriptorSet);
non_dispatchable_handle!(VkCommandPool);
non_dispatchable_handle!(VkFence);
non_dispatchable_handle!(VkSemaphore);
non_dispatchable_handle!(VkQueryPool);
non_dispatchable_handle!(VkSamplerYcbcrConversion);
non_dispatchable_handle!(VkVideoSessionKHR);
non_dispatchable_handle!(VkVideoSessionParametersKHR);

// ---------------------------------------------------------------------------
// VkResult
// ---------------------------------------------------------------------------

pub const VK_SUCCESS: VkResult = 0;
pub const VK_NOT_READY: VkResult = 1;
pub const VK_TIMEOUT: VkResult = 2;
pub const VK_EVENT_SET: VkResult = 3;
pub const VK_EVENT_RESET: VkResult = 4;
pub const VK_INCOMPLETE: VkResult = 5;
pub const VK_ERROR_OUT_OF_HOST_MEMORY: VkResult = -1;
pub const VK_ERROR_OUT_OF_DEVICE_MEMORY: VkResult = -2;
pub const VK_ERROR_INITIALIZATION_FAILED: VkResult = -3;
pub const VK_ERROR_DEVICE_LOST: VkResult = -4;
pub const VK_ERROR_MEMORY_MAP_FAILED: VkResult = -5;
pub const VK_ERROR_LAYER_NOT_PRESENT: VkResult = -6;
pub const VK_ERROR_EXTENSION_NOT_PRESENT: VkResult = -7;
pub const VK_ERROR_FEATURE_NOT_PRESENT: VkResult = -8;
pub const VK_ERROR_INCOMPATIBLE_DRIVER: VkResult = -9;
pub const VK_ERROR_TOO_MANY_OBJECTS: VkResult = -10;
pub const VK_ERROR_FORMAT_NOT_SUPPORTED: VkResult = -11;
pub const VK_ERROR_FRAGMENTED_POOL: VkResult = -12;
pub const VK_ERROR_UNKNOWN: VkResult = -13;
pub const VK_ERROR_OUT_OF_POOL_MEMORY: VkResult = -1000069000;
pub const VK_ERROR_INVALID_EXTERNAL_HANDLE: VkResult = -1000072003;
pub const VK_ERROR_IMAGE_USAGE_NOT_SUPPORTED_KHR: VkResult = -1000023000;
pub const VK_ERROR_VIDEO_PICTURE_LAYOUT_NOT_SUPPORTED_KHR: VkResult = -1000023001;
pub const VK_ERROR_VIDEO_PROFILE_OPERATION_NOT_SUPPORTED_KHR: VkResult = -1000023002;
pub const VK_ERROR_VIDEO_PROFILE_FORMAT_NOT_SUPPORTED_KHR: VkResult = -1000023003;
pub const VK_ERROR_VIDEO_PROFILE_CODEC_NOT_SUPPORTED_KHR: VkResult = -1000023004;
pub const VK_ERROR_VIDEO_STD_VERSION_NOT_SUPPORTED_KHR: VkResult = -1000023005;
pub const VK_ERROR_INVALID_VIDEO_STD_PARAMETERS_KHR: VkResult = -1000299000;

#[inline]
pub const fn vk_ok(r: VkResult) -> Result<(), VkResult> {
    if r == VK_SUCCESS { Ok(()) } else { Err(r) }
}

pub const fn vk_result_name(r: VkResult) -> &'static str {
    match r {
        VK_SUCCESS => "VK_SUCCESS",
        VK_NOT_READY => "VK_NOT_READY",
        VK_TIMEOUT => "VK_TIMEOUT",
        VK_INCOMPLETE => "VK_INCOMPLETE",
        VK_ERROR_OUT_OF_HOST_MEMORY => "VK_ERROR_OUT_OF_HOST_MEMORY",
        VK_ERROR_OUT_OF_DEVICE_MEMORY => "VK_ERROR_OUT_OF_DEVICE_MEMORY",
        VK_ERROR_INITIALIZATION_FAILED => "VK_ERROR_INITIALIZATION_FAILED",
        VK_ERROR_DEVICE_LOST => "VK_ERROR_DEVICE_LOST",
        VK_ERROR_MEMORY_MAP_FAILED => "VK_ERROR_MEMORY_MAP_FAILED",
        VK_ERROR_EXTENSION_NOT_PRESENT => "VK_ERROR_EXTENSION_NOT_PRESENT",
        VK_ERROR_FEATURE_NOT_PRESENT => "VK_ERROR_FEATURE_NOT_PRESENT",
        VK_ERROR_INCOMPATIBLE_DRIVER => "VK_ERROR_INCOMPATIBLE_DRIVER",
        VK_ERROR_FORMAT_NOT_SUPPORTED => "VK_ERROR_FORMAT_NOT_SUPPORTED",
        VK_ERROR_OUT_OF_POOL_MEMORY => "VK_ERROR_OUT_OF_POOL_MEMORY",
        VK_ERROR_INVALID_EXTERNAL_HANDLE => "VK_ERROR_INVALID_EXTERNAL_HANDLE",
        VK_ERROR_IMAGE_USAGE_NOT_SUPPORTED_KHR => "VK_ERROR_IMAGE_USAGE_NOT_SUPPORTED_KHR",
        VK_ERROR_VIDEO_PICTURE_LAYOUT_NOT_SUPPORTED_KHR => "VK_ERROR_VIDEO_PICTURE_LAYOUT_NOT_SUPPORTED_KHR",
        VK_ERROR_VIDEO_PROFILE_OPERATION_NOT_SUPPORTED_KHR => {
            "VK_ERROR_VIDEO_PROFILE_OPERATION_NOT_SUPPORTED_KHR"
        }
        VK_ERROR_VIDEO_PROFILE_FORMAT_NOT_SUPPORTED_KHR => "VK_ERROR_VIDEO_PROFILE_FORMAT_NOT_SUPPORTED_KHR",
        VK_ERROR_VIDEO_PROFILE_CODEC_NOT_SUPPORTED_KHR => "VK_ERROR_VIDEO_PROFILE_CODEC_NOT_SUPPORTED_KHR",
        VK_ERROR_VIDEO_STD_VERSION_NOT_SUPPORTED_KHR => "VK_ERROR_VIDEO_STD_VERSION_NOT_SUPPORTED_KHR",
        VK_ERROR_INVALID_VIDEO_STD_PARAMETERS_KHR => "VK_ERROR_INVALID_VIDEO_STD_PARAMETERS_KHR",
        _ => "VK_ERROR_UNKNOWN",
    }
}

// ---------------------------------------------------------------------------
// VkStructureType (exact Vulkan 1.4.370 values)
// ---------------------------------------------------------------------------

pub const VK_STRUCTURE_TYPE_APPLICATION_INFO: VkStructureType = 0;
pub const VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO: VkStructureType = 1;
pub const VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO: VkStructureType = 2;
pub const VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO: VkStructureType = 3;
pub const VK_STRUCTURE_TYPE_SUBMIT_INFO: VkStructureType = 4;
pub const VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO: VkStructureType = 5;
pub const VK_STRUCTURE_TYPE_MAPPED_MEMORY_RANGE: VkStructureType = 6;
pub const VK_STRUCTURE_TYPE_FENCE_CREATE_INFO: VkStructureType = 8;
pub const VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO: VkStructureType = 9;
pub const VK_STRUCTURE_TYPE_QUERY_POOL_CREATE_INFO: VkStructureType = 11;
pub const VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO: VkStructureType = 12;
pub const VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO: VkStructureType = 14;
pub const VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO: VkStructureType = 15;
pub const VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO: VkStructureType = 16;
pub const VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO: VkStructureType = 18;
pub const VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO: VkStructureType = 29;
pub const VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO: VkStructureType = 30;
pub const VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO: VkStructureType = 31;
pub const VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO: VkStructureType = 32;
pub const VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO: VkStructureType = 33;
pub const VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO: VkStructureType = 34;
pub const VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET: VkStructureType = 35;
pub const VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO: VkStructureType = 39;
pub const VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO: VkStructureType = 40;
pub const VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO: VkStructureType = 42;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES: VkStructureType = 53;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2: VkStructureType = 1000059000;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2: VkStructureType = 1000059001;
pub const VK_STRUCTURE_TYPE_FORMAT_PROPERTIES_2: VkStructureType = 1000059002;
pub const VK_STRUCTURE_TYPE_IMAGE_FORMAT_PROPERTIES_2: VkStructureType = 1000059003;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_IMAGE_FORMAT_INFO_2: VkStructureType = 1000059004;
pub const VK_STRUCTURE_TYPE_QUEUE_FAMILY_PROPERTIES_2: VkStructureType = 1000059005;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MEMORY_PROPERTIES_2: VkStructureType = 1000059006;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_EXTERNAL_IMAGE_FORMAT_INFO: VkStructureType = 1000071000;
pub const VK_STRUCTURE_TYPE_EXTERNAL_IMAGE_FORMAT_PROPERTIES: VkStructureType = 1000071001;
pub const VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_BUFFER_CREATE_INFO: VkStructureType = 1000072000;
pub const VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_IMAGE_CREATE_INFO: VkStructureType = 1000072001;
pub const VK_STRUCTURE_TYPE_EXPORT_MEMORY_ALLOCATE_INFO: VkStructureType = 1000072002;
pub const VK_STRUCTURE_TYPE_IMPORT_MEMORY_FD_INFO_KHR: VkStructureType = 1000074000;
pub const VK_STRUCTURE_TYPE_MEMORY_FD_PROPERTIES_KHR: VkStructureType = 1000074001;
pub const VK_STRUCTURE_TYPE_MEMORY_GET_FD_INFO_KHR: VkStructureType = 1000074002;
pub const VK_STRUCTURE_TYPE_IMAGE_VIEW_USAGE_CREATE_INFO: VkStructureType = 1000117002;
pub const VK_STRUCTURE_TYPE_MEMORY_DEDICATED_REQUIREMENTS: VkStructureType = 1000127000;
pub const VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO: VkStructureType = 1000127001;
pub const VK_STRUCTURE_TYPE_IMAGE_MEMORY_REQUIREMENTS_INFO_2: VkStructureType = 1000146001;
pub const VK_STRUCTURE_TYPE_MEMORY_REQUIREMENTS_2: VkStructureType = 1000146003;
pub const VK_STRUCTURE_TYPE_IMAGE_FORMAT_LIST_CREATE_INFO: VkStructureType = 1000147000;
pub const VK_STRUCTURE_TYPE_BIND_IMAGE_MEMORY_INFO: VkStructureType = 1000157001;
pub const VK_STRUCTURE_TYPE_DRM_FORMAT_MODIFIER_PROPERTIES_LIST_EXT: VkStructureType = 1000158000;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_IMAGE_DRM_FORMAT_MODIFIER_INFO_EXT: VkStructureType = 1000158002;
pub const VK_STRUCTURE_TYPE_IMAGE_DRM_FORMAT_MODIFIER_LIST_CREATE_INFO_EXT: VkStructureType = 1000158003;
pub const VK_STRUCTURE_TYPE_IMAGE_DRM_FORMAT_MODIFIER_EXPLICIT_CREATE_INFO_EXT: VkStructureType = 1000158004;
pub const VK_STRUCTURE_TYPE_IMAGE_DRM_FORMAT_MODIFIER_PROPERTIES_EXT: VkStructureType = 1000158005;
pub const VK_STRUCTURE_TYPE_DRM_FORMAT_MODIFIER_PROPERTIES_LIST_2_EXT: VkStructureType = 1000158006;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES: VkStructureType = 1000196000;
pub const VK_STRUCTURE_TYPE_MEMORY_BARRIER_2: VkStructureType = 1000314000;
pub const VK_STRUCTURE_TYPE_BUFFER_MEMORY_BARRIER_2: VkStructureType = 1000314001;
pub const VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2: VkStructureType = 1000314002;
pub const VK_STRUCTURE_TYPE_DEPENDENCY_INFO: VkStructureType = 1000314003;
pub const VK_STRUCTURE_TYPE_SUBMIT_INFO_2: VkStructureType = 1000314004;
pub const VK_STRUCTURE_TYPE_SEMAPHORE_SUBMIT_INFO: VkStructureType = 1000314005;
pub const VK_STRUCTURE_TYPE_COMMAND_BUFFER_SUBMIT_INFO: VkStructureType = 1000314006;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SYNCHRONIZATION_2_FEATURES: VkStructureType = 1000314007;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRM_PROPERTIES_EXT: VkStructureType = 1000353000;
pub const VK_STRUCTURE_TYPE_FORMAT_PROPERTIES_3: VkStructureType = 1000360000;
// Video queue / decode / maintenance
pub const VK_STRUCTURE_TYPE_VIDEO_PROFILE_INFO_KHR: VkStructureType = 1000023000;
pub const VK_STRUCTURE_TYPE_VIDEO_CAPABILITIES_KHR: VkStructureType = 1000023001;
pub const VK_STRUCTURE_TYPE_VIDEO_PICTURE_RESOURCE_INFO_KHR: VkStructureType = 1000023002;
pub const VK_STRUCTURE_TYPE_VIDEO_SESSION_MEMORY_REQUIREMENTS_KHR: VkStructureType = 1000023003;
pub const VK_STRUCTURE_TYPE_BIND_VIDEO_SESSION_MEMORY_INFO_KHR: VkStructureType = 1000023004;
pub const VK_STRUCTURE_TYPE_VIDEO_SESSION_CREATE_INFO_KHR: VkStructureType = 1000023005;
pub const VK_STRUCTURE_TYPE_VIDEO_SESSION_PARAMETERS_CREATE_INFO_KHR: VkStructureType = 1000023006;
pub const VK_STRUCTURE_TYPE_VIDEO_SESSION_PARAMETERS_UPDATE_INFO_KHR: VkStructureType = 1000023007;
pub const VK_STRUCTURE_TYPE_VIDEO_BEGIN_CODING_INFO_KHR: VkStructureType = 1000023008;
pub const VK_STRUCTURE_TYPE_VIDEO_END_CODING_INFO_KHR: VkStructureType = 1000023009;
pub const VK_STRUCTURE_TYPE_VIDEO_CODING_CONTROL_INFO_KHR: VkStructureType = 1000023010;
pub const VK_STRUCTURE_TYPE_VIDEO_REFERENCE_SLOT_INFO_KHR: VkStructureType = 1000023011;
pub const VK_STRUCTURE_TYPE_QUEUE_FAMILY_VIDEO_PROPERTIES_KHR: VkStructureType = 1000023012;
pub const VK_STRUCTURE_TYPE_VIDEO_PROFILE_LIST_INFO_KHR: VkStructureType = 1000023013;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VIDEO_FORMAT_INFO_KHR: VkStructureType = 1000023014;
pub const VK_STRUCTURE_TYPE_VIDEO_FORMAT_PROPERTIES_KHR: VkStructureType = 1000023015;
pub const VK_STRUCTURE_TYPE_QUEUE_FAMILY_QUERY_RESULT_STATUS_PROPERTIES_KHR: VkStructureType = 1000023016;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_INFO_KHR: VkStructureType = 1000024000;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_CAPABILITIES_KHR: VkStructureType = 1000024001;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_USAGE_INFO_KHR: VkStructureType = 1000024002;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_H264_CAPABILITIES_KHR: VkStructureType = 1000040000;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_H264_PICTURE_INFO_KHR: VkStructureType = 1000040001;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_H264_PROFILE_INFO_KHR: VkStructureType = 1000040003;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_H264_SESSION_PARAMETERS_CREATE_INFO_KHR: VkStructureType =
    1000040004;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_H264_SESSION_PARAMETERS_ADD_INFO_KHR: VkStructureType = 1000040005;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_H264_DPB_SLOT_INFO_KHR: VkStructureType = 1000040006;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_H265_CAPABILITIES_KHR: VkStructureType = 1000187000;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_H265_SESSION_PARAMETERS_CREATE_INFO_KHR: VkStructureType =
    1000187001;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_H265_SESSION_PARAMETERS_ADD_INFO_KHR: VkStructureType = 1000187002;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_H265_PROFILE_INFO_KHR: VkStructureType = 1000187003;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_H265_PICTURE_INFO_KHR: VkStructureType = 1000187004;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_H265_DPB_SLOT_INFO_KHR: VkStructureType = 1000187005;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_AV1_CAPABILITIES_KHR: VkStructureType = 1000512000;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_AV1_PICTURE_INFO_KHR: VkStructureType = 1000512001;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_AV1_PROFILE_INFO_KHR: VkStructureType = 1000512003;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_AV1_SESSION_PARAMETERS_CREATE_INFO_KHR: VkStructureType = 1000512004;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_AV1_DPB_SLOT_INFO_KHR: VkStructureType = 1000512005;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VIDEO_DECODE_VP9_FEATURES_KHR: VkStructureType = 1000514000;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_VP9_CAPABILITIES_KHR: VkStructureType = 1000514001;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_VP9_PICTURE_INFO_KHR: VkStructureType = 1000514002;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_VP9_PROFILE_INFO_KHR: VkStructureType = 1000514003;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VIDEO_MAINTENANCE_1_FEATURES_KHR: VkStructureType = 1000515000;
pub const VK_STRUCTURE_TYPE_VIDEO_INLINE_QUERY_INFO_KHR: VkStructureType = 1000515001;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VIDEO_MAINTENANCE_2_FEATURES_KHR: VkStructureType = 1000586000;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_H264_INLINE_SESSION_PARAMETERS_INFO_KHR: VkStructureType =
    1000586001;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_H265_INLINE_SESSION_PARAMETERS_INFO_KHR: VkStructureType =
    1000586002;
pub const VK_STRUCTURE_TYPE_VIDEO_DECODE_AV1_INLINE_SESSION_PARAMETERS_INFO_KHR: VkStructureType = 1000586003;

// ---------------------------------------------------------------------------
// Core Vulkan enums & bitflags (gcc-verified against Vulkan 1.4.370)
// ---------------------------------------------------------------------------

// VkFormat
pub const VK_FORMAT_UNDEFINED: VkFormat = 0;
pub const VK_FORMAT_R8_UNORM: VkFormat = 9;
pub const VK_FORMAT_R8G8_UNORM: VkFormat = 16;
pub const VK_FORMAT_R8G8B8A8_UNORM: VkFormat = 37;
pub const VK_FORMAT_B8G8R8A8_UNORM: VkFormat = 44;
pub const VK_FORMAT_R16_UNORM: VkFormat = 70;
pub const VK_FORMAT_R16G16_UNORM: VkFormat = 77;
pub const VK_FORMAT_G8_B8_R8_3PLANE_420_UNORM: VkFormat = 1000156002;
pub const VK_FORMAT_G8_B8R8_2PLANE_420_UNORM: VkFormat = 1000156003;
pub const VK_FORMAT_G8_B8_R8_3PLANE_422_UNORM: VkFormat = 1000156004;
pub const VK_FORMAT_G8_B8R8_2PLANE_422_UNORM: VkFormat = 1000156005;
pub const VK_FORMAT_G8_B8_R8_3PLANE_444_UNORM: VkFormat = 1000156006;
pub const VK_FORMAT_G10X6_B10X6R10X6_2PLANE_420_UNORM_3PACK16: VkFormat = 1000156013;
pub const VK_FORMAT_G10X6_B10X6R10X6_2PLANE_422_UNORM_3PACK16: VkFormat = 1000156015;
pub const VK_FORMAT_G10X6_B10X6_R10X6_3PLANE_444_UNORM_3PACK16: VkFormat = 1000156016;
pub const VK_FORMAT_G12X4_B12X4R12X4_2PLANE_420_UNORM_3PACK16: VkFormat = 1000156023;
pub const VK_FORMAT_G12X4_B12X4R12X4_2PLANE_422_UNORM_3PACK16: VkFormat = 1000156025;
pub const VK_FORMAT_G16_B16R16_2PLANE_420_UNORM: VkFormat = 1000156030;
pub const VK_FORMAT_G16_B16R16_2PLANE_422_UNORM: VkFormat = 1000156032;
pub const VK_FORMAT_G8_B8R8_2PLANE_444_UNORM: VkFormat = 1000330000;
pub const VK_FORMAT_G10X6_B10X6R10X6_2PLANE_444_UNORM_3PACK16: VkFormat = 1000330001;
pub const VK_FORMAT_G12X4_B12X4R12X4_2PLANE_444_UNORM_3PACK16: VkFormat = 1000330002;
pub const VK_FORMAT_G16_B16R16_2PLANE_444_UNORM: VkFormat = 1000330003;

// VkImageLayout
pub const VK_IMAGE_LAYOUT_UNDEFINED: VkImageLayout = 0;
pub const VK_IMAGE_LAYOUT_GENERAL: VkImageLayout = 1;
pub const VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL: VkImageLayout = 5;
pub const VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL: VkImageLayout = 6;
pub const VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL: VkImageLayout = 7;
pub const VK_IMAGE_LAYOUT_PREINITIALIZED: VkImageLayout = 8;
pub const VK_IMAGE_LAYOUT_VIDEO_DECODE_DST_KHR: VkImageLayout = 1000024000;
pub const VK_IMAGE_LAYOUT_VIDEO_DECODE_SRC_KHR: VkImageLayout = 1000024001;
pub const VK_IMAGE_LAYOUT_VIDEO_DECODE_DPB_KHR: VkImageLayout = 1000024002;

// VkImageTiling, VkImageType, VkImageViewType
pub const VK_IMAGE_TILING_OPTIMAL: VkImageTiling = 0;
pub const VK_IMAGE_TILING_LINEAR: VkImageTiling = 1;
pub const VK_IMAGE_TILING_DRM_FORMAT_MODIFIER_EXT: VkImageTiling = 1000158000;
pub const VK_IMAGE_TYPE_2D: VkImageType = 1;
pub const VK_IMAGE_VIEW_TYPE_2D: VkImageViewType = 1;
pub const VK_IMAGE_VIEW_TYPE_2D_ARRAY: VkImageViewType = 5;

// VkImageAspectFlagBits
pub const VK_IMAGE_ASPECT_COLOR_BIT: VkFlags = 0x0000_0001;
pub const VK_IMAGE_ASPECT_PLANE_0_BIT: VkFlags = 0x0000_0010;
pub const VK_IMAGE_ASPECT_PLANE_1_BIT: VkFlags = 0x0000_0020;
pub const VK_IMAGE_ASPECT_PLANE_2_BIT: VkFlags = 0x0000_0040;
pub const VK_IMAGE_ASPECT_MEMORY_PLANE_0_BIT_EXT: VkFlags = 0x0000_0080;
pub const VK_IMAGE_ASPECT_MEMORY_PLANE_1_BIT_EXT: VkFlags = 0x0000_0100;
pub const VK_IMAGE_ASPECT_MEMORY_PLANE_2_BIT_EXT: VkFlags = 0x0000_0200;
pub const VK_IMAGE_ASPECT_MEMORY_PLANE_3_BIT_EXT: VkFlags = 0x0000_0400;

// VkImageCreateFlagBits & VkImageUsageFlagBits
pub const VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT: VkFlags = 0x0000_0008;
pub const VK_IMAGE_CREATE_EXTENDED_USAGE_BIT: VkFlags = 0x0000_0100;
pub const VK_IMAGE_CREATE_DISJOINT_BIT: VkFlags = 0x0000_0200;
pub const VK_IMAGE_CREATE_VIDEO_PROFILE_INDEPENDENT_BIT_KHR: VkFlags = 0x0010_0000;

pub const VK_IMAGE_USAGE_TRANSFER_SRC_BIT: VkFlags = 0x0000_0001;
pub const VK_IMAGE_USAGE_TRANSFER_DST_BIT: VkFlags = 0x0000_0002;
pub const VK_IMAGE_USAGE_SAMPLED_BIT: VkFlags = 0x0000_0004;
pub const VK_IMAGE_USAGE_STORAGE_BIT: VkFlags = 0x0000_0008;
pub const VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT: VkFlags = 0x0000_0010;
pub const VK_IMAGE_USAGE_VIDEO_DECODE_DST_BIT_KHR: VkFlags = 0x0000_0400;
pub const VK_IMAGE_USAGE_VIDEO_DECODE_SRC_BIT_KHR: VkFlags = 0x0000_0800;
pub const VK_IMAGE_USAGE_VIDEO_DECODE_DPB_BIT_KHR: VkFlags = 0x0000_1000;

// VkBufferCreateFlagBits & VkBufferUsageFlagBits
pub const VK_BUFFER_CREATE_VIDEO_PROFILE_INDEPENDENT_BIT_KHR: VkFlags = 0x0000_0040;
pub const VK_BUFFER_USAGE_TRANSFER_SRC_BIT: VkFlags = 0x0000_0001;
pub const VK_BUFFER_USAGE_TRANSFER_DST_BIT: VkFlags = 0x0000_0002;
pub const VK_BUFFER_USAGE_UNIFORM_BUFFER_BIT: VkFlags = 0x0000_0010;
pub const VK_BUFFER_USAGE_STORAGE_BUFFER_BIT: VkFlags = 0x0000_0020;
pub const VK_BUFFER_USAGE_VIDEO_DECODE_SRC_BIT_KHR: VkFlags = 0x0000_2000;
pub const VK_BUFFER_USAGE_VIDEO_DECODE_DST_BIT_KHR: VkFlags = 0x0000_4000;

// VkMemoryPropertyFlagBits & External Memory
pub const VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT: VkFlags = 0x0000_0001;
pub const VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT: VkFlags = 0x0000_0002;
pub const VK_MEMORY_PROPERTY_HOST_COHERENT_BIT: VkFlags = 0x0000_0004;
pub const VK_MEMORY_PROPERTY_HOST_CACHED_BIT: VkFlags = 0x0000_0008;

pub const VK_EXTERNAL_MEMORY_HANDLE_TYPE_OPAQUE_FD_BIT: VkFlags = 0x0000_0001;
pub const VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT: VkFlags = 0x0000_0200;
pub const VK_EXTERNAL_MEMORY_FEATURE_DEDICATED_ONLY_BIT: VkFlags = 0x0000_0001;
pub const VK_EXTERNAL_MEMORY_FEATURE_EXPORTABLE_BIT: VkFlags = 0x0000_0002;
pub const VK_EXTERNAL_MEMORY_FEATURE_IMPORTABLE_BIT: VkFlags = 0x0000_0004;

// Queue / Command / Fence / Pipeline / Descriptor / Sampler / FormatFeature
pub const VK_QUEUE_GRAPHICS_BIT: VkFlags = 0x0000_0001;
pub const VK_QUEUE_COMPUTE_BIT: VkFlags = 0x0000_0002;
pub const VK_QUEUE_TRANSFER_BIT: VkFlags = 0x0000_0004;
pub const VK_QUEUE_VIDEO_DECODE_BIT_KHR: VkFlags = 0x0000_0020;

pub const VK_COMMAND_POOL_CREATE_TRANSIENT_BIT: VkFlags = 0x0000_0001;
pub const VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT: VkFlags = 0x0000_0002;
pub const VK_COMMAND_BUFFER_LEVEL_PRIMARY: VkCommandBufferLevel = 0;
pub const VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT: VkFlags = 0x0000_0001;
pub const VK_FENCE_CREATE_SIGNALED_BIT: VkFlags = 0x0000_0001;

pub const VK_SHADER_STAGE_COMPUTE_BIT: VkFlags = 0x0000_0020;
pub const VK_PIPELINE_BIND_POINT_COMPUTE: i32 = 1;

pub const VK_DESCRIPTOR_TYPE_SAMPLER: VkDescriptorType = 0;
pub const VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER: VkDescriptorType = 1;
pub const VK_DESCRIPTOR_TYPE_SAMPLED_IMAGE: VkDescriptorType = 2;
pub const VK_DESCRIPTOR_TYPE_STORAGE_IMAGE: VkDescriptorType = 3;
pub const VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER: VkDescriptorType = 6;
pub const VK_DESCRIPTOR_TYPE_STORAGE_BUFFER: VkDescriptorType = 7;
pub const VK_DESCRIPTOR_POOL_CREATE_FREE_DESCRIPTOR_SET_BIT: VkFlags = 0x0000_0001;

pub const VK_FILTER_NEAREST: VkFilter = 0;
pub const VK_FILTER_LINEAR: VkFilter = 1;
pub const VK_SAMPLER_MIPMAP_MODE_NEAREST: VkSamplerMipmapMode = 0;
pub const VK_SAMPLER_MIPMAP_MODE_LINEAR: VkSamplerMipmapMode = 1;
pub const VK_SAMPLER_ADDRESS_MODE_REPEAT: VkSamplerAddressMode = 0;
pub const VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE: VkSamplerAddressMode = 2;
pub const VK_BORDER_COLOR_FLOAT_TRANSPARENT_BLACK: VkBorderColor = 0;
pub const VK_BORDER_COLOR_INT_TRANSPARENT_BLACK: VkBorderColor = 1;

pub const VK_COMPONENT_SWIZZLE_IDENTITY: VkComponentSwizzle = 0;
pub const VK_COMPONENT_SWIZZLE_ZERO: VkComponentSwizzle = 1;
pub const VK_COMPONENT_SWIZZLE_ONE: VkComponentSwizzle = 2;
pub const VK_COMPONENT_SWIZZLE_R: VkComponentSwizzle = 3;
pub const VK_COMPONENT_SWIZZLE_G: VkComponentSwizzle = 4;
pub const VK_COMPONENT_SWIZZLE_B: VkComponentSwizzle = 5;
pub const VK_COMPONENT_SWIZZLE_A: VkComponentSwizzle = 6;

pub const VK_SHARING_MODE_EXCLUSIVE: VkSharingMode = 0;
pub const VK_SHARING_MODE_CONCURRENT: VkSharingMode = 1;
pub const VK_SAMPLE_COUNT_1_BIT: u32 = 0x0000_0001;

pub const VK_FORMAT_FEATURE_SAMPLED_IMAGE_BIT: VkFlags = 0x0000_0001;
pub const VK_FORMAT_FEATURE_STORAGE_IMAGE_BIT: VkFlags = 0x0000_0002;
pub const VK_FORMAT_FEATURE_SAMPLED_IMAGE_FILTER_LINEAR_BIT: VkFlags = 0x0000_1000;
pub const VK_FORMAT_FEATURE_TRANSFER_SRC_BIT: VkFlags = 0x0000_4000;
pub const VK_FORMAT_FEATURE_TRANSFER_DST_BIT: VkFlags = 0x0000_8000;
pub const VK_FORMAT_FEATURE_VIDEO_DECODE_OUTPUT_BIT_KHR: VkFlags = 0x0200_0000;
pub const VK_FORMAT_FEATURE_VIDEO_DECODE_DPB_BIT_KHR: VkFlags = 0x0400_0000;

pub const VK_QUERY_TYPE_RESULT_STATUS_ONLY_KHR: VkQueryType = 1000023000;
pub const VK_QUERY_RESULT_64_BIT: VkFlags = 0x0000_0001;
pub const VK_QUERY_RESULT_WAIT_BIT: VkFlags = 0x0000_0002;
pub const VK_QUERY_RESULT_WITH_STATUS_BIT_KHR: VkFlags = 0x0000_0010;
pub const VK_QUERY_RESULT_STATUS_ERROR_KHR: i32 = -1;
pub const VK_QUERY_RESULT_STATUS_NOT_READY_KHR: i32 = 0;
pub const VK_QUERY_RESULT_STATUS_COMPLETE_KHR: i32 = 1;

pub const VK_PHYSICAL_DEVICE_TYPE_OTHER: VkPhysicalDeviceType = 0;
pub const VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU: VkPhysicalDeviceType = 1;
pub const VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU: VkPhysicalDeviceType = 2;
pub const VK_PHYSICAL_DEVICE_TYPE_VIRTUAL_GPU: VkPhysicalDeviceType = 3;
pub const VK_PHYSICAL_DEVICE_TYPE_CPU: VkPhysicalDeviceType = 4;

// 64-bit Sync2 & FormatFeatureFlags2
pub const VK_PIPELINE_STAGE_2_NONE: VkFlags64 = 0;
pub const VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT: VkFlags64 = 0x0000_0000_0000_0001;
pub const VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT: VkFlags64 = 0x0000_0000_0000_0800;
pub const VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT: VkFlags64 = 0x0000_0000_0000_1000;
pub const VK_PIPELINE_STAGE_2_BOTTOM_OF_PIPE_BIT: VkFlags64 = 0x0000_0000_0000_2000;
pub const VK_PIPELINE_STAGE_2_HOST_BIT: VkFlags64 = 0x0000_0000_0000_4000;
pub const VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT: VkFlags64 = 0x0000_0000_0001_0000;
pub const VK_PIPELINE_STAGE_2_VIDEO_DECODE_BIT_KHR: VkFlags64 = 0x0000_0000_0400_0000;
pub const VK_PIPELINE_STAGE_2_COPY_BIT: VkFlags64 = 0x0000_0001_0000_0000;
pub const VK_PIPELINE_STAGE_2_BLIT_BIT: VkFlags64 = 0x0000_0004_0000_0000;

pub const VK_ACCESS_2_NONE: VkFlags64 = 0;
pub const VK_ACCESS_2_SHADER_READ_BIT: VkFlags64 = 0x0000_0000_0000_0020;
pub const VK_ACCESS_2_SHADER_WRITE_BIT: VkFlags64 = 0x0000_0000_0000_0040;
pub const VK_ACCESS_2_TRANSFER_READ_BIT: VkFlags64 = 0x0000_0000_0000_0800;
pub const VK_ACCESS_2_TRANSFER_WRITE_BIT: VkFlags64 = 0x0000_0000_0000_1000;
pub const VK_ACCESS_2_HOST_READ_BIT: VkFlags64 = 0x0000_0000_0000_2000;
pub const VK_ACCESS_2_HOST_WRITE_BIT: VkFlags64 = 0x0000_0000_0000_4000;
pub const VK_ACCESS_2_MEMORY_READ_BIT: VkFlags64 = 0x0000_0000_0000_8000;
pub const VK_ACCESS_2_MEMORY_WRITE_BIT: VkFlags64 = 0x0000_0000_0001_0000;
pub const VK_ACCESS_2_SHADER_SAMPLED_READ_BIT: VkFlags64 = 0x0000_0001_0000_0000;
pub const VK_ACCESS_2_SHADER_STORAGE_READ_BIT: VkFlags64 = 0x0000_0002_0000_0000;
pub const VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT: VkFlags64 = 0x0000_0004_0000_0000;
pub const VK_ACCESS_2_VIDEO_DECODE_READ_BIT_KHR: VkFlags64 = 0x0000_0008_0000_0000;
pub const VK_ACCESS_2_VIDEO_DECODE_WRITE_BIT_KHR: VkFlags64 = 0x0000_0010_0000_0000;

pub const VK_FORMAT_FEATURE_2_SAMPLED_IMAGE_BIT: VkFlags64 = 0x0000_0000_0000_0001;
pub const VK_FORMAT_FEATURE_2_STORAGE_IMAGE_BIT: VkFlags64 = 0x0000_0000_0000_0002;
pub const VK_FORMAT_FEATURE_2_SAMPLED_IMAGE_FILTER_LINEAR_BIT: VkFlags64 = 0x0000_0000_0000_1000;
pub const VK_FORMAT_FEATURE_2_TRANSFER_SRC_BIT: VkFlags64 = 0x0000_0000_0000_4000;
pub const VK_FORMAT_FEATURE_2_TRANSFER_DST_BIT: VkFlags64 = 0x0000_0000_0000_8000;
pub const VK_FORMAT_FEATURE_2_VIDEO_DECODE_OUTPUT_BIT_KHR: VkFlags64 = 0x0000_0000_0200_0000;
pub const VK_FORMAT_FEATURE_2_VIDEO_DECODE_DPB_BIT_KHR: VkFlags64 = 0x0000_0000_0400_0000;
pub const VK_FORMAT_FEATURE_2_STORAGE_WRITE_WITHOUT_FORMAT_BIT: VkFlags64 = 0x0000_0001_0000_0000;

// ---------------------------------------------------------------------------
// Vulkan function pointer typedefs
// ---------------------------------------------------------------------------

pub type PFN_vkVoidFunction = Option<unsafe extern "system" fn()>;

pub type PFN_vkGetInstanceProcAddr =
    unsafe extern "system" fn(instance: VkInstance, p_name: *const c_char) -> PFN_vkVoidFunction;
pub type PFN_vkEnumerateInstanceVersion = unsafe extern "system" fn(p_api_version: *mut u32) -> VkResult;
pub type PFN_vkEnumerateInstanceExtensionProperties = unsafe extern "system" fn(
    p_layer_name: *const c_char,
    p_property_count: *mut u32,
    p_properties: *mut VkExtensionProperties,
) -> VkResult;
pub type PFN_vkCreateInstance = unsafe extern "system" fn(
    p_create_info: *const VkInstanceCreateInfo,
    p_allocator: *const c_void,
    p_instance: *mut VkInstance,
) -> VkResult;

// Instance functions
pub type PFN_vkDestroyInstance = unsafe extern "system" fn(instance: VkInstance, p_allocator: *const c_void);
pub type PFN_vkEnumeratePhysicalDevices = unsafe extern "system" fn(
    instance: VkInstance,
    p_physical_device_count: *mut u32,
    p_physical_devices: *mut VkPhysicalDevice,
) -> VkResult;
pub type PFN_vkGetPhysicalDeviceProperties = unsafe extern "system" fn(
    physical_device: VkPhysicalDevice,
    p_properties: *mut VkPhysicalDeviceProperties,
);
pub type PFN_vkGetPhysicalDeviceProperties2 = unsafe extern "system" fn(
    physical_device: VkPhysicalDevice,
    p_properties: *mut VkPhysicalDeviceProperties2,
);
pub type PFN_vkGetPhysicalDeviceFeatures =
    unsafe extern "system" fn(physical_device: VkPhysicalDevice, p_features: *mut VkPhysicalDeviceFeatures);
pub type PFN_vkGetPhysicalDeviceFeatures2 =
    unsafe extern "system" fn(physical_device: VkPhysicalDevice, p_features: *mut VkPhysicalDeviceFeatures2);
pub type PFN_vkGetPhysicalDeviceQueueFamilyProperties = unsafe extern "system" fn(
    physical_device: VkPhysicalDevice,
    p_queue_family_property_count: *mut u32,
    p_queue_family_properties: *mut VkQueueFamilyProperties,
);
pub type PFN_vkGetPhysicalDeviceQueueFamilyProperties2 = unsafe extern "system" fn(
    physical_device: VkPhysicalDevice,
    p_queue_family_property_count: *mut u32,
    p_queue_family_properties: *mut VkQueueFamilyProperties2,
);
pub type PFN_vkGetPhysicalDeviceMemoryProperties = unsafe extern "system" fn(
    physical_device: VkPhysicalDevice,
    p_memory_properties: *mut VkPhysicalDeviceMemoryProperties,
);
pub type PFN_vkGetPhysicalDeviceMemoryProperties2 = unsafe extern "system" fn(
    physical_device: VkPhysicalDevice,
    p_memory_properties: *mut VkPhysicalDeviceMemoryProperties2,
);
pub type PFN_vkGetPhysicalDeviceFormatProperties = unsafe extern "system" fn(
    physical_device: VkPhysicalDevice,
    format: VkFormat,
    p_format_properties: *mut VkFormatProperties,
);
pub type PFN_vkGetPhysicalDeviceFormatProperties2 = unsafe extern "system" fn(
    physical_device: VkPhysicalDevice,
    format: VkFormat,
    p_format_properties: *mut VkFormatProperties2,
);
pub type PFN_vkGetPhysicalDeviceImageFormatProperties2 = unsafe extern "system" fn(
    physical_device: VkPhysicalDevice,
    p_image_format_info: *const VkPhysicalDeviceImageFormatInfo2,
    p_image_format_properties: *mut VkImageFormatProperties2,
) -> VkResult;
pub type PFN_vkEnumerateDeviceExtensionProperties = unsafe extern "system" fn(
    physical_device: VkPhysicalDevice,
    p_layer_name: *const c_char,
    p_property_count: *mut u32,
    p_properties: *mut VkExtensionProperties,
) -> VkResult;
pub type PFN_vkCreateDevice = unsafe extern "system" fn(
    physical_device: VkPhysicalDevice,
    p_create_info: *const VkDeviceCreateInfo,
    p_allocator: *const c_void,
    p_device: *mut VkDevice,
) -> VkResult;
pub type PFN_vkGetDeviceProcAddr =
    unsafe extern "system" fn(device: VkDevice, p_name: *const c_char) -> PFN_vkVoidFunction;
pub type PFN_vkGetPhysicalDeviceVideoCapabilitiesKHR = unsafe extern "system" fn(
    physical_device: VkPhysicalDevice,
    p_video_profile: *const VkVideoProfileInfoKHR,
    p_capabilities: *mut VkVideoCapabilitiesKHR,
) -> VkResult;
pub type PFN_vkGetPhysicalDeviceVideoFormatPropertiesKHR = unsafe extern "system" fn(
    physical_device: VkPhysicalDevice,
    p_video_format_info: *const VkPhysicalDeviceVideoFormatInfoKHR,
    p_video_format_property_count: *mut u32,
    p_video_format_properties: *mut VkVideoFormatPropertiesKHR,
) -> VkResult;

// Device functions
pub type PFN_vkDestroyDevice = unsafe extern "system" fn(device: VkDevice, p_allocator: *const c_void);
pub type PFN_vkGetDeviceQueue = unsafe extern "system" fn(
    device: VkDevice,
    queue_family_index: u32,
    queue_index: u32,
    p_queue: *mut VkQueue,
);
pub type PFN_vkDeviceWaitIdle = unsafe extern "system" fn(device: VkDevice) -> VkResult;
pub type PFN_vkQueueWaitIdle = unsafe extern "system" fn(queue: VkQueue) -> VkResult;
pub type PFN_vkCreateCommandPool = unsafe extern "system" fn(
    device: VkDevice,
    p_create_info: *const VkCommandPoolCreateInfo,
    p_allocator: *const c_void,
    p_command_pool: *mut VkCommandPool,
) -> VkResult;
pub type PFN_vkDestroyCommandPool =
    unsafe extern "system" fn(device: VkDevice, command_pool: VkCommandPool, p_allocator: *const c_void);
pub type PFN_vkResetCommandPool =
    unsafe extern "system" fn(device: VkDevice, command_pool: VkCommandPool, flags: VkFlags) -> VkResult;
pub type PFN_vkAllocateCommandBuffers = unsafe extern "system" fn(
    device: VkDevice,
    p_allocate_info: *const VkCommandBufferAllocateInfo,
    p_command_buffers: *mut VkCommandBuffer,
) -> VkResult;
pub type PFN_vkFreeCommandBuffers = unsafe extern "system" fn(
    device: VkDevice,
    command_pool: VkCommandPool,
    command_buffer_count: u32,
    p_command_buffers: *const VkCommandBuffer,
);
pub type PFN_vkBeginCommandBuffer = unsafe extern "system" fn(
    command_buffer: VkCommandBuffer,
    p_begin_info: *const VkCommandBufferBeginInfo,
) -> VkResult;
pub type PFN_vkEndCommandBuffer = unsafe extern "system" fn(command_buffer: VkCommandBuffer) -> VkResult;
pub type PFN_vkResetCommandBuffer =
    unsafe extern "system" fn(command_buffer: VkCommandBuffer, flags: VkFlags) -> VkResult;
pub type PFN_vkCreateFence = unsafe extern "system" fn(
    device: VkDevice,
    p_create_info: *const VkFenceCreateInfo,
    p_allocator: *const c_void,
    p_fence: *mut VkFence,
) -> VkResult;
pub type PFN_vkDestroyFence =
    unsafe extern "system" fn(device: VkDevice, fence: VkFence, p_allocator: *const c_void);
pub type PFN_vkWaitForFences = unsafe extern "system" fn(
    device: VkDevice,
    fence_count: u32,
    p_fences: *const VkFence,
    wait_all: VkBool32,
    timeout: u64,
) -> VkResult;
pub type PFN_vkResetFences =
    unsafe extern "system" fn(device: VkDevice, fence_count: u32, p_fences: *const VkFence) -> VkResult;
pub type PFN_vkGetFenceStatus = unsafe extern "system" fn(device: VkDevice, fence: VkFence) -> VkResult;
pub type PFN_vkCreateSemaphore = unsafe extern "system" fn(
    device: VkDevice,
    p_create_info: *const VkSemaphoreCreateInfo,
    p_allocator: *const c_void,
    p_semaphore: *mut VkSemaphore,
) -> VkResult;
pub type PFN_vkDestroySemaphore =
    unsafe extern "system" fn(device: VkDevice, semaphore: VkSemaphore, p_allocator: *const c_void);
pub type PFN_vkQueueSubmit = unsafe extern "system" fn(
    queue: VkQueue,
    submit_count: u32,
    p_submits: *const VkSubmitInfo,
    fence: VkFence,
) -> VkResult;
pub type PFN_vkQueueSubmit2 = unsafe extern "system" fn(
    queue: VkQueue,
    submit_count: u32,
    p_submits: *const VkSubmitInfo2,
    fence: VkFence,
) -> VkResult;
pub type PFN_vkCreateBuffer = unsafe extern "system" fn(
    device: VkDevice,
    p_create_info: *const VkBufferCreateInfo,
    p_allocator: *const c_void,
    p_buffer: *mut VkBuffer,
) -> VkResult;
pub type PFN_vkDestroyBuffer =
    unsafe extern "system" fn(device: VkDevice, buffer: VkBuffer, p_allocator: *const c_void);
pub type PFN_vkGetBufferMemoryRequirements = unsafe extern "system" fn(
    device: VkDevice,
    buffer: VkBuffer,
    p_memory_requirements: *mut VkMemoryRequirements,
);
pub type PFN_vkBindBufferMemory = unsafe extern "system" fn(
    device: VkDevice,
    buffer: VkBuffer,
    memory: VkDeviceMemory,
    memory_offset: VkDeviceSize,
) -> VkResult;
pub type PFN_vkCreateImage = unsafe extern "system" fn(
    device: VkDevice,
    p_create_info: *const VkImageCreateInfo,
    p_allocator: *const c_void,
    p_image: *mut VkImage,
) -> VkResult;
pub type PFN_vkDestroyImage =
    unsafe extern "system" fn(device: VkDevice, image: VkImage, p_allocator: *const c_void);
pub type PFN_vkGetImageMemoryRequirements = unsafe extern "system" fn(
    device: VkDevice,
    image: VkImage,
    p_memory_requirements: *mut VkMemoryRequirements,
);
pub type PFN_vkGetImageMemoryRequirements2 = unsafe extern "system" fn(
    device: VkDevice,
    p_info: *const VkImageMemoryRequirementsInfo2,
    p_memory_requirements: *mut VkMemoryRequirements2,
);
pub type PFN_vkBindImageMemory = unsafe extern "system" fn(
    device: VkDevice,
    image: VkImage,
    memory: VkDeviceMemory,
    memory_offset: VkDeviceSize,
) -> VkResult;
pub type PFN_vkBindImageMemory2 = unsafe extern "system" fn(
    device: VkDevice,
    bind_info_count: u32,
    p_bind_infos: *const VkBindImageMemoryInfo,
) -> VkResult;
pub type PFN_vkGetImageSubresourceLayout = unsafe extern "system" fn(
    device: VkDevice,
    image: VkImage,
    p_subresource: *const VkImageSubresource,
    p_layout: *mut VkSubresourceLayout,
);
pub type PFN_vkCreateImageView = unsafe extern "system" fn(
    device: VkDevice,
    p_create_info: *const VkImageViewCreateInfo,
    p_allocator: *const c_void,
    p_view: *mut VkImageView,
) -> VkResult;
pub type PFN_vkDestroyImageView =
    unsafe extern "system" fn(device: VkDevice, image_view: VkImageView, p_allocator: *const c_void);
pub type PFN_vkAllocateMemory = unsafe extern "system" fn(
    device: VkDevice,
    p_allocate_info: *const VkMemoryAllocateInfo,
    p_allocator: *const c_void,
    p_memory: *mut VkDeviceMemory,
) -> VkResult;
pub type PFN_vkFreeMemory =
    unsafe extern "system" fn(device: VkDevice, memory: VkDeviceMemory, p_allocator: *const c_void);
pub type PFN_vkMapMemory = unsafe extern "system" fn(
    device: VkDevice,
    memory: VkDeviceMemory,
    offset: VkDeviceSize,
    size: VkDeviceSize,
    flags: VkFlags,
    pp_data: *mut *mut c_void,
) -> VkResult;
pub type PFN_vkUnmapMemory = unsafe extern "system" fn(device: VkDevice, memory: VkDeviceMemory);
pub type PFN_vkFlushMappedMemoryRanges = unsafe extern "system" fn(
    device: VkDevice,
    memory_range_count: u32,
    p_memory_ranges: *const VkMappedMemoryRange,
) -> VkResult;
pub type PFN_vkInvalidateMappedMemoryRanges = unsafe extern "system" fn(
    device: VkDevice,
    memory_range_count: u32,
    p_memory_ranges: *const VkMappedMemoryRange,
) -> VkResult;
pub type PFN_vkCreateSampler = unsafe extern "system" fn(
    device: VkDevice,
    p_create_info: *const VkSamplerCreateInfo,
    p_allocator: *const c_void,
    p_sampler: *mut VkSampler,
) -> VkResult;
pub type PFN_vkDestroySampler =
    unsafe extern "system" fn(device: VkDevice, sampler: VkSampler, p_allocator: *const c_void);
pub type PFN_vkCreateShaderModule = unsafe extern "system" fn(
    device: VkDevice,
    p_create_info: *const VkShaderModuleCreateInfo,
    p_allocator: *const c_void,
    p_shader_module: *mut VkShaderModule,
) -> VkResult;
pub type PFN_vkDestroyShaderModule =
    unsafe extern "system" fn(device: VkDevice, shader_module: VkShaderModule, p_allocator: *const c_void);
pub type PFN_vkCreateDescriptorSetLayout = unsafe extern "system" fn(
    device: VkDevice,
    p_create_info: *const VkDescriptorSetLayoutCreateInfo,
    p_allocator: *const c_void,
    p_set_layout: *mut VkDescriptorSetLayout,
) -> VkResult;
pub type PFN_vkDestroyDescriptorSetLayout = unsafe extern "system" fn(
    device: VkDevice,
    descriptor_set_layout: VkDescriptorSetLayout,
    p_allocator: *const c_void,
);
pub type PFN_vkCreatePipelineLayout = unsafe extern "system" fn(
    device: VkDevice,
    p_create_info: *const VkPipelineLayoutCreateInfo,
    p_allocator: *const c_void,
    p_pipeline_layout: *mut VkPipelineLayout,
) -> VkResult;
pub type PFN_vkDestroyPipelineLayout = unsafe extern "system" fn(
    device: VkDevice,
    pipeline_layout: VkPipelineLayout,
    p_allocator: *const c_void,
);
pub type PFN_vkCreateComputePipelines = unsafe extern "system" fn(
    device: VkDevice,
    pipeline_cache: VkPipelineCache,
    create_info_count: u32,
    p_create_infos: *const VkComputePipelineCreateInfo,
    p_allocator: *const c_void,
    p_pipelines: *mut VkPipeline,
) -> VkResult;
pub type PFN_vkDestroyPipeline =
    unsafe extern "system" fn(device: VkDevice, pipeline: VkPipeline, p_allocator: *const c_void);
pub type PFN_vkCreateDescriptorPool = unsafe extern "system" fn(
    device: VkDevice,
    p_create_info: *const VkDescriptorPoolCreateInfo,
    p_allocator: *const c_void,
    p_descriptor_pool: *mut VkDescriptorPool,
) -> VkResult;
pub type PFN_vkDestroyDescriptorPool = unsafe extern "system" fn(
    device: VkDevice,
    descriptor_pool: VkDescriptorPool,
    p_allocator: *const c_void,
);
pub type PFN_vkResetDescriptorPool = unsafe extern "system" fn(
    device: VkDevice,
    descriptor_pool: VkDescriptorPool,
    flags: VkFlags,
) -> VkResult;
pub type PFN_vkAllocateDescriptorSets = unsafe extern "system" fn(
    device: VkDevice,
    p_allocate_info: *const VkDescriptorSetAllocateInfo,
    p_descriptor_sets: *mut VkDescriptorSet,
) -> VkResult;
pub type PFN_vkUpdateDescriptorSets = unsafe extern "system" fn(
    device: VkDevice,
    descriptor_write_count: u32,
    p_descriptor_writes: *const VkWriteDescriptorSet,
    descriptor_copy_count: u32,
    p_descriptor_copies: *const c_void,
);
pub type PFN_vkCreateQueryPool = unsafe extern "system" fn(
    device: VkDevice,
    p_create_info: *const VkQueryPoolCreateInfo,
    p_allocator: *const c_void,
    p_query_pool: *mut VkQueryPool,
) -> VkResult;
pub type PFN_vkDestroyQueryPool =
    unsafe extern "system" fn(device: VkDevice, query_pool: VkQueryPool, p_allocator: *const c_void);
pub type PFN_vkGetQueryPoolResults = unsafe extern "system" fn(
    device: VkDevice,
    query_pool: VkQueryPool,
    first_query: u32,
    query_count: u32,
    data_size: usize,
    p_data: *mut c_void,
    stride: VkDeviceSize,
    flags: VkFlags,
) -> VkResult;
pub type PFN_vkCmdResetQueryPool = unsafe extern "system" fn(
    command_buffer: VkCommandBuffer,
    query_pool: VkQueryPool,
    first_query: u32,
    query_count: u32,
);
pub type PFN_vkCmdBeginQuery = unsafe extern "system" fn(
    command_buffer: VkCommandBuffer,
    query_pool: VkQueryPool,
    query: u32,
    flags: VkFlags,
);
pub type PFN_vkCmdEndQuery =
    unsafe extern "system" fn(command_buffer: VkCommandBuffer, query_pool: VkQueryPool, query: u32);
pub type PFN_vkCmdPipelineBarrier2 =
    unsafe extern "system" fn(command_buffer: VkCommandBuffer, p_dependency_info: *const VkDependencyInfo);
pub type PFN_vkCmdCopyImage = unsafe extern "system" fn(
    command_buffer: VkCommandBuffer,
    src_image: VkImage,
    src_image_layout: VkImageLayout,
    dst_image: VkImage,
    dst_image_layout: VkImageLayout,
    region_count: u32,
    p_regions: *const VkImageCopy,
);
pub type PFN_vkCmdCopyImageToBuffer = unsafe extern "system" fn(
    command_buffer: VkCommandBuffer,
    src_image: VkImage,
    src_image_layout: VkImageLayout,
    dst_buffer: VkBuffer,
    region_count: u32,
    p_regions: *const VkBufferImageCopy,
);
pub type PFN_vkCmdCopyBufferToImage = unsafe extern "system" fn(
    command_buffer: VkCommandBuffer,
    src_buffer: VkBuffer,
    dst_image: VkImage,
    dst_image_layout: VkImageLayout,
    region_count: u32,
    p_regions: *const VkBufferImageCopy,
);
pub type PFN_vkCmdCopyBuffer = unsafe extern "system" fn(
    command_buffer: VkCommandBuffer,
    src_buffer: VkBuffer,
    dst_buffer: VkBuffer,
    region_count: u32,
    p_regions: *const VkBufferCopy,
);
pub type PFN_vkCmdBindPipeline = unsafe extern "system" fn(
    command_buffer: VkCommandBuffer,
    pipeline_bind_point: i32,
    pipeline: VkPipeline,
);
pub type PFN_vkCmdBindDescriptorSets = unsafe extern "system" fn(
    command_buffer: VkCommandBuffer,
    pipeline_bind_point: i32,
    layout: VkPipelineLayout,
    first_set: u32,
    descriptor_set_count: u32,
    p_descriptor_sets: *const VkDescriptorSet,
    dynamic_offset_count: u32,
    p_dynamic_offsets: *const u32,
);
pub type PFN_vkCmdPushConstants = unsafe extern "system" fn(
    command_buffer: VkCommandBuffer,
    layout: VkPipelineLayout,
    stage_flags: VkFlags,
    offset: u32,
    size: u32,
    p_values: *const c_void,
);
pub type PFN_vkCmdDispatch = unsafe extern "system" fn(
    command_buffer: VkCommandBuffer,
    group_count_x: u32,
    group_count_y: u32,
    group_count_z: u32,
);
// External memory / DRM modifiers
pub type PFN_vkGetMemoryFdKHR = unsafe extern "system" fn(
    device: VkDevice,
    p_get_fd_info: *const VkMemoryGetFdInfoKHR,
    p_fd: *mut c_int,
) -> VkResult;
pub type PFN_vkGetMemoryFdPropertiesKHR = unsafe extern "system" fn(
    device: VkDevice,
    handle_type: u32,
    fd: c_int,
    p_memory_fd_properties: *mut VkMemoryFdPropertiesKHR,
) -> VkResult;
pub type PFN_vkGetImageDrmFormatModifierPropertiesEXT = unsafe extern "system" fn(
    device: VkDevice,
    image: VkImage,
    p_properties: *mut VkImageDrmFormatModifierPropertiesEXT,
) -> VkResult;
// Vulkan Video KHR
pub type PFN_vkCreateVideoSessionKHR = unsafe extern "system" fn(
    device: VkDevice,
    p_create_info: *const VkVideoSessionCreateInfoKHR,
    p_allocator: *const c_void,
    p_video_session: *mut VkVideoSessionKHR,
) -> VkResult;
pub type PFN_vkDestroyVideoSessionKHR =
    unsafe extern "system" fn(device: VkDevice, video_session: VkVideoSessionKHR, p_allocator: *const c_void);
pub type PFN_vkGetVideoSessionMemoryRequirementsKHR = unsafe extern "system" fn(
    device: VkDevice,
    video_session: VkVideoSessionKHR,
    p_memory_requirements_count: *mut u32,
    p_memory_requirements: *mut VkVideoSessionMemoryRequirementsKHR,
) -> VkResult;
pub type PFN_vkBindVideoSessionMemoryKHR = unsafe extern "system" fn(
    device: VkDevice,
    video_session: VkVideoSessionKHR,
    bind_session_memory_info_count: u32,
    p_bind_session_memory_infos: *const VkBindVideoSessionMemoryInfoKHR,
) -> VkResult;
pub type PFN_vkCreateVideoSessionParametersKHR = unsafe extern "system" fn(
    device: VkDevice,
    p_create_info: *const VkVideoSessionParametersCreateInfoKHR,
    p_allocator: *const c_void,
    p_video_session_parameters: *mut VkVideoSessionParametersKHR,
) -> VkResult;
pub type PFN_vkUpdateVideoSessionParametersKHR = unsafe extern "system" fn(
    device: VkDevice,
    video_session_parameters: VkVideoSessionParametersKHR,
    p_update_info: *const VkVideoSessionParametersUpdateInfoKHR,
) -> VkResult;
pub type PFN_vkDestroyVideoSessionParametersKHR = unsafe extern "system" fn(
    device: VkDevice,
    video_session_parameters: VkVideoSessionParametersKHR,
    p_allocator: *const c_void,
);
pub type PFN_vkCmdBeginVideoCodingKHR = unsafe extern "system" fn(
    command_buffer: VkCommandBuffer,
    p_begin_info: *const VkVideoBeginCodingInfoKHR,
);
pub type PFN_vkCmdEndVideoCodingKHR =
    unsafe extern "system" fn(command_buffer: VkCommandBuffer, p_end_info: *const VkVideoEndCodingInfoKHR);
pub type PFN_vkCmdControlVideoCodingKHR = unsafe extern "system" fn(
    command_buffer: VkCommandBuffer,
    p_coding_control_info: *const VkVideoCodingControlInfoKHR,
);
pub type PFN_vkCmdDecodeVideoKHR =
    unsafe extern "system" fn(command_buffer: VkCommandBuffer, p_decode_info: *const VkVideoDecodeInfoKHR);

// ---------------------------------------------------------------------------
// 3-tier runtime loader (`dlopen(..., RTLD_NODELETE)` -> Instance -> Device)
// ---------------------------------------------------------------------------

/// Loaded `libvulkan.so.1` loader + global entry points.
///
/// Opened with `RTLD_NOW | RTLD_LOCAL | RTLD_NODELETE` and intentionally never
/// `dlclose`d so ICD static/TLS destructors never fire mid-process; VRAM and
/// ICD worker threads are reclaimed completely via `vkDestroyDevice` +
/// `vkDestroyInstance`.
#[derive(Clone, Copy)]
pub struct VkLibrary {
    pub get_instance_proc_addr: PFN_vkGetInstanceProcAddr,
    pub create_instance: PFN_vkCreateInstance,
    pub enumerate_instance_version: Option<PFN_vkEnumerateInstanceVersion>,
    pub enumerate_instance_extension_properties: Option<PFN_vkEnumerateInstanceExtensionProperties>,
}

impl VkLibrary {
    /// Opens the Vulkan loader, probing `"libvulkan.so.1"` then `"libvulkan.so"`
    /// with `RTLD_NOW | RTLD_LOCAL | RTLD_NODELETE`.
    pub fn open() -> Result<Self, String> {
        Self::open_from(&["libvulkan.so.1", "libvulkan.so"])
    }

    /// Opens the Vulkan loader from the first loadable library path in `candidates`.
    pub fn open_from(candidates: &[&str]) -> Result<Self, String> {
        let mut handle = null_mut();
        for path in candidates {
            let Ok(cpath) = CString::new(*path) else {
                continue;
            };
            // SAFETY: `cpath` is NUL-terminated; `RTLD_NODELETE` keeps the loader
            // resident for the process lifetime to avoid ICD teardown crashes.
            let h = unsafe {
                libc::dlopen(cpath.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL | libc::RTLD_NODELETE)
            };
            if !h.is_null() {
                handle = h;
                break;
            }
        }
        if handle.is_null() {
            return Err("could not load libvulkan.so.1".to_owned());
        }
        // SAFETY: `handle` is a valid shared object opened above; `vkGetInstanceProcAddr`
        // has the standard Vulkan loader signature.
        let sym = unsafe { libc::dlsym(handle, c"vkGetInstanceProcAddr".as_ptr()) };
        if sym.is_null() {
            return Err("libvulkan missing vkGetInstanceProcAddr".to_owned());
        }
        // SAFETY: non-null symbol pointer with exact `PFN_vkGetInstanceProcAddr` ABI.
        let get_instance_proc_addr: PFN_vkGetInstanceProcAddr =
            unsafe { std::mem::transmute::<*mut c_void, PFN_vkGetInstanceProcAddr>(sym) };

        let load_global = |name: &CStr| -> PFN_vkVoidFunction {
            // SAFETY: Vulkan guarantees global commands resolve with `VK_NULL_HANDLE`.
            unsafe { get_instance_proc_addr(VkInstance::NULL, name.as_ptr()) }
        };

        let create_instance: PFN_vkCreateInstance = match load_global(c"vkCreateInstance") {
            // SAFETY: resolved from `vkGetInstanceProcAddr` by exact Vulkan command name.
            Some(f) => unsafe { std::mem::transmute::<unsafe extern "system" fn(), PFN_vkCreateInstance>(f) },
            None => return Err("libvulkan missing vkCreateInstance".to_owned()),
        };
        let enumerate_instance_version = load_global(c"vkEnumerateInstanceVersion")
            // SAFETY: resolved by exact Vulkan command name.
            .map(|f| unsafe {
                std::mem::transmute::<unsafe extern "system" fn(), PFN_vkEnumerateInstanceVersion>(f)
            });
        let enumerate_instance_extension_properties =
            load_global(c"vkEnumerateInstanceExtensionProperties")
                // SAFETY: resolved by exact Vulkan command name.
                .map(|f| unsafe {
                    std::mem::transmute::<
                        unsafe extern "system" fn(),
                        PFN_vkEnumerateInstanceExtensionProperties,
                    >(f)
                });

        Ok(Self {
            get_instance_proc_addr,
            create_instance,
            enumerate_instance_version,
            enumerate_instance_extension_properties,
        })
    }

    /// Loads instance-level dispatch pointers for a live `VkInstance`.
    ///
    /// # Safety
    /// `instance` must be a valid live `VkInstance` created by this loader.
    pub unsafe fn load_instance(&self, instance: VkInstance) -> Result<InstanceFn, String> {
        // SAFETY: forwarded to `InstanceFn::load` with caller's validity guarantee.
        unsafe { InstanceFn::load(self.get_instance_proc_addr, instance) }
    }
}

/// Instance-level Vulkan function table.
#[derive(Clone, Copy)]
pub struct InstanceFn {
    pub destroy_instance: PFN_vkDestroyInstance,
    pub enumerate_physical_devices: PFN_vkEnumeratePhysicalDevices,
    pub get_physical_device_properties: PFN_vkGetPhysicalDeviceProperties,
    pub get_physical_device_properties2: PFN_vkGetPhysicalDeviceProperties2,
    pub get_physical_device_features: PFN_vkGetPhysicalDeviceFeatures,
    pub get_physical_device_features2: PFN_vkGetPhysicalDeviceFeatures2,
    pub get_physical_device_queue_family_properties: PFN_vkGetPhysicalDeviceQueueFamilyProperties,
    pub get_physical_device_queue_family_properties2: PFN_vkGetPhysicalDeviceQueueFamilyProperties2,
    pub get_physical_device_memory_properties: PFN_vkGetPhysicalDeviceMemoryProperties,
    pub get_physical_device_memory_properties2: PFN_vkGetPhysicalDeviceMemoryProperties2,
    pub get_physical_device_format_properties: PFN_vkGetPhysicalDeviceFormatProperties,
    pub get_physical_device_format_properties2: PFN_vkGetPhysicalDeviceFormatProperties2,
    pub get_physical_device_image_format_properties2: PFN_vkGetPhysicalDeviceImageFormatProperties2,
    pub enumerate_device_extension_properties: PFN_vkEnumerateDeviceExtensionProperties,
    pub create_device: PFN_vkCreateDevice,
    pub get_device_proc_addr: PFN_vkGetDeviceProcAddr,
    pub get_physical_device_video_capabilities_khr: Option<PFN_vkGetPhysicalDeviceVideoCapabilitiesKHR>,
    pub get_physical_device_video_format_properties_khr:
        Option<PFN_vkGetPhysicalDeviceVideoFormatPropertiesKHR>,
}

impl InstanceFn {
    /// Resolves instance-level functions via `vkGetInstanceProcAddr`.
    ///
    /// # Safety
    /// `instance` must be a live `VkInstance`.
    pub unsafe fn load(gipa: PFN_vkGetInstanceProcAddr, instance: VkInstance) -> Result<Self, String> {
        macro_rules! req {
            ($name:literal, $ty:ty) => {{
                let cstr = CStr::from_bytes_with_nul(concat!($name, "\0").as_bytes()).unwrap();
                // SAFETY: `instance` is valid per caller contract and `cstr` is NUL-terminated.
                match unsafe { gipa(instance, cstr.as_ptr()) } {
                    // SAFETY: Vulkan command pointer matches exact `PFN_vk*` signature.
                    Some(f) => unsafe { std::mem::transmute::<unsafe extern "system" fn(), $ty>(f) },
                    None => return Err(format!("Vulkan instance missing {}", $name)),
                }
            }};
        }
        macro_rules! opt {
            ($name:literal, $ty:ty) => {{
                let cstr = CStr::from_bytes_with_nul(concat!($name, "\0").as_bytes()).unwrap();
                // SAFETY: `instance` is valid per caller contract and `cstr` is NUL-terminated.
                unsafe { gipa(instance, cstr.as_ptr()) }
                    // SAFETY: Vulkan command pointer matches exact `PFN_vk*` signature.
                    .map(|f| unsafe { std::mem::transmute::<unsafe extern "system" fn(), $ty>(f) })
            }};
        }
        Ok(Self {
            destroy_instance: req!("vkDestroyInstance", PFN_vkDestroyInstance),
            enumerate_physical_devices: req!("vkEnumeratePhysicalDevices", PFN_vkEnumeratePhysicalDevices),
            get_physical_device_properties: req!(
                "vkGetPhysicalDeviceProperties",
                PFN_vkGetPhysicalDeviceProperties
            ),
            get_physical_device_properties2: req!(
                "vkGetPhysicalDeviceProperties2",
                PFN_vkGetPhysicalDeviceProperties2
            ),
            get_physical_device_features: req!(
                "vkGetPhysicalDeviceFeatures",
                PFN_vkGetPhysicalDeviceFeatures
            ),
            get_physical_device_features2: req!(
                "vkGetPhysicalDeviceFeatures2",
                PFN_vkGetPhysicalDeviceFeatures2
            ),
            get_physical_device_queue_family_properties: req!(
                "vkGetPhysicalDeviceQueueFamilyProperties",
                PFN_vkGetPhysicalDeviceQueueFamilyProperties
            ),
            get_physical_device_queue_family_properties2: req!(
                "vkGetPhysicalDeviceQueueFamilyProperties2",
                PFN_vkGetPhysicalDeviceQueueFamilyProperties2
            ),
            get_physical_device_memory_properties: req!(
                "vkGetPhysicalDeviceMemoryProperties",
                PFN_vkGetPhysicalDeviceMemoryProperties
            ),
            get_physical_device_memory_properties2: req!(
                "vkGetPhysicalDeviceMemoryProperties2",
                PFN_vkGetPhysicalDeviceMemoryProperties2
            ),
            get_physical_device_format_properties: req!(
                "vkGetPhysicalDeviceFormatProperties",
                PFN_vkGetPhysicalDeviceFormatProperties
            ),
            get_physical_device_format_properties2: req!(
                "vkGetPhysicalDeviceFormatProperties2",
                PFN_vkGetPhysicalDeviceFormatProperties2
            ),
            get_physical_device_image_format_properties2: req!(
                "vkGetPhysicalDeviceImageFormatProperties2",
                PFN_vkGetPhysicalDeviceImageFormatProperties2
            ),
            enumerate_device_extension_properties: req!(
                "vkEnumerateDeviceExtensionProperties",
                PFN_vkEnumerateDeviceExtensionProperties
            ),
            create_device: req!("vkCreateDevice", PFN_vkCreateDevice),
            get_device_proc_addr: req!("vkGetDeviceProcAddr", PFN_vkGetDeviceProcAddr),
            get_physical_device_video_capabilities_khr: opt!(
                "vkGetPhysicalDeviceVideoCapabilitiesKHR",
                PFN_vkGetPhysicalDeviceVideoCapabilitiesKHR
            ),
            get_physical_device_video_format_properties_khr: opt!(
                "vkGetPhysicalDeviceVideoFormatPropertiesKHR",
                PFN_vkGetPhysicalDeviceVideoFormatPropertiesKHR
            ),
        })
    }

    /// Loads device-level dispatch pointers for a live `VkDevice`.
    ///
    /// # Safety
    /// `device` must be a live `VkDevice` created from this instance.
    pub unsafe fn load_device(&self, device: VkDevice) -> Result<DeviceFn, String> {
        // SAFETY: forwarded to `DeviceFn::load` with caller's validity guarantee.
        unsafe { DeviceFn::load(self.get_device_proc_addr, device) }
    }
}

/// Device-level Vulkan 1.3 + compute + DMA-BUF + Vulkan Video function table.
#[derive(Clone, Copy)]
pub struct DeviceFn {
    pub destroy_device: PFN_vkDestroyDevice,
    pub get_device_queue: PFN_vkGetDeviceQueue,
    pub device_wait_idle: PFN_vkDeviceWaitIdle,
    pub queue_wait_idle: PFN_vkQueueWaitIdle,
    pub create_command_pool: PFN_vkCreateCommandPool,
    pub destroy_command_pool: PFN_vkDestroyCommandPool,
    pub reset_command_pool: PFN_vkResetCommandPool,
    pub allocate_command_buffers: PFN_vkAllocateCommandBuffers,
    pub free_command_buffers: PFN_vkFreeCommandBuffers,
    pub begin_command_buffer: PFN_vkBeginCommandBuffer,
    pub end_command_buffer: PFN_vkEndCommandBuffer,
    pub reset_command_buffer: PFN_vkResetCommandBuffer,
    pub create_fence: PFN_vkCreateFence,
    pub destroy_fence: PFN_vkDestroyFence,
    pub wait_for_fences: PFN_vkWaitForFences,
    pub reset_fences: PFN_vkResetFences,
    pub get_fence_status: PFN_vkGetFenceStatus,
    pub create_semaphore: PFN_vkCreateSemaphore,
    pub destroy_semaphore: PFN_vkDestroySemaphore,
    pub queue_submit: PFN_vkQueueSubmit,
    pub queue_submit2: PFN_vkQueueSubmit2,
    pub create_buffer: PFN_vkCreateBuffer,
    pub destroy_buffer: PFN_vkDestroyBuffer,
    pub get_buffer_memory_requirements: PFN_vkGetBufferMemoryRequirements,
    pub bind_buffer_memory: PFN_vkBindBufferMemory,
    pub create_image: PFN_vkCreateImage,
    pub destroy_image: PFN_vkDestroyImage,
    pub get_image_memory_requirements: PFN_vkGetImageMemoryRequirements,
    pub get_image_memory_requirements2: PFN_vkGetImageMemoryRequirements2,
    pub bind_image_memory: PFN_vkBindImageMemory,
    pub bind_image_memory2: PFN_vkBindImageMemory2,
    pub get_image_subresource_layout: PFN_vkGetImageSubresourceLayout,
    pub create_image_view: PFN_vkCreateImageView,
    pub destroy_image_view: PFN_vkDestroyImageView,
    pub allocate_memory: PFN_vkAllocateMemory,
    pub free_memory: PFN_vkFreeMemory,
    pub map_memory: PFN_vkMapMemory,
    pub unmap_memory: PFN_vkUnmapMemory,
    pub flush_mapped_memory_ranges: PFN_vkFlushMappedMemoryRanges,
    pub invalidate_mapped_memory_ranges: PFN_vkInvalidateMappedMemoryRanges,
    pub create_sampler: PFN_vkCreateSampler,
    pub destroy_sampler: PFN_vkDestroySampler,
    pub create_shader_module: PFN_vkCreateShaderModule,
    pub destroy_shader_module: PFN_vkDestroyShaderModule,
    pub create_descriptor_set_layout: PFN_vkCreateDescriptorSetLayout,
    pub destroy_descriptor_set_layout: PFN_vkDestroyDescriptorSetLayout,
    pub create_pipeline_layout: PFN_vkCreatePipelineLayout,
    pub destroy_pipeline_layout: PFN_vkDestroyPipelineLayout,
    pub create_compute_pipelines: PFN_vkCreateComputePipelines,
    pub destroy_pipeline: PFN_vkDestroyPipeline,
    pub create_descriptor_pool: PFN_vkCreateDescriptorPool,
    pub destroy_descriptor_pool: PFN_vkDestroyDescriptorPool,
    pub reset_descriptor_pool: PFN_vkResetDescriptorPool,
    pub allocate_descriptor_sets: PFN_vkAllocateDescriptorSets,
    pub update_descriptor_sets: PFN_vkUpdateDescriptorSets,
    pub create_query_pool: PFN_vkCreateQueryPool,
    pub destroy_query_pool: PFN_vkDestroyQueryPool,
    pub get_query_pool_results: PFN_vkGetQueryPoolResults,
    pub cmd_reset_query_pool: PFN_vkCmdResetQueryPool,
    pub cmd_begin_query: PFN_vkCmdBeginQuery,
    pub cmd_end_query: PFN_vkCmdEndQuery,
    pub cmd_pipeline_barrier2: PFN_vkCmdPipelineBarrier2,
    pub cmd_copy_image: PFN_vkCmdCopyImage,
    pub cmd_copy_image_to_buffer: PFN_vkCmdCopyImageToBuffer,
    pub cmd_copy_buffer_to_image: PFN_vkCmdCopyBufferToImage,
    pub cmd_copy_buffer: PFN_vkCmdCopyBuffer,
    pub cmd_bind_pipeline: PFN_vkCmdBindPipeline,
    pub cmd_bind_descriptor_sets: PFN_vkCmdBindDescriptorSets,
    pub cmd_push_constants: PFN_vkCmdPushConstants,
    pub cmd_dispatch: PFN_vkCmdDispatch,
    // Extension commands (optional at load time)
    pub get_memory_fd_khr: Option<PFN_vkGetMemoryFdKHR>,
    pub get_memory_fd_properties_khr: Option<PFN_vkGetMemoryFdPropertiesKHR>,
    pub get_image_drm_format_modifier_properties_ext: Option<PFN_vkGetImageDrmFormatModifierPropertiesEXT>,
    pub create_video_session_khr: Option<PFN_vkCreateVideoSessionKHR>,
    pub destroy_video_session_khr: Option<PFN_vkDestroyVideoSessionKHR>,
    pub get_video_session_memory_requirements_khr: Option<PFN_vkGetVideoSessionMemoryRequirementsKHR>,
    pub bind_video_session_memory_khr: Option<PFN_vkBindVideoSessionMemoryKHR>,
    pub create_video_session_parameters_khr: Option<PFN_vkCreateVideoSessionParametersKHR>,
    pub update_video_session_parameters_khr: Option<PFN_vkUpdateVideoSessionParametersKHR>,
    pub destroy_video_session_parameters_khr: Option<PFN_vkDestroyVideoSessionParametersKHR>,
    pub cmd_begin_video_coding_khr: Option<PFN_vkCmdBeginVideoCodingKHR>,
    pub cmd_end_video_coding_khr: Option<PFN_vkCmdEndVideoCodingKHR>,
    pub cmd_control_video_coding_khr: Option<PFN_vkCmdControlVideoCodingKHR>,
    pub cmd_decode_video_khr: Option<PFN_vkCmdDecodeVideoKHR>,
}

impl DeviceFn {
    /// Resolves device-level functions via `vkGetDeviceProcAddr`.
    ///
    /// # Safety
    /// `device` must be a live `VkDevice`.
    pub unsafe fn load(gdpa: PFN_vkGetDeviceProcAddr, device: VkDevice) -> Result<Self, String> {
        macro_rules! req {
            ($name:literal, $ty:ty) => {{
                let cstr = CStr::from_bytes_with_nul(concat!($name, "\0").as_bytes()).unwrap();
                // SAFETY: `device` is valid per caller contract and `cstr` is NUL-terminated.
                match unsafe { gdpa(device, cstr.as_ptr()) } {
                    // SAFETY: Vulkan command pointer matches exact `PFN_vk*` signature.
                    Some(f) => unsafe { std::mem::transmute::<unsafe extern "system" fn(), $ty>(f) },
                    None => return Err(format!("Vulkan device missing {}", $name)),
                }
            }};
        }
        macro_rules! opt {
            ($name:literal, $ty:ty) => {{
                let cstr = CStr::from_bytes_with_nul(concat!($name, "\0").as_bytes()).unwrap();
                // SAFETY: `device` is valid per caller contract and `cstr` is NUL-terminated.
                unsafe { gdpa(device, cstr.as_ptr()) }
                    // SAFETY: Vulkan command pointer matches exact `PFN_vk*` signature.
                    .map(|f| unsafe { std::mem::transmute::<unsafe extern "system" fn(), $ty>(f) })
            }};
        }
        Ok(Self {
            destroy_device: req!("vkDestroyDevice", PFN_vkDestroyDevice),
            get_device_queue: req!("vkGetDeviceQueue", PFN_vkGetDeviceQueue),
            device_wait_idle: req!("vkDeviceWaitIdle", PFN_vkDeviceWaitIdle),
            queue_wait_idle: req!("vkQueueWaitIdle", PFN_vkQueueWaitIdle),
            create_command_pool: req!("vkCreateCommandPool", PFN_vkCreateCommandPool),
            destroy_command_pool: req!("vkDestroyCommandPool", PFN_vkDestroyCommandPool),
            reset_command_pool: req!("vkResetCommandPool", PFN_vkResetCommandPool),
            allocate_command_buffers: req!("vkAllocateCommandBuffers", PFN_vkAllocateCommandBuffers),
            free_command_buffers: req!("vkFreeCommandBuffers", PFN_vkFreeCommandBuffers),
            begin_command_buffer: req!("vkBeginCommandBuffer", PFN_vkBeginCommandBuffer),
            end_command_buffer: req!("vkEndCommandBuffer", PFN_vkEndCommandBuffer),
            reset_command_buffer: req!("vkResetCommandBuffer", PFN_vkResetCommandBuffer),
            create_fence: req!("vkCreateFence", PFN_vkCreateFence),
            destroy_fence: req!("vkDestroyFence", PFN_vkDestroyFence),
            wait_for_fences: req!("vkWaitForFences", PFN_vkWaitForFences),
            reset_fences: req!("vkResetFences", PFN_vkResetFences),
            get_fence_status: req!("vkGetFenceStatus", PFN_vkGetFenceStatus),
            create_semaphore: req!("vkCreateSemaphore", PFN_vkCreateSemaphore),
            destroy_semaphore: req!("vkDestroySemaphore", PFN_vkDestroySemaphore),
            queue_submit: req!("vkQueueSubmit", PFN_vkQueueSubmit),
            queue_submit2: req!("vkQueueSubmit2", PFN_vkQueueSubmit2),
            create_buffer: req!("vkCreateBuffer", PFN_vkCreateBuffer),
            destroy_buffer: req!("vkDestroyBuffer", PFN_vkDestroyBuffer),
            get_buffer_memory_requirements: req!(
                "vkGetBufferMemoryRequirements",
                PFN_vkGetBufferMemoryRequirements
            ),
            bind_buffer_memory: req!("vkBindBufferMemory", PFN_vkBindBufferMemory),
            create_image: req!("vkCreateImage", PFN_vkCreateImage),
            destroy_image: req!("vkDestroyImage", PFN_vkDestroyImage),
            get_image_memory_requirements: req!(
                "vkGetImageMemoryRequirements",
                PFN_vkGetImageMemoryRequirements
            ),
            get_image_memory_requirements2: req!(
                "vkGetImageMemoryRequirements2",
                PFN_vkGetImageMemoryRequirements2
            ),
            bind_image_memory: req!("vkBindImageMemory", PFN_vkBindImageMemory),
            bind_image_memory2: req!("vkBindImageMemory2", PFN_vkBindImageMemory2),
            get_image_subresource_layout: req!(
                "vkGetImageSubresourceLayout",
                PFN_vkGetImageSubresourceLayout
            ),
            create_image_view: req!("vkCreateImageView", PFN_vkCreateImageView),
            destroy_image_view: req!("vkDestroyImageView", PFN_vkDestroyImageView),
            allocate_memory: req!("vkAllocateMemory", PFN_vkAllocateMemory),
            free_memory: req!("vkFreeMemory", PFN_vkFreeMemory),
            map_memory: req!("vkMapMemory", PFN_vkMapMemory),
            unmap_memory: req!("vkUnmapMemory", PFN_vkUnmapMemory),
            flush_mapped_memory_ranges: req!("vkFlushMappedMemoryRanges", PFN_vkFlushMappedMemoryRanges),
            invalidate_mapped_memory_ranges: req!(
                "vkInvalidateMappedMemoryRanges",
                PFN_vkInvalidateMappedMemoryRanges
            ),
            create_sampler: req!("vkCreateSampler", PFN_vkCreateSampler),
            destroy_sampler: req!("vkDestroySampler", PFN_vkDestroySampler),
            create_shader_module: req!("vkCreateShaderModule", PFN_vkCreateShaderModule),
            destroy_shader_module: req!("vkDestroyShaderModule", PFN_vkDestroyShaderModule),
            create_descriptor_set_layout: req!(
                "vkCreateDescriptorSetLayout",
                PFN_vkCreateDescriptorSetLayout
            ),
            destroy_descriptor_set_layout: req!(
                "vkDestroyDescriptorSetLayout",
                PFN_vkDestroyDescriptorSetLayout
            ),
            create_pipeline_layout: req!("vkCreatePipelineLayout", PFN_vkCreatePipelineLayout),
            destroy_pipeline_layout: req!("vkDestroyPipelineLayout", PFN_vkDestroyPipelineLayout),
            create_compute_pipelines: req!("vkCreateComputePipelines", PFN_vkCreateComputePipelines),
            destroy_pipeline: req!("vkDestroyPipeline", PFN_vkDestroyPipeline),
            create_descriptor_pool: req!("vkCreateDescriptorPool", PFN_vkCreateDescriptorPool),
            destroy_descriptor_pool: req!("vkDestroyDescriptorPool", PFN_vkDestroyDescriptorPool),
            reset_descriptor_pool: req!("vkResetDescriptorPool", PFN_vkResetDescriptorPool),
            allocate_descriptor_sets: req!("vkAllocateDescriptorSets", PFN_vkAllocateDescriptorSets),
            update_descriptor_sets: req!("vkUpdateDescriptorSets", PFN_vkUpdateDescriptorSets),
            create_query_pool: req!("vkCreateQueryPool", PFN_vkCreateQueryPool),
            destroy_query_pool: req!("vkDestroyQueryPool", PFN_vkDestroyQueryPool),
            get_query_pool_results: req!("vkGetQueryPoolResults", PFN_vkGetQueryPoolResults),
            cmd_reset_query_pool: req!("vkCmdResetQueryPool", PFN_vkCmdResetQueryPool),
            cmd_begin_query: req!("vkCmdBeginQuery", PFN_vkCmdBeginQuery),
            cmd_end_query: req!("vkCmdEndQuery", PFN_vkCmdEndQuery),
            cmd_pipeline_barrier2: req!("vkCmdPipelineBarrier2", PFN_vkCmdPipelineBarrier2),
            cmd_copy_image: req!("vkCmdCopyImage", PFN_vkCmdCopyImage),
            cmd_copy_image_to_buffer: req!("vkCmdCopyImageToBuffer", PFN_vkCmdCopyImageToBuffer),
            cmd_copy_buffer_to_image: req!("vkCmdCopyBufferToImage", PFN_vkCmdCopyBufferToImage),
            cmd_copy_buffer: req!("vkCmdCopyBuffer", PFN_vkCmdCopyBuffer),
            cmd_bind_pipeline: req!("vkCmdBindPipeline", PFN_vkCmdBindPipeline),
            cmd_bind_descriptor_sets: req!("vkCmdBindDescriptorSets", PFN_vkCmdBindDescriptorSets),
            cmd_push_constants: req!("vkCmdPushConstants", PFN_vkCmdPushConstants),
            cmd_dispatch: req!("vkCmdDispatch", PFN_vkCmdDispatch),
            get_memory_fd_khr: opt!("vkGetMemoryFdKHR", PFN_vkGetMemoryFdKHR),
            get_memory_fd_properties_khr: opt!("vkGetMemoryFdPropertiesKHR", PFN_vkGetMemoryFdPropertiesKHR),
            get_image_drm_format_modifier_properties_ext: opt!(
                "vkGetImageDrmFormatModifierPropertiesEXT",
                PFN_vkGetImageDrmFormatModifierPropertiesEXT
            ),
            create_video_session_khr: opt!("vkCreateVideoSessionKHR", PFN_vkCreateVideoSessionKHR),
            destroy_video_session_khr: opt!("vkDestroyVideoSessionKHR", PFN_vkDestroyVideoSessionKHR),
            get_video_session_memory_requirements_khr: opt!(
                "vkGetVideoSessionMemoryRequirementsKHR",
                PFN_vkGetVideoSessionMemoryRequirementsKHR
            ),
            bind_video_session_memory_khr: opt!(
                "vkBindVideoSessionMemoryKHR",
                PFN_vkBindVideoSessionMemoryKHR
            ),
            create_video_session_parameters_khr: opt!(
                "vkCreateVideoSessionParametersKHR",
                PFN_vkCreateVideoSessionParametersKHR
            ),
            update_video_session_parameters_khr: opt!(
                "vkUpdateVideoSessionParametersKHR",
                PFN_vkUpdateVideoSessionParametersKHR
            ),
            destroy_video_session_parameters_khr: opt!(
                "vkDestroyVideoSessionParametersKHR",
                PFN_vkDestroyVideoSessionParametersKHR
            ),
            cmd_begin_video_coding_khr: opt!("vkCmdBeginVideoCodingKHR", PFN_vkCmdBeginVideoCodingKHR),
            cmd_end_video_coding_khr: opt!("vkCmdEndVideoCodingKHR", PFN_vkCmdEndVideoCodingKHR),
            cmd_control_video_coding_khr: opt!("vkCmdControlVideoCodingKHR", PFN_vkCmdControlVideoCodingKHR),
            cmd_decode_video_khr: opt!("vkCmdDecodeVideoKHR", PFN_vkCmdDecodeVideoKHR),
        })
    }

    /// Whether all 11 `VK_KHR_video_queue` + `VK_KHR_video_decode_queue` commands resolved.
    #[inline]
    pub fn has_video_decode_fns(&self) -> bool {
        self.create_video_session_khr.is_some()
            && self.destroy_video_session_khr.is_some()
            && self.get_video_session_memory_requirements_khr.is_some()
            && self.bind_video_session_memory_khr.is_some()
            && self.create_video_session_parameters_khr.is_some()
            && self.update_video_session_parameters_khr.is_some()
            && self.destroy_video_session_parameters_khr.is_some()
            && self.cmd_begin_video_coding_khr.is_some()
            && self.cmd_end_video_coding_khr.is_some()
            && self.cmd_control_video_coding_khr.is_some()
            && self.cmd_decode_video_khr.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn handles_and_dispatch_are_send_sync() {
        assert_send_sync::<VkLibrary>();
        assert_send_sync::<InstanceFn>();
        assert_send_sync::<DeviceFn>();
        assert_send_sync::<VkInstance>();
        assert_send_sync::<VkPhysicalDevice>();
        assert_send_sync::<VkDevice>();
        assert_send_sync::<VkQueue>();
        assert_send_sync::<VkCommandBuffer>();
        assert_send_sync::<VkVideoSessionKHR>();
        assert!(VkInstance::default().is_null());
        assert!(VkImage::default().is_null());
        assert!(VkVideoSessionKHR::default().is_null());
    }

    #[test]
    fn versions_and_result_helpers() {
        assert_eq!(VK_API_VERSION_1_3, (1 << 22) | (3 << 12));
        assert_eq!(VK_STD_VULKAN_VIDEO_CODEC_H264_DECODE_SPEC_VERSION, 0x0040_0000);
        assert_eq!(VK_STD_VULKAN_VIDEO_CODEC_H265_DECODE_SPEC_VERSION, 0x0040_0000);
        assert_eq!(VK_STD_VULKAN_VIDEO_CODEC_AV1_DECODE_SPEC_VERSION, 0x0040_0000);
        assert_eq!(VK_STD_VULKAN_VIDEO_CODEC_VP9_DECODE_SPEC_VERSION, 0x0040_0000);
        assert_eq!(vk_ok(VK_SUCCESS), Ok(()));
        assert_eq!(vk_ok(VK_ERROR_DEVICE_LOST), Err(VK_ERROR_DEVICE_LOST));
        assert_eq!(
            vk_result_name(VK_ERROR_VIDEO_PROFILE_FORMAT_NOT_SUPPORTED_KHR),
            "VK_ERROR_VIDEO_PROFILE_FORMAT_NOT_SUPPORTED_KHR"
        );
    }

    #[test]
    fn default_stypes_match_vulkan_spec() {
        assert_eq!(VkVideoProfileInfoKHR::default().s_type, 1000023000);
        assert_eq!(VkVideoDecodeInfoKHR::default().s_type, 1000024000);
        assert_eq!(VkVideoDecodeH264ProfileInfoKHR::default().s_type, 1000040003);
        assert_eq!(VkVideoDecodeH264DpbSlotInfoKHR::default().s_type, 1000040006);
        assert_eq!(VkVideoDecodeH265DpbSlotInfoKHR::default().s_type, 1000187005);
        assert_eq!(VkVideoDecodeAV1ProfileInfoKHR::default().s_type, 1000512003);
        assert_eq!(VkVideoDecodeAV1DpbSlotInfoKHR::default().s_type, 1000512005);
        assert_eq!(VkPhysicalDeviceVideoDecodeVP9FeaturesKHR::default().s_type, 1000514000);
        assert_eq!(VkVideoDecodeVP9PictureInfoKHR::default().s_type, 1000514002);
        assert_eq!(VkPhysicalDeviceVideoMaintenance1FeaturesKHR::default().s_type, 1000515000);
        assert_eq!(VkPhysicalDeviceVideoMaintenance2FeaturesKHR::default().s_type, 1000586000);
        assert_eq!(VkVideoDecodeAV1InlineSessionParametersInfoKHR::default().s_type, 1000586003);
        assert_eq!(VkPhysicalDeviceDrmPropertiesEXT::default().s_type, 1000353000);
        assert_eq!(VkImageDrmFormatModifierListCreateInfoEXT::default().s_type, 1000158003);
    }

    #[test]
    fn codec_bitfields_pack_lsb_first_matching_c_abi() {
        let h264 = StdVideoH264SpsFlags::default()
            .with_constraint_set0_flag(true)
            .with_frame_mbs_only_flag(true)
            .with_vui_parameters_present_flag(true);
        assert_eq!(h264.0, (1 << 0) | (1 << 8) | (1 << 15));
        assert!(h264.constraint_set0_flag());
        assert!(!h264.constraint_set1_flag());
        assert!(h264.frame_mbs_only_flag());
        assert!(h264.vui_parameters_present_flag());

        let hrd = StdVideoH265HrdFlags::default()
            .with_nal_hrd_parameters_present_flag(true)
            .with_sub_pic_hrd_params_present_flag(true)
            .with_fixed_pic_rate_general_flag(0xAB)
            .with_fixed_pic_rate_within_cvs_flag(0xCD)
            .with_low_delay_hrd_flag(0xEF);
        assert_eq!(hrd.0, (1 << 0) | (1 << 2) | (0xAB << 4) | (0xCD << 12) | (0xEF << 20));
        assert_eq!(hrd.fixed_pic_rate_general_flag(), 0xAB);
        assert_eq!(hrd.fixed_pic_rate_within_cvs_flag(), 0xCD);
        assert_eq!(hrd.low_delay_hrd_flag(), 0xEF);
        assert_eq!(hrd.with_fixed_pic_rate_general_flag(0x12).fixed_pic_rate_general_flag(), 0x12);

        let av1 = StdVideoDecodeAV1PictureInfoFlags::default()
            .with_error_resilient_mode(true)
            .with_use_superres(true)
            .with_UsesLr(true)
            .with_apply_grain(true);
        assert!(av1.error_resilient_mode());
        assert!(av1.use_superres());
        assert!(av1.UsesLr());
        assert!(av1.apply_grain());
        assert_eq!(av1.0, (1 << 0) | (1 << 2) | (1 << 26) | (1 << 28));

        let vp9 = StdVideoDecodeVP9PictureInfoFlags::default()
            .with_error_resilient_mode(true)
            .with_show_frame(true)
            .with_UsePrevFrameMvs(true);
        assert_eq!(vp9.0, (1 << 0) | (1 << 6) | (1 << 7));
        assert!(vp9.UsePrevFrameMvs());
        assert!(!vp9.intra_only());
    }
}
