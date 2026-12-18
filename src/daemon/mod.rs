//! `wepaper daemon`: the wallpapers on the desktop.
//!
//! One thread, one loop: it waits on the compositor, the control socket and the
//! video decoders' wake-up at once, and each time round it handles what came in and
//! draws the outputs that are due a frame.

mod control;
mod device;
mod fade;
mod look;
mod plugins;
mod server;
pub mod settings;
mod shm;
mod sound;
mod watch;
mod wayland;

use std::collections::{BTreeMap, HashMap};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use wayland_client::{Connection, EventQueue};
use wepaper_engine::doc::{Kind as ProjectKind, Project};
use wepaper_engine::scene::FrameInput;
use wepaper_engine::video::{Limits, VideoHub, VideoInstance};
use wepaper_engine::{Engine, Fill, Options, SceneActivity, Viewport, Wallpaper, gpu};

use crate::cli::{Failure, value};
use server::{Incoming, Server};
use settings::{Renderer, Settings, Shown, State, xdg_dir};
use wayland::{Display, Sheet};

pub const USAGE: &str = "\
wepaper daemon [wallpaper] [options]

Shows wallpapers as the desktop background and listens for commands.
Without a wallpaper it shows what it showed last.

  [wallpaper]          a folder or a workshop id to show on every output
      --socket PATH    the control socket (default $XDG_RUNTIME_DIR/wepaper.sock)
      --config FILE    the config file (default $XDG_CONFIG_HOME/wepaper/config.json)
      --state FILE     where what is shown is remembered (default $XDG_STATE_HOME/wepaper/state.json)
      --assets DIR     Wallpaper Engine's assets folder (default: found in Steam)
      --renderer MODE  gpu (default) or cpu (zero-VRAM wl_shm + lazy software GL)
      --set KEY=VALUE  a setting for this run, e.g. --set fps=30 (repeatable)
      --plugins DIR    one more folder to look for plugins in (repeatable)

Devices (outputs that are not screens) are described in the config file and under
`devices/` in the control tree: see docs/devices.md.
";

/// How long a plugin's page is waited for to come into view before what was there
/// before it is let go of anyway.
const PAGE_PATIENCE: Duration = Duration::from_secs(10);

/// How long after a wallpaper's first frame went to the compositor the plugin whose
/// page was there before is let go: the frame is on the monitor by then. Not the
/// compositor's request for the next frame: a surface under the plugin's page is
/// asked for none while the page covers it.
const PAGE_OUTLASTS: Duration = Duration::from_millis(120);

/// Default scene frame cap in CPU mode when `config/fps` is `0` (uncapped).
const CPU_DEFAULT_SCENE_FPS: u32 = 30;

/// Delay after pausing before replacing a live swapchain / double-buffered shm chain
/// with a single frozen `wl_shm` snapshot (`pause_vram = true`).
const PAUSE_TIER2_DELAY: Duration = Duration::from_millis(1500);

/// Delay after pausing before evicting GPU textures and paused video frame buffers
/// (`pause_vram = true`).
const PAUSE_TIER3_DELAY: Duration = Duration::from_secs(3);

/// Maximum width of a frozen `wl_shm` pause snapshot on GPU outputs.
const PAUSE_SNAPSHOT_MAX_WIDTH: u32 = 1280;

/// Daytime-only scenes refresh at most this often when otherwise static.
const DAYTIME_IDLE_INTERVAL: Duration = Duration::from_secs(10);

/// Media-watching scenes poll for track changes at most this often when otherwise static.
const MEDIA_IDLE_INTERVAL: Duration = Duration::from_millis(500);

/// Audio-reactive scenes whose spectrum is currently silent poll at this cadence to detect sound start.
const AUDIO_SILENT_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Set by SIGINT and SIGTERM.
static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

/// Live OpenGL state: EGL context, engine, and compiled output passes.
///
/// Always present in GPU mode; initialized lazily in CPU mode only when a scene
/// wallpaper or enabled GLSL output shader plugin actually needs OpenGL.
struct GlPipeline {
    // Dropped in declaration order so GL programs/targets/engine free before the EGL context.
    shaders: Vec<(String, wepaper_engine::post::PostPass)>,
    look_pass: Option<wepaper_engine::post::PostPass>,
    fade_pass: Option<wepaper_engine::post::PostPass>,
    engine: Engine,
    context: gpu::Context,
    /// Head id whose EGL window surface is currently bound, or `None` when surfaceless.
    current_surface: Option<u32>,
}

impl GlPipeline {
    fn new(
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
        let gl = context.gl().clone();
        let look_pass = wepaper_engine::post::PostPass::compile(&gl, look::SHADER)
            .inspect_err(|why| log::warn!("looks: {why}"))
            .ok();
        let fade_pass = wepaper_engine::post::PostPass::compile(&gl, fade::SHADER)
            .inspect_err(|why| log::warn!("wallpapers change at once: {why}"))
            .ok();
        Ok(Self { shaders, look_pass, fade_pass, engine, context, current_surface: None })
    }

    fn make_current_surfaceless(&mut self) -> Result<(), String> {
        if self.current_surface.is_some() {
            self.context.make_current(None).map_err(|e| e.to_string())?;
            self.current_surface = None;
        }
        Ok(())
    }

    fn make_current_head(&mut self, head_id: u32, surface: &gpu::Surface) -> Result<(), String> {
        if self.current_surface != Some(head_id) {
            self.context.make_current(Some(surface)).map_err(|e| e.to_string())?;
            self.current_surface = Some(head_id);
        }
        Ok(())
    }

    fn invalidate_surface(&mut self, head_id: u32) {
        if self.current_surface == Some(head_id) {
            let _ = self.context.make_current(None);
            self.current_surface = None;
        }
    }

    fn has_enabled_shader(&self) -> bool {
        self.shaders.iter().any(|(_, pass)| pass.enabled)
    }

    fn shaders_use_time(&self) -> bool {
        self.shaders.iter().any(|(_, pass)| pass.enabled && pass.uses_time())
    }
}

/// Active rendering backend: hardware EGL/GL or Zero-VRAM CPU (`wl_shm` + lazy software GL).
enum Backend {
    Gpu {
        gl: Box<GlPipeline>,
        /// Reused bottom-up BGRA scratch for Tier-2 GPU pause snapshot readback.
        scratch_bgra: Vec<u8>,
    },
    Cpu {
        sw_videos: VideoHub,
        assets: Option<PathBuf>,
        cache_dir: PathBuf,
        gl: Option<Box<GlPipeline>>,
        /// Reused bottom-up BGRA scratch for software GL -> `wl_shm` readback.
        scratch_bgra: Vec<u8>,
        /// Reused tight RGBA scratch for pure-CPU video snapshots.
        scratch_rgba: Vec<u8>,
    },
}

impl Backend {
    fn gl(&self) -> Option<&GlPipeline> {
        match self {
            Self::Gpu { gl, .. } => Some(gl),
            Self::Cpu { gl, .. } => gl.as_deref(),
        }
    }

    fn gl_mut(&mut self) -> Option<&mut GlPipeline> {
        match self {
            Self::Gpu { gl, .. } => Some(gl),
            Self::Cpu { gl, .. } => gl.as_deref_mut(),
        }
    }

    fn description(&self) -> &str {
        match self.gl() {
            Some(gl) => &gl.context.description,
            None => "none (cpu)",
        }
    }

    fn gl_memory(&self) -> gpu::Memory {
        self.gl().map_or_else(gpu::Memory::default, |gl| gl.engine.gl().memory())
    }

    fn listening(&self) -> bool {
        self.gl().is_some_and(|gl| gl.engine.listening())
    }

    fn peak_buffers(&self) -> usize {
        self.gl().map_or(0, |gl| gl.engine.peak_buffers())
    }

    fn videos_playing(&self) -> usize {
        match self {
            Self::Gpu { gl, .. } => gl.engine.share().videos.playing(),
            Self::Cpu { sw_videos, gl, .. } => {
                sw_videos.playing() + gl.as_ref().map_or(0, |gl| gl.engine.share().videos.playing())
            }
        }
    }

    fn sw_video_cpu_bytes(&self) -> u64 {
        match self {
            Self::Gpu { .. } => 0,
            Self::Cpu { sw_videos, gl, .. } => {
                sw_videos.cpu_bytes() + gl.as_ref().map_or(0, |gl| gl.engine.share().videos.cpu_bytes())
            }
        }
    }

    fn invalidate_surface(&mut self, head_id: u32) {
        if let Some(gl) = self.gl_mut() {
            gl.invalidate_surface(head_id);
        }
    }

    fn ensure_cpu_gl(
        &mut self,
        settings: &Settings,
        manifests: &[plugins::Manifest],
        auto_max_texture_side: u32,
        video_limits: Limits,
        video_max_width: u32,
    ) -> Result<&mut GlPipeline, String> {
        match self {
            Self::Gpu { gl, .. } => Ok(gl),
            Self::Cpu { assets, cache_dir, gl, .. } => {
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
                    let (audio, volume) = (!settings.mute && settings.volume > 0.0, settings.volume);
                    pipeline.engine.videos().set_sound(audio, volume);
                    *gl = Some(Box::new(pipeline));
                }
                Ok(gl.as_deref_mut().expect("initialized above"))
            }
        }
    }

    fn set_video_threads(&mut self, threads: u32) {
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

    fn set_video_sound(&mut self, audio: bool, volume: f32) {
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

    fn drain_video_events(&mut self) {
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

    fn optimise_videos(&mut self) -> usize {
        match self {
            Self::Gpu { gl, .. } => gl.engine.videos().optimise(),
            Self::Cpu { sw_videos, gl, .. } => {
                sw_videos.optimise() + gl.as_mut().map_or(0, |gl| gl.engine.videos().optimise())
            }
        }
    }

    fn trim(&mut self) {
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

    fn trim_paused(&mut self) {
        match self {
            Self::Gpu { gl, .. } => {
                let _ = gl.make_current_surfaceless();
                gl.engine.videos().trim_paused();
                gl.engine.trim();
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

    fn push_waker_fds(&self, out: &mut Vec<libc::pollfd>) -> (Option<usize>, Option<usize>) {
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

    fn has_waker(&self) -> bool {
        match self {
            Self::Gpu { gl, .. } => gl.engine.share().videos.waker().is_some(),
            Self::Cpu { sw_videos, .. } => sw_videos.waker().is_some(),
        }
    }

    fn has_gl_waker(&self) -> bool {
        self.gl().is_some_and(|gl| gl.engine.share().videos.waker().is_some())
    }

    fn drain_wakers(&mut self, fds: &[libc::pollfd], idx1: Option<usize>, idx2: Option<usize>) -> bool {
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

/// Engine wallpaper held by a slot: either a deduplicated scene or a per-output video instance.
enum SlotMedia {
    None,
    /// Index into `Daemon.shared_scenes`.
    Scene(u64),
    /// Per-output video handle (underlying `VideoStream` is already shared inside `VideoHub`).
    Video(Wallpaper),
}

impl SlotMedia {
    fn is_some(&self) -> bool {
        !matches!(self, Self::None)
    }

    fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }

    fn scene_id(&self) -> Option<u64> {
        match self {
            Self::Scene(id) => Some(*id),
            _ => None,
        }
    }
}

/// One simulated scene shared across every output showing the same folder, properties,
/// edits, and playback rate.
struct SharedScene {
    folder: PathBuf,
    properties: BTreeMap<String, wepaper_json::Value>,
    edits: BTreeMap<String, wepaper_json::Value>,
    rate_bits: u32,
    wallpaper: Wallpaper,
    users: usize,
    clock: f64,
    last_tick: Instant,
    last_daytime_draw: Instant,
    activity: SceneActivity,
    idle_sleeping: bool,
    evicted: bool,
}

/// Key for sharing a single rendered `Target` across identical GPU outputs within one round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SharedGpuKey {
    scene_id: u64,
    size: (u32, u32),
    fill: u8,
    frame_bits: [u32; 3],
}

/// Key for sharing a single double-buffered `wl_shm` pool across multiple CPU outputs.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum SharedShmKey {
    Scene { scene_id: u64, size: (u32, u32), fill: u8, look_bits: [u32; 8] },
    VideoFast { stream_ptr: usize, size: (u32, u32) },
    VideoCut { stream_ptr: usize, size: (u32, u32), fill: u8, look_bits: [u32; 8] },
}

struct SharedShmEntry {
    key: SharedShmKey,
    chain: shm::SharedShmChain,
    last_used_round: u64,
    /// Monotonic counter incremented each time a new non-empty frame is written into `chain`.
    frame_serial: u64,
    /// Damage of the most recent frame written into `chain`.
    last_damage: shm::DamageRects,
    /// Video stream serial already copied into `chain` (avoids duplicate copies on async heads).
    last_video_serial: u64,
    /// Retired pools are never matched by new frames and are dropped once unattached & released.
    retired: bool,
}

struct RenderedShared {
    owner_id: u32,
    back_slot: Option<usize>,
    damage: shm::DamageRects,
    committed_primary: bool,
    /// True when `acquire_back()` was `None` (another head still holds the back slot) so
    /// behind heads can still catch up to `last_committed_slot()` and release it.
    back_busy: bool,
}

/// What plays on one output.
struct Slot {
    media: SlotMedia,
    /// The title of what is shown, for a wallpaper a plugin draws.
    title: String,
    shown: Shown,
    paused: bool,
    /// When the output was paused (drives Tier 2/3 VRAM reclamation).
    paused_since: Option<Instant>,
    /// Pause reclamation tier: 0 active, 1 transient freed, 2 frozen snapshot, 3 textures evicted.
    pause_tier: u8,
    /// The wallpaper's own time: it stands still while paused.
    clock: f64,
    last_tick: Instant,
    last_draw: Instant,
    /// When the next frame is due under the frame cap.
    due: Instant,
    /// How many more frames are presented without waiting for the GPU first.
    light_frames: u32,
    /// The surface lost its contents (it was resized, or just made): draw even without a new frame.
    stale: bool,
    /// The output's wallpaper is known but not loaded yet: its size is not.
    waiting: bool,
    /// Why the last wallpaper asked for did not show.
    error: Option<String>,
    /// The plugin process that draws this output's wallpaper, when the engine does not.
    renderer: Option<plugins::Renderer>,
    /// The file a plugin drawing for a device writes its page to while snapshots
    /// of the device are asked for, and until when they are.
    stage: Option<(PathBuf, Instant)>,
    /// How many wallpapers were loaded here so far.
    loads: u64,
    /// The wallpaper changed: what the monitor showed before, fading from over the new one.
    ghost: Option<fade::Ghost>,
    /// The plugin that drew here before, kept until what comes after it is in view:
    /// a monitor is never left with nothing on it between two wallpapers.
    retiring: Option<plugins::Renderer>,
    /// When the wallpaper that follows a retiring plugin handed the compositor its
    /// first frame.
    handed: Option<Instant>,
    /// A plugin's page is on its way into view: until when it is waited for.
    arriving: Option<Instant>,
    /// The daemon's own surface keeps the last frame of the wallpaper before, under
    /// the page that is on its way.
    linger: bool,
    /// Frames drawn in the current second, and the count of the last full one.
    frames: (Instant, u32, u32),
    /// Last `(shared_owner_id, frame_serial)` presented on this slot when sharing a CPU `wl_shm` pool.
    last_shared_frame: (u32, u64),
}

impl Slot {
    fn new(now: Instant) -> Self {
        Self {
            media: SlotMedia::None,
            shown: Shown::default(),
            paused: false,
            paused_since: None,
            pause_tier: 0,
            clock: 0.0,
            last_tick: now,
            last_draw: now,
            due: now,
            light_frames: 0,
            stale: true,
            waiting: false,
            error: None,
            title: String::new(),
            renderer: None,
            stage: None,
            loads: 0,
            ghost: None,
            retiring: None,
            handed: None,
            arriving: None,
            linger: false,
            frames: (now, 0, 0),
            last_shared_frame: (0, 0),
        }
    }
}

struct Daemon {
    connection: Connection,
    display: Display,
    backend: Backend,
    active_renderer: Renderer,
    server: Server,
    /// Config file, then socket changes, then command line.
    settings: Settings,
    from_flags: Vec<(String, wepaper_json::Value)>,
    config_file: PathBuf,
    state: State,
    state_file: PathBuf,
    /// Where what is remembered about each wallpaper is kept.
    memory_dir: PathBuf,
    /// By output id: a monitor's, or a device's.
    slots: HashMap<u32, Slot>,
    /// Deduplicated live scenes shared across outputs.
    shared_scenes: HashMap<u64, SharedScene>,
    next_scene_id: u64,
    /// Shared double-buffered `wl_shm` pools for identical CPU outputs.
    shared_shm: HashMap<u32, SharedShmEntry>,
    next_shared_shm_id: u32,
    /// The outputs that are not screens.
    devices: Vec<device::Device>,
    /// The devices of the config file, as it describes them.
    device_config: wepaper_json::Value,
    /// The devices there are, on or off: the config file's and those set over the socket.
    device_specs: BTreeMap<String, device::Spec>,
    /// The devices changed: `devices` is to be made to match.
    devices_dirty: bool,
    next_device: u32,
    /// The control socket, for the programs devices start.
    socket: PathBuf,
    /// Monotonic render round counter.
    round: u64,
    /// When the outputs were last looked at for drawing.
    last_round: Instant,
    last_upkeep: Instant,
    /// When what a wallpaper that went left behind is given back once more.
    release_at: Option<Instant>,
    /// How many videos are being re-encoded right now.
    optimising: usize,
    plugins: plugins::Plugins,
    /// What the outputs showed and which of them played when sound was last settled.
    sounding: Vec<sound::Playing>,
    /// Whether `settle_sound` needs to re-evaluate which outputs are heard.
    sound_dirty: bool,
    /// Set when a libmpv waker eventfd fired on this loop iteration.
    video_woke: bool,
    /// Reused buffers to avoid per-frame heap allocations in the main loop.
    poll_fds: Vec<libc::pollfd>,
    incoming: Vec<Incoming>,
    arrived: Vec<u32>,
    head_ids: Vec<u32>,
    stepped_scenes: Vec<u64>,
    /// What ends the daemon when its loop cannot.
    watch: watch::Watch,
    quit: bool,
}

fn fill_code(fill: Fill) -> u8 {
    match fill {
        Fill::Cover => 0,
        Fill::Contain => 1,
        Fill::Stretch => 2,
    }
}

fn fill_to_fit(fill: Fill) -> wepaper_ipc::Fit {
    match fill {
        Fill::Cover => wepaper_ipc::Fit::Cover,
        Fill::Contain => wepaper_ipc::Fit::Contain,
        Fill::Stretch => wepaper_ipc::Fit::Stretch,
    }
}

fn look_visual_bits(look: &look::Look) -> [u32; 8] {
    [
        u32::from(look.flip),
        look.zoom.to_bits(),
        look.shift[0].to_bits(),
        look.shift[1].to_bits(),
        look.brightness.to_bits(),
        look.contrast.to_bits(),
        look.saturation.to_bits(),
        look.hue.to_bits(),
    ]
}

fn frame_bits(frame: wepaper_engine::Frame) -> [u32; 3] {
    [frame.zoom.to_bits(), frame.shift[0].to_bits(), frame.shift[1].to_bits()]
}

fn look_framing(look: &look::Look) -> wepaper_ipc::Framing {
    let f = look.frame();
    wepaper_ipc::Framing { zoom: f.zoom, shift_x: f.shift[0], shift_y: f.shift[1] }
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

/// Aspect-preserving downscale when a video's decoded size is smaller than `base` and
/// `wp_viewporter` will scale it back up to the monitor.
fn shrink_for_video(
    base: (u32, u32),
    video: Option<(u32, u32)>,
    fill: Fill,
    look: &look::Look,
    has_viewport: bool,
    has_ghost: bool,
) -> (u32, u32) {
    if !has_viewport || has_ghost || fill == Fill::Contain || look.zoom > 1.01 {
        return base;
    }
    let Some((vw, vh)) = video.filter(|&(w, h)| w > 0 && h > 0) else { return base };
    if vw >= base.0 && vh >= base.1 {
        return base;
    }
    let scale = (vw as f32 / base.0.max(1) as f32).min(vh as f32 / base.1.max(1) as f32);
    if scale >= 0.99 {
        return base;
    }
    wayland::scaled_pixels(base, scale.clamp(0.25, 1.0))
}

/// Computes downscaled even snapshot dimensions for GPU Tier-2 pause reclamation.
fn pause_snapshot_size(base: (u32, u32)) -> (u32, u32) {
    if base.0 <= PAUSE_SNAPSHOT_MAX_WIDTH {
        return (base.0.max(2), base.1.max(2));
    }
    let scale = PAUSE_SNAPSHOT_MAX_WIDTH as f32 / base.0 as f32;
    wayland::scaled_pixels(base, scale.clamp(0.25, 1.0))
}

/// Whether `prev_shared` (`(owner_id, serial)`) is immediately prior to `(owner_id, frame_serial)`,
/// so incremental tile damage from `frame_serial` is valid without a full-surface upload.
fn shared_frame_contiguous(prev_shared: (u32, u64), owner_id: u32, frame_serial: u64) -> bool {
    prev_shared.0 == owner_id && prev_shared.1.saturating_add(1) == frame_serial
}

/// Advances a scene's simulation clock for one step.
///
/// Continuous frames clamp `dt` to 0.25s so a laptop suspend never fast-forwards the scene.
/// Static scenes waking from idle sleep for a scheduled script timer (`timer_target`) catch up
/// directly to `target_clock` (up to 1 hour) so timers > 10s fire on the first wake instead of
/// shrinking asymptotically.
fn advance_scene_clock(
    clock: f64,
    wall_elapsed: f64,
    rate: f32,
    idle_sleeping: bool,
    timer_target: Option<f64>,
) -> f64 {
    let rate_f64 = f64::from(rate);
    if let Some(target_clock) = timer_target
        && idle_sleeping
    {
        let needed = (target_clock - clock).max(0.0);
        let max_jump = 3600.0 * rate_f64.max(1.0);
        if needed <= max_jump { clock.max(target_clock) } else { clock + wall_elapsed.min(3600.0) * rate_f64 }
    } else {
        clock + wall_elapsed.min(0.25) * rate_f64
    }
}

/// Runs `look_pass` + enabled output `shaders` over `frame` into `to`, avoiding heap
/// allocation for up to 16 passes.
fn apply_post(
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

/// Draws `wallpaper` for `input` into `to` (`None`: the current surface) of `size`,
/// through the output's look and output shaders using pooled staging targets.
#[allow(clippy::too_many_arguments)]
fn paint_wallpaper(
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
    if let Some(pass) = &mut gl.look_pass {
        pass.enabled = !look.plain_picture();
        look.apply(pass);
    }
    let shaded = gl.shaders.iter().any(|(_, pass)| pass.enabled)
        || gl.look_pass.as_ref().is_some_and(|pass| pass.enabled);
    if !shaded {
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
fn present_shared_target(
    gl: &mut GlPipeline,
    shared_target: &gpu::Target,
    look: look::Look,
    clock: f64,
    to: Option<glow::Framebuffer>,
    size: (u32, u32),
) {
    if let Some(pass) = &mut gl.look_pass {
        pass.enabled = !look.plain_picture();
        look.apply(pass);
    }
    let shaded = gl.shaders.iter().any(|(_, pass)| pass.enabled)
        || gl.look_pass.as_ref().is_some_and(|pass| pass.enabled);
    if shaded {
        apply_post(&mut gl.engine, gl.look_pass.as_ref(), &gl.shaders, shared_target, to, size, clock as f32);
    } else {
        shared_target.blit(to, size);
    }
}

pub fn run(mut args: lexopt::Parser) -> Result<(), Failure> {
    use lexopt::prelude::*;
    let (mut wallpaper, mut socket, mut assets) = (None::<String>, None::<PathBuf>, None::<PathBuf>);
    let mut config_file = xdg_dir("XDG_CONFIG_HOME", ".config").join("config.json");
    let mut state_file = xdg_dir("XDG_STATE_HOME", ".local/state").join("state.json");
    let mut from_flags = Vec::new();
    let mut plugin_dirs: Vec<PathBuf> = Vec::new();
    while let Some(arg) = args.next().map_err(|e| e.to_string())? {
        match arg {
            Long("socket") => socket = Some(value(&mut args)?.into()),
            Long("config") => config_file = value(&mut args)?.into(),
            Long("state") => state_file = value(&mut args)?.into(),
            Long("assets") => assets = Some(value(&mut args)?.into()),
            Long("renderer") => {
                from_flags.push(("renderer".to_owned(), wepaper_json::Value::from(value(&mut args)?)))
            }
            Long("set") => from_flags.push(crate::cli::parse_property(&value(&mut args)?)?),
            Long("plugins") => plugin_dirs.push(value(&mut args)?.into()),
            Short('h') | Long("help") => {
                print!("{USAGE}");
                return Ok(());
            }
            Value(name) if wallpaper.is_none() => wallpaper = Some(name.to_string_lossy().into_owned()),
            other => return Err(other.unexpected().to_string()),
        }
    }

    // Few arenas: the loader's threads would otherwise each keep their own heap for good.
    // SAFETY: plain libc calls with valid arguments, before any other thread exists.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
        // A block of this size and up is a mapping of its own, back with the system the
        // moment it is freed. Left alone the allocator raises the limit to the largest
        // block it has freed, up to 32 MB: the pictures a wallpaper is decoded from then
        // come out of the heap, and the heap keeps what it was once given.
        libc::mallopt(libc::M_MMAP_THRESHOLD, 256 * 1024);
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = on_signal as *const () as usize;
        // No SA_RESTART: a signal must end the wait in poll.
        libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut());
        libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut());
    }

    // Resolve settings strictly single-threaded BEFORE any Wayland/GL/mpv/thread call so
    // CPU mode can pin GLVND to Mesa before `libEGL.so.1` could ever be opened.
    let state = State::load(&state_file);
    let mut settings = Settings::default();
    let device_config = control::read_config(&mut settings, &config_file);
    settings.apply(&wepaper_json::Value::Object(state.overrides.clone()), "saved settings");
    for (key, value) in &from_flags {
        settings.set(key, value)?;
    }
    let active_renderer = settings.renderer;
    if active_renderer == Renderer::Cpu {
        // SAFETY: strictly single-threaded before Display::connect, Watch::start, or any dlopen.
        unsafe { crate::cli::prepare_software_gl_env(settings.effective_gl_threads()) };
    }

    let socket = socket.unwrap_or_else(wepaper_ipc::default_socket);
    let server = Server::bind(&socket)?;
    let (connection, mut queue, display) = Display::connect()?;
    let cache_dir = crate::cli::cache_dir();
    let found = plugins::discover(&plugins::search_dirs(&plugin_dirs));
    let mut plugins = plugins::Plugins::new(found, socket.clone());
    plugins.set_render_env(plugins::RenderEnv {
        cpu: active_renderer == Renderer::Cpu,
        cpu_threads: settings.cpu_threads,
    });

    let backend = match active_renderer {
        Renderer::Gpu => {
            // SAFETY: the display pointer is the connection's, which the daemon keeps for as long as the context.
            let context = unsafe { gpu::Context::wayland(connection.backend().display_ptr().cast()) }
                .map_err(|e| e.to_string())?;
            log::info!("drawing with {}", context.description);
            let options = Options {
                assets,
                cache_dir: Some(cache_dir),
                max_texture_side: settings.texture_max_side,
                compress_textures: settings.compress_textures,
                ..Options::default()
            };
            let pipeline = GlPipeline::new(
                context,
                options,
                &plugins.manifests,
                settings.effective_video_threads(Renderer::Gpu),
            )?;
            Backend::Gpu { gl: Box::new(pipeline), scratch_bgra: Vec::new() }
        }
        Renderer::Cpu => {
            if display.shm.is_none() {
                return Err("the compositor has no wl_shm, which --renderer cpu requires".to_owned());
            }
            let mut sw_videos = VideoHub::new_sw();
            sw_videos.cache = Some(cache_dir.join("video"));
            sw_videos.set_threads(settings.effective_video_threads(Renderer::Cpu));
            log::info!("drawing with cpu (wl_shm, lazy software GL)");
            Backend::Cpu {
                sw_videos,
                assets,
                cache_dir,
                gl: None,
                scratch_bgra: Vec::new(),
                scratch_rgba: Vec::new(),
            }
        }
    };

    let now = Instant::now();
    let mut daemon = Daemon {
        connection,
        display,
        backend,
        active_renderer,
        server,
        settings,
        from_flags,
        config_file,
        state,
        memory_dir: state_file.parent().unwrap_or(Path::new(".")).join("wallpapers"),
        state_file,
        slots: HashMap::new(),
        shared_scenes: HashMap::new(),
        next_scene_id: 1,
        shared_shm: HashMap::new(),
        next_shared_shm_id: 1,
        devices: Vec::new(),
        device_config,
        device_specs: BTreeMap::new(),
        devices_dirty: true,
        next_device: device::FIRST_ID,
        socket,
        round: 0,
        last_round: now,
        last_upkeep: now,
        release_at: None,
        optimising: 0,
        plugins,
        sounding: Vec::new(),
        sound_dirty: true,
        video_woke: false,
        poll_fds: Vec::with_capacity(16),
        incoming: Vec::with_capacity(8),
        arrived: Vec::new(),
        head_ids: Vec::with_capacity(8),
        stepped_scenes: Vec::with_capacity(4),
        watch: watch::Watch::start(&STOP),
        quit: false,
    };
    daemon.apply_sound();
    if let Some(wallpaper) = wallpaper {
        // Shown once the outputs are known; until then it is what "last" is.
        let folder = wepaper_engine::locate::wallpaper(&wallpaper)
            .ok_or_else(|| format!("no such wallpaper: {wallpaper}"))?;
        daemon.state.last = Shown { wallpaper: Some(folder), ..Shown::default() };
        daemon.state.outputs.clear();
    }
    daemon.plugins.announce(&plugins::Happening { event: "started", ..Default::default() });
    let result = daemon.run(&mut queue);
    // Stopping takes freeing every wallpaper, player and plugin: none of them holds it up.
    daemon.watch.leaving();
    daemon.plugins.announce(&plugins::Happening { event: "stopping", ..Default::default() });
    // Wallpapers and surfaces go while the GL context (if loaded) is still alive and surfaceless.
    if let Some(gl) = daemon.backend.gl_mut() {
        let _ = gl.make_current_surfaceless();
    }
    daemon.slots.clear();
    daemon.shared_scenes.clear();
    daemon.shared_shm.clear();
    daemon.devices.clear();
    daemon.display.heads.clear();
    drop(daemon.backend);
    result
}

unsafe extern "C" {
    /// libwayland-client: dispatches what waits on a display's default queue, without reading.
    fn wl_display_dispatch_pending(display: *mut std::ffi::c_void) -> std::ffi::c_int;
}

impl Daemon {
    fn run(&mut self, queue: &mut EventQueue<Display>) -> Result<(), Failure> {
        self.watch.working();
        while !self.quit && !STOP.load(Ordering::Relaxed) {
            queue
                .dispatch_pending(&mut self.display)
                .map_err(|e| format!("the compositor went away: {e}"))?;
            // Drain release events for shared CPU `wl_shm` pools.
            for (owner_id, head_id, slot_idx, generation) in self.display.released_shared.drain(..) {
                if let Some(entry) = self.shared_shm.get_mut(&owner_id) {
                    entry.chain.on_release(head_id, slot_idx, generation);
                }
            }
            // Our objects live on a queue of their own; what a library made on the
            // connection's first queue (the driver's buffers, since it stopped keeping a
            // queue for them) is read by nobody unless it is read here, and every event
            // sent to it would stay in memory for good. None of it has a listener.
            // SAFETY: the display is the live one of `self.connection`, used on this thread only.
            unsafe { wl_display_dispatch_pending(self.connection.backend().display_ptr().cast()) };
            self.follow_outputs();
            self.follow_devices();
            self.server.receive_into(&mut self.incoming);
            let incoming = std::mem::take(&mut self.incoming);
            for item in &incoming {
                let response = match &item.request {
                    Ok(request) => self.handle(request.clone(), item.client),
                    Err(why) => wepaper_ipc::error(why.clone()),
                };
                self.server.answer(item.client, &response);
            }
            self.incoming = incoming;
            self.incoming.clear();
            if self.sound_dirty {
                self.sound_dirty = false;
                self.settle_sound();
            }
            let wake = self.draw_due();
            self.video_woke = false;
            self.server.flush();
            let _ = self.connection.flush();

            // Wait for the compositor, a client, a new video frame, or the next frame's time.
            let Some(guard) = queue.prepare_read() else { continue };
            self.poll_fds.clear();
            self.poll_fds.push(libc::pollfd {
                fd: guard.connection_fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
            self.server.push_fds(&mut self.poll_fds);
            let (waker1, waker2) = self.backend.push_waker_fds(&mut self.poll_fds);
            let timeout = self.poll_timeout(wake);
            self.watch.resting();
            // SAFETY: `self.poll_fds` is a live array of `self.poll_fds.len()` pollfd structures.
            let ready = unsafe {
                libc::poll(self.poll_fds.as_mut_ptr(), self.poll_fds.len() as libc::nfds_t, timeout)
            };
            self.watch.working();
            if ready > 0 && self.poll_fds[0].revents != 0 {
                guard.read().map_err(|e| format!("the compositor went away: {e}"))?;
            } else {
                drop(guard);
            }
            if ready > 0 {
                self.video_woke = self.backend.drain_wakers(&self.poll_fds, waker1, waker2);
            }
        }
        Ok(())
    }

    fn poll_timeout(&self, wake: Option<Instant>) -> i32 {
        if let Some(at) = wake {
            return at.saturating_duration_since(Instant::now()).as_millis().min(1000) as i32;
        }
        let needs_fast_upkeep = self.optimising > 0
            || self.release_at.is_some()
            || self.slots.values().any(|slot| {
                slot.stage.is_some()
                    || slot.renderer.is_some()
                    || slot.retiring.is_some()
                    || slot.arriving.is_some()
                    || (slot.paused
                        && self.settings.pause_vram
                        && slot.pause_tier < 3
                        && slot.media.is_some())
            })
            || self.devices.iter().any(|d| d.error.is_some())
            || self.plugins.manifests.iter().any(|m| m.enabled && m.kind == plugins::Kind::Service);
        if needs_fast_upkeep {
            1000
        } else if self.backend.videos_playing() > 0 {
            // Drain libmpv event queues occasionally while paused.
            5000
        } else {
            // Static scene / all paused / no active wallpapers: sleep until an fd wakes us.
            -1
        }
    }

    /// Resolves the `Wallpaper` played by `slot`, whether shared scene or per-output video.
    pub(super) fn slot_wallpaper<'a>(&'a self, slot: &'a Slot) -> Option<&'a Wallpaper> {
        match &slot.media {
            SlotMedia::None => None,
            SlotMedia::Scene(sid) => self.shared_scenes.get(sid).map(|s| &s.wallpaper),
            SlotMedia::Video(w) => Some(w),
        }
    }

    /// Total `wl_shm` + CPU software video buffer bytes currently allocated.
    pub(super) fn shm_bytes(&self) -> u64 {
        let sheets: u64 =
            self.display.heads.iter().filter_map(|h| h.sheet.as_ref()).map(Sheet::shm_bytes).sum();
        let shared: u64 = self.shared_shm.values().map(|e| e.chain.bytes()).sum();
        sheets + shared + self.backend.sw_video_cpu_bytes()
    }

    fn has_enabled_shader_plugin(&self) -> bool {
        match self.backend.gl() {
            Some(gl) => gl.has_enabled_shader(),
            None => self.plugins.manifests.iter().any(|m| m.kind == plugins::Kind::Shader && m.enabled),
        }
    }

    fn shaders_use_time(&self) -> bool {
        self.backend.gl().is_some_and(GlPipeline::shaders_use_time)
    }

    /// Computes automatic texture/video limits from active configured outputs and `render_scale`.
    fn output_render_limits(&self) -> (u32, u32, Limits) {
        let mut widest_width = 0u32;
        let mut widest_side = 0u32;
        for head in &self.display.heads {
            if let Some(sheet) = head.sheet.as_ref().filter(|s| s.is_configured()) {
                let (w, h) = sheet.render_pixels(self.settings.render_scale);
                widest_width = widest_width.max(w);
                widest_side = widest_side.max(w).max(h);
            }
        }
        for device in &self.devices {
            let (w, h) = device.spec.size;
            widest_width = widest_width.max(w);
            widest_side = widest_side.max(w).max(h);
        }
        let max_width =
            if self.settings.video_max_width > 0 { self.settings.video_max_width } else { widest_width };
        let limits = Limits { max_width, max_fps: self.settings.fps as f32 };
        (widest_side.max(1024), max_width, limits)
    }

    /// Pushes live texture/video limits into the engine and software video hub.
    pub(super) fn sync_engine_limits(&mut self) {
        let (auto_tex, max_width, limits) = self.output_render_limits();
        let hw_decode = self.active_renderer == Renderer::Gpu && self.settings.video_hardware;
        let tex_max = self.settings.texture_max_side;
        let compress = self.settings.compress_textures;
        match &mut self.backend {
            Backend::Gpu { gl, .. } => {
                gl.engine.set_max_texture_side(tex_max);
                gl.engine.set_auto_max_texture_side(auto_tex);
                gl.engine.set_compress_textures(compress);
                gl.engine.videos().options.hardware_decode = hw_decode;
                gl.engine.videos().set_limits(limits, max_width);
            }
            Backend::Cpu { sw_videos, gl, .. } => {
                sw_videos.options.hardware_decode = false;
                sw_videos.set_limits(limits, max_width);
                if let Some(gl) = gl {
                    gl.engine.set_max_texture_side(tex_max);
                    gl.engine.set_auto_max_texture_side(auto_tex);
                    gl.engine.set_compress_textures(false);
                    gl.engine.videos().options.hardware_decode = false;
                    gl.engine.videos().set_limits(limits, max_width);
                }
            }
        }
    }

    /// Detaches and drops whatever media `id` currently holds, freeing a shared scene if last user.
    pub(super) fn detach_slot_media(&mut self, id: u32) -> bool {
        let Some(slot) = self.slots.get_mut(&id) else { return false };
        let prev = std::mem::replace(&mut slot.media, SlotMedia::None);
        match prev {
            SlotMedia::None => false,
            SlotMedia::Video(_) => true,
            SlotMedia::Scene(sid) => {
                let mut remove = false;
                if let Some(shared) = self.shared_scenes.get_mut(&sid) {
                    shared.users = shared.users.saturating_sub(1);
                    remove = shared.users == 0;
                }
                if remove {
                    if let Some(gl) = self.backend.gl_mut() {
                        let _ = gl.make_current_surfaceless();
                    }
                    self.shared_scenes.remove(&sid);
                    for entry in self.shared_shm.values_mut() {
                        if matches!(entry.key, SharedShmKey::Scene { scene_id, .. } if scene_id == sid) {
                            entry.retired = true;
                        }
                    }
                    self.prune_shared_shm();
                } else {
                    self.sync_shared_scene_pause(sid);
                }
                true
            }
        }
    }

    /// Destroys a head's `wl_buffer` handles across shared pools after its `wl_surface` is destroyed.
    pub(super) fn detach_shared_shm_head(&mut self, head_id: u32) {
        for entry in self.shared_shm.values_mut() {
            entry.chain.detach_head(head_id);
        }
    }

    /// Marks all current shared `wl_shm` pools retired so future frames allocate matching ones,
    /// without destroying any pool still attached to a live surface or held by the compositor.
    pub(super) fn retire_shared_shm(&mut self) {
        for entry in self.shared_shm.values_mut() {
            entry.retired = true;
        }
        self.prune_shared_shm();
    }

    /// Drops idle head handles and unattached, released shared `wl_shm` pools while always
    /// keeping pools currently displayed by any live surface (including sleeping static scenes).
    pub(super) fn prune_shared_shm(&mut self) {
        let current_round = self.round;
        let heads = &self.display.heads;
        let slots = &self.slots;
        let is_head_attached = |head_id: u32, owner_id: u32| -> bool {
            heads.iter().any(|h| {
                h.id == head_id
                    && h.sheet.as_ref().is_some_and(|s| s.shm_shared)
                    && slots.get(&h.id).is_some_and(|slot| slot.last_shared_frame.0 == owner_id)
            })
        };
        for (&owner_id, entry) in &mut self.shared_shm {
            entry.chain.prune_idle_heads(|hid| is_head_attached(hid, owner_id));
        }
        self.shared_shm.retain(|&owner_id, entry| {
            let attached_to_head = heads.iter().any(|h| {
                h.sheet.as_ref().is_some_and(|s| s.shm_shared)
                    && slots.get(&h.id).is_some_and(|slot| slot.last_shared_frame.0 == owner_id)
            });
            attached_to_head
                || entry.chain.any_in_use()
                || (!entry.retired && current_round.saturating_sub(entry.last_used_round) <= 2)
        });
    }

    /// Synchronizes `SharedScene.wallpaper.set_paused` so a shared scene pauses only when
    /// every output showing it is paused.
    pub(super) fn sync_shared_scene_pause(&mut self, sid: u64) {
        let all_paused =
            self.slots.values().filter(|slot| slot.media.scene_id() == Some(sid)).all(|slot| slot.paused);
        if let Some(shared) = self.shared_scenes.get_mut(&sid) {
            shared.wallpaper.set_paused(all_paused);
        }
    }

    /// Copy-on-write fork: if `id` shares a scene with any output outside `group`, splits `id`
    /// onto its own fresh `SharedScene` preserving `clock` and returns its new scene id.
    pub(super) fn fork_shared_scene_if_needed(
        &mut self,
        id: u32,
        group: &[u32],
    ) -> Result<Option<u64>, String> {
        let Some(sid) = self.slots.get(&id).and_then(|s| s.media.scene_id()) else { return Ok(None) };
        let outside = self
            .slots
            .iter()
            .any(|(&other_id, slot)| slot.media.scene_id() == Some(sid) && !group.contains(&other_id));
        if !outside {
            return Ok(Some(sid));
        }
        let (folder, properties, edits, rate_bits, clock) = {
            let shared = self.shared_scenes.get(&sid).ok_or("shared scene missing")?;
            (
                shared.folder.clone(),
                shared.properties.clone(),
                shared.edits.clone(),
                shared.rate_bits,
                shared.clock,
            )
        };
        let viewport = self.render_viewport(id);
        let prop_vec: Vec<(String, wepaper_json::Value)> =
            properties.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let (auto_tex, max_width, limits) = self.output_render_limits();
        let gl = self.backend.ensure_cpu_gl(
            &self.settings,
            &self.plugins.manifests,
            auto_tex,
            limits,
            max_width,
        )?;
        let _ = gl.make_current_surfaceless();
        let mut wallpaper = gl.engine.load(&folder, viewport, &prop_vec).map_err(|e| e.to_string())?;
        for (path, value) in &edits {
            let _ = wallpaper.edit(&wepaper_ipc::split_path(path), value);
        }
        let activity = wallpaper.activity(&gl.engine);
        let paused = self.slots.get(&id).is_some_and(|s| s.paused);
        wallpaper.set_paused(paused);
        let now = Instant::now();
        let new_id = self.next_scene_id;
        self.next_scene_id += 1;
        self.shared_scenes.insert(
            new_id,
            SharedScene {
                folder,
                properties,
                edits,
                rate_bits,
                wallpaper,
                users: 1,
                clock,
                last_tick: now,
                last_daytime_draw: now,
                activity,
                idle_sleeping: false,
                evicted: false,
            },
        );
        if let Some(old) = self.shared_scenes.get_mut(&sid) {
            old.users = old.users.saturating_sub(1);
        }
        if let Some(slot) = self.slots.get_mut(&id) {
            slot.media = SlotMedia::Scene(new_id);
        }
        self.sync_shared_scene_pause(sid);
        self.sound_dirty = true;
        Ok(Some(new_id))
    }

    /// Gives new outputs a surface and what they showed last, and lets go of unplugged ones.
    fn follow_outputs(&mut self) {
        let now = Instant::now();
        let gone: Vec<u32> = self
            .display
            .heads
            .iter()
            .filter(|head| head.removed || head.sheet.as_ref().is_some_and(|sheet| sheet.closed))
            .map(|head| head.id)
            .collect();
        for id in gone {
            self.backend.invalidate_surface(id);
            self.detach_shared_shm_head(id);
            self.detach_slot_media(id);
            self.slots.remove(&id);
            self.display.heads.retain(|head| head.id != id);
            self.prune_shared_shm();
            self.sound_dirty = true;
            self.release();
        }
        let fresh: Vec<(u32, String)> = self
            .display
            .heads
            .iter()
            .filter(|head| head.announced && head.sheet.is_none())
            .filter_map(|head| Some((head.id, head.name.clone()?)))
            .collect();
        for (id, name) in fresh {
            self.display.cover(id, self.settings.layer, self.settings.passthrough);
            let mut slot = Slot::new(now);
            slot.shown = self.state.outputs.get(&name).cloned().unwrap_or_else(|| self.state.last.clone());
            // Its wallpaper loads once the compositor has said how large the output is.
            slot.waiting = slot.shown.wallpaper.is_some();
            self.slots.insert(id, slot);
        }
        // Mark resized surfaces stale; actual buffer fitting happens lazily on draw so
        // web-plugin or hidden surfaces never leak EGL swapchains or wl_shm pools.
        let mut any_resized = false;
        for head in &mut self.display.heads {
            let Some(sheet) = head.sheet.as_mut().filter(|sheet| sheet.resized && sheet.is_configured())
            else {
                continue;
            };
            any_resized = true;
            if let Some(slot) = self.slots.get_mut(&head.id) {
                slot.stale = true;
                if slot.media.is_none() {
                    // Nothing drawn by the daemon on this surface: acknowledge the resize without allocating.
                    sheet.resized = false;
                }
            }
        }
        if any_resized {
            self.retire_shared_shm();
            self.sync_engine_limits();
        }
        let waiting: Vec<(u32, String)> = self
            .display
            .heads
            .iter()
            .filter(|head| head.sheet.as_ref().is_some_and(Sheet::is_configured))
            .filter(|head| self.slots.get(&head.id).is_some_and(|slot| slot.waiting))
            .map(|head| (head.id, head.name.clone().unwrap_or_default()))
            .collect();
        for (id, name) in waiting {
            let Some(slot) = self.slots.get_mut(&id) else { continue };
            slot.waiting = false;
            let shown = slot.shown.clone();
            if let Err(why) = self.load(id, &shown) {
                log::error!("{name}: {why}");
            }
        }
    }

    /// Makes the devices that are outputs match the devices there are: new ones get
    /// what they showed last, changed ones are sized or started anew, those that went
    /// or were turned off stop.
    fn follow_devices(&mut self) {
        if self.devices_dirty {
            self.devices_dirty = false;
            self.device_specs = device::specs(&self.device_config, &self.state.devices);
            let now = Instant::now();
            let gone: Vec<u32> = self
                .devices
                .iter()
                .filter(|device| !self.device_specs.get(&device.name).is_some_and(|spec| spec.enabled))
                .map(|device| device.id)
                .collect();
            for id in gone {
                if let Some(device) = self.devices.iter().find(|device| device.id == id) {
                    log::info!("{}: the device is no output any more", device.name);
                }
                if let Some(gl) = self.backend.gl_mut() {
                    let _ = gl.make_current_surfaceless();
                }
                self.detach_slot_media(id);
                self.devices.retain(|device| device.id != id);
                self.slots.remove(&id);
                self.sound_dirty = true;
                self.release();
            }
            let wanted: Vec<(String, device::Spec)> = self
                .device_specs
                .iter()
                .filter(|(_, spec)| spec.enabled)
                .map(|(name, spec)| (name.clone(), spec.clone()))
                .collect();
            for (name, spec) in wanted {
                if self.display.heads.iter().any(|head| head.name.as_deref() == Some(name.as_str())) {
                    log::warn!("device {name}: a monitor has that name; the device is not made an output");
                    continue;
                }
                match self.devices.iter_mut().find(|device| device.name == name) {
                    Some(device) if device.spec == spec => {}
                    Some(device) => {
                        let resized = device.spec.size != spec.size;
                        if resized || device.spec.exec != spec.exec {
                            // Its program was started for the old size, or is another now.
                            device.stop();
                        }
                        device.spec = spec;
                        if let Some(slot) = self.slots.get_mut(&device.id) {
                            slot.stale = true;
                            // A plugin draws for the size and into the program it was
                            // started with: it is started again.
                            if slot.renderer.is_some() {
                                slot.renderer = None;
                                slot.waiting = slot.shown.wallpaper.is_some();
                            }
                            if resized {
                                // The wallpaper was loaded for the old size.
                                if let Some(gl) = self.backend.gl_mut() {
                                    let _ = gl.make_current_surfaceless();
                                }
                                device.release_buffers();
                                slot.waiting = slot.shown.wallpaper.is_some();
                            }
                        }
                    }
                    None => {
                        let id = self.next_device;
                        self.next_device += 1;
                        log::info!(
                            "{name}: a device of {}x{} at {} frames a second",
                            spec.size.0,
                            spec.size.1,
                            spec.fps
                        );
                        let mut slot = Slot::new(now);
                        slot.shown =
                            self.state.outputs.get(&name).cloned().unwrap_or_else(|| self.state.last.clone());
                        slot.waiting = slot.shown.wallpaper.is_some();
                        self.slots.insert(id, slot);
                        self.devices.push(device::Device::new(id, name, spec));
                    }
                }
            }
            self.sync_engine_limits();
        }
        let waiting: Vec<(u32, String)> = self
            .devices
            .iter()
            .filter(|device| self.slots.get(&device.id).is_some_and(|slot| slot.waiting))
            .map(|device| (device.id, device.name.clone()))
            .collect();
        for (id, name) in waiting {
            let Some(slot) = self.slots.get_mut(&id) else { continue };
            slot.waiting = false;
            let shown = slot.shown.clone();
            if let Err(why) = self.load(id, &shown) {
                log::error!("{name}: {why}");
            }
        }
    }

    /// The name of an output: a monitor's connector, or a device's.
    fn name_of(&self, id: u32) -> Option<String> {
        self.display
            .heads
            .iter()
            .find(|head| head.id == id)
            .and_then(|head| head.name.clone())
            .or_else(|| self.devices.iter().find(|device| device.id == id).map(|device| device.name.clone()))
    }

    /// Physical pixel size of an output: a device's own, a monitor's physical pixels, or a guess.
    fn viewport(&self, id: u32) -> Viewport {
        if let Some(device) = self.devices.iter().find(|device| device.id == id) {
            return Viewport { width: device.spec.size.0, height: device.spec.size.1 };
        }
        let size = self
            .display
            .heads
            .iter()
            .find(|head| head.id == id)
            .and_then(|head| head.sheet.as_ref())
            .filter(|sheet| sheet.is_configured())
            .map(Sheet::pixels);
        let (width, height) = size.unwrap_or((1920, 1080));
        Viewport { width, height }
    }

    /// Render buffer size of an output (honoring `render_scale` on monitors with `wp_viewporter`).
    fn render_viewport(&self, id: u32) -> Viewport {
        if let Some(device) = self.devices.iter().find(|device| device.id == id) {
            return Viewport { width: device.spec.size.0, height: device.spec.size.1 };
        }
        let size = self
            .display
            .heads
            .iter()
            .find(|head| head.id == id)
            .and_then(|head| head.sheet.as_ref())
            .filter(|sheet| sheet.is_configured())
            .map(|sheet| sheet.render_pixels(self.settings.render_scale));
        let (width, height) = size.unwrap_or((1920, 1080));
        Viewport { width, height }
    }

    /// Captures the current monitor image as a `fade::Ghost` right before replacing its wallpaper.
    fn capture_ghost(&mut self, id: u32, old_clock: f64, transition: Duration) -> Option<fade::Ghost> {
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
                sheet.egl.as_ref()?;
                let size = sheet.buffer_size.max((1, 1));
                let Backend::Gpu { gl, .. } = &mut self.backend else { return None };
                if gl.make_current_surfaceless().is_err() {
                    return None;
                }
                let input =
                    FrameInput { time: old_clock, pointer, pointer_down, daytime: control::daytime() };
                let picture = gpu::Target::new(gl.engine.gl(), size.0, size.1, gpu::TextureFormat::Rgba8)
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
                        paint_wallpaper(gl, wallpaper, look, old_clock, &input, to, size, true, false)
                    }
                    SlotMedia::None => false,
                };
                if !drew {
                    return None;
                }
                if let (Some(before), Some(pass)) = (&mut slot.ghost, &mut gl.fade_pass)
                    && before.size() == size
                    && let Some(left) = before.left(now)
                    && let Some(prev_target) = before.picture.as_gpu()
                {
                    pass.set("u_Amount", left);
                    gl.engine.lay_over(pass, prev_target, to, size);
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
                // Fallback for video currently using native viewport source at a different resolution.
                if captured.is_none()
                    && let Some(SlotMedia::Video(Wallpaper::Video(video))) =
                        self.slots.get(&id).map(|s| &s.media)
                {
                    let stream = video.stream().borrow();
                    if let Some(frame) = stream.cpu_frame() {
                        let stride = target_size.0 as usize * 4;
                        let mut pixels = vec![0u8; stride * target_size.1 as usize];
                        wepaper_ipc::Cut::new(
                            frame.size(),
                            target_size,
                            fill_to_fit(fill),
                            look_framing(&look),
                        )
                        .apply_bgra_to_bgra_strided(
                            frame.bytes(),
                            frame.stride(),
                            &mut pixels,
                            stride,
                        );
                        if !look.plain_picture() {
                            look::apply_cpu_bgra(&mut pixels, stride, target_size.0, target_size.1, &look);
                        }
                        captured = Some((pixels, target_size));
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

    /// Loads what `shown` says for an output: the wallpaper, with its property values
    /// and with what was changed inside it. On failure the output keeps what it had.
    fn load(&mut self, id: u32, shown: &Shown) -> Result<(), String> {
        let Some(folder) = shown.wallpaper.as_deref() else {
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
                if let Some(gl) = gl {
                    gl.engine.videos().options.audio = audio_on;
                    gl.engine.videos().options.volume = initial_volume;
                }
            }
        }

        let (dir, project) = open_project(folder)?;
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
                // Capture old clock BEFORE resetting `slot.clock = 0.0` so ghosts don't jump to t=0!
                let old_clock = match self.slots.get(&id).map(|s| &s.media) {
                    Some(SlotMedia::Scene(sid)) => self.shared_scenes.get(sid).map_or(0.0, |s| s.clock),
                    _ => self.slots.get(&id).map_or(0.0, |s| s.clock),
                };
                let new_ghost = match &made {
                    Loaded::SharedScene(_) | Loaded::Video(_) => {
                        self.capture_ghost(id, old_clock, transition)
                    }
                    Loaded::Plugin(_) => None,
                };
                // Detach previous media AFTER capturing the ghost.
                let had_media = self.detach_slot_media(id);
                let now = Instant::now();
                let slot = self.slots.get_mut(&id).expect("checked above");
                slot.clock = 0.0;
                slot.last_tick = now;
                slot.due = now;
                slot.stale = true;
                slot.error = None;
                slot.loads += 1;
                slot.title = project.title.clone();
                if slot.paused {
                    slot.paused_since = Some(now);
                    slot.pause_tier = 1;
                }
                match made {
                    Loaded::SharedScene(sid) => {
                        let fill = slot.shown.fill.unwrap_or(self.settings.fill);
                        let frame = slot.shown.look.frame();
                        let paused = slot.paused;
                        slot.ghost = new_ghost;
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
                    }
                    Loaded::Video(mut wallpaper) => {
                        wallpaper.set_fill(slot.shown.fill.unwrap_or(self.settings.fill));
                        wallpaper.set_rate(slot.shown.look.rate);
                        wallpaper.set_frame(slot.shown.look.frame());
                        wallpaper.set_paused(slot.paused);
                        let paused = slot.paused;
                        slot.ghost = new_ghost;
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
                        slot.ghost = None;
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
                    }
                }
                self.sound_dirty = true;
                self.release();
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
                if let Some(slot) = self.slots.get_mut(&id) {
                    slot.error = Some(error.clone());
                }
                Err(error)
            }
        }
    }

    /// Advances Tier 2 (swapchain teardown / shm shrink) and Tier 3 (texture & video eviction)
    /// for paused outputs when `config/pause_vram` is enabled.
    fn advance_pause_tiers(&mut self, now: Instant, wake: &mut Option<Instant>) {
        if !self.settings.pause_vram {
            return;
        }
        let mut any_tier3_evicted = false;
        let head_ids: Vec<u32> = self.display.heads.iter().map(|h| h.id).collect();
        for id in head_ids {
            let (paused_since, tier, has_media) = match self.slots.get(&id) {
                Some(slot) if slot.paused => (slot.paused_since, slot.pause_tier, slot.media.is_some()),
                _ => continue,
            };
            if !has_media || tier >= 3 {
                continue;
            }
            let Some(since) = paused_since else { continue };
            // Tier 2: replace live swapchain / double-buffered shm chain with a single frozen snapshot.
            if tier < 2 {
                let due_t2 = since + PAUSE_TIER2_DELAY;
                if now < due_t2 {
                    *wake = Some(wake.map_or(due_t2, |at| at.min(due_t2)));
                    continue;
                }
                self.enter_monitor_tier2(id);
                if let Some(slot) = self.slots.get_mut(&id) {
                    slot.pause_tier = 2;
                }
            }
            // Tier 3: evict textures / paused video frames when all sharers are paused.
            let tier_now = self.slots.get(&id).map_or(0, |s| s.pause_tier);
            if tier_now == 2 {
                let due_t3 = since + PAUSE_TIER3_DELAY;
                if now < due_t3 {
                    *wake = Some(wake.map_or(due_t3, |at| at.min(due_t3)));
                    continue;
                }
                if let Some(slot) = self.slots.get_mut(&id) {
                    slot.pause_tier = 3;
                }
                any_tier3_evicted |= self.try_evict_slot_tier3(id);
            }
        }
        // Paused devices also participate in Tier-3 texture/video eviction.
        let device_ids: Vec<u32> = self.devices.iter().map(|d| d.id).collect();
        for id in device_ids {
            let (paused_since, tier, has_media) = match self.slots.get(&id) {
                Some(slot) if slot.paused => (slot.paused_since, slot.pause_tier, slot.media.is_some()),
                _ => continue,
            };
            if !has_media || tier >= 3 {
                continue;
            }
            let Some(since) = paused_since else { continue };
            let due_t3 = since + PAUSE_TIER3_DELAY;
            if now < due_t3 {
                *wake = Some(wake.map_or(due_t3, |at| at.min(due_t3)));
                continue;
            }
            if let Some(slot) = self.slots.get_mut(&id) {
                slot.pause_tier = 3;
            }
            any_tier3_evicted |= self.try_evict_slot_tier3(id);
        }
        if any_tier3_evicted {
            self.backend.trim_paused();
            // SAFETY: returns free allocator arenas to the OS; no live pointers invalidated.
            unsafe { libc::malloc_trim(0) };
        }
    }

    fn enter_monitor_tier2(&mut self, id: u32) {
        if self.display.shm.is_none() {
            return;
        }
        let Some(head_idx) = self.display.heads.iter().position(|h| h.id == id) else { return };
        let Some(sheet) = self.display.heads[head_idx].sheet.as_ref().filter(|s| s.is_configured()) else {
            return;
        };
        let pointer = self.display.heads[head_idx].pointer;
        let pointer_down = self.display.heads[head_idx].pointer_down;
        let render_base = sheet.render_pixels(self.settings.render_scale);

        match self.active_renderer {
            Renderer::Gpu => {
                if sheet.egl.is_none() {
                    return;
                }
                let snap_size =
                    if sheet.has_viewport() { pause_snapshot_size(render_base) } else { render_base };
                let Some(slot) = self.slots.get(&id) else { return };
                let look = slot.shown.look;
                let fill = slot.shown.fill.unwrap_or(self.settings.fill);
                let clock = match &slot.media {
                    SlotMedia::Scene(sid) => self.shared_scenes.get(sid).map_or(slot.clock, |s| s.clock),
                    _ => slot.clock,
                };
                let Backend::Gpu { gl, scratch_bgra } = &mut self.backend else { return };
                if gl.make_current_surfaceless().is_err() {
                    return;
                }
                let Ok(target) = gl.engine.pool().take(snap_size.0, snap_size.1, gpu::TextureFormat::Rgba8)
                else {
                    return;
                };
                let input = FrameInput { time: clock, pointer, pointer_down, daytime: control::daytime() };
                let slot = self.slots.get_mut(&id).expect("checked above");
                let drew = match &mut slot.media {
                    SlotMedia::Scene(sid) => self.shared_scenes.get_mut(sid).is_some_and(|shared| {
                        shared.wallpaper.set_fill(fill);
                        shared.wallpaper.set_frame(look.frame());
                        paint_wallpaper(
                            gl,
                            &mut shared.wallpaper,
                            look,
                            clock,
                            &input,
                            Some(target.framebuffer()),
                            snap_size,
                            true,
                            true,
                        )
                    }),
                    SlotMedia::Video(wallpaper) => paint_wallpaper(
                        gl,
                        wallpaper,
                        look,
                        clock,
                        &input,
                        Some(target.framebuffer()),
                        snap_size,
                        true,
                        false,
                    ),
                    SlotMedia::None => false,
                };
                if drew {
                    let needed = snap_size.0 as usize * snap_size.1 as usize * 4;
                    scratch_bgra.resize(needed, 0);
                    target.read_bgra_into(scratch_bgra);
                }
                gl.engine.pool().give(target);
                if !drew {
                    return;
                }
                let Ok(mut snapshot) = self.display.create_snapshot(id, snap_size.0, snap_size.1) else {
                    return;
                };
                snapshot.copy_from_bottom_up(scratch_bgra, snap_size.0 as usize * 4);
                let Backend::Gpu { gl, .. } = &mut self.backend else { return };
                let compositor = self.display.compositor.clone();
                let queue = self.display.queue.clone();
                if let Some(sheet) = self.display.heads[head_idx].sheet.as_mut() {
                    sheet.enter_pause_snapshot(Some(&gl.context), &compositor, &queue, snapshot, None);
                }
                gl.current_surface = None;
                gl.engine.trim();
                let _ = self.connection.flush();
            }
            Renderer::Cpu => {
                // Shrink a double-buffered `wl_shm` chain (or shared pool attachment) down to
                // a single frozen `ShmSnapshot` slot, preserving any active `viewport_source` crop.
                let viewport_src = sheet.viewport_source();
                let mut copied: Option<(Vec<u8>, (u32, u32), usize)> = None;
                if let Some((px, sz, stride)) = sheet.shm.as_ref().and_then(shm::ShmChain::last_frame) {
                    copied = Some((px.to_vec(), sz, stride));
                } else if sheet.shm_shared
                    && let Some(owner_id) = self.slots.get(&id).map(|s| s.last_shared_frame.0)
                    && let Some(entry) = self.shared_shm.get(&owner_id)
                    && let Some((px, sz, stride)) = entry.chain.last_frame()
                {
                    copied = Some((px.to_vec(), sz, stride));
                }
                let Some((pixels, size, stride)) = copied else { return };
                let Ok(mut snapshot) = self.display.create_snapshot(id, size.0, size.1) else { return };
                snapshot.copy_from_top_down(&pixels, stride);
                let compositor = self.display.compositor.clone();
                let queue = self.display.queue.clone();
                if let Some(sheet) = self.display.heads[head_idx].sheet.as_mut() {
                    sheet.enter_pause_snapshot(None, &compositor, &queue, snapshot, viewport_src);
                }
                if let Some(slot) = self.slots.get_mut(&id) {
                    slot.last_shared_frame = (0, 0);
                }
                self.prune_shared_shm();
                let _ = self.connection.flush();
            }
        }
    }

    fn try_evict_slot_tier3(&mut self, id: u32) -> bool {
        let Some(slot) = self.slots.get(&id) else { return false };
        match &slot.media {
            SlotMedia::None => false,
            SlotMedia::Scene(sid) => {
                let sid = *sid;
                let all_tier3 = self
                    .slots
                    .values()
                    .filter(|s| s.media.scene_id() == Some(sid))
                    .all(|s| s.paused && s.pause_tier >= 3);
                if !all_tier3 {
                    return false;
                }
                if let Some(gl) = self.backend.gl_mut() {
                    let _ = gl.make_current_surfaceless();
                }
                if let Some(shared) = self.shared_scenes.get_mut(&sid)
                    && !shared.evicted
                {
                    shared.wallpaper.evict_textures();
                    shared.evicted = true;
                    return true;
                }
                false
            }
            SlotMedia::Video(_) => {
                if let Some(gl) = self.backend.gl_mut() {
                    let _ = gl.make_current_surfaceless();
                }
                if let Some(SlotMedia::Video(wallpaper)) = self.slots.get_mut(&id).map(|s| &mut s.media) {
                    wallpaper.evict_textures();
                    return true;
                }
                false
            }
        }
    }

    /// Decides whether `SharedScene(sid)` needs a draw right now, or can sleep at 0 FPS.
    /// Returns `(should_draw, wake_from_timer_target)`.
    fn scene_needs_draw(
        &self,
        sid: u64,
        slot: &Slot,
        pointer_dirty: bool,
        force: bool,
        now: Instant,
        wake: &mut Option<Instant>,
    ) -> (bool, Option<f64>) {
        if force {
            return (true, None);
        }
        let Some(shared) = self.shared_scenes.get(&sid) else { return (false, None) };
        let act = shared.activity;
        let shaders_time = self.shaders_use_time();
        if act.continuous || shaders_time {
            return (true, None);
        }
        if act.video && (self.video_woke || !self.backend.has_gl_waker()) {
            return (true, None);
        }
        if act.pointer && pointer_dirty {
            return (true, None);
        }
        if act.daytime {
            let next_day = shared.last_daytime_draw + DAYTIME_IDLE_INTERVAL;
            if now >= next_day {
                return (true, None);
            }
            *wake = Some(wake.map_or(next_day, |at| at.min(next_day)));
        }
        if let Some(wake_clock) = act.next_wake {
            let rate = f64::from(slot.shown.look.rate);
            if rate > 0.0 {
                let remaining = (wake_clock - shared.clock).max(0.0);
                let wall = Duration::from_secs_f64((remaining / rate).min(3600.0));
                let target_wall = shared.last_tick + wall;
                if now >= target_wall {
                    return (true, Some(wake_clock));
                }
                *wake = Some(wake.map_or(target_wall, |at| at.min(target_wall)));
            }
        }
        if act.media {
            let next_media = shared.last_tick + MEDIA_IDLE_INTERVAL;
            if now >= next_media {
                return (true, None);
            }
            *wake = Some(wake.map_or(next_media, |at| at.min(next_media)));
        }
        if self.settings.audio_response && shared.wallpaper.wants_audio() {
            // Wake gently so `engine.listen()` notices when audio starts playing.
            let next_audio = now + AUDIO_SILENT_POLL_INTERVAL;
            *wake = Some(wake.map_or(next_audio, |at| at.min(next_audio)));
        }
        (false, None)
    }

    /// Steps `SharedScene(sid)` at most once per round.
    #[allow(clippy::too_many_arguments)]
    fn step_scene_once(
        &mut self,
        sid: u64,
        fallback_pointer: [f32; 2],
        fallback_down: bool,
        rate: f32,
        timer_target: Option<f64>,
        paused: bool,
        now: Instant,
    ) -> Option<FrameInput> {
        // Pick pointer from whichever unpaused head sharing this scene currently has focus.
        let mut pointer = fallback_pointer;
        let mut pointer_down = fallback_down;
        if let Some(focused) = self.display.pointer_on
            && self.slots.get(&focused).is_some_and(|s| !s.paused && s.media.scene_id() == Some(sid))
            && let Some(head) = self.display.heads.iter().find(|h| h.id == focused)
        {
            pointer = head.pointer;
            pointer_down = head.pointer_down;
        }
        if self.stepped_scenes.contains(&sid) {
            let clock = self.shared_scenes.get(&sid)?.clock;
            return Some(FrameInput { time: clock, pointer, pointer_down, daytime: control::daytime() });
        }
        let shared = self.shared_scenes.get_mut(&sid)?;
        if !paused {
            let wall_elapsed = now.duration_since(shared.last_tick).as_secs_f64();
            shared.clock =
                advance_scene_clock(shared.clock, wall_elapsed, rate, shared.idle_sleeping, timer_target);
        }
        shared.last_tick = now;
        shared.idle_sleeping = false;
        shared.evicted = false;
        let input = FrameInput { time: shared.clock, pointer, pointer_down, daytime: control::daytime() };
        if let Some(gl) = self.backend.gl_mut() {
            let _ = gl.make_current_surfaceless();
            gl.engine.step_wallpaper(&mut shared.wallpaper, &input);
            shared.activity = shared.wallpaper.activity(&gl.engine);
            if shared.activity.daytime {
                shared.last_daytime_draw = now;
            }
        }
        self.stepped_scenes.push(sid);
        Some(input)
    }

    /// Computes the frame interval cap for a slot (respecting CPU mode's 30 FPS default for scenes).
    fn frame_interval(&self, is_scene: bool) -> Option<Duration> {
        let fps = if self.settings.fps > 0 {
            self.settings.fps
        } else if self.active_renderer == Renderer::Cpu && is_scene {
            CPU_DEFAULT_SCENE_FPS
        } else {
            0
        };
        (fps > 0).then(|| Duration::from_secs_f64(1.0 / f64::from(fps)))
    }

    /// Draws every output that is due a frame. Returns when to wake up for the next one, if a timer is what it waits for.
    fn draw_due(&mut self) -> Option<Instant> {
        self.round = self.round.wrapping_add(1);
        self.stepped_scenes.clear();
        let now = Instant::now();
        let mut wake: Option<Instant> = None;

        // A plugin's page that is in view now (or was waited for long enough): what
        // was kept under it goes, the frame on our own surface and the plugin before.
        self.arrived.clear();
        for (id, slot) in &mut self.slots {
            if let (Some(_), Some(handed)) = (&slot.retiring, slot.handed) {
                let leaves = handed + PAGE_OUTLASTS;
                if now >= leaves {
                    slot.retiring = None;
                    slot.handed = None;
                } else {
                    wake = Some(wake.map_or(leaves, |at| at.min(leaves)));
                }
            }
            let Some(until) = slot.arriving else { continue };
            if now >= until || slot.renderer.as_mut().is_none_or(plugins::Renderer::ready) {
                self.arrived.push(*id);
            }
        }
        let arrived = std::mem::take(&mut self.arrived);
        for &id in &arrived {
            let Some(slot) = self.slots.get_mut(&id) else { continue };
            slot.arriving = None;
            slot.retiring = None;
            if std::mem::take(&mut slot.linger) && slot.media.is_none() {
                self.backend.invalidate_surface(id);
                if let Some(head) = self.display.heads.iter_mut().find(|head| head.id == id) {
                    head.sheet = None;
                }
                self.display.cover(id, self.settings.layer, self.settings.passthrough);
            }
        }
        self.arrived = arrived;
        self.arrived.clear();

        // Somebody listens to the system's sound only while a playing wallpaper reads the spectrum.
        let dt_round = now.duration_since(self.last_round).as_secs_f32().min(0.1);
        self.last_round = now;
        let listen = self.settings.audio_response
            && self.slots.values().any(|slot| {
                !slot.paused
                    && match &slot.media {
                        SlotMedia::Scene(sid) => {
                            self.shared_scenes.get(sid).is_some_and(|s| s.wallpaper.wants_audio())
                        }
                        _ => false,
                    }
            });
        let follow = self.slots.values().any(|slot| {
            !slot.paused
                && match &slot.media {
                    SlotMedia::Scene(sid) => {
                        self.shared_scenes.get(sid).is_some_and(|s| s.wallpaper.wants_media())
                    }
                    _ => false,
                }
        });
        if let Some(gl) = self.backend.gl_mut() {
            gl.engine.listen(listen, dt_round);
            gl.engine.follow_media(follow);
            if listen {
                // Refresh `activity` on audio-reactive scenes so silence -> sound wakes immediately.
                for shared in self.shared_scenes.values_mut() {
                    if shared.wallpaper.wants_audio() {
                        shared.activity = shared.wallpaper.activity(&gl.engine);
                    }
                }
            }
        }

        // Advance Tier 2/3 pause VRAM reclamation before drawing.
        self.advance_pause_tiers(now, &mut wake);

        // Once a second is plenty for upkeep (transcode checks, plugin reaping, mpv event draining).
        if now.duration_since(self.last_upkeep) >= Duration::from_secs(1) {
            self.last_upkeep = now;
            self.backend.drain_video_events();
            self.optimising = self.backend.optimise_videos();
            self.plugins.upkeep();
            for device in &mut self.devices {
                device.upkeep();
            }
            if self.release_at.is_some_and(|at| now >= at) {
                self.release();
                self.release_at = None;
            }
            // A wallpaper that gave up (a video that cannot be played) is reported and drops any stuck ghost.
            for slot in self.slots.values_mut() {
                if slot.ghost.as_ref().is_some_and(|g| g.expired(now)) {
                    slot.ghost = None;
                }
                if let SlotMedia::Video(w) = &slot.media
                    && let Some(why) = w.failure()
                {
                    slot.ghost = None;
                    if slot.error.is_none() {
                        slot.error = Some(why.to_owned());
                        log::error!("{why}");
                    }
                }
            }
            // A device's page is written for snapshots only while they are asked for.
            for slot in self.slots.values_mut() {
                if slot.stage.as_ref().is_some_and(|(_, until)| now >= *until)
                    && let Some((file, _)) = slot.stage.take()
                {
                    if let Some(renderer) = &mut slot.renderer {
                        renderer.send(
                            &wepaper_json::obj! { "cmd" => "stage", "file" => wepaper_json::Value::Null },
                        );
                    }
                    let _ = std::fs::remove_file(file);
                }
            }
            // What the plugins wrote is read, so that none waits on a full pipe.
            for slot in self.slots.values_mut() {
                for plugin in slot.renderer.iter_mut().chain(slot.retiring.iter_mut()) {
                    plugin.ready();
                }
            }
            // A renderer plugin that died leaves its output empty, and says so.
            for slot in self.slots.values_mut() {
                if slot.renderer.as_mut().is_some_and(|renderer| !renderer.alive()) {
                    let plugin = slot.renderer.take().map(|r| r.plugin.clone()).unwrap_or_default();
                    slot.error = Some(format!("the {plugin} plugin stopped"));
                    self.sound_dirty = true;
                    log::error!("the {plugin} plugin stopped");
                }
            }
            // Prune unattached & released shared `wl_shm` pools (never destroying live attached ones).
            self.prune_shared_shm();
        }

        let mut any_gl_draw = match self.active_renderer {
            Renderer::Gpu => self.draw_monitors_gpu(now, &mut wake),
            Renderer::Cpu => self.draw_monitors_cpu(now, &mut wake),
        };
        any_gl_draw |= self.draw_devices(now, &mut wake);

        // Call `engine.end_frame()` once per render round rather than per output.
        if any_gl_draw && let Some(gl) = self.backend.gl_mut() {
            gl.engine.end_frame();
        }
        wake
    }

    /// Computes target GPU buffer size for a monitor (honoring `render_scale` and native video sizing).
    fn desired_gpu_size(&self, sheet: &Sheet, slot: &Slot) -> (u32, u32) {
        let base = sheet.render_pixels(self.settings.render_scale);
        let SlotMedia::Video(wallpaper) = &slot.media else { return base };
        let fill = slot.shown.fill.unwrap_or(self.settings.fill);
        if self.has_enabled_shader_plugin() || !slot.shown.look.plain_picture() {
            return base;
        }
        shrink_for_video(
            base,
            wallpaper.video_size().or_else(|| wallpaper.native_size()),
            fill,
            &slot.shown.look,
            sheet.has_viewport(),
            slot.ghost.is_some(),
        )
    }

    fn draw_monitors_gpu(&mut self, now: Instant, wake: &mut Option<Instant>) -> bool {
        self.head_ids.clear();
        self.head_ids.extend(self.display.heads.iter().map(|h| h.id));
        let head_ids = std::mem::take(&mut self.head_ids);

        // Count how many due unpaused heads share the exact same `(scene_id, size, fill, frame)`
        // with no ghost so we render the scene ONCE into a pooled target and blit to each.
        let mut share_counts: Vec<(SharedGpuKey, usize)> = Vec::new();
        for &id in &head_ids {
            let Some(head) = self.display.heads.iter().find(|h| h.id == id) else { continue };
            let Some(sheet) = head.sheet.as_ref().filter(|s| s.is_configured()) else { continue };
            let Some(slot) = self.slots.get(&id) else { continue };
            let SlotMedia::Scene(sid) = slot.media else { continue };
            if slot.paused || slot.ghost.is_some() || (sheet.frame_pending && !slot.stale) {
                continue;
            }
            let key = SharedGpuKey {
                scene_id: sid,
                size: self.desired_gpu_size(sheet, slot),
                fill: fill_code(slot.shown.fill.unwrap_or(self.settings.fill)),
                frame_bits: frame_bits(slot.shown.look.frame()),
            };
            match share_counts.iter_mut().find(|(k, _)| *k == key) {
                Some((_, count)) => *count += 1,
                None => share_counts.push((key, 1)),
            }
        }
        let mut shared_targets: Vec<(SharedGpuKey, gpu::Target)> = Vec::new();
        let mut any_gl_draw = false;

        for &id in &head_ids {
            let Some(head_idx) = self.display.heads.iter().position(|h| h.id == id) else { continue };
            let (is_configured, frame_pending, pointer, pointer_down, pointer_dirty) = {
                let head = &self.display.heads[head_idx];
                let Some(sheet) = head.sheet.as_ref() else { continue };
                (
                    sheet.is_configured(),
                    sheet.frame_pending,
                    head.pointer,
                    head.pointer_down,
                    head.pointer_dirty,
                )
            };
            if !is_configured {
                continue;
            }
            let Some(slot) = self.slots.get(&id) else { continue };
            if slot.media.is_none() {
                continue;
            }
            if slot.paused && !slot.stale {
                continue;
            }
            if frame_pending && !slot.stale {
                continue;
            }
            let is_scene = slot.media.scene_id().is_some();
            let force = slot.stale || slot.ghost.is_some();

            // Static/idle scene sleep: 0 FPS, 0 GPU wakeups when nothing animates.
            let mut timer_target = None;
            if let SlotMedia::Scene(sid) = slot.media {
                let (needs, t_wake) = self.scene_needs_draw(sid, slot, pointer_dirty, force, now, wake);
                if !needs {
                    if let Some(shared) = self.shared_scenes.get_mut(&sid) {
                        shared.idle_sleeping = true;
                    }
                    continue;
                }
                timer_target = t_wake;
            } else if !force && !self.video_woke && self.backend.has_waker() {
                // Video with no new frame and no stale/ghost: skip EGL context switch entirely.
                continue;
            }

            if let Some(interval) = self.frame_interval(is_scene)
                && !slot.stale
            {
                if now + Duration::from_millis(1) < slot.due {
                    *wake = Some(wake.map_or(slot.due, |at| at.min(slot.due)));
                    continue;
                }
                if let Some(slot_mut) = self.slots.get_mut(&id) {
                    slot_mut.due = (slot_mut.due + interval).max(now);
                }
            }

            // Advance video clock (scenes advance inside `step_scene_once`).
            let (fill, look, paused, rate, media_scene_id) = {
                let slot_mut = self.slots.get_mut(&id).expect("checked above");
                if slot_mut.paused {
                    slot_mut.ghost = None;
                    slot_mut.paused_since = Some(now);
                    slot_mut.pause_tier = 1;
                }
                if slot_mut.media.scene_id().is_none() {
                    if !slot_mut.paused {
                        slot_mut.clock += now.duration_since(slot_mut.last_tick).as_secs_f64().min(0.25)
                            * f64::from(slot_mut.shown.look.rate);
                    }
                    slot_mut.last_tick = now;
                }
                (
                    slot_mut.shown.fill.unwrap_or(self.settings.fill),
                    slot_mut.shown.look,
                    slot_mut.paused,
                    slot_mut.shown.look.rate,
                    slot_mut.media.scene_id(),
                )
            };

            let target_size = {
                let sheet = self.display.heads[head_idx].sheet.as_ref().expect("checked");
                let slot = self.slots.get(&id).expect("checked");
                self.desired_gpu_size(sheet, slot)
            };

            // Step shared scene once before rendering any output.
            let scene_input = if let Some(sid) = media_scene_id {
                let Some(inp) =
                    self.step_scene_once(sid, pointer, pointer_down, rate, timer_target, paused, now)
                else {
                    continue;
                };
                if let Some(slot_mut) = self.slots.get_mut(&id) {
                    slot_mut.clock = inp.time;
                }
                Some(inp)
            } else {
                None
            };

            // If this head belongs to a shared render group (2+ outputs), render into a pooled target once.
            let shared_key = media_scene_id
                .filter(|_| self.slots.get(&id).is_some_and(|s| s.ghost.is_none()))
                .map(|scene_id| SharedGpuKey {
                    scene_id,
                    size: target_size,
                    fill: fill_code(fill),
                    frame_bits: frame_bits(look.frame()),
                })
                .filter(|key| share_counts.iter().any(|(k, c)| k == key && *c >= 2));

            if let Some(key) = shared_key
                && !shared_targets.iter().any(|(k, _)| *k == key)
                && let Some(input) = scene_input
            {
                let Backend::Gpu { gl, .. } = &mut self.backend else { continue };
                if gl.make_current_surfaceless().is_ok()
                    && let Ok(target) =
                        gl.engine.pool().take(target_size.0, target_size.1, gpu::TextureFormat::Rgba8)
                    && let Some(shared) = self.shared_scenes.get_mut(&key.scene_id)
                {
                    shared.wallpaper.set_fill(fill);
                    shared.wallpaper.set_frame(look.frame());
                    gl.engine.draw_wallpaper(
                        &mut shared.wallpaper,
                        &input,
                        Some(target.framebuffer()),
                        target_size,
                        true,
                    );
                    shared_targets.push((key, target));
                    any_gl_draw = true;
                }
            }

            // Lazily fit/resize the EGL window surface to `target_size`.
            let compositor = self.display.compositor.clone();
            let queue = self.display.queue.clone();
            let fitted = {
                let Backend::Gpu { gl, .. } = &mut self.backend else { continue };
                let sheet = self.display.heads[head_idx].sheet.as_mut().expect("checked");
                let need_fit = sheet.egl.is_none() || sheet.resized || sheet.buffer_size != target_size;
                if need_fit {
                    let had_egl = sheet.egl.is_some();
                    let ok = sheet.fit_gpu(&gl.context, &compositor, &queue, target_size);
                    if ok && !had_egl {
                        gl.current_surface = Some(id);
                    }
                    ok
                } else {
                    true
                }
            };
            if !fitted {
                continue;
            }

            let Backend::Gpu { gl, .. } = &mut self.backend else { continue };
            let egl = self.display.heads[head_idx]
                .sheet
                .as_ref()
                .and_then(|s| s.egl.as_ref())
                .expect("fitted above");
            if gl.make_current_head(id, egl).is_err() {
                continue;
            }
            let clock = self.slots.get(&id).map_or(0.0, |s| s.clock);
            let input = scene_input.unwrap_or(FrameInput {
                time: clock,
                pointer,
                pointer_down,
                daytime: control::daytime(),
            });
            let drew = if let Some(key) = shared_key
                && let Some((_, target)) = shared_targets.iter().find(|(k, _)| *k == key)
            {
                present_shared_target(gl, target, look, clock, None, target_size);
                true
            } else {
                let slot_mut = self.slots.get_mut(&id).expect("checked");
                match &mut slot_mut.media {
                    SlotMedia::Scene(sid) => self.shared_scenes.get_mut(sid).is_some_and(|shared| {
                        shared.wallpaper.set_fill(fill);
                        shared.wallpaper.set_frame(look.frame());
                        paint_wallpaper(
                            gl,
                            &mut shared.wallpaper,
                            look,
                            clock,
                            &input,
                            None,
                            target_size,
                            force,
                            true,
                        )
                    }),
                    SlotMedia::Video(wallpaper) => {
                        paint_wallpaper(gl, wallpaper, look, clock, &input, None, target_size, force, false)
                    }
                    SlotMedia::None => false,
                }
            };
            if !drew {
                continue;
            }
            any_gl_draw = true;
            if let Some(slot_mut) = self.slots.get_mut(&id)
                && let Some(ghost) = &mut slot_mut.ghost
            {
                let fits = ghost.size() == target_size;
                let left = fits.then(|| ghost.left(now)).flatten();
                match (ghost.picture.as_gpu(), left, &mut gl.fade_pass) {
                    (Some(picture), Some(left), Some(pass)) => {
                        pass.set("u_Amount", left);
                        gl.engine.lay_over(pass, picture, None, target_size);
                    }
                    _ => slot_mut.ghost = None,
                }
            }
            self.display.heads[head_idx].pointer_dirty = false;
            let want_frame_cb = self.slots.get(&id).is_some_and(|slot| {
                !slot.paused
                    && (slot.ghost.is_some()
                        || match &slot.media {
                            SlotMedia::Scene(sid) => self
                                .shared_scenes
                                .get(sid)
                                .is_some_and(|s| s.activity.continuous || gl.shaders_use_time()),
                            SlotMedia::Video(_) => true,
                            SlotMedia::None => false,
                        })
            });
            let slot_mut = self.slots.get_mut(&id).expect("checked");
            slot_mut.stale = false;
            slot_mut.last_draw = now;
            if now.duration_since(slot_mut.frames.0) >= Duration::from_secs(1) {
                slot_mut.frames = (now, 0, slot_mut.frames.1);
            }
            slot_mut.frames.1 += 1;
            if slot_mut.light_frames == 0 {
                let took = gl.engine.gl().wait_for_gpu(Duration::from_millis(50));
                if took < Duration::from_micros(600) {
                    slot_mut.light_frames = 60;
                }
            } else {
                slot_mut.light_frames -= 1;
            }
            if want_frame_cb {
                self.display.request_frame(id);
            }
            let egl = self.display.heads[head_idx]
                .sheet
                .as_ref()
                .and_then(|s| s.egl.as_ref())
                .expect("fitted above");
            if let Err(error) = gl.context.present(egl) {
                log::warn!("{error}");
            } else if let Some(sheet) = self.display.heads[head_idx].sheet.as_mut()
                && sheet.pause_snapshot.as_ref().is_some_and(|snap| !snap.is_in_use())
            {
                // Release the Tier-2 pause snapshot memfd once the resumed GPU frame has been presented.
                sheet.pause_snapshot = None;
            }
            if let Some(slot_mut) = self.slots.get_mut(&id)
                && slot_mut.retiring.is_some()
                && slot_mut.handed.is_none()
            {
                slot_mut.handed = Some(Instant::now());
            }
            if gl.context.hoards_releases()
                && let Some(sheet) = self.display.heads[head_idx].sheet.as_mut()
                && sheet.shown_one()
                && gl.make_current_surfaceless().is_ok()
            {
                sheet.renew();
            }
        }

        // Return pooled shared targets cleanly.
        if !shared_targets.is_empty()
            && let Backend::Gpu { gl, .. } = &mut self.backend
        {
            for (_, target) in shared_targets {
                gl.engine.pool().give(target);
            }
        }

        self.head_ids = head_ids;
        self.head_ids.clear();
        any_gl_draw
    }

    fn draw_monitors_cpu(&mut self, now: Instant, wake: &mut Option<Instant>) -> bool {
        self.head_ids.clear();
        self.head_ids.extend(self.display.heads.iter().map(|h| h.id));
        let head_ids = std::mem::take(&mut self.head_ids);
        let has_shaders = self.has_enabled_shader_plugin();
        let has_waker = self.backend.has_waker();

        // Pre-scan which outputs can share a single `SharedShmEntry` (2+ monitors with identical scene/video).
        let mut shm_key_counts: Vec<(SharedShmKey, usize)> = Vec::new();
        for &id in &head_ids {
            let Some(head) = self.display.heads.iter().find(|h| h.id == id) else { continue };
            let Some(sheet) = head.sheet.as_ref().filter(|s| s.is_configured()) else { continue };
            let Some(slot) = self.slots.get(&id) else { continue };
            if slot.paused || slot.ghost.is_some() {
                continue;
            }
            let key = self.cpu_shared_shm_key(sheet, slot, has_shaders);
            if let Some(key) = key {
                match shm_key_counts.iter_mut().find(|(k, _)| *k == key) {
                    Some((_, count)) => *count += 1,
                    None => shm_key_counts.push((key, 1)),
                }
            }
        }

        // Track shared chains already handled during this round.
        let mut rendered_shared: Vec<RenderedShared> = Vec::new();
        let mut any_gl_draw = false;

        for &id in &head_ids {
            let Some(head_idx) = self.display.heads.iter().position(|h| h.id == id) else { continue };
            let (
                is_configured,
                frame_pending,
                pointer,
                pointer_down,
                pointer_dirty,
                has_viewport,
                phys_px,
                render_px,
            ) = {
                let head = &self.display.heads[head_idx];
                let Some(sheet) = head.sheet.as_ref() else { continue };
                (
                    sheet.is_configured(),
                    sheet.frame_pending,
                    head.pointer,
                    head.pointer_down,
                    head.pointer_dirty,
                    sheet.has_viewport(),
                    sheet.pixels(),
                    sheet.render_pixels(self.settings.render_scale),
                )
            };
            if !is_configured {
                continue;
            }
            let Some(slot) = self.slots.get(&id) else { continue };
            if slot.media.is_none() {
                continue;
            }
            if slot.paused && !slot.stale {
                continue;
            }
            if frame_pending && !slot.stale {
                continue;
            }
            let is_scene = slot.media.scene_id().is_some();
            let force = slot.stale || slot.ghost.is_some();

            let mut timer_target = None;
            if let SlotMedia::Scene(sid) = slot.media {
                let (needs, t_wake) = self.scene_needs_draw(sid, slot, pointer_dirty, force, now, wake);
                if !needs {
                    if let Some(shared) = self.shared_scenes.get_mut(&sid) {
                        shared.idle_sleeping = true;
                    }
                    continue;
                }
                timer_target = t_wake;
            } else if !force && !self.video_woke && has_waker {
                continue;
            }

            if let Some(interval) = self.frame_interval(is_scene)
                && !slot.stale
            {
                if now + Duration::from_millis(1) < slot.due {
                    *wake = Some(wake.map_or(slot.due, |at| at.min(slot.due)));
                    continue;
                }
                if let Some(slot_mut) = self.slots.get_mut(&id) {
                    slot_mut.due = (slot_mut.due + interval).max(now);
                }
            }

            let (fill, look, paused, rate, media_scene_id) = {
                let slot_mut = self.slots.get_mut(&id).expect("checked");
                if slot_mut.paused {
                    slot_mut.ghost = None;
                    slot_mut.paused_since = Some(now);
                    slot_mut.pause_tier = 1;
                }
                if slot_mut.media.scene_id().is_none() {
                    if !slot_mut.paused {
                        slot_mut.clock += now.duration_since(slot_mut.last_tick).as_secs_f64().min(0.25)
                            * f64::from(slot_mut.shown.look.rate);
                    }
                    slot_mut.last_tick = now;
                }
                (
                    slot_mut.shown.fill.unwrap_or(self.settings.fill),
                    slot_mut.shown.look,
                    slot_mut.paused,
                    slot_mut.shown.look.rate,
                    slot_mut.media.scene_id(),
                )
            };

            let shared_key = {
                let sheet = self.display.heads[head_idx].sheet.as_ref().expect("checked");
                let slot = self.slots.get(&id).expect("checked");
                (!slot.paused && slot.ghost.is_none())
                    .then(|| self.cpu_shared_shm_key(sheet, slot, has_shaders))
                    .flatten()
                    .filter(|k| shm_key_counts.iter().any(|(cand, c)| cand == k && *c >= 2))
            };

            if let Some(sid) = media_scene_id {
                // Scene rendered via lazy Mesa `llvmpipe` offscreen FBO -> `wl_shm`.
                let Some(input) =
                    self.step_scene_once(sid, pointer, pointer_down, rate, timer_target, paused, now)
                else {
                    continue;
                };
                if let Some(slot_mut) = self.slots.get_mut(&id) {
                    slot_mut.clock = input.time;
                }
                let want_frame_cb = !paused
                    && (self.slots.get(&id).is_some_and(|s| s.ghost.is_some())
                        || self.shared_scenes.get(&sid).is_some_and(|s| s.activity.continuous)
                        || self.shaders_use_time());
                let drew_gl = self.present_cpu_scene(
                    id,
                    head_idx,
                    sid,
                    render_px,
                    fill,
                    look,
                    &input,
                    force,
                    want_frame_cb,
                    shared_key,
                    &mut rendered_shared,
                    now,
                );
                any_gl_draw |= drew_gl;
            } else if !has_shaders {
                // Pure Zero-VRAM CPU video path (`MPV_RENDER_API_TYPE_SW` -> `wl_shm`, ZERO EGL/GL!).
                self.present_cpu_video(
                    id,
                    head_idx,
                    phys_px,
                    render_px,
                    has_viewport,
                    fill,
                    look,
                    paused,
                    force,
                    shared_key,
                    &mut rendered_shared,
                    now,
                );
            } else {
                // CPU video with an enabled GLSL output shader plugin: lazily init Mesa software GL.
                let drew_gl =
                    self.present_cpu_video_shaded(id, head_idx, render_px, fill, look, paused, force, now);
                any_gl_draw |= drew_gl;
            }
        }

        self.head_ids = head_ids;
        self.head_ids.clear();
        any_gl_draw
    }

    fn cpu_shared_shm_key(&self, sheet: &Sheet, slot: &Slot, has_shaders: bool) -> Option<SharedShmKey> {
        let fill = slot.shown.fill.unwrap_or(self.settings.fill);
        let look = slot.shown.look;
        match &slot.media {
            SlotMedia::Scene(sid) => Some(SharedShmKey::Scene {
                scene_id: *sid,
                size: sheet.render_pixels(self.settings.render_scale),
                fill: fill_code(fill),
                look_bits: look_visual_bits(&look),
            }),
            SlotMedia::Video(Wallpaper::Video(video)) if !has_shaders => {
                let stream_ptr = Rc::as_ptr(video.stream()) as usize;
                let frame_size = video.video_size()?;
                let fast = sheet.has_viewport()
                    && look.plain_picture()
                    && wepaper_ipc::Cut::new(
                        frame_size,
                        sheet.pixels(),
                        fill_to_fit(fill),
                        look_framing(&look),
                    )
                    .viewport_source()
                    .is_some();
                if fast {
                    Some(SharedShmKey::VideoFast { stream_ptr, size: frame_size })
                } else {
                    let size = shrink_for_video(
                        sheet.render_pixels(self.settings.render_scale),
                        Some(frame_size),
                        fill,
                        &look,
                        sheet.has_viewport(),
                        false,
                    );
                    Some(SharedShmKey::VideoCut {
                        stream_ptr,
                        size,
                        fill: fill_code(fill),
                        look_bits: look_visual_bits(&look),
                    })
                }
            }
            _ => None,
        }
    }

    fn get_or_create_shared_shm(&mut self, key: SharedShmKey, size: (u32, u32)) -> Option<u32> {
        if let Some((&owner_id, entry)) =
            self.shared_shm.iter_mut().find(|(_, e)| !e.retired && e.key == key && e.chain.size() == size)
        {
            entry.last_used_round = self.round;
            return Some(owner_id);
        }
        let owner_id = self.next_shared_shm_id;
        self.next_shared_shm_id = self.next_shared_shm_id.wrapping_add(1).max(1);
        let chain = match self.display.create_shared_shm(owner_id, size.0, size.1) {
            Ok(chain) => chain,
            Err(error) => {
                log::error!("shared wl_shm ({}x{}): {error}", size.0, size.1);
                return None;
            }
        };
        self.shared_shm.insert(
            owner_id,
            SharedShmEntry {
                key,
                chain,
                last_used_round: self.round,
                frame_serial: 0,
                last_damage: shm::DamageRects::empty(),
                last_video_serial: 0,
                retired: false,
            },
        );
        Some(owner_id)
    }

    #[allow(clippy::too_many_arguments)]
    fn present_cpu_scene(
        &mut self,
        id: u32,
        head_idx: usize,
        sid: u64,
        size: (u32, u32),
        fill: Fill,
        look: look::Look,
        input: &FrameInput,
        force: bool,
        want_frame_cb: bool,
        shared_key: Option<SharedShmKey>,
        rendered_shared: &mut Vec<RenderedShared>,
        now: Instant,
    ) -> bool {
        let compositor = self.display.compositor.clone();
        let queue = self.display.queue.clone();
        let req_id = want_frame_cb.then_some(id);

        if let Some(key) = shared_key
            && let Some(owner_id) = self.get_or_create_shared_shm(key, size)
        {
            let mut drew_gl = false;
            let pos = if let Some(p) = rendered_shared.iter().position(|r| r.owner_id == owner_id) {
                p
            } else {
                // First monitor in the shared group renders once into `scratch_bgra` and diffs into shared chain.
                let (back, has_committed) = self
                    .shared_shm
                    .get(&owner_id)
                    .map_or((None, false), |e| (e.chain.acquire_back(), e.chain.has_committed()));
                if let Some(back) = back {
                    let rendered = {
                        let Backend::Cpu { gl: Some(gl), scratch_bgra, .. } = &mut self.backend else {
                            return false;
                        };
                        if gl.make_current_surfaceless().is_err() {
                            return false;
                        }
                        let Ok(target) = gl.engine.pool().take(size.0, size.1, gpu::TextureFormat::Rgba8)
                        else {
                            return false;
                        };
                        let ok = self.shared_scenes.get_mut(&sid).is_some_and(|shared| {
                            shared.wallpaper.set_fill(fill);
                            shared.wallpaper.set_frame(look.frame());
                            paint_wallpaper(
                                gl,
                                &mut shared.wallpaper,
                                look,
                                input.time,
                                input,
                                Some(target.framebuffer()),
                                size,
                                true,
                                true,
                            )
                        });
                        if ok {
                            scratch_bgra.resize(size.0 as usize * size.1 as usize * 4, 0);
                            target.read_bgra_into(scratch_bgra);
                        }
                        gl.engine.pool().give(target);
                        ok
                    };
                    if !rendered {
                        return false;
                    }
                    drew_gl = true;
                    let Backend::Cpu { scratch_bgra, .. } = &self.backend else { return false };
                    let entry = self.shared_shm.get_mut(&owner_id).expect("created above");
                    let force_write = !entry.chain.has_committed();
                    let stride = entry.chain.stride();
                    let (prev, dst) = entry.chain.back_and_prev(back);
                    let damage = shm::flip_and_diff_bgra(
                        scratch_bgra,
                        size.0 as usize * 4,
                        (!force_write).then_some(prev).flatten(),
                        dst,
                        size.0,
                        size.1,
                        stride,
                    );
                    let slot_to_commit = if !damage.is_empty() {
                        entry.frame_serial += 1;
                        entry.last_damage = damage.clone();
                        Some(back)
                    } else {
                        None
                    };
                    rendered_shared.push(RenderedShared {
                        owner_id,
                        back_slot: slot_to_commit,
                        damage,
                        committed_primary: false,
                        back_busy: false,
                    });
                    rendered_shared.len() - 1
                } else if has_committed {
                    // Back slot is still held by a staggered head: do NOT early-return, let
                    // behind heads commit `last_committed_slot()` so they release the old slot.
                    rendered_shared.push(RenderedShared {
                        owner_id,
                        back_slot: None,
                        damage: shm::DamageRects::empty(),
                        committed_primary: true,
                        back_busy: true,
                    });
                    rendered_shared.len() - 1
                } else {
                    if let Some(slot_mut) = self.slots.get_mut(&id) {
                        slot_mut.stale = true;
                    }
                    return false;
                }
            };

            let rs = &mut rendered_shared[pos];
            let entry = self.shared_shm.get_mut(&owner_id).expect("exists");
            let sheet = self.display.heads[head_idx].sheet.as_mut().expect("checked");
            let (slot_stale, prev_shared) =
                self.slots.get(&id).map_or((true, (0, 0)), |s| (s.stale, s.last_shared_frame));
            let slot_behind = prev_shared != (owner_id, entry.frame_serial);
            let contiguous = shared_frame_contiguous(prev_shared, owner_id, entry.frame_serial);
            let force_full = slot_stale || !sheet.shm_shared || !contiguous;
            if let Some(back_slot) = rs.back_slot {
                let buffer = entry.chain.buffer_for(id, back_slot, &queue);
                let committed = sheet.commit_shm(
                    &compositor,
                    &queue,
                    &buffer,
                    size,
                    None,
                    &rs.damage,
                    force_full,
                    req_id,
                );
                if committed {
                    entry.chain.mark_committed_for(id, back_slot, !rs.committed_primary);
                    rs.committed_primary = true;
                    sheet.shm = None;
                    sheet.shm_shared = true;
                    sheet.resized = false;
                    let serial = entry.frame_serial;
                    if let Some(slot_mut) = self.slots.get_mut(&id) {
                        slot_mut.last_shared_frame = (owner_id, serial);
                    }
                    self.record_monitor_presented(id, head_idx, now);
                } else {
                    self.display.heads[head_idx].pointer_dirty = false;
                }
            } else if (slot_stale || !sheet.shm_shared || slot_behind)
                && let Some(prev_slot) = entry.chain.last_committed_slot()
            {
                let dmg = if force_full || entry.last_damage.is_empty() {
                    shm::DamageRects::full(size.0, size.1)
                } else {
                    entry.last_damage.clone()
                };
                let buffer = entry.chain.buffer_for(id, prev_slot, &queue);
                if sheet.commit_shm(
                    &compositor,
                    &queue,
                    &buffer,
                    size,
                    None,
                    &dmg,
                    force_full || entry.last_damage.is_empty(),
                    req_id,
                ) {
                    entry.chain.mark_committed_for(id, prev_slot, false);
                    sheet.shm = None;
                    sheet.shm_shared = true;
                    sheet.resized = false;
                    let serial = entry.frame_serial;
                    if let Some(slot_mut) = self.slots.get_mut(&id) {
                        slot_mut.last_shared_frame = (owner_id, serial);
                    }
                    self.record_monitor_presented(id, head_idx, now);
                }
            } else if rs.back_busy {
                // Caught-up head waiting on another head to release the back slot: keep `due = now`
                // and preserve `stale`/`pointer_dirty` so it renders immediately once released.
                if let Some(slot_mut) = self.slots.get_mut(&id) {
                    slot_mut.due = now;
                }
            } else {
                // Identical frame already shown on this head: skip commit completely!
                self.display.heads[head_idx].pointer_dirty = false;
                if let Some(slot_mut) = self.slots.get_mut(&id) {
                    slot_mut.stale = false;
                }
            }
            return drew_gl;
        }

        // Per-monitor `wl_shm` scene path.
        let shm_global = match self.display.shm.clone() {
            Some(s) => s,
            None => return false,
        };
        let fitted = self.display.heads[head_idx]
            .sheet
            .as_mut()
            .is_some_and(|sheet| sheet.fit_shm(&shm_global, &compositor, &queue, id, size));
        if !fitted {
            return false;
        }
        let Some(back) = self.display.heads[head_idx]
            .sheet
            .as_ref()
            .and_then(|s| s.shm.as_ref())
            .and_then(shm::ShmChain::acquire_back)
        else {
            if let Some(slot_mut) = self.slots.get_mut(&id) {
                slot_mut.stale = true;
            }
            return false;
        };

        let rendered = {
            let Backend::Cpu { gl: Some(gl), scratch_bgra, .. } = &mut self.backend else { return false };
            if gl.make_current_surfaceless().is_err() {
                return false;
            }
            let Ok(target) = gl.engine.pool().take(size.0, size.1, gpu::TextureFormat::Rgba8) else {
                return false;
            };
            let ok = self.shared_scenes.get_mut(&sid).is_some_and(|shared| {
                shared.wallpaper.set_fill(fill);
                shared.wallpaper.set_frame(look.frame());
                paint_wallpaper(
                    gl,
                    &mut shared.wallpaper,
                    look,
                    input.time,
                    input,
                    Some(target.framebuffer()),
                    size,
                    force,
                    true,
                )
            });
            if ok {
                scratch_bgra.resize(size.0 as usize * size.1 as usize * 4, 0);
                target.read_bgra_into(scratch_bgra);
            }
            gl.engine.pool().give(target);
            ok
        };
        if !rendered {
            return false;
        }

        let Backend::Cpu { scratch_bgra, .. } = &self.backend else { return false };
        let sheet = self.display.heads[head_idx].sheet.as_mut().expect("fitted");
        let force_full = self.slots.get(&id).is_some_and(|s| s.stale) || sheet.buffer_size != size;
        let chain = sheet.shm.as_mut().expect("fitted");
        let stride = chain.stride();
        let (prev, dst) = chain.back_and_prev(back);
        let ghost_blend = self.slots.get_mut(&id).and_then(|slot| {
            let ghost = slot.ghost.as_mut()?;
            if ghost.size() != size {
                slot.ghost = None;
                return None;
            }
            match ghost.left(now) {
                Some(left) => Some(left),
                None => {
                    slot.ghost = None;
                    None
                }
            }
        });
        let damage = if let Some(left) = ghost_blend
            && let Some((ghost_px, _)) =
                self.slots.get(&id).and_then(|s| s.ghost.as_ref()).and_then(|g| g.picture.as_cpu())
        {
            // Flip bottom-up GL readback into `dst`, mix old CPU ghost over it, then diff against `prev`.
            let _ =
                shm::flip_and_diff_bgra(scratch_bgra, size.0 as usize * 4, None, dst, size.0, size.1, stride);
            fade::mix_strided(
                dst,
                stride,
                ghost_px,
                size.0 as usize * 4,
                size.0 as usize * 4,
                size.1 as usize,
                1.0 - left,
            );
            match prev.filter(|_| !force_full) {
                Some(prev) => shm::diff_xrgb(prev, dst, size.0, size.1, stride),
                None => shm::DamageRects::full(size.0, size.1),
            }
        } else {
            shm::flip_and_diff_bgra(
                scratch_bgra,
                size.0 as usize * 4,
                prev.filter(|_| !force_full),
                dst,
                size.0,
                size.1,
                stride,
            )
        };
        let buffer = chain.buffer(back).clone();
        let committed =
            sheet.commit_shm(&compositor, &queue, &buffer, size, None, &damage, force_full, req_id);
        if committed {
            if let Some(chain) = sheet.shm.as_mut() {
                chain.mark_committed(back);
            }
            if let Some(slot_mut) = self.slots.get_mut(&id) {
                slot_mut.last_shared_frame = (0, 0);
            }
            self.record_monitor_presented(id, head_idx, now);
        } else {
            self.display.heads[head_idx].pointer_dirty = false;
            if let Some(slot_mut) = self.slots.get_mut(&id) {
                slot_mut.stale = false;
            }
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn present_cpu_video(
        &mut self,
        id: u32,
        head_idx: usize,
        phys_px: (u32, u32),
        render_px: (u32, u32),
        has_viewport: bool,
        fill: Fill,
        look: look::Look,
        paused: bool,
        force: bool,
        shared_key: Option<SharedShmKey>,
        rendered_shared: &mut Vec<RenderedShared>,
        now: Instant,
    ) {
        let ready = match self.slots.get_mut(&id).map(|s| &mut s.media) {
            Some(SlotMedia::Video(Wallpaper::Video(video))) => video.poll_cpu(force),
            _ => false,
        };
        if !ready {
            return;
        }
        let stream = match self.slots.get(&id).map(|s| &s.media) {
            Some(SlotMedia::Video(Wallpaper::Video(video))) => video.stream().clone(),
            _ => return,
        };
        let stream_ref = stream.borrow();
        let Some(cpu_frame) = stream_ref.cpu_frame() else { return };
        let frame_size = cpu_frame.size();
        let fit = fill_to_fit(fill);
        let framing = look_framing(&look);
        let has_ghost = self.slots.get(&id).is_some_and(|s| s.ghost.is_some());
        let viewport_src = if has_viewport && !has_ghost && look.plain_picture() {
            wepaper_ipc::Cut::new(frame_size, phys_px, fit, framing).viewport_source()
        } else {
            None
        };
        let target_size = match viewport_src {
            Some(_) => frame_size,
            None => shrink_for_video(render_px, Some(frame_size), fill, &look, has_viewport, has_ghost),
        };
        let compositor = self.display.compositor.clone();
        let queue = self.display.queue.clone();
        let req_id = (!paused).then_some(id);

        if let Some(key) = shared_key {
            let shared_size = match &key {
                SharedShmKey::VideoFast { size, .. } | SharedShmKey::VideoCut { size, .. } => *size,
                SharedShmKey::Scene { size, .. } => *size,
            };
            if shared_size == target_size
                && let Some(owner_id) = self.get_or_create_shared_shm(key, target_size)
            {
                let video_serial = stream_ref.serial();
                let pos = if let Some(p) = rendered_shared.iter().position(|r| r.owner_id == owner_id) {
                    p
                } else if self
                    .shared_shm
                    .get(&owner_id)
                    .is_some_and(|e| e.chain.has_committed() && e.last_video_serial == video_serial)
                {
                    // Frame already uploaded into this shared pool on an earlier round (async refresh rate).
                    rendered_shared.push(RenderedShared {
                        owner_id,
                        back_slot: None,
                        damage: shm::DamageRects::empty(),
                        committed_primary: true,
                        back_busy: false,
                    });
                    rendered_shared.len() - 1
                } else {
                    let (back, has_committed) = self
                        .shared_shm
                        .get(&owner_id)
                        .map_or((None, false), |e| (e.chain.acquire_back(), e.chain.has_committed()));
                    if let Some(back) = back {
                        let entry = self.shared_shm.get_mut(&owner_id).expect("created");
                        let force_write = !entry.chain.has_committed();
                        let stride = entry.chain.stride();
                        let (prev, dst) = entry.chain.back_and_prev(back);
                        let damage = if viewport_src.is_some() {
                            shm::copy_and_diff_xrgb(
                                cpu_frame.bytes(),
                                cpu_frame.stride(),
                                prev.filter(|_| !force_write),
                                dst,
                                target_size.0,
                                target_size.1,
                                stride,
                            )
                        } else {
                            wepaper_ipc::Cut::new(frame_size, target_size, fit, framing)
                                .apply_bgra_to_bgra_strided(
                                    cpu_frame.bytes(),
                                    cpu_frame.stride(),
                                    dst,
                                    stride,
                                );
                            if !look.plain_picture() {
                                look::apply_cpu_bgra(dst, stride, target_size.0, target_size.1, &look);
                            }
                            match prev.filter(|_| !force_write) {
                                Some(prev) => shm::diff_xrgb(prev, dst, target_size.0, target_size.1, stride),
                                None => shm::DamageRects::full(target_size.0, target_size.1),
                            }
                        };
                        entry.last_video_serial = video_serial;
                        let slot_opt = if !damage.is_empty() {
                            entry.frame_serial += 1;
                            entry.last_damage = damage.clone();
                            Some(back)
                        } else {
                            None
                        };
                        rendered_shared.push(RenderedShared {
                            owner_id,
                            back_slot: slot_opt,
                            damage,
                            committed_primary: false,
                            back_busy: false,
                        });
                        rendered_shared.len() - 1
                    } else if has_committed {
                        // Back slot is still held by a staggered head: let behind heads catch up to
                        // `last_committed_slot()` and release the old slot so the new frame retries next.
                        rendered_shared.push(RenderedShared {
                            owner_id,
                            back_slot: None,
                            damage: shm::DamageRects::empty(),
                            committed_primary: true,
                            back_busy: true,
                        });
                        rendered_shared.len() - 1
                    } else {
                        if let Some(slot_mut) = self.slots.get_mut(&id) {
                            slot_mut.stale = true;
                        }
                        return;
                    }
                };
                drop(stream_ref);
                let rs = &mut rendered_shared[pos];
                let entry = self.shared_shm.get_mut(&owner_id).expect("exists");
                let sheet = self.display.heads[head_idx].sheet.as_mut().expect("checked");
                let (slot_stale, prev_shared) =
                    self.slots.get(&id).map_or((true, (0, 0)), |s| (s.stale, s.last_shared_frame));
                let slot_behind = prev_shared != (owner_id, entry.frame_serial);
                let contiguous = shared_frame_contiguous(prev_shared, owner_id, entry.frame_serial);
                let force_full = slot_stale || !sheet.shm_shared || !contiguous;
                if let Some(back_slot) = rs.back_slot {
                    let buffer = entry.chain.buffer_for(id, back_slot, &queue);
                    let committed = sheet.commit_shm(
                        &compositor,
                        &queue,
                        &buffer,
                        target_size,
                        viewport_src,
                        &rs.damage,
                        force_full,
                        req_id,
                    );
                    if committed {
                        entry.chain.mark_committed_for(id, back_slot, !rs.committed_primary);
                        rs.committed_primary = true;
                        sheet.shm = None;
                        sheet.shm_shared = true;
                        sheet.resized = false;
                        let serial = entry.frame_serial;
                        if let Some(slot_mut) = self.slots.get_mut(&id) {
                            slot_mut.last_shared_frame = (owner_id, serial);
                        }
                        self.record_monitor_presented(id, head_idx, now);
                    }
                } else if (slot_stale || !sheet.shm_shared || slot_behind)
                    && let Some(prev_slot) = entry.chain.last_committed_slot()
                {
                    let dmg = if force_full || entry.last_damage.is_empty() {
                        shm::DamageRects::full(target_size.0, target_size.1)
                    } else {
                        entry.last_damage.clone()
                    };
                    let buffer = entry.chain.buffer_for(id, prev_slot, &queue);
                    if sheet.commit_shm(
                        &compositor,
                        &queue,
                        &buffer,
                        target_size,
                        viewport_src,
                        &dmg,
                        force_full || entry.last_damage.is_empty(),
                        req_id,
                    ) {
                        entry.chain.mark_committed_for(id, prev_slot, false);
                        sheet.shm = None;
                        sheet.shm_shared = true;
                        sheet.resized = false;
                        let serial = entry.frame_serial;
                        if let Some(slot_mut) = self.slots.get_mut(&id) {
                            slot_mut.last_shared_frame = (owner_id, serial);
                        }
                        self.record_monitor_presented(id, head_idx, now);
                        // If a newer video frame was deferred by `back_busy`, retry it once released.
                        if rs.back_busy
                            && let Some(slot_mut) = self.slots.get_mut(&id)
                        {
                            slot_mut.stale = true;
                        }
                    }
                } else if rs.back_busy {
                    // Caught-up head had a new video frame already consumed by `poll_cpu`: retry on release.
                    if let Some(slot_mut) = self.slots.get_mut(&id) {
                        slot_mut.stale = true;
                        slot_mut.due = now;
                    }
                } else if let Some(slot_mut) = self.slots.get_mut(&id) {
                    slot_mut.stale = false;
                }
                return;
            }
        }

        // Per-monitor CPU video presentation.
        let Some(shm_global) = self.display.shm.clone() else { return };
        let fitted = self.display.heads[head_idx]
            .sheet
            .as_mut()
            .is_some_and(|sheet| sheet.fit_shm(&shm_global, &compositor, &queue, id, target_size));
        if !fitted {
            return;
        }
        let Some(back) = self.display.heads[head_idx]
            .sheet
            .as_ref()
            .and_then(|s| s.shm.as_ref())
            .and_then(shm::ShmChain::acquire_back)
        else {
            if let Some(slot_mut) = self.slots.get_mut(&id) {
                slot_mut.stale = true;
            }
            return;
        };
        let sheet = self.display.heads[head_idx].sheet.as_mut().expect("fitted");
        let force_full = self.slots.get(&id).is_some_and(|s| s.stale) || sheet.buffer_size != target_size;
        let chain = sheet.shm.as_mut().expect("fitted");
        let stride = chain.stride();
        let (prev, dst) = chain.back_and_prev(back);
        let damage = if viewport_src.is_some() {
            shm::copy_and_diff_xrgb(
                cpu_frame.bytes(),
                cpu_frame.stride(),
                prev.filter(|_| !force_full),
                dst,
                target_size.0,
                target_size.1,
                stride,
            )
        } else {
            wepaper_ipc::Cut::new(frame_size, target_size, fit, framing).apply_bgra_to_bgra_strided(
                cpu_frame.bytes(),
                cpu_frame.stride(),
                dst,
                stride,
            );
            if !look.plain_picture() {
                look::apply_cpu_bgra(dst, stride, target_size.0, target_size.1, &look);
            }
            let ghost_blend = self.slots.get_mut(&id).and_then(|slot| {
                let ghost = slot.ghost.as_mut()?;
                if ghost.size() != target_size {
                    slot.ghost = None;
                    return None;
                }
                match ghost.left(now) {
                    Some(left) => Some(left),
                    None => {
                        slot.ghost = None;
                        None
                    }
                }
            });
            if let Some(left) = ghost_blend
                && let Some((ghost_px, _)) =
                    self.slots.get(&id).and_then(|s| s.ghost.as_ref()).and_then(|g| g.picture.as_cpu())
            {
                fade::mix_strided(
                    dst,
                    stride,
                    ghost_px,
                    target_size.0 as usize * 4,
                    target_size.0 as usize * 4,
                    target_size.1 as usize,
                    1.0 - left,
                );
            }
            match prev.filter(|_| !force_full) {
                Some(prev) => shm::diff_xrgb(prev, dst, target_size.0, target_size.1, stride),
                None => shm::DamageRects::full(target_size.0, target_size.1),
            }
        };
        drop(stream_ref);
        let buffer = chain.buffer(back).clone();
        let committed = sheet.commit_shm(
            &compositor,
            &queue,
            &buffer,
            target_size,
            viewport_src,
            &damage,
            force_full,
            req_id,
        );
        if committed {
            if let Some(chain) = sheet.shm.as_mut() {
                chain.mark_committed(back);
            }
            if let Some(slot_mut) = self.slots.get_mut(&id) {
                slot_mut.last_shared_frame = (0, 0);
            }
            self.record_monitor_presented(id, head_idx, now);
        } else if let Some(slot_mut) = self.slots.get_mut(&id) {
            slot_mut.stale = false;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn present_cpu_video_shaded(
        &mut self,
        id: u32,
        head_idx: usize,
        size: (u32, u32),
        _fill: Fill,
        look: look::Look,
        paused: bool,
        force: bool,
        now: Instant,
    ) -> bool {
        let (auto_tex, max_width, limits) = self.output_render_limits();
        if self
            .backend
            .ensure_cpu_gl(&self.settings, &self.plugins.manifests, auto_tex, limits, max_width)
            .is_err()
        {
            return false;
        }
        let compositor = self.display.compositor.clone();
        let queue = self.display.queue.clone();
        let Some(shm_global) = self.display.shm.clone() else { return false };
        let fitted = self.display.heads[head_idx]
            .sheet
            .as_mut()
            .is_some_and(|sheet| sheet.fit_shm(&shm_global, &compositor, &queue, id, size));
        if !fitted {
            return false;
        }
        let Some(back) = self.display.heads[head_idx]
            .sheet
            .as_ref()
            .and_then(|s| s.shm.as_ref())
            .and_then(shm::ShmChain::acquire_back)
        else {
            if let Some(slot_mut) = self.slots.get_mut(&id) {
                slot_mut.stale = true;
            }
            return false;
        };
        let clock = self.slots.get(&id).map_or(0.0, |s| s.clock);
        let input =
            FrameInput { time: clock, pointer: [0.5, 0.5], pointer_down: false, daytime: control::daytime() };
        let drew = {
            let Backend::Cpu { gl: Some(gl), scratch_bgra, .. } = &mut self.backend else { return false };
            if gl.make_current_surfaceless().is_err() {
                return false;
            }
            let Ok(target) = gl.engine.pool().take(size.0, size.1, gpu::TextureFormat::Rgba8) else {
                return false;
            };
            let ok = match self.slots.get_mut(&id).map(|s| &mut s.media) {
                Some(SlotMedia::Video(wallpaper)) => {
                    if let Wallpaper::Video(video) = wallpaper {
                        let _ = video.stream().borrow_mut().ensure_gl_texture(gl.engine.gl());
                    }
                    paint_wallpaper(
                        gl,
                        wallpaper,
                        look,
                        clock,
                        &input,
                        Some(target.framebuffer()),
                        size,
                        force,
                        false,
                    )
                }
                _ => false,
            };
            if ok {
                scratch_bgra.resize(size.0 as usize * size.1 as usize * 4, 0);
                target.read_bgra_into(scratch_bgra);
            }
            gl.engine.pool().give(target);
            ok
        };
        if !drew {
            return false;
        }
        let Backend::Cpu { scratch_bgra, .. } = &self.backend else { return false };
        let sheet = self.display.heads[head_idx].sheet.as_mut().expect("fitted");
        let force_full = self.slots.get(&id).is_some_and(|s| s.stale) || sheet.buffer_size != size;
        let chain = sheet.shm.as_mut().expect("fitted");
        let stride = chain.stride();
        let (prev, dst) = chain.back_and_prev(back);
        let damage = shm::flip_and_diff_bgra(
            scratch_bgra,
            size.0 as usize * 4,
            prev.filter(|_| !force_full),
            dst,
            size.0,
            size.1,
            stride,
        );
        let buffer = chain.buffer(back).clone();
        let req_id = (!paused).then_some(id);
        let committed =
            sheet.commit_shm(&compositor, &queue, &buffer, size, None, &damage, force_full, req_id);
        if committed {
            if let Some(chain) = sheet.shm.as_mut() {
                chain.mark_committed(back);
            }
            if let Some(slot_mut) = self.slots.get_mut(&id) {
                slot_mut.last_shared_frame = (0, 0);
            }
            self.record_monitor_presented(id, head_idx, now);
        } else if let Some(slot_mut) = self.slots.get_mut(&id) {
            slot_mut.stale = false;
        }
        true
    }

    fn record_monitor_presented(&mut self, id: u32, head_idx: usize, now: Instant) {
        self.display.heads[head_idx].pointer_dirty = false;
        if let Some(slot) = self.slots.get_mut(&id) {
            slot.stale = false;
            slot.last_draw = now;
            if now.duration_since(slot.frames.0) >= Duration::from_secs(1) {
                slot.frames = (now, 0, slot.frames.1);
            }
            slot.frames.1 += 1;
            if slot.retiring.is_some() && slot.handed.is_none() {
                slot.handed = Some(Instant::now());
            }
        }
    }

    /// Draws every device that is due a frame and hands the frame to its program.
    /// A device has no display to ask for frames: its own rate is its clock.
    fn draw_devices(&mut self, now: Instant, wake: &mut Option<Instant>) -> bool {
        let mut any_gl_draw = false;
        let has_shaders = self.has_enabled_shader_plugin();
        let has_waker = self.backend.has_waker();

        for index in 0..self.devices.len() {
            let (id, size, fps, fading) = {
                let d = &self.devices[index];
                (d.id, d.spec.size, d.spec.fps, d.fading())
            };
            let has_media = self.slots.get(&id).is_some_and(|s| s.media.is_some());
            if !has_media {
                if self.slots.get(&id).is_some_and(|s| s.renderer.is_some()) {
                    self.devices[index].run(&self.socket);
                }
                continue;
            }
            let (paused, stale, due, scene_id) = {
                let slot = self.slots.get(&id).expect("checked");
                (slot.paused, slot.stale, slot.due, slot.media.scene_id())
            };
            let force = stale || fading;
            if !device::due(paused, force, now, due) {
                if !paused || force {
                    *wake = Some(wake.map_or(due, |at| at.min(due)));
                }
                continue;
            }
            // Static/idle scene sleep on devices as well.
            let mut timer_target = None;
            if let Some(sid) = scene_id {
                let slot = self.slots.get(&id).expect("checked");
                let (needs, t_wake) = self.scene_needs_draw(sid, slot, false, force, now, wake);
                if !needs {
                    if let Some(shared) = self.shared_scenes.get_mut(&sid) {
                        shared.idle_sleeping = true;
                    }
                    continue;
                }
                timer_target = t_wake;
            } else if !force && !self.video_woke && has_waker {
                continue;
            }

            let interval = Duration::from_secs_f64(1.0 / f64::from(fps.max(1)));
            let (fill, look, rate) = {
                let slot = self.slots.get_mut(&id).expect("checked");
                slot.due = (slot.due + interval).max(now);
                if !slot.paused {
                    *wake = Some(wake.map_or(slot.due, |at| at.min(slot.due)));
                    if slot.media.scene_id().is_none() {
                        slot.clock += now.duration_since(slot.last_tick).as_secs_f64().min(0.25)
                            * f64::from(slot.shown.look.rate);
                    }
                }
                slot.last_tick = now;
                (slot.shown.fill.unwrap_or(self.settings.fill), slot.shown.look, slot.shown.look.rate)
            };

            // Pure Zero-VRAM CPU video -> Device path (zero GL!).
            if self.active_renderer == Renderer::Cpu && scene_id.is_none() && !has_shaders {
                let ready = match self.slots.get_mut(&id).map(|s| &mut s.media) {
                    Some(SlotMedia::Video(Wallpaper::Video(video))) => video.poll_cpu(force),
                    _ => false,
                };
                if !ready {
                    continue;
                }
                let stream = match self.slots.get(&id).map(|s| &s.media) {
                    Some(SlotMedia::Video(Wallpaper::Video(video))) => video.stream().clone(),
                    _ => continue,
                };
                let stream_ref = stream.borrow();
                let Some(cpu_frame) = stream_ref.cpu_frame() else { continue };
                self.devices[index].send_bgra(
                    cpu_frame.bytes(),
                    cpu_frame.size(),
                    cpu_frame.stride(),
                    fill,
                    &look,
                    &self.socket,
                );
                drop(stream_ref);
                let slot = self.slots.get_mut(&id).expect("checked");
                slot.stale = false;
                slot.last_draw = now;
                if now.duration_since(slot.frames.0) >= Duration::from_secs(1) {
                    slot.frames = (now, 0, slot.frames.1);
                }
                slot.frames.1 += 1;
                continue;
            }

            // GL device path (GPU mode, or CPU scene / shader plugin).
            let (auto_tex, max_width, limits) = self.output_render_limits();
            if self
                .backend
                .ensure_cpu_gl(&self.settings, &self.plugins.manifests, auto_tex, limits, max_width)
                .is_err()
            {
                continue;
            }
            let input = if let Some(sid) = scene_id {
                let Some(inp) = self.step_scene_once(sid, [0.5, 0.5], false, rate, timer_target, paused, now)
                else {
                    continue;
                };
                if let Some(slot) = self.slots.get_mut(&id) {
                    slot.clock = inp.time;
                }
                inp
            } else {
                FrameInput {
                    time: self.slots.get(&id).map_or(0.0, |s| s.clock),
                    pointer: [0.5, 0.5],
                    pointer_down: false,
                    daytime: control::daytime(),
                }
            };

            let Some(gl) = self.backend.gl_mut() else { continue };
            if gl.make_current_surfaceless().is_err() {
                continue;
            }
            let Some(frame) = self.devices[index].target(gl.engine.gl()) else { continue };
            let to = Some(frame.framebuffer());
            let clock = self.slots.get(&id).map_or(0.0, |s| s.clock);
            let drew = match self.slots.get_mut(&id).map(|s| &mut s.media) {
                Some(SlotMedia::Scene(sid)) => self.shared_scenes.get_mut(sid).is_some_and(|shared| {
                    shared.wallpaper.set_fill(fill);
                    shared.wallpaper.set_frame(look.frame());
                    paint_wallpaper(gl, &mut shared.wallpaper, look, clock, &input, to, size, force, true)
                }),
                Some(SlotMedia::Video(wallpaper)) => {
                    if let Wallpaper::Video(video) = wallpaper {
                        let _ = video.stream().borrow_mut().ensure_gl_texture(gl.engine.gl());
                    }
                    paint_wallpaper(gl, wallpaper, look, clock, &input, to, size, force, false)
                }
                _ => false,
            };
            if !drew {
                continue;
            }
            any_gl_draw = true;
            let slot = self.slots.get_mut(&id).expect("checked");
            slot.stale = false;
            slot.last_draw = now;
            if now.duration_since(slot.frames.0) >= Duration::from_secs(1) {
                slot.frames = (now, 0, slot.frames.1);
            }
            slot.frames.1 += 1;
            self.devices[index].send_target(&self.socket);
        }
        any_gl_draw
    }

    /// Settles the sound again when what the outputs show, or which of them play,
    /// is no longer what it was settled for.
    fn settle_sound(&mut self) {
        let now: Vec<sound::Playing> = self
            .display
            .heads
            .iter()
            .filter_map(|head| {
                let slot = self.slots.get(&head.id)?;
                let showing = slot.media.is_some() || slot.renderer.is_some();
                Some(sound::Playing {
                    id: head.id,
                    wallpaper: slot.shown.wallpaper.clone().filter(|_| showing),
                    paused: slot.paused,
                    loads: slot.loads,
                })
            })
            // After the monitors: a wallpaper that is on a monitor too is heard there.
            .chain(self.devices.iter().filter_map(|device| {
                let slot = self.slots.get(&device.id)?;
                Some(sound::Playing {
                    id: device.id,
                    wallpaper: slot.shown.wallpaper.clone().filter(|_| slot.media.is_some()),
                    paused: slot.paused,
                    loads: slot.loads,
                })
            }))
            .collect();
        if now != self.sounding {
            self.sounding = now;
            self.apply_sound();
        }
    }

    /// Applies the sound settings to everything that plays. A wallpaper on several
    /// outputs is heard on one of them.
    fn apply_sound(&mut self) {
        let (audio, volume) = (!self.settings.mute && self.settings.volume > 0.0, self.settings.volume);
        self.backend.set_video_sound(audio, volume);
        let heard = sound::heard(&self.sounding);
        let mut scene_heard: HashMap<u64, (bool, f32)> = HashMap::new();
        for (&id, slot) in &mut self.slots {
            let on = audio && heard.contains(&id);
            let out_volume = volume * slot.shown.look.volume;
            match &mut slot.media {
                SlotMedia::Scene(sid) => {
                    let entry = scene_heard.entry(*sid).or_insert((false, 0.0));
                    if on || (!entry.0 && heard.contains(&id)) {
                        *entry = (on && out_volume > 0.0, out_volume);
                    }
                }
                SlotMedia::Video(wallpaper) => {
                    if heard.contains(&id) {
                        wallpaper.set_sound(on && out_volume > 0.0, out_volume);
                    }
                }
                SlotMedia::None => {}
            }
            if let Some(renderer) = &mut slot.renderer {
                renderer.send(&wepaper_json::obj! { "cmd" => "volume", "value" => out_volume });
                renderer.send(&wepaper_json::obj! { "cmd" => "mute", "value" => !(on && out_volume > 0.0) });
            }
        }
        for (sid, (on, vol)) in scene_heard {
            if let Some(shared) = self.shared_scenes.get_mut(&sid) {
                shared.wallpaper.set_sound(on, vol);
            }
        }
    }

    /// Gives back what a wallpaper that went held: the engine's idle buffers and dead
    /// cache entries, and the allocator's free memory, to the system. Once now and once
    /// more in a moment: players are shut down on threads of their own, and what they
    /// held is free only when they are gone.
    fn release(&mut self) {
        self.backend.trim();
        // SAFETY: returns free memory to the system; no pointers are invalidated.
        unsafe { libc::malloc_trim(0) };
        self.release_at = Some(Instant::now() + Duration::from_secs(2));
    }

    /// Remembers what the outputs show, for the next run.
    fn save_state(&mut self) {
        for head in &self.display.heads {
            if let (Some(name), Some(slot)) = (&head.name, self.slots.get(&head.id)) {
                self.state.outputs.insert(name.clone(), slot.shown.clone());
            }
        }
        for device in &self.devices {
            if let Some(slot) = self.slots.get(&device.id) {
                self.state.outputs.insert(device.name.clone(), slot.shown.clone());
            }
        }
        self.state.save(&self.state_file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_video_shrink_preserves_monitor_aspect_and_respects_guards() {
        let plain = look::Look::default();
        // 1080p video on 1440p monitor shrinks cleanly to 1920x1080.
        assert_eq!(
            shrink_for_video((2560, 1440), Some((1920, 1080)), Fill::Cover, &plain, true, false),
            (1920, 1080)
        );
        // 1080p video on 3440x1440 ultrawide preserves 21:9 aspect at 1920 wide.
        let (w, h) = shrink_for_video((3440, 1440), Some((1920, 1080)), Fill::Cover, &plain, true, false);
        assert_eq!(w, 1920);
        assert_eq!(h % 2, 0);
        assert!((800..=808).contains(&h), "h={h}");
        // Disabled without wp_viewporter, with ghost, with Contain, or when zoomed in.
        assert_eq!(
            shrink_for_video((2560, 1440), Some((1920, 1080)), Fill::Cover, &plain, false, false),
            (2560, 1440)
        );
        assert_eq!(
            shrink_for_video((2560, 1440), Some((1920, 1080)), Fill::Cover, &plain, true, true),
            (2560, 1440)
        );
        assert_eq!(
            shrink_for_video((2560, 1440), Some((1920, 1080)), Fill::Contain, &plain, true, false),
            (2560, 1440)
        );
        let zoomed = look::Look { zoom: 1.5, ..plain };
        assert_eq!(
            shrink_for_video((2560, 1440), Some((1920, 1080)), Fill::Cover, &zoomed, true, false),
            (2560, 1440)
        );
        // 4K video on 1440p monitor never upscales beyond monitor pixels.
        assert_eq!(
            shrink_for_video((2560, 1440), Some((3840, 2160)), Fill::Cover, &plain, true, false),
            (2560, 1440)
        );
    }

    #[test]
    fn pause_snapshot_size_caps_large_monitors_and_keeps_even_dims() {
        assert_eq!(pause_snapshot_size((2560, 1440)), (1280, 720));
        assert_eq!(pause_snapshot_size((3840, 2160)), (1280, 720));
        assert_eq!(pause_snapshot_size((1280, 720)), (1280, 720));
        assert_eq!(pause_snapshot_size((800, 600)), (800, 600));
    }

    #[test]
    fn look_visual_bits_ignores_rate_and_volume() {
        let a = look::Look { rate: 1.0, volume: 1.0, ..look::Look::default() };
        let b = look::Look { rate: 2.0, volume: 0.25, ..look::Look::default() };
        let c = look::Look { brightness: 0.8, ..a };
        assert_eq!(look_visual_bits(&a), look_visual_bits(&b));
        assert_ne!(look_visual_bits(&a), look_visual_bits(&c));
    }

    #[test]
    fn shared_frame_contiguity_requires_matching_owner_and_adjacent_serial() {
        assert!(shared_frame_contiguous((7, 1), 7, 2));
        // Missed intermediate frame (1 -> 3) must force full damage.
        assert!(!shared_frame_contiguous((7, 1), 7, 3));
        // Pool owner switch must force full damage.
        assert!(!shared_frame_contiguous((6, 1), 7, 2));
        // First ever frame on a head must force full damage.
        assert!(!shared_frame_contiguous((0, 0), 7, 1));
    }

    #[test]
    fn static_scene_long_timer_catches_up_on_first_wake() {
        // 30s script timer on a sleeping static scene snaps to target immediately (no Zeno slowdown).
        assert_eq!(advance_scene_clock(5.0, 30.0, 1.0, true, Some(35.0)), 35.0);
        // 10-minute timer also fires on the first wake.
        assert_eq!(advance_scene_clock(0.0, 600.0, 1.0, true, Some(600.0)), 600.0);
        // Normal continuous frame (or non-timer wake) still clamps dt to 0.25s after a suspend.
        assert_eq!(advance_scene_clock(5.0, 30.0, 1.0, false, Some(35.0)), 5.25);
        assert_eq!(advance_scene_clock(5.0, 30.0, 1.0, true, None), 5.25);
    }
}
