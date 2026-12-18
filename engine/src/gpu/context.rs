//! The handle everything draws through: capabilities, accounting, cached state.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use glow::HasContext;
use khronos_egl as egl;

use super::Target;
use super::dmabuf::{DmaBufDesc, DrmDeviceId, filter_2d_modifiers};
use super::egl::{Egl, EglBridge, EglImageHandle};

/// Something the GPU or its driver refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuError(pub String);

impl std::fmt::Display for GpuError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for GpuError {}

/// What the context can do.
#[derive(Debug, Clone, Default)]
pub struct Caps {
    /// The GPU's vendor as the driver gives it.
    pub vendor: String,
    /// The GPU's name as the driver gives it.
    pub renderer: String,
    /// The OpenGL version string.
    pub version: String,
    /// Whether the context draws on a software renderer (`llvmpipe`, `softpipe`, `swrast`, `lavapipe`).
    pub software: bool,
    /// DXT textures can be used compressed.
    pub s3tc: bool,
    /// Linked programs can be saved and restored.
    pub program_binary: bool,
    /// The largest texture side.
    pub max_texture_size: u32,
    /// Shaders without a `#version` compile with HLSL's implicit conversions allowed.
    pub lenient_shaders: bool,
    /// `glCopyImageSubData` is available (OpenGL 4.3+ or `GL_ARB_copy_image`).
    pub copy_image: bool,
    /// Linux DMA-BUF images can be imported into `GL_TEXTURE_2D` via `EGLImage`.
    pub dmabuf_import: bool,
    /// Explicit DRM format modifiers can be queried and supplied on DMA-BUF import.
    pub dmabuf_modifiers: bool,
    /// DRM device node backing the active EGL display, when available.
    pub drm_device: Option<DrmDeviceId>,
}

/// Whether a GL `RENDERER` string names a software rasteriser.
pub(crate) fn is_software_renderer(renderer: &str) -> bool {
    let lower = renderer.to_ascii_lowercase();
    lower.contains("llvmpipe")
        || lower.contains("softpipe")
        || lower.contains("swrast")
        || lower.contains("lavapipe")
}

/// What video memory is counted under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryClass {
    /// Pictures loaded from wallpapers.
    Textures,
    /// Buffers the engine draws into.
    Targets,
    /// Video frames.
    Video,
}

/// Bytes of video memory the engine has allocated, by what for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Memory {
    /// Pictures loaded from wallpapers.
    pub textures: u64,
    /// Buffers the engine draws into.
    pub targets: u64,
    /// Video frames.
    pub video: u64,
}

/// How a draw combines with what is already there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Blend {
    /// Replace.
    #[default]
    None,
    /// Straight alpha.
    Alpha,
    /// Add, scaled by alpha.
    Additive,
    /// Alpha of premultiplied colour.
    Premultiplied,
}

/// Whether draws test against depth and write it. Only scenes with a perspective
/// camera ever turn either on; everything else draws with GL's default, both off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Depth {
    /// Draw only where nothing nearer was drawn.
    pub test: bool,
    /// Keep how near what is drawn is.
    pub write: bool,
}

#[derive(Default)]
struct State {
    program: Option<glow::Program>,
    textures: [Option<glow::Texture>; 16],
    unit: u32,
    blend: Option<Blend>,
    depth: Option<Depth>,
    cull: Option<bool>,
    scissor: Option<Option<[i32; 4]>>,
    framebuffer: Option<Option<glow::Framebuffer>>,
    viewport: (i32, i32),
}

/// Looks a GL function up by name; what foreign renderers (libmpv) are handed.
pub(crate) type Loader = Box<dyn Fn(&std::ffi::CStr) -> *const std::ffi::c_void>;

struct Shared {
    raw: glow::Context,
    loader: Loader,
    egl: Option<EglBridge>,
    caps: Caps,
    memory: Cell<Memory>,
    state: RefCell<State>,
    cache_dir: RefCell<Option<PathBuf>>,
}

/// A cheap, cloneable handle to the context's functions.
///
/// It caches the bindings it made, so asking for a state that is already set costs
/// nothing; everything in the engine goes through it for that reason.
#[derive(Clone)]
pub struct Gl(Rc<Shared>);

impl Gl {
    /// Tells GL that rows of pixels follow each other without padding. This is set
    /// before every upload and readback and not once: libmpv, drawing in this
    /// context, puts the alignment back to 4, which shears every texture whose rows
    /// are not a multiple of four bytes (text, greyscale pictures).
    pub(super) fn tight_rows(&self) {
        // SAFETY: plain state on the current context.
        unsafe {
            self.raw().pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            self.raw().pixel_store_i32(glow::PACK_ALIGNMENT, 1);
        }
    }

    /// Sets the pack alignment for pixel readbacks (4 for 4-byte pixel formats).
    pub(super) fn pack_alignment(&self, alignment: i32) {
        // SAFETY: plain state on the current context.
        unsafe {
            self.raw().pixel_store_i32(glow::PACK_ALIGNMENT, alignment);
        }
    }

    pub(super) fn new(
        raw: glow::Context,
        compatibility: bool,
        loader: Loader,
        egl: Rc<Egl>,
        display: egl::Display,
        bridge_alive: Rc<Cell<bool>>,
    ) -> Self {
        // SAFETY: the context `raw` was loaded from is current (the caller made it so).
        let (caps, egl_bridge) = unsafe {
            let extensions = raw.supported_extensions();
            let vendor = raw.get_parameter_string(glow::VENDOR);
            let renderer = raw.get_parameter_string(glow::RENDERER);
            let version = raw.get_parameter_string(glow::VERSION);
            let gl_version = raw.version();
            let software = is_software_renderer(&renderer);
            let copy_image = ((!gl_version.is_embedded && (gl_version.major, gl_version.minor) >= (4, 3))
                || extensions.contains("GL_ARB_copy_image"))
                && !loader(c"glCopyImageSubData").is_null();
            let (dmabuf_import, dmabuf_modifiers, drm_device, egl_bridge) = if software {
                (false, false, None, None)
            } else {
                let bridge = EglBridge::probe(egl, display, bridge_alive, extensions, &loader);
                let dmabuf_import = bridge.can_import_dmabuf();
                let dmabuf_modifiers = dmabuf_import && bridge.has_dmabuf_modifiers();
                let drm_device = bridge.query_drm_device();
                (dmabuf_import, dmabuf_modifiers, drm_device, Some(bridge))
            };
            let caps = Caps {
                // NVIDIA's compiler, given no #version in a compatibility context, takes
                // HLSL's implicit conversions with a warning instead of an error.
                lenient_shaders: compatibility && vendor.contains("NVIDIA"),
                vendor,
                renderer,
                version,
                software,
                s3tc: extensions.contains("GL_EXT_texture_compression_s3tc"),
                program_binary: extensions.contains("GL_ARB_get_program_binary")
                    && raw.get_parameter_i32(glow::NUM_PROGRAM_BINARY_FORMATS) > 0,
                max_texture_size: raw.get_parameter_i32(glow::MAX_TEXTURE_SIZE).max(0) as u32,
                copy_image,
                dmabuf_import,
                dmabuf_modifiers,
                drm_device,
            };
            (caps, egl_bridge)
        };
        Self(Rc::new(Shared {
            raw,
            loader,
            egl: egl_bridge,
            caps,
            memory: Cell::default(),
            state: RefCell::default(),
            cache_dir: RefCell::default(),
        }))
    }

    /// The raw functions, for what the cache does not cover.
    pub fn raw(&self) -> &glow::Context {
        &self.0.raw
    }

    /// The address of the GL function called `name`, null when there is none.
    pub(crate) fn proc_address(&self, name: &std::ffi::CStr) -> *const std::ffi::c_void {
        (self.0.loader)(name)
    }

    /// What the context can do.
    pub fn caps(&self) -> &Caps {
        &self.0.caps
    }

    /// DRM device node backing the active EGL display, when available.
    pub fn drm_device(&self) -> Option<&DrmDeviceId> {
        self.0.caps.drm_device.as_ref()
    }

    /// Queries `(modifier, external_only)` pairs supported by EGL for DRM `fourcc`.
    ///
    /// Callers targeting `GL_TEXTURE_2D` must filter `!external_only` (or use
    /// [`query_dmabuf_2d_modifiers`](Self::query_dmabuf_2d_modifiers)). Returns an empty
    /// vector on software renderers or when `EGL_EXT_image_dma_buf_import_modifiers` is absent.
    pub fn query_dmabuf_modifiers(&self, fourcc: u32) -> Vec<(u64, bool)> {
        if !self.0.caps.dmabuf_modifiers {
            return Vec::new();
        }
        self.0.egl.as_ref().map_or_else(Vec::new, |bridge| bridge.query_dmabuf_modifiers(fourcc))
    }

    /// Queries DRM format modifiers usable with `GL_TEXTURE_2D` (`!external_only`) for `fourcc`,
    /// ordering non-linear tiled modifiers ahead of `DRM_FORMAT_MOD_LINEAR`.
    pub fn query_dmabuf_2d_modifiers(&self, fourcc: u32) -> Vec<u64> {
        filter_2d_modifiers(&self.query_dmabuf_modifiers(fourcc))
    }

    pub(super) fn create_dmabuf_image(&self, desc: &DmaBufDesc) -> Result<EglImageHandle, GpuError> {
        let Some(bridge) = self.0.egl.as_ref() else {
            return Err(GpuError("this OpenGL context cannot import DMA-BUF textures".to_owned()));
        };
        bridge.create_dmabuf_image(desc)
    }

    pub(super) fn destroy_egl_image(&self, handle: EglImageHandle) {
        if let Some(bridge) = self.0.egl.as_ref() {
            bridge.destroy_image(handle);
        }
    }

    pub(super) fn has_egl_image_oes(&self) -> bool {
        self.0.egl.as_ref().is_some_and(EglBridge::has_oes_target)
    }

    pub(super) fn has_egl_image_ext_storage(&self) -> bool {
        self.0.egl.as_ref().is_some_and(EglBridge::has_ext_storage)
    }

    pub(super) fn bind_egl_image_oes(&self, handle: EglImageHandle) -> Result<(), GpuError> {
        let Some(bridge) = self.0.egl.as_ref() else {
            return Err(GpuError("this OpenGL context cannot import DMA-BUF textures".to_owned()));
        };
        bridge.bind_image_oes(handle)
    }

    pub(super) fn bind_egl_image_ext_storage(&self, handle: EglImageHandle) -> Result<(), GpuError> {
        let Some(bridge) = self.0.egl.as_ref() else {
            return Err(GpuError("this OpenGL context cannot import DMA-BUF textures".to_owned()));
        };
        bridge.bind_image_ext_storage(handle)
    }

    /// Video memory allocated through this handle.
    pub fn memory(&self) -> Memory {
        self.0.memory.get()
    }

    /// Where linked programs are kept between runs; `None` keeps none.
    pub fn set_cache_dir(&self, dir: Option<PathBuf>) {
        *self.0.cache_dir.borrow_mut() = dir;
    }

    pub(super) fn cache_dir(&self) -> Option<PathBuf> {
        self.0.cache_dir.borrow().clone()
    }

    pub(crate) fn account(&self, class: MemoryClass, bytes: i64) {
        let mut memory = self.0.memory.get();
        let slot = match class {
            MemoryClass::Textures => &mut memory.textures,
            MemoryClass::Targets => &mut memory.targets,
            MemoryClass::Video => &mut memory.video,
        };
        *slot = slot.saturating_add_signed(bytes);
        self.0.memory.set(memory);
    }

    /// Forgets the cached framebuffer and viewport: another surface is current now,
    /// or foreign code (libmpv) drew with the context.
    pub fn surface_changed(&self) {
        let mut state = self.0.state.borrow_mut();
        state.framebuffer = None;
        state.viewport = (0, 0);
    }

    /// Points drawing to the default framebuffer at the surface's back buffer.
    pub(super) fn draw_to_back_buffer(&self) {
        // SAFETY: plain state changes on the current context, with a surface bound.
        unsafe {
            self.0.raw.bind_framebuffer(glow::FRAMEBUFFER, None);
            self.0.raw.draw_buffer(glow::BACK);
            self.0.raw.read_buffer(glow::BACK);
        }
    }

    /// Forgets everything cached: foreign code used the context.
    pub fn invalidate(&self) {
        *self.0.state.borrow_mut() = State::default();
    }

    /// Makes `program` the one that draws.
    pub fn use_program(&self, program: glow::Program) {
        let mut state = self.0.state.borrow_mut();
        if state.program != Some(program) {
            state.program = Some(program);
            // SAFETY: `program` is a live program of this context.
            unsafe { self.0.raw.use_program(Some(program)) };
        }
    }

    /// Binds `texture` to texture unit `unit`.
    pub fn bind_texture(&self, unit: u32, texture: glow::Texture) {
        let mut state = self.0.state.borrow_mut();
        let slot = unit as usize;
        if slot < state.textures.len() && state.textures[slot] == Some(texture) {
            return;
        }
        // SAFETY: `texture` is a live texture of this context; `unit` is within the 16 units GL 3.3 guarantees.
        unsafe {
            if state.unit != unit {
                state.unit = unit;
                self.0.raw.active_texture(glow::TEXTURE0 + unit);
            }
            self.0.raw.bind_texture(glow::TEXTURE_2D, Some(texture));
        }
        if slot < state.textures.len() {
            state.textures[slot] = Some(texture);
        }
    }

    /// Forgets that `texture` is bound anywhere (it is about to be deleted or respecified).
    pub(super) fn forget_texture(&self, texture: glow::Texture) {
        for slot in &mut self.0.state.borrow_mut().textures {
            if *slot == Some(texture) {
                *slot = None;
            }
        }
    }

    /// Restricts subsequent draws to pixel rectangle `[x0, y0, x1, y1]` (GL bottom-left
    /// origin, exclusive upper bounds), or disables `GL_SCISSOR_TEST` when `None`.
    pub fn set_scissor(&self, rect: Option<[i32; 4]>) {
        let mut state = self.0.state.borrow_mut();
        if state.scissor == Some(rect) {
            return;
        }
        let was_enabled = matches!(state.scissor, Some(Some(_)));
        state.scissor = Some(rect);
        let gl = &self.0.raw;
        // SAFETY: plain state changes on the current context.
        unsafe {
            match rect {
                Some([x0, y0, x1, y1]) => {
                    if !was_enabled {
                        gl.enable(glow::SCISSOR_TEST);
                    }
                    gl.scissor(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0));
                }
                None => gl.disable(glow::SCISSOR_TEST),
            }
        }
    }

    /// Copies the picture of one framebuffer onto another (`None`: the current
    /// surface), scaled when their sizes differ.
    pub fn copy_framebuffer(
        &self,
        from: Option<glow::Framebuffer>,
        from_size: (u32, u32),
        to: Option<glow::Framebuffer>,
        to_size: (u32, u32),
    ) {
        self.set_scissor(None);
        let filter = if from_size == to_size { glow::NEAREST } else { glow::LINEAR };
        // SAFETY: both framebuffers are alive (or the surface's), and the rectangles are their sizes.
        unsafe {
            let gl = &self.0.raw;
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, from);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, to);
            gl.blit_framebuffer(
                0,
                0,
                from_size.0 as i32,
                from_size.1 as i32,
                0,
                0,
                to_size.0 as i32,
                to_size.1 as i32,
                glow::COLOR_BUFFER_BIT,
                filter,
            );
        }
        self.surface_changed();
    }

    /// Copies pixel sub-rectangle `rect = [x0, y0, x1, y1]` (GL bottom-left origin,
    /// exclusive upper bounds) 1:1 from `from` to `to` (`None`: the current surface).
    pub fn copy_framebuffer_rect(
        &self,
        from: Option<glow::Framebuffer>,
        to: Option<glow::Framebuffer>,
        rect: [i32; 4],
    ) {
        let [x0, y0, x1, y1] = rect;
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        self.set_scissor(None);
        // SAFETY: both framebuffers are alive (or the surface's) and `rect` is non-empty.
        unsafe {
            let gl = &self.0.raw;
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, from);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, to);
            gl.blit_framebuffer(x0, y0, x1, y1, x0, y0, x1, y1, glow::COLOR_BUFFER_BIT, glow::NEAREST);
        }
        self.surface_changed();
    }

    /// Copies pixel sub-rectangle `rect = [x0, y0, x1, y1]` (GL bottom-left origin,
    /// exclusive upper bounds) from `src` to the same coordinates in `dst`.
    ///
    /// Uses `glCopyImageSubData` when supported and both targets share a texture format
    /// (avoiding framebuffer rebinds); falls back to [`copy_framebuffer_rect`](Self::copy_framebuffer_rect).
    pub fn copy_target_subrect(&self, src: &Target, dst: &Target, rect: [i32; 4]) {
        if src.texture.raw() == dst.texture.raw() {
            return;
        }
        let max_w = src.width().min(dst.width()) as i32;
        let max_h = src.height().min(dst.height()) as i32;
        let x0 = rect[0].clamp(0, max_w);
        let y0 = rect[1].clamp(0, max_h);
        let x1 = rect[2].clamp(x0, max_w);
        let y1 = rect[3].clamp(y0, max_h);
        let (w, h) = (x1 - x0, y1 - y0);
        if w <= 0 || h <= 0 {
            return;
        }
        if self.0.caps.copy_image && src.texture.format == dst.texture.format {
            // SAFETY: `copy_image` verified OpenGL 4.3+ / `GL_ARB_copy_image` and a non-null
            // `glCopyImageSubData` pointer; both textures share a format and `[x0..x1, y0..y1]`
            // is clamped inside both level-0 bounds.
            unsafe {
                self.0.raw.copy_image_sub_data(
                    src.texture.raw(),
                    glow::TEXTURE_2D,
                    0,
                    x0,
                    y0,
                    0,
                    dst.texture.raw(),
                    glow::TEXTURE_2D,
                    0,
                    x0,
                    y0,
                    0,
                    w,
                    h,
                    1,
                );
            }
        } else {
            self.copy_framebuffer_rect(Some(src.framebuffer()), Some(dst.framebuffer()), [x0, y0, x1, y1]);
        }
    }

    /// Sends everything drawn so far to the GPU and sleeps until it is done.
    ///
    /// Presenting a frame the GPU is still working on makes some drivers wait for
    /// it by spinning a CPU core. Waiting here, asleep, costs nothing; what comes
    /// after finds the work done.
    ///
    /// Returns how long the GPU took, so that a caller whose frames are light can
    /// stop asking: for those the naps cost more than the spin they avoid.
    pub fn wait_for_gpu(&self, patience: std::time::Duration) -> std::time::Duration {
        if self.0.caps.software {
            // A software rasteriser completes synchronously: fences and naps only add jitter.
            return std::time::Duration::ZERO;
        }
        let gl = &self.0.raw;
        let started = std::time::Instant::now();
        // SAFETY: a sync object is made, polled without blocking and deleted, all on the current context.
        unsafe {
            let Ok(fence) = gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0) else {
                return std::time::Duration::ZERO;
            };
            gl.flush();
            let mut nap = std::time::Duration::from_micros(250);
            while !matches!(
                gl.client_wait_sync(fence, 0, 0),
                glow::ALREADY_SIGNALED | glow::CONDITION_SATISFIED
            ) && started.elapsed() < patience
            {
                std::thread::sleep(nap);
                nap = (nap * 2).min(std::time::Duration::from_millis(1));
            }
            gl.delete_sync(fence);
        }
        started.elapsed()
    }

    /// Inserts a non-blocking GPU fence sync object and flushes the GL command stream so
    /// callers can retire shared DMA-BUF textures once prior draws finish.
    ///
    /// Returns `None` on software renderers (whose draws complete synchronously) or if
    /// the driver declines to allocate a sync object.
    pub fn fence_sync(&self) -> Option<glow::Fence> {
        if self.0.caps.software {
            return None;
        }
        // SAFETY: creates a fence sync object and flushes on the current GL context.
        unsafe {
            let fence = self.0.raw.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0).ok()?;
            self.0.raw.flush();
            Some(fence)
        }
    }

    /// Checks without blocking (`timeout = 0`) whether `fence` has signaled.
    ///
    /// Treats `GL_WAIT_FAILED` as signaled so a broken fence never pins a DMA-BUF forever.
    pub fn poll_sync_signaled(&self, fence: glow::Fence) -> bool {
        // SAFETY: `fence` is a live sync object created on this context.
        unsafe {
            matches!(
                self.0.raw.client_wait_sync(fence, 0, 0),
                glow::ALREADY_SIGNALED | glow::CONDITION_SATISFIED | glow::WAIT_FAILED
            )
        }
    }

    /// Deletes a fence sync object created by [`fence_sync`](Self::fence_sync).
    pub fn delete_sync(&self, fence: glow::Fence) {
        // SAFETY: `fence` is a live sync object created on this context and is not used again.
        unsafe {
            self.0.raw.delete_sync(fence);
        }
    }

    /// Sets how draws blend.
    pub fn set_blend(&self, blend: Blend) {
        let mut state = self.0.state.borrow_mut();
        if state.blend == Some(blend) {
            return;
        }
        state.blend = Some(blend);
        let gl = &self.0.raw;
        // SAFETY: plain state changes on the current context.
        unsafe {
            match blend {
                Blend::None => gl.disable(glow::BLEND),
                Blend::Alpha => {
                    gl.enable(glow::BLEND);
                    gl.blend_func_separate(
                        glow::SRC_ALPHA,
                        glow::ONE_MINUS_SRC_ALPHA,
                        glow::ONE,
                        glow::ONE_MINUS_SRC_ALPHA,
                    );
                }
                Blend::Additive => {
                    gl.enable(glow::BLEND);
                    gl.blend_func_separate(glow::SRC_ALPHA, glow::ONE, glow::ONE, glow::ONE);
                }
                Blend::Premultiplied => {
                    gl.enable(glow::BLEND);
                    gl.blend_func_separate(
                        glow::ONE,
                        glow::ONE_MINUS_SRC_ALPHA,
                        glow::ONE,
                        glow::ONE_MINUS_SRC_ALPHA,
                    );
                }
            }
        }
    }

    /// Sets how draws use depth.
    pub fn set_depth(&self, depth: Depth) {
        let mut state = self.0.state.borrow_mut();
        // GL starts with both off: a context nobody asked for depth stays untouched.
        if state.depth.unwrap_or_default() == depth {
            return;
        }
        state.depth = Some(depth);
        let gl = &self.0.raw;
        // SAFETY: plain state changes on the current context.
        unsafe {
            if depth.test || depth.write {
                // Writing needs the test on; always passing it is "write only".
                gl.enable(glow::DEPTH_TEST);
                gl.depth_func(if depth.test { glow::LEQUAL } else { glow::ALWAYS });
            } else {
                gl.disable(glow::DEPTH_TEST);
            }
            gl.depth_mask(depth.write);
        }
    }

    /// Sets whether triangles facing away are skipped.
    pub fn set_cull(&self, cull: bool) {
        let mut state = self.0.state.borrow_mut();
        if state.cull.unwrap_or(false) == cull {
            return;
        }
        state.cull = Some(cull);
        // SAFETY: plain state changes on the current context.
        unsafe {
            if cull {
                self.0.raw.enable(glow::CULL_FACE);
                self.0.raw.cull_face(glow::BACK);
            } else {
                self.0.raw.disable(glow::CULL_FACE);
            }
        }
    }

    /// Fills whatever is bound with `color` and resets its depth to the farthest.
    pub fn clear_with_depth(&self, color: [f32; 4]) {
        self.set_scissor(None);
        // Depth is only cleared where it may be written.
        let depth = self.0.state.borrow().depth.unwrap_or_default();
        self.set_depth(Depth { test: depth.test, write: true });
        // SAFETY: plain state and a clear on the bound framebuffer.
        unsafe {
            self.0.raw.clear_color(color[0], color[1], color[2], color[3]);
            self.0.raw.clear_depth_f32(1.0);
            self.0.raw.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
        }
        self.set_depth(depth);
    }

    /// Directs drawing at `framebuffer` (`None`: the current surface) with a viewport of `size`.
    pub fn bind_framebuffer(&self, framebuffer: Option<glow::Framebuffer>, size: (u32, u32)) {
        let mut state = self.0.state.borrow_mut();
        let size = (size.0 as i32, size.1 as i32);
        // SAFETY: `framebuffer` is a live framebuffer of this context or the default one.
        unsafe {
            if state.framebuffer != Some(framebuffer) {
                state.framebuffer = Some(framebuffer);
                self.0.raw.bind_framebuffer(glow::FRAMEBUFFER, framebuffer);
            }
            if state.viewport != size {
                state.viewport = size;
                self.0.raw.viewport(0, 0, size.0, size.1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::is_software_renderer;

    #[test]
    fn software_renderers_are_recognised() {
        assert!(is_software_renderer("llvmpipe (LLVM 20.1.0, 256 bits)"));
        assert!(is_software_renderer("softpipe"));
        assert!(is_software_renderer("Mesa swrast"));
        assert!(is_software_renderer("Lavapipe"));
        assert!(!is_software_renderer("NVIDIA GeForce GTX 1060/PCIe/SSE2"));
        assert!(!is_software_renderer("AMD Radeon Graphics (radeonsi)"));
        assert!(!is_software_renderer("Mesa Intel(R) UHD Graphics"));
    }
}
