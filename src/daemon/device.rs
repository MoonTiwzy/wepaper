//! Devices: outputs that are not screens.
//!
//! A device is a size, a rate and a program. The wallpaper it shows is drawn at that
//! size into a buffer of its own, with the output's fill and look like on any monitor,
//! and each finished frame goes to the program's standard input as raw RGB: three
//! bytes a pixel, rows from the top, nothing between frames. What the program does
//! with them is its business: a panel on a cooler, a keyboard's screen, a stream.
//!
//! The daemon's loop never waits for the program. Frames go through a thread that
//! holds the one frame not yet written; a program slower than the device's rate
//! simply gets fewer frames, always the newest.
//!
//! The program runs for as long as the device shows something. A wallpaper that
//! gives way to another does not end it, whatever draws the two: the engine's
//! frames and a renderer plugin's go to the same program, and between two
//! wallpapers the device keeps the last frame of the first, then fades into the
//! second. What the program does when its input ends (a panel going back to its
//! own picture) therefore happens when the wallpaper is taken off, not at every
//! change.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use wepaper_engine::gpu;
use wepaper_json::{Map, Value, obj};

use super::fade;
use super::settings::{typed_flag, typed_number};

/// Devices are numbered from here: far from the numbers a compositor gives its outputs.
pub const FIRST_ID: u32 = 0x4000_0000;

const DEFAULT_FPS: u32 = 30;
const MAX_SIDE: f64 = 8192.0;

/// Whether a device draws a frame `now`: when its rate says it is `due`, and when
/// paused only to show a change (`stale`). A change does not jump the rate: an
/// editor turning a wheel would otherwise get a frame drawn and sent for every
/// step, far above the device's rate.
pub fn due(paused: bool, stale: bool, now: Instant, due: Instant) -> bool {
    (!paused || stale) && now + Duration::from_millis(1) >= due
}

/// What a device is, as the config file and `devices/<name>` have it.
#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    /// Its picture's size in pixels.
    pub size: (u32, u32),
    /// Frames a second it is sent at most.
    pub fps: u32,
    /// The program that takes the frames, run through `sh -c`.
    pub exec: String,
    /// Off, the device is kept but is no output.
    pub enabled: bool,
}

/// The fields of a device, in the order they are listed.
pub const FIELDS: [&str; 4] = ["size", "fps", "exec", "enabled"];

fn size_of(value: &Value) -> Result<(u32, u32), String> {
    let wrong = || format!("size takes [width, height] or \"WIDTHxHEIGHT\", each from 1 to {MAX_SIDE}");
    let sides: Vec<f64> = match value {
        Value::String(text) => text
            .split(['x', 'X', ' ', ','])
            .filter(|part| !part.is_empty())
            .map(|part| part.parse().unwrap_or(0.0))
            .collect(),
        Value::Array(items) => items.iter().map(|item| typed_number(item).unwrap_or(0.0)).collect(),
        _ => return Err(wrong()),
    };
    match sides.as_slice() {
        [width, height] if (1.0..=MAX_SIDE).contains(width) && (1.0..=MAX_SIDE).contains(height) => {
            Ok((*width as u32, *height as u32))
        }
        _ => Err(wrong()),
    }
}

impl Spec {
    /// A device from its description: `size` and `exec` must be there.
    pub fn from_value(value: &Value) -> Result<Self, String> {
        if value.as_object().is_none() {
            return Err("a device is an object: {\"size\": [480, 480], \"exec\": \"program\"}".to_owned());
        }
        let mut spec = Self { size: (0, 0), fps: DEFAULT_FPS, exec: String::new(), enabled: true };
        for (key, field) in value.members() {
            spec.set(key, field)?;
        }
        if spec.size == (0, 0) {
            return Err("a device needs a size".to_owned());
        }
        if spec.exec.trim().is_empty() {
            return Err("a device needs an exec: the program its frames go to".to_owned());
        }
        Ok(spec)
    }

    pub fn to_value(&self) -> Value {
        obj! {
            "size" => vec![Value::from(self.size.0), Value::from(self.size.1)],
            "fps" => self.fps,
            "exec" => &self.exec,
            "enabled" => self.enabled,
        }
    }

    /// Changes one field. The error says what the field takes.
    pub fn set(&mut self, key: &str, value: &Value) -> Result<(), String> {
        match key {
            "size" => self.size = size_of(value)?,
            "fps" => {
                self.fps = typed_number(value)
                    .filter(|n| (1.0..=240.0).contains(n))
                    .ok_or("fps takes a number from 1 to 240")? as u32
            }
            "exec" => {
                self.exec = value
                    .as_str()
                    .filter(|text| !text.trim().is_empty())
                    .ok_or("exec takes a command line")?
                    .to_owned()
            }
            "enabled" => self.enabled = typed_flag(value).ok_or("enabled takes true or false")?,
            _ => return Err(format!("a device has no \"{key}\" (it has: {})", FIELDS.join(", "))),
        }
        Ok(())
    }
}

/// Whether `name` can be a device's: it is an output's name, a part of paths and of
/// a state file.
pub fn name_ok(name: &str) -> Result<(), String> {
    let fine = !name.is_empty()
        && name.len() <= 64
        && name != "*"
        && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' '));
    if fine {
        Ok(())
    } else {
        Err(format!("\"{name}\" cannot be a device's name: letters, digits, - _ . and spaces, up to 64"))
    }
}

/// The devices there are: those of the config file, changed and added to by what
/// was set over the socket (`null` there takes a config file's device away).
pub fn specs(config: &Value, overrides: &Map) -> BTreeMap<String, Spec> {
    let mut found = BTreeMap::new();
    let mut read = |name: &str, value: &Value, from: &str| match value {
        Value::Null => {
            found.remove(name);
        }
        _ => match name_ok(name).and_then(|()| Spec::from_value(value)) {
            Ok(spec) => {
                found.insert(name.to_owned(), spec);
            }
            Err(why) => log::warn!("{from}: device {name}: {why}"),
        },
    };
    for (name, value) in config.members() {
        read(name, value, "the config file");
    }
    for (name, value) in overrides.iter() {
        read(name, value, "saved devices");
    }
    found
}

/// A change of wallpaper under way: the frames that come are mixed with what the
/// device showed before it.
struct Fade {
    /// What the device showed when its wallpaper changed.
    from: Vec<u8>,
    lasts: Duration,
    /// When the new wallpaper's first frame came. The fade runs from there, however
    /// long the wallpaper took to draw it.
    began: Option<Instant>,
}

/// What waits for a device's program: the one frame not yet written, and what the
/// frames to come are faded from.
#[derive(Default)]
struct Parcel {
    frame: Option<Vec<u8>>,
    /// The frame the program was given last: what the device shows.
    shown: Option<Vec<u8>>,
    /// One recycled frame buffer so steady-state frames avoid per-frame mmap/munmap.
    spare: Option<Vec<u8>>,
    fade: Option<Fade>,
    /// Frames the program was given since it was started.
    sent: u64,
}

impl Parcel {
    fn recycle(&mut self, buf: Vec<u8>) {
        if self.spare.as_ref().is_none_or(|existing| existing.capacity() < buf.capacity()) {
            self.spare = Some(buf);
        }
    }

    /// Takes the newest frame; one still waiting is recycled for reuse. While the
    /// wallpaper changes, the frame is mixed with what the device showed before.
    /// Returns whether a fade is still active.
    fn take(&mut self, mut frame: Vec<u8>, now: Instant) -> bool {
        if let Some(fade) = &mut self.fade {
            let began = *fade.began.get_or_insert(now);
            let amount = fade::eased(now.duration_since(began), fade.lasts);
            if amount >= 1.0 - 1.0 / 512.0 || fade.from.len() != frame.len() {
                self.fade = None;
            } else {
                fade::mix(&mut frame, &fade.from, amount);
            }
        }
        if let Some(dropped) = self.frame.replace(frame) {
            self.recycle(dropped);
        }
        self.fade.is_some()
    }
}

/// A device's post box. It is the device's, not a program's: whoever draws for the
/// device puts frames in (the daemon's loop, or the thread that takes a plugin's),
/// and the program that runs takes them out. So what draws can change, and the
/// program need not: it sees one stream of frames from the first wallpaper to the
/// last. A frame put in while no program runs waits for the next one.
#[derive(Default)]
struct Post {
    parcel: Mutex<Parcel>,
    wake: Condvar,
    /// Lock-free mirror of `parcel.fade.is_some()` for the daemon draw loop.
    fading: AtomicBool,
}

impl Post {
    fn open(&self) -> std::sync::MutexGuard<'_, Parcel> {
        self.parcel.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn put(&self, frame: Vec<u8>) {
        let still_fading = self.open().take(frame, Instant::now());
        self.fading.store(still_fading, Ordering::Relaxed);
        self.wake.notify_all();
    }

    /// Returns a recycled buffer sized to `size` bytes, or allocates a new one.
    fn take_spare(&self, size: usize) -> Vec<u8> {
        let recycled = self.open().spare.take();
        match recycled {
            Some(mut buf) if buf.capacity() >= size && buf.capacity() <= size.saturating_mul(2) => {
                buf.resize(size, 0);
                buf
            }
            _ => vec![0u8; size],
        }
    }
}

/// The running program and the thread that feeds it.
struct Sink {
    child: Option<Child>,
    post: Arc<Post>,
    /// Its thread is to stop: set with the post open, so that the thread sees it.
    closed: Arc<AtomicBool>,
    /// The program stopped taking frames.
    broken: Arc<AtomicBool>,
    started: Instant,
}

/// Starts a device's program, its input a pipe.
fn spawn(name: &str, spec: &Spec, socket: &Path) -> Result<Child, String> {
    Command::new("sh")
        .arg("-c")
        .arg(&spec.exec)
        .env("WEPAPER_DEVICE", name)
        .env("WEPAPER_WIDTH", spec.size.0.to_string())
        .env("WEPAPER_HEIGHT", spec.size.1.to_string())
        .env("WEPAPER_FPS", spec.fps.to_string())
        .env("WEPAPER_SOCKET", socket)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .map_err(|e| format!("{}: {e}", spec.exec))
}

/// Sees a program off whose input was closed: it has three seconds to end, on a
/// thread of its own so that nothing here waits for it.
fn reap(mut child: Child) {
    let _ = std::thread::Builder::new().name("device reaper".to_owned()).spawn(move || {
        let limit = Instant::now() + Duration::from_secs(3);
        while Instant::now() < limit {
            if !matches!(child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
    });
}

impl Sink {
    fn start(name: &str, spec: &Spec, socket: &Path, post: &Arc<Post>) -> Result<Self, String> {
        let mut child = spawn(name, spec, socket)?;
        let mut input = child.stdin.take().ok_or("the program has no standard input")?;
        let frame_bytes = spec.size.0 as usize * spec.size.1 as usize * 3;
        // Larger pipe buffer: fewer write/read context switches per frame.
        // SAFETY: sets the size of a pipe descriptor owned by `input`; refusal changes nothing.
        unsafe {
            libc::fcntl(input.as_raw_fd(), libc::F_SETPIPE_SZ, frame_bytes.min(1 << 20) as libc::c_int)
        };
        let closed = Arc::new(AtomicBool::new(false));
        let broken = Arc::new(AtomicBool::new(false));
        let (theirs, stop, flag) = (post.clone(), closed.clone(), broken.clone());
        post.open().sent = 0;
        std::thread::Builder::new()
            .name(format!("device {name}"))
            .spawn(move || {
                loop {
                    let frame = {
                        let mut parcel = theirs.open();
                        loop {
                            if stop.load(Ordering::Relaxed) {
                                return;
                            }
                            if let Some(frame) = parcel.frame.take() {
                                break frame;
                            }
                            parcel = theirs.wake.wait(parcel).unwrap_or_else(|e| e.into_inner());
                        }
                    };
                    let written = input.write_all(&frame).and_then(|()| input.flush());
                    let mut parcel = theirs.open();
                    if written.is_err() {
                        // The program is gone. The frame it did not take is the
                        // next program's first, unless a newer one came meanwhile.
                        if parcel.frame.is_none() {
                            parcel.frame = Some(frame);
                        } else {
                            parcel.recycle(frame);
                        }
                        flag.store(true, Ordering::Relaxed);
                        return;
                    }
                    parcel.sent += 1;
                    if let Some(previous) = parcel.shown.replace(frame) {
                        parcel.recycle(previous);
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { child: Some(child), post: post.clone(), closed, broken, started: Instant::now() })
    }

    fn alive(&mut self) -> bool {
        !self.broken.load(Ordering::Relaxed)
            && self.child.as_mut().is_some_and(|child| matches!(child.try_wait(), Ok(None)))
    }

    /// Closes the program's input, so that one that reads to the end ends, and
    /// hands the program over to be seen off.
    fn close(&mut self) -> Option<Child> {
        {
            let _parcel = self.post.open();
            self.closed.store(true, Ordering::Relaxed);
        }
        self.post.wake.notify_all();
        self.child.take()
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        if let Some(child) = self.close() {
            reap(child);
        }
    }
}

/// A pipe: what is written to the second end is read from the first. Neither end
/// is passed on to a program started later.
fn pipe() -> Result<(OwnedFd, OwnedFd), String> {
    let mut ends = [0 as libc::c_int; 2];
    // SAFETY: `ends` is an array of two descriptors, which is what the call fills.
    if unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) } < 0 {
        return Err(format!("no pipe for a plugin's frames: {}", std::io::Error::last_os_error()));
    }
    // SAFETY: the call succeeded, so both are open descriptors nobody else owns.
    Ok(unsafe { (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) })
}

/// Takes a plugin's frames from `pipe`, whole ones of `size` bytes, and puts them
/// in the device's post box, until the plugin is gone. What the plugin left of a
/// frame when it went is no frame, and is not passed on: the program reads frames
/// with nothing between them, and a part of one would shift every frame after it.
/// Once `stopped` (set with the post open), what still comes is read and dropped,
/// so that a plugin on its way out is not stopped mid-write.
fn relay(pipe: OwnedFd, size: usize, post: &Post, stopped: &AtomicBool) {
    let mut pipe = std::fs::File::from(pipe);
    loop {
        if stopped.load(Ordering::Relaxed) {
            let mut drain = [0u8; 64 * 1024];
            while matches!(pipe.read(&mut drain), Ok(1..)) {}
            return;
        }
        let mut frame = post.take_spare(size);
        if pipe.read_exact(&mut frame).is_err() {
            return;
        }
        let mut parcel = post.open();
        if stopped.load(Ordering::Relaxed) {
            parcel.recycle(frame);
            drop(parcel);
            let mut drain = [0u8; 64 * 1024];
            while matches!(pipe.read(&mut drain), Ok(1..)) {}
            return;
        }
        let still_fading = parcel.take(frame, Instant::now());
        post.fading.store(still_fading, Ordering::Relaxed);
        drop(parcel);
        post.wake.notify_all();
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // The device is gone: its programs are seen off without anybody waiting.
        self.stop();
        for (child, _) in self.leaving.drain(..) {
            reap(child);
        }
    }
}

/// A device that is an output right now.
pub struct Device {
    pub id: u32,
    pub name: String,
    pub spec: Spec,
    /// What its frames are read back from.
    pub frame: Option<gpu::Target>,
    /// Reused RGBA scratch buffer for GL readback.
    rgba_scratch: Vec<u8>,
    /// Where its frames wait for its program, whoever draws them.
    post: Arc<Post>,
    sink: Option<Sink>,
    /// A renderer plugin draws for the device: this stops the thread that takes
    /// the plugin's frames.
    relay: Option<Arc<AtomicBool>>,
    /// Programs that were told to end (their input closed) and may not have yet,
    /// each with when it is ended by force. The next one waits for them: two at
    /// once would both talk to the device.
    leaving: Vec<(Child, Instant)>,
    /// Why its program does not run, when it should.
    pub error: Option<String>,
    retry_at: Instant,
    backoff: Duration,
}

impl Device {
    pub fn new(id: u32, name: String, spec: Spec) -> Self {
        Self {
            id,
            name,
            spec,
            frame: None,
            rgba_scratch: Vec::new(),
            post: Arc::new(Post::default()),
            sink: None,
            relay: None,
            leaving: Vec::new(),
            error: None,
            retry_at: Instant::now(),
            backoff: Duration::from_secs(1),
        }
    }

    /// Size of one raw RGB frame in bytes.
    pub fn frame_bytes(&self) -> usize {
        self.spec.size.0 as usize * self.spec.size.1 as usize * 3
    }

    /// Whether a wallpaper crossfade is still in progress on this device.
    pub fn fading(&self) -> bool {
        self.post.fading.load(Ordering::Relaxed)
    }

    /// Drops only the offscreen GL render target and readback scratch buffer while
    /// preserving any active program, shown frame, fade, and recycled CPU buffers
    /// (used when tearing down an idle software GL context).
    /// Call with the GL context current if `self.frame` may be `Some`.
    pub fn release_gl_target(&mut self) {
        self.frame = None;
        self.rgba_scratch = Vec::new();
    }

    /// Drops transient GPU/CPU render buffers and any active fade while keeping the
    /// program running with its last shown frame (e.g. on pause or switch to plugin).
    /// Call with the GL context current if `self.frame` may be `Some`.
    pub fn release_buffers(&mut self) {
        self.release_gl_target();
        let mut parcel = self.post.open();
        parcel.fade = None;
        parcel.spare = None;
        self.post.fading.store(false, Ordering::Relaxed);
    }

    /// The buffer its frames are drawn into, at its size.
    pub fn target(&mut self, gl: &gpu::Gl) -> Option<&gpu::Target> {
        let size = self.spec.size;
        if self.frame.as_ref().is_none_or(|t| (t.width(), t.height()) != size) {
            self.frame = gpu::Target::new(gl, size.0, size.1, gpu::TextureFormat::Rgba8)
                .inspect_err(|e| log::warn!("{}: {e}", self.name))
                .ok();
        }
        self.frame.as_ref()
    }

    /// Gives the program a frame the engine drew, starting it when it does not run.
    pub fn send(&mut self, rgb: Vec<u8>, socket: &Path) {
        self.run(socket);
        self.post.put(rgb);
    }

    /// Reads the device's offscreen GL target into a recycled RGB buffer (fusing Y-flip
    /// and RGBA->RGB strip) and queues it for the program.
    pub fn send_target(&mut self, socket: &Path) {
        let Some(target) = self.frame.as_ref() else { return };
        let mut rgb = self.post.take_spare(self.frame_bytes());
        target.read_rgb_into(&mut self.rgba_scratch, &mut rgb);
        self.send(rgb, socket);
    }

    /// Cuts a strided CPU `BGRA`/`BGRX` frame directly into a recycled RGB buffer,
    /// applies `look` on the CPU when needed, and queues it for the program (zero VRAM).
    pub fn send_bgra(
        &mut self,
        bgra: &[u8],
        src_size: (u32, u32),
        src_stride: usize,
        fill: wepaper_engine::Fill,
        look: &super::look::Look,
        socket: &Path,
    ) {
        let fit = match fill {
            wepaper_engine::Fill::Cover => wepaper_ipc::Fit::Cover,
            wepaper_engine::Fill::Contain => wepaper_ipc::Fit::Contain,
            wepaper_engine::Fill::Stretch => wepaper_ipc::Fit::Stretch,
        };
        let frame = look.frame();
        let framing =
            wepaper_ipc::Framing { zoom: frame.zoom, shift_x: frame.shift[0], shift_y: frame.shift[1] };
        let mut rgb = self.post.take_spare(self.frame_bytes());
        wepaper_ipc::Cut::new(src_size, self.spec.size, fit, framing)
            .apply_bgra_to_rgb_strided(bgra, src_stride, &mut rgb);
        if !look.plain_picture() {
            super::look::apply_cpu_rgb(&mut rgb, self.spec.size.0, look);
        }
        self.send(rgb, socket);
    }

    /// Starts the program when it does not run and is not being given a rest
    /// after dying. It runs for as long as the device shows something: a new
    /// wallpaper, whatever draws it, goes to the same program.
    pub fn run(&mut self, socket: &Path) {
        // Not while the program before it is still going, or resting after dying.
        if self.sink.is_some() || !self.left() || Instant::now() < self.retry_at {
            return;
        }
        match Sink::start(&self.name, &self.spec, socket, &self.post) {
            Ok(sink) => {
                log::info!("{}: frames go to `{}`", self.name, self.spec.exec);
                self.sink = Some(sink);
                self.error = None;
            }
            Err(why) => self.failed(why),
        }
    }

    fn failed(&mut self, why: String) {
        log::error!("{}: {why}; trying again in {} s", self.name, self.backoff.as_secs());
        self.error = Some(why);
        self.retry_at = Instant::now() + self.backoff;
        self.backoff = (self.backoff * 2).min(Duration::from_secs(60));
    }

    /// A renderer plugin is to draw for the device. Returns where the plugin
    /// writes its frames: they come to the daemon, which passes whole frames on to
    /// the device's program. The program is the one that ran before, or is started
    /// by [`Device::run`]; a plugin that goes takes nothing of it along.
    pub fn feed(&mut self) -> Result<OwnedFd, String> {
        self.unfeed();
        let (from, to) = pipe()?;
        let size = self.spec.size.0 as usize * self.spec.size.1 as usize * 3;
        // A frame at a time through the pipe where the system lets it be that
        // large: fewer turns between the plugin and the thread here.
        // SAFETY: sets the size of a pipe this process owns; a refusal changes nothing.
        unsafe { libc::fcntl(to.as_raw_fd(), libc::F_SETPIPE_SZ, size.min(1 << 20) as libc::c_int) };
        let stopped = Arc::new(AtomicBool::new(false));
        let (post, flag) = (self.post.clone(), stopped.clone());
        std::thread::Builder::new()
            .name(format!("device {} plugin", self.name))
            .spawn(move || relay(from, size, &post, &flag))
            .map_err(|e| e.to_string())?;
        self.relay = Some(stopped);
        Ok(to)
    }

    /// The plugin that drew for the device does no more: nothing of what it still
    /// writes reaches the program.
    pub fn unfeed(&mut self) {
        if let Some(stopped) = self.relay.take() {
            let _parcel = self.post.open();
            stopped.store(true, Ordering::Relaxed);
        }
    }

    /// The device's wallpaper changed. The frames of the new one are mixed with
    /// what the device shows now, less of it with every frame, for `lasts` from
    /// the new wallpaper's first frame. Until that frame the device keeps what it
    /// shows; with nothing shown, or no time to take (a device that stands still
    /// gets one frame of its new wallpaper, and that is to be all of it), the new
    /// one simply starts.
    pub fn turn(&mut self, lasts: Duration) {
        let mut parcel = self.post.open();
        let from = parcel.frame.clone().or_else(|| parcel.shown.clone());
        parcel.fade = from.filter(|_| !lasts.is_zero()).map(|from| Fade { from, lasts, began: None });
        self.post.fading.store(parcel.fade.is_some(), Ordering::Relaxed);
    }

    /// A program whose input was closed: it has three seconds to end.
    fn retire(&mut self, child: Child) {
        self.leaving.push((child, Instant::now() + Duration::from_secs(3)));
    }

    /// Whether every program told to end has ended. One past its time is ended here.
    fn left(&mut self) -> bool {
        self.leaving.retain_mut(|(child, limit)| match child.try_wait() {
            Ok(None) if Instant::now() < *limit => true,
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                false
            }
            _ => false,
        });
        self.leaving.is_empty()
    }

    /// Stops the program: nothing is shown on the device, or the device changed.
    /// What it showed is forgotten with it.
    pub fn stop(&mut self) {
        self.unfeed();
        self.frame = None;
        self.rgba_scratch = Vec::new();
        if let Some(mut sink) = self.sink.take() {
            log::info!("{}: its program is stopped", self.name);
            if let Some(child) = sink.close() {
                self.retire(child);
            }
        }
        *self.post.open() = Parcel::default();
        self.post.fading.store(false, Ordering::Relaxed);
        self.error = None;
        self.backoff = Duration::from_secs(1);
        self.retry_at = Instant::now();
    }

    pub fn running(&self) -> bool {
        self.sink.is_some()
    }

    /// Frames the program was given since it was started.
    pub fn sent(&self) -> u64 {
        self.post.open().sent
    }

    /// Notices a program that went on its own: it is started again with the next
    /// frame, at once after a long run and after a growing pause when it keeps dying.
    pub fn upkeep(&mut self) {
        self.left();
        let Some(sink) = &mut self.sink else { return };
        if sink.alive() {
            return;
        }
        let lived = sink.started.elapsed();
        self.sink = None;
        if lived > Duration::from_secs(60) {
            self.backoff = Duration::from_secs(1);
        }
        self.failed(format!("`{}` stopped taking frames after {} s", self.spec.exec, lived.as_secs()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_draws_at_its_own_rate_whatever_changed() {
        let now = Instant::now();
        let later = now + Duration::from_millis(20);
        // Not due yet: it waits, also when its look changed (stale) a moment ago.
        assert!(!due(false, false, now, later));
        assert!(!due(false, true, now, later));
        // Due: it draws.
        assert!(due(false, false, later, later));
        assert!(due(false, true, later, later));
        // Paused, it draws only a change, and that at its rate too.
        assert!(!due(true, false, later, later));
        assert!(!due(true, true, now, later));
        assert!(due(true, true, later, later));
    }

    fn parse(text: &str) -> Value {
        wepaper_json::parse(text).unwrap()
    }

    #[test]
    fn a_device_is_a_size_and_a_program() {
        let spec = Spec::from_value(&parse(r#"{"size": [480, 480], "exec": "send-frames"}"#)).unwrap();
        assert_eq!(spec, Spec { size: (480, 480), fps: 30, exec: "send-frames".into(), enabled: true });
        assert_eq!(
            Spec::from_value(&spec.to_value()).unwrap(),
            spec,
            "what it says of itself makes it again"
        );
        let spec =
            Spec::from_value(&parse(r#"{"size": "320x240", "fps": "24", "exec": "cat", "enabled": false}"#))
                .unwrap();
        assert_eq!((spec.size, spec.fps, spec.enabled), ((320, 240), 24, false));
        for bad in [
            r#"{"exec": "cat"}"#,
            r#"{"size": [480, 480]}"#,
            r#"{"size": [480, 480], "exec": "  "}"#,
            r#"{"size": [0, 480], "exec": "cat"}"#,
            r#"{"size": [480], "exec": "cat"}"#,
            r#"{"size": [480, 99999], "exec": "cat"}"#,
            r#"{"size": [480, 480], "exec": "cat", "fps": 0}"#,
            r#"{"size": [480, 480], "exec": "cat", "colour": 1}"#,
            r#""cat""#,
        ] {
            assert!(Spec::from_value(&parse(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn names_are_output_names() {
        for good in ["panel", "Side Panel", "panel-2", "a.b_c"] {
            assert!(name_ok(good).is_ok(), "{good}");
        }
        for bad in ["", "*", "a/b", "tab\tname", &"x".repeat(65)] {
            assert!(name_ok(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn what_was_set_over_the_socket_wins_over_the_file() {
        let config = parse(
            r#"{"panel": {"size": [480, 480], "exec": "a"}, "gone": {"size": [1, 1], "exec": "b"},
                "broken": {"size": "big", "exec": "c"}}"#,
        );
        let mut overrides = Map::new();
        overrides.insert("panel", parse(r#"{"size": [240, 240], "exec": "a", "fps": 10}"#));
        overrides.insert("gone", Value::Null);
        overrides.insert("new", parse(r#"{"size": [64, 32], "exec": "d", "enabled": false}"#));
        let found = specs(&config, &overrides);
        assert_eq!(found.keys().collect::<Vec<_>>(), ["new", "panel"]);
        assert_eq!((found["panel"].size, found["panel"].fps), ((240, 240), 10));
        assert!(!found["new"].enabled, "a device that is off is still a device");
    }

    #[test]
    fn the_program_gets_the_newest_frame_and_is_missed_when_it_goes() {
        let dir = std::env::temp_dir().join(format!("wepaper-test-device-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("frames");
        let spec = Spec {
            size: (2, 1),
            fps: 30,
            exec: format!(
                "printf '%s' \"$WEPAPER_DEVICE $WEPAPER_WIDTH $WEPAPER_HEIGHT \" > '{0}'; cat >> '{0}'",
                out.display()
            ),
            enabled: true,
        };
        let mut device = Device::new(FIRST_ID, "panel".to_owned(), spec);
        device.send(b"abcdef".to_vec(), Path::new("/nowhere"));
        assert!(device.running() && device.error.is_none());
        let sent = |device: &Device, count: u64| {
            let limit = Instant::now() + Duration::from_secs(5);
            while device.sent() < count && Instant::now() < limit {
                std::thread::sleep(Duration::from_millis(5));
            }
            device.sent() == count
        };
        assert!(sent(&device, 1));
        let wait = |want: &str| {
            let limit = Instant::now() + Duration::from_secs(5);
            while Instant::now() < limit {
                if std::fs::read_to_string(&out).is_ok_and(|text| text == want) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            false
        };
        assert!(wait("panel 2 1 abcdef"), "{:?}", std::fs::read_to_string(&out));
        device.send(b"ghijkl".to_vec(), Path::new("/nowhere"));
        assert!(wait("panel 2 1 abcdefghijkl"));
        assert!(sent(&device, 2));
        device.upkeep();
        assert!(device.running(), "a program that runs is left alone");
        device.stop();
        assert!(!device.running());

        // A program that exits at once is noticed, and not started again straight away.
        let mut device = Device::new(
            FIRST_ID + 1,
            "dead".to_owned(),
            Spec { size: (1, 1), fps: 30, exec: "exit 3".into(), enabled: true },
        );
        device.send(vec![0; 3], Path::new("/nowhere"));
        let limit = Instant::now() + Duration::from_secs(5);
        while device.running() && Instant::now() < limit {
            std::thread::sleep(Duration::from_millis(20));
            device.upkeep();
        }
        assert!(!device.running() && device.error.is_some());
        device.send(vec![0; 3], Path::new("/nowhere"));
        assert!(!device.running(), "it is given a rest before the next try");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A device whose program writes what it reads to a file, and the file.
    fn recorded(name: &str) -> (Device, std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("wepaper-test-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("frames");
        let exec = format!("echo start >> '{0}.runs'; cat >> '{0}'", out.display());
        let device =
            Device::new(FIRST_ID, name.to_owned(), Spec { size: (2, 1), fps: 30, exec, enabled: true });
        (device, dir, out)
    }

    fn reads(file: &Path, want: &[u8]) -> bool {
        let limit = Instant::now() + Duration::from_secs(5);
        while Instant::now() < limit {
            if std::fs::read(file).is_ok_and(|bytes| bytes == want) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    fn write(to: &OwnedFd, bytes: &[u8]) {
        let mut pipe = std::fs::File::from(to.try_clone().unwrap());
        pipe.write_all(bytes).unwrap();
    }

    #[test]
    fn one_program_takes_the_frames_of_the_engine_and_of_plugins_alike() {
        let (mut device, dir, out) = recorded("turns");
        let nowhere = Path::new("/nowhere");
        // The engine draws, then a plugin, then another, then the engine again.
        device.send(b"abcdef".to_vec(), nowhere);
        assert!(reads(&out, b"abcdef"));
        let first = device.feed().unwrap();
        device.run(nowhere);
        write(&first, b"ghijkl");
        assert!(reads(&out, b"abcdefghijkl"));
        // The plugin goes in the middle of a frame: what it left is no frame.
        write(&first, b"mno");
        drop(first);
        let second = device.feed().unwrap();
        write(&second, b"pqrstu");
        assert!(reads(&out, b"abcdefghijklpqrstu"), "{:?}", std::fs::read(&out));
        drop(second);
        device.unfeed();
        device.send(b"vwxyz.".to_vec(), nowhere);
        assert!(reads(&out, b"abcdefghijklpqrstuvwxyz."));
        assert!(device.running());
        assert_eq!(
            std::fs::read_to_string(dir.join("frames.runs")).unwrap(),
            "start\n",
            "the program was started once and never again"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn nothing_of_a_plugin_that_was_let_go_reaches_the_program() {
        let (mut device, dir, out) = recorded("late");
        let nowhere = Path::new("/nowhere");
        let plugin = device.feed().unwrap();
        device.run(nowhere);
        write(&plugin, b"abcdef");
        assert!(reads(&out, b"abcdef"));
        // Let go of while it still writes: its frames are read and dropped.
        device.unfeed();
        write(&plugin, b"ghijkl");
        write(&plugin, b"mnopqr");
        device.send(b"stuvwx".to_vec(), nowhere);
        assert!(reads(&out, b"abcdefstuvwx"), "{:?}", std::fs::read(&out));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_new_wallpaper_fades_in_from_what_the_device_showed() {
        let mut parcel = Parcel { shown: Some(vec![0, 0, 0, 200, 200, 200]), ..Parcel::default() };
        let began = Instant::now();
        let lasts = Duration::from_millis(400);
        parcel.fade = Some(Fade { from: parcel.shown.clone().unwrap(), lasts, began: None });
        // The first frame of the new wallpaper starts the change: it is still the old picture.
        parcel.take(vec![100; 6], began);
        assert_eq!(parcel.frame.as_deref(), Some(&[0, 0, 0, 200, 200, 200][..]));
        // Half way, half of each.
        parcel.take(vec![100; 6], began + lasts / 2);
        assert_eq!(parcel.frame.as_deref(), Some(&[50, 50, 50, 150, 150, 150][..]));
        // At the end the new wallpaper alone, and nothing is mixed any more.
        parcel.take(vec![100; 6], began + lasts);
        assert_eq!(parcel.frame.as_deref(), Some(&[100; 6][..]));
        assert!(parcel.fade.is_none());
        // A device of another size since: the old picture is not mixed in.
        parcel.fade = Some(Fade { from: vec![0; 3], lasts, began: None });
        parcel.take(vec![100; 6], began);
        assert_eq!(parcel.frame.as_deref(), Some(&[100; 6][..]));
    }

    #[test]
    fn a_device_that_showed_nothing_or_stands_still_does_not_fade() {
        let (mut device, dir, _) = recorded("still");
        device.turn(Duration::from_millis(400));
        assert!(device.post.open().fade.is_none(), "nothing was shown: nothing to fade from");
        device.post.open().shown = Some(vec![1; 6]);
        device.turn(Duration::ZERO);
        assert!(device.post.open().fade.is_none(), "no time to take");
        device.turn(Duration::from_millis(400));
        assert!(device.post.open().fade.is_some());
        assert!(device.fading());
        device.rgba_scratch = vec![1; 16];
        device.release_gl_target();
        assert!(device.rgba_scratch.is_empty());
        assert!(device.fading(), "release_gl_target preserves active CPU fade");
        assert!(device.post.open().shown.is_some(), "release_gl_target preserves shown frame");
        device.release_buffers();
        assert!(!device.fading());
        assert!(device.post.open().fade.is_none());
        assert!(device.post.open().shown.is_some(), "release_buffers keeps the shown frame");
        device.stop();
        assert!(device.post.open().shown.is_none(), "what a stopped device showed is forgotten");
        assert!(!device.fading());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn spare_buffers_recycle_without_reallocating() {
        let (device, dir, _) = recorded("recycle");
        let size = device.frame_bytes();
        let buf1 = device.post.take_spare(size);
        let ptr1 = buf1.as_ptr();
        device.post.put(buf1);
        let buf2 = device.post.take_spare(size);
        // Overwriting an unread frame puts buf1 back into spare.
        device.post.put(buf2);
        let recycled = device.post.take_spare(size);
        assert_eq!(recycled.as_ptr(), ptr1, "overwritten frame buffer is recycled");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn send_bgra_cuts_strided_frames_and_applies_cpu_look() {
        let (mut device, dir, out) = recorded("bgra");
        let nowhere = Path::new("/nowhere");
        // 2x1 strided BGRX (12 bytes stride): red (B=0,G=0,R=200), blue (B=200,G=0,R=0) + 4 pad bytes.
        let src = [0u8, 0, 200, 0, 200, 0, 0, 0, 0xAA, 0xBB, 0xCC, 0xDD];
        let look = super::super::look::Look { flip: true, brightness: 0.5, ..Default::default() };
        device.send_bgra(&src, (2, 1), 12, wepaper_engine::Fill::Stretch, &look, nowhere);
        // Flipped and halved brightness: blue first [0, 0, 100], then red [100, 0, 0].
        assert!(reads(&out, &[0, 0, 100, 100, 0, 0]), "{:?}", std::fs::read(&out));
        device.stop();
        let _ = std::fs::remove_dir_all(dir);
    }
}
