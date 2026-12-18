//! The Wayland side: outputs, and one layer surface on each.
//!
//! Event handlers here only record what the compositor said. The daemon's loop
//! looks at the records and acts, so no handler ever draws or loads anything.

use std::cell::Cell;
use std::collections::HashSet;
use std::ffi::c_void;
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_output, wl_pointer, wl_region, wl_registry, wl_seat, wl_shm,
    wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_egl::WlEglSurface;
use wayland_protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1, wp_fractional_scale_v1,
};
use wayland_protocols::wp::linux_dmabuf::zv1::client::{
    zwp_linux_buffer_params_v1::{self, ZwpLinuxBufferParamsV1},
    zwp_linux_dmabuf_feedback_v1::{self, ZwpLinuxDmabufFeedbackV1},
    zwp_linux_dmabuf_v1::{self, ZwpLinuxDmabufV1},
};
use wayland_protocols::wp::single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1;
use wayland_protocols::wp::viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};
use wepaper_engine::gpu;

use super::settings::Layer;
use super::shm::{BufferKind, BufferTag, DamageRects, SharedShmChain, ShmChain, ShmSnapshot};

/// The namespace of the layer surfaces: what compositor rules match on.
pub const NAMESPACE: &str = "wepaper";

/// A 1x1 `wp_single_pixel_buffer_v1` held while a paused output is occluded.
pub struct SinglePixelPause {
    buffer: wl_buffer::WlBuffer,
    generation: u32,
    in_use: bool,
}

impl SinglePixelPause {
    /// Returns the attached `wl_buffer`.
    pub fn buffer(&self) -> &wl_buffer::WlBuffer {
        &self.buffer
    }

    /// Whether the compositor has not yet released this buffer.
    pub fn is_in_use(&self) -> bool {
        self.in_use
    }

    /// Marks the buffer committed to a surface.
    pub fn mark_committed(&mut self) {
        self.in_use = true;
    }

    /// Records a `wl_buffer.release` event; returns `true` if `generation` matches.
    pub fn on_release(&mut self, generation: u32) -> bool {
        if generation == self.generation {
            self.in_use = false;
            true
        } else {
            false
        }
    }
}

impl Drop for SinglePixelPause {
    fn drop(&mut self) {
        self.buffer.destroy();
    }
}

/// Buffer kept attached to a paused output after Tier-2 reclamation.
pub enum PauseBacking {
    /// Frozen `wl_shm` snapshot (visible pauses: zero flash while peeking).
    Snapshot(ShmSnapshot),
    /// 1x1 `wp_single_pixel_buffer_v1` (occluded/fullscreen/DPMS pauses: ~4 bytes compositor VRAM).
    SinglePixel(SinglePixelPause),
}

impl PauseBacking {
    /// Mapped `wl_shm` bytes owned by this pause backing (`0` for single-pixel buffers).
    pub fn bytes(&self) -> u64 {
        match self {
            Self::Snapshot(snap) => snap.bytes(),
            Self::SinglePixel(_) => 0,
        }
    }

    /// Whether the compositor still holds a reference to the backing buffer.
    pub fn is_in_use(&self) -> bool {
        match self {
            Self::Snapshot(snap) => snap.is_in_use(),
            Self::SinglePixel(pixel) => pixel.is_in_use(),
        }
    }

    /// Whether this backing is a 1x1 single-pixel buffer.
    pub fn is_single_pixel(&self) -> bool {
        matches!(self, Self::SinglePixel(_))
    }

    /// Whether this backing is a `wl_shm` snapshot.
    pub fn is_snapshot(&self) -> bool {
        matches!(self, Self::Snapshot(_))
    }
}

/// Maximum idle/steady `wl_buffer` entries cached per output for direct DMA-BUF presentation.
const DMABUF_CACHE_CAP: usize = 4;

/// User data tagged onto direct `zwp_linux_dmabuf_v1` `wl_buffer` objects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DmabufBufferTag {
    head_id: u32,
    buffer_id: u64,
    generation: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DmabufKey {
    width: u32,
    height: u32,
    fourcc: u32,
    modifier: u64,
}

/// Owned `wl_buffer` created via `zwp_linux_dmabuf_v1`; destroys the protocol handle on drop.
struct DirectDmabufBuffer(wl_buffer::WlBuffer);

impl Drop for DirectDmabufBuffer {
    fn drop(&mut self) {
        self.0.destroy();
    }
}

struct CachedDmabuf<B> {
    buffer_id: u64,
    generation: u32,
    buffer: B,
    in_use_token: Option<u64>,
    last_used: u64,
    retired: bool,
}

/// Per-output cache of direct `zwp_linux_dmabuf_v1` `wl_buffer`s keyed by `buffer_id`,
/// tracking active `OutputRing` lease tokens until `wl_buffer.release`.
struct DmabufBufferCache<B> {
    entries: Vec<CachedDmabuf<B>>,
    key: Option<DmabufKey>,
    tick: u64,
    next_gen: u32,
}

impl<B> Default for DmabufBufferCache<B> {
    fn default() -> Self {
        Self { entries: Vec::new(), key: None, tick: 0, next_gen: 1 }
    }
}

impl<B> DmabufBufferCache<B> {
    fn alloc_gen(&mut self) -> u32 {
        let gen_id = self.next_gen;
        let next = gen_id.wrapping_add(1);
        self.next_gen = if next == 0 { 1 } else { next };
        gen_id
    }

    fn acquire(
        &mut self,
        head_id: u32,
        desc: &gpu::DmaBufDesc,
        token: u64,
        create: impl FnOnce(u32) -> Result<B, String>,
        released_out: &mut Vec<(u32, u64)>,
    ) -> Result<&B, String> {
        let new_key = DmabufKey {
            width: desc.width,
            height: desc.height,
            fourcc: desc.fourcc,
            modifier: desc.modifier,
        };
        if self.key != Some(new_key) {
            self.retire_all();
            self.key = Some(new_key);
        }

        if desc.buffer_id != 0
            && let Some(pos) = self.entries.iter().position(|e| !e.retired && e.buffer_id == desc.buffer_id)
        {
            self.tick += 1;
            let entry = &mut self.entries[pos];
            entry.last_used = self.tick;
            if let Some(prev) = entry.in_use_token.replace(token) {
                released_out.push((head_id, prev));
            }
            return Ok(&self.entries[pos].buffer);
        }

        let live_count = self.entries.iter().filter(|e| !e.retired).count();
        if live_count >= DMABUF_CACHE_CAP {
            if let Some((lru_idx, _)) = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| !e.retired && e.in_use_token.is_none())
                .min_by_key(|(_, e)| e.last_used)
            {
                self.entries.swap_remove(lru_idx);
            } else if live_count >= DMABUF_CACHE_CAP * 2
                && let Some((lru_idx, _)) = self
                    .entries
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| !e.retired)
                    .min_by_key(|(_, e)| e.last_used)
            {
                self.entries[lru_idx].retired = true;
            }
        }

        let generation = self.alloc_gen();
        let buffer = create(generation)?;
        self.tick += 1;
        let retired = desc.buffer_id == 0;
        self.entries.push(CachedDmabuf {
            buffer_id: desc.buffer_id,
            generation,
            buffer,
            in_use_token: Some(token),
            last_used: self.tick,
            retired,
        });
        Ok(&self.entries.last().expect("just pushed dmabuf entry").buffer)
    }

    fn on_release(&mut self, buffer_id: u64, generation: u32) -> Option<u64> {
        let pos = self.entries.iter().position(|e| e.buffer_id == buffer_id && e.generation == generation)?;
        let token = self.entries[pos].in_use_token.take();
        if self.entries[pos].retired {
            self.entries.swap_remove(pos);
        }
        token
    }

    fn evict_buffer(&mut self, buffer_id: u64) {
        if buffer_id == 0 {
            return;
        }
        let mut i = 0;
        while i < self.entries.len() {
            if self.entries[i].buffer_id == buffer_id {
                if self.entries[i].in_use_token.is_none() {
                    self.entries.swap_remove(i);
                    continue;
                }
                self.entries[i].retired = true;
            }
            i += 1;
        }
    }

    fn retire_all(&mut self) {
        let mut i = 0;
        while i < self.entries.len() {
            if self.entries[i].in_use_token.is_none() {
                self.entries.swap_remove(i);
            } else {
                self.entries[i].retired = true;
                i += 1;
            }
        }
    }

    fn drop_all(&mut self) -> Vec<u64> {
        let mut pinned = Vec::new();
        for mut entry in self.entries.drain(..) {
            if let Some(tok) = entry.in_use_token.take() {
                pinned.push(tok);
            }
        }
        self.key = None;
        pinned
    }
}

/// The layer surface on an output and what is needed to draw to it.
pub struct Sheet {
    pub surface: wl_surface::WlSurface,
    layer: zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
    viewport: Option<WpViewport>,
    fractional: Option<wp_fractional_scale_v1::WpFractionalScaleV1>,
    /// The size the compositor gave it, in logical pixels; zero until configured.
    pub logical: (u32, u32),
    /// The scale in 120ths: 120 is 1x, 180 is 1.5x.
    pub scale_120: u32,
    /// The size or scale changed since the buffers were last sized.
    pub resized: bool,
    /// A frame was shown and the compositor has not asked for the next one yet.
    pub frame_pending: bool,
    /// The compositor closed the surface.
    pub closed: bool,
    // The EGL surface goes before the window it draws to.
    pub egl: Option<gpu::Surface>,
    window: Option<WlEglSurface>,
    /// Double-buffered `wl_shm` pool in CPU mode.
    pub shm: Option<ShmChain>,
    /// Cached `zwp_linux_dmabuf_v1` `wl_buffer`s for zero-GL direct Vulkan Video presentation.
    dmabuf_buffers: DmabufBufferCache<DirectDmabufBuffer>,
    /// Whether this surface currently presents direct `zwp_linux_dmabuf_v1` buffers.
    dmabuf_active: bool,
    /// Frozen snapshot or 1x1 single-pixel buffer held while paused (Tier-2 reclamation).
    pub pause_backing: Option<PauseBacking>,
    /// Current buffer dimensions attached to the surface.
    pub buffer_size: (u32, u32),
    /// Last `wp_viewport.set_source` applied, to avoid redundant protocol calls and guarantee
    /// atomic resets whenever `buffer_size` changes.
    viewport_source: Option<(f64, f64, f64, f64)>,
    /// Logical size last sent to `wl_surface.set_opaque_region`.
    opaque_size: (u32, u32),
    /// Whether this surface currently displays a shared `ShmChain` buffer from another owner.
    pub shm_shared: bool,
    /// The frames the EGL surface has shown since it was made.
    shown: u32,
}

/// The frames a surface shows before it is made anew, where the driver's library
/// keeps a buffer release for each: two minutes at 60 a second, a megabyte and a half.
const RENEW_AFTER: u32 = 7200;

impl Sheet {
    /// Whether the compositor has configured a non-zero logical size for this surface.
    pub fn is_configured(&self) -> bool {
        self.logical.0 > 0 && self.logical.1 > 0
    }

    /// Whether `wp_viewporter` is available on this surface.
    pub fn has_viewport(&self) -> bool {
        self.viewport.is_some()
    }

    /// Last `wp_viewport.set_source` applied to this surface, if any.
    pub fn viewport_source(&self) -> Option<(f64, f64, f64, f64)> {
        self.viewport_source
    }

    /// The size of its buffers in device pixels.
    pub fn pixels(&self) -> (u32, u32) {
        let scaled =
            |logical: u32| ((u64::from(logical) * u64::from(self.scale_120) + 60) / 120).max(1) as u32;
        (scaled(self.logical.0), scaled(self.logical.1))
    }

    /// Device pixels scaled by `render_scale` (only when `wp_viewporter` can scale it back up).
    pub fn render_pixels(&self, render_scale: f32) -> (u32, u32) {
        let phys = self.pixels();
        if self.viewport.is_none() {
            return phys;
        }
        scaled_pixels(phys, render_scale)
    }

    /// Bytes currently mapped in `wl_shm` pools owned by this sheet.
    pub fn shm_bytes(&self) -> u64 {
        self.shm.as_ref().map_or(0, ShmChain::bytes)
            + self.pause_backing.as_ref().map_or(0, PauseBacking::bytes)
    }

    /// Whether this sheet currently presents direct `zwp_linux_dmabuf_v1` buffers.
    pub fn has_dmabuf_active(&self) -> bool {
        self.dmabuf_active
    }

    /// Whether this sheet currently displays a 1x1 `wp_single_pixel_buffer_v1` pause backing.
    pub fn has_single_pixel_pause(&self) -> bool {
        self.pause_backing.as_ref().is_some_and(PauseBacking::is_single_pixel)
    }

    /// Whether this sheet currently displays a `wl_shm` snapshot pause backing.
    pub fn has_snapshot_pause(&self) -> bool {
        self.pause_backing.as_ref().is_some_and(PauseBacking::is_snapshot)
    }

    /// Releases any paused backing buffer once the compositor has sent `wl_buffer.release`.
    pub fn clear_idle_pause_backing(&mut self) {
        if self.pause_backing.as_ref().is_some_and(|backing| !backing.is_in_use()) {
            self.pause_backing = None;
        }
    }

    /// Marks the full logical surface area opaque so compositors skip blending/overdraw behind it.
    pub fn ensure_opaque(&mut self, compositor: &wl_compositor::WlCompositor, queue: &QueueHandle<Display>) {
        if !self.is_configured() || self.opaque_size == self.logical {
            return;
        }
        let region = compositor.create_region(queue, ());
        region.add(0, 0, self.logical.0 as i32, self.logical.1 as i32);
        self.surface.set_opaque_region(Some(&region));
        region.destroy();
        self.opaque_size = self.logical;
    }

    /// Updates `wp_viewport` destination and optional in-bounds source rectangle.
    ///
    /// Always resets `set_source(-1,-1,-1,-1)` atomically when `buffer_size` changes or when
    /// `source` is `None`, preventing compositor `out_of_buffer` protocol errors.
    pub fn apply_viewport(&mut self, buffer_size: (u32, u32), source: Option<(f64, f64, f64, f64)>) {
        if !self.is_configured() {
            return;
        }
        match &self.viewport {
            Some(viewport) => {
                viewport.set_destination(self.logical.0 as i32, self.logical.1 as i32);
                let valid = valid_viewport_source(buffer_size, source);
                if buffer_size != self.buffer_size || valid != self.viewport_source {
                    match valid {
                        Some((x, y, w, h)) => viewport.set_source(x, y, w, h),
                        None => viewport.set_source(-1.0, -1.0, -1.0, -1.0),
                    }
                    self.viewport_source = valid;
                }
            }
            None => self.surface.set_buffer_scale((self.scale_120 / 120).max(1) as i32),
        }
    }

    /// Sizes or creates the EGL window surface to `size` pixels (GPU mode).
    /// Disables vsync once when a fresh EGL surface is created.
    pub fn fit_gpu(
        &mut self,
        context: &gpu::Context,
        compositor: &wl_compositor::WlCompositor,
        queue: &QueueHandle<Display>,
        size: (u32, u32),
    ) -> bool {
        if !self.is_configured() {
            return false;
        }
        let width = size.0.max(1);
        let height = size.1.max(1);
        match &self.window {
            Some(window) => {
                if self.buffer_size != (width, height) {
                    window.resize(width as i32, height as i32, 0, 0);
                }
            }
            None => {
                let window = match WlEglSurface::new(self.surface.id(), width as i32, height as i32) {
                    Ok(window) => window,
                    Err(error) => {
                        log::error!("no EGL window for a surface: {error}");
                        return false;
                    }
                };
                // SAFETY: the window is alive and is dropped after the EGL surface made from it.
                match unsafe { context.window_surface(window.ptr() as *mut c_void) } {
                    Ok(egl) => {
                        if context.make_current(Some(&egl)).is_ok() {
                            context.disable_vsync();
                        }
                        self.egl = Some(egl);
                        self.window = Some(window);
                    }
                    Err(error) => {
                        log::error!("{error}");
                        return false;
                    }
                }
            }
        }
        self.ensure_opaque(compositor, queue);
        self.apply_viewport((width, height), None);
        self.buffer_size = (width, height);
        self.dmabuf_active = false;
        self.dmabuf_buffers.retire_all();
        self.resized = false;
        true
    }

    /// Sizes or creates the double-buffered `wl_shm` pool to `size` pixels (CPU mode).
    pub fn fit_shm(
        &mut self,
        shm_global: &wl_shm::WlShm,
        compositor: &wl_compositor::WlCompositor,
        queue: &QueueHandle<Display>,
        head_id: u32,
        size: (u32, u32),
    ) -> bool {
        if !self.is_configured() {
            return false;
        }
        let size = (size.0.max(1), size.1.max(1));
        if self.shm.as_ref().is_none_or(|chain| chain.size() != size) {
            match ShmChain::new(shm_global, queue, head_id, BufferKind::Sheet, size.0, size.1) {
                Ok(chain) => self.shm = Some(chain),
                Err(error) => {
                    log::error!("wl_shm surface ({}x{}): {error}", size.0, size.1);
                    return false;
                }
            }
        }
        self.shm_shared = false;
        self.dmabuf_active = false;
        self.dmabuf_buffers.retire_all();
        self.ensure_opaque(compositor, queue);
        self.resized = false;
        true
    }

    /// Commits a `wl_shm` buffer with exact `damage_buffer` rects and atomic viewport updates.
    ///
    /// Returns `false` (skipping commit completely) if `damage` is empty, `!force_full`,
    /// and buffer geometry is unchanged.
    #[allow(clippy::too_many_arguments)]
    pub fn commit_shm(
        &mut self,
        compositor: &wl_compositor::WlCompositor,
        queue: &QueueHandle<Display>,
        buffer: &wl_buffer::WlBuffer,
        buf_size: (u32, u32),
        source: Option<(f64, f64, f64, f64)>,
        damage: &DamageRects,
        force_full: bool,
        request_frame_id: Option<u32>,
    ) -> bool {
        let size_changed = buf_size != self.buffer_size;
        let valid_source = valid_viewport_source(buf_size, source);
        let source_changed = valid_source != self.viewport_source;
        if damage.is_empty() && !force_full && !size_changed && !source_changed {
            return false;
        }
        self.ensure_opaque(compositor, queue);
        self.apply_viewport(buf_size, valid_source);
        self.surface.attach(Some(buffer), 0, 0);
        if force_full || size_changed || source_changed {
            self.surface.damage_buffer(0, 0, buf_size.0 as i32, buf_size.1 as i32);
        } else {
            for rect in damage.as_slice() {
                self.surface.damage_buffer(rect.x, rect.y, rect.width, rect.height);
            }
        }
        if let Some(id) = request_frame_id {
            self.surface.frame(queue, id);
            self.frame_pending = true;
        }
        self.surface.commit();
        self.buffer_size = buf_size;
        // A newly committed regular buffer supersedes any previous pause backing.
        self.clear_idle_pause_backing();
        true
    }

    /// Attaches and commits a Vulkan Video DMA-BUF directly via `zwp_linux_dmabuf_v1` +
    /// `wp_viewporter`, bypassing OpenGL and tearing down any live EGL swapchain first.
    ///
    /// Strictly destroys `self.egl` and `self.window` BEFORE attaching so `egl-wayland2`
    /// removes its `wp_linux_drm_syncobj_surface_v1` wrapper prior to the commit.
    /// Returns `Ok(dropped_egl)` indicating whether an EGL window surface was torn down.
    #[allow(clippy::too_many_arguments)]
    pub fn attach_dmabuf(
        &mut self,
        head_id: u32,
        context: Option<&gpu::Context>,
        dmabuf: &ZwpLinuxDmabufV1,
        compositor: &wl_compositor::WlCompositor,
        queue: &QueueHandle<Display>,
        desc: &gpu::DmaBufDesc,
        token: u64,
        source: Option<(f64, f64, f64, f64)>,
        request_frame: bool,
        released_out: &mut Vec<(u32, u64)>,
    ) -> Result<bool, String> {
        if !self.is_configured() || !self.has_viewport() {
            return Err("surface is not configured with wp_viewporter".to_owned());
        }
        validate_wayland_dmabuf_desc(desc)?;

        let mut dropped_egl = false;
        if self.egl.is_some() || self.window.is_some() {
            if let Some(context) = context {
                let _ = context.make_current(None);
            }
            self.egl = None;
            self.window = None;
            self.shown = 0;
            self.frame_pending = false;
            dropped_egl = true;
        }
        self.shm = None;
        self.shm_shared = false;

        let buf = self.dmabuf_buffers.acquire(
            head_id,
            desc,
            token,
            |generation| create_dmabuf_wl_buffer(dmabuf, queue, head_id, desc, generation),
            released_out,
        )?;
        let wl_buf = buf.0.clone();

        let buf_size = (desc.width, desc.height);
        self.ensure_opaque(compositor, queue);
        self.apply_viewport(buf_size, source);
        self.surface.attach(Some(&wl_buf), 0, 0);
        self.surface.damage_buffer(0, 0, desc.width as i32, desc.height as i32);
        if request_frame {
            self.surface.frame(queue, head_id);
            self.frame_pending = true;
        }
        self.surface.commit();
        self.buffer_size = buf_size;
        self.dmabuf_active = true;
        self.resized = false;
        self.clear_idle_pause_backing();
        Ok(dropped_egl)
    }

    /// Destroys every cached direct `zwp_linux_dmabuf_v1` `wl_buffer` on this surface and
    /// returns all still-pinned lease tokens so the decoder ring can reclaim them.
    pub fn drop_dmabuf_buffers(&mut self) -> Vec<u64> {
        self.dmabuf_active = false;
        self.dmabuf_buffers.drop_all()
    }

    /// Evicts a single destroyed DMA-BUF `buffer_id` from this surface's `wl_buffer` cache
    /// (destroying immediately if idle, or retiring until `wl_buffer.release` if in use).
    pub fn evict_dmabuf_buffer(&mut self, buffer_id: u64) {
        self.dmabuf_buffers.evict_buffer(buffer_id);
    }

    /// Replaces any live EGL swapchain or double-buffered `wl_shm` chain with a single frozen
    /// `wl_shm` snapshot without flicker.
    ///
    /// Strictly destroys `self.egl` and `self.window` BEFORE attaching the `wl_shm` buffer,
    /// which is mandatory on `egl-wayland2` so its `wp_linux_drm_syncobj_surface_v1` wrapper
    /// is removed prior to the shm commit.
    pub fn enter_pause_snapshot(
        &mut self,
        context: Option<&gpu::Context>,
        compositor: &wl_compositor::WlCompositor,
        queue: &QueueHandle<Display>,
        mut snapshot: ShmSnapshot,
        source: Option<(f64, f64, f64, f64)>,
    ) {
        if let Some(context) = context {
            let _ = context.make_current(None);
        }
        self.egl = None;
        self.window = None;
        self.shm = None;
        self.shm_shared = false;
        self.dmabuf_active = false;
        self.dmabuf_buffers.retire_all();
        self.shown = 0;
        self.frame_pending = false;

        self.ensure_opaque(compositor, queue);
        let size = (snapshot.width(), snapshot.height());
        self.apply_viewport(size, source);
        self.surface.attach(Some(snapshot.buffer()), 0, 0);
        self.surface.damage_buffer(0, 0, size.0 as i32, size.1 as i32);
        snapshot.mark_committed();
        self.surface.commit();
        self.buffer_size = size;
        self.pause_backing = Some(PauseBacking::Snapshot(snapshot));
    }

    /// Replaces any live EGL swapchain, `wl_shm` chain, or snapshot with a 1x1 opaque
    /// `wp_single_pixel_buffer_v1` stretched to the full logical surface (~4 bytes compositor VRAM).
    ///
    /// Requires `self.is_configured()` and `self.has_viewport()` (attaching a 1x1 buffer without
    /// `wp_viewporter` at `scale >= 2` would trigger `wl_surface::invalid_size`).
    /// Strictly destroys `self.egl` and `self.window` BEFORE attaching so `egl-wayland2` removes
    /// its `wp_linux_drm_syncobj_surface_v1` wrapper first.
    pub fn enter_pause_single_pixel(
        &mut self,
        context: Option<&gpu::Context>,
        compositor: &wl_compositor::WlCompositor,
        queue: &QueueHandle<Display>,
        mut pixel: SinglePixelPause,
    ) -> bool {
        if !self.is_configured() || !self.has_viewport() {
            return false;
        }
        if let Some(context) = context {
            let _ = context.make_current(None);
        }
        self.egl = None;
        self.window = None;
        self.shm = None;
        self.shm_shared = false;
        self.dmabuf_active = false;
        self.dmabuf_buffers.retire_all();
        self.shown = 0;
        self.frame_pending = false;

        // `CSinglePixelBuffer` is AR24 on Hyprland: explicit opaque region avoids blending behind it.
        self.ensure_opaque(compositor, queue);
        self.apply_viewport((1, 1), None);
        self.surface.attach(Some(pixel.buffer()), 0, 0);
        self.surface.damage_buffer(0, 0, 1, 1);
        pixel.mark_committed();
        self.surface.commit();
        self.buffer_size = (1, 1);
        self.pause_backing = Some(PauseBacking::SinglePixel(pixel));
        true
    }

    /// Counts a frame shown. `true` when the surface has shown so many that it is time
    /// to make it anew.
    pub fn shown_one(&mut self) -> bool {
        self.shown += 1;
        self.shown >= RENEW_AFTER
    }

    /// Drops the EGL surface and its window, and with them what the driver's library
    /// held for them; the next [`fit_gpu`](Self::fit_gpu) makes new ones. The surface must not
    /// be the one the context draws to. What is on screen stays until the next frame.
    pub fn renew(&mut self) {
        self.egl = None;
        self.window = None;
        self.shown = 0;
        self.resized = true;
    }
}

impl Drop for Sheet {
    fn drop(&mut self) {
        self.egl = None;
        self.window = None;
        self.shm = None;
        self.dmabuf_active = false;
        let _ = self.dmabuf_buffers.drop_all();
        self.pause_backing = None;
        if let Some(fractional) = &self.fractional {
            fractional.destroy();
        }
        if let Some(viewport) = &self.viewport {
            viewport.destroy();
        }
        self.layer.destroy();
        self.surface.destroy();
    }
}

/// An output of the compositor.
pub struct Head {
    /// The compositor's number for the output; unique while it is connected.
    pub id: u32,
    output: wl_output::WlOutput,
    /// Its connector name (`DP-1`), once the compositor told it.
    pub name: Option<String>,
    /// Everything about the output has been sent at least once.
    pub announced: bool,
    integer_scale: i32,
    /// The surface on it.
    pub sheet: Option<Sheet>,
    /// The pointer on the surface, 0 to 1 from the top left; the middle when it is elsewhere.
    pub pointer: [f32; 2],
    /// Whether the pointer's left button is held over the surface.
    pub pointer_down: bool,
    /// Pointer position or button state changed since last checked.
    pub pointer_dirty: bool,
    /// The output was unplugged.
    pub removed: bool,
}

/// The connection's state: globals and outputs.
pub struct Display {
    pub(super) compositor: wl_compositor::WlCompositor,
    pub(super) shm: Option<wl_shm::WlShm>,
    layer_shell: zwlr_layer_shell_v1::ZwlrLayerShellV1,
    viewporter: Option<WpViewporter>,
    fractional: Option<WpFractionalScaleManagerV1>,
    single_pixel: Option<WpSinglePixelBufferManagerV1>,
    dmabuf: Option<ZwpLinuxDmabufV1>,
    _dmabuf_feedback: Option<ZwpLinuxDmabufFeedbackV1>,
    dmabuf_table: Vec<(u32, u64)>,
    dmabuf_pending_formats: HashSet<(u32, u64)>,
    dmabuf_formats: HashSet<(u32, u64)>,
    dmabuf_import_failed: bool,
    next_single_pixel_gen: Cell<u32>,
    pointer: Option<wl_pointer::WlPointer>,
    /// The output the pointer is over.
    pub(super) pointer_on: Option<u32>,
    /// The outputs, in the order they appeared.
    pub heads: Vec<Head>,
    pub(super) queue: QueueHandle<Display>,
    /// `wl_buffer.release` events for shared CPU pools (`(owner_id, head_id, slot, generation)`).
    pub(super) released_shared: Vec<(u32, u32, u8, u32)>,
    /// `wl_buffer.release` events for direct `zwp_linux_dmabuf_v1` buffers (`(head_id, token)`).
    pub(super) released_dmabuf: Vec<(u32, u64)>,
}

impl Display {
    /// Connects to the compositor the environment names and binds what the daemon needs.
    pub fn connect() -> Result<(Connection, EventQueue<Display>, Display), String> {
        let connection =
            Connection::connect_to_env().map_err(|e| format!("no Wayland compositor to connect to: {e}"))?;
        let (globals, mut queue) = registry_queue_init::<Display>(&connection).map_err(|e| e.to_string())?;
        let handle = queue.handle();
        let compositor =
            globals.bind(&handle, 4..=6, ()).map_err(|_| "the compositor has no wl_compositor version 4")?;
        let layer_shell = globals
            .bind(&handle, 1..=4, ())
            .map_err(|_| "the compositor has no wlr-layer-shell: wepaper needs it to be the desktop background (GNOME does not have it)")?;
        let dmabuf: Option<ZwpLinuxDmabufV1> = globals.bind(&handle, 3..=4, ()).ok();
        let dmabuf_feedback =
            dmabuf.as_ref().filter(|d| d.version() >= 4).map(|d| d.get_default_feedback(&handle, ()));
        let mut display = Display {
            compositor,
            shm: globals.bind(&handle, 1..=2, ()).ok(),
            layer_shell,
            viewporter: globals.bind(&handle, 1..=1, ()).ok(),
            fractional: globals.bind(&handle, 1..=1, ()).ok(),
            single_pixel: globals.bind(&handle, 1..=1, ()).ok(),
            dmabuf,
            _dmabuf_feedback: dmabuf_feedback,
            dmabuf_table: Vec::new(),
            dmabuf_pending_formats: HashSet::new(),
            dmabuf_formats: HashSet::new(),
            dmabuf_import_failed: false,
            next_single_pixel_gen: Cell::new(1),
            pointer: None,
            pointer_on: None,
            heads: Vec::new(),
            queue: handle.clone(),
            released_shared: Vec::new(),
            released_dmabuf: Vec::new(),
        };
        // A fractional scale is of no use without the viewport that applies it.
        if display.viewporter.is_none() {
            display.fractional = None;
        }
        let _seat: Option<wl_seat::WlSeat> = globals.bind(&handle, 1..=7, ()).ok();
        for global in globals.contents().clone_list() {
            if global.interface == "wl_output" {
                display.add_output(globals.registry(), global.name, global.version);
            }
        }
        queue.roundtrip(&mut display).map_err(|e| e.to_string())?;
        Ok((connection, queue, display))
    }

    fn add_output(&mut self, registry: &wl_registry::WlRegistry, id: u32, version: u32) {
        if version < 4 {
            log::warn!(
                "an output without a name (wl_output version {version}) is ignored: the compositor is too old"
            );
            return;
        }
        let output = registry.bind(id, 4, &self.queue, id);
        self.heads.push(Head {
            id,
            output,
            name: None,
            announced: false,
            integer_scale: 1,
            sheet: None,
            pointer: [0.5, 0.5],
            pointer_down: false,
            pointer_dirty: false,
            removed: false,
        });
    }

    fn head(&mut self, id: u32) -> Option<&mut Head> {
        self.heads.iter_mut().find(|head| head.id == id)
    }

    /// Puts a layer surface on an output. It can be drawn on once the compositor has configured it.
    pub fn cover(&mut self, id: u32, layer: Layer, passthrough: bool) {
        let Some(index) = self.heads.iter().position(|head| head.id == id) else { return };
        let surface = self.compositor.create_surface(&self.queue, ());
        let on = match layer {
            Layer::Background => zwlr_layer_shell_v1::Layer::Background,
            Layer::Bottom => zwlr_layer_shell_v1::Layer::Bottom,
        };
        let head = &self.heads[index];
        let layer = self.layer_shell.get_layer_surface(
            &surface,
            Some(&head.output),
            on,
            NAMESPACE.to_owned(),
            &self.queue,
            id,
        );
        layer.set_anchor(zwlr_layer_surface_v1::Anchor::all());
        layer.set_exclusive_zone(-1);
        layer.set_size(0, 0);
        layer.set_keyboard_interactivity(zwlr_layer_surface_v1::KeyboardInteractivity::None);
        if passthrough {
            // An empty input region: the pointer goes to whatever is underneath.
            let region = self.compositor.create_region(&self.queue, ());
            surface.set_input_region(Some(&region));
            region.destroy();
        }
        let viewport =
            self.viewporter.as_ref().map(|viewporter| viewporter.get_viewport(&surface, &self.queue, ()));
        let fractional =
            self.fractional.as_ref().map(|manager| manager.get_fractional_scale(&surface, &self.queue, id));
        surface.commit();
        let scale_120 = (head.integer_scale.max(1) as u32) * 120;
        self.heads[index].sheet = Some(Sheet {
            surface,
            layer,
            viewport,
            fractional,
            logical: (0, 0),
            scale_120,
            resized: false,
            frame_pending: false,
            closed: false,
            egl: None,
            window: None,
            shm: None,
            dmabuf_buffers: DmabufBufferCache::default(),
            dmabuf_active: false,
            pause_backing: None,
            buffer_size: (0, 0),
            viewport_source: None,
            opaque_size: (0, 0),
            shm_shared: false,
            shown: 0,
        });
    }

    /// Whether the compositor exposes `zwp_linux_dmabuf_v1` (v3/v4) with at least one
    /// advertised `(fourcc, modifier)` pair and no prior runtime import rejection.
    pub fn has_dmabuf(&self) -> bool {
        self.dmabuf.is_some() && !self.dmabuf_import_failed && !self.dmabuf_formats.is_empty()
    }

    /// Whether the compositor advertised `(fourcc, modifier)` via `zwp_linux_dmabuf_v1`.
    pub fn dmabuf_supports(&self, fourcc: u32, modifier: u64) -> bool {
        self.has_dmabuf() && self.dmabuf_formats.contains(&(fourcc, modifier))
    }

    /// Returns all compositor-advertised modifiers for `fourcc`, ordering non-linear tiled
    /// modifiers ahead of `DRM_FORMAT_MOD_LINEAR` (excluding `DRM_FORMAT_MOD_INVALID`).
    #[allow(dead_code)]
    pub fn dmabuf_modifiers(&self, fourcc: u32) -> Vec<u64> {
        if !self.has_dmabuf() {
            return Vec::new();
        }
        order_dmabuf_modifiers(&self.dmabuf_formats, fourcc)
    }

    /// Drains `(head_id, token)` pairs whose direct DMA-BUF `wl_buffer` received `wl_buffer.release`.
    pub fn drain_released_dmabuf(&mut self) -> Vec<(u32, u64)> {
        std::mem::take(&mut self.released_dmabuf)
    }

    /// Evicts a destroyed Vulkan DMA-BUF `buffer_id` from every output's `wl_buffer` cache.
    pub fn evict_dmabuf_buffer(&mut self, buffer_id: u64) {
        for head in &mut self.heads {
            if let Some(sheet) = head.sheet.as_mut() {
                sheet.evict_dmabuf_buffer(buffer_id);
            }
        }
    }

    /// Commits a direct `zwp_linux_dmabuf_v1` buffer on `head_id`, tearing down any live EGL
    /// swapchain first. Returns `Ok(dropped_egl)` on success.
    #[allow(clippy::too_many_arguments)]
    pub fn attach_dmabuf(
        &mut self,
        head_id: u32,
        context: Option<&gpu::Context>,
        desc: &gpu::DmaBufDesc,
        token: u64,
        source: Option<(f64, f64, f64, f64)>,
        request_frame: bool,
    ) -> Result<bool, String> {
        if !self.dmabuf_supports(desc.fourcc, desc.modifier) {
            return Err(format!(
                "compositor does not advertise dmabuf fourcc=0x{:08x} mod=0x{:016x}",
                desc.fourcc, desc.modifier
            ));
        }
        let Some(dmabuf) = self.dmabuf.clone() else {
            return Err("compositor has no zwp_linux_dmabuf_v1".to_owned());
        };
        let compositor = self.compositor.clone();
        let queue = self.queue.clone();
        let Some(head_idx) = self.heads.iter().position(|head| head.id == head_id) else {
            return Err(format!("unknown output {head_id}"));
        };
        let Some(sheet) = self.heads[head_idx].sheet.as_mut() else {
            return Err(format!("output {head_id} has no surface"));
        };
        sheet.attach_dmabuf(
            head_id,
            context,
            &dmabuf,
            &compositor,
            &queue,
            desc,
            token,
            source,
            request_frame,
            &mut self.released_dmabuf,
        )
    }

    /// Whether the compositor exposes `wp_single_pixel_buffer_v1`.
    pub fn has_single_pixel(&self) -> bool {
        self.single_pixel.is_some()
    }

    /// Creates a 1x1 `wp_single_pixel_buffer_v1` tagged for `head_id`.
    pub fn create_single_pixel(&self, head_id: u32, rgba: [u32; 4]) -> Option<SinglePixelPause> {
        let manager = self.single_pixel.as_ref()?;
        let generation = self.next_single_pixel_gen.get();
        let next = generation.wrapping_add(1);
        self.next_single_pixel_gen.set(if next == 0 { 1 } else { next });
        let tag =
            BufferTag { owner_id: head_id, head_id, slot: 0, generation, kind: BufferKind::SinglePixel };
        let buffer = manager.create_u32_rgba_buffer(rgba[0], rgba[1], rgba[2], rgba[3], &self.queue, tag);
        Some(SinglePixelPause { buffer, generation, in_use: false })
    }

    /// Creates a single-shot `wl_shm` snapshot buffer for `head_id` if the compositor exposes `wl_shm`.
    pub fn create_snapshot(&self, head_id: u32, width: u32, height: u32) -> Result<ShmSnapshot, String> {
        let shm = self.shm.as_ref().ok_or_else(|| "the compositor has no wl_shm".to_owned())?;
        ShmSnapshot::new(shm, &self.queue, head_id, width, height)
    }

    /// Creates a shared double-buffered `wl_shm` pool owned by `owner_id` (for multi-output dedup).
    pub fn create_shared_shm(
        &self,
        owner_id: u32,
        width: u32,
        height: u32,
    ) -> Result<SharedShmChain, String> {
        let shm = self.shm.as_ref().ok_or_else(|| "the compositor has no wl_shm".to_owned())?;
        SharedShmChain::new(shm, &self.queue, owner_id, width, height)
    }

    /// Asks the compositor to say when the surface on output `id` wants its next frame.
    pub fn request_frame(&mut self, id: u32) {
        let queue = self.queue.clone();
        if let Some(sheet) = self.head(id).and_then(|head| head.sheet.as_mut()) {
            sheet.surface.frame(&queue, id);
            sheet.frame_pending = true;
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Display {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global { name, interface, version } if interface == "wl_output" => {
                state.add_output(registry, name, version)
            }
            wl_registry::Event::GlobalRemove { name } => {
                if let Some(head) = state.head(name) {
                    head.removed = true;
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, u32> for Display {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(head) = state.head(*id) else { return };
        match event {
            wl_output::Event::Name { name } => head.name = Some(name),
            wl_output::Event::Scale { factor } => {
                head.integer_scale = factor.max(1);
                // Where the compositor sends a fractional scale, that one is used instead.
                if let Some(sheet) = head.sheet.as_mut().filter(|sheet| sheet.fractional.is_none()) {
                    sheet.scale_120 = factor.max(1) as u32 * 120;
                    sheet.resized = true;
                }
            }
            wl_output::Event::Done => head.announced = true,
            _ => {}
        }
    }
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, u32> for Display {
    fn event(
        state: &mut Self,
        layer: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(sheet) = state.head(*id).and_then(|head| head.sheet.as_mut()) else { return };
        match event {
            zwlr_layer_surface_v1::Event::Configure { serial, width, height } => {
                layer.ack_configure(serial);
                if sheet.logical != (width, height) {
                    sheet.logical = (width, height);
                    sheet.resized = true;
                }
            }
            zwlr_layer_surface_v1::Event::Closed => sheet.closed = true,
            _ => {}
        }
    }
}

impl Dispatch<wp_fractional_scale_v1::WpFractionalScaleV1, u32> for Display {
    fn event(
        state: &mut Self,
        _: &wp_fractional_scale_v1::WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event
            && let Some(sheet) = state.head(*id).and_then(|head| head.sheet.as_mut())
            && sheet.scale_120 != scale
        {
            sheet.scale_120 = scale.max(1);
            sheet.resized = true;
        }
    }
}

impl Dispatch<wl_callback::WlCallback, u32> for Display {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        event: wl_callback::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = event
            && let Some(sheet) = state.head(*id).and_then(|head| head.sheet.as_mut())
        {
            sheet.frame_pending = false;
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for Display {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(capabilities) } = event {
            let has_pointer = capabilities.contains(wl_seat::Capability::Pointer);
            if has_pointer && state.pointer.is_none() {
                state.pointer = Some(seat.get_pointer(queue, ()));
            } else if !has_pointer && let Some(pointer) = state.pointer.take() {
                pointer.release();
            }
        }
    }
}

/// The left button, as the kernel numbers it (`BTN_LEFT`).
const LEFT_BUTTON: u32 = 0x110;

impl Dispatch<wl_pointer::WlPointer, ()> for Display {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let place = |state: &mut Self, x: f64, y: f64| {
            let Some(id) = state.pointer_on else { return };
            if let Some(head) = state.head(id)
                && let Some(sheet) = &head.sheet
                && sheet.logical.0 > 0
                && sheet.logical.1 > 0
            {
                let next = [(x / f64::from(sheet.logical.0)) as f32, (y / f64::from(sheet.logical.1)) as f32];
                if head.pointer != next {
                    head.pointer = next;
                    head.pointer_dirty = true;
                }
            }
        };
        match event {
            wl_pointer::Event::Enter { surface, surface_x, surface_y, .. } => {
                state.pointer_on = state
                    .heads
                    .iter()
                    .find(|head| head.sheet.as_ref().is_some_and(|sheet| sheet.surface == surface))
                    .map(|head| head.id);
                place(state, surface_x, surface_y);
            }
            wl_pointer::Event::Motion { surface_x, surface_y, .. } => place(state, surface_x, surface_y),
            wl_pointer::Event::Leave { .. } => {
                // A button let go of elsewhere is never heard of: it counts as let go.
                if let Some(head) = state.pointer_on.take().and_then(|id| state.head(id))
                    && head.pointer_down
                {
                    head.pointer_down = false;
                    head.pointer_dirty = true;
                }
            }
            wl_pointer::Event::Button { button: LEFT_BUTTON, state: pressed, .. } => {
                let down = matches!(pressed, WEnum::Value(wl_pointer::ButtonState::Pressed));
                if let Some(head) = state.pointer_on.and_then(|id| state.head(id))
                    && head.pointer_down != down
                {
                    head.pointer_down = down;
                    head.pointer_dirty = true;
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, BufferTag> for Display {
    fn event(
        state: &mut Self,
        _: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        tag: &BufferTag,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if !matches!(event, wl_buffer::Event::Release) {
            return;
        }
        match tag.kind {
            BufferKind::Sheet => {
                if let Some(chain) = state
                    .head(tag.owner_id)
                    .and_then(|head| head.sheet.as_mut())
                    .and_then(|sheet| sheet.shm.as_mut())
                {
                    chain.on_release(tag.slot, tag.generation);
                }
            }
            BufferKind::Snapshot => {
                if let Some(sheet) = state.head(tag.owner_id).and_then(|head| head.sheet.as_mut())
                    && let Some(PauseBacking::Snapshot(snapshot)) = sheet.pause_backing.as_mut()
                    && snapshot.on_release(tag.generation)
                    && (sheet.egl.is_some() || sheet.shm.is_some() || sheet.shm_shared || sheet.dmabuf_active)
                {
                    sheet.pause_backing = None;
                }
            }
            BufferKind::SinglePixel => {
                if let Some(sheet) = state.head(tag.owner_id).and_then(|head| head.sheet.as_mut())
                    && let Some(PauseBacking::SinglePixel(pixel)) = sheet.pause_backing.as_mut()
                    && pixel.on_release(tag.generation)
                    && (sheet.egl.is_some() || sheet.shm.is_some() || sheet.shm_shared || sheet.dmabuf_active)
                {
                    sheet.pause_backing = None;
                }
            }
            BufferKind::Shared => {
                state.released_shared.push((tag.owner_id, tag.head_id, tag.slot, tag.generation));
            }
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, DmabufBufferTag> for Display {
    fn event(
        state: &mut Self,
        _: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        tag: &DmabufBufferTag,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if !matches!(event, wl_buffer::Event::Release) {
            return;
        }
        if let Some(sheet) = state.head(tag.head_id).and_then(|head| head.sheet.as_mut())
            && let Some(token) = sheet.dmabuf_buffers.on_release(tag.buffer_id, tag.generation)
        {
            state.released_dmabuf.push((tag.head_id, token));
        }
    }
}

impl Dispatch<ZwpLinuxDmabufV1, ()> for Display {
    fn event(
        state: &mut Self,
        _: &ZwpLinuxDmabufV1,
        event: zwp_linux_dmabuf_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_linux_dmabuf_v1::Event::Modifier { format, modifier_hi, modifier_lo } = event {
            let modifier = (u64::from(modifier_hi) << 32) | u64::from(modifier_lo);
            state.dmabuf_formats.insert((format, modifier));
        }
    }
}

impl Dispatch<ZwpLinuxDmabufFeedbackV1, ()> for Display {
    fn event(
        state: &mut Self,
        _: &ZwpLinuxDmabufFeedbackV1,
        event: zwp_linux_dmabuf_feedback_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_linux_dmabuf_feedback_v1::Event::FormatTable { fd, size } => {
                state.dmabuf_table = read_dmabuf_format_table(&fd, size);
            }
            zwp_linux_dmabuf_feedback_v1::Event::TrancheFormats { indices } => {
                collect_dmabuf_tranche(&state.dmabuf_table, &indices, &mut state.dmabuf_pending_formats);
            }
            zwp_linux_dmabuf_feedback_v1::Event::Done => {
                let pending = std::mem::take(&mut state.dmabuf_pending_formats);
                if !pending.is_empty() {
                    state.dmabuf_formats = pending;
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpLinuxBufferParamsV1, ()> for Display {
    fn event(
        state: &mut Self,
        _: &ZwpLinuxBufferParamsV1,
        event: zwp_linux_buffer_params_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_linux_buffer_params_v1::Event::Failed = event {
            log::warn!("compositor rejected direct zwp_linux_dmabuf_v1 import; falling back to EGL");
            state.dmabuf_import_failed = true;
        }
    }
}

/// Validates a [`gpu::DmaBufDesc`] before passing its fds/planes to `zwp_linux_buffer_params_v1`.
fn validate_wayland_dmabuf_desc(desc: &gpu::DmaBufDesc) -> Result<(), String> {
    if desc.width == 0 || desc.height == 0 || desc.width > i32::MAX as u32 || desc.height > i32::MAX as u32 {
        return Err(format!("invalid dmabuf size {}x{}", desc.width, desc.height));
    }
    if desc.fourcc == 0 {
        return Err("dmabuf fourcc must be non-zero".to_owned());
    }
    if !(1..=4).contains(&desc.plane_count) {
        return Err(format!("dmabuf plane count {} out of range 1..=4", desc.plane_count));
    }
    for (idx, plane) in desc.planes[..usize::from(desc.plane_count)].iter().enumerate() {
        if plane.fd < 0 {
            return Err(format!("dmabuf plane {idx} has invalid fd {}", plane.fd));
        }
        if plane.stride == 0 {
            return Err(format!("dmabuf plane {idx} has zero stride"));
        }
    }
    Ok(())
}

/// Creates a `wl_buffer` via `zwp_linux_dmabuf_v1::create_params` + `create_immed`.
fn create_dmabuf_wl_buffer(
    dmabuf: &ZwpLinuxDmabufV1,
    queue: &QueueHandle<Display>,
    head_id: u32,
    desc: &gpu::DmaBufDesc,
    generation: u32,
) -> Result<DirectDmabufBuffer, String> {
    let params = dmabuf.create_params(queue, ());
    let mod_hi = (desc.modifier >> 32) as u32;
    let mod_lo = (desc.modifier & 0xFFFF_FFFF) as u32;
    for (idx, plane) in desc.planes[..usize::from(desc.plane_count)].iter().enumerate() {
        // SAFETY: `validate_wayland_dmabuf_desc` verified `plane.fd >= 0`, and the caller keeps
        // the backing `OwnedFd` alive across this call (`add` duplicates the fd into the socket).
        let fd = unsafe { BorrowedFd::borrow_raw(plane.fd) };
        params.add(fd, idx as u32, plane.offset, plane.stride, mod_hi, mod_lo);
    }
    let tag = DmabufBufferTag { head_id, buffer_id: desc.buffer_id, generation };
    let buffer = params.create_immed(
        desc.width as i32,
        desc.height as i32,
        desc.fourcc,
        zwp_linux_buffer_params_v1::Flags::empty(),
        queue,
        tag,
    );
    params.destroy();
    Ok(DirectDmabufBuffer(buffer))
}

/// Maps and reads the read-only format table fd delivered by `zwp_linux_dmabuf_feedback_v1`.
fn read_dmabuf_format_table(fd: &OwnedFd, size: u32) -> Vec<(u32, u64)> {
    const MAX_TABLE_BYTES: usize = 16 * 1024 * 1024;
    let len = size as usize;
    if !(16..=MAX_TABLE_BYTES).contains(&len) {
        return Vec::new();
    }
    // SAFETY: `fd` is a live memfd/shm descriptor from `zwp_linux_dmabuf_feedback_v1`;
    // `PROT_READ | MAP_PRIVATE` is mandated by the protocol, and `munmap` runs before return.
    unsafe {
        let ptr =
            libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_PRIVATE, fd.as_raw_fd(), 0);
        if ptr == libc::MAP_FAILED {
            return Vec::new();
        }
        let slice = std::slice::from_raw_parts(ptr.cast::<u8>(), len);
        let entries = parse_dmabuf_format_table(slice);
        libc::munmap(ptr, len);
        entries
    }
}

/// Parses tightly packed 16-byte `(u32 fourcc, u32 pad, u64 modifier)` entries from a
/// `zwp_linux_dmabuf_feedback_v1` format table.
fn parse_dmabuf_format_table(bytes: &[u8]) -> Vec<(u32, u64)> {
    bytes
        .as_chunks::<16>()
        .0
        .iter()
        .map(|entry| {
            let fourcc = u32::from_ne_bytes([entry[0], entry[1], entry[2], entry[3]]);
            let modifier = u64::from_ne_bytes([
                entry[8], entry[9], entry[10], entry[11], entry[12], entry[13], entry[14], entry[15],
            ]);
            (fourcc, modifier)
        })
        .collect()
}

/// Resolves native-endian `u16` tranche indices against `table` into `out`.
fn collect_dmabuf_tranche(table: &[(u32, u64)], indices: &[u8], out: &mut HashSet<(u32, u64)>) {
    for chunk in indices.as_chunks::<2>().0 {
        let idx = u16::from_ne_bytes([chunk[0], chunk[1]]) as usize;
        if let Some(&pair) = table.get(idx) {
            out.insert(pair);
        }
    }
}

/// Orders advertised modifiers for `fourcc`: non-linear tiled modifiers first, then linear,
/// excluding `DRM_FORMAT_MOD_INVALID`.
#[allow(dead_code)]
fn order_dmabuf_modifiers(formats: &HashSet<(u32, u64)>, fourcc: u32) -> Vec<u64> {
    let mut tiled = Vec::new();
    let mut has_linear = false;
    for &(fmt, modifier) in formats {
        if fmt != fourcc || modifier == gpu::DRM_FORMAT_MOD_INVALID {
            continue;
        }
        if modifier == gpu::DRM_FORMAT_MOD_LINEAR {
            has_linear = true;
        } else {
            tiled.push(modifier);
        }
    }
    tiled.sort_unstable();
    if has_linear {
        tiled.push(gpu::DRM_FORMAT_MOD_LINEAR);
    }
    tiled
}

delegate_noop!(Display: wl_compositor::WlCompositor);
delegate_noop!(Display: ignore wl_shm::WlShm);
delegate_noop!(Display: wl_shm_pool::WlShmPool);
delegate_noop!(Display: zwlr_layer_shell_v1::ZwlrLayerShellV1);
delegate_noop!(Display: WpViewporter);
delegate_noop!(Display: WpViewport);
delegate_noop!(Display: WpFractionalScaleManagerV1);
delegate_noop!(Display: WpSinglePixelBufferManagerV1);
delegate_noop!(Display: wl_region::WlRegion);
delegate_noop!(Display: ignore wl_surface::WlSurface);

/// Scales physical pixel dimensions by `render_scale` (`0.25..=1.0`), rounding down to
/// even dimensions (at least 2 px, never exceeding `phys`).
pub fn scaled_pixels(phys: (u32, u32), render_scale: f32) -> (u32, u32) {
    if render_scale >= 0.999 || !render_scale.is_finite() {
        return phys;
    }
    let s = render_scale.clamp(0.25, 1.0);
    let w = (((phys.0 as f32 * s).round() as u32) & !1).max(2).min(phys.0.max(1));
    let h = (((phys.1 as f32 * s).round() as u32) & !1).max(2).min(phys.1.max(1));
    (w, h)
}

/// Validates a `wp_viewport.set_source` rectangle against `buffer_size` to guarantee the
/// compositor can never raise `wp_viewport::out_of_buffer`.
pub fn valid_viewport_source(
    buffer_size: (u32, u32),
    source: Option<(f64, f64, f64, f64)>,
) -> Option<(f64, f64, f64, f64)> {
    source.filter(|&(x, y, w, h)| {
        x.is_finite()
            && y.is_finite()
            && w.is_finite()
            && h.is_finite()
            && x >= 0.0
            && y >= 0.0
            && w > 0.0
            && h > 0.0
            && x + w <= f64::from(buffer_size.0)
            && y + h <= f64::from(buffer_size.1)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaled_pixels_clamps_and_stays_even() {
        assert_eq!(scaled_pixels((2560, 1440), 1.0), (2560, 1440));
        assert_eq!(scaled_pixels((2560, 1440), 0.75), (1920, 1080));
        assert_eq!(scaled_pixels((2560, 1440), 0.5), (1280, 720));
        assert_eq!(scaled_pixels((2560, 1440), 0.25), (640, 360));
        assert_eq!(scaled_pixels((2560, 1440), 0.1), (640, 360));
        let (w, h) = scaled_pixels((1920, 1080), 0.7);
        assert_eq!((w % 2, h % 2), (0, 0));
    }

    #[test]
    fn viewport_source_rejects_out_of_bounds_rects() {
        assert!(valid_viewport_source((1280, 720), Some((0.0, 0.0, 1280.0, 720.0))).is_some());
        assert!(valid_viewport_source((1280, 720), Some((10.0, 0.0, 1271.0, 720.0))).is_none());
        assert!(valid_viewport_source((1280, 720), Some((-1.0, 0.0, 100.0, 100.0))).is_none());
        assert!(valid_viewport_source((1280, 720), Some((0.0, 0.0, 0.0, 100.0))).is_none());
        assert!(valid_viewport_source((1280, 720), None).is_none());
        // Single-pixel 1x1 pause buffers must reject any stale multi-pixel crop rect.
        assert!(valid_viewport_source((1, 1), Some((0.0, 0.0, 1280.0, 720.0))).is_none());
        assert!(valid_viewport_source((1, 1), None).is_none());
    }

    #[test]
    fn dmabuf_feedback_table_tranche_and_modifier_ordering() {
        let mut table_bytes = Vec::new();
        let push_entry = |buf: &mut Vec<u8>, fourcc: u32, modifier: u64| {
            buf.extend_from_slice(&fourcc.to_ne_bytes());
            buf.extend_from_slice(&0xDEAD_BEEFu32.to_ne_bytes()); // pad ignored
            buf.extend_from_slice(&modifier.to_ne_bytes());
        };
        push_entry(&mut table_bytes, gpu::DRM_FORMAT_XRGB8888, gpu::DRM_FORMAT_MOD_LINEAR);
        push_entry(&mut table_bytes, gpu::DRM_FORMAT_XRGB8888, 0x0300_0000_0060_6014);
        push_entry(&mut table_bytes, gpu::DRM_FORMAT_XRGB8888, gpu::DRM_FORMAT_MOD_INVALID);
        push_entry(&mut table_bytes, gpu::DRM_FORMAT_ARGB8888, 0x0100_0000_0000_0001);
        table_bytes.extend_from_slice(&[0xFF; 5]); // trailing partial entry ignored safely

        let table = parse_dmabuf_format_table(&table_bytes);
        assert_eq!(table.len(), 4);
        assert_eq!(table[0], (gpu::DRM_FORMAT_XRGB8888, gpu::DRM_FORMAT_MOD_LINEAR));
        assert_eq!(table[1], (gpu::DRM_FORMAT_XRGB8888, 0x0300_0000_0060_6014));

        // Tranche referencing valid indices + one out-of-bounds index (99).
        let mut indices = Vec::new();
        for idx in [0u16, 1, 2, 3, 99] {
            indices.extend_from_slice(&idx.to_ne_bytes());
        }
        let mut formats = HashSet::new();
        collect_dmabuf_tranche(&table, &indices, &mut formats);
        assert_eq!(formats.len(), 4);
        assert!(formats.contains(&(gpu::DRM_FORMAT_XRGB8888, 0x0300_0000_0060_6014)));
        assert!(formats.contains(&(gpu::DRM_FORMAT_XRGB8888, gpu::DRM_FORMAT_MOD_LINEAR)));

        // Tiled comes ahead of LINEAR, INVALID is excluded.
        assert_eq!(
            order_dmabuf_modifiers(&formats, gpu::DRM_FORMAT_XRGB8888),
            vec![0x0300_0000_0060_6014, gpu::DRM_FORMAT_MOD_LINEAR]
        );
        assert_eq!(order_dmabuf_modifiers(&formats, gpu::DRM_FORMAT_ARGB8888), vec![0x0100_0000_0000_0001]);
    }

    #[test]
    fn dmabuf_buffer_cache_tracks_releases_evictions_and_drop_all() {
        use std::rc::Rc;

        struct MockBuf {
            gen_id: u32,
            drops: Rc<Cell<usize>>,
        }
        impl Drop for MockBuf {
            fn drop(&mut self) {
                self.drops.set(self.drops.get() + 1);
            }
        }

        let desc = |buffer_id: u64, width: u32| {
            gpu::DmaBufDesc::single_plane(
                buffer_id,
                width,
                1440,
                gpu::DRM_FORMAT_XRGB8888,
                0x0300_0000_0060_6014,
                7,
                0,
                width * 4,
            )
        };

        let drops = Rc::new(Cell::new(0));
        let created = Cell::new(0usize);
        let mut cache: DmabufBufferCache<MockBuf> = DmabufBufferCache::default();
        let mut released = Vec::new();
        let acq = |cache: &mut DmabufBufferCache<MockBuf>,
                   released: &mut Vec<(u32, u64)>,
                   d: &gpu::DmaBufDesc,
                   tok: u64| {
            let drops = drops.clone();
            cache
                .acquire(
                    1,
                    d,
                    tok,
                    |gen_id| {
                        created.set(created.get() + 1);
                        Ok(MockBuf { gen_id, drops })
                    },
                    released,
                )
                .unwrap()
                .gen_id
        };

        // Frame 1 & 2 populate two slots.
        let g1 = acq(&mut cache, &mut released, &desc(10, 2560), 100);
        let g2 = acq(&mut cache, &mut released, &desc(20, 2560), 101);
        assert_eq!(created.get(), 2);

        // Compositor releases buffer 10 -> token 100 returned, wl_buffer stays cached.
        assert_eq!(cache.on_release(10, g1), Some(100));
        assert_eq!(drops.get(), 0);

        // Re-acquiring buffer 10 with new frame token 102 hits cache (0 new wl_buffers).
        assert_eq!(acq(&mut cache, &mut released, &desc(10, 2560), 102), g1);
        assert_eq!(created.get(), 2);
        assert!(released.is_empty());

        // Forced same-token re-attach while buffer 10 is still pinned (102 -> 102) MUST push
        // `(head_id, 102)` into `released` so the redundant DirectHoldTracker refcount drops
        // (`2 -> 1`) while the cache keeps the single on-screen lease (`1 -> 0` on release).
        assert_eq!(acq(&mut cache, &mut released, &desc(10, 2560), 102), g1);
        assert_eq!(created.get(), 2);
        assert_eq!(released, vec![(1, 102)]);
        released.clear();

        // Overwriting an in-use entry with a newer token (102 -> 109) also pushes the old token.
        assert_eq!(acq(&mut cache, &mut released, &desc(10, 2560), 109), g1);
        assert_eq!(created.get(), 2);
        assert_eq!(released, vec![(1, 102)]);
        released.clear();
        // Restore token 102 for the remaining assertions below.
        assert_eq!(acq(&mut cache, &mut released, &desc(10, 2560), 102), g1);
        assert_eq!(released, vec![(1, 109)]);
        released.clear();

        // Evicting in-use buffer 20 defers destroy until wl_buffer.release arrives.
        cache.evict_buffer(20);
        assert_eq!(drops.get(), 0);
        assert_eq!(cache.on_release(20, g2), Some(101));
        assert_eq!(drops.get(), 1);

        // Fill up to cap=4 with idle buffers, then confirm LRU eviction on 5th.
        let g3 = acq(&mut cache, &mut released, &desc(30, 2560), 103);
        let g4 = acq(&mut cache, &mut released, &desc(40, 2560), 104);
        let g5 = acq(&mut cache, &mut released, &desc(50, 2560), 105);
        assert_eq!(cache.on_release(30, g3), Some(103));
        assert_eq!(cache.on_release(40, g4), Some(104));
        assert_eq!(cache.on_release(50, g5), Some(105));
        let _g6 = acq(&mut cache, &mut released, &desc(60, 2560), 106);
        assert_eq!(drops.get(), 2); // buffer 30 evicted as oldest idle LRU

        // retire_all destroys idle entries (40, 50) immediately while keeping in-use (10, 60)
        // alive until wl_buffer.release (or explicit drop_all).
        cache.retire_all();
        assert_eq!(drops.get(), 4);

        // drop_all destroys remaining wl_buffers and returns all still-pinned tokens (102, 106).
        let mut pinned = cache.drop_all();
        pinned.sort_unstable();
        assert_eq!(pinned, vec![102, 106]);
        assert_eq!(drops.get(), 6);
    }
}
