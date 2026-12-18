//! Core Vulkan 1.3, synchronization2, compute, DMA-BUF, and DRM structs.
//!
//! Every struct layout (`size_of`, `align_of`, and every field `offset_of`) is
//! verified at compile time against Khronos Vulkan 1.4.370 LP64 C ABI.

#![allow(non_camel_case_types, non_snake_case, dead_code)]

use ::core::ffi::{c_char, c_int, c_void};

use super::*;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkOffset2D {
    pub x: i32,
    pub y: i32,
}
impl Default for VkOffset2D {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkOffset2D>() == 8);
    assert!(::core::mem::align_of::<VkOffset2D>() == 4);
    assert!(::core::mem::offset_of!(VkOffset2D, x) == 0);
    assert!(::core::mem::offset_of!(VkOffset2D, y) == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkOffset3D {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}
impl Default for VkOffset3D {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkOffset3D>() == 12);
    assert!(::core::mem::align_of::<VkOffset3D>() == 4);
    assert!(::core::mem::offset_of!(VkOffset3D, x) == 0);
    assert!(::core::mem::offset_of!(VkOffset3D, y) == 4);
    assert!(::core::mem::offset_of!(VkOffset3D, z) == 8);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkExtent2D {
    pub width: u32,
    pub height: u32,
}
impl Default for VkExtent2D {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkExtent2D>() == 8);
    assert!(::core::mem::align_of::<VkExtent2D>() == 4);
    assert!(::core::mem::offset_of!(VkExtent2D, width) == 0);
    assert!(::core::mem::offset_of!(VkExtent2D, height) == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkExtent3D {
    pub width: u32,
    pub height: u32,
    pub depth: u32,
}
impl Default for VkExtent3D {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkExtent3D>() == 12);
    assert!(::core::mem::align_of::<VkExtent3D>() == 4);
    assert!(::core::mem::offset_of!(VkExtent3D, width) == 0);
    assert!(::core::mem::offset_of!(VkExtent3D, height) == 4);
    assert!(::core::mem::offset_of!(VkExtent3D, depth) == 8);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkRect2D {
    pub offset: VkOffset2D,
    pub extent: VkExtent2D,
}
impl Default for VkRect2D {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkRect2D>() == 16);
    assert!(::core::mem::align_of::<VkRect2D>() == 4);
    assert!(::core::mem::offset_of!(VkRect2D, offset) == 0);
    assert!(::core::mem::offset_of!(VkRect2D, extent) == 8);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkComponentMapping {
    pub r: VkComponentSwizzle,
    pub g: VkComponentSwizzle,
    pub b: VkComponentSwizzle,
    pub a: VkComponentSwizzle,
}
impl Default for VkComponentMapping {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkComponentMapping>() == 16);
    assert!(::core::mem::align_of::<VkComponentMapping>() == 4);
    assert!(::core::mem::offset_of!(VkComponentMapping, r) == 0);
    assert!(::core::mem::offset_of!(VkComponentMapping, g) == 4);
    assert!(::core::mem::offset_of!(VkComponentMapping, b) == 8);
    assert!(::core::mem::offset_of!(VkComponentMapping, a) == 12);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkImageSubresource {
    pub aspect_mask: VkFlags,
    pub mip_level: u32,
    pub array_layer: u32,
}
impl Default for VkImageSubresource {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkImageSubresource>() == 12);
    assert!(::core::mem::align_of::<VkImageSubresource>() == 4);
    assert!(::core::mem::offset_of!(VkImageSubresource, aspect_mask) == 0);
    assert!(::core::mem::offset_of!(VkImageSubresource, mip_level) == 4);
    assert!(::core::mem::offset_of!(VkImageSubresource, array_layer) == 8);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkImageSubresourceLayers {
    pub aspect_mask: VkFlags,
    pub mip_level: u32,
    pub base_array_layer: u32,
    pub layer_count: u32,
}
impl Default for VkImageSubresourceLayers {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkImageSubresourceLayers>() == 16);
    assert!(::core::mem::align_of::<VkImageSubresourceLayers>() == 4);
    assert!(::core::mem::offset_of!(VkImageSubresourceLayers, aspect_mask) == 0);
    assert!(::core::mem::offset_of!(VkImageSubresourceLayers, mip_level) == 4);
    assert!(::core::mem::offset_of!(VkImageSubresourceLayers, base_array_layer) == 8);
    assert!(::core::mem::offset_of!(VkImageSubresourceLayers, layer_count) == 12);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkImageSubresourceRange {
    pub aspect_mask: VkFlags,
    pub base_mip_level: u32,
    pub level_count: u32,
    pub base_array_layer: u32,
    pub layer_count: u32,
}
impl Default for VkImageSubresourceRange {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkImageSubresourceRange>() == 20);
    assert!(::core::mem::align_of::<VkImageSubresourceRange>() == 4);
    assert!(::core::mem::offset_of!(VkImageSubresourceRange, aspect_mask) == 0);
    assert!(::core::mem::offset_of!(VkImageSubresourceRange, base_mip_level) == 4);
    assert!(::core::mem::offset_of!(VkImageSubresourceRange, level_count) == 8);
    assert!(::core::mem::offset_of!(VkImageSubresourceRange, base_array_layer) == 12);
    assert!(::core::mem::offset_of!(VkImageSubresourceRange, layer_count) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkSubresourceLayout {
    pub offset: VkDeviceSize,
    pub size: VkDeviceSize,
    pub row_pitch: VkDeviceSize,
    pub array_pitch: VkDeviceSize,
    pub depth_pitch: VkDeviceSize,
}
impl Default for VkSubresourceLayout {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkSubresourceLayout>() == 40);
    assert!(::core::mem::align_of::<VkSubresourceLayout>() == 8);
    assert!(::core::mem::offset_of!(VkSubresourceLayout, offset) == 0);
    assert!(::core::mem::offset_of!(VkSubresourceLayout, size) == 8);
    assert!(::core::mem::offset_of!(VkSubresourceLayout, row_pitch) == 16);
    assert!(::core::mem::offset_of!(VkSubresourceLayout, array_pitch) == 24);
    assert!(::core::mem::offset_of!(VkSubresourceLayout, depth_pitch) == 32);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkExtensionProperties {
    pub extension_name: [c_char; VK_MAX_EXTENSION_NAME_SIZE],
    pub spec_version: u32,
}
impl Default for VkExtensionProperties {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkExtensionProperties>() == 260);
    assert!(::core::mem::align_of::<VkExtensionProperties>() == 4);
    assert!(::core::mem::offset_of!(VkExtensionProperties, extension_name) == 0);
    assert!(::core::mem::offset_of!(VkExtensionProperties, spec_version) == 256);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkApplicationInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub p_application_name: *const c_char,
    pub application_version: u32,
    pub p_engine_name: *const c_char,
    pub engine_version: u32,
    pub api_version: u32,
}
impl Default for VkApplicationInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_APPLICATION_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkApplicationInfo>() == 48);
    assert!(::core::mem::align_of::<VkApplicationInfo>() == 8);
    assert!(::core::mem::offset_of!(VkApplicationInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkApplicationInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkApplicationInfo, p_application_name) == 16);
    assert!(::core::mem::offset_of!(VkApplicationInfo, application_version) == 24);
    assert!(::core::mem::offset_of!(VkApplicationInfo, p_engine_name) == 32);
    assert!(::core::mem::offset_of!(VkApplicationInfo, engine_version) == 40);
    assert!(::core::mem::offset_of!(VkApplicationInfo, api_version) == 44);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkInstanceCreateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub p_application_info: *const VkApplicationInfo,
    pub enabled_layer_count: u32,
    pub pp_enabled_layer_names: *const *const c_char,
    pub enabled_extension_count: u32,
    pub pp_enabled_extension_names: *const *const c_char,
}
impl Default for VkInstanceCreateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkInstanceCreateInfo>() == 64);
    assert!(::core::mem::align_of::<VkInstanceCreateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkInstanceCreateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkInstanceCreateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkInstanceCreateInfo, flags) == 16);
    assert!(::core::mem::offset_of!(VkInstanceCreateInfo, p_application_info) == 24);
    assert!(::core::mem::offset_of!(VkInstanceCreateInfo, enabled_layer_count) == 32);
    assert!(::core::mem::offset_of!(VkInstanceCreateInfo, pp_enabled_layer_names) == 40);
    assert!(::core::mem::offset_of!(VkInstanceCreateInfo, enabled_extension_count) == 48);
    assert!(::core::mem::offset_of!(VkInstanceCreateInfo, pp_enabled_extension_names) == 56);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPhysicalDeviceLimits {
    pub max_image_dimension_1d: u32,
    pub max_image_dimension_2d: u32,
    pub max_image_dimension_3d: u32,
    pub max_image_dimension_cube: u32,
    pub max_image_array_layers: u32,
    pub max_texel_buffer_elements: u32,
    pub max_uniform_buffer_range: u32,
    pub max_storage_buffer_range: u32,
    pub max_push_constants_size: u32,
    pub max_memory_allocation_count: u32,
    pub max_sampler_allocation_count: u32,
    pub buffer_image_granularity: VkDeviceSize,
    pub sparse_address_space_size: VkDeviceSize,
    pub max_bound_descriptor_sets: u32,
    pub max_per_stage_descriptor_samplers: u32,
    pub max_per_stage_descriptor_uniform_buffers: u32,
    pub max_per_stage_descriptor_storage_buffers: u32,
    pub max_per_stage_descriptor_sampled_images: u32,
    pub max_per_stage_descriptor_storage_images: u32,
    pub max_per_stage_descriptor_input_attachments: u32,
    pub max_per_stage_resources: u32,
    pub max_descriptor_set_samplers: u32,
    pub max_descriptor_set_uniform_buffers: u32,
    pub max_descriptor_set_uniform_buffers_dynamic: u32,
    pub max_descriptor_set_storage_buffers: u32,
    pub max_descriptor_set_storage_buffers_dynamic: u32,
    pub max_descriptor_set_sampled_images: u32,
    pub max_descriptor_set_storage_images: u32,
    pub max_descriptor_set_input_attachments: u32,
    pub max_vertex_input_attributes: u32,
    pub max_vertex_input_bindings: u32,
    pub max_vertex_input_attribute_offset: u32,
    pub max_vertex_input_binding_stride: u32,
    pub max_vertex_output_components: u32,
    pub max_tessellation_generation_level: u32,
    pub max_tessellation_patch_size: u32,
    pub max_tessellation_control_per_vertex_input_components: u32,
    pub max_tessellation_control_per_vertex_output_components: u32,
    pub max_tessellation_control_per_patch_output_components: u32,
    pub max_tessellation_control_total_output_components: u32,
    pub max_tessellation_evaluation_input_components: u32,
    pub max_tessellation_evaluation_output_components: u32,
    pub max_geometry_shader_invocations: u32,
    pub max_geometry_input_components: u32,
    pub max_geometry_output_components: u32,
    pub max_geometry_output_vertices: u32,
    pub max_geometry_total_output_components: u32,
    pub max_fragment_input_components: u32,
    pub max_fragment_output_attachments: u32,
    pub max_fragment_dual_src_attachments: u32,
    pub max_fragment_combined_output_resources: u32,
    pub max_compute_shared_memory_size: u32,
    pub max_compute_work_group_count: [u32; 3],
    pub max_compute_work_group_invocations: u32,
    pub max_compute_work_group_size: [u32; 3],
    pub sub_pixel_precision_bits: u32,
    pub sub_texel_precision_bits: u32,
    pub mipmap_precision_bits: u32,
    pub max_draw_indexed_index_value: u32,
    pub max_draw_indirect_count: u32,
    pub max_sampler_lod_bias: f32,
    pub max_sampler_anisotropy: f32,
    pub max_viewports: u32,
    pub max_viewport_dimensions: [u32; 2],
    pub viewport_bounds_range: [f32; 2],
    pub viewport_sub_pixel_bits: u32,
    pub min_memory_map_alignment: usize,
    pub min_texel_buffer_offset_alignment: VkDeviceSize,
    pub min_uniform_buffer_offset_alignment: VkDeviceSize,
    pub min_storage_buffer_offset_alignment: VkDeviceSize,
    pub min_texel_offset: i32,
    pub max_texel_offset: u32,
    pub min_texel_gather_offset: i32,
    pub max_texel_gather_offset: u32,
    pub min_interpolation_offset: f32,
    pub max_interpolation_offset: f32,
    pub sub_pixel_interpolation_offset_bits: u32,
    pub max_framebuffer_width: u32,
    pub max_framebuffer_height: u32,
    pub max_framebuffer_layers: u32,
    pub framebuffer_color_sample_counts: VkFlags,
    pub framebuffer_depth_sample_counts: VkFlags,
    pub framebuffer_stencil_sample_counts: VkFlags,
    pub framebuffer_no_attachments_sample_counts: VkFlags,
    pub max_color_attachments: u32,
    pub sampled_image_color_sample_counts: VkFlags,
    pub sampled_image_integer_sample_counts: VkFlags,
    pub sampled_image_depth_sample_counts: VkFlags,
    pub sampled_image_stencil_sample_counts: VkFlags,
    pub storage_image_sample_counts: VkFlags,
    pub max_sample_mask_words: u32,
    pub timestamp_compute_and_graphics: VkBool32,
    pub timestamp_period: f32,
    pub max_clip_distances: u32,
    pub max_cull_distances: u32,
    pub max_combined_clip_and_cull_distances: u32,
    pub discrete_queue_priorities: u32,
    pub point_size_range: [f32; 2],
    pub line_width_range: [f32; 2],
    pub point_size_granularity: f32,
    pub line_width_granularity: f32,
    pub strict_lines: VkBool32,
    pub standard_sample_locations: VkBool32,
    pub optimal_buffer_copy_offset_alignment: VkDeviceSize,
    pub optimal_buffer_copy_row_pitch_alignment: VkDeviceSize,
    pub non_coherent_atom_size: VkDeviceSize,
}
impl Default for VkPhysicalDeviceLimits {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkPhysicalDeviceLimits>() == 504);
    assert!(::core::mem::align_of::<VkPhysicalDeviceLimits>() == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_image_dimension_1d) == 0);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_image_dimension_2d) == 4);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_image_dimension_3d) == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_image_dimension_cube) == 12);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_image_array_layers) == 16);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_texel_buffer_elements) == 20);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_uniform_buffer_range) == 24);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_storage_buffer_range) == 28);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_push_constants_size) == 32);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_memory_allocation_count) == 36);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_sampler_allocation_count) == 40);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, buffer_image_granularity) == 48);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, sparse_address_space_size) == 56);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_bound_descriptor_sets) == 64);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_per_stage_descriptor_samplers) == 68);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_per_stage_descriptor_uniform_buffers) == 72);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_per_stage_descriptor_storage_buffers) == 76);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_per_stage_descriptor_sampled_images) == 80);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_per_stage_descriptor_storage_images) == 84);
    assert!(
        ::core::mem::offset_of!(VkPhysicalDeviceLimits, max_per_stage_descriptor_input_attachments) == 88
    );
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_per_stage_resources) == 92);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_descriptor_set_samplers) == 96);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_descriptor_set_uniform_buffers) == 100);
    assert!(
        ::core::mem::offset_of!(VkPhysicalDeviceLimits, max_descriptor_set_uniform_buffers_dynamic) == 104
    );
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_descriptor_set_storage_buffers) == 108);
    assert!(
        ::core::mem::offset_of!(VkPhysicalDeviceLimits, max_descriptor_set_storage_buffers_dynamic) == 112
    );
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_descriptor_set_sampled_images) == 116);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_descriptor_set_storage_images) == 120);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_descriptor_set_input_attachments) == 124);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_vertex_input_attributes) == 128);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_vertex_input_bindings) == 132);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_vertex_input_attribute_offset) == 136);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_vertex_input_binding_stride) == 140);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_vertex_output_components) == 144);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_tessellation_generation_level) == 148);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_tessellation_patch_size) == 152);
    assert!(
        ::core::mem::offset_of!(VkPhysicalDeviceLimits, max_tessellation_control_per_vertex_input_components)
            == 156
    );
    assert!(
        ::core::mem::offset_of!(
            VkPhysicalDeviceLimits,
            max_tessellation_control_per_vertex_output_components
        ) == 160
    );
    assert!(
        ::core::mem::offset_of!(VkPhysicalDeviceLimits, max_tessellation_control_per_patch_output_components)
            == 164
    );
    assert!(
        ::core::mem::offset_of!(VkPhysicalDeviceLimits, max_tessellation_control_total_output_components)
            == 168
    );
    assert!(
        ::core::mem::offset_of!(VkPhysicalDeviceLimits, max_tessellation_evaluation_input_components) == 172
    );
    assert!(
        ::core::mem::offset_of!(VkPhysicalDeviceLimits, max_tessellation_evaluation_output_components) == 176
    );
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_geometry_shader_invocations) == 180);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_geometry_input_components) == 184);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_geometry_output_components) == 188);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_geometry_output_vertices) == 192);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_geometry_total_output_components) == 196);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_fragment_input_components) == 200);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_fragment_output_attachments) == 204);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_fragment_dual_src_attachments) == 208);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_fragment_combined_output_resources) == 212);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_compute_shared_memory_size) == 216);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_compute_work_group_count) == 220);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_compute_work_group_invocations) == 232);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_compute_work_group_size) == 236);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, sub_pixel_precision_bits) == 248);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, sub_texel_precision_bits) == 252);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, mipmap_precision_bits) == 256);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_draw_indexed_index_value) == 260);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_draw_indirect_count) == 264);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_sampler_lod_bias) == 268);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_sampler_anisotropy) == 272);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_viewports) == 276);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_viewport_dimensions) == 280);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, viewport_bounds_range) == 288);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, viewport_sub_pixel_bits) == 296);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, min_memory_map_alignment) == 304);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, min_texel_buffer_offset_alignment) == 312);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, min_uniform_buffer_offset_alignment) == 320);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, min_storage_buffer_offset_alignment) == 328);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, min_texel_offset) == 336);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_texel_offset) == 340);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, min_texel_gather_offset) == 344);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_texel_gather_offset) == 348);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, min_interpolation_offset) == 352);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_interpolation_offset) == 356);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, sub_pixel_interpolation_offset_bits) == 360);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_framebuffer_width) == 364);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_framebuffer_height) == 368);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_framebuffer_layers) == 372);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, framebuffer_color_sample_counts) == 376);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, framebuffer_depth_sample_counts) == 380);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, framebuffer_stencil_sample_counts) == 384);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, framebuffer_no_attachments_sample_counts) == 388);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_color_attachments) == 392);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, sampled_image_color_sample_counts) == 396);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, sampled_image_integer_sample_counts) == 400);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, sampled_image_depth_sample_counts) == 404);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, sampled_image_stencil_sample_counts) == 408);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, storage_image_sample_counts) == 412);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_sample_mask_words) == 416);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, timestamp_compute_and_graphics) == 420);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, timestamp_period) == 424);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_clip_distances) == 428);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_cull_distances) == 432);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, max_combined_clip_and_cull_distances) == 436);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, discrete_queue_priorities) == 440);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, point_size_range) == 444);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, line_width_range) == 452);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, point_size_granularity) == 460);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, line_width_granularity) == 464);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, strict_lines) == 468);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, standard_sample_locations) == 472);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, optimal_buffer_copy_offset_alignment) == 480);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, optimal_buffer_copy_row_pitch_alignment) == 488);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceLimits, non_coherent_atom_size) == 496);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPhysicalDeviceSparseProperties {
    pub residency_standard_2d_block_shape: VkBool32,
    pub residency_standard_2d_multisample_block_shape: VkBool32,
    pub residency_standard_3d_block_shape: VkBool32,
    pub residency_aligned_mip_size: VkBool32,
    pub residency_non_resident_strict: VkBool32,
}
impl Default for VkPhysicalDeviceSparseProperties {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkPhysicalDeviceSparseProperties>() == 20);
    assert!(::core::mem::align_of::<VkPhysicalDeviceSparseProperties>() == 4);
    assert!(
        ::core::mem::offset_of!(VkPhysicalDeviceSparseProperties, residency_standard_2d_block_shape) == 0
    );
    assert!(
        ::core::mem::offset_of!(
            VkPhysicalDeviceSparseProperties,
            residency_standard_2d_multisample_block_shape
        ) == 4
    );
    assert!(
        ::core::mem::offset_of!(VkPhysicalDeviceSparseProperties, residency_standard_3d_block_shape) == 8
    );
    assert!(::core::mem::offset_of!(VkPhysicalDeviceSparseProperties, residency_aligned_mip_size) == 12);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceSparseProperties, residency_non_resident_strict) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPhysicalDeviceProperties {
    pub api_version: u32,
    pub driver_version: u32,
    pub vendor_id: u32,
    pub device_id: u32,
    pub device_type: VkPhysicalDeviceType,
    pub device_name: [c_char; VK_MAX_PHYSICAL_DEVICE_NAME_SIZE],
    pub pipeline_cache_uuid: [u8; VK_UUID_SIZE],
    pub limits: VkPhysicalDeviceLimits,
    pub sparse_properties: VkPhysicalDeviceSparseProperties,
}
impl Default for VkPhysicalDeviceProperties {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkPhysicalDeviceProperties>() == 824);
    assert!(::core::mem::align_of::<VkPhysicalDeviceProperties>() == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceProperties, api_version) == 0);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceProperties, driver_version) == 4);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceProperties, vendor_id) == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceProperties, device_id) == 12);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceProperties, device_type) == 16);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceProperties, device_name) == 20);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceProperties, pipeline_cache_uuid) == 276);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceProperties, limits) == 296);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceProperties, sparse_properties) == 800);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPhysicalDeviceProperties2 {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub properties: VkPhysicalDeviceProperties,
}
impl Default for VkPhysicalDeviceProperties2 {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkPhysicalDeviceProperties2>() == 840);
    assert!(::core::mem::align_of::<VkPhysicalDeviceProperties2>() == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceProperties2, s_type) == 0);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceProperties2, p_next) == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceProperties2, properties) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPhysicalDeviceFeatures {
    pub robust_buffer_access: VkBool32,
    pub full_draw_index_uint32: VkBool32,
    pub image_cube_array: VkBool32,
    pub independent_blend: VkBool32,
    pub geometry_shader: VkBool32,
    pub tessellation_shader: VkBool32,
    pub sample_rate_shading: VkBool32,
    pub dual_src_blend: VkBool32,
    pub logic_op: VkBool32,
    pub multi_draw_indirect: VkBool32,
    pub draw_indirect_first_instance: VkBool32,
    pub depth_clamp: VkBool32,
    pub depth_bias_clamp: VkBool32,
    pub fill_mode_non_solid: VkBool32,
    pub depth_bounds: VkBool32,
    pub wide_lines: VkBool32,
    pub large_points: VkBool32,
    pub alpha_to_one: VkBool32,
    pub multi_viewport: VkBool32,
    pub sampler_anisotropy: VkBool32,
    pub texture_compression_etc2: VkBool32,
    pub texture_compression_astc_ldr: VkBool32,
    pub texture_compression_bc: VkBool32,
    pub occlusion_query_precise: VkBool32,
    pub pipeline_statistics_query: VkBool32,
    pub vertex_pipeline_stores_and_atomics: VkBool32,
    pub fragment_stores_and_atomics: VkBool32,
    pub shader_tessellation_and_geometry_point_size: VkBool32,
    pub shader_image_gather_extended: VkBool32,
    pub shader_storage_image_extended_formats: VkBool32,
    pub shader_storage_image_multisample: VkBool32,
    pub shader_storage_image_read_without_format: VkBool32,
    pub shader_storage_image_write_without_format: VkBool32,
    pub shader_uniform_buffer_array_dynamic_indexing: VkBool32,
    pub shader_sampled_image_array_dynamic_indexing: VkBool32,
    pub shader_storage_buffer_array_dynamic_indexing: VkBool32,
    pub shader_storage_image_array_dynamic_indexing: VkBool32,
    pub shader_clip_distance: VkBool32,
    pub shader_cull_distance: VkBool32,
    pub shader_float64: VkBool32,
    pub shader_int64: VkBool32,
    pub shader_int16: VkBool32,
    pub shader_resource_residency: VkBool32,
    pub shader_resource_min_lod: VkBool32,
    pub sparse_binding: VkBool32,
    pub sparse_residency_buffer: VkBool32,
    pub sparse_residency_image_2d: VkBool32,
    pub sparse_residency_image_3d: VkBool32,
    pub sparse_residency2_samples: VkBool32,
    pub sparse_residency4_samples: VkBool32,
    pub sparse_residency8_samples: VkBool32,
    pub sparse_residency16_samples: VkBool32,
    pub sparse_residency_aliased: VkBool32,
    pub variable_multisample_rate: VkBool32,
    pub inherited_queries: VkBool32,
}
impl Default for VkPhysicalDeviceFeatures {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkPhysicalDeviceFeatures>() == 220);
    assert!(::core::mem::align_of::<VkPhysicalDeviceFeatures>() == 4);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, robust_buffer_access) == 0);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, full_draw_index_uint32) == 4);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, image_cube_array) == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, independent_blend) == 12);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, geometry_shader) == 16);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, tessellation_shader) == 20);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, sample_rate_shading) == 24);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, dual_src_blend) == 28);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, logic_op) == 32);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, multi_draw_indirect) == 36);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, draw_indirect_first_instance) == 40);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, depth_clamp) == 44);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, depth_bias_clamp) == 48);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, fill_mode_non_solid) == 52);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, depth_bounds) == 56);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, wide_lines) == 60);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, large_points) == 64);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, alpha_to_one) == 68);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, multi_viewport) == 72);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, sampler_anisotropy) == 76);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, texture_compression_etc2) == 80);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, texture_compression_astc_ldr) == 84);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, texture_compression_bc) == 88);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, occlusion_query_precise) == 92);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, pipeline_statistics_query) == 96);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, vertex_pipeline_stores_and_atomics) == 100);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, fragment_stores_and_atomics) == 104);
    assert!(
        ::core::mem::offset_of!(VkPhysicalDeviceFeatures, shader_tessellation_and_geometry_point_size) == 108
    );
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, shader_image_gather_extended) == 112);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, shader_storage_image_extended_formats) == 116);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, shader_storage_image_multisample) == 120);
    assert!(
        ::core::mem::offset_of!(VkPhysicalDeviceFeatures, shader_storage_image_read_without_format) == 124
    );
    assert!(
        ::core::mem::offset_of!(VkPhysicalDeviceFeatures, shader_storage_image_write_without_format) == 128
    );
    assert!(
        ::core::mem::offset_of!(VkPhysicalDeviceFeatures, shader_uniform_buffer_array_dynamic_indexing)
            == 132
    );
    assert!(
        ::core::mem::offset_of!(VkPhysicalDeviceFeatures, shader_sampled_image_array_dynamic_indexing) == 136
    );
    assert!(
        ::core::mem::offset_of!(VkPhysicalDeviceFeatures, shader_storage_buffer_array_dynamic_indexing)
            == 140
    );
    assert!(
        ::core::mem::offset_of!(VkPhysicalDeviceFeatures, shader_storage_image_array_dynamic_indexing) == 144
    );
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, shader_clip_distance) == 148);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, shader_cull_distance) == 152);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, shader_float64) == 156);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, shader_int64) == 160);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, shader_int16) == 164);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, shader_resource_residency) == 168);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, shader_resource_min_lod) == 172);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, sparse_binding) == 176);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, sparse_residency_buffer) == 180);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, sparse_residency_image_2d) == 184);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, sparse_residency_image_3d) == 188);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, sparse_residency2_samples) == 192);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, sparse_residency4_samples) == 196);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, sparse_residency8_samples) == 200);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, sparse_residency16_samples) == 204);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, sparse_residency_aliased) == 208);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, variable_multisample_rate) == 212);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures, inherited_queries) == 216);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPhysicalDeviceFeatures2 {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub features: VkPhysicalDeviceFeatures,
}
impl Default for VkPhysicalDeviceFeatures2 {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkPhysicalDeviceFeatures2>() == 240);
    assert!(::core::mem::align_of::<VkPhysicalDeviceFeatures2>() == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures2, s_type) == 0);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures2, p_next) == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceFeatures2, features) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPhysicalDeviceVulkan13Features {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub robust_image_access: VkBool32,
    pub inline_uniform_block: VkBool32,
    pub descriptor_binding_inline_uniform_block_update_after_bind: VkBool32,
    pub pipeline_creation_cache_control: VkBool32,
    pub private_data: VkBool32,
    pub shader_demote_to_helper_invocation: VkBool32,
    pub shader_terminate_invocation: VkBool32,
    pub subgroup_size_control: VkBool32,
    pub compute_full_subgroups: VkBool32,
    pub synchronization2: VkBool32,
    pub texture_compression_astc_hdr: VkBool32,
    pub shader_zero_initialize_workgroup_memory: VkBool32,
    pub dynamic_rendering: VkBool32,
    pub shader_integer_dot_product: VkBool32,
    pub maintenance4: VkBool32,
}
impl Default for VkPhysicalDeviceVulkan13Features {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkPhysicalDeviceVulkan13Features>() == 80);
    assert!(::core::mem::align_of::<VkPhysicalDeviceVulkan13Features>() == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVulkan13Features, s_type) == 0);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVulkan13Features, p_next) == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVulkan13Features, robust_image_access) == 16);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVulkan13Features, inline_uniform_block) == 20);
    assert!(
        ::core::mem::offset_of!(
            VkPhysicalDeviceVulkan13Features,
            descriptor_binding_inline_uniform_block_update_after_bind
        ) == 24
    );
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVulkan13Features, pipeline_creation_cache_control) == 28);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVulkan13Features, private_data) == 32);
    assert!(
        ::core::mem::offset_of!(VkPhysicalDeviceVulkan13Features, shader_demote_to_helper_invocation) == 36
    );
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVulkan13Features, shader_terminate_invocation) == 40);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVulkan13Features, subgroup_size_control) == 44);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVulkan13Features, compute_full_subgroups) == 48);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVulkan13Features, synchronization2) == 52);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVulkan13Features, texture_compression_astc_hdr) == 56);
    assert!(
        ::core::mem::offset_of!(VkPhysicalDeviceVulkan13Features, shader_zero_initialize_workgroup_memory)
            == 60
    );
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVulkan13Features, dynamic_rendering) == 64);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVulkan13Features, shader_integer_dot_product) == 68);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceVulkan13Features, maintenance4) == 72);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPhysicalDeviceSynchronization2Features {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub synchronization2: VkBool32,
}
impl Default for VkPhysicalDeviceSynchronization2Features {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SYNCHRONIZATION_2_FEATURES;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkPhysicalDeviceSynchronization2Features>() == 24);
    assert!(::core::mem::align_of::<VkPhysicalDeviceSynchronization2Features>() == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceSynchronization2Features, s_type) == 0);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceSynchronization2Features, p_next) == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceSynchronization2Features, synchronization2) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkConformanceVersion {
    pub major: u8,
    pub minor: u8,
    pub subminor: u8,
    pub patch: u8,
}
impl Default for VkConformanceVersion {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkConformanceVersion>() == 4);
    assert!(::core::mem::align_of::<VkConformanceVersion>() == 1);
    assert!(::core::mem::offset_of!(VkConformanceVersion, major) == 0);
    assert!(::core::mem::offset_of!(VkConformanceVersion, minor) == 1);
    assert!(::core::mem::offset_of!(VkConformanceVersion, subminor) == 2);
    assert!(::core::mem::offset_of!(VkConformanceVersion, patch) == 3);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPhysicalDeviceDriverProperties {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub driver_id: i32,
    pub driver_name: [c_char; VK_MAX_DRIVER_NAME_SIZE],
    pub driver_info: [c_char; VK_MAX_DRIVER_INFO_SIZE],
    pub conformance_version: VkConformanceVersion,
}
impl Default for VkPhysicalDeviceDriverProperties {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkPhysicalDeviceDriverProperties>() == 536);
    assert!(::core::mem::align_of::<VkPhysicalDeviceDriverProperties>() == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceDriverProperties, s_type) == 0);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceDriverProperties, p_next) == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceDriverProperties, driver_id) == 16);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceDriverProperties, driver_name) == 20);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceDriverProperties, driver_info) == 276);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceDriverProperties, conformance_version) == 532);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPhysicalDeviceDrmPropertiesEXT {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub has_primary: VkBool32,
    pub has_render: VkBool32,
    pub primary_major: i64,
    pub primary_minor: i64,
    pub render_major: i64,
    pub render_minor: i64,
}
impl Default for VkPhysicalDeviceDrmPropertiesEXT {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRM_PROPERTIES_EXT;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkPhysicalDeviceDrmPropertiesEXT>() == 56);
    assert!(::core::mem::align_of::<VkPhysicalDeviceDrmPropertiesEXT>() == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceDrmPropertiesEXT, s_type) == 0);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceDrmPropertiesEXT, p_next) == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceDrmPropertiesEXT, has_primary) == 16);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceDrmPropertiesEXT, has_render) == 20);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceDrmPropertiesEXT, primary_major) == 24);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceDrmPropertiesEXT, primary_minor) == 32);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceDrmPropertiesEXT, render_major) == 40);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceDrmPropertiesEXT, render_minor) == 48);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkQueueFamilyProperties {
    pub queue_flags: VkFlags,
    pub queue_count: u32,
    pub timestamp_valid_bits: u32,
    pub min_image_transfer_granularity: VkExtent3D,
}
impl Default for VkQueueFamilyProperties {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkQueueFamilyProperties>() == 24);
    assert!(::core::mem::align_of::<VkQueueFamilyProperties>() == 4);
    assert!(::core::mem::offset_of!(VkQueueFamilyProperties, queue_flags) == 0);
    assert!(::core::mem::offset_of!(VkQueueFamilyProperties, queue_count) == 4);
    assert!(::core::mem::offset_of!(VkQueueFamilyProperties, timestamp_valid_bits) == 8);
    assert!(::core::mem::offset_of!(VkQueueFamilyProperties, min_image_transfer_granularity) == 12);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkQueueFamilyProperties2 {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub queue_family_properties: VkQueueFamilyProperties,
}
impl Default for VkQueueFamilyProperties2 {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_QUEUE_FAMILY_PROPERTIES_2;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkQueueFamilyProperties2>() == 40);
    assert!(::core::mem::align_of::<VkQueueFamilyProperties2>() == 8);
    assert!(::core::mem::offset_of!(VkQueueFamilyProperties2, s_type) == 0);
    assert!(::core::mem::offset_of!(VkQueueFamilyProperties2, p_next) == 8);
    assert!(::core::mem::offset_of!(VkQueueFamilyProperties2, queue_family_properties) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkQueueFamilyQueryResultStatusPropertiesKHR {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub query_result_status_support: VkBool32,
}
impl Default for VkQueueFamilyQueryResultStatusPropertiesKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_QUEUE_FAMILY_QUERY_RESULT_STATUS_PROPERTIES_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkQueueFamilyQueryResultStatusPropertiesKHR>() == 24);
    assert!(::core::mem::align_of::<VkQueueFamilyQueryResultStatusPropertiesKHR>() == 8);
    assert!(::core::mem::offset_of!(VkQueueFamilyQueryResultStatusPropertiesKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkQueueFamilyQueryResultStatusPropertiesKHR, p_next) == 8);
    assert!(
        ::core::mem::offset_of!(VkQueueFamilyQueryResultStatusPropertiesKHR, query_result_status_support)
            == 16
    );
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkMemoryType {
    pub property_flags: VkFlags,
    pub heap_index: u32,
}
impl Default for VkMemoryType {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkMemoryType>() == 8);
    assert!(::core::mem::align_of::<VkMemoryType>() == 4);
    assert!(::core::mem::offset_of!(VkMemoryType, property_flags) == 0);
    assert!(::core::mem::offset_of!(VkMemoryType, heap_index) == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkMemoryHeap {
    pub size: VkDeviceSize,
    pub flags: VkFlags,
}
impl Default for VkMemoryHeap {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkMemoryHeap>() == 16);
    assert!(::core::mem::align_of::<VkMemoryHeap>() == 8);
    assert!(::core::mem::offset_of!(VkMemoryHeap, size) == 0);
    assert!(::core::mem::offset_of!(VkMemoryHeap, flags) == 8);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPhysicalDeviceMemoryProperties {
    pub memory_type_count: u32,
    pub memory_types: [VkMemoryType; VK_MAX_MEMORY_TYPES],
    pub memory_heap_count: u32,
    pub memory_heaps: [VkMemoryHeap; VK_MAX_MEMORY_HEAPS],
}
impl Default for VkPhysicalDeviceMemoryProperties {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkPhysicalDeviceMemoryProperties>() == 520);
    assert!(::core::mem::align_of::<VkPhysicalDeviceMemoryProperties>() == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceMemoryProperties, memory_type_count) == 0);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceMemoryProperties, memory_types) == 4);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceMemoryProperties, memory_heap_count) == 260);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceMemoryProperties, memory_heaps) == 264);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPhysicalDeviceMemoryProperties2 {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub memory_properties: VkPhysicalDeviceMemoryProperties,
}
impl Default for VkPhysicalDeviceMemoryProperties2 {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MEMORY_PROPERTIES_2;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkPhysicalDeviceMemoryProperties2>() == 536);
    assert!(::core::mem::align_of::<VkPhysicalDeviceMemoryProperties2>() == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceMemoryProperties2, s_type) == 0);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceMemoryProperties2, p_next) == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceMemoryProperties2, memory_properties) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkFormatProperties {
    pub linear_tiling_features: VkFlags,
    pub optimal_tiling_features: VkFlags,
    pub buffer_features: VkFlags,
}
impl Default for VkFormatProperties {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkFormatProperties>() == 12);
    assert!(::core::mem::align_of::<VkFormatProperties>() == 4);
    assert!(::core::mem::offset_of!(VkFormatProperties, linear_tiling_features) == 0);
    assert!(::core::mem::offset_of!(VkFormatProperties, optimal_tiling_features) == 4);
    assert!(::core::mem::offset_of!(VkFormatProperties, buffer_features) == 8);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkFormatProperties2 {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub format_properties: VkFormatProperties,
}
impl Default for VkFormatProperties2 {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_FORMAT_PROPERTIES_2;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkFormatProperties2>() == 32);
    assert!(::core::mem::align_of::<VkFormatProperties2>() == 8);
    assert!(::core::mem::offset_of!(VkFormatProperties2, s_type) == 0);
    assert!(::core::mem::offset_of!(VkFormatProperties2, p_next) == 8);
    assert!(::core::mem::offset_of!(VkFormatProperties2, format_properties) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkFormatProperties3 {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub linear_tiling_features: VkFlags64,
    pub optimal_tiling_features: VkFlags64,
    pub buffer_features: VkFlags64,
}
impl Default for VkFormatProperties3 {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_FORMAT_PROPERTIES_3;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkFormatProperties3>() == 40);
    assert!(::core::mem::align_of::<VkFormatProperties3>() == 8);
    assert!(::core::mem::offset_of!(VkFormatProperties3, s_type) == 0);
    assert!(::core::mem::offset_of!(VkFormatProperties3, p_next) == 8);
    assert!(::core::mem::offset_of!(VkFormatProperties3, linear_tiling_features) == 16);
    assert!(::core::mem::offset_of!(VkFormatProperties3, optimal_tiling_features) == 24);
    assert!(::core::mem::offset_of!(VkFormatProperties3, buffer_features) == 32);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkDrmFormatModifierPropertiesEXT {
    pub drm_format_modifier: u64,
    pub drm_format_modifier_plane_count: u32,
    pub drm_format_modifier_tiling_features: VkFlags,
}
impl Default for VkDrmFormatModifierPropertiesEXT {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkDrmFormatModifierPropertiesEXT>() == 16);
    assert!(::core::mem::align_of::<VkDrmFormatModifierPropertiesEXT>() == 8);
    assert!(::core::mem::offset_of!(VkDrmFormatModifierPropertiesEXT, drm_format_modifier) == 0);
    assert!(::core::mem::offset_of!(VkDrmFormatModifierPropertiesEXT, drm_format_modifier_plane_count) == 8);
    assert!(
        ::core::mem::offset_of!(VkDrmFormatModifierPropertiesEXT, drm_format_modifier_tiling_features) == 12
    );
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkDrmFormatModifierPropertiesListEXT {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub drm_format_modifier_count: u32,
    pub p_drm_format_modifier_properties: *mut VkDrmFormatModifierPropertiesEXT,
}
impl Default for VkDrmFormatModifierPropertiesListEXT {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_DRM_FORMAT_MODIFIER_PROPERTIES_LIST_EXT;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkDrmFormatModifierPropertiesListEXT>() == 32);
    assert!(::core::mem::align_of::<VkDrmFormatModifierPropertiesListEXT>() == 8);
    assert!(::core::mem::offset_of!(VkDrmFormatModifierPropertiesListEXT, s_type) == 0);
    assert!(::core::mem::offset_of!(VkDrmFormatModifierPropertiesListEXT, p_next) == 8);
    assert!(::core::mem::offset_of!(VkDrmFormatModifierPropertiesListEXT, drm_format_modifier_count) == 16);
    assert!(
        ::core::mem::offset_of!(VkDrmFormatModifierPropertiesListEXT, p_drm_format_modifier_properties) == 24
    );
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkDrmFormatModifierProperties2EXT {
    pub drm_format_modifier: u64,
    pub drm_format_modifier_plane_count: u32,
    pub drm_format_modifier_tiling_features: VkFlags64,
}
impl Default for VkDrmFormatModifierProperties2EXT {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkDrmFormatModifierProperties2EXT>() == 24);
    assert!(::core::mem::align_of::<VkDrmFormatModifierProperties2EXT>() == 8);
    assert!(::core::mem::offset_of!(VkDrmFormatModifierProperties2EXT, drm_format_modifier) == 0);
    assert!(::core::mem::offset_of!(VkDrmFormatModifierProperties2EXT, drm_format_modifier_plane_count) == 8);
    assert!(
        ::core::mem::offset_of!(VkDrmFormatModifierProperties2EXT, drm_format_modifier_tiling_features) == 16
    );
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkDrmFormatModifierPropertiesList2EXT {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub drm_format_modifier_count: u32,
    pub p_drm_format_modifier_properties: *mut VkDrmFormatModifierProperties2EXT,
}
impl Default for VkDrmFormatModifierPropertiesList2EXT {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_DRM_FORMAT_MODIFIER_PROPERTIES_LIST_2_EXT;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkDrmFormatModifierPropertiesList2EXT>() == 32);
    assert!(::core::mem::align_of::<VkDrmFormatModifierPropertiesList2EXT>() == 8);
    assert!(::core::mem::offset_of!(VkDrmFormatModifierPropertiesList2EXT, s_type) == 0);
    assert!(::core::mem::offset_of!(VkDrmFormatModifierPropertiesList2EXT, p_next) == 8);
    assert!(::core::mem::offset_of!(VkDrmFormatModifierPropertiesList2EXT, drm_format_modifier_count) == 16);
    assert!(
        ::core::mem::offset_of!(VkDrmFormatModifierPropertiesList2EXT, p_drm_format_modifier_properties)
            == 24
    );
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPhysicalDeviceImageFormatInfo2 {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub format: VkFormat,
    pub ty: VkImageType,
    pub tiling: VkImageTiling,
    pub usage: VkFlags,
    pub flags: VkFlags,
}
impl Default for VkPhysicalDeviceImageFormatInfo2 {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_IMAGE_FORMAT_INFO_2;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkPhysicalDeviceImageFormatInfo2>() == 40);
    assert!(::core::mem::align_of::<VkPhysicalDeviceImageFormatInfo2>() == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceImageFormatInfo2, s_type) == 0);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceImageFormatInfo2, p_next) == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceImageFormatInfo2, format) == 16);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceImageFormatInfo2, ty) == 20);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceImageFormatInfo2, tiling) == 24);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceImageFormatInfo2, usage) == 28);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceImageFormatInfo2, flags) == 32);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkImageFormatProperties {
    pub max_extent: VkExtent3D,
    pub max_mip_levels: u32,
    pub max_array_layers: u32,
    pub sample_counts: VkFlags,
    pub max_resource_size: VkDeviceSize,
}
impl Default for VkImageFormatProperties {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkImageFormatProperties>() == 32);
    assert!(::core::mem::align_of::<VkImageFormatProperties>() == 8);
    assert!(::core::mem::offset_of!(VkImageFormatProperties, max_extent) == 0);
    assert!(::core::mem::offset_of!(VkImageFormatProperties, max_mip_levels) == 12);
    assert!(::core::mem::offset_of!(VkImageFormatProperties, max_array_layers) == 16);
    assert!(::core::mem::offset_of!(VkImageFormatProperties, sample_counts) == 20);
    assert!(::core::mem::offset_of!(VkImageFormatProperties, max_resource_size) == 24);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkImageFormatProperties2 {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub image_format_properties: VkImageFormatProperties,
}
impl Default for VkImageFormatProperties2 {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_IMAGE_FORMAT_PROPERTIES_2;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkImageFormatProperties2>() == 48);
    assert!(::core::mem::align_of::<VkImageFormatProperties2>() == 8);
    assert!(::core::mem::offset_of!(VkImageFormatProperties2, s_type) == 0);
    assert!(::core::mem::offset_of!(VkImageFormatProperties2, p_next) == 8);
    assert!(::core::mem::offset_of!(VkImageFormatProperties2, image_format_properties) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPhysicalDeviceImageDrmFormatModifierInfoEXT {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub drm_format_modifier: u64,
    pub sharing_mode: VkSharingMode,
    pub queue_family_index_count: u32,
    pub p_queue_family_indices: *const u32,
}
impl Default for VkPhysicalDeviceImageDrmFormatModifierInfoEXT {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_IMAGE_DRM_FORMAT_MODIFIER_INFO_EXT;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkPhysicalDeviceImageDrmFormatModifierInfoEXT>() == 40);
    assert!(::core::mem::align_of::<VkPhysicalDeviceImageDrmFormatModifierInfoEXT>() == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceImageDrmFormatModifierInfoEXT, s_type) == 0);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceImageDrmFormatModifierInfoEXT, p_next) == 8);
    assert!(
        ::core::mem::offset_of!(VkPhysicalDeviceImageDrmFormatModifierInfoEXT, drm_format_modifier) == 16
    );
    assert!(::core::mem::offset_of!(VkPhysicalDeviceImageDrmFormatModifierInfoEXT, sharing_mode) == 24);
    assert!(
        ::core::mem::offset_of!(VkPhysicalDeviceImageDrmFormatModifierInfoEXT, queue_family_index_count)
            == 28
    );
    assert!(
        ::core::mem::offset_of!(VkPhysicalDeviceImageDrmFormatModifierInfoEXT, p_queue_family_indices) == 32
    );
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPhysicalDeviceExternalImageFormatInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub handle_type: u32,
}
impl Default for VkPhysicalDeviceExternalImageFormatInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_EXTERNAL_IMAGE_FORMAT_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkPhysicalDeviceExternalImageFormatInfo>() == 24);
    assert!(::core::mem::align_of::<VkPhysicalDeviceExternalImageFormatInfo>() == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceExternalImageFormatInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceExternalImageFormatInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkPhysicalDeviceExternalImageFormatInfo, handle_type) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkExternalMemoryProperties {
    pub external_memory_features: VkFlags,
    pub export_from_imported_handle_types: VkFlags,
    pub compatible_handle_types: VkFlags,
}
impl Default for VkExternalMemoryProperties {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkExternalMemoryProperties>() == 12);
    assert!(::core::mem::align_of::<VkExternalMemoryProperties>() == 4);
    assert!(::core::mem::offset_of!(VkExternalMemoryProperties, external_memory_features) == 0);
    assert!(::core::mem::offset_of!(VkExternalMemoryProperties, export_from_imported_handle_types) == 4);
    assert!(::core::mem::offset_of!(VkExternalMemoryProperties, compatible_handle_types) == 8);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkExternalImageFormatProperties {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub external_memory_properties: VkExternalMemoryProperties,
}
impl Default for VkExternalImageFormatProperties {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_EXTERNAL_IMAGE_FORMAT_PROPERTIES;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkExternalImageFormatProperties>() == 32);
    assert!(::core::mem::align_of::<VkExternalImageFormatProperties>() == 8);
    assert!(::core::mem::offset_of!(VkExternalImageFormatProperties, s_type) == 0);
    assert!(::core::mem::offset_of!(VkExternalImageFormatProperties, p_next) == 8);
    assert!(::core::mem::offset_of!(VkExternalImageFormatProperties, external_memory_properties) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkDeviceQueueCreateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub queue_family_index: u32,
    pub queue_count: u32,
    pub p_queue_priorities: *const f32,
}
impl Default for VkDeviceQueueCreateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkDeviceQueueCreateInfo>() == 40);
    assert!(::core::mem::align_of::<VkDeviceQueueCreateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkDeviceQueueCreateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkDeviceQueueCreateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkDeviceQueueCreateInfo, flags) == 16);
    assert!(::core::mem::offset_of!(VkDeviceQueueCreateInfo, queue_family_index) == 20);
    assert!(::core::mem::offset_of!(VkDeviceQueueCreateInfo, queue_count) == 24);
    assert!(::core::mem::offset_of!(VkDeviceQueueCreateInfo, p_queue_priorities) == 32);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkDeviceCreateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub queue_create_info_count: u32,
    pub p_queue_create_infos: *const VkDeviceQueueCreateInfo,
    pub enabled_layer_count: u32,
    pub pp_enabled_layer_names: *const *const c_char,
    pub enabled_extension_count: u32,
    pub pp_enabled_extension_names: *const *const c_char,
    pub p_enabled_features: *const VkPhysicalDeviceFeatures,
}
impl Default for VkDeviceCreateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkDeviceCreateInfo>() == 72);
    assert!(::core::mem::align_of::<VkDeviceCreateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkDeviceCreateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkDeviceCreateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkDeviceCreateInfo, flags) == 16);
    assert!(::core::mem::offset_of!(VkDeviceCreateInfo, queue_create_info_count) == 20);
    assert!(::core::mem::offset_of!(VkDeviceCreateInfo, p_queue_create_infos) == 24);
    assert!(::core::mem::offset_of!(VkDeviceCreateInfo, enabled_layer_count) == 32);
    assert!(::core::mem::offset_of!(VkDeviceCreateInfo, pp_enabled_layer_names) == 40);
    assert!(::core::mem::offset_of!(VkDeviceCreateInfo, enabled_extension_count) == 48);
    assert!(::core::mem::offset_of!(VkDeviceCreateInfo, pp_enabled_extension_names) == 56);
    assert!(::core::mem::offset_of!(VkDeviceCreateInfo, p_enabled_features) == 64);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkCommandPoolCreateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub queue_family_index: u32,
}
impl Default for VkCommandPoolCreateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkCommandPoolCreateInfo>() == 24);
    assert!(::core::mem::align_of::<VkCommandPoolCreateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkCommandPoolCreateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkCommandPoolCreateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkCommandPoolCreateInfo, flags) == 16);
    assert!(::core::mem::offset_of!(VkCommandPoolCreateInfo, queue_family_index) == 20);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkCommandBufferAllocateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub command_pool: VkCommandPool,
    pub level: VkCommandBufferLevel,
    pub command_buffer_count: u32,
}
impl Default for VkCommandBufferAllocateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkCommandBufferAllocateInfo>() == 32);
    assert!(::core::mem::align_of::<VkCommandBufferAllocateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkCommandBufferAllocateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkCommandBufferAllocateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkCommandBufferAllocateInfo, command_pool) == 16);
    assert!(::core::mem::offset_of!(VkCommandBufferAllocateInfo, level) == 24);
    assert!(::core::mem::offset_of!(VkCommandBufferAllocateInfo, command_buffer_count) == 28);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkCommandBufferBeginInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub p_inheritance_info: *const c_void,
}
impl Default for VkCommandBufferBeginInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkCommandBufferBeginInfo>() == 32);
    assert!(::core::mem::align_of::<VkCommandBufferBeginInfo>() == 8);
    assert!(::core::mem::offset_of!(VkCommandBufferBeginInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkCommandBufferBeginInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkCommandBufferBeginInfo, flags) == 16);
    assert!(::core::mem::offset_of!(VkCommandBufferBeginInfo, p_inheritance_info) == 24);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkFenceCreateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub flags: VkFlags,
}
impl Default for VkFenceCreateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkFenceCreateInfo>() == 24);
    assert!(::core::mem::align_of::<VkFenceCreateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkFenceCreateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkFenceCreateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkFenceCreateInfo, flags) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkSemaphoreCreateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub flags: VkFlags,
}
impl Default for VkSemaphoreCreateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkSemaphoreCreateInfo>() == 24);
    assert!(::core::mem::align_of::<VkSemaphoreCreateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkSemaphoreCreateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkSemaphoreCreateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkSemaphoreCreateInfo, flags) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkSubmitInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub wait_semaphore_count: u32,
    pub p_wait_semaphores: *const VkSemaphore,
    pub p_wait_dst_stage_mask: *const VkFlags,
    pub command_buffer_count: u32,
    pub p_command_buffers: *const VkCommandBuffer,
    pub signal_semaphore_count: u32,
    pub p_signal_semaphores: *const VkSemaphore,
}
impl Default for VkSubmitInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_SUBMIT_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkSubmitInfo>() == 72);
    assert!(::core::mem::align_of::<VkSubmitInfo>() == 8);
    assert!(::core::mem::offset_of!(VkSubmitInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkSubmitInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkSubmitInfo, wait_semaphore_count) == 16);
    assert!(::core::mem::offset_of!(VkSubmitInfo, p_wait_semaphores) == 24);
    assert!(::core::mem::offset_of!(VkSubmitInfo, p_wait_dst_stage_mask) == 32);
    assert!(::core::mem::offset_of!(VkSubmitInfo, command_buffer_count) == 40);
    assert!(::core::mem::offset_of!(VkSubmitInfo, p_command_buffers) == 48);
    assert!(::core::mem::offset_of!(VkSubmitInfo, signal_semaphore_count) == 56);
    assert!(::core::mem::offset_of!(VkSubmitInfo, p_signal_semaphores) == 64);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkSemaphoreSubmitInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub semaphore: VkSemaphore,
    pub value: u64,
    pub stage_mask: VkFlags64,
    pub device_index: u32,
}
impl Default for VkSemaphoreSubmitInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_SEMAPHORE_SUBMIT_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkSemaphoreSubmitInfo>() == 48);
    assert!(::core::mem::align_of::<VkSemaphoreSubmitInfo>() == 8);
    assert!(::core::mem::offset_of!(VkSemaphoreSubmitInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkSemaphoreSubmitInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkSemaphoreSubmitInfo, semaphore) == 16);
    assert!(::core::mem::offset_of!(VkSemaphoreSubmitInfo, value) == 24);
    assert!(::core::mem::offset_of!(VkSemaphoreSubmitInfo, stage_mask) == 32);
    assert!(::core::mem::offset_of!(VkSemaphoreSubmitInfo, device_index) == 40);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkCommandBufferSubmitInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub command_buffer: VkCommandBuffer,
    pub device_mask: u32,
}
impl Default for VkCommandBufferSubmitInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_COMMAND_BUFFER_SUBMIT_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkCommandBufferSubmitInfo>() == 32);
    assert!(::core::mem::align_of::<VkCommandBufferSubmitInfo>() == 8);
    assert!(::core::mem::offset_of!(VkCommandBufferSubmitInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkCommandBufferSubmitInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkCommandBufferSubmitInfo, command_buffer) == 16);
    assert!(::core::mem::offset_of!(VkCommandBufferSubmitInfo, device_mask) == 24);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkSubmitInfo2 {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub wait_semaphore_info_count: u32,
    pub p_wait_semaphore_infos: *const VkSemaphoreSubmitInfo,
    pub command_buffer_info_count: u32,
    pub p_command_buffer_infos: *const VkCommandBufferSubmitInfo,
    pub signal_semaphore_info_count: u32,
    pub p_signal_semaphore_infos: *const VkSemaphoreSubmitInfo,
}
impl Default for VkSubmitInfo2 {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_SUBMIT_INFO_2;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkSubmitInfo2>() == 64);
    assert!(::core::mem::align_of::<VkSubmitInfo2>() == 8);
    assert!(::core::mem::offset_of!(VkSubmitInfo2, s_type) == 0);
    assert!(::core::mem::offset_of!(VkSubmitInfo2, p_next) == 8);
    assert!(::core::mem::offset_of!(VkSubmitInfo2, flags) == 16);
    assert!(::core::mem::offset_of!(VkSubmitInfo2, wait_semaphore_info_count) == 20);
    assert!(::core::mem::offset_of!(VkSubmitInfo2, p_wait_semaphore_infos) == 24);
    assert!(::core::mem::offset_of!(VkSubmitInfo2, command_buffer_info_count) == 32);
    assert!(::core::mem::offset_of!(VkSubmitInfo2, p_command_buffer_infos) == 40);
    assert!(::core::mem::offset_of!(VkSubmitInfo2, signal_semaphore_info_count) == 48);
    assert!(::core::mem::offset_of!(VkSubmitInfo2, p_signal_semaphore_infos) == 56);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkMemoryBarrier2 {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub src_stage_mask: VkFlags64,
    pub src_access_mask: VkFlags64,
    pub dst_stage_mask: VkFlags64,
    pub dst_access_mask: VkFlags64,
}
impl Default for VkMemoryBarrier2 {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_MEMORY_BARRIER_2;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkMemoryBarrier2>() == 48);
    assert!(::core::mem::align_of::<VkMemoryBarrier2>() == 8);
    assert!(::core::mem::offset_of!(VkMemoryBarrier2, s_type) == 0);
    assert!(::core::mem::offset_of!(VkMemoryBarrier2, p_next) == 8);
    assert!(::core::mem::offset_of!(VkMemoryBarrier2, src_stage_mask) == 16);
    assert!(::core::mem::offset_of!(VkMemoryBarrier2, src_access_mask) == 24);
    assert!(::core::mem::offset_of!(VkMemoryBarrier2, dst_stage_mask) == 32);
    assert!(::core::mem::offset_of!(VkMemoryBarrier2, dst_access_mask) == 40);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkBufferMemoryBarrier2 {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub src_stage_mask: VkFlags64,
    pub src_access_mask: VkFlags64,
    pub dst_stage_mask: VkFlags64,
    pub dst_access_mask: VkFlags64,
    pub src_queue_family_index: u32,
    pub dst_queue_family_index: u32,
    pub buffer: VkBuffer,
    pub offset: VkDeviceSize,
    pub size: VkDeviceSize,
}
impl Default for VkBufferMemoryBarrier2 {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_BUFFER_MEMORY_BARRIER_2;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkBufferMemoryBarrier2>() == 80);
    assert!(::core::mem::align_of::<VkBufferMemoryBarrier2>() == 8);
    assert!(::core::mem::offset_of!(VkBufferMemoryBarrier2, s_type) == 0);
    assert!(::core::mem::offset_of!(VkBufferMemoryBarrier2, p_next) == 8);
    assert!(::core::mem::offset_of!(VkBufferMemoryBarrier2, src_stage_mask) == 16);
    assert!(::core::mem::offset_of!(VkBufferMemoryBarrier2, src_access_mask) == 24);
    assert!(::core::mem::offset_of!(VkBufferMemoryBarrier2, dst_stage_mask) == 32);
    assert!(::core::mem::offset_of!(VkBufferMemoryBarrier2, dst_access_mask) == 40);
    assert!(::core::mem::offset_of!(VkBufferMemoryBarrier2, src_queue_family_index) == 48);
    assert!(::core::mem::offset_of!(VkBufferMemoryBarrier2, dst_queue_family_index) == 52);
    assert!(::core::mem::offset_of!(VkBufferMemoryBarrier2, buffer) == 56);
    assert!(::core::mem::offset_of!(VkBufferMemoryBarrier2, offset) == 64);
    assert!(::core::mem::offset_of!(VkBufferMemoryBarrier2, size) == 72);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkImageMemoryBarrier2 {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub src_stage_mask: VkFlags64,
    pub src_access_mask: VkFlags64,
    pub dst_stage_mask: VkFlags64,
    pub dst_access_mask: VkFlags64,
    pub old_layout: VkImageLayout,
    pub new_layout: VkImageLayout,
    pub src_queue_family_index: u32,
    pub dst_queue_family_index: u32,
    pub image: VkImage,
    pub subresource_range: VkImageSubresourceRange,
}
impl Default for VkImageMemoryBarrier2 {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkImageMemoryBarrier2>() == 96);
    assert!(::core::mem::align_of::<VkImageMemoryBarrier2>() == 8);
    assert!(::core::mem::offset_of!(VkImageMemoryBarrier2, s_type) == 0);
    assert!(::core::mem::offset_of!(VkImageMemoryBarrier2, p_next) == 8);
    assert!(::core::mem::offset_of!(VkImageMemoryBarrier2, src_stage_mask) == 16);
    assert!(::core::mem::offset_of!(VkImageMemoryBarrier2, src_access_mask) == 24);
    assert!(::core::mem::offset_of!(VkImageMemoryBarrier2, dst_stage_mask) == 32);
    assert!(::core::mem::offset_of!(VkImageMemoryBarrier2, dst_access_mask) == 40);
    assert!(::core::mem::offset_of!(VkImageMemoryBarrier2, old_layout) == 48);
    assert!(::core::mem::offset_of!(VkImageMemoryBarrier2, new_layout) == 52);
    assert!(::core::mem::offset_of!(VkImageMemoryBarrier2, src_queue_family_index) == 56);
    assert!(::core::mem::offset_of!(VkImageMemoryBarrier2, dst_queue_family_index) == 60);
    assert!(::core::mem::offset_of!(VkImageMemoryBarrier2, image) == 64);
    assert!(::core::mem::offset_of!(VkImageMemoryBarrier2, subresource_range) == 72);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkDependencyInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub dependency_flags: VkFlags,
    pub memory_barrier_count: u32,
    pub p_memory_barriers: *const VkMemoryBarrier2,
    pub buffer_memory_barrier_count: u32,
    pub p_buffer_memory_barriers: *const VkBufferMemoryBarrier2,
    pub image_memory_barrier_count: u32,
    pub p_image_memory_barriers: *const VkImageMemoryBarrier2,
}
impl Default for VkDependencyInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_DEPENDENCY_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkDependencyInfo>() == 64);
    assert!(::core::mem::align_of::<VkDependencyInfo>() == 8);
    assert!(::core::mem::offset_of!(VkDependencyInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkDependencyInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkDependencyInfo, dependency_flags) == 16);
    assert!(::core::mem::offset_of!(VkDependencyInfo, memory_barrier_count) == 20);
    assert!(::core::mem::offset_of!(VkDependencyInfo, p_memory_barriers) == 24);
    assert!(::core::mem::offset_of!(VkDependencyInfo, buffer_memory_barrier_count) == 32);
    assert!(::core::mem::offset_of!(VkDependencyInfo, p_buffer_memory_barriers) == 40);
    assert!(::core::mem::offset_of!(VkDependencyInfo, image_memory_barrier_count) == 48);
    assert!(::core::mem::offset_of!(VkDependencyInfo, p_image_memory_barriers) == 56);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkQueryPoolCreateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub query_type: VkQueryType,
    pub query_count: u32,
    pub pipeline_statistics: VkFlags,
}
impl Default for VkQueryPoolCreateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_QUERY_POOL_CREATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkQueryPoolCreateInfo>() == 32);
    assert!(::core::mem::align_of::<VkQueryPoolCreateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkQueryPoolCreateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkQueryPoolCreateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkQueryPoolCreateInfo, flags) == 16);
    assert!(::core::mem::offset_of!(VkQueryPoolCreateInfo, query_type) == 20);
    assert!(::core::mem::offset_of!(VkQueryPoolCreateInfo, query_count) == 24);
    assert!(::core::mem::offset_of!(VkQueryPoolCreateInfo, pipeline_statistics) == 28);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkMemoryRequirements {
    pub size: VkDeviceSize,
    pub alignment: VkDeviceSize,
    pub memory_type_bits: u32,
}
impl Default for VkMemoryRequirements {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkMemoryRequirements>() == 24);
    assert!(::core::mem::align_of::<VkMemoryRequirements>() == 8);
    assert!(::core::mem::offset_of!(VkMemoryRequirements, size) == 0);
    assert!(::core::mem::offset_of!(VkMemoryRequirements, alignment) == 8);
    assert!(::core::mem::offset_of!(VkMemoryRequirements, memory_type_bits) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkMemoryRequirements2 {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub memory_requirements: VkMemoryRequirements,
}
impl Default for VkMemoryRequirements2 {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_MEMORY_REQUIREMENTS_2;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkMemoryRequirements2>() == 40);
    assert!(::core::mem::align_of::<VkMemoryRequirements2>() == 8);
    assert!(::core::mem::offset_of!(VkMemoryRequirements2, s_type) == 0);
    assert!(::core::mem::offset_of!(VkMemoryRequirements2, p_next) == 8);
    assert!(::core::mem::offset_of!(VkMemoryRequirements2, memory_requirements) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkMemoryDedicatedRequirements {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub prefers_dedicated_allocation: VkBool32,
    pub requires_dedicated_allocation: VkBool32,
}
impl Default for VkMemoryDedicatedRequirements {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_MEMORY_DEDICATED_REQUIREMENTS;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkMemoryDedicatedRequirements>() == 24);
    assert!(::core::mem::align_of::<VkMemoryDedicatedRequirements>() == 8);
    assert!(::core::mem::offset_of!(VkMemoryDedicatedRequirements, s_type) == 0);
    assert!(::core::mem::offset_of!(VkMemoryDedicatedRequirements, p_next) == 8);
    assert!(::core::mem::offset_of!(VkMemoryDedicatedRequirements, prefers_dedicated_allocation) == 16);
    assert!(::core::mem::offset_of!(VkMemoryDedicatedRequirements, requires_dedicated_allocation) == 20);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkMemoryAllocateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub allocation_size: VkDeviceSize,
    pub memory_type_index: u32,
}
impl Default for VkMemoryAllocateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkMemoryAllocateInfo>() == 32);
    assert!(::core::mem::align_of::<VkMemoryAllocateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkMemoryAllocateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkMemoryAllocateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkMemoryAllocateInfo, allocation_size) == 16);
    assert!(::core::mem::offset_of!(VkMemoryAllocateInfo, memory_type_index) == 24);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkMemoryDedicatedAllocateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub image: VkImage,
    pub buffer: VkBuffer,
}
impl Default for VkMemoryDedicatedAllocateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkMemoryDedicatedAllocateInfo>() == 32);
    assert!(::core::mem::align_of::<VkMemoryDedicatedAllocateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkMemoryDedicatedAllocateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkMemoryDedicatedAllocateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkMemoryDedicatedAllocateInfo, image) == 16);
    assert!(::core::mem::offset_of!(VkMemoryDedicatedAllocateInfo, buffer) == 24);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkExportMemoryAllocateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub handle_types: VkFlags,
}
impl Default for VkExportMemoryAllocateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_EXPORT_MEMORY_ALLOCATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkExportMemoryAllocateInfo>() == 24);
    assert!(::core::mem::align_of::<VkExportMemoryAllocateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkExportMemoryAllocateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkExportMemoryAllocateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkExportMemoryAllocateInfo, handle_types) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkImportMemoryFdInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub handle_type: u32,
    pub fd: c_int,
}
impl Default for VkImportMemoryFdInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_IMPORT_MEMORY_FD_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkImportMemoryFdInfoKHR>() == 24);
    assert!(::core::mem::align_of::<VkImportMemoryFdInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkImportMemoryFdInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkImportMemoryFdInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkImportMemoryFdInfoKHR, handle_type) == 16);
    assert!(::core::mem::offset_of!(VkImportMemoryFdInfoKHR, fd) == 20);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkMappedMemoryRange {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub memory: VkDeviceMemory,
    pub offset: VkDeviceSize,
    pub size: VkDeviceSize,
}
impl Default for VkMappedMemoryRange {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_MAPPED_MEMORY_RANGE;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkMappedMemoryRange>() == 40);
    assert!(::core::mem::align_of::<VkMappedMemoryRange>() == 8);
    assert!(::core::mem::offset_of!(VkMappedMemoryRange, s_type) == 0);
    assert!(::core::mem::offset_of!(VkMappedMemoryRange, p_next) == 8);
    assert!(::core::mem::offset_of!(VkMappedMemoryRange, memory) == 16);
    assert!(::core::mem::offset_of!(VkMappedMemoryRange, offset) == 24);
    assert!(::core::mem::offset_of!(VkMappedMemoryRange, size) == 32);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkMemoryGetFdInfoKHR {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub memory: VkDeviceMemory,
    pub handle_type: u32,
}
impl Default for VkMemoryGetFdInfoKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_MEMORY_GET_FD_INFO_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkMemoryGetFdInfoKHR>() == 32);
    assert!(::core::mem::align_of::<VkMemoryGetFdInfoKHR>() == 8);
    assert!(::core::mem::offset_of!(VkMemoryGetFdInfoKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkMemoryGetFdInfoKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkMemoryGetFdInfoKHR, memory) == 16);
    assert!(::core::mem::offset_of!(VkMemoryGetFdInfoKHR, handle_type) == 24);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkMemoryFdPropertiesKHR {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub memory_type_bits: u32,
}
impl Default for VkMemoryFdPropertiesKHR {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_MEMORY_FD_PROPERTIES_KHR;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkMemoryFdPropertiesKHR>() == 24);
    assert!(::core::mem::align_of::<VkMemoryFdPropertiesKHR>() == 8);
    assert!(::core::mem::offset_of!(VkMemoryFdPropertiesKHR, s_type) == 0);
    assert!(::core::mem::offset_of!(VkMemoryFdPropertiesKHR, p_next) == 8);
    assert!(::core::mem::offset_of!(VkMemoryFdPropertiesKHR, memory_type_bits) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkBufferCreateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub size: VkDeviceSize,
    pub usage: VkFlags,
    pub sharing_mode: VkSharingMode,
    pub queue_family_index_count: u32,
    pub p_queue_family_indices: *const u32,
}
impl Default for VkBufferCreateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkBufferCreateInfo>() == 56);
    assert!(::core::mem::align_of::<VkBufferCreateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkBufferCreateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkBufferCreateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkBufferCreateInfo, flags) == 16);
    assert!(::core::mem::offset_of!(VkBufferCreateInfo, size) == 24);
    assert!(::core::mem::offset_of!(VkBufferCreateInfo, usage) == 32);
    assert!(::core::mem::offset_of!(VkBufferCreateInfo, sharing_mode) == 36);
    assert!(::core::mem::offset_of!(VkBufferCreateInfo, queue_family_index_count) == 40);
    assert!(::core::mem::offset_of!(VkBufferCreateInfo, p_queue_family_indices) == 48);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkExternalMemoryBufferCreateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub handle_types: VkFlags,
}
impl Default for VkExternalMemoryBufferCreateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_BUFFER_CREATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkExternalMemoryBufferCreateInfo>() == 24);
    assert!(::core::mem::align_of::<VkExternalMemoryBufferCreateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkExternalMemoryBufferCreateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkExternalMemoryBufferCreateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkExternalMemoryBufferCreateInfo, handle_types) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkBufferCopy {
    pub src_offset: VkDeviceSize,
    pub dst_offset: VkDeviceSize,
    pub size: VkDeviceSize,
}
impl Default for VkBufferCopy {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkBufferCopy>() == 24);
    assert!(::core::mem::align_of::<VkBufferCopy>() == 8);
    assert!(::core::mem::offset_of!(VkBufferCopy, src_offset) == 0);
    assert!(::core::mem::offset_of!(VkBufferCopy, dst_offset) == 8);
    assert!(::core::mem::offset_of!(VkBufferCopy, size) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkBufferImageCopy {
    pub buffer_offset: VkDeviceSize,
    pub buffer_row_length: u32,
    pub buffer_image_height: u32,
    pub image_subresource: VkImageSubresourceLayers,
    pub image_offset: VkOffset3D,
    pub image_extent: VkExtent3D,
}
impl Default for VkBufferImageCopy {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkBufferImageCopy>() == 56);
    assert!(::core::mem::align_of::<VkBufferImageCopy>() == 8);
    assert!(::core::mem::offset_of!(VkBufferImageCopy, buffer_offset) == 0);
    assert!(::core::mem::offset_of!(VkBufferImageCopy, buffer_row_length) == 8);
    assert!(::core::mem::offset_of!(VkBufferImageCopy, buffer_image_height) == 12);
    assert!(::core::mem::offset_of!(VkBufferImageCopy, image_subresource) == 16);
    assert!(::core::mem::offset_of!(VkBufferImageCopy, image_offset) == 32);
    assert!(::core::mem::offset_of!(VkBufferImageCopy, image_extent) == 44);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkImageCreateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub image_type: VkImageType,
    pub format: VkFormat,
    pub extent: VkExtent3D,
    pub mip_levels: u32,
    pub array_layers: u32,
    pub samples: u32,
    pub tiling: VkImageTiling,
    pub usage: VkFlags,
    pub sharing_mode: VkSharingMode,
    pub queue_family_index_count: u32,
    pub p_queue_family_indices: *const u32,
    pub initial_layout: VkImageLayout,
}
impl Default for VkImageCreateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkImageCreateInfo>() == 88);
    assert!(::core::mem::align_of::<VkImageCreateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkImageCreateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkImageCreateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkImageCreateInfo, flags) == 16);
    assert!(::core::mem::offset_of!(VkImageCreateInfo, image_type) == 20);
    assert!(::core::mem::offset_of!(VkImageCreateInfo, format) == 24);
    assert!(::core::mem::offset_of!(VkImageCreateInfo, extent) == 28);
    assert!(::core::mem::offset_of!(VkImageCreateInfo, mip_levels) == 40);
    assert!(::core::mem::offset_of!(VkImageCreateInfo, array_layers) == 44);
    assert!(::core::mem::offset_of!(VkImageCreateInfo, samples) == 48);
    assert!(::core::mem::offset_of!(VkImageCreateInfo, tiling) == 52);
    assert!(::core::mem::offset_of!(VkImageCreateInfo, usage) == 56);
    assert!(::core::mem::offset_of!(VkImageCreateInfo, sharing_mode) == 60);
    assert!(::core::mem::offset_of!(VkImageCreateInfo, queue_family_index_count) == 64);
    assert!(::core::mem::offset_of!(VkImageCreateInfo, p_queue_family_indices) == 72);
    assert!(::core::mem::offset_of!(VkImageCreateInfo, initial_layout) == 80);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkExternalMemoryImageCreateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub handle_types: VkFlags,
}
impl Default for VkExternalMemoryImageCreateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_IMAGE_CREATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkExternalMemoryImageCreateInfo>() == 24);
    assert!(::core::mem::align_of::<VkExternalMemoryImageCreateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkExternalMemoryImageCreateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkExternalMemoryImageCreateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkExternalMemoryImageCreateInfo, handle_types) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkImageFormatListCreateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub view_format_count: u32,
    pub p_view_formats: *const VkFormat,
}
impl Default for VkImageFormatListCreateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_IMAGE_FORMAT_LIST_CREATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkImageFormatListCreateInfo>() == 32);
    assert!(::core::mem::align_of::<VkImageFormatListCreateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkImageFormatListCreateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkImageFormatListCreateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkImageFormatListCreateInfo, view_format_count) == 16);
    assert!(::core::mem::offset_of!(VkImageFormatListCreateInfo, p_view_formats) == 24);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkImageDrmFormatModifierListCreateInfoEXT {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub drm_format_modifier_count: u32,
    pub p_drm_format_modifiers: *const u64,
}
impl Default for VkImageDrmFormatModifierListCreateInfoEXT {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_IMAGE_DRM_FORMAT_MODIFIER_LIST_CREATE_INFO_EXT;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkImageDrmFormatModifierListCreateInfoEXT>() == 32);
    assert!(::core::mem::align_of::<VkImageDrmFormatModifierListCreateInfoEXT>() == 8);
    assert!(::core::mem::offset_of!(VkImageDrmFormatModifierListCreateInfoEXT, s_type) == 0);
    assert!(::core::mem::offset_of!(VkImageDrmFormatModifierListCreateInfoEXT, p_next) == 8);
    assert!(
        ::core::mem::offset_of!(VkImageDrmFormatModifierListCreateInfoEXT, drm_format_modifier_count) == 16
    );
    assert!(::core::mem::offset_of!(VkImageDrmFormatModifierListCreateInfoEXT, p_drm_format_modifiers) == 24);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkImageDrmFormatModifierExplicitCreateInfoEXT {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub drm_format_modifier: u64,
    pub drm_format_modifier_plane_count: u32,
    pub p_plane_layouts: *const VkSubresourceLayout,
}
impl Default for VkImageDrmFormatModifierExplicitCreateInfoEXT {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_IMAGE_DRM_FORMAT_MODIFIER_EXPLICIT_CREATE_INFO_EXT;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkImageDrmFormatModifierExplicitCreateInfoEXT>() == 40);
    assert!(::core::mem::align_of::<VkImageDrmFormatModifierExplicitCreateInfoEXT>() == 8);
    assert!(::core::mem::offset_of!(VkImageDrmFormatModifierExplicitCreateInfoEXT, s_type) == 0);
    assert!(::core::mem::offset_of!(VkImageDrmFormatModifierExplicitCreateInfoEXT, p_next) == 8);
    assert!(
        ::core::mem::offset_of!(VkImageDrmFormatModifierExplicitCreateInfoEXT, drm_format_modifier) == 16
    );
    assert!(
        ::core::mem::offset_of!(
            VkImageDrmFormatModifierExplicitCreateInfoEXT,
            drm_format_modifier_plane_count
        ) == 24
    );
    assert!(::core::mem::offset_of!(VkImageDrmFormatModifierExplicitCreateInfoEXT, p_plane_layouts) == 32);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkImageDrmFormatModifierPropertiesEXT {
    pub s_type: VkStructureType,
    pub p_next: *mut c_void,
    pub drm_format_modifier: u64,
}
impl Default for VkImageDrmFormatModifierPropertiesEXT {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_IMAGE_DRM_FORMAT_MODIFIER_PROPERTIES_EXT;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkImageDrmFormatModifierPropertiesEXT>() == 24);
    assert!(::core::mem::align_of::<VkImageDrmFormatModifierPropertiesEXT>() == 8);
    assert!(::core::mem::offset_of!(VkImageDrmFormatModifierPropertiesEXT, s_type) == 0);
    assert!(::core::mem::offset_of!(VkImageDrmFormatModifierPropertiesEXT, p_next) == 8);
    assert!(::core::mem::offset_of!(VkImageDrmFormatModifierPropertiesEXT, drm_format_modifier) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkImageMemoryRequirementsInfo2 {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub image: VkImage,
}
impl Default for VkImageMemoryRequirementsInfo2 {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_IMAGE_MEMORY_REQUIREMENTS_INFO_2;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkImageMemoryRequirementsInfo2>() == 24);
    assert!(::core::mem::align_of::<VkImageMemoryRequirementsInfo2>() == 8);
    assert!(::core::mem::offset_of!(VkImageMemoryRequirementsInfo2, s_type) == 0);
    assert!(::core::mem::offset_of!(VkImageMemoryRequirementsInfo2, p_next) == 8);
    assert!(::core::mem::offset_of!(VkImageMemoryRequirementsInfo2, image) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkBindImageMemoryInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub image: VkImage,
    pub memory: VkDeviceMemory,
    pub memory_offset: VkDeviceSize,
}
impl Default for VkBindImageMemoryInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_BIND_IMAGE_MEMORY_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkBindImageMemoryInfo>() == 40);
    assert!(::core::mem::align_of::<VkBindImageMemoryInfo>() == 8);
    assert!(::core::mem::offset_of!(VkBindImageMemoryInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkBindImageMemoryInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkBindImageMemoryInfo, image) == 16);
    assert!(::core::mem::offset_of!(VkBindImageMemoryInfo, memory) == 24);
    assert!(::core::mem::offset_of!(VkBindImageMemoryInfo, memory_offset) == 32);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkImageViewCreateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub image: VkImage,
    pub view_type: VkImageViewType,
    pub format: VkFormat,
    pub components: VkComponentMapping,
    pub subresource_range: VkImageSubresourceRange,
}
impl Default for VkImageViewCreateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkImageViewCreateInfo>() == 80);
    assert!(::core::mem::align_of::<VkImageViewCreateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkImageViewCreateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkImageViewCreateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkImageViewCreateInfo, flags) == 16);
    assert!(::core::mem::offset_of!(VkImageViewCreateInfo, image) == 24);
    assert!(::core::mem::offset_of!(VkImageViewCreateInfo, view_type) == 32);
    assert!(::core::mem::offset_of!(VkImageViewCreateInfo, format) == 36);
    assert!(::core::mem::offset_of!(VkImageViewCreateInfo, components) == 40);
    assert!(::core::mem::offset_of!(VkImageViewCreateInfo, subresource_range) == 56);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkImageViewUsageCreateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub usage: VkFlags,
}
impl Default for VkImageViewUsageCreateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_IMAGE_VIEW_USAGE_CREATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkImageViewUsageCreateInfo>() == 24);
    assert!(::core::mem::align_of::<VkImageViewUsageCreateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkImageViewUsageCreateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkImageViewUsageCreateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkImageViewUsageCreateInfo, usage) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkImageCopy {
    pub src_subresource: VkImageSubresourceLayers,
    pub src_offset: VkOffset3D,
    pub dst_subresource: VkImageSubresourceLayers,
    pub dst_offset: VkOffset3D,
    pub extent: VkExtent3D,
}
impl Default for VkImageCopy {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkImageCopy>() == 68);
    assert!(::core::mem::align_of::<VkImageCopy>() == 4);
    assert!(::core::mem::offset_of!(VkImageCopy, src_subresource) == 0);
    assert!(::core::mem::offset_of!(VkImageCopy, src_offset) == 16);
    assert!(::core::mem::offset_of!(VkImageCopy, dst_subresource) == 28);
    assert!(::core::mem::offset_of!(VkImageCopy, dst_offset) == 44);
    assert!(::core::mem::offset_of!(VkImageCopy, extent) == 56);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkSamplerCreateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub mag_filter: VkFilter,
    pub min_filter: VkFilter,
    pub mipmap_mode: VkSamplerMipmapMode,
    pub address_mode_u: VkSamplerAddressMode,
    pub address_mode_v: VkSamplerAddressMode,
    pub address_mode_w: VkSamplerAddressMode,
    pub mip_lod_bias: f32,
    pub anisotropy_enable: VkBool32,
    pub max_anisotropy: f32,
    pub compare_enable: VkBool32,
    pub compare_op: i32,
    pub min_lod: f32,
    pub max_lod: f32,
    pub border_color: VkBorderColor,
    pub unnormalized_coordinates: VkBool32,
}
impl Default for VkSamplerCreateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkSamplerCreateInfo>() == 80);
    assert!(::core::mem::align_of::<VkSamplerCreateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkSamplerCreateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkSamplerCreateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkSamplerCreateInfo, flags) == 16);
    assert!(::core::mem::offset_of!(VkSamplerCreateInfo, mag_filter) == 20);
    assert!(::core::mem::offset_of!(VkSamplerCreateInfo, min_filter) == 24);
    assert!(::core::mem::offset_of!(VkSamplerCreateInfo, mipmap_mode) == 28);
    assert!(::core::mem::offset_of!(VkSamplerCreateInfo, address_mode_u) == 32);
    assert!(::core::mem::offset_of!(VkSamplerCreateInfo, address_mode_v) == 36);
    assert!(::core::mem::offset_of!(VkSamplerCreateInfo, address_mode_w) == 40);
    assert!(::core::mem::offset_of!(VkSamplerCreateInfo, mip_lod_bias) == 44);
    assert!(::core::mem::offset_of!(VkSamplerCreateInfo, anisotropy_enable) == 48);
    assert!(::core::mem::offset_of!(VkSamplerCreateInfo, max_anisotropy) == 52);
    assert!(::core::mem::offset_of!(VkSamplerCreateInfo, compare_enable) == 56);
    assert!(::core::mem::offset_of!(VkSamplerCreateInfo, compare_op) == 60);
    assert!(::core::mem::offset_of!(VkSamplerCreateInfo, min_lod) == 64);
    assert!(::core::mem::offset_of!(VkSamplerCreateInfo, max_lod) == 68);
    assert!(::core::mem::offset_of!(VkSamplerCreateInfo, border_color) == 72);
    assert!(::core::mem::offset_of!(VkSamplerCreateInfo, unnormalized_coordinates) == 76);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkShaderModuleCreateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub code_size: usize,
    pub p_code: *const u32,
}
impl Default for VkShaderModuleCreateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkShaderModuleCreateInfo>() == 40);
    assert!(::core::mem::align_of::<VkShaderModuleCreateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkShaderModuleCreateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkShaderModuleCreateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkShaderModuleCreateInfo, flags) == 16);
    assert!(::core::mem::offset_of!(VkShaderModuleCreateInfo, code_size) == 24);
    assert!(::core::mem::offset_of!(VkShaderModuleCreateInfo, p_code) == 32);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkSpecializationMapEntry {
    pub constant_id: u32,
    pub offset: u32,
    pub size: usize,
}
impl Default for VkSpecializationMapEntry {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkSpecializationMapEntry>() == 16);
    assert!(::core::mem::align_of::<VkSpecializationMapEntry>() == 8);
    assert!(::core::mem::offset_of!(VkSpecializationMapEntry, constant_id) == 0);
    assert!(::core::mem::offset_of!(VkSpecializationMapEntry, offset) == 4);
    assert!(::core::mem::offset_of!(VkSpecializationMapEntry, size) == 8);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkSpecializationInfo {
    pub map_entry_count: u32,
    pub p_map_entries: *const VkSpecializationMapEntry,
    pub data_size: usize,
    pub p_data: *const c_void,
}
impl Default for VkSpecializationInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkSpecializationInfo>() == 32);
    assert!(::core::mem::align_of::<VkSpecializationInfo>() == 8);
    assert!(::core::mem::offset_of!(VkSpecializationInfo, map_entry_count) == 0);
    assert!(::core::mem::offset_of!(VkSpecializationInfo, p_map_entries) == 8);
    assert!(::core::mem::offset_of!(VkSpecializationInfo, data_size) == 16);
    assert!(::core::mem::offset_of!(VkSpecializationInfo, p_data) == 24);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPipelineShaderStageCreateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub stage: u32,
    pub module: VkShaderModule,
    pub p_name: *const c_char,
    pub p_specialization_info: *const VkSpecializationInfo,
}
impl Default for VkPipelineShaderStageCreateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkPipelineShaderStageCreateInfo>() == 48);
    assert!(::core::mem::align_of::<VkPipelineShaderStageCreateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkPipelineShaderStageCreateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkPipelineShaderStageCreateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkPipelineShaderStageCreateInfo, flags) == 16);
    assert!(::core::mem::offset_of!(VkPipelineShaderStageCreateInfo, stage) == 20);
    assert!(::core::mem::offset_of!(VkPipelineShaderStageCreateInfo, module) == 24);
    assert!(::core::mem::offset_of!(VkPipelineShaderStageCreateInfo, p_name) == 32);
    assert!(::core::mem::offset_of!(VkPipelineShaderStageCreateInfo, p_specialization_info) == 40);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPushConstantRange {
    pub stage_flags: VkFlags,
    pub offset: u32,
    pub size: u32,
}
impl Default for VkPushConstantRange {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkPushConstantRange>() == 12);
    assert!(::core::mem::align_of::<VkPushConstantRange>() == 4);
    assert!(::core::mem::offset_of!(VkPushConstantRange, stage_flags) == 0);
    assert!(::core::mem::offset_of!(VkPushConstantRange, offset) == 4);
    assert!(::core::mem::offset_of!(VkPushConstantRange, size) == 8);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPipelineLayoutCreateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub set_layout_count: u32,
    pub p_set_layouts: *const VkDescriptorSetLayout,
    pub push_constant_range_count: u32,
    pub p_push_constant_ranges: *const VkPushConstantRange,
}
impl Default for VkPipelineLayoutCreateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkPipelineLayoutCreateInfo>() == 48);
    assert!(::core::mem::align_of::<VkPipelineLayoutCreateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkPipelineLayoutCreateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkPipelineLayoutCreateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkPipelineLayoutCreateInfo, flags) == 16);
    assert!(::core::mem::offset_of!(VkPipelineLayoutCreateInfo, set_layout_count) == 20);
    assert!(::core::mem::offset_of!(VkPipelineLayoutCreateInfo, p_set_layouts) == 24);
    assert!(::core::mem::offset_of!(VkPipelineLayoutCreateInfo, push_constant_range_count) == 32);
    assert!(::core::mem::offset_of!(VkPipelineLayoutCreateInfo, p_push_constant_ranges) == 40);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkComputePipelineCreateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub stage: VkPipelineShaderStageCreateInfo,
    pub layout: VkPipelineLayout,
    pub base_pipeline_handle: VkPipeline,
    pub base_pipeline_index: i32,
}
impl Default for VkComputePipelineCreateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkComputePipelineCreateInfo>() == 96);
    assert!(::core::mem::align_of::<VkComputePipelineCreateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkComputePipelineCreateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkComputePipelineCreateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkComputePipelineCreateInfo, flags) == 16);
    assert!(::core::mem::offset_of!(VkComputePipelineCreateInfo, stage) == 24);
    assert!(::core::mem::offset_of!(VkComputePipelineCreateInfo, layout) == 72);
    assert!(::core::mem::offset_of!(VkComputePipelineCreateInfo, base_pipeline_handle) == 80);
    assert!(::core::mem::offset_of!(VkComputePipelineCreateInfo, base_pipeline_index) == 88);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkDescriptorSetLayoutBinding {
    pub binding: u32,
    pub descriptor_type: VkDescriptorType,
    pub descriptor_count: u32,
    pub stage_flags: VkFlags,
    pub p_immutable_samplers: *const VkSampler,
}
impl Default for VkDescriptorSetLayoutBinding {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkDescriptorSetLayoutBinding>() == 24);
    assert!(::core::mem::align_of::<VkDescriptorSetLayoutBinding>() == 8);
    assert!(::core::mem::offset_of!(VkDescriptorSetLayoutBinding, binding) == 0);
    assert!(::core::mem::offset_of!(VkDescriptorSetLayoutBinding, descriptor_type) == 4);
    assert!(::core::mem::offset_of!(VkDescriptorSetLayoutBinding, descriptor_count) == 8);
    assert!(::core::mem::offset_of!(VkDescriptorSetLayoutBinding, stage_flags) == 12);
    assert!(::core::mem::offset_of!(VkDescriptorSetLayoutBinding, p_immutable_samplers) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkDescriptorSetLayoutCreateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub binding_count: u32,
    pub p_bindings: *const VkDescriptorSetLayoutBinding,
}
impl Default for VkDescriptorSetLayoutCreateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkDescriptorSetLayoutCreateInfo>() == 32);
    assert!(::core::mem::align_of::<VkDescriptorSetLayoutCreateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkDescriptorSetLayoutCreateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkDescriptorSetLayoutCreateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkDescriptorSetLayoutCreateInfo, flags) == 16);
    assert!(::core::mem::offset_of!(VkDescriptorSetLayoutCreateInfo, binding_count) == 20);
    assert!(::core::mem::offset_of!(VkDescriptorSetLayoutCreateInfo, p_bindings) == 24);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkDescriptorPoolSize {
    pub ty: VkDescriptorType,
    pub descriptor_count: u32,
}
impl Default for VkDescriptorPoolSize {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkDescriptorPoolSize>() == 8);
    assert!(::core::mem::align_of::<VkDescriptorPoolSize>() == 4);
    assert!(::core::mem::offset_of!(VkDescriptorPoolSize, ty) == 0);
    assert!(::core::mem::offset_of!(VkDescriptorPoolSize, descriptor_count) == 4);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkDescriptorPoolCreateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub flags: VkFlags,
    pub max_sets: u32,
    pub pool_size_count: u32,
    pub p_pool_sizes: *const VkDescriptorPoolSize,
}
impl Default for VkDescriptorPoolCreateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkDescriptorPoolCreateInfo>() == 40);
    assert!(::core::mem::align_of::<VkDescriptorPoolCreateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkDescriptorPoolCreateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkDescriptorPoolCreateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkDescriptorPoolCreateInfo, flags) == 16);
    assert!(::core::mem::offset_of!(VkDescriptorPoolCreateInfo, max_sets) == 20);
    assert!(::core::mem::offset_of!(VkDescriptorPoolCreateInfo, pool_size_count) == 24);
    assert!(::core::mem::offset_of!(VkDescriptorPoolCreateInfo, p_pool_sizes) == 32);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkDescriptorSetAllocateInfo {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub descriptor_pool: VkDescriptorPool,
    pub descriptor_set_count: u32,
    pub p_set_layouts: *const VkDescriptorSetLayout,
}
impl Default for VkDescriptorSetAllocateInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkDescriptorSetAllocateInfo>() == 40);
    assert!(::core::mem::align_of::<VkDescriptorSetAllocateInfo>() == 8);
    assert!(::core::mem::offset_of!(VkDescriptorSetAllocateInfo, s_type) == 0);
    assert!(::core::mem::offset_of!(VkDescriptorSetAllocateInfo, p_next) == 8);
    assert!(::core::mem::offset_of!(VkDescriptorSetAllocateInfo, descriptor_pool) == 16);
    assert!(::core::mem::offset_of!(VkDescriptorSetAllocateInfo, descriptor_set_count) == 24);
    assert!(::core::mem::offset_of!(VkDescriptorSetAllocateInfo, p_set_layouts) == 32);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkDescriptorImageInfo {
    pub sampler: VkSampler,
    pub image_view: VkImageView,
    pub image_layout: VkImageLayout,
}
impl Default for VkDescriptorImageInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkDescriptorImageInfo>() == 24);
    assert!(::core::mem::align_of::<VkDescriptorImageInfo>() == 8);
    assert!(::core::mem::offset_of!(VkDescriptorImageInfo, sampler) == 0);
    assert!(::core::mem::offset_of!(VkDescriptorImageInfo, image_view) == 8);
    assert!(::core::mem::offset_of!(VkDescriptorImageInfo, image_layout) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkDescriptorBufferInfo {
    pub buffer: VkBuffer,
    pub offset: VkDeviceSize,
    pub range: VkDeviceSize,
}
impl Default for VkDescriptorBufferInfo {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        unsafe { ::core::mem::zeroed() }
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkDescriptorBufferInfo>() == 24);
    assert!(::core::mem::align_of::<VkDescriptorBufferInfo>() == 8);
    assert!(::core::mem::offset_of!(VkDescriptorBufferInfo, buffer) == 0);
    assert!(::core::mem::offset_of!(VkDescriptorBufferInfo, offset) == 8);
    assert!(::core::mem::offset_of!(VkDescriptorBufferInfo, range) == 16);
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkWriteDescriptorSet {
    pub s_type: VkStructureType,
    pub p_next: *const c_void,
    pub dst_set: VkDescriptorSet,
    pub dst_binding: u32,
    pub dst_array_element: u32,
    pub descriptor_count: u32,
    pub descriptor_type: VkDescriptorType,
    pub p_image_info: *const VkDescriptorImageInfo,
    pub p_buffer_info: *const VkDescriptorBufferInfo,
    pub p_texel_buffer_view: *const VkBufferView,
}
impl Default for VkWriteDescriptorSet {
    #[inline]
    fn default() -> Self {
        // SAFETY: all fields are integers, floats, raw pointers, handles, or zero-valid repr(C) arrays/structs.
        let mut s: Self = unsafe { ::core::mem::zeroed() };
        s.s_type = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
        s
    }
}
const _: () = {
    assert!(::core::mem::size_of::<VkWriteDescriptorSet>() == 64);
    assert!(::core::mem::align_of::<VkWriteDescriptorSet>() == 8);
    assert!(::core::mem::offset_of!(VkWriteDescriptorSet, s_type) == 0);
    assert!(::core::mem::offset_of!(VkWriteDescriptorSet, p_next) == 8);
    assert!(::core::mem::offset_of!(VkWriteDescriptorSet, dst_set) == 16);
    assert!(::core::mem::offset_of!(VkWriteDescriptorSet, dst_binding) == 24);
    assert!(::core::mem::offset_of!(VkWriteDescriptorSet, dst_array_element) == 28);
    assert!(::core::mem::offset_of!(VkWriteDescriptorSet, descriptor_count) == 32);
    assert!(::core::mem::offset_of!(VkWriteDescriptorSet, descriptor_type) == 36);
    assert!(::core::mem::offset_of!(VkWriteDescriptorSet, p_image_info) == 40);
    assert!(::core::mem::offset_of!(VkWriteDescriptorSet, p_buffer_info) == 48);
    assert!(::core::mem::offset_of!(VkWriteDescriptorSet, p_texel_buffer_view) == 56);
};
