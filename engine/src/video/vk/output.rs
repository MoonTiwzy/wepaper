//! Zero-copy DMA-BUF output ring (FIFO `VecDeque`) with DRM format-modifier
//! negotiation against EGL `GL_TEXTURE_2D` allowlists for Vulkan Video compute output.

use std::collections::VecDeque;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::ptr::null;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::gpu::{
    DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_INVALID, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_XBGR8888,
    DRM_FORMAT_XRGB8888, DmaBufDesc,
};
use crate::video::vk_sys as vk;

use super::device::VkContext;

/// Target number of DMA-BUF surfaces in steady state (double-buffered for paced conversion).
pub const RING_TARGET: usize = 2;
/// Hard cap on simultaneously compositor-held DMA-BUF surfaces (16 max DPB reorder
/// depth plus display/mailbox/preroll headroom; allocated lazily and trimmed to `FREE_KEEP`).
pub const MAX_OUT: usize = 20;
/// Maximum idle DMA-BUF surfaces retained in the FIFO ring before eviction
/// (paired with pace-before-convert so steady-state live DMA-BUFs stay at `<= 2-3`).
pub const FREE_KEEP: usize = 2;

/// Pure-CPU tracker collecting destroyed DMA-BUF `buffer_id`s so OpenGL texture caches
/// can promptly drop their imported `EGLImage`s without pinning freed `VkDeviceMemory`.
#[derive(Debug, Default)]
pub struct EvictedBufferTracker {
    ids: Vec<u64>,
}

impl EvictedBufferTracker {
    /// Record a destroyed DMA-BUF `buffer_id` (ignores `0` and duplicates).
    pub fn record(&mut self, buffer_id: u64) {
        if buffer_id != 0 && !self.ids.contains(&buffer_id) {
            self.ids.push(buffer_id);
        }
    }

    /// Drain all recorded evicted `buffer_id`s in eviction order.
    pub fn take(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.ids)
    }
}

static NEXT_BUFFER_ID: AtomicU64 = AtomicU64::new(1);

/// Allocate a process-wide monotonic non-zero DMA-BUF buffer identifier.
///
/// Never resets across resizes, idle trims, or Vulkan device recreations so
/// OpenGL `DmaBufTextureCache` entries never alias stale `VkDeviceMemory`.
pub fn next_buffer_id() -> u64 {
    let id = NEXT_BUFFER_ID.fetch_add(1, Ordering::Relaxed);
    if id == 0 { NEXT_BUFFER_ID.fetch_add(1, Ordering::Relaxed) } else { id }
}

/// Queried capability summary for one `(VkFormat, drm_format_modifier)` pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrmModCandidate {
    /// 64-bit DRM format modifier.
    pub modifier: u64,
    /// Memory plane count reported for this modifier (`1` required for single-plane export).
    pub plane_count: u32,
    /// `VkFormatFeatureFlags2` reported for this modifier.
    pub features2: vk::VkFlags64,
    /// Whether `STORAGE_BIT` + DMA-BUF export succeeded in format image queries.
    pub exportable_storage: bool,
    /// Whether `TRANSFER_DST_BIT` + DMA-BUF export succeeded in format image queries.
    pub exportable_transfer_dst: bool,
}

/// Which precompiled SPIR-V compute variant writes into the compute storage image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputShaderPath {
    /// `VK_FORMAT_B8G8R8A8_UNORM` + `YUV_TO_RGB_FORMATLESS_SPV` (`swap_rb = false`).
    FormatlessBgra,
    /// `VK_FORMAT_R8G8B8A8_UNORM` + `YUV_TO_RGB_RGBA8_SPV`.
    Rgba8,
}

/// Chosen DMA-BUF allocation and compute strategy for a given output size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DmaBufPlan {
    /// Vulkan image format of the exported DMA-BUF image.
    pub vk_format: vk::VkFormat,
    /// Matching Linux DRM FourCC (`XR24`, `AR24`, or `XB24`).
    pub drm_fourcc: u32,
    /// Precompiled compute shader variant to bind.
    pub shader_path: OutputShaderPath,
    /// `true`: compute writes directly to the exported DMA-BUF image (`STORAGE_BIT`).
    /// `false`: compute writes to an internal optimal `R8G8B8A8_UNORM` scratch image,
    /// then `vkCmdCopyImage` copies into the exported DMA-BUF image (`TRANSFER_DST_BIT`).
    pub direct_storage: bool,
    /// Whether to use `VK_EXT_image_drm_format_modifier` (`true`) or plain `LINEAR` tiling (`false`).
    pub uses_drm_mod_ext: bool,
    /// Non-empty modifier list passed in `VkImageDrmFormatModifierListCreateInfoEXT`.
    /// Never mixes `DRM_FORMAT_MOD_LINEAR (0)` with non-linear tiled modifiers.
    pub modifiers: Vec<u64>,
}

/// Pure-CPU DMA-BUF format and modifier selector.
///
/// When either `allowed_xr24` or `allowed_ar24` is non-empty, intersects strictly
/// against the non-empty allowlist(s) (preserving tiled-first order and never selecting
/// an excluded modifier). When both allowlists are empty, falls back to Vulkan's
/// tiled-first ranking across `B8G8R8A8_UNORM` (`XR24`) and `R8G8B8A8_UNORM` (`XB24`).
/// Never mixes `DRM_FORMAT_MOD_LINEAR (0)` with non-linear tiled modifiers.
pub fn select_dmabuf_plan(
    bgra_cands: &[DrmModCandidate],
    rgba_cands: &[DrmModCandidate],
    can_write_without_format: bool,
    allowed_xr24: &[u64],
    allowed_ar24: &[u64],
) -> Option<DmaBufPlan> {
    let matches_cand = |c: &DrmModCandidate, require_storage: bool, require_write_no_fmt: bool| -> bool {
        if c.plane_count != 1 || c.modifier == DRM_FORMAT_MOD_INVALID {
            return false;
        }
        if require_storage {
            let feat_ok = (c.features2 & vk::VK_FORMAT_FEATURE_2_STORAGE_IMAGE_BIT) != 0
                && (!require_write_no_fmt
                    || (c.features2 & vk::VK_FORMAT_FEATURE_2_STORAGE_WRITE_WITHOUT_FORMAT_BIT) != 0);
            c.exportable_storage && feat_ok
        } else {
            c.exportable_transfer_dst && (c.features2 & vk::VK_FORMAT_FEATURE_2_TRANSFER_DST_BIT) != 0
        }
    };

    let has_allowlist = !allowed_xr24.is_empty() || !allowed_ar24.is_empty();
    if has_allowlist {
        let collect_allowed = |cands: &[DrmModCandidate],
                               allow: &[u64],
                               require_storage: bool,
                               require_write_no_fmt: bool,
                               non_linear_only: bool|
         -> Vec<u64> {
            let mut out = Vec::new();
            for &m in allow {
                if m == DRM_FORMAT_MOD_INVALID {
                    continue;
                }
                if non_linear_only {
                    if m == DRM_FORMAT_MOD_LINEAR {
                        continue;
                    }
                } else if m != DRM_FORMAT_MOD_LINEAR {
                    continue;
                }
                if cands
                    .iter()
                    .any(|c| c.modifier == m && matches_cand(c, require_storage, require_write_no_fmt))
                    && !out.contains(&m)
                {
                    out.push(m);
                }
            }
            out
        };

        // Pass 0: non-linear tiled modifiers only. Pass 1: LINEAR (0) only when allowed.
        for non_linear_only in [true, false] {
            if can_write_without_format {
                for (fourcc, allow) in
                    [(DRM_FORMAT_XRGB8888, allowed_xr24), (DRM_FORMAT_ARGB8888, allowed_ar24)]
                {
                    if allow.is_empty() {
                        continue;
                    }
                    let mods = collect_allowed(bgra_cands, allow, true, true, non_linear_only);
                    if !mods.is_empty() {
                        return Some(DmaBufPlan {
                            vk_format: vk::VK_FORMAT_B8G8R8A8_UNORM,
                            drm_fourcc: fourcc,
                            shader_path: OutputShaderPath::FormatlessBgra,
                            direct_storage: true,
                            uses_drm_mod_ext: true,
                            modifiers: mods,
                        });
                    }
                }
            }
            for (fourcc, allow) in [(DRM_FORMAT_XRGB8888, allowed_xr24), (DRM_FORMAT_ARGB8888, allowed_ar24)]
            {
                if allow.is_empty() {
                    continue;
                }
                let mods = collect_allowed(bgra_cands, allow, false, false, non_linear_only);
                if !mods.is_empty() {
                    return Some(DmaBufPlan {
                        vk_format: vk::VK_FORMAT_B8G8R8A8_UNORM,
                        drm_fourcc: fourcc,
                        shader_path: OutputShaderPath::Rgba8,
                        direct_storage: false,
                        uses_drm_mod_ext: true,
                        modifiers: mods,
                    });
                }
            }
        }
        return None;
    }

    let collect_unfiltered = |cands: &[DrmModCandidate],
                              require_storage: bool,
                              require_write_no_fmt: bool,
                              non_linear_only: bool|
     -> Vec<u64> {
        let mut out = Vec::new();
        for c in cands {
            if !matches_cand(c, require_storage, require_write_no_fmt) {
                continue;
            }
            if non_linear_only {
                if c.modifier == DRM_FORMAT_MOD_LINEAR {
                    continue;
                }
            } else if c.modifier != DRM_FORMAT_MOD_LINEAR {
                continue;
            }
            if !out.contains(&c.modifier) {
                out.push(c.modifier);
            }
        }
        out
    };

    for non_linear_only in [true, false] {
        if can_write_without_format {
            let mods = collect_unfiltered(bgra_cands, true, true, non_linear_only);
            if !mods.is_empty() {
                return Some(DmaBufPlan {
                    vk_format: vk::VK_FORMAT_B8G8R8A8_UNORM,
                    drm_fourcc: DRM_FORMAT_XRGB8888,
                    shader_path: OutputShaderPath::FormatlessBgra,
                    direct_storage: true,
                    uses_drm_mod_ext: true,
                    modifiers: mods,
                });
            }
        }
        let mods = collect_unfiltered(rgba_cands, true, false, non_linear_only);
        if !mods.is_empty() {
            return Some(DmaBufPlan {
                vk_format: vk::VK_FORMAT_R8G8B8A8_UNORM,
                drm_fourcc: DRM_FORMAT_XBGR8888,
                shader_path: OutputShaderPath::Rgba8,
                direct_storage: true,
                uses_drm_mod_ext: true,
                modifiers: mods,
            });
        }
        let mods = collect_unfiltered(bgra_cands, false, false, non_linear_only);
        if !mods.is_empty() {
            return Some(DmaBufPlan {
                vk_format: vk::VK_FORMAT_B8G8R8A8_UNORM,
                drm_fourcc: DRM_FORMAT_XRGB8888,
                shader_path: OutputShaderPath::Rgba8,
                direct_storage: false,
                uses_drm_mod_ext: true,
                modifiers: mods,
            });
        }
        let mods = collect_unfiltered(rgba_cands, false, false, non_linear_only);
        if !mods.is_empty() {
            return Some(DmaBufPlan {
                vk_format: vk::VK_FORMAT_R8G8B8A8_UNORM,
                drm_fourcc: DRM_FORMAT_XBGR8888,
                shader_path: OutputShaderPath::Rgba8,
                direct_storage: false,
                uses_drm_mod_ext: true,
                modifiers: mods,
            });
        }
    }
    None
}

/// Completed zero-copy DMA-BUF frame emitted by [`OutputRing::commit_dmabuf`].
pub struct DmaBufFrame {
    /// Single-plane DMA-BUF geometry, FourCC, modifier, and borrowed plane fd.
    pub desc: DmaBufDesc,
    /// Duplicated owned DMA-BUF file descriptor(s) backing `desc.planes`.
    pub owned_fds: Vec<OwnedFd>,
    /// Ring slot lease token to return via [`OutputRing::release`].
    pub token: u64,
}

/// Descriptor for [`super::compute::ComputePipeline`] describing where to write RGB pixels.
#[derive(Clone, Copy, Debug)]
pub struct ComputeDstTarget {
    /// Image view bound to shader binding 2 (`STORAGE_IMAGE`).
    pub storage_view: vk::VkImageView,
    /// Backing image of `storage_view` (transitions `UNDEFINED -> GENERAL`).
    pub storage_image: vk::VkImage,
    /// Which precompiled compute shader variant to bind.
    pub shader_path: OutputShaderPath,
    /// Whether the shader must swap R and B channels (`true` for Tier-2 `XR24`/`AR24`).
    pub swap_rb: bool,
    /// Post-compute destination step.
    pub post_op: ComputePostOp,
}

/// Post-compute barrier/copy action for a DMA-BUF destination image.
#[derive(Clone, Copy, Debug)]
pub enum ComputePostOp {
    /// Tier 1 DMA-BUF: release `storage_image` directly to `FOREIGN_EXT`/`EXTERNAL`.
    DmaBufDirectRelease,
    /// Tier 2 DMA-BUF: copy `storage_image -> dmabuf_image`, then release `dmabuf_image`.
    DmaBufCopyAndRelease {
        /// Exported DMA-BUF target image receiving the copy.
        dmabuf_image: vk::VkImage,
    },
}

/// Failure modes when acquiring a DMA-BUF output surface.
#[derive(Clone, Debug)]
pub enum DmaBufAcquireErr {
    /// All `MAX_OUT` surfaces are currently held by the compositor.
    RingFull,
    /// Export is unsupported or allocation failed.
    Fatal(String),
}

struct OutBuf {
    image: vk::VkImage,
    view: vk::VkImageView,
    mem: vk::VkDeviceMemory,
    mem_size: vk::VkDeviceSize,
    in_vram: bool,
    dmabuf_fd: OwnedFd,
    drm_fourcc: u32,
    modifier: u64,
    offset: u32,
    stride: u32,
    width: u32,
    height: u32,
    buffer_id: u64,
    token: u64,
}

impl OutBuf {
    fn destroy(&mut self, ctx: &VkContext) {
        // SAFETY: handles belong to `ctx.device` and compute queue work finished before destruction.
        unsafe {
            if !self.view.is_null() {
                (ctx.dev_fn.destroy_image_view)(ctx.device, self.view, null());
                self.view = vk::VkImageView::NULL;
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

struct Tier2Scratch {
    image: vk::VkImage,
    view: vk::VkImageView,
    mem: vk::VkDeviceMemory,
    mem_size: vk::VkDeviceSize,
    in_vram: bool,
    width: u32,
    height: u32,
}

impl Tier2Scratch {
    fn destroy(&mut self, ctx: &VkContext) {
        // SAFETY: handles belong to `ctx.device` and compute queue is idle.
        unsafe {
            if !self.view.is_null() {
                (ctx.dev_fn.destroy_image_view)(ctx.device, self.view, null());
                self.view = vk::VkImageView::NULL;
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

/// Manages the FIFO DMA-BUF output ring and optional Tier-2 optimal scratch image.
pub struct OutputRing {
    ctx: Arc<VkContext>,
    allowed_xr24: Vec<u64>,
    allowed_ar24: Vec<u64>,
    plan: Option<DmaBufPlan>,
    plan_size: (u32, u32),
    ring_size: (u32, u32),
    free: VecDeque<OutBuf>,
    held: Vec<OutBuf>,
    in_flight: Option<OutBuf>,
    next_token: u64,
    tier2_scratch: Option<Tier2Scratch>,
    evicted: EvictedBufferTracker,
}

// SAFETY: `OutputRing` owns its Vulkan handles and is accessed exclusively by its owning decoder.
unsafe impl Send for OutputRing {}

impl OutputRing {
    /// Create a DMA-BUF output ring constrained by EGL `GL_TEXTURE_2D`-compatible modifier
    /// allowlists for `XR24` and `AR24`.
    pub fn new(
        ctx: Arc<VkContext>,
        allowed_modifiers_xr24: Vec<u64>,
        allowed_modifiers_ar24: Vec<u64>,
    ) -> Self {
        Self {
            ctx,
            allowed_xr24: allowed_modifiers_xr24,
            allowed_ar24: allowed_modifiers_ar24,
            plan: None,
            plan_size: (0, 0),
            ring_size: (0, 0),
            free: VecDeque::with_capacity(RING_TARGET),
            held: Vec::with_capacity(RING_TARGET),
            in_flight: None,
            next_token: 1,
            tier2_scratch: None,
            evicted: EvictedBufferTracker::default(),
        }
    }

    /// Total `DEVICE_LOCAL` `VkDeviceMemory` bytes currently held by this output ring
    /// (free, held, and in-flight DMA-BUF surfaces plus any Tier-2 scratch image).
    pub fn vram_bytes(&self) -> u64 {
        let free_bytes: u64 = self.free.iter().filter(|b| b.in_vram).map(|b| b.mem_size).sum();
        let held_bytes: u64 = self.held.iter().filter(|b| b.in_vram).map(|b| b.mem_size).sum();
        let inflight_bytes: u64 = self.in_flight.as_ref().filter(|b| b.in_vram).map_or(0, |b| b.mem_size);
        let scratch_bytes: u64 = self.tier2_scratch.as_ref().filter(|s| s.in_vram).map_or(0, |s| s.mem_size);
        free_bytes.saturating_add(held_bytes).saturating_add(inflight_bytes).saturating_add(scratch_bytes)
    }

    /// Drain all DMA-BUF `buffer_id`s destroyed by this ring since the last call so callers
    /// can evict matching OpenGL `EGLImage` / texture cache entries promptly.
    pub fn take_evicted_buffers(&mut self) -> Vec<u64> {
        self.evicted.take()
    }

    /// Acquire a DMA-BUF compute target `(width, height)` from the FIFO ring (or allocate a new one).
    ///
    /// Call [`Self::commit_dmabuf`] after compute finishes, or [`Self::abort_dmabuf`] on error.
    pub fn begin_dmabuf(&mut self, width: u32, height: u32) -> Result<ComputeDstTarget, DmaBufAcquireErr> {
        if !self.ctx.supports_dmabuf_export() {
            return Err(DmaBufAcquireErr::Fatal(
                "Vulkan device lacks DMA-BUF external memory export".to_owned(),
            ));
        }

        if self.ring_size != (width, height) {
            self.clear_free_dmabufs();
            if let Some(mut sc) = self.tier2_scratch.take() {
                sc.destroy(&self.ctx);
            }
            self.ring_size = (width, height);
        }

        if self.plan.is_none() || self.plan_size != (width, height) {
            let p = query_dmabuf_plan(&self.ctx, width, height, &self.allowed_xr24, &self.allowed_ar24)
                .map_err(DmaBufAcquireErr::Fatal)?;
            self.plan = Some(p);
            self.plan_size = (width, height);
        }
        let plan = self.plan.as_ref().unwrap().clone();

        let buf = if let Some(b) = self.free.pop_front() {
            b
        } else if self.held.len() < MAX_OUT {
            alloc_out_buf(&self.ctx, &plan, width, height, next_buffer_id())
                .map_err(DmaBufAcquireErr::Fatal)?
        } else {
            return Err(DmaBufAcquireErr::RingFull);
        };

        let target = if plan.direct_storage {
            ComputeDstTarget {
                storage_view: buf.view,
                storage_image: buf.image,
                shader_path: plan.shader_path,
                swap_rb: false,
                post_op: ComputePostOp::DmaBufDirectRelease,
            }
        } else {
            let dmabuf_image = buf.image;
            let sc = match self.ensure_tier2_scratch(width, height) {
                Ok(s) => s,
                Err(e) => {
                    destroy_out_buf(&self.ctx, &mut self.evicted, buf);
                    return Err(DmaBufAcquireErr::Fatal(e));
                }
            };
            ComputeDstTarget {
                storage_view: sc.view,
                storage_image: sc.image,
                shader_path: OutputShaderPath::Rgba8,
                swap_rb: plan.drm_fourcc == DRM_FORMAT_XRGB8888 || plan.drm_fourcc == DRM_FORMAT_ARGB8888,
                post_op: ComputePostOp::DmaBufCopyAndRelease { dmabuf_image },
            }
        };

        if let Some(prev) = self.in_flight.replace(buf) {
            destroy_out_buf(&self.ctx, &mut self.evicted, prev);
        }
        Ok(target)
    }

    /// Commit the in-flight DMA-BUF surface to `held`, duplicating its fd into an owned
    /// [`DmaBufFrame`] so the caller owns an independent `OwnedFd` while displayed.
    pub fn commit_dmabuf(&mut self) -> Result<DmaBufFrame, String> {
        let mut buf = self.in_flight.take().ok_or("commit_dmabuf called with no in-flight buffer")?;
        let dup_fd = match buf.dmabuf_fd.try_clone() {
            Ok(fd) => fd,
            Err(err) => {
                self.in_flight = Some(buf);
                self.abort_dmabuf();
                return Err(format!("dup DMA-BUF fd: {err}"));
            }
        };
        let token = self.next_token;
        self.next_token = self.next_token.wrapping_add(1).max(1);
        buf.token = token;
        let desc = DmaBufDesc::single_plane(
            buf.buffer_id,
            buf.width,
            buf.height,
            buf.drm_fourcc,
            buf.modifier,
            dup_fd.as_raw_fd(),
            buf.offset,
            buf.stride,
        );
        self.held.push(buf);
        Ok(DmaBufFrame { desc, owned_fds: vec![dup_fd], token })
    }

    /// Return an uncommitted in-flight DMA-BUF back to the free queue on compute failure.
    pub fn abort_dmabuf(&mut self) {
        if let Some(mut buf) = self.in_flight.take() {
            if (buf.width, buf.height) == self.ring_size && self.free.len() < FREE_KEEP {
                buf.token = 0;
                self.free.push_back(buf);
            } else {
                destroy_out_buf(&self.ctx, &mut self.evicted, buf);
            }
        }
    }

    /// Release a compositor-held DMA-BUF token back into the FIFO free ring (or free it
    /// if resized or above `FREE_KEEP`).
    pub fn release(&mut self, token: u64) {
        if token == 0 {
            return;
        }
        let Some(pos) = self.held.iter().position(|b| b.token == token) else {
            return;
        };
        let mut buf = self.held.swap_remove(pos);
        buf.token = 0;
        if (buf.width, buf.height) == self.ring_size && self.free.len() < FREE_KEEP {
            self.free.push_back(buf);
        } else {
            destroy_out_buf(&self.ctx, &mut self.evicted, buf);
        }
    }

    /// Soft idle trim: free all idle ring buffers and Tier-2 scratch while keeping
    /// compositor-held DMA-BUFs intact.
    pub fn trim_free(&mut self) {
        self.clear_free_dmabufs();
        if let Some(mut sc) = self.tier2_scratch.take() {
            sc.destroy(&self.ctx);
        }
    }

    /// Full teardown: destroy all free, in-flight, and held surfaces.
    pub fn teardown_all(&mut self) {
        self.trim_free();
        if let Some(inflight) = self.in_flight.take() {
            destroy_out_buf(&self.ctx, &mut self.evicted, inflight);
        }
        for b in self.held.drain(..) {
            destroy_out_buf(&self.ctx, &mut self.evicted, b);
        }
        self.plan = None;
        self.plan_size = (0, 0);
        self.ring_size = (0, 0);
    }

    fn clear_free_dmabufs(&mut self) {
        while let Some(b) = self.free.pop_front() {
            destroy_out_buf(&self.ctx, &mut self.evicted, b);
        }
    }

    fn ensure_tier2_scratch(&mut self, width: u32, height: u32) -> Result<&Tier2Scratch, String> {
        let need_alloc = self.tier2_scratch.as_ref().is_none_or(|s| s.width != width || s.height != height);
        if need_alloc {
            if let Some(mut old) = self.tier2_scratch.take() {
                old.destroy(&self.ctx);
            }
            self.tier2_scratch = Some(alloc_tier2_scratch(&self.ctx, width, height)?);
        }
        Ok(self.tier2_scratch.as_ref().unwrap())
    }
}

impl Drop for OutputRing {
    fn drop(&mut self) {
        self.ctx.wait_compute_queue_idle();
        self.teardown_all();
    }
}

fn destroy_out_buf(ctx: &VkContext, evicted: &mut EvictedBufferTracker, mut buf: OutBuf) {
    evicted.record(buf.buffer_id);
    buf.destroy(ctx);
}

fn query_dmabuf_plan(
    ctx: &VkContext,
    width: u32,
    height: u32,
    allowed_xr24: &[u64],
    allowed_ar24: &[u64],
) -> Result<DmaBufPlan, String> {
    if ctx.ext.image_drm_format_modifier && ctx.dev_fn.get_image_drm_format_modifier_properties_ext.is_some()
    {
        let bgra_cands = probe_format_modifiers(ctx, vk::VK_FORMAT_B8G8R8A8_UNORM, width, height);
        let rgba_cands = if allowed_xr24.is_empty() && allowed_ar24.is_empty() {
            probe_format_modifiers(ctx, vk::VK_FORMAT_R8G8B8A8_UNORM, width, height)
        } else {
            Vec::new()
        };
        if let Some(plan) = select_dmabuf_plan(
            &bgra_cands,
            &rgba_cands,
            ctx.ext.storage_write_without_format,
            allowed_xr24,
            allowed_ar24,
        ) {
            return Ok(plan);
        }
        return Err("no exportable single-plane DRM format modifier for DMA-BUF output".to_owned());
    }

    // Fallback when VK_EXT_image_drm_format_modifier is unavailable: try plain LINEAR tiling.
    let has_allowlist = !allowed_xr24.is_empty() || !allowed_ar24.is_empty();
    let linear_candidates: Vec<(vk::VkFormat, u32, OutputShaderPath, bool)> = if has_allowlist {
        let mut list = Vec::new();
        if allowed_xr24.contains(&DRM_FORMAT_MOD_LINEAR) {
            list.push((
                vk::VK_FORMAT_B8G8R8A8_UNORM,
                DRM_FORMAT_XRGB8888,
                OutputShaderPath::FormatlessBgra,
                ctx.ext.storage_write_without_format,
            ));
        }
        if allowed_ar24.contains(&DRM_FORMAT_MOD_LINEAR) {
            list.push((
                vk::VK_FORMAT_B8G8R8A8_UNORM,
                DRM_FORMAT_ARGB8888,
                OutputShaderPath::FormatlessBgra,
                ctx.ext.storage_write_without_format,
            ));
        }
        if list.is_empty() {
            return Err("VK_EXT_image_drm_format_modifier unsupported and LINEAR disallowed".to_owned());
        }
        list
    } else {
        vec![
            (
                vk::VK_FORMAT_B8G8R8A8_UNORM,
                DRM_FORMAT_XRGB8888,
                OutputShaderPath::FormatlessBgra,
                ctx.ext.storage_write_without_format,
            ),
            (vk::VK_FORMAT_R8G8B8A8_UNORM, DRM_FORMAT_XBGR8888, OutputShaderPath::Rgba8, true),
        ]
    };

    for (fmt, fourcc, path, storage_ok) in linear_candidates {
        if storage_ok && probe_linear_exportable(ctx, fmt, vk::VK_IMAGE_USAGE_STORAGE_BIT, width, height) {
            return Ok(DmaBufPlan {
                vk_format: fmt,
                drm_fourcc: fourcc,
                shader_path: path,
                direct_storage: true,
                uses_drm_mod_ext: false,
                modifiers: vec![DRM_FORMAT_MOD_LINEAR],
            });
        }
        if probe_linear_exportable(ctx, fmt, vk::VK_IMAGE_USAGE_TRANSFER_DST_BIT, width, height) {
            return Ok(DmaBufPlan {
                vk_format: fmt,
                drm_fourcc: fourcc,
                shader_path: OutputShaderPath::Rgba8,
                direct_storage: false,
                uses_drm_mod_ext: false,
                modifiers: vec![DRM_FORMAT_MOD_LINEAR],
            });
        }
    }
    Err("no exportable DMA-BUF format available on Vulkan device".to_owned())
}

fn probe_format_modifiers(
    ctx: &VkContext,
    format: vk::VkFormat,
    width: u32,
    height: u32,
) -> Vec<DrmModCandidate> {
    let mut list2 = vk::VkDrmFormatModifierPropertiesList2EXT::default();
    let mut fp2 = vk::VkFormatProperties2 { p_next: (&raw mut list2).cast(), ..Default::default() };
    // SAFETY: `fp2 -> list2` lives on stack; `VK_EXT_image_drm_format_modifier` is enabled.
    unsafe { (ctx.inst_fn.get_physical_device_format_properties2)(ctx.phys, format, &raw mut fp2) };

    let mut raw: Vec<(u64, u32, vk::VkFlags64)> = Vec::new();
    if list2.drm_format_modifier_count > 0 {
        let mut props =
            vec![vk::VkDrmFormatModifierProperties2EXT::default(); list2.drm_format_modifier_count as usize];
        list2.p_drm_format_modifier_properties = props.as_mut_ptr();
        let mut fp2_fill = vk::VkFormatProperties2 { p_next: (&raw mut list2).cast(), ..Default::default() };
        // SAFETY: `props` has length `drm_format_modifier_count`; `fp2_fill -> list2` is fresh on stack.
        unsafe { (ctx.inst_fn.get_physical_device_format_properties2)(ctx.phys, format, &raw mut fp2_fill) };
        for p in props {
            raw.push((
                p.drm_format_modifier,
                p.drm_format_modifier_plane_count,
                p.drm_format_modifier_tiling_features,
            ));
        }
    } else {
        let mut list1 = vk::VkDrmFormatModifierPropertiesListEXT::default();
        let mut fp2_v1 = vk::VkFormatProperties2 { p_next: (&raw mut list1).cast(), ..Default::default() };
        // SAFETY: `fp2_v1 -> list1` lives on stack.
        unsafe { (ctx.inst_fn.get_physical_device_format_properties2)(ctx.phys, format, &raw mut fp2_v1) };
        if list1.drm_format_modifier_count > 0 {
            let mut props = vec![
                vk::VkDrmFormatModifierPropertiesEXT::default();
                list1.drm_format_modifier_count as usize
            ];
            list1.p_drm_format_modifier_properties = props.as_mut_ptr();
            let mut fp2_v1_fill =
                vk::VkFormatProperties2 { p_next: (&raw mut list1).cast(), ..Default::default() };
            // SAFETY: `props` has length `drm_format_modifier_count`; `fp2_v1_fill -> list1` is fresh on stack.
            unsafe {
                (ctx.inst_fn.get_physical_device_format_properties2)(ctx.phys, format, &raw mut fp2_v1_fill);
            }
            for p in props {
                raw.push((
                    p.drm_format_modifier,
                    p.drm_format_modifier_plane_count,
                    u64::from(p.drm_format_modifier_tiling_features),
                ));
            }
        }
    }

    let mut out = Vec::with_capacity(raw.len());
    for (modifier, plane_count, features2) in raw {
        if plane_count != 1 {
            continue;
        }
        let exportable_storage = (features2 & vk::VK_FORMAT_FEATURE_2_STORAGE_IMAGE_BIT) != 0
            && probe_mod_exportable(ctx, format, modifier, vk::VK_IMAGE_USAGE_STORAGE_BIT, width, height);
        let exportable_transfer_dst = (features2 & vk::VK_FORMAT_FEATURE_2_TRANSFER_DST_BIT) != 0
            && probe_mod_exportable(
                ctx,
                format,
                modifier,
                vk::VK_IMAGE_USAGE_TRANSFER_DST_BIT,
                width,
                height,
            );
        out.push(DrmModCandidate {
            modifier,
            plane_count,
            features2,
            exportable_storage,
            exportable_transfer_dst,
        });
    }
    out
}

fn probe_mod_exportable(
    ctx: &VkContext,
    format: vk::VkFormat,
    modifier: u64,
    usage: vk::VkFlags,
    width: u32,
    height: u32,
) -> bool {
    let ext_info = vk::VkPhysicalDeviceExternalImageFormatInfo {
        handle_type: vk::VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT,
        ..Default::default()
    };
    let mod_info = vk::VkPhysicalDeviceImageDrmFormatModifierInfoEXT {
        p_next: (&raw const ext_info).cast(),
        drm_format_modifier: modifier,
        sharing_mode: vk::VK_SHARING_MODE_EXCLUSIVE,
        ..Default::default()
    };
    let info = vk::VkPhysicalDeviceImageFormatInfo2 {
        p_next: (&raw const mod_info).cast(),
        format,
        ty: vk::VK_IMAGE_TYPE_2D,
        tiling: vk::VK_IMAGE_TILING_DRM_FORMAT_MODIFIER_EXT,
        usage,
        ..Default::default()
    };
    let mut ext_props = vk::VkExternalImageFormatProperties::default();
    let mut props =
        vk::VkImageFormatProperties2 { p_next: (&raw mut ext_props).cast(), ..Default::default() };
    // SAFETY: `info -> mod_info -> ext_info` and `props -> ext_props` live on stack.
    let r = unsafe {
        (ctx.inst_fn.get_physical_device_image_format_properties2)(ctx.phys, &raw const info, &raw mut props)
    };
    r == vk::VK_SUCCESS
        && props.image_format_properties.max_extent.width >= width
        && props.image_format_properties.max_extent.height >= height
        && (ext_props.external_memory_properties.external_memory_features
            & vk::VK_EXTERNAL_MEMORY_FEATURE_EXPORTABLE_BIT)
            != 0
        && (ext_props.external_memory_properties.compatible_handle_types
            & vk::VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT)
            != 0
}

fn probe_linear_exportable(
    ctx: &VkContext,
    format: vk::VkFormat,
    usage: vk::VkFlags,
    width: u32,
    height: u32,
) -> bool {
    let ext_info = vk::VkPhysicalDeviceExternalImageFormatInfo {
        handle_type: vk::VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT,
        ..Default::default()
    };
    let info = vk::VkPhysicalDeviceImageFormatInfo2 {
        p_next: (&raw const ext_info).cast(),
        format,
        ty: vk::VK_IMAGE_TYPE_2D,
        tiling: vk::VK_IMAGE_TILING_LINEAR,
        usage,
        ..Default::default()
    };
    let mut ext_props = vk::VkExternalImageFormatProperties::default();
    let mut props =
        vk::VkImageFormatProperties2 { p_next: (&raw mut ext_props).cast(), ..Default::default() };
    // SAFETY: `info -> ext_info` and `props -> ext_props` live on stack.
    let r = unsafe {
        (ctx.inst_fn.get_physical_device_image_format_properties2)(ctx.phys, &raw const info, &raw mut props)
    };
    r == vk::VK_SUCCESS
        && props.image_format_properties.max_extent.width >= width
        && props.image_format_properties.max_extent.height >= height
        && (ext_props.external_memory_properties.external_memory_features
            & vk::VK_EXTERNAL_MEMORY_FEATURE_EXPORTABLE_BIT)
            != 0
}

fn alloc_out_buf(
    ctx: &VkContext,
    plan: &DmaBufPlan,
    width: u32,
    height: u32,
    buffer_id: u64,
) -> Result<OutBuf, String> {
    let get_mem_fd = ctx.dev_fn.get_memory_fd_khr.ok_or("missing vkGetMemoryFdKHR")?;

    let ext_img = vk::VkExternalMemoryImageCreateInfo {
        handle_types: vk::VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT,
        ..Default::default()
    };
    let mod_list = vk::VkImageDrmFormatModifierListCreateInfoEXT {
        p_next: (&raw const ext_img).cast(),
        drm_format_modifier_count: plan.modifiers.len() as u32,
        p_drm_format_modifiers: plan.modifiers.as_ptr(),
        ..Default::default()
    };
    let usage = if plan.direct_storage {
        vk::VK_IMAGE_USAGE_STORAGE_BIT
    } else {
        vk::VK_IMAGE_USAGE_TRANSFER_DST_BIT
    };
    let img_ci = vk::VkImageCreateInfo {
        p_next: if plan.uses_drm_mod_ext {
            (&raw const mod_list).cast()
        } else {
            (&raw const ext_img).cast()
        },
        image_type: vk::VK_IMAGE_TYPE_2D,
        format: plan.vk_format,
        extent: vk::VkExtent3D { width, height, depth: 1 },
        mip_levels: 1,
        array_layers: 1,
        samples: vk::VK_SAMPLE_COUNT_1_BIT,
        tiling: if plan.uses_drm_mod_ext {
            vk::VK_IMAGE_TILING_DRM_FORMAT_MODIFIER_EXT
        } else {
            vk::VK_IMAGE_TILING_LINEAR
        },
        usage,
        sharing_mode: vk::VK_SHARING_MODE_EXCLUSIVE,
        initial_layout: vk::VK_IMAGE_LAYOUT_UNDEFINED,
        ..Default::default()
    };

    let mut image = vk::VkImage::NULL;
    // SAFETY: `img_ci` and chained structs live on stack.
    let r = unsafe { (ctx.dev_fn.create_image)(ctx.device, &raw const img_ci, null(), &raw mut image) };
    vk::vk_ok(r).map_err(|e| format!("vkCreateImage (dmabuf): {}", vk::vk_result_name(e)))?;

    let req_info = vk::VkImageMemoryRequirementsInfo2 { image, ..Default::default() };
    let mut req2 = vk::VkMemoryRequirements2::default();
    // SAFETY: `image` is live.
    unsafe { (ctx.dev_fn.get_image_memory_requirements2)(ctx.device, &raw const req_info, &raw mut req2) };

    let size = req2.memory_requirements.size.max(1);
    let Some(mem_type) = ctx.find_memory_type(
        req2.memory_requirements.memory_type_bits,
        0,
        vk::VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,
    ) else {
        // SAFETY: cleanup on failure.
        unsafe { (ctx.dev_fn.destroy_image)(ctx.device, image, null()) };
        return Err("no memory type for DMA-BUF output image".to_owned());
    };

    let in_vram = ctx.is_memory_device_local(mem_type);

    let export_ai = vk::VkExportMemoryAllocateInfo {
        handle_types: vk::VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT,
        ..Default::default()
    };
    let ded_ai = vk::VkMemoryDedicatedAllocateInfo {
        p_next: (&raw const export_ai).cast(),
        image,
        buffer: vk::VkBuffer::NULL,
        ..Default::default()
    };
    let alloc_ai = vk::VkMemoryAllocateInfo {
        p_next: (&raw const ded_ai).cast(),
        allocation_size: size,
        memory_type_index: mem_type,
        ..Default::default()
    };
    let mem = match ctx.alloc_memory(&alloc_ai) {
        Ok(m) => m,
        Err(err) => {
            // SAFETY: cleanup on failure.
            unsafe { (ctx.dev_fn.destroy_image)(ctx.device, image, null()) };
            return Err(err);
        }
    };

    // SAFETY: `image` and `mem` are live and unbound.
    let r = unsafe { (ctx.dev_fn.bind_image_memory)(ctx.device, image, mem, 0) };
    if let Err(e) = vk::vk_ok(r) {
        // SAFETY: cleanup on failure.
        unsafe { (ctx.dev_fn.destroy_image)(ctx.device, image, null()) };
        ctx.free_memory_with_vram(mem, size, in_vram);
        return Err(format!("vkBindImageMemory (dmabuf): {}", vk::vk_result_name(e)));
    }

    let modifier = if plan.uses_drm_mod_ext {
        let Some(get_mod) = ctx.dev_fn.get_image_drm_format_modifier_properties_ext else {
            // SAFETY: cleanup on missing extension entry point.
            unsafe { (ctx.dev_fn.destroy_image)(ctx.device, image, null()) };
            ctx.free_memory_with_vram(mem, size, in_vram);
            return Err("missing vkGetImageDrmFormatModifierPropertiesEXT".to_owned());
        };
        let mut mp = vk::VkImageDrmFormatModifierPropertiesEXT::default();
        // SAFETY: `image` is bound and created with `VK_IMAGE_TILING_DRM_FORMAT_MODIFIER_EXT`.
        let r = unsafe { get_mod(ctx.device, image, &raw mut mp) };
        if let Err(e) = vk::vk_ok(r) {
            // SAFETY: cleanup on failure.
            unsafe { (ctx.dev_fn.destroy_image)(ctx.device, image, null()) };
            ctx.free_memory_with_vram(mem, size, in_vram);
            return Err(format!("vkGetImageDrmFormatModifierPropertiesEXT: {}", vk::vk_result_name(e)));
        }
        mp.drm_format_modifier
    } else {
        DRM_FORMAT_MOD_LINEAR
    };

    let subres = vk::VkImageSubresource {
        aspect_mask: if plan.uses_drm_mod_ext {
            vk::VK_IMAGE_ASPECT_MEMORY_PLANE_0_BIT_EXT
        } else {
            vk::VK_IMAGE_ASPECT_COLOR_BIT
        },
        mip_level: 0,
        array_layer: 0,
    };
    let mut layout = vk::VkSubresourceLayout::default();
    // SAFETY: `image` is bound; `subres` aspect matches tiling mode.
    unsafe {
        (ctx.dev_fn.get_image_subresource_layout)(ctx.device, image, &raw const subres, &raw mut layout)
    };

    let offset = u32::try_from(layout.offset).unwrap_or(0);
    let stride = u32::try_from(layout.row_pitch).unwrap_or(width * 4);

    let fd_info = vk::VkMemoryGetFdInfoKHR {
        memory: mem,
        handle_type: vk::VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT,
        ..Default::default()
    };
    let mut raw_fd: libc::c_int = -1;
    // SAFETY: `mem` was allocated with `VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT`.
    let r = unsafe { get_mem_fd(ctx.device, &raw const fd_info, &raw mut raw_fd) };
    if let Err(e) = vk::vk_ok(r) {
        // SAFETY: cleanup on failure.
        unsafe { (ctx.dev_fn.destroy_image)(ctx.device, image, null()) };
        ctx.free_memory_with_vram(mem, size, in_vram);
        return Err(format!("vkGetMemoryFdKHR: {}", vk::vk_result_name(e)));
    }
    if raw_fd < 0 {
        // SAFETY: cleanup on failure.
        unsafe { (ctx.dev_fn.destroy_image)(ctx.device, image, null()) };
        ctx.free_memory_with_vram(mem, size, in_vram);
        return Err("vkGetMemoryFdKHR returned negative fd".to_owned());
    }
    // SAFETY: `raw_fd` is a brand-new owned DMA-BUF file descriptor returned by Vulkan.
    let dmabuf_fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };

    let mut view = vk::VkImageView::NULL;
    if plan.direct_storage {
        let view_ci = vk::VkImageViewCreateInfo {
            image,
            view_type: vk::VK_IMAGE_VIEW_TYPE_2D,
            format: plan.vk_format,
            subresource_range: vk::VkImageSubresourceRange {
                aspect_mask: vk::VK_IMAGE_ASPECT_COLOR_BIT,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            },
            ..Default::default()
        };
        // SAFETY: `image` is bound and supports `STORAGE_BIT`.
        let r =
            unsafe { (ctx.dev_fn.create_image_view)(ctx.device, &raw const view_ci, null(), &raw mut view) };
        if let Err(e) = vk::vk_ok(r) {
            // SAFETY: cleanup on failure (`dmabuf_fd` drops automatically).
            unsafe { (ctx.dev_fn.destroy_image)(ctx.device, image, null()) };
            ctx.free_memory_with_vram(mem, size, in_vram);
            return Err(format!("vkCreateImageView (dmabuf): {}", vk::vk_result_name(e)));
        }
    }

    Ok(OutBuf {
        image,
        view,
        mem,
        mem_size: size,
        in_vram,
        dmabuf_fd,
        drm_fourcc: plan.drm_fourcc,
        modifier,
        offset,
        stride,
        width,
        height,
        buffer_id,
        token: 0,
    })
}

fn alloc_tier2_scratch(ctx: &VkContext, width: u32, height: u32) -> Result<Tier2Scratch, String> {
    let ci = vk::VkImageCreateInfo {
        image_type: vk::VK_IMAGE_TYPE_2D,
        format: vk::VK_FORMAT_R8G8B8A8_UNORM,
        extent: vk::VkExtent3D { width, height, depth: 1 },
        mip_levels: 1,
        array_layers: 1,
        samples: vk::VK_SAMPLE_COUNT_1_BIT,
        tiling: vk::VK_IMAGE_TILING_OPTIMAL,
        usage: vk::VK_IMAGE_USAGE_STORAGE_BIT | vk::VK_IMAGE_USAGE_TRANSFER_SRC_BIT,
        sharing_mode: vk::VK_SHARING_MODE_EXCLUSIVE,
        initial_layout: vk::VK_IMAGE_LAYOUT_UNDEFINED,
        ..Default::default()
    };
    let mut image = vk::VkImage::NULL;
    // SAFETY: `ci` lives on stack.
    let r = unsafe { (ctx.dev_fn.create_image)(ctx.device, &raw const ci, null(), &raw mut image) };
    vk::vk_ok(r).map_err(|e| format!("vkCreateImage (rgba8 scratch): {}", vk::vk_result_name(e)))?;

    let mut req = vk::VkMemoryRequirements::default();
    // SAFETY: `image` is live.
    unsafe { (ctx.dev_fn.get_image_memory_requirements)(ctx.device, image, &raw mut req) };
    let size = req.size.max(1);
    let Some(mem_type) =
        ctx.find_memory_type(req.memory_type_bits, 0, vk::VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT)
    else {
        // SAFETY: cleanup on failure.
        unsafe { (ctx.dev_fn.destroy_image)(ctx.device, image, null()) };
        return Err("no memory type for rgba8 scratch image".to_owned());
    };
    let in_vram = ctx.is_memory_device_local(mem_type);
    let ai =
        vk::VkMemoryAllocateInfo { allocation_size: size, memory_type_index: mem_type, ..Default::default() };
    let mem = match ctx.alloc_memory(&ai) {
        Ok(m) => m,
        Err(err) => {
            // SAFETY: cleanup on failure.
            unsafe { (ctx.dev_fn.destroy_image)(ctx.device, image, null()) };
            return Err(err);
        }
    };
    // SAFETY: `image` and `mem` are live and unbound.
    let r = unsafe { (ctx.dev_fn.bind_image_memory)(ctx.device, image, mem, 0) };
    if let Err(e) = vk::vk_ok(r) {
        // SAFETY: cleanup on failure.
        unsafe { (ctx.dev_fn.destroy_image)(ctx.device, image, null()) };
        ctx.free_memory_with_vram(mem, size, in_vram);
        return Err(format!("vkBindImageMemory (rgba8 scratch): {}", vk::vk_result_name(e)));
    }
    let view_ci = vk::VkImageViewCreateInfo {
        image,
        view_type: vk::VK_IMAGE_VIEW_TYPE_2D,
        format: vk::VK_FORMAT_R8G8B8A8_UNORM,
        subresource_range: vk::VkImageSubresourceRange {
            aspect_mask: vk::VK_IMAGE_ASPECT_COLOR_BIT,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        },
        ..Default::default()
    };
    let mut view = vk::VkImageView::NULL;
    // SAFETY: `image` is bound.
    let r = unsafe { (ctx.dev_fn.create_image_view)(ctx.device, &raw const view_ci, null(), &raw mut view) };
    if let Err(e) = vk::vk_ok(r) {
        // SAFETY: cleanup on failure.
        unsafe { (ctx.dev_fn.destroy_image)(ctx.device, image, null()) };
        ctx.free_memory_with_vram(mem, size, in_vram);
        return Err(format!("vkCreateImageView (rgba8 scratch): {}", vk::vk_result_name(e)));
    }
    Ok(Tier2Scratch { image, view, mem, mem_size: size, in_vram, width, height })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(
        modifier: u64,
        plane_count: u32,
        storage: bool,
        write_no_fmt: bool,
        transfer_dst: bool,
    ) -> DrmModCandidate {
        let mut f = 0u64;
        if storage {
            f |= vk::VK_FORMAT_FEATURE_2_STORAGE_IMAGE_BIT;
        }
        if write_no_fmt {
            f |= vk::VK_FORMAT_FEATURE_2_STORAGE_WRITE_WITHOUT_FORMAT_BIT;
        }
        if transfer_dst {
            f |= vk::VK_FORMAT_FEATURE_2_TRANSFER_DST_BIT;
        }
        DrmModCandidate {
            modifier,
            plane_count,
            features2: f,
            exportable_storage: storage,
            exportable_transfer_dst: transfer_dst,
        }
    }

    #[test]
    fn dmabuf_plan_excludes_linear_when_tiled_exists() {
        let tiled1 = 0x0300_0000_0060_6010;
        let tiled2 = 0x0300_0000_0060_6014;
        let bgra = [
            cand(DRM_FORMAT_MOD_LINEAR, 1, true, true, true),
            cand(tiled1, 1, true, true, true),
            cand(tiled2, 1, true, true, true),
            cand(0x0100_0000_0000_0001, 2, true, true, true),
        ];
        let plan = select_dmabuf_plan(&bgra, &bgra, true, &[], &[]).expect("plan");
        assert_eq!(plan.vk_format, vk::VK_FORMAT_B8G8R8A8_UNORM);
        assert_eq!(plan.drm_fourcc, DRM_FORMAT_XRGB8888);
        assert_eq!(plan.shader_path, OutputShaderPath::FormatlessBgra);
        assert!(plan.direct_storage);
        assert_eq!(plan.modifiers, vec![tiled1, tiled2]);
        assert!(!plan.modifiers.contains(&DRM_FORMAT_MOD_LINEAR));
    }

    #[test]
    fn dmabuf_plan_intersects_xr24_and_ar24_allowlists_preserving_tiled_order() {
        let tiled_a = 0x0300_0000_0060_6010;
        let tiled_b = 0x0300_0000_0060_6015;
        let excluded = 0x0300_0000_0060_6019;
        let bgra = [
            cand(DRM_FORMAT_MOD_LINEAR, 1, true, true, true),
            cand(excluded, 1, true, true, true),
            cand(tiled_a, 1, true, true, true),
            cand(tiled_b, 1, true, true, true),
        ];

        // Preserves caller tiled-first order and excludes modifiers not in allowlist.
        let plan = select_dmabuf_plan(&bgra, &[], true, &[tiled_b, tiled_a, DRM_FORMAT_MOD_LINEAR], &[])
            .expect("xr24 plan");
        assert_eq!(plan.drm_fourcc, DRM_FORMAT_XRGB8888);
        assert_eq!(plan.modifiers, vec![tiled_b, tiled_a]);

        // Falls back to AR24 when XR24 has no tiled match while AR24 has tiled matches.
        let plan = select_dmabuf_plan(&bgra, &[], true, &[DRM_FORMAT_MOD_LINEAR], &[tiled_b])
            .expect("ar24 tiled beats xr24 linear");
        assert_eq!(plan.drm_fourcc, DRM_FORMAT_ARGB8888);
        assert_eq!(plan.modifiers, vec![tiled_b]);

        // Never selects an excluded modifier when allowlist is non-empty.
        assert!(select_dmabuf_plan(&bgra, &bgra, true, &[0x1234_5678], &[]).is_none());

        // Allows LINEAR when LINEAR is explicitly in the allowlist and no tiled matches.
        let plan = select_dmabuf_plan(&bgra, &[], true, &[], &[DRM_FORMAT_MOD_LINEAR]).expect("ar24 linear");
        assert_eq!(plan.drm_fourcc, DRM_FORMAT_ARGB8888);
        assert_eq!(plan.modifiers, vec![DRM_FORMAT_MOD_LINEAR]);
    }

    #[test]
    fn dmabuf_plan_falls_back_to_rgba8_without_formatless_when_allowlists_empty() {
        let tiled = 0x0200_0000_0000_0001;
        let bgra = [cand(tiled, 1, true, false, true)];
        let rgba = [cand(tiled, 1, true, false, true)];
        let plan = select_dmabuf_plan(&bgra, &rgba, false, &[], &[]).expect("plan");
        assert_eq!(plan.vk_format, vk::VK_FORMAT_R8G8B8A8_UNORM);
        assert_eq!(plan.drm_fourcc, DRM_FORMAT_XBGR8888);
        assert_eq!(plan.shader_path, OutputShaderPath::Rgba8);
        assert!(plan.direct_storage);
        assert_eq!(plan.modifiers, vec![tiled]);
    }

    #[test]
    fn dmabuf_plan_uses_tier2_when_formatless_unavailable_under_allowlist() {
        let tiled = 0x0200_0000_0000_0007;
        let bgra = [cand(DRM_FORMAT_MOD_LINEAR, 1, true, true, true), cand(tiled, 1, false, false, true)];
        let plan =
            select_dmabuf_plan(&bgra, &[], false, &[tiled, DRM_FORMAT_MOD_LINEAR], &[]).expect("tier2 tiled");
        assert!(!plan.direct_storage);
        assert_eq!(plan.vk_format, vk::VK_FORMAT_B8G8R8A8_UNORM);
        assert_eq!(plan.drm_fourcc, DRM_FORMAT_XRGB8888);
        assert_eq!(plan.shader_path, OutputShaderPath::Rgba8);
        assert_eq!(plan.modifiers, vec![tiled]);
    }

    #[test]
    fn buffer_ids_are_nonzero_and_strictly_increasing() {
        let a = next_buffer_id();
        let b = next_buffer_id();
        assert!(a > 0);
        assert!(b > a);
    }

    #[test]
    fn ring_capacity_covers_max_dpb_reorder_burst() {
        const { assert!(MAX_OUT == 20) };
        const { assert!(RING_TARGET == 2) };
        const { assert!(FREE_KEEP == 2) };
        const { assert!(MAX_OUT >= 16 + RING_TARGET) };
        const { assert!(FREE_KEEP <= MAX_OUT) };
    }

    #[test]
    fn evicted_buffer_tracker_deduplicates_skips_zero_and_drains() {
        let mut tracker = EvictedBufferTracker::default();
        tracker.record(0);
        tracker.record(11);
        tracker.record(22);
        tracker.record(11);
        assert_eq!(tracker.take(), vec![11, 22]);
        assert!(tracker.take().is_empty());
        tracker.record(33);
        assert_eq!(tracker.take(), vec![33]);
    }
}
