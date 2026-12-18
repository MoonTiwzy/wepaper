//! Wallpaper loading, transition ghost capture, and plugin/video/scene routing.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use wepaper_engine::doc::{Kind as ProjectKind, Project};
use wepaper_engine::scene::FrameInput;
use wepaper_engine::video::VideoInstance;
use wepaper_engine::{Wallpaper, gpu};

use super::backend::{GlPipeline, paint_wallpaper};
use super::scene_pool::SharedScene;
use super::settings::{Renderer, Shown};
use super::{
    Backend, Daemon, PAGE_PATIENCE, SlotMedia, control, fade, fill_code, fill_to_fit, look, look_framing,
    look_visual_bits, plugins, shm, wayland,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GhostMediaKey {
    Scene(u64),
    Video(usize),
}

/// Cache key for sharing one pooled `Rc<gpu::Target>` ghost across identical outputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GhostShareKey {
    media: GhostMediaKey,
    size: (u32, u32),
    fill: u8,
    look_bits: [u32; 8],
}

/// Validated metadata for a wallpaper folder read purely from disk (zero GPU/state mutation).
struct Preflight {
    canonical_dir: PathBuf,
    is_plugin: bool,
    target_dir: PathBuf,
    target_kind: ProjectKind,
}

/// How [`Daemon::load_prepared`] obtains the transition ghost for an output.
enum PreCapturedGhost {
    /// Capture the ghost from the currently attached media inside `load_prepared`.
    Capture,
    /// Use a ghost already captured before a batch detach (skipping redundant detach).
    Use(Option<fade::Ghost>),
}

/// Reads `project.json` without touching OpenGL so CPU mode can route video and plugin
/// wallpapers without loading EGL/llvmpipe.
fn open_project(wallpaper: &Path) -> Result<(PathBuf, Project), String> {
    let dir = wepaper_engine::locate::wallpaper(&wallpaper.to_string_lossy())
        .ok_or_else(|| format!("no such wallpaper: {}", wallpaper.display()))?;
    let text = std::fs::read(dir.join("project.json"))
        .map_err(|e| format!("{}: {e}", dir.join("project.json").display()))?;
    let document =
        wepaper_json::parse(&String::from_utf8_lossy(&text)).map_err(|e| format!("project.json: {e}"))?;
    Ok((dir, Project::parse(&document)))
}

/// Pure filesystem preflight validation for `wallpaper` (follows `Preset` dependencies).
///
/// Rejects missing folders/files, preset-of-preset cycles, and unsupported kinds before any
/// existing output media is detached.
fn preflight_project(wallpaper: &Path, has_plugin: impl Fn(&str) -> bool) -> Result<Preflight, String> {
    let (dir, project) = open_project(wallpaper)?;
    let canonical_dir = dir.canonicalize().unwrap_or_else(|_| dir.clone());
    if has_plugin(project.kind.name()) {
        return Ok(Preflight {
            canonical_dir: canonical_dir.clone(),
            is_plugin: true,
            target_dir: canonical_dir,
            target_kind: project.kind,
        });
    }
    let (target_dir_raw, target_project) = if project.kind == ProjectKind::Preset {
        let dependency = project
            .dependency
            .as_deref()
            .ok_or_else(|| "the preset does not say which wallpaper it is for".to_owned())?;
        let dep_path = wepaper_engine::locate::wallpaper(dependency)
            .ok_or_else(|| format!("the preset is for wallpaper {dependency}, which is not installed"))?;
        let (dep_dir, dep_proj) = open_project(&dep_path)?;
        if dep_proj.kind == ProjectKind::Preset {
            return Err("a preset of a preset".to_owned());
        }
        (dep_dir, dep_proj)
    } else {
        (dir, project)
    };
    let target_dir = target_dir_raw.canonicalize().unwrap_or_else(|_| target_dir_raw.clone());
    match target_project.kind {
        ProjectKind::Video => {
            let video_path = target_dir_raw.join(&target_project.file);
            if !video_path.is_file() {
                return Err(format!("{} did not open", video_path.display()));
            }
        }
        ProjectKind::Scene => {
            let scene_file = target_dir_raw.join(&target_project.file);
            let pkg_file = target_dir_raw.join("scene.pkg");
            if !scene_file.is_file() && !pkg_file.is_file() {
                return Err(format!("{}: scene files not found", target_dir_raw.display()));
            }
        }
        other => {
            return Err(format!("{} wallpapers are not drawn by the engine", other.name()));
        }
    }
    Ok(Preflight { canonical_dir, is_plugin: false, target_dir, target_kind: target_project.kind })
}

/// Whether switching target outputs should detach old media (letting `SharedScene` and
/// `VulkanDevicePool` drop to 0 active sessions -> `destroy_if_idle()`) BEFORE loading
/// the new wallpaper.
///
/// Prevents 2-session Vulkan Video overlap (`active_sessions: 1 -> 2 -> 1`, never hitting `0`)
/// and cuts peak switch VRAM while preserving reuse when re-showing the same wallpaper and
/// keeping plugin linger behavior intact.
pub(super) fn should_detach_before_load(
    is_plugin: bool,
    any_has_media: bool,
    reuses_existing_target: bool,
) -> bool {
    !is_plugin && any_has_media && !reuses_existing_target
}

impl Daemon {
    /// Returns a GPU ghost target to `TargetPool` once its last `Rc` drops, assuming `gl` is
    /// already current on this thread (does not disturb `gl.current_surface`).
    pub(super) fn retire_ghost_with_gl(gl: &mut GlPipeline, ghost: fade::Ghost, trim_pool: bool) {
        if let fade::GhostPicture::Gpu(target_rc) = ghost.picture
            && let Ok(target) = Rc::try_unwrap(target_rc)
        {
            gl.engine.pool().give(target);
            if trim_pool {
                gl.engine.pool().trim();
            }
        }
    }

    /// Returns a GPU ghost target to `TargetPool` from outside a monitor draw pass.
    pub(super) fn retire_ghost_surfaceless(
        backend: &mut Backend,
        ghost: Option<fade::Ghost>,
        trim_pool: bool,
    ) {
        let Some(ghost) = ghost else { return };
        if let fade::GhostPicture::Gpu(target_rc) = ghost.picture
            && let Ok(target) = Rc::try_unwrap(target_rc)
            && let Some(gl) = backend.gl_mut()
        {
            let can_trim = trim_pool && gl.make_current_surfaceless().is_ok();
            gl.engine.pool().give(target);
            if can_trim {
                gl.engine.pool().trim();
            }
        }
    }

    /// Captures the current monitor image as a `fade::Ghost` right before replacing its wallpaper.
    pub(super) fn capture_ghost(
        &mut self,
        id: u32,
        old_clock: f64,
        transition: Duration,
    ) -> Option<fade::Ghost> {
        let mut cache = Vec::new();
        self.capture_ghost_shared(id, old_clock, transition, &mut cache)
    }

    fn capture_ghost_shared(
        &mut self,
        id: u32,
        old_clock: f64,
        transition: Duration,
        cache: &mut Vec<(GhostShareKey, Rc<gpu::Target>)>,
    ) -> Option<fade::Ghost> {
        if transition.is_zero() {
            return None;
        }
        let head_idx = self.display.heads.iter().position(|h| h.id == id)?;
        let slot = self.slots.get(&id)?;
        if slot.paused || slot.media.is_none() {
            return None;
        }
        let sheet = self.display.heads[head_idx].sheet.as_ref()?;
        if !sheet.is_configured() || sheet.resized {
            return None;
        }
        let target_size = sheet.render_pixels(self.settings.render_scale);
        let pointer = self.display.heads[head_idx].pointer;
        let pointer_down = self.display.heads[head_idx].pointer_down;
        let look = slot.shown.look;
        let fill = slot.shown.fill.unwrap_or(self.settings.fill);
        let now = Instant::now();

        match self.active_renderer {
            Renderer::Gpu => {
                let was_dmabuf = sheet.has_dmabuf_active();
                if sheet.egl.is_none() && !was_dmabuf {
                    return None;
                }
                let size =
                    if sheet.egl.is_some() { sheet.buffer_size.max((1, 1)) } else { target_size.max((1, 1)) };
                let share_key = slot
                    .ghost
                    .is_none()
                    .then(|| match &slot.media {
                        SlotMedia::Scene(sid) => Some(GhostShareKey {
                            media: GhostMediaKey::Scene(*sid),
                            size,
                            fill: fill_code(fill),
                            look_bits: look_visual_bits(&look),
                        }),
                        SlotMedia::Video(Wallpaper::Video(video)) => Some(GhostShareKey {
                            media: GhostMediaKey::Video(Rc::as_ptr(video.stream()) as usize),
                            size,
                            fill: fill_code(fill),
                            look_bits: look_visual_bits(&look),
                        }),
                        _ => None,
                    })
                    .flatten();
                if let Some(key) = share_key
                    && let Some((_, cached)) = cache.iter().find(|(k, _)| *k == key)
                {
                    return Some(fade::Ghost::gpu(Rc::clone(cached), transition));
                }
                let Backend::Gpu { gl, .. } = &mut self.backend else { return None };
                if gl.make_current_surfaceless().is_err() {
                    return None;
                }
                let input =
                    FrameInput { time: old_clock, pointer, pointer_down, daytime: control::daytime() };
                let picture = gl
                    .engine
                    .pool()
                    .take(size.0, size.1, gpu::TextureFormat::Rgba8)
                    .inspect_err(|e| log::warn!("{e}"))
                    .ok()?;
                let to = Some(picture.framebuffer());
                let slot = self.slots.get_mut(&id)?;
                let drew = match &mut slot.media {
                    SlotMedia::Scene(sid) => self.shared_scenes.get_mut(sid).is_some_and(|shared| {
                        shared.wallpaper.set_fill(fill);
                        shared.wallpaper.set_frame(look.frame());
                        paint_wallpaper(
                            gl,
                            &mut shared.wallpaper,
                            look,
                            old_clock,
                            &input,
                            to,
                            size,
                            true,
                            true,
                        )
                    }),
                    SlotMedia::Video(wallpaper) => {
                        if was_dmabuf {
                            wallpaper.flush_direct_to_gl();
                        }
                        paint_wallpaper(gl, wallpaper, look, old_clock, &input, to, size, true, false)
                    }
                    SlotMedia::None => false,
                };
                if !drew {
                    gl.engine.pool().give(picture);
                    return None;
                }
                if let Some(before) = &mut slot.ghost
                    && before.size() == size
                    && let Some(left) = before.left(now)
                    && let Some(prev_target) = before.picture.as_gpu()
                    && gl.ensure_fade_pass().is_some()
                    && let Some(pass) = &mut gl.fade_pass
                {
                    pass.set("u_Amount", left);
                    gl.engine.lay_over(pass, prev_target, to, size);
                }
                let picture = Rc::new(picture);
                if let Some(key) = share_key {
                    cache.push((key, Rc::clone(&picture)));
                }
                Some(fade::Ghost::gpu(picture, transition))
            }
            Renderer::Cpu => {
                // Prefer zero-render capture from the last committed `wl_shm` frame when it already
                // matches the output framing (no viewport sub-rect crop) and target resolution.
                let mut captured: Option<(Vec<u8>, (u32, u32))> = None;
                let uncropped = sheet.viewport_source().is_none();
                if uncropped && sheet.shm.as_ref().is_some_and(|c| c.size() == target_size) {
                    captured = sheet.shm.as_ref().and_then(shm::ShmChain::clone_last_tight);
                }
                // Look up the exact shared CPU pool this head last presented (never an arbitrary one).
                if captured.is_none() && uncropped && sheet.shm_shared {
                    let owner_id = slot.last_shared_frame.0;
                    captured = self
                        .shared_shm
                        .get(&owner_id)
                        .filter(|e| e.chain.size() == target_size && e.chain.has_committed())
                        .and_then(|e| e.chain.clone_last_tight());
                }
                // Fallback for video currently using native viewport source (raw video pixels live
                // directly in `wl_shm` on the zero-copy path, or in `stream.cpu_frame()` otherwise).
                if captured.is_none()
                    && let Some(SlotMedia::Video(Wallpaper::Video(video))) =
                        self.slots.get(&id).map(|s| &s.media)
                {
                    let shm_source = if !uncropped {
                        if sheet.shm_shared {
                            self.shared_shm.get(&slot.last_shared_frame.0).and_then(|e| e.chain.last_frame())
                        } else {
                            sheet.shm.as_ref().and_then(shm::ShmChain::last_frame)
                        }
                    } else {
                        None
                    };
                    let cut_ghost = |src_bytes: &[u8], src_size: (u32, u32), src_stride: usize| {
                        let stride = target_size.0 as usize * 4;
                        let mut pixels = vec![0u8; stride * target_size.1 as usize];
                        wepaper_ipc::Cut::new(src_size, target_size, fill_to_fit(fill), look_framing(&look))
                            .apply_bgra_to_bgra_strided(src_bytes, src_stride, &mut pixels, stride);
                        if !look.plain_picture() {
                            look::apply_cpu_bgra(&mut pixels, stride, target_size.0, target_size.1, &look);
                        }
                        (pixels, target_size)
                    };
                    if let Some((src_bytes, src_size, src_stride)) = shm_source {
                        captured = Some(cut_ghost(src_bytes, src_size, src_stride));
                    } else {
                        let stream = video.stream().borrow();
                        if let Some(frame) = stream.cpu_frame() {
                            captured = Some(cut_ghost(frame.bytes(), frame.size(), frame.stride()));
                        }
                    }
                }
                let (mut pixels, size) = captured?;
                if let Some(slot) = self.slots.get_mut(&id)
                    && let Some(before) = &mut slot.ghost
                    && before.size() == size
                    && let Some(left) = before.left(now)
                    && let Some((prev_px, _)) = before.picture.as_cpu()
                {
                    fade::mix(&mut pixels, prev_px, 1.0 - left);
                }
                Some(fade::Ghost::cpu(pixels, size, transition))
            }
        }
    }

    /// Shows `shown` across all target `ids` without overlapping the old and new wallpapers.
    ///
    /// Preflight-validates `folder` purely on disk first, captures one shared pooled ghost
    /// across identical outputs, detaches all old media and flushes GL/Vulkan reclamation
    /// (`active_sessions -> 0` -> `destroy_if_idle()`), then loads the new wallpaper (rolling
    /// back to each output's previous wallpaper on rare post-detach load errors).
    pub(super) fn show_on_outputs(
        &mut self,
        ids: &[u32],
        folder: &Path,
        shown: &Shown,
    ) -> (bool, Option<String>) {
        let preflight = match preflight_project(folder, |kind| self.plugins.renderer_for(kind).is_some()) {
            Ok(p) => p,
            Err(why) => return (false, Some(why)),
        };

        let any_has_media = ids.iter().any(|id| self.slots.get(id).is_some_and(|s| s.media.is_some()));
        let reuses_existing_target = match preflight.target_kind {
            ProjectKind::Scene => ids.iter().any(|&id| {
                let Some(slot) = self.slots.get(&id) else { return false };
                let Some(sid) = slot.media.scene_id() else { return false };
                let rate_bits = slot.shown.look.rate.to_bits();
                self.shared_scenes.get(&sid).is_some_and(|s| {
                    s.folder == preflight.target_dir
                        && s.properties == shown.properties
                        && s.edits == shown.edits
                        && s.rate_bits == rate_bits
                })
            }),
            ProjectKind::Video => ids.iter().any(|&id| {
                let Some(slot) = self.slots.get(&id) else { return false };
                matches!(slot.media, SlotMedia::Video(_))
                    && slot.shown.wallpaper.as_deref().is_some_and(|w| {
                        let c = w.canonicalize().unwrap_or_else(|_| w.to_owned());
                        c == preflight.canonical_dir || c == preflight.target_dir
                    })
            }),
            _ => false,
        };

        if !should_detach_before_load(preflight.is_plugin, any_has_media, reuses_existing_target) {
            let mut failure = None;
            let mut any = false;
            for &id in ids {
                match self.load_prepared(id, shown, PreCapturedGhost::Capture, true) {
                    Ok(()) => {
                        any = true;
                        if let Some(slot) = self.slots.get_mut(&id) {
                            slot.shown =
                                Shown { fill: slot.shown.fill, look: slot.shown.look, ..shown.clone() };
                        }
                    }
                    Err(why) => failure = failure.or(Some(why)),
                }
            }
            if any {
                self.release();
            }
            return (any, failure);
        }

        struct SavedOutput {
            id: u32,
            prev_shown: Shown,
            was_scene: bool,
            ghost: Option<fade::Ghost>,
        }

        let transition = Duration::from_secs_f32(self.settings.transition);
        let mut ghost_cache: Vec<(GhostShareKey, Rc<gpu::Target>)> = Vec::new();
        let mut saved: Vec<SavedOutput> = Vec::with_capacity(ids.len());
        for &id in ids {
            let (prev_shown, was_scene, old_clock) = match self.slots.get(&id) {
                Some(slot) => {
                    let was_scene = slot.media.scene_id().is_some();
                    let old_clock = match &slot.media {
                        SlotMedia::Scene(sid) => self.shared_scenes.get(sid).map_or(0.0, |s| s.clock),
                        _ => slot.clock,
                    };
                    (slot.shown.clone(), was_scene, old_clock)
                }
                None => continue,
            };
            let ghost = self.capture_ghost_shared(id, old_clock, transition, &mut ghost_cache);
            saved.push(SavedOutput { id, prev_shown, was_scene, ghost });
        }
        drop(ghost_cache);

        let mut detached_any = false;
        for item in &saved {
            self.release_slot_dmabuf(item.id);
            detached_any |= self.detach_slot_media(item.id);
            if let Some(old_ghost) = self.slots.get_mut(&item.id).and_then(|s| s.ghost.take()) {
                Self::retire_ghost_surfaceless(&mut self.backend, Some(old_ghost), false);
            }
        }
        if detached_any {
            self.release();
            self.backend.finish_gl();
        }

        let mut failure = None;
        let mut any = false;
        for item in saved {
            let SavedOutput { id, prev_shown, was_scene, ghost } = item;
            match self.load_prepared(id, shown, PreCapturedGhost::Use(ghost), true) {
                Ok(()) => {
                    any = true;
                    if let Some(slot) = self.slots.get_mut(&id) {
                        let now_scene = slot.media.scene_id().is_some();
                        if was_scene && !now_scene {
                            slot.renew_swapchain = true;
                        }
                        slot.shown = Shown { fill: slot.shown.fill, look: slot.shown.look, ..shown.clone() };
                    }
                }
                Err(why) => {
                    failure = failure.or(Some(why));
                    if prev_shown.wallpaper.is_some() {
                        let _ = self.load_prepared(id, &prev_shown, PreCapturedGhost::Use(None), true);
                    }
                }
            }
        }
        self.release();
        (any, failure)
    }

    /// Loads what `shown` says for an output: the wallpaper, with its property values
    /// and with what was changed inside it. On failure the output keeps what it had.
    pub(super) fn load(&mut self, id: u32, shown: &Shown) -> Result<(), String> {
        self.load_prepared(id, shown, PreCapturedGhost::Capture, false)
    }

    fn load_prepared(
        &mut self,
        id: u32,
        shown: &Shown,
        mut ghost_mode: PreCapturedGhost,
        defer_release: bool,
    ) -> Result<(), String> {
        let Some(folder) = shown.wallpaper.as_deref() else {
            if let PreCapturedGhost::Use(ghost) = ghost_mode {
                Self::retire_ghost_surfaceless(&mut self.backend, ghost, false);
            }
            return Err("there is no wallpaper to load".to_owned());
        };
        let began = Instant::now();
        self.sync_engine_limits();
        let share = self.slots.get(&id).map_or(1.0, |slot| slot.shown.look.volume);
        let initial_volume = self.settings.volume * share;
        let audio_on = !self.settings.mute && initial_volume > 0.0;
        match &mut self.backend {
            Backend::Gpu { gl, .. } => {
                gl.engine.videos().options.audio = audio_on;
                gl.engine.videos().options.volume = initial_volume;
            }
            Backend::Cpu { sw_videos, gl, .. } => {
                sw_videos.options.audio = audio_on;
                sw_videos.options.volume = initial_volume;
                sw_videos.set_target_fps(f64::from(self.settings.fps));
                if let Some(gl) = gl {
                    gl.engine.videos().options.audio = audio_on;
                    gl.engine.videos().options.volume = initial_volume;
                    let scene_fps =
                        if self.settings.fps > 0 { self.settings.fps } else { super::CPU_DEFAULT_SCENE_FPS };
                    gl.engine.videos().set_target_fps(f64::from(scene_fps));
                }
            }
        }

        let (dir, project) = match open_project(folder) {
            Ok(pair) => pair,
            Err(why) => {
                if let PreCapturedGhost::Use(ghost) = ghost_mode {
                    Self::retire_ghost_surfaceless(&mut self.backend, ghost, false);
                }
                return Err(why);
            }
        };
        let kind = project.kind.name();
        let name = self.name_of(id).unwrap_or_default();
        let properties: Vec<(String, wepaper_json::Value)> =
            shown.properties.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let viewport = self.render_viewport(id);
        let rate_bits = self.slots.get(&id).map_or(1.0f32.to_bits(), |s| s.shown.look.rate.to_bits());

        enum Loaded {
            SharedScene(u64),
            Video(Wallpaper),
            Plugin(plugins::Renderer),
        }

        let loaded: Result<Loaded, String> = if let Some(manifest) = self.plugins.renderer_for(kind).cloned()
        {
            let mut arguments: Vec<String> =
                ["--dir", &folder.to_string_lossy(), "--file", &project.file].map(str::to_owned).into();
            let frames = match self.devices.iter_mut().find(|device| device.id == id) {
                Some(device) => {
                    if let Some(slot) = self.slots.get_mut(&id) {
                        slot.renderer = None;
                    }
                    if let Some(gl) = self.backend.gl_mut() {
                        let _ = gl.make_current_surfaceless();
                    }
                    device.release_buffers();
                    let pipe = device.feed().inspect_err(|why| {
                        if let Some(slot) = self.slots.get_mut(&id) {
                            slot.error = Some(why.clone());
                        }
                    })?;
                    arguments.extend([
                        "--frames".to_owned(),
                        format!("{}x{}", device.spec.size.0, device.spec.size.1),
                        "--frames-fd".to_owned(),
                        plugins::FRAMES_FD.to_string(),
                        "--fps".to_owned(),
                        device.spec.fps.to_string(),
                    ]);
                    Some(pipe)
                }
                None => {
                    arguments.extend(
                        [
                            "--output",
                            &name,
                            "--layer",
                            self.settings.layer.name(),
                            "--namespace",
                            wayland::NAMESPACE,
                            "--fps",
                            &self.settings.fps.to_string(),
                            "--fade",
                            &format!("{:.3}", self.settings.transition),
                        ]
                        .map(str::to_owned),
                    );
                    if self.settings.passthrough {
                        arguments.push("--passthrough".to_owned());
                    }
                    None
                }
            };
            arguments.extend(["--volume".to_owned(), format!("{:.0}", self.settings.volume)]);
            arguments.push("--muted".to_owned());
            for (property, value) in &properties {
                arguments.extend(["--property".to_owned(), format!("{property}={}", value.to_json())]);
            }
            self.plugins.render(&manifest, &arguments, frames).map(Loaded::Plugin)
        } else {
            // Check if this is a pure-CPU video (or preset targeting a video) to avoid loading EGL/GL.
            let cpu_video_target = if self.active_renderer == Renderer::Cpu {
                match project.kind {
                    ProjectKind::Video => Some((dir.clone(), project.clone())),
                    ProjectKind::Preset => project
                        .dependency
                        .as_deref()
                        .and_then(wepaper_engine::locate::wallpaper)
                        .and_then(|target| open_project(&target).ok())
                        .filter(|(_, p)| p.kind == ProjectKind::Video),
                    _ => None,
                }
            } else {
                None
            };
            if let Some((vdir, vproject)) = cpu_video_target {
                let Backend::Cpu { sw_videos, .. } = &mut self.backend else {
                    unreachable!("checked active_renderer == Cpu");
                };
                sw_videos
                    .open(&vdir.join(&vproject.file), true)
                    .map(|stream| {
                        Loaded::Video(Wallpaper::Video(Box::new(VideoInstance::open_sw(vproject, stream))))
                    })
                    .map_err(|e| e.to_string())
            } else {
                // Check if an existing `SharedScene` already matches this folder + properties + edits + rate.
                let canonical_folder = dir.canonicalize().unwrap_or_else(|_| dir.clone());
                let reuse_id = if project.kind == ProjectKind::Scene {
                    self.shared_scenes.iter().find_map(|(&sid, s)| {
                        (s.folder == canonical_folder
                            && s.properties == shown.properties
                            && s.edits == shown.edits
                            && s.rate_bits == rate_bits)
                            .then_some(sid)
                    })
                } else {
                    None
                };
                if let Some(sid) = reuse_id {
                    if let Some(shared) = self.shared_scenes.get_mut(&sid) {
                        shared.users += 1;
                        shared.evicted = false;
                        shared.idle_sleeping = false;
                    }
                    Ok(Loaded::SharedScene(sid))
                } else {
                    let (auto_tex, max_width, limits) = self.output_render_limits();
                    let gl = self.backend.ensure_cpu_gl(
                        &self.settings,
                        &self.plugins.manifests,
                        auto_tex,
                        limits,
                        max_width,
                    )?;
                    let _ = gl.make_current_surfaceless();
                    let wallpaper =
                        gl.engine.load(folder, viewport, &properties).map_err(|e| e.to_string())?;
                    match wallpaper {
                        Wallpaper::Video(_) => Ok(Loaded::Video(wallpaper)),
                        mut scene @ Wallpaper::Scene(_) => {
                            for (path, value) in &shown.edits {
                                if let Err(why) = scene.edit(&wepaper_ipc::split_path(path), value) {
                                    log::warn!("{name}: {path} is not set: {why}");
                                }
                            }
                            let activity = scene.activity(&gl.engine);
                            let now = Instant::now();
                            let sid = self.next_scene_id;
                            self.next_scene_id += 1;
                            self.shared_scenes.insert(
                                sid,
                                SharedScene {
                                    folder: canonical_folder,
                                    properties: shown.properties.clone(),
                                    edits: shown.edits.clone(),
                                    rate_bits,
                                    wallpaper: scene,
                                    users: 1,
                                    clock: 0.0,
                                    last_tick: now,
                                    last_daytime_draw: now,
                                    activity,
                                    idle_sleeping: false,
                                    evicted: false,
                                },
                            );
                            Ok(Loaded::SharedScene(sid))
                        }
                    }
                }
            }
        };

        let transition = Duration::from_secs_f32(self.settings.transition);
        if !self.slots.contains_key(&id) {
            if let PreCapturedGhost::Use(ghost) = ghost_mode {
                Self::retire_ghost_surfaceless(&mut self.backend, ghost, false);
            }
            // Output disappeared mid-load: clean up any newly created shared scene ref.
            if let Ok(Loaded::SharedScene(sid)) = loaded
                && let Some(shared) = self.shared_scenes.get_mut(&sid)
            {
                shared.users = shared.users.saturating_sub(1);
                if shared.users == 0 {
                    self.shared_scenes.remove(&sid);
                }
            }
            return Err("the output is gone".to_owned());
        }

        match loaded {
            Ok(made) => {
                let was_scene = self.slots.get(&id).is_some_and(|s| s.media.scene_id().is_some());
                let (new_ghost, had_media) = match &mut ghost_mode {
                    PreCapturedGhost::Capture => {
                        // Capture old clock BEFORE resetting `slot.clock = 0.0` so ghosts don't jump to t=0!
                        let old_clock = match self.slots.get(&id).map(|s| &s.media) {
                            Some(SlotMedia::Scene(sid)) => {
                                self.shared_scenes.get(sid).map_or(0.0, |s| s.clock)
                            }
                            _ => self.slots.get(&id).map_or(0.0, |s| s.clock),
                        };
                        let new_ghost = match &made {
                            Loaded::SharedScene(_) | Loaded::Video(_) => {
                                self.capture_ghost(id, old_clock, transition)
                            }
                            Loaded::Plugin(_) => None,
                        };
                        // Detach previous media AFTER capturing the ghost.
                        self.release_slot_dmabuf(id);
                        let had_media = self.detach_slot_media(id);
                        (new_ghost, had_media)
                    }
                    PreCapturedGhost::Use(pre) => {
                        let pre = pre.take();
                        let new_ghost = match &made {
                            Loaded::SharedScene(_) | Loaded::Video(_) => pre,
                            Loaded::Plugin(_) => {
                                Self::retire_ghost_surfaceless(&mut self.backend, pre, false);
                                None
                            }
                        };
                        (new_ghost, false)
                    }
                };
                let now = Instant::now();
                let slot = self.slots.get_mut(&id).expect("checked above");
                slot.clock = 0.0;
                slot.last_tick = now;
                slot.due = now;
                slot.stale = true;
                slot.error = None;
                slot.rejected_dmabuf_format = None;
                slot.loads += 1;
                slot.title = project.title.clone();
                if slot.paused {
                    slot.paused_since = Some(now);
                    slot.pause_tier = 1;
                }
                let retired_ghost = match made {
                    Loaded::SharedScene(sid) => {
                        let fill = slot.shown.fill.unwrap_or(self.settings.fill);
                        let frame = slot.shown.look.frame();
                        let paused = slot.paused;
                        let retired = std::mem::replace(&mut slot.ghost, new_ghost);
                        slot.media = SlotMedia::Scene(sid);
                        slot.arriving = None;
                        slot.linger = false;
                        if let Some(shared) = self.shared_scenes.get_mut(&sid) {
                            shared.wallpaper.set_fill(fill);
                            shared.wallpaper.set_frame(frame);
                            slot.clock = shared.clock;
                        }
                        self.sync_shared_scene_pause(sid);
                        match self.devices.iter_mut().find(|device| device.id == id) {
                            Some(device) => {
                                if let Some(slot) = self.slots.get_mut(&id) {
                                    slot.renderer = None;
                                }
                                device.unfeed();
                                device.turn(if paused { Duration::ZERO } else { transition });
                            }
                            None => {
                                if let Some(slot) = self.slots.get_mut(&id)
                                    && let Some(mut plugin) = slot.renderer.take()
                                {
                                    plugin.send(&wepaper_json::obj! { "cmd" => "mute", "value" => true });
                                    slot.retiring = Some(plugin);
                                    slot.handed = None;
                                }
                            }
                        }
                        retired
                    }
                    Loaded::Video(mut wallpaper) => {
                        wallpaper.set_fill(slot.shown.fill.unwrap_or(self.settings.fill));
                        wallpaper.set_rate(slot.shown.look.rate);
                        wallpaper.set_frame(slot.shown.look.frame());
                        wallpaper.set_paused(slot.paused);
                        let paused = slot.paused;
                        let retired = std::mem::replace(&mut slot.ghost, new_ghost);
                        if was_scene {
                            slot.renew_swapchain = true;
                        }
                        slot.media = SlotMedia::Video(wallpaper);
                        slot.arriving = None;
                        slot.linger = false;
                        match self.devices.iter_mut().find(|device| device.id == id) {
                            Some(device) => {
                                slot.renderer = None;
                                device.unfeed();
                                device.turn(if paused { Duration::ZERO } else { transition });
                            }
                            None => {
                                if let Some(mut plugin) = slot.renderer.take() {
                                    plugin.send(&wepaper_json::obj! { "cmd" => "mute", "value" => true });
                                    slot.retiring = Some(plugin);
                                    slot.handed = None;
                                }
                            }
                        }
                        retired
                    }
                    Loaded::Plugin(mut renderer) => {
                        if slot.paused {
                            renderer.send(&wepaper_json::obj! { "cmd" => "pause" });
                        }
                        if let Some(device) = self.devices.iter_mut().find(|device| device.id == id) {
                            renderer.send(
                                &slot.shown.look.plugin_frame(slot.shown.fill.unwrap_or(self.settings.fill)),
                            );
                            device.turn(if slot.paused { Duration::ZERO } else { transition });
                        }
                        slot.stage = None;
                        let retired = slot.ghost.take();
                        let is_head = self.display.heads.iter().any(|head| head.id == id);
                        if let Some(mut before) = slot.renderer.replace(renderer)
                            && is_head
                        {
                            before.send(&wepaper_json::obj! { "cmd" => "mute", "value" => true });
                            slot.retiring = Some(before);
                        }
                        if is_head {
                            slot.linger |= had_media;
                            slot.arriving = Some(Instant::now() + PAGE_PATIENCE);
                        }
                        retired
                    }
                };
                Self::retire_ghost_surfaceless(&mut self.backend, retired_ghost, false);
                self.sound_dirty = true;
                if !defer_release {
                    self.release();
                }
                log::info!(
                    "{name}: playing \"{}\" ({}), loaded in {} ms",
                    project.title,
                    folder.display(),
                    began.elapsed().as_millis()
                );
                self.plugins.announce(&plugins::Happening {
                    event: "shown",
                    output: name,
                    wallpaper: folder.to_string_lossy().into_owned(),
                    title: project.title.clone(),
                    kind: kind.to_owned(),
                });
                Ok(())
            }
            Err(error) => {
                if let PreCapturedGhost::Use(ghost) = ghost_mode {
                    Self::retire_ghost_surfaceless(&mut self.backend, ghost, false);
                }
                if let Some(slot) = self.slots.get_mut(&id) {
                    slot.error = Some(error.clone());
                }
                Err(error)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{GhostMediaKey, GhostShareKey, ProjectKind, preflight_project, should_detach_before_load};

    #[test]
    fn detach_before_load_policy_avoids_overlap_while_preserving_reuse_and_plugins() {
        // Switching away from any loaded scene/video to a different wallpaper detaches first.
        assert!(should_detach_before_load(false, true, false));
        // Empty outputs have nothing to detach.
        assert!(!should_detach_before_load(false, false, false));
        // Re-showing the exact same scene/video reuses existing state without detaching.
        assert!(!should_detach_before_load(false, true, true));
        // Plugin renderers preserve linger/arriving semantics.
        assert!(!should_detach_before_load(true, true, false));
    }

    #[test]
    fn ghost_share_key_matches_identical_outputs_and_splits_on_size_fill_or_look() {
        let base =
            GhostShareKey { media: GhostMediaKey::Scene(1), size: (2560, 1440), fill: 0, look_bits: [0; 8] };
        assert_eq!(base, GhostShareKey { ..base });
        assert_ne!(base, GhostShareKey { media: GhostMediaKey::Scene(2), ..base });
        assert_ne!(base, GhostShareKey { size: (1920, 1080), ..base });
        assert_ne!(base, GhostShareKey { fill: 1, ..base });
        assert_ne!(base, GhostShareKey { look_bits: [1, 0, 0, 0, 0, 0, 0, 0], ..base });
    }

    #[test]
    fn preflight_validates_files_kinds_and_presets_before_detaching() {
        let root = std::env::temp_dir().join(format!("wepaper-preflight-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        // Valid video folder passes preflight.
        let video_dir = root.join("video-ok");
        std::fs::create_dir_all(&video_dir).unwrap();
        std::fs::write(video_dir.join("project.json"), r#"{"type":"video","file":"clip.mp4"}"#).unwrap();
        std::fs::write(video_dir.join("clip.mp4"), b"dummy").unwrap();
        let ok = preflight_project(&video_dir, |_| false).expect("valid video preflight");
        assert!(!ok.is_plugin);
        assert_eq!(ok.target_kind, ProjectKind::Video);

        // Missing video file fails preflight before touching outputs.
        let missing_vid = root.join("video-missing");
        std::fs::create_dir_all(&missing_vid).unwrap();
        std::fs::write(missing_vid.join("project.json"), r#"{"type":"video","file":"gone.mp4"}"#).unwrap();
        assert!(preflight_project(&missing_vid, |_| false).is_err());

        // Valid scene with scene.pkg passes preflight.
        let scene_dir = root.join("scene-ok");
        std::fs::create_dir_all(&scene_dir).unwrap();
        std::fs::write(scene_dir.join("project.json"), r#"{"type":"scene","file":"scene.json"}"#).unwrap();
        std::fs::write(scene_dir.join("scene.pkg"), b"PKGV").unwrap();
        let ok_scene = preflight_project(&scene_dir, |_| false).expect("valid scene preflight");
        assert_eq!(ok_scene.target_kind, ProjectKind::Scene);

        // Web wallpaper rejected when no plugin handles it, accepted when plugin exists.
        let web_dir = root.join("web-item");
        std::fs::create_dir_all(&web_dir).unwrap();
        std::fs::write(web_dir.join("project.json"), r#"{"type":"web","file":"index.html"}"#).unwrap();
        assert!(preflight_project(&web_dir, |_| false).is_err());
        let ok_web = preflight_project(&web_dir, |k| k == "web").expect("plugin web preflight");
        assert!(ok_web.is_plugin);

        // Preset targeting a valid video resolves to the video target.
        let preset_dir = root.join("preset-ok");
        std::fs::create_dir_all(&preset_dir).unwrap();
        std::fs::write(
            preset_dir.join("project.json"),
            format!(r#"{{"type":"preset","dependency":"{}"}}"#, video_dir.display()),
        )
        .unwrap();
        let ok_preset = preflight_project(&preset_dir, |_| false).expect("valid preset preflight");
        assert_eq!(ok_preset.target_kind, ProjectKind::Video);

        // Preset of a preset fails preflight cleanly.
        let nested_preset = root.join("preset-nested");
        std::fs::create_dir_all(&nested_preset).unwrap();
        std::fs::write(
            nested_preset.join("project.json"),
            format!(r#"{{"type":"preset","dependency":"{}"}}"#, preset_dir.display()),
        )
        .unwrap();
        assert!(preflight_project(&nested_preset, |_| false).is_err());

        let _ = std::fs::remove_dir_all(&root);
    }
}
