//! `wepaper daemon`: the wallpapers on the desktop.
//!
//! One thread, one loop: it waits on the compositor, the control socket and the
//! video decoders' wake-up at once, and each time round it handles what came in and
//! draws the outputs that are due a frame.

mod backend;
mod control;
mod cpu_draw;
mod device;
mod fade;
mod gpu_draw;
mod load;
mod look;
mod pause;
mod plugins;
mod scene_pool;
mod server;
pub mod settings;
mod shm;
mod sound;
mod watch;
mod wayland;

use std::collections::{BTreeMap, HashMap};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use wayland_client::{Connection, EventQueue};
use wepaper_engine::scene::FrameInput;
use wepaper_engine::video::VideoHub;
use wepaper_engine::{Fill, Options, Viewport, Wallpaper, gpu};

use crate::cli::{Failure, value};
use backend::{Backend, GlPipeline, paint_wallpaper};
use scene_pool::{SharedScene, SharedShmEntry};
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

/// Delay after the last GL render round before trimming idle `TargetPool` buffers on sleeping static scenes.
const POOL_IDLE_TRIM: Duration = Duration::from_secs(2);

/// Set by SIGINT and SIGTERM.
static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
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

/// What plays on one output.
struct Slot {
    media: SlotMedia,
    /// The title of what is shown, for a wallpaper a plugin draws.
    title: String,
    shown: Shown,
    paused: bool,
    /// Whether the paused output is fully occluded (fullscreen/DPMS) and eligible for 1x1 blanking.
    covered: bool,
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
    /// Renew this monitor's EGL swapchain once after exiting a scene or finishing a crossfade
    /// so overgrown 3-4-buffer swapchains shrink cleanly back to 2 buffers without flicker.
    renew_swapchain: bool,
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
    /// Cached unsupported `(fourcc, modifier)` rejected by the compositor for direct DMA-BUF
    /// presentation; suppresses per-frame re-probing until wallpaper or hardware-decode changes.
    rejected_dmabuf_format: Option<(u32, u64)>,
}

impl Slot {
    fn new(now: Instant) -> Self {
        Self {
            media: SlotMedia::None,
            shown: Shown::default(),
            paused: false,
            covered: false,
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
            renew_swapchain: false,
            retiring: None,
            handed: None,
            arriving: None,
            linger: false,
            frames: (now, 0, 0),
            last_shared_frame: (0, 0),
            rejected_dmabuf_format: None,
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
    /// When the GL engine last drew a frame (drives idle `TargetPool` trimming on static scenes).
    last_gl_draw: Option<Instant>,
    /// When what a wallpaper that went left behind is given back once more.
    release_at: Option<Instant>,
    /// Deferred global `backend.trim_paused()` waiting for another monitor's pre-Tier-3 video
    /// to finish entering Tier 3 or resume before trimming paused embedded scene videos.
    deferred_pause_trim: bool,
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
        libc::mallopt(libc::M_TRIM_THRESHOLD, 128 * 1024);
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
            Backend::Gpu { gl: Box::new(pipeline) }
        }
        Renderer::Cpu => {
            if display.shm.is_none() {
                return Err("the compositor has no wl_shm, which --renderer cpu requires".to_owned());
            }
            let mut sw_videos = VideoHub::new_sw();
            sw_videos.cache = Some(cache_dir.join("video"));
            sw_videos.set_threads(settings.effective_video_threads(Renderer::Cpu));
            sw_videos.set_target_fps(f64::from(settings.fps));
            log::info!("drawing with cpu (wl_shm, lazy software GL)");
            Backend::Cpu {
                sw_videos,
                assets,
                cache_dir,
                gl: None,
                scratch_bgra: Vec::new(),
                gl_idle_since: None,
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
        last_gl_draw: None,
        release_at: None,
        deferred_pause_trim: false,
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
    let shutdown_heads: Vec<u32> = daemon.display.heads.iter().map(|h| h.id).collect();
    for id in shutdown_heads {
        daemon.release_slot_dmabuf(id);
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
            // Drain release events for direct `zwp_linux_dmabuf_v1` video buffers.
            self.drain_dmabuf_releases();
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

    fn has_enabled_shader_plugin(&self) -> bool {
        match self.backend.gl() {
            Some(gl) => gl.has_enabled_shader(),
            None => self.plugins.manifests.iter().any(|m| m.kind == plugins::Kind::Shader && m.enabled),
        }
    }

    fn shaders_use_time(&self) -> bool {
        self.backend.gl().is_some_and(GlPipeline::shaders_use_time)
    }

    fn drop_slot_dmabuf_only(&mut self, id: u32) {
        let pinned = self
            .display
            .heads
            .iter_mut()
            .find(|head| head.id == id)
            .and_then(|head| head.sheet.as_mut())
            .map(Sheet::drop_dmabuf_buffers)
            .unwrap_or_default();
        if let Some(SlotMedia::Video(wp)) = self.slots.get_mut(&id).map(|s| &mut s.media) {
            for token in pinned {
                wp.release_direct_token(token);
            }
        }
    }

    /// Drains Wayland `wl_buffer.release` notifications for direct DMA-BUF surfaces and
    /// forwards each released lease token to its owning video stream.
    pub(super) fn drain_dmabuf_releases(&mut self) {
        let released = self.display.drain_released_dmabuf();
        for (head_id, token) in released {
            if let Some(SlotMedia::Video(wp)) = self.slots.get_mut(&head_id).map(|s| &mut s.media) {
                wp.release_direct_token(token);
            }
        }
        // If the compositor asynchronously rejected direct dmabuf import, release pinned
        // buffers immediately (their `wl_buffer.release` will never arrive) and recover via EGL.
        if !self.display.has_dmabuf() {
            let failed_heads: Vec<u32> = self
                .display
                .heads
                .iter()
                .filter(|head| head.sheet.as_ref().is_some_and(Sheet::has_dmabuf_active))
                .map(|head| head.id)
                .collect();
            for id in failed_heads {
                self.drop_slot_dmabuf_only(id);
                if let Some(slot) = self.slots.get_mut(&id) {
                    slot.stale = true;
                    if let SlotMedia::Video(wp) = &mut slot.media {
                        wp.flush_direct_to_gl();
                    }
                }
            }
        }
    }

    /// Forwards destroyed Vulkan Video `OutputRing` buffer IDs from every live video slot
    /// to `Display::evict_dmabuf_buffer` so cached direct `wl_buffer`s never pin zombie BOs.
    pub(super) fn drain_evicted_dmabuf_ids(&mut self) {
        let mut evicted = Vec::new();
        for slot in self.slots.values_mut() {
            if let SlotMedia::Video(wp) = &mut slot.media {
                evicted.extend(wp.take_evicted_dmabuf_ids());
            }
        }
        for buffer_id in evicted {
            self.display.evict_dmabuf_buffer(buffer_id);
        }
    }

    /// Destroys all cached direct `zwp_linux_dmabuf_v1` buffers on output `id` and returns
    /// every still-pinned lease token to its video stream before media detach or VRAM trim.
    pub(super) fn release_slot_dmabuf(&mut self, id: u32) {
        self.drain_dmabuf_releases();
        self.drop_slot_dmabuf_only(id);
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
            self.release_slot_dmabuf(id);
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
                self.release_slot_dmabuf(id);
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
            self.drain_evicted_dmabuf_ids();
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
            let mut retired_ghosts: Vec<fade::Ghost> = Vec::new();
            for slot in self.slots.values_mut() {
                if slot.ghost.as_ref().is_some_and(|g| g.expired(now))
                    && let Some(ghost) = slot.ghost.take()
                {
                    slot.renew_swapchain = true;
                    retired_ghosts.push(ghost);
                }
                if let SlotMedia::Video(w) = &slot.media
                    && let Some(why) = w.failure()
                {
                    if let Some(ghost) = slot.ghost.take() {
                        retired_ghosts.push(ghost);
                    }
                    if slot.error.is_none() {
                        slot.error = Some(why.to_owned());
                        log::error!("{why}");
                    }
                }
            }
            let trim_ghost_pool = self.shared_scenes.is_empty();
            for ghost in retired_ghosts {
                Self::retire_ghost_surfaceless(&mut self.backend, Some(ghost), trim_ghost_pool);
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

        // Call `engine.end_frame()` once per render round rather than per output, and trim
        // idle pooled targets on sleeping static scenes after `POOL_IDLE_TRIM`.
        if any_gl_draw {
            self.last_gl_draw = Some(now);
            if let Some(gl) = self.backend.gl_mut() {
                gl.engine.end_frame();
                if gl.engine.pool().idle() > 0 {
                    let deadline = now + POOL_IDLE_TRIM;
                    wake = Some(wake.map_or(deadline, |at| at.min(deadline)));
                }
            }
        } else if let Some(gl) = self.backend.gl_mut()
            && gl.engine.pool().idle() > 0
        {
            let deadline = self.last_gl_draw.map_or(now, |at| at + POOL_IDLE_TRIM);
            if now >= deadline {
                if gl.make_current_surfaceless().is_ok() {
                    gl.engine.pool().trim();
                }
            } else {
                wake = Some(wake.map_or(deadline, |at| at.min(deadline)));
            }
        }
        // In CPU mode, reclaim the lazy Mesa `llvmpipe` context + worker threads once no scene,
        // active shader plugin, or engine-owned video needs OpenGL.
        let gl_needed = !self.shared_scenes.is_empty()
            || (self.has_enabled_shader_plugin() && self.slots.values().any(|s| s.media.is_some()))
            || self.backend.gl().is_some_and(|gl| gl.engine.share().videos.playing() > 0);
        self.backend.maybe_drop_cpu_gl(now, gl_needed, &mut self.devices, &mut wake);
        wake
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
                let video_pending = self.slots.get(&id).is_some_and(|slot| {
                    matches!(
                        &slot.media,
                        SlotMedia::Video(Wallpaper::Video(video))
                            if video.has_fresh_frame() || video.seen() != video.stream().borrow().serial()
                    )
                });
                if !video_pending {
                    continue;
                }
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
                    if let Wallpaper::Video(video) = wallpaper
                        && video.stream().borrow().is_software()
                    {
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
        if !audio {
            // Globally silent: turn audio decoding off across all live streams and hub defaults.
            self.backend.set_video_sound(false, 0.0);
        } else {
            // Update hub defaults for future opens without transiently enabling audio on a
            // heard video whose per-output `look/volume` is 0.
            match &mut self.backend {
                Backend::Gpu { gl, .. } => {
                    gl.engine.videos().options.audio = true;
                    gl.engine.videos().options.volume = volume;
                }
                Backend::Cpu { sw_videos, gl, .. } => {
                    sw_videos.options.audio = true;
                    sw_videos.options.volume = volume;
                    if let Some(gl) = gl {
                        gl.engine.videos().options.audio = true;
                        gl.engine.videos().options.volume = volume;
                    }
                }
            }
        }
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
    fn look_visual_bits_ignores_rate_and_volume() {
        let a = look::Look { rate: 1.0, volume: 1.0, ..look::Look::default() };
        let b = look::Look { rate: 2.0, volume: 0.25, ..look::Look::default() };
        let c = look::Look { brightness: 0.8, ..a };
        assert_eq!(look_visual_bits(&a), look_visual_bits(&b));
        assert_ne!(look_visual_bits(&a), look_visual_bits(&c));
    }
}
