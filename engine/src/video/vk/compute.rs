//! Compute shader pipeline for Vulkan Video YCbCr (NV12 / P010 / P012 / 4:2:2 /
//! 4:4:4 / Mono) -> RGBA8/BGRA8 conversion, display cropping, chroma siting,
//! scaling, Y-flip, and zero-copy DMA-BUF external queue-family release.

use std::ptr::null;
use std::sync::Arc;

use crate::video::vk_sys as vk;

use super::device::{SharedComputeObjects, VkContext};
use super::output::{ComputePostOp, DmaBufAcquireErr, DmaBufFrame, OutputRing, OutputShaderPath};
use super::session::{DisplayTarget, VideoSession};
use super::shader::{
    ChromaSiting, ColorMatrix, PushParams, YUV_TO_RGB_FORMATLESS_SPV, YUV_TO_RGB_RGBA8_SPV, build_push,
    dispatch_groups,
};

const FENCE_TIMEOUT_NS: u64 = 5_000_000_000;

/// Geometry and color parameters for converting one decoded picture to RGB DMA-BUF output.
#[derive(Clone, Copy, Debug)]
pub struct ConvertRequest {
    /// Decoded YCbCr picture location inside [`VideoSession`].
    pub target: DisplayTarget,
    /// Display crop X offset in luma pixels.
    pub crop_x: u32,
    /// Display crop Y offset in luma pixels.
    pub crop_y: u32,
    /// Display crop width in luma pixels.
    pub crop_w: u32,
    /// Display crop height in luma pixels.
    pub crop_h: u32,
    /// Destination RGB output width in pixels.
    pub dst_w: u32,
    /// Destination RGB output height in pixels.
    pub dst_h: u32,
    /// Horizontal chroma subsampling divisor (`1` or `2`).
    pub sub_x: u32,
    /// Vertical chroma subsampling divisor (`1` or `2`).
    pub sub_y: u32,
    /// Sample bit depth (`8`, `10`, or `12`).
    pub bit_depth: u8,
    /// `false` = limited/TV range, `true` = full/PC range.
    pub full_range: bool,
    /// YCbCr -> RGB color matrix.
    pub matrix: ColorMatrix,
    /// Chroma sample siting relative to luma pixels.
    pub siting: ChromaSiting,
    /// Whether to flip output vertically (`false` = top-down row 0 at top).
    pub flip_y: bool,
}

/// Per-stream compute execution state referencing device-shared immutable shader pipelines,
/// owning only a reusable descriptor set, command pool/buffer, and fence on `ctx.compute_qf`.
pub struct ComputePipeline {
    ctx: Arc<VkContext>,
    shared: SharedComputeObjects,
    desc_pool: vk::VkDescriptorPool,
    desc_set: vk::VkDescriptorSet,
    cmd_pool: vk::VkCommandPool,
    cmd_buf: vk::VkCommandBuffer,
    fence: vk::VkFence,
}

// SAFETY: `ComputePipeline` owns its per-stream Vulkan handles and shares immutable handles
// owned by `ctx`; accessed exclusively by its owning decoder.
unsafe impl Send for ComputePipeline {}

impl ComputePipeline {
    /// Acquire device-shared compiled SPIR-V compute pipelines from `ctx` and allocate
    /// per-stream descriptor set, command pool, command buffer, and fence on `ctx.compute_qf`.
    pub fn new(ctx: Arc<VkContext>) -> Result<Self, String> {
        let shared = ctx.get_or_init_compute_objects(create_shared_compute_objects)?;
        let mut this = Self {
            ctx: Arc::clone(&ctx),
            shared,
            desc_pool: vk::VkDescriptorPool::NULL,
            desc_set: vk::VkDescriptorSet::NULL,
            cmd_pool: vk::VkCommandPool::NULL,
            cmd_buf: vk::VkCommandBuffer::NULL,
            fence: vk::VkFence::NULL,
        };

        let pool_sizes = [
            vk::VkDescriptorPoolSize {
                ty: vk::VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                descriptor_count: 2,
            },
            vk::VkDescriptorPoolSize { ty: vk::VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, descriptor_count: 1 },
        ];
        let dp_ci = vk::VkDescriptorPoolCreateInfo {
            max_sets: 1,
            pool_size_count: pool_sizes.len() as u32,
            p_pool_sizes: pool_sizes.as_ptr(),
            ..Default::default()
        };
        // SAFETY: `dp_ci` and `pool_sizes` live on stack.
        let r = unsafe {
            (ctx.dev_fn.create_descriptor_pool)(ctx.device, &raw const dp_ci, null(), &raw mut this.desc_pool)
        };
        vk::vk_ok(r).map_err(|e| format!("vkCreateDescriptorPool: {}", vk::vk_result_name(e)))?;

        let ds_ai = vk::VkDescriptorSetAllocateInfo {
            descriptor_pool: this.desc_pool,
            descriptor_set_count: 1,
            p_set_layouts: &raw const this.shared.set_layout,
            ..Default::default()
        };
        // SAFETY: `this.desc_pool` and `this.shared.set_layout` are live.
        let r = unsafe {
            (ctx.dev_fn.allocate_descriptor_sets)(ctx.device, &raw const ds_ai, &raw mut this.desc_set)
        };
        vk::vk_ok(r).map_err(|e| format!("vkAllocateDescriptorSets: {}", vk::vk_result_name(e)))?;

        let cp_ci = vk::VkCommandPoolCreateInfo {
            flags: vk::VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT
                | vk::VK_COMMAND_POOL_CREATE_TRANSIENT_BIT,
            queue_family_index: ctx.compute_qf,
            ..Default::default()
        };
        // SAFETY: `cp_ci` lives on stack.
        let r = unsafe {
            (ctx.dev_fn.create_command_pool)(ctx.device, &raw const cp_ci, null(), &raw mut this.cmd_pool)
        };
        vk::vk_ok(r).map_err(|e| format!("vkCreateCommandPool (compute): {}", vk::vk_result_name(e)))?;

        let cb_ai = vk::VkCommandBufferAllocateInfo {
            command_pool: this.cmd_pool,
            level: vk::VK_COMMAND_BUFFER_LEVEL_PRIMARY,
            command_buffer_count: 1,
            ..Default::default()
        };
        // SAFETY: `this.cmd_pool` is live.
        let r = unsafe {
            (ctx.dev_fn.allocate_command_buffers)(ctx.device, &raw const cb_ai, &raw mut this.cmd_buf)
        };
        vk::vk_ok(r).map_err(|e| format!("vkAllocateCommandBuffers (compute): {}", vk::vk_result_name(e)))?;

        let fence_ci = vk::VkFenceCreateInfo::default();
        // SAFETY: live device.
        let r = unsafe {
            (ctx.dev_fn.create_fence)(ctx.device, &raw const fence_ci, null(), &raw mut this.fence)
        };
        vk::vk_ok(r).map_err(|e| format!("vkCreateFence (compute): {}", vk::vk_result_name(e)))?;

        Ok(this)
    }

    /// Convert a decoded YCbCr picture in `session` into an exported zero-copy DMA-BUF
    /// frame in `output`, waiting on the compute fence before returning.
    pub fn convert_to_dmabuf(
        &mut self,
        session: &mut VideoSession,
        output: &mut OutputRing,
        req: &ConvertRequest,
    ) -> Result<DmaBufFrame, String> {
        let dst_w = req.dst_w.max(1);
        let dst_h = req.dst_h.max(1);

        let dst = output.begin_dmabuf(dst_w, dst_h).map_err(|err| match err {
            DmaBufAcquireErr::RingFull => "DMA-BUF output ring full".to_owned(),
            DmaBufAcquireErr::Fatal(reason) => reason,
        })?;

        if let Err(err) = self.execute_compute(session, req, dst_w, dst_h, dst) {
            output.abort_dmabuf();
            return Err(err);
        }

        output.commit_dmabuf()
    }

    fn execute_compute(
        &mut self,
        session: &mut VideoSession,
        req: &ConvertRequest,
        dst_w: u32,
        dst_h: u32,
        dst: super::output::ComputeDstTarget,
    ) -> Result<(), String> {
        let backed = session.backed_extent();
        let read = session.prepare_for_compute(req.target)?;

        let pipeline = match dst.shader_path {
            OutputShaderPath::FormatlessBgra => {
                self.shared.pipe_formatless.ok_or("formatless compute pipeline unavailable on this device")?
            }
            OutputShaderPath::Rgba8 => self.shared.pipe_rgba8,
        };

        let img_infos = [
            vk::VkDescriptorImageInfo {
                sampler: vk::VkSampler::NULL,
                image_view: read.y_view,
                image_layout: vk::VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
            },
            vk::VkDescriptorImageInfo {
                sampler: vk::VkSampler::NULL,
                image_view: read.uv_view,
                image_layout: vk::VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
            },
            vk::VkDescriptorImageInfo {
                sampler: vk::VkSampler::NULL,
                image_view: dst.storage_view,
                image_layout: vk::VK_IMAGE_LAYOUT_GENERAL,
            },
        ];
        let writes = [
            vk::VkWriteDescriptorSet {
                dst_set: self.desc_set,
                dst_binding: 0,
                descriptor_count: 1,
                descriptor_type: vk::VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                p_image_info: &raw const img_infos[0],
                ..Default::default()
            },
            vk::VkWriteDescriptorSet {
                dst_set: self.desc_set,
                dst_binding: 1,
                descriptor_count: 1,
                descriptor_type: vk::VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                p_image_info: &raw const img_infos[1],
                ..Default::default()
            },
            vk::VkWriteDescriptorSet {
                dst_set: self.desc_set,
                dst_binding: 2,
                descriptor_count: 1,
                descriptor_type: vk::VK_DESCRIPTOR_TYPE_STORAGE_IMAGE,
                p_image_info: &raw const img_infos[2],
                ..Default::default()
            },
        ];
        // SAFETY: `self.desc_set` is idle (prior compute fence waited); `writes` and `img_infos` live on stack.
        unsafe {
            (self.ctx.dev_fn.update_descriptor_sets)(
                self.ctx.device,
                writes.len() as u32,
                writes.as_ptr(),
                0,
                null(),
            );
        }

        let push = build_push(&PushParams {
            coded_w: backed.width,
            coded_h: backed.height,
            crop_x: req.crop_x,
            crop_y: req.crop_y,
            crop_w: req.crop_w,
            crop_h: req.crop_h,
            dst_w,
            dst_h,
            sub_x: req.sub_x,
            sub_y: req.sub_y,
            bit_depth: req.bit_depth,
            full_range: req.full_range,
            matrix: req.matrix,
            siting: req.siting,
            flip_y: req.flip_y,
            swap_rb: dst.swap_rb,
        });
        let push_bytes = push.to_bytes();

        // SAFETY: previous compute submission waited on `self.fence`, so `self.cmd_buf` is idle.
        let r = unsafe { (self.ctx.dev_fn.reset_command_buffer)(self.cmd_buf, 0) };
        vk::vk_ok(r).map_err(|e| format!("vkResetCommandBuffer (compute): {}", vk::vk_result_name(e)))?;
        let bi = vk::VkCommandBufferBeginInfo {
            flags: vk::VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
            ..Default::default()
        };
        // SAFETY: `self.cmd_buf` was just reset.
        let r = unsafe { (self.ctx.dev_fn.begin_command_buffer)(self.cmd_buf, &raw const bi) };
        vk::vk_ok(r).map_err(|e| format!("vkBeginCommandBuffer (compute): {}", vk::vk_result_name(e)))?;

        let mut pre_bars = [vk::VkImageMemoryBarrier2::default(); 3];
        let mut pre_n = 0usize;
        if let Some(acq) = read.acquire_barrier {
            pre_bars[pre_n] = acq;
            pre_n += 1;
        }
        if let Some(sc) = read.staging_copy {
            pre_bars[pre_n] = simple_image_barrier(
                sc.dst_image,
                vk::VK_PIPELINE_STAGE_2_NONE,
                vk::VK_ACCESS_2_NONE,
                vk::VK_PIPELINE_STAGE_2_COPY_BIT,
                vk::VK_ACCESS_2_TRANSFER_WRITE_BIT,
                vk::VK_IMAGE_LAYOUT_UNDEFINED,
                vk::VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                vk::VK_QUEUE_FAMILY_IGNORED,
                vk::VK_QUEUE_FAMILY_IGNORED,
            );
            pre_n += 1;
        }
        pre_bars[pre_n] = simple_image_barrier(
            dst.storage_image,
            vk::VK_PIPELINE_STAGE_2_NONE,
            vk::VK_ACCESS_2_NONE,
            vk::VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT,
            vk::VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT,
            vk::VK_IMAGE_LAYOUT_UNDEFINED,
            vk::VK_IMAGE_LAYOUT_GENERAL,
            vk::VK_QUEUE_FAMILY_IGNORED,
            vk::VK_QUEUE_FAMILY_IGNORED,
        );
        pre_n += 1;
        emit_image_barriers(&self.ctx, self.cmd_buf, &pre_bars[..pre_n]);

        if let Some(sc) = read.staging_copy {
            let mut regions = [vk::VkImageCopy::default(); 2];
            let reg_n = if sc.is_single_plane {
                regions[0] = plane_copy_region(
                    vk::VK_IMAGE_ASPECT_COLOR_BIT,
                    sc.src_layer,
                    sc.extent.width,
                    sc.extent.height,
                );
                1
            } else {
                regions[0] = plane_copy_region(
                    vk::VK_IMAGE_ASPECT_PLANE_0_BIT,
                    sc.src_layer,
                    sc.extent.width,
                    sc.extent.height,
                );
                regions[1] = plane_copy_region(
                    vk::VK_IMAGE_ASPECT_PLANE_1_BIT,
                    sc.src_layer,
                    sc.extent.width.div_ceil(sc.sub_x.max(1)),
                    sc.extent.height.div_ceil(sc.sub_y.max(1)),
                );
                2
            };
            // SAFETY: both images are in TRANSFER_SRC / TRANSFER_DST layouts with matching formats.
            unsafe {
                (self.ctx.dev_fn.cmd_copy_image)(
                    self.cmd_buf,
                    sc.src_image,
                    vk::VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                    sc.dst_image,
                    vk::VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    reg_n,
                    regions.as_ptr(),
                );
            }
            let ready_bar = simple_image_barrier(
                sc.dst_image,
                vk::VK_PIPELINE_STAGE_2_COPY_BIT,
                vk::VK_ACCESS_2_TRANSFER_WRITE_BIT,
                vk::VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT,
                vk::VK_ACCESS_2_SHADER_SAMPLED_READ_BIT,
                vk::VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                vk::VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                vk::VK_QUEUE_FAMILY_IGNORED,
                vk::VK_QUEUE_FAMILY_IGNORED,
            );
            emit_image_barriers(&self.ctx, self.cmd_buf, &[ready_bar]);
        }

        let (gx, gy) = dispatch_groups(dst_w, dst_h);
        // SAFETY: `self.cmd_buf` is recording; pipeline, layout, descriptor set, and push bytes are valid.
        unsafe {
            (self.ctx.dev_fn.cmd_bind_pipeline)(self.cmd_buf, vk::VK_PIPELINE_BIND_POINT_COMPUTE, pipeline);
            (self.ctx.dev_fn.cmd_bind_descriptor_sets)(
                self.cmd_buf,
                vk::VK_PIPELINE_BIND_POINT_COMPUTE,
                self.shared.pipe_layout,
                0,
                1,
                &raw const self.desc_set,
                0,
                null(),
            );
            (self.ctx.dev_fn.cmd_push_constants)(
                self.cmd_buf,
                self.shared.pipe_layout,
                vk::VK_SHADER_STAGE_COMPUTE_BIT,
                0,
                push_bytes.len() as u32,
                push_bytes.as_ptr().cast(),
            );
            (self.ctx.dev_fn.cmd_dispatch)(self.cmd_buf, gx, gy, 1);
        }

        let ext_qf = if self.ctx.ext.queue_family_foreign {
            vk::VK_QUEUE_FAMILY_FOREIGN_EXT
        } else {
            vk::VK_QUEUE_FAMILY_EXTERNAL
        };

        match dst.post_op {
            ComputePostOp::DmaBufDirectRelease => {
                let mut bars = [vk::VkImageMemoryBarrier2::default(); 2];
                let mut n = 0usize;
                bars[n] = simple_image_barrier(
                    dst.storage_image,
                    vk::VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT,
                    vk::VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT,
                    vk::VK_PIPELINE_STAGE_2_NONE,
                    vk::VK_ACCESS_2_NONE,
                    vk::VK_IMAGE_LAYOUT_GENERAL,
                    vk::VK_IMAGE_LAYOUT_GENERAL,
                    self.ctx.compute_qf,
                    ext_qf,
                );
                n += 1;
                if let Some(rel) = read.release_barrier {
                    bars[n] = rel;
                    n += 1;
                }
                emit_image_barriers(&self.ctx, self.cmd_buf, &bars[..n]);
            }
            ComputePostOp::DmaBufCopyAndRelease { dmabuf_image } => {
                let mut bars = [vk::VkImageMemoryBarrier2::default(); 3];
                let mut n = 0usize;
                bars[n] = simple_image_barrier(
                    dst.storage_image,
                    vk::VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT,
                    vk::VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT,
                    vk::VK_PIPELINE_STAGE_2_COPY_BIT,
                    vk::VK_ACCESS_2_TRANSFER_READ_BIT,
                    vk::VK_IMAGE_LAYOUT_GENERAL,
                    vk::VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                    vk::VK_QUEUE_FAMILY_IGNORED,
                    vk::VK_QUEUE_FAMILY_IGNORED,
                );
                n += 1;
                bars[n] = simple_image_barrier(
                    dmabuf_image,
                    vk::VK_PIPELINE_STAGE_2_NONE,
                    vk::VK_ACCESS_2_NONE,
                    vk::VK_PIPELINE_STAGE_2_COPY_BIT,
                    vk::VK_ACCESS_2_TRANSFER_WRITE_BIT,
                    vk::VK_IMAGE_LAYOUT_UNDEFINED,
                    vk::VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    vk::VK_QUEUE_FAMILY_IGNORED,
                    vk::VK_QUEUE_FAMILY_IGNORED,
                );
                n += 1;
                if let Some(rel) = read.release_barrier {
                    bars[n] = rel;
                    n += 1;
                }
                emit_image_barriers(&self.ctx, self.cmd_buf, &bars[..n]);

                let region = plane_copy_region(vk::VK_IMAGE_ASPECT_COLOR_BIT, 0, dst_w, dst_h);
                // SAFETY: both images are 32bpp size-compatible and in TRANSFER_SRC / TRANSFER_DST layouts.
                unsafe {
                    (self.ctx.dev_fn.cmd_copy_image)(
                        self.cmd_buf,
                        dst.storage_image,
                        vk::VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                        dmabuf_image,
                        vk::VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                        1,
                        &raw const region,
                    );
                }

                let ext_rel = simple_image_barrier(
                    dmabuf_image,
                    vk::VK_PIPELINE_STAGE_2_COPY_BIT,
                    vk::VK_ACCESS_2_TRANSFER_WRITE_BIT,
                    vk::VK_PIPELINE_STAGE_2_NONE,
                    vk::VK_ACCESS_2_NONE,
                    vk::VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    vk::VK_IMAGE_LAYOUT_GENERAL,
                    self.ctx.compute_qf,
                    ext_qf,
                );
                emit_image_barriers(&self.ctx, self.cmd_buf, &[ext_rel]);
            }
        }

        // SAFETY: `self.cmd_buf` is in recording state.
        let r = unsafe { (self.ctx.dev_fn.end_command_buffer)(self.cmd_buf) };
        vk::vk_ok(r).map_err(|e| format!("vkEndCommandBuffer (compute): {}", vk::vk_result_name(e)))?;

        // SAFETY: `self.fence` is idle.
        let r = unsafe { (self.ctx.dev_fn.reset_fences)(self.ctx.device, 1, &raw const self.fence) };
        vk::vk_ok(r).map_err(|e| format!("vkResetFences (compute): {}", vk::vk_result_name(e)))?;

        let cb_info = vk::VkCommandBufferSubmitInfo { command_buffer: self.cmd_buf, ..Default::default() };
        let submit = vk::VkSubmitInfo2 {
            command_buffer_info_count: 1,
            p_command_buffer_infos: &raw const cb_info,
            ..Default::default()
        };
        // SAFETY: `self.cmd_buf` is executable on `compute_qf` and `self.fence` is unsignaled.
        let r = unsafe { self.ctx.submit_compute_queue(&submit, self.fence) };
        vk::vk_ok(r).map_err(|e| format!("vkQueueSubmit2 (compute): {}", vk::vk_result_name(e)))?;

        // SAFETY: `self.fence` was just submitted on `compute_queue`.
        let r = unsafe {
            (self.ctx.dev_fn.wait_for_fences)(
                self.ctx.device,
                1,
                &raw const self.fence,
                vk::VK_TRUE,
                FENCE_TIMEOUT_NS,
            )
        };
        vk::vk_ok(r).map_err(|e| format!("vkWaitForFences (compute): {}", vk::vk_result_name(e)))
    }
}

impl Drop for ComputePipeline {
    fn drop(&mut self) {
        self.ctx.wait_compute_queue_idle();
        // SAFETY: compute queue is idle and per-stream handles belong to `self.ctx.device`.
        // Shared immutable compute objects are destroyed when the final `Arc<VkContext>` drops.
        unsafe {
            if !self.fence.is_null() {
                (self.ctx.dev_fn.destroy_fence)(self.ctx.device, self.fence, null());
            }
            if !self.cmd_pool.is_null() {
                (self.ctx.dev_fn.destroy_command_pool)(self.ctx.device, self.cmd_pool, null());
            }
            if !self.desc_pool.is_null() {
                (self.ctx.dev_fn.destroy_descriptor_pool)(self.ctx.device, self.desc_pool, null());
            }
        }
    }
}

struct SharedComputeGuard<'a> {
    ctx: &'a VkContext,
    sampler: vk::VkSampler,
    set_layout: vk::VkDescriptorSetLayout,
    pipe_layout: vk::VkPipelineLayout,
    pipe_rgba8: vk::VkPipeline,
    pipe_formatless: Option<vk::VkPipeline>,
}

impl Drop for SharedComputeGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: destroys only partially-created handles if initialization returned early.
        unsafe {
            if let Some(p) = self.pipe_formatless.take()
                && !p.is_null()
            {
                (self.ctx.dev_fn.destroy_pipeline)(self.ctx.device, p, null());
            }
            if !self.pipe_rgba8.is_null() {
                (self.ctx.dev_fn.destroy_pipeline)(self.ctx.device, self.pipe_rgba8, null());
            }
            if !self.pipe_layout.is_null() {
                (self.ctx.dev_fn.destroy_pipeline_layout)(self.ctx.device, self.pipe_layout, null());
            }
            if !self.set_layout.is_null() {
                (self.ctx.dev_fn.destroy_descriptor_set_layout)(self.ctx.device, self.set_layout, null());
            }
            if !self.sampler.is_null() {
                (self.ctx.dev_fn.destroy_sampler)(self.ctx.device, self.sampler, null());
            }
        }
    }
}

fn create_shared_compute_objects(ctx: &VkContext) -> Result<SharedComputeObjects, String> {
    let mut guard = SharedComputeGuard {
        ctx,
        sampler: vk::VkSampler::NULL,
        set_layout: vk::VkDescriptorSetLayout::NULL,
        pipe_layout: vk::VkPipelineLayout::NULL,
        pipe_rgba8: vk::VkPipeline::NULL,
        pipe_formatless: None,
    };

    let samp_ci = vk::VkSamplerCreateInfo {
        mag_filter: vk::VK_FILTER_LINEAR,
        min_filter: vk::VK_FILTER_LINEAR,
        mipmap_mode: vk::VK_SAMPLER_MIPMAP_MODE_NEAREST,
        address_mode_u: vk::VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
        address_mode_v: vk::VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
        address_mode_w: vk::VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
        max_lod: 0.0,
        border_color: vk::VK_BORDER_COLOR_FLOAT_TRANSPARENT_BLACK,
        unnormalized_coordinates: vk::VK_FALSE,
        ..Default::default()
    };
    // SAFETY: `ctx.device` is live and `samp_ci` lives on stack.
    let r = unsafe {
        (ctx.dev_fn.create_sampler)(ctx.device, &raw const samp_ci, null(), &raw mut guard.sampler)
    };
    vk::vk_ok(r).map_err(|e| format!("vkCreateSampler: {}", vk::vk_result_name(e)))?;

    let bindings = [
        vk::VkDescriptorSetLayoutBinding {
            binding: 0,
            descriptor_type: vk::VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
            descriptor_count: 1,
            stage_flags: vk::VK_SHADER_STAGE_COMPUTE_BIT,
            p_immutable_samplers: &raw const guard.sampler,
        },
        vk::VkDescriptorSetLayoutBinding {
            binding: 1,
            descriptor_type: vk::VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
            descriptor_count: 1,
            stage_flags: vk::VK_SHADER_STAGE_COMPUTE_BIT,
            p_immutable_samplers: &raw const guard.sampler,
        },
        vk::VkDescriptorSetLayoutBinding {
            binding: 2,
            descriptor_type: vk::VK_DESCRIPTOR_TYPE_STORAGE_IMAGE,
            descriptor_count: 1,
            stage_flags: vk::VK_SHADER_STAGE_COMPUTE_BIT,
            p_immutable_samplers: null(),
        },
    ];
    let dsl_ci = vk::VkDescriptorSetLayoutCreateInfo {
        binding_count: bindings.len() as u32,
        p_bindings: bindings.as_ptr(),
        ..Default::default()
    };
    // SAFETY: `dsl_ci` and `bindings` live on stack; `guard.sampler` is live.
    let r = unsafe {
        (ctx.dev_fn.create_descriptor_set_layout)(
            ctx.device,
            &raw const dsl_ci,
            null(),
            &raw mut guard.set_layout,
        )
    };
    vk::vk_ok(r).map_err(|e| format!("vkCreateDescriptorSetLayout: {}", vk::vk_result_name(e)))?;

    let push_range =
        vk::VkPushConstantRange { stage_flags: vk::VK_SHADER_STAGE_COMPUTE_BIT, offset: 0, size: 128 };
    let pl_ci = vk::VkPipelineLayoutCreateInfo {
        set_layout_count: 1,
        p_set_layouts: &raw const guard.set_layout,
        push_constant_range_count: 1,
        p_push_constant_ranges: &raw const push_range,
        ..Default::default()
    };
    // SAFETY: `pl_ci`, `guard.set_layout`, and `push_range` are live.
    let r = unsafe {
        (ctx.dev_fn.create_pipeline_layout)(ctx.device, &raw const pl_ci, null(), &raw mut guard.pipe_layout)
    };
    vk::vk_ok(r).map_err(|e| format!("vkCreatePipelineLayout: {}", vk::vk_result_name(e)))?;

    guard.pipe_rgba8 = create_compute_pipeline(ctx, guard.pipe_layout, YUV_TO_RGB_RGBA8_SPV)?;
    if ctx.ext.storage_write_without_format {
        guard.pipe_formatless =
            Some(create_compute_pipeline(ctx, guard.pipe_layout, YUV_TO_RGB_FORMATLESS_SPV)?);
    }

    let out = SharedComputeObjects {
        sampler: guard.sampler,
        set_layout: guard.set_layout,
        pipe_layout: guard.pipe_layout,
        pipe_rgba8: guard.pipe_rgba8,
        pipe_formatless: guard.pipe_formatless,
    };
    // Disarm cleanup guard now that ownership transfers to `VkContext`.
    guard.pipe_formatless = None;
    guard.pipe_rgba8 = vk::VkPipeline::NULL;
    guard.pipe_layout = vk::VkPipelineLayout::NULL;
    guard.set_layout = vk::VkDescriptorSetLayout::NULL;
    guard.sampler = vk::VkSampler::NULL;
    Ok(out)
}

fn create_compute_pipeline(
    ctx: &VkContext,
    layout: vk::VkPipelineLayout,
    spv: &[u32],
) -> Result<vk::VkPipeline, String> {
    let sm_ci = vk::VkShaderModuleCreateInfo {
        code_size: std::mem::size_of_val(spv),
        p_code: spv.as_ptr(),
        ..Default::default()
    };
    let mut module = vk::VkShaderModule::NULL;
    // SAFETY: `spv` is aligned `u32` SPIR-V bytecode with exact byte length `code_size`.
    let r =
        unsafe { (ctx.dev_fn.create_shader_module)(ctx.device, &raw const sm_ci, null(), &raw mut module) };
    vk::vk_ok(r).map_err(|e| format!("vkCreateShaderModule: {}", vk::vk_result_name(e)))?;

    let cp_ci = vk::VkComputePipelineCreateInfo {
        stage: vk::VkPipelineShaderStageCreateInfo {
            stage: vk::VK_SHADER_STAGE_COMPUTE_BIT,
            module,
            p_name: c"main".as_ptr(),
            ..Default::default()
        },
        layout,
        ..Default::default()
    };
    let mut pipe = vk::VkPipeline::NULL;
    // SAFETY: `module` and `layout` are live; entry point `"main"` matches `yuv_to_rgb.comp`.
    let r = unsafe {
        (ctx.dev_fn.create_compute_pipelines)(
            ctx.device,
            vk::VkPipelineCache::NULL,
            1,
            &raw const cp_ci,
            null(),
            &raw mut pipe,
        )
    };
    // SAFETY: shader module is no longer needed once pipeline compilation finishes.
    unsafe { (ctx.dev_fn.destroy_shader_module)(ctx.device, module, null()) };
    vk::vk_ok(r).map_err(|e| format!("vkCreateComputePipelines: {}", vk::vk_result_name(e)))?;
    Ok(pipe)
}

#[allow(clippy::too_many_arguments)]
fn simple_image_barrier(
    image: vk::VkImage,
    src_stage: vk::VkFlags64,
    src_access: vk::VkFlags64,
    dst_stage: vk::VkFlags64,
    dst_access: vk::VkFlags64,
    old_layout: vk::VkImageLayout,
    new_layout: vk::VkImageLayout,
    src_qf: u32,
    dst_qf: u32,
) -> vk::VkImageMemoryBarrier2 {
    vk::VkImageMemoryBarrier2 {
        src_stage_mask: src_stage,
        src_access_mask: src_access,
        dst_stage_mask: dst_stage,
        dst_access_mask: dst_access,
        old_layout,
        new_layout,
        src_queue_family_index: src_qf,
        dst_queue_family_index: dst_qf,
        image,
        subresource_range: vk::VkImageSubresourceRange {
            aspect_mask: vk::VK_IMAGE_ASPECT_COLOR_BIT,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        },
        ..Default::default()
    }
}

fn emit_image_barriers(
    ctx: &VkContext,
    cmd_buf: vk::VkCommandBuffer,
    barriers: &[vk::VkImageMemoryBarrier2],
) {
    if barriers.is_empty() {
        return;
    }
    let dep = vk::VkDependencyInfo {
        image_memory_barrier_count: barriers.len() as u32,
        p_image_memory_barriers: barriers.as_ptr(),
        ..Default::default()
    };
    // SAFETY: `cmd_buf` is recording and `barriers` slice is live for the call.
    unsafe { (ctx.dev_fn.cmd_pipeline_barrier2)(cmd_buf, &raw const dep) };
}

fn plane_copy_region(aspect_mask: vk::VkFlags, src_layer: u32, width: u32, height: u32) -> vk::VkImageCopy {
    vk::VkImageCopy {
        src_subresource: vk::VkImageSubresourceLayers {
            aspect_mask,
            mip_level: 0,
            base_array_layer: src_layer,
            layer_count: 1,
        },
        src_offset: vk::VkOffset3D { x: 0, y: 0, z: 0 },
        dst_subresource: vk::VkImageSubresourceLayers {
            aspect_mask,
            mip_level: 0,
            base_array_layer: 0,
            layer_count: 1,
        },
        dst_offset: vk::VkOffset3D { x: 0, y: 0, z: 0 },
        extent: vk::VkExtent3D { width, height, depth: 1 },
    }
}
