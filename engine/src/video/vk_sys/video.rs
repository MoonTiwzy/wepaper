//! `VK_KHR_video_queue`, `VK_KHR_video_decode_queue`, and `VK_KHR_video_maintenance1/2` structs.
//!
//! Every struct layout (`size_of`, `align_of`, and every field `offset_of`) is
//! verified at compile time against Khronos Vulkan 1.4.370 LP64 C ABI.

#![allow(non_camel_case_types, non_snake_case, dead_code)]

use ::core::ffi::c_void;

use super::*;

// Video capability flags
pub const VK_VIDEO_CAPABILITY_PROTECTED_CONTENT_BIT_KHR: VkFlags = 0x0000_0001;
pub const VK_VIDEO_CAPABILITY_SEPARATE_REFERENCE_IMAGES_BIT_KHR: VkFlags = 0x0000_0002;

// Video codec operation flags
pub const VK_VIDEO_CODEC_OPERATION_NONE_KHR: VkFlags = 0;
pub const VK_VIDEO_CODEC_OPERATION_DECODE_H264_BIT_KHR: VkFlags = 0x0000_0001;
pub const VK_VIDEO_CODEC_OPERATION_DECODE_H265_BIT_KHR: VkFlags = 0x0000_0002;
pub const VK_VIDEO_CODEC_OPERATION_DECODE_AV1_BIT_KHR: VkFlags = 0x0000_0004;
pub const VK_VIDEO_CODEC_OPERATION_DECODE_VP9_BIT_KHR: VkFlags = 0x0000_0008;

// Video chroma subsampling flags
pub const VK_VIDEO_CHROMA_SUBSAMPLING_INVALID_KHR: VkFlags = 0;
pub const VK_VIDEO_CHROMA_SUBSAMPLING_MONOCHROME_BIT_KHR: VkFlags = 0x0000_0001;
pub const VK_VIDEO_CHROMA_SUBSAMPLING_420_BIT_KHR: VkFlags = 0x0000_0002;
pub const VK_VIDEO_CHROMA_SUBSAMPLING_422_BIT_KHR: VkFlags = 0x0000_0004;
pub const VK_VIDEO_CHROMA_SUBSAMPLING_444_BIT_KHR: VkFlags = 0x0000_0008;

// Video component bit depth flags (non-linear: 8=0x1, 10=0x4, 12=0x10)
pub const VK_VIDEO_COMPONENT_BIT_DEPTH_INVALID_KHR: VkFlags = 0;
pub const VK_VIDEO_COMPONENT_BIT_DEPTH_8_BIT_KHR: VkFlags = 0x0000_0001;
pub const VK_VIDEO_COMPONENT_BIT_DEPTH_10_BIT_KHR: VkFlags = 0x0000_0004;
pub const VK_VIDEO_COMPONENT_BIT_DEPTH_12_BIT_KHR: VkFlags = 0x0000_0010;

// Video session create flags
pub const VK_VIDEO_SESSION_CREATE_PROTECTED_CONTENT_BIT_KHR: VkFlags = 0x0000_0001;
pub const VK_VIDEO_SESSION_CREATE_ALLOW_ENCODE_PARAMETER_OPTIMIZATIONS_BIT_KHR: VkFlags = 0x0000_0002;
pub const VK_VIDEO_SESSION_CREATE_INLINE_QUERIES_BIT_KHR: VkFlags = 0x0000_0004;
pub const VK_VIDEO_SESSION_CREATE_INLINE_SESSION_PARAMETERS_BIT_KHR: VkFlags = 0x0000_0020;

// Video coding control flags
pub const VK_VIDEO_CODING_CONTROL_RESET_BIT_KHR: VkFlags = 0x0000_0001;

// Video decode capability flags
pub const VK_VIDEO_DECODE_CAPABILITY_DPB_AND_OUTPUT_COINCIDE_BIT_KHR: VkFlags = 0x0000_0001;
pub const VK_VIDEO_DECODE_CAPABILITY_DPB_AND_OUTPUT_DISTINCT_BIT_KHR: VkFlags = 0x0000_0002;

// Video decode usage flags
pub const VK_VIDEO_DECODE_USAGE_DEFAULT_KHR: VkFlags = 0;
pub const VK_VIDEO_DECODE_USAGE_TRANSCODING_BIT_KHR: VkFlags = 0x0000_0001;
pub const VK_VIDEO_DECODE_USAGE_OFFLINE_BIT_KHR: VkFlags = 0x0000_0002;
pub const VK_VIDEO_DECODE_USAGE_STREAMING_BIT_KHR: VkFlags = 0x0000_0004;

// H.264 picture layout flags
pub const VK_VIDEO_DECODE_H264_PICTURE_LAYOUT_PROGRESSIVE_KHR: VkFlags = 0;
pub const VK_VIDEO_DECODE_H264_PICTURE_LAYOUT_INTERLACED_INTERLEAVED_LINES_BIT_KHR: VkFlags = 0x0000_0001;
pub const VK_VIDEO_DECODE_H264_PICTURE_LAYOUT_INTERLACED_SEPARATE_PLANES_BIT_KHR: VkFlags = 0x0000_0002;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkQueueFamilyVideoPropertiesKHR {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub video_codec_operations: VkFlags,
}
impl Default for VkQueueFamilyVideoPropertiesKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_QUEUE_FAMILY_VIDEO_PROPERTIES_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkQueueFamilyVideoPropertiesKHR>() == 24);
    assert!(::core::mem::align_of::<VkQueueFamilyVideoPropertiesKHR>() == 8);
    assert!(::core::mem::offset_of!(VkQueueFamilyVideoPropertiesKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkQueueFamilyVideoPropertiesKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkQueueFamilyVideoPropertiesKHR, video_codec_operations) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoProfileInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub video_codec_operation: u32,
    pub chroma_subsampling: VkFlags,
    pub luma_bit_depth: VkFlags,
    pub chroma_bit_depth: VkFlags,
}
impl Default for VkVideoProfileInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_PROFILE_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoProfileInfoKHR>() == 32);
    assert!(::core::mem::align_of::<VkVideoProfileInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoProfileInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoProfileInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoProfileInfoKHR, video_codec_operation) == 16);
    assert!(::core::mem::offset_of!(VkVideoProfileInfoKHR, chroma_subsampling) == 20);
    assert!(::core::mem::offset_of!(VkVideoProfileInfoKHR, luma_bit_depth) == 24);
    assert!(::core::mem::offset_of!(VkVideoProfileInfoKHR, chroma_bit_depth) == 28);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoProfileListInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub profile_count: u32,
    pub p_profiles: *const VkVideoProfileInfoKHR,
}
impl Default for VkVideoProfileListInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_PROFILE_LIST_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoProfileListInfoKHR>() == 32);
    assert!(::core::mem::align_of::<VkVideoProfileListInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoProfileListInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoProfileListInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoProfileListInfoKHR, profile_count) == 16);
    assert!(::core::mem::offset_of!(VkVideoProfileListInfoKHR, p_profiles) == 24);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoCapabilitiesKHR {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub flags: VkFlags,
    pub min_bitstream_buffer_offset_alignment: VkDeviceSize,
    pub min_bitstream_buffer_size_alignment: VkDeviceSize,
    pub picture_access_granularity: VkExtent2D,
    pub min_coded_extent: VkExtent2D,
    pub max_coded_extent: VkExtent2D,
    pub max_dpb_slots: u32,
    pub max_active_reference_pictures: u32,
    pub std_header_version: VkExtensionProperties,
}
impl Default for VkVideoCapabilitiesKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_CAPABILITIES_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoCapabilitiesKHR>() == 336);
    assert!(::core::mem::align_of::<VkVideoCapabilitiesKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoCapabilitiesKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoCapabilitiesKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoCapabilitiesKHR, flags) == 16);
    assert!(::core::mem::offset_of!(VkVideoCapabilitiesKHR, min_bitstream_buffer_offset_alignment) == 24);
    assert!(::core::mem::offset_of!(VkVideoCapabilitiesKHR, min_bitstream_buffer_size_alignment) == 32);
    assert!(::core::mem::offset_of!(VkVideoCapabilitiesKHR, picture_access_granularity) == 40);
    assert!(::core::mem::offset_of!(VkVideoCapabilitiesKHR, min_coded_extent) == 48);
    assert!(::core::mem::offset_of!(VkVideoCapabilitiesKHR, max_coded_extent) == 56);
    assert!(::core::mem::offset_of!(VkVideoCapabilitiesKHR, max_dpb_slots) == 64);
    assert!(::core::mem::offset_of!(VkVideoCapabilitiesKHR, max_active_reference_pictures) == 68);
    assert!(::core::mem::offset_of!(VkVideoCapabilitiesKHR, std_header_version) == 72);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeCapabilitiesKHR {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub flags: VkFlags,
}
impl Default for VkVideoDecodeCapabilitiesKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_CAPABILITIES_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeCapabilitiesKHR>() == 24);
    assert!(::core::mem::align_of::<VkVideoDecodeCapabilitiesKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeCapabilitiesKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeCapabilitiesKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeCapabilitiesKHR, flags) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeUsageInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub video_usage_hints: VkFlags,
}
impl Default for VkVideoDecodeUsageInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_USAGE_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeUsageInfoKHR>() == 24);
    assert!(::core::mem::align_of::<VkVideoDecodeUsageInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeUsageInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeUsageInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeUsageInfoKHR, video_usage_hints) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPhysicalDeviceVideoFormatInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub image_usage: VkFlags,
}
impl Default for VkPhysicalDeviceVideoFormatInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VIDEO_FORMAT_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkPhysicalDeviceVideoFormatInfoKHR>() == 24);
    assert!(::core::mem::align_of::<VkPhysicalDeviceVideoFormatInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVideoFormatInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVideoFormatInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVideoFormatInfoKHR, image_usage) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoFormatPropertiesKHR {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub format: VkFormat,
    pub component_mapping: VkComponentMapping,
    pub image_create_flags: VkFlags,
    pub image_type: VkImageType,
    pub image_tiling: VkImageTiling,
    pub image_usage_flags: VkFlags,
}
impl Default for VkVideoFormatPropertiesKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_FORMAT_PROPERTIES_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoFormatPropertiesKHR>() == 56);
    assert!(::core::mem::align_of::<VkVideoFormatPropertiesKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoFormatPropertiesKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoFormatPropertiesKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoFormatPropertiesKHR, format) == 16);
    assert!(::core::mem::offset_of!(VkVideoFormatPropertiesKHR, component_mapping) == 20);
    assert!(::core::mem::offset_of!(VkVideoFormatPropertiesKHR, image_create_flags) == 36);
    assert!(::core::mem::offset_of!(VkVideoFormatPropertiesKHR, image_type) == 40);
    assert!(::core::mem::offset_of!(VkVideoFormatPropertiesKHR, image_tiling) == 44);
    assert!(::core::mem::offset_of!(VkVideoFormatPropertiesKHR, image_usage_flags) == 48);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoPictureResourceInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub coded_offset: VkOffset2D,
    pub coded_extent: VkExtent2D,
    pub base_array_layer: u32,
    pub image_view_binding: VkImageView,
}
impl Default for VkVideoPictureResourceInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_PICTURE_RESOURCE_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoPictureResourceInfoKHR>() == 48);
    assert!(::core::mem::align_of::<VkVideoPictureResourceInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoPictureResourceInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoPictureResourceInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoPictureResourceInfoKHR, coded_offset) == 16);
    assert!(::core::mem::offset_of!(VkVideoPictureResourceInfoKHR, coded_extent) == 24);
    assert!(::core::mem::offset_of!(VkVideoPictureResourceInfoKHR, base_array_layer) == 32);
    assert!(::core::mem::offset_of!(VkVideoPictureResourceInfoKHR, image_view_binding) == 40);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoReferenceSlotInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub slot_index: i32,
    pub p_picture_resource: *const VkVideoPictureResourceInfoKHR,
}
impl Default for VkVideoReferenceSlotInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_REFERENCE_SLOT_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoReferenceSlotInfoKHR>() == 32);
    assert!(::core::mem::align_of::<VkVideoReferenceSlotInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoReferenceSlotInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoReferenceSlotInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoReferenceSlotInfoKHR, slot_index) == 16);
    assert!(::core::mem::offset_of!(VkVideoReferenceSlotInfoKHR, p_picture_resource) == 24);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoSessionMemoryRequirementsKHR {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub memory_bind_index: u32,
    pub memory_requirements: VkMemoryRequirements,
}
impl Default for VkVideoSessionMemoryRequirementsKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_SESSION_MEMORY_REQUIREMENTS_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoSessionMemoryRequirementsKHR>() == 48);
    assert!(::core::mem::align_of::<VkVideoSessionMemoryRequirementsKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoSessionMemoryRequirementsKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoSessionMemoryRequirementsKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoSessionMemoryRequirementsKHR, memory_bind_index) == 16);
    assert!(::core::mem::offset_of!(VkVideoSessionMemoryRequirementsKHR, memory_requirements) == 24);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkBindVideoSessionMemoryInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub memory_bind_index: u32,
    pub memory: VkDeviceMemory,
    pub memory_offset: VkDeviceSize,
    pub memory_size: VkDeviceSize,
}
impl Default for VkBindVideoSessionMemoryInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_BIND_VIDEO_SESSION_MEMORY_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkBindVideoSessionMemoryInfoKHR>() == 48);
    assert!(::core::mem::align_of::<VkBindVideoSessionMemoryInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkBindVideoSessionMemoryInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkBindVideoSessionMemoryInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkBindVideoSessionMemoryInfoKHR, memory_bind_index) == 16);
    assert!(::core::mem::offset_of!(VkBindVideoSessionMemoryInfoKHR, memory) == 24);
    assert!(::core::mem::offset_of!(VkBindVideoSessionMemoryInfoKHR, memory_offset) == 32);
    assert!(::core::mem::offset_of!(VkBindVideoSessionMemoryInfoKHR, memory_size) == 40);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoSessionCreateInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub queue_family_index: u32,
    pub flags: VkFlags,
    pub p_video_profile: *const VkVideoProfileInfoKHR,
    pub picture_format: VkFormat,
    pub max_coded_extent: VkExtent2D,
    pub reference_picture_format: VkFormat,
    pub max_dpb_slots: u32,
    pub max_active_reference_pictures: u32,
    pub p_std_header_version: *const VkExtensionProperties,
}
impl Default for VkVideoSessionCreateInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_SESSION_CREATE_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoSessionCreateInfoKHR>() == 64);
    assert!(::core::mem::align_of::<VkVideoSessionCreateInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoSessionCreateInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoSessionCreateInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoSessionCreateInfoKHR, queue_family_index) == 16);
    assert!(::core::mem::offset_of!(VkVideoSessionCreateInfoKHR, flags) == 20);
    assert!(::core::mem::offset_of!(VkVideoSessionCreateInfoKHR, p_video_profile) == 24);
    assert!(::core::mem::offset_of!(VkVideoSessionCreateInfoKHR, picture_format) == 32);
    assert!(::core::mem::offset_of!(VkVideoSessionCreateInfoKHR, max_coded_extent) == 36);
    assert!(::core::mem::offset_of!(VkVideoSessionCreateInfoKHR, reference_picture_format) == 44);
    assert!(::core::mem::offset_of!(VkVideoSessionCreateInfoKHR, max_dpb_slots) == 48);
    assert!(::core::mem::offset_of!(VkVideoSessionCreateInfoKHR, max_active_reference_pictures) == 52);
    assert!(::core::mem::offset_of!(VkVideoSessionCreateInfoKHR, p_std_header_version) == 56);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoSessionParametersCreateInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub video_session_parameters_template: VkVideoSessionParametersKHR,
    pub video_session: VkVideoSessionKHR,
}
impl Default for VkVideoSessionParametersCreateInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_SESSION_PARAMETERS_CREATE_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoSessionParametersCreateInfoKHR>() == 40);
    assert!(::core::mem::align_of::<VkVideoSessionParametersCreateInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoSessionParametersCreateInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoSessionParametersCreateInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoSessionParametersCreateInfoKHR, flags) == 16);
    assert!(
        ::core::mem::offset_of!(VkVideoSessionParametersCreateInfoKHR, video_session_parameters_template)
            == 24
    );
    assert!(::core::mem::offset_of!(VkVideoSessionParametersCreateInfoKHR, video_session) == 32);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoSessionParametersUpdateInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub update_sequence_count: u32,
}
impl Default for VkVideoSessionParametersUpdateInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_SESSION_PARAMETERS_UPDATE_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoSessionParametersUpdateInfoKHR>() == 24);
    assert!(::core::mem::align_of::<VkVideoSessionParametersUpdateInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoSessionParametersUpdateInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoSessionParametersUpdateInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoSessionParametersUpdateInfoKHR, update_sequence_count) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoBeginCodingInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub video_session: VkVideoSessionKHR,
    pub video_session_parameters: VkVideoSessionParametersKHR,
    pub reference_slot_count: u32,
    pub p_reference_slots: *const VkVideoReferenceSlotInfoKHR,
}
impl Default for VkVideoBeginCodingInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_BEGIN_CODING_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoBeginCodingInfoKHR>() == 56);
    assert!(::core::mem::align_of::<VkVideoBeginCodingInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoBeginCodingInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoBeginCodingInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoBeginCodingInfoKHR, flags) == 16);
    assert!(::core::mem::offset_of!(VkVideoBeginCodingInfoKHR, video_session) == 24);
    assert!(::core::mem::offset_of!(VkVideoBeginCodingInfoKHR, video_session_parameters) == 32);
    assert!(::core::mem::offset_of!(VkVideoBeginCodingInfoKHR, reference_slot_count) == 40);
    assert!(::core::mem::offset_of!(VkVideoBeginCodingInfoKHR, p_reference_slots) == 48);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoEndCodingInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub flags: VkFlags,
}
impl Default for VkVideoEndCodingInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_END_CODING_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoEndCodingInfoKHR>() == 24);
    assert!(::core::mem::align_of::<VkVideoEndCodingInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoEndCodingInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoEndCodingInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoEndCodingInfoKHR, flags) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoCodingControlInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub flags: VkFlags,
}
impl Default for VkVideoCodingControlInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_CODING_CONTROL_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoCodingControlInfoKHR>() == 24);
    assert!(::core::mem::align_of::<VkVideoCodingControlInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoCodingControlInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoCodingControlInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoCodingControlInfoKHR, flags) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoDecodeInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub src_buffer: VkBuffer,
    pub src_buffer_offset: VkDeviceSize,
    pub src_buffer_range: VkDeviceSize,
    pub dst_picture_resource: VkVideoPictureResourceInfoKHR,
    pub p_setup_reference_slot: *const VkVideoReferenceSlotInfoKHR,
    pub reference_slot_count: u32,
    pub p_reference_slots: *const VkVideoReferenceSlotInfoKHR,
}
impl Default for VkVideoDecodeInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_DECODE_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoDecodeInfoKHR>() == 120);
    assert!(::core::mem::align_of::<VkVideoDecodeInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoDecodeInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoDecodeInfoKHR, flags) == 16);
    assert!(::core::mem::offset_of!(VkVideoDecodeInfoKHR, src_buffer) == 24);
    assert!(::core::mem::offset_of!(VkVideoDecodeInfoKHR, src_buffer_offset) == 32);
    assert!(::core::mem::offset_of!(VkVideoDecodeInfoKHR, src_buffer_range) == 40);
    assert!(::core::mem::offset_of!(VkVideoDecodeInfoKHR, dst_picture_resource) == 48);
    assert!(::core::mem::offset_of!(VkVideoDecodeInfoKHR, p_setup_reference_slot) == 96);
    assert!(::core::mem::offset_of!(VkVideoDecodeInfoKHR, reference_slot_count) == 104);
    assert!(::core::mem::offset_of!(VkVideoDecodeInfoKHR, p_reference_slots) == 112);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPhysicalDeviceVideoMaintenance1FeaturesKHR {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub video_maintenance1: VkBool32,
}
impl Default for VkPhysicalDeviceVideoMaintenance1FeaturesKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VIDEO_MAINTENANCE_1_FEATURES_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkPhysicalDeviceVideoMaintenance1FeaturesKHR>() == 24);
    assert!(::core::mem::align_of::<VkPhysicalDeviceVideoMaintenance1FeaturesKHR>() == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVideoMaintenance1FeaturesKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVideoMaintenance1FeaturesKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVideoMaintenance1FeaturesKHR, video_maintenance1) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkVideoInlineQueryInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub query_pool: VkQueryPool,
    pub first_query: u32,
    pub query_count: u32,
}
impl Default for VkVideoInlineQueryInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_VIDEO_INLINE_QUERY_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkVideoInlineQueryInfoKHR>() == 32);
    assert!(::core::mem::align_of::<VkVideoInlineQueryInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkVideoInlineQueryInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkVideoInlineQueryInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkVideoInlineQueryInfoKHR, query_pool) == 16);
    assert!(::core::mem::offset_of!(VkVideoInlineQueryInfoKHR, first_query) == 24);
    assert!(::core::mem::offset_of!(VkVideoInlineQueryInfoKHR, query_count) == 28);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPhysicalDeviceVideoMaintenance2FeaturesKHR {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub video_maintenance2: VkBool32,
}
impl Default for VkPhysicalDeviceVideoMaintenance2FeaturesKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VIDEO_MAINTENANCE_2_FEATURES_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkPhysicalDeviceVideoMaintenance2FeaturesKHR>() == 24);
    assert!(::core::mem::align_of::<VkPhysicalDeviceVideoMaintenance2FeaturesKHR>() == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVideoMaintenance2FeaturesKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVideoMaintenance2FeaturesKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVideoMaintenance2FeaturesKHR, video_maintenance2) == 16);
};
