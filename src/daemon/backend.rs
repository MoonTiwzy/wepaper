//! Rendering backends (`GlPipeline` and `Backend`) plus GL post-processing helpers.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use wepaper_engine::scene::FrameInput;
use wepaper_engine::video::{Limits, VideoHub};
use wepaper_engine::{Engine, Options, Wallpaper, gpu};

use super::settings::{Renderer, Settings};
use super::{device, fade, look, plugins};

/// Delay after no scene or enabled output shader plugin needs OpenGL in CPU mode before
/// tearing down the lazy Mesa `llvmpipe` context (reclaiming worker threads + JIT arenas).
const CPU_GL_IDLE_DROP: Duration = Duration::from_secs(5);

/// Live OpenGL state: EGL context, engine, and compiled output passes.
///
/// Always present in GPU mode; initialized lazily in CPU mode only when a scene
/// wallpaper or enabled GLSL output shader plugin actually needs OpenGL.
pub(super) struct GlPipeline {
    // Dropped in declaration order so GL programs/targets/engine free before the EGL context.
    pub(super) shaders: Vec<(String, wepaper_engine::post::PostPass)>,
    pub(super) look_pass: Option<wepaper_engine::post::PostPass>,
    look_pass_tried: bool,
    pub(super) fade_pass: Option<wepaper_engine::post::PostPass>,
    fade_pass_tried: bool,
    pub(super) engine: Engine,
    pub(super) context: gpu::Context,
    /// Head id whose EGL window surface is currently bound, or `None` when surfaceless.
    pub(super) current_surface: Option<u32>,
}

impl GlPipeline {
    pub(super) fn new(
        context: gpu::Context,
        options: Options,
        manifests: &[plugins::Manifest],
        video_threads: u32,
    ) -> Result<Self, String> {
        let mut engine = Engine::new(context.gl(), options).map_err(|e| e.to_string())?;
        engine.videos().set_threads(video_threads);
        let mut shaders = Vec::new();
        for manifest in manifests.iter().filter(|m| m.kind == plugins::Kind::Shader) {
            let compiled = std::fs::read_to_string(manifest.dir.join(&manifest.shader))
                .map_err(|e| e.to_string())
                .and_then(|source| {
                    wepaper_engine::post::PostPass::compile(context.gl(), &source).map_err(|e| e.to_string())
                });
            match compiled {
                Ok(mut pass) => {
                    pass.enabled = manifest.enabled;
                    for (name, value) in &manifest.params {
                        pass.set(name, *value);
                    }
                    shaders.push((manifest.id.clone(), pass));
                }
                Err(why) => log::warn!("shader plugin {}: {why}", manifest.id),
            }
        }
        Ok(Self {
            shaders,
            look_pass: None,
            look_pass_tried: false,
            fade_pass: None,
            fade_pass_tried: false,
            engine,
            context,
            current_surface: None,
        })
    }

    /// Compiles `look_pass` lazily on first non-plain look instead of eagerly at startup.
    pub(super) fn ensure_look_pass(&mut self) -> Option<&mut wepaper_engine::post::PostPass> {
        if !self.look_pass_tried {
            self.look_pass_tried = true;
            let gl = self.context.gl().clone();
            self.look_pass = wepaper_engine::post::PostPass::compile(&gl, look::SHADER)
                .inspect_err(|why| log::warn!("looks: {why}"))
                .ok();
        }
        self.look_pass.as_mut()
    }

    /// Compiles `fade_pass` lazily on first transition ghost instead of eagerly at startup.
    pub(super) fn ensure_fade_pass(&mut self) -> Option<&mut wepaper_engine::post::PostPass> {
        if !self.fade_pass_tried {
            self.fade_pass_tried = true;
            let gl = self.context.gl().clone();
            self.fade_pass = wepaper_engine::post::PostPass::compile(&gl, fade::SHADER)
                .inspect_err(|why| log::warn!("wallpapers change at once: {why}"))
                .ok();
        }
        self.fade_pass.as_mut()
    }

    pub(super) fn make_current_surfaceless(&mut self) -> Result<(), String> {
        if self.current_surface.is_some() {
            self.context.make_current(None).map_err(|e| e.to_string())?;
            self.current_surface = None;
        }
        Ok(())
    }

    pub(super) fn make_current_head(&mut self, head_id: u32, surface: &gpu::Surface) -> Result<(), String> {
        if self.current_surface != Some(head_id) {
            self.context.make_current(Some(surface)).map_err(|e| e.to_string())?;
            self.current_surface = Some(head_id);
        }
        Ok(())
    }

    pub(super) fn invalidate_surface(&mut self, head_id: u32) {
        if self.current_surface == Some(head_id) {
            let _ = self.context.make_current(None);
            self.current_surface = None;
        }
    }

    pub(super) fn has_enabled_shader(&self) -> bool {
        self.shaders.iter().any(|(_, pass)| pass.enabled)
    }

    pub(super) fn shaders_use_time(&self) -> bool {
        self.shaders.iter().any(|(_, pass)| pass.enabled && pass.uses_time())
    }
}

/// Active rendering backend: hardware EGL/GL or Zero-VRAM CPU (`wl_shm` + lazy software GL).
#[allow(clippy::large_enum_variant)]
pub(super) enum Backend {
    Gpu {
        gl: Box<GlPipeline>,
    },
    Cpu {
        sw_videos: VideoHub,
        assets: Option<PathBuf>,
        cache_dir: PathBuf,
        gl: Option<Box<GlPipeline>>,
        /// Reused bottom-up BGRA scratch for software GL -> `wl_shm` readback.
        scratch_bgra: Vec<u8>,
        /// When the lazy software GL context became unused by all scenes and shader plugins.
        gl_idle_since: Option<Instant>,
    },
}

impl Backend {
    pub(super) fn gl(&self) -> Option<&GlPipeline> {
        match self {
            Self::Gpu { gl, .. } => Some(gl),
            Self::Cpu { gl, .. } => gl.as_deref(),
        }
    }

    pub(super) fn gl_mut(&mut self) -> Option<&mut GlPipeline> {
        match self {
            Self::Gpu { gl, .. } => Some(gl),
            Self::Cpu { gl, .. } => gl.as_deref_mut(),
        }
    }

    pub(super) fn description(&self) -> &str {
        match self.gl() {
            Some(gl) => &gl.context.description,
            None => "none (cpu)",
        }
    }

    pub(super) fn gl_memory(&self) -> gpu::Memory {
        self.gl().map_or_else(gpu::Memory::default, |gl| gl.engine.gl().memory())
    }

    pub(super) fn listening(&self) -> bool {
        self.gl().is_some_and(|gl| gl.engine.listening())
    }

    pub(super) fn peak_buffers(&self) -> usize {
        self.gl().map_or(0, |gl| gl.engine.peak_buffers())
    }

    pub(super) fn videos_playing(&self) -> usize {
        match self {
            Self::Gpu { gl, .. } => gl.engine.share().videos.playing(),
            Self::Cpu { sw_videos, gl, .. } => {
                sw_videos.playing() + gl.as_ref().map_or(0, |gl| gl.engine.share().videos.playing())
            }
        }
    }

    pub(super) fn sw_video_cpu_bytes(&self) -> u64 {
        match self {
            Self::Gpu { .. } => 0,
            Self::Cpu { sw_videos, gl, .. } => {
                sw_videos.cpu_bytes() + gl.as_ref().map_or(0, |gl| gl.engine.share().videos.cpu_bytes())
            }
        }
    }

    pub(super) fn invalidate_surface(&mut self, head_id: u32) {
        if let Some(gl) = self.gl_mut() {
            gl.invalidate_surface(head_id);
        }
    }

    pub(super) fn ensure_cpu_gl(
        &mut self,
        settings: &Settings,
        manifests: &[plugins::Manifest],
        auto_max_texture_side: u32,
        video_limits: Limits,
        video_max_width: u32,
    ) -> Result<&mut GlPipeline, String> {
        match self {
            Self::Gpu { gl, .. } => Ok(gl),
            Self::Cpu { assets, cache_dir, gl, gl_idle_since, .. } => {
                *gl_idle_since = None;
                if gl.is_none() {
                    let context = gpu::Context::software().map_err(|e| e.to_string())?;
                    log::info!("software OpenGL initialized: {}", context.description);
                    let options = Options {
                        assets: assets.clone(),
                        cache_dir: Some(cache_dir.clone()),
                        max_texture_side: settings.texture_max_side,
                        compress_textures: false,
                        ..Options::default()
                    };
                    let mut pipeline = GlPipeline::new(
                        context,
                        options,
                        manifests,
                        settings.effective_video_threads(Renderer::Cpu),
                    )?;
                    pipeline.engine.set_auto_max_texture_side(auto_max_texture_side);
                    pipeline.engine.videos().options.hardware_decode = false;
                    pipeline.engine.videos().set_limits(video_limits, video_max_width);
                    pipeline.engine.videos().set_target_fps(f64::from(settings.fps));
                    let (audio, volume) = (!settings.mute && settings.volume > 0.0, settings.volume);
                    pipeline.engine.videos().set_sound(audio, volume);
                    *gl = Some(Box::new(pipeline));
                }
                Ok(gl.as_deref_mut().expect("initialized above"))
            }
        }
    }

    /// Tears down the lazy Mesa `llvmpipe` software GL context after `CPU_GL_IDLE_DROP` with
    /// no active scenes or enabled output shader plugins needing OpenGL.
    ///
    /// Detaches any GL mirrors on `sw_videos` and GL targets on `devices` BEFORE dropping the
    /// EGL context so GL object deletions run while the context is still current, then trims
    /// allocator arenas back to the OS.
    pub(super) fn maybe_drop_cpu_gl(
        &mut self,
        now: Instant,
        gl_needed: bool,
        devices: &mut [device::Device],
        wake: &mut Option<Instant>,
    ) -> bool {
        let Self::Cpu { sw_videos, gl, scratch_bgra, gl_idle_since, .. } = self else {
            return false;
        };
        if gl_needed || gl.is_none() {
            *gl_idle_since = None;
            return false;
        }
        let since = *gl_idle_since.get_or_insert(now);
        let deadline = since + CPU_GL_IDLE_DROP;
        if now < deadline {
            *wake = Some(wake.map_or(deadline, |at| at.min(deadline)));
            return false;
        }
        if let Some(pipeline) = gl.as_mut() {
            let _ = pipeline.make_current_surfaceless();
        }
        sw_videos.detach_gl();
        for dev in devices {
            dev.release_gl_target();
        }
        *gl = None;
        *scratch_bgra = Vec::new();
        *gl_idle_since = None;
        // SAFETY: returns free allocator arenas to the OS; no live pointers are invalidated.
        unsafe { libc::malloc_trim(0) };
        log::info!("dropped idle software OpenGL context");
        true
    }

    pub(super) fn set_video_threads(&mut self, threads: u32) {
        match self {
            Self::Gpu { gl, .. } => gl.engine.videos().set_threads(threads),
            Self::Cpu { sw_videos, gl, .. } => {
                sw_videos.set_threads(threads);
                if let Some(gl) = gl {
                    gl.engine.videos().set_threads(threads);
                }
            }
        }
    }

    pub(super) fn set_video_target_fps(&mut self, max_fps: f64) {
        match self {
            Self::Gpu { gl, .. } => gl.engine.videos().set_target_fps(max_fps),
            Self::Cpu { sw_videos, gl, .. } => {
                sw_videos.set_target_fps(max_fps);
                if let Some(gl) = gl {
                    gl.engine.videos().set_target_fps(max_fps);
                }
            }
        }
    }

    pub(super) fn set_video_sound(&mut self, audio: bool, volume: f32) {
        match self {
            Self::Gpu { gl, .. } => gl.engine.videos().set_sound(audio, volume),
            Self::Cpu { sw_videos, gl, .. } => {
                sw_videos.set_sound(audio, volume);
                if let Some(gl) = gl {
                    gl.engine.videos().set_sound(audio, volume);
                }
            }
        }
    }

    pub(super) fn drain_video_events(&mut self) {
        match self {
            Self::Gpu { gl, .. } => gl.engine.videos().drain_events(),
            Self::Cpu { sw_videos, gl, .. } => {
                sw_videos.drain_events();
                if let Some(gl) = gl {
                    gl.engine.videos().drain_events();
                }
            }
        }
    }

    pub(super) fn optimise_videos(&mut self) -> usize {
        match self {
            Self::Gpu { gl, .. } => gl.engine.videos().optimise(),
            Self::Cpu { sw_videos, gl, .. } => {
                sw_videos.optimise() + gl.as_mut().map_or(0, |gl| gl.engine.videos().optimise())
            }
        }
    }

    pub(super) fn trim(&mut self) {
        match self {
            Self::Gpu { gl, .. } => {
                let _ = gl.make_current_surfaceless();
                gl.engine.trim();
            }
            Self::Cpu { sw_videos, gl, .. } => {
                sw_videos.sweep();
                if let Some(gl) = gl {
                    let _ = gl.make_current_surfaceless();
                    gl.engine.trim();
                }
            }
        }
    }

    pub(super) fn trim_paused(&mut self) {
        match self {
            Self::Gpu { gl, .. } => {
                let _ = gl.make_current_surfaceless();
                gl.engine.videos().trim_paused();
                gl.engine.trim();
                // SAFETY: the GL context was just made current on this thread.
                unsafe { glow::HasContext::finish(gl.engine.gl().raw()) };
            }
            Self::Cpu { sw_videos, gl, .. } => {
                sw_videos.trim_paused();
                if let Some(gl) = gl {
                    let _ = gl.make_current_surfaceless();
                    gl.engine.videos().trim_paused();
                    gl.engine.trim();
                }
            }
        }
    }

    /// Flushes and completes pending GL deletions on hardware GPU contexts after
    /// detaching a scene/wallpaper so freed driver allocations settle before the next load.
    pub(super) fn finish_gl(&mut self) {
        if let Self::Gpu { gl, .. } = self
            && gl.make_current_surfaceless().is_ok()
        {
            // SAFETY: the GL context was just made current on this thread.
            unsafe { glow::HasContext::finish(gl.engine.gl().raw()) };
        }
    }

    pub(super) fn push_waker_fds(&self, out: &mut Vec<libc::pollfd>) -> (Option<usize>, Option<usize>) {
        match self {
            Self::Gpu { gl, .. } => {
                let idx = gl.engine.share().videos.waker().map(|w| {
                    let pos = out.len();
                    out.push(libc::pollfd { fd: w.fd(), events: libc::POLLIN, revents: 0 });
                    pos
                });
                (idx, None)
            }
            Self::Cpu { sw_videos, gl, .. } => {
                let idx1 = sw_videos.waker().map(|w| {
                    let pos = out.len();
                    out.push(libc::pollfd { fd: w.fd(), events: libc::POLLIN, revents: 0 });
                    pos
                });
                let idx2 = gl.as_ref().and_then(|gl| gl.engine.share().videos.waker()).map(|w| {
                    let pos = out.len();
                    out.push(libc::pollfd { fd: w.fd(), events: libc::POLLIN, revents: 0 });
                    pos
                });
                (idx1, idx2)
            }
        }
    }

    pub(super) fn has_waker(&self) -> bool {
        match self {
            Self::Gpu { gl, .. } => gl.engine.share().videos.waker().is_some(),
            Self::Cpu { sw_videos, .. } => sw_videos.waker().is_some(),
        }
    }

    pub(super) fn has_gl_waker(&self) -> bool {
        self.gl().is_some_and(|gl| gl.engine.share().videos.waker().is_some())
    }

    pub(super) fn drain_wakers(
        &mut self,
        fds: &[libc::pollfd],
        idx1: Option<usize>,
        idx2: Option<usize>,
    ) -> bool {
        let mut woke = false;
        match self {
            Self::Gpu { gl, .. } => {
                if let (Some(i), Some(waker)) = (idx1, gl.engine.share().videos.waker())
                    && fds.get(i).is_some_and(|p| p.revents != 0)
                {
                    waker.drain();
                    woke = true;
                }
            }
            Self::Cpu { sw_videos, gl, .. } => {
                if let (Some(i), Some(waker)) = (idx1, sw_videos.waker())
                    && fds.get(i).is_some_and(|p| p.revents != 0)
                {
                    waker.drain();
                    woke = true;
                }
                if let (Some(i), Some(waker)) =
                    (idx2, gl.as_ref().and_then(|gl| gl.engine.share().videos.waker()))
                    && fds.get(i).is_some_and(|p| p.revents != 0)
                {
                    waker.drain();
                    woke = true;
                }
            }
        }
        woke
    }
}

/// Runs `look_pass` + enabled output `shaders` over `frame` into `to`, avoiding heap
/// allocation for up to 16 passes.
pub(super) fn apply_post(
    engine: &mut Engine,
    look_pass: Option<&wepaper_engine::post::PostPass>,
    shaders: &[(String, wepaper_engine::post::PostPass)],
    frame: &gpu::Target,
    to: Option<glow::Framebuffer>,
    size: (u32, u32),
    time: f32,
) {
    let total = usize::from(look_pass.is_some()) + shaders.len();
    if total == 0 {
        frame.blit(to, size);
        return;
    }
    if total <= 16 {
        let mut stack: [Option<&wepaper_engine::post::PostPass>; 16] = [None; 16];
        let mut len = 0;
        if let Some(pass) = look_pass {
            stack[len] = Some(pass);
            len += 1;
        }
        for (_, pass) in shaders {
            stack[len] = Some(pass);
            len += 1;
        }
        let first = stack[0].expect("total > 0");
        let mut refs = [first; 16];
        for (dst, src) in refs[..len].iter_mut().zip(&stack[..len]) {
            *dst = src.expect("filled");
        }
        engine.post(&refs[..len], frame, to, size, time);
    } else {
        let passes: Vec<&wepaper_engine::post::PostPass> =
            look_pass.into_iter().chain(shaders.iter().map(|(_, pass)| pass)).collect();
        engine.post(&passes, frame, to, size, time);
    }
}

/// Prepares the lazy `look_pass` for `look` and returns whether any post-process pass runs.
fn prepare_post_passes(gl: &mut GlPipeline, look: look::Look) -> bool {
    if !look.plain_picture() {
        if let Some(pass) = gl.ensure_look_pass() {
            pass.enabled = true;
            look.apply(pass);
        }
    } else if let Some(pass) = &mut gl.look_pass {
        pass.enabled = false;
    }
    gl.shaders.iter().any(|(_, pass)| pass.enabled) || gl.look_pass.as_ref().is_some_and(|pass| pass.enabled)
}

/// Draws `wallpaper` for `input` into `to` (`None`: the current surface) of `size`,
/// through the output's look and output shaders using pooled staging targets.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_wallpaper(
    gl: &mut GlPipeline,
    wallpaper: &mut Wallpaper,
    look: look::Look,
    clock: f64,
    input: &FrameInput,
    to: Option<glow::Framebuffer>,
    size: (u32, u32),
    force: bool,
    stepped: bool,
) -> bool {
    if !prepare_post_passes(gl, look) {
        return if stepped {
            gl.engine.draw_wallpaper(wallpaper, input, to, size, force)
        } else {
            wallpaper.draw(&mut gl.engine, input, to, size, force)
        };
    }
    let staging = match gl.engine.pool().take(size.0, size.1, gpu::TextureFormat::Rgba8) {
        Ok(target) => target,
        Err(error) => {
            log::warn!("{error}");
            return if stepped {
                gl.engine.draw_wallpaper(wallpaper, input, to, size, force)
            } else {
                wallpaper.draw(&mut gl.engine, input, to, size, force)
            };
        }
    };
    let drew = if stepped {
        gl.engine.draw_wallpaper(wallpaper, input, Some(staging.framebuffer()), size, force)
    } else {
        wallpaper.draw(&mut gl.engine, input, Some(staging.framebuffer()), size, force)
    };
    if drew {
        apply_post(&mut gl.engine, gl.look_pass.as_ref(), &gl.shaders, &staging, to, size, clock as f32);
    }
    gl.engine.pool().give(staging);
    drew
}

/// Presents an already-rendered `shared_target` onto `to` of `size`, applying `look` and
/// any enabled output `shaders` (or blitting directly when plain).
pub(super) fn present_shared_target(
    gl: &mut GlPipeline,
    shared_target: &gpu::Target,
    look: look::Look,
    clock: f64,
    to: Option<glow::Framebuffer>,
    size: (u32, u32),
) {
    if prepare_post_passes(gl, look) {
        apply_post(&mut gl.engine, gl.look_pass.as_ref(), &gl.shaders, shared_target, to, size, clock as f32);
    } else {
        shared_target.blit(to, size);
    }
}
