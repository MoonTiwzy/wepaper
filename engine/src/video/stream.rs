//! One playing video.

use std::alloc::{Layout, alloc_zeroed, dealloc};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::gpu::{Gl, MemoryClass, Target, Texture, TextureFormat};

use super::mpv::{self, Api};
use super::tape;

/// Why a video does not play.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoError(pub String);

impl std::fmt::Display for VideoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for VideoError {}

/// Something a thread can poke to wake the loop that draws: an eventfd.
///
/// libmpv says "a new frame is ready" from its own threads; the daemon sleeps in
/// `poll` on this descriptor among others.
#[derive(Clone)]
pub struct Waker(Arc<OwnedFd>);

impl Waker {
    /// A new waker.
    pub fn new() -> std::io::Result<Self> {
        // SAFETY: plain syscall; the descriptor it returns is owned by nothing else.
        let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `fd` is a fresh, valid descriptor.
        Ok(Self(Arc::new(unsafe { OwnedFd::from_raw_fd(fd) })))
    }

    /// The descriptor to wait on; it reads as ready after a wake.
    pub fn fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }

    /// Wakes whoever waits on the descriptor.
    pub fn wake(&self) {
        let one = 1u64.to_ne_bytes();
        // SAFETY: writes eight bytes from a live buffer to a descriptor this object owns.
        unsafe { libc::write(self.fd(), one.as_ptr().cast(), 8) };
    }

    /// Clears the wake, so the descriptor is quiet until the next one.
    pub fn drain(&self) {
        let mut buffer = [0u8; 8];
        // SAFETY: reads eight bytes into a live buffer from a descriptor this object owns.
        unsafe { libc::read(self.fd(), buffer.as_mut_ptr().cast(), 8) };
    }
}

/// How a video is played.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoOptions {
    /// Decode on the GPU. Off by default: a decoder session costs more video memory
    /// than the frames themselves.
    pub hardware_decode: bool,
    /// Frames are drawn no wider than this many pixels; 0 for the video's own size.
    pub max_width: u32,
    /// Play the sound track.
    pub audio: bool,
    /// Volume, 0 to 100.
    pub volume: f32,
    /// Decoder threads (`0` = automatic: 2 for software rendering, 3 for GPU rendering);
    /// each thread holds frames, so fewer means less memory.
    pub decode_threads: u32,
}

impl Default for VideoOptions {
    fn default() -> Self {
        Self { hardware_decode: false, max_width: 0, audio: false, volume: 100.0, decode_threads: 3 }
    }
}

/// A 64-byte-aligned CPU pixel buffer in `bgr0` byte order (`[B, G, R, X]`).
///
/// On little-endian architectures this matches Wayland `WL_SHM_FORMAT_XRGB8888` directly
/// without any channel swizzling. Both the base pointer and row stride are multiples of
/// 64 bytes so libmpv's zimg/swscale SIMD paths render in place without an internal copy.
pub struct CpuFrame {
    ptr: *mut u8,
    layout: Layout,
    width: u32,
    height: u32,
    stride: usize,
}

impl CpuFrame {
    /// Required alignment for pointer and row stride in bytes.
    pub const ALIGN: usize = 64;

    /// Computes the 64-byte-aligned row stride in bytes for `width` 4-byte pixels.
    pub fn aligned_stride(width: u32) -> Option<usize> {
        let raw = usize::try_from(width).ok()?.checked_mul(4)?;
        raw.checked_add(Self::ALIGN - 1).map(|n| n & !(Self::ALIGN - 1))
    }

    /// Allocates a zeroed 64-byte-aligned frame for `width`x`height` pixels.
    pub fn new(width: u32, height: u32) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        let stride = Self::aligned_stride(width)?;
        let size = stride.checked_mul(usize::try_from(height).ok()?)?;
        let layout = Layout::from_size_align(size, Self::ALIGN).ok()?;
        // SAFETY: `layout` has non-zero size and power-of-two alignment 64.
        let ptr = unsafe { alloc_zeroed(layout) };
        if ptr.is_null() {
            return None;
        }
        Some(Self { ptr, layout, width, height, stride })
    }

    /// Frame width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Frame height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Frame dimensions `(width, height)`.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Row stride in bytes (always a multiple of 64).
    pub fn stride(&self) -> usize {
        self.stride
    }

    /// Total allocated buffer size in bytes (`stride * height`).
    pub fn byte_len(&self) -> usize {
        self.layout.size()
    }

    /// Pixel rows in `bgr0` format, `stride` bytes apart.
    pub fn bytes(&self) -> &[u8] {
        // SAFETY: `self.ptr` was allocated for `self.layout.size()` bytes and initialized.
        unsafe { std::slice::from_raw_parts(self.ptr, self.layout.size()) }
    }

    fn as_mut_ptr(&mut self) -> *mut u8 {
        self.ptr
    }
}

impl Drop for CpuFrame {
    fn drop(&mut self) {
        // SAFETY: `self.ptr` was allocated with `self.layout` in `CpuFrame::new`.
        unsafe { dealloc(self.ptr, self.layout) };
    }
}

/// Whether `gl` runs on a software rasterizer (`llvmpipe`, `softpipe`, `swrast`).
pub(crate) fn is_software_gl(gl: &Gl) -> bool {
    gl.caps().software
}

/// Lazily uploaded GL texture mirroring a software-rendered [`CpuFrame`] for scene shaders.
struct SwGlMirror {
    texture: Texture,
    serial: u64,
}

enum Backend {
    Gl {
        gl: Gl,
        target: Option<Target>,
    },
    Sw {
        frame: Option<CpuFrame>,
        /// Optional GL handle when this stream feeds a software-GL scene (`llvmpipe`).
        /// Pure CPU video wallpapers and devices leave this `None` so no GL texture is ever made.
        gl: Option<Gl>,
        gl_mirror: Option<SwGlMirror>,
    },
}

fn upload_sw_to_gl(gl: &Gl, mirror: &mut Option<SwGlMirror>, frame: &CpuFrame, serial: u64) {
    let (w, h) = frame.size();
    if mirror.as_ref().is_none_or(|m| m.texture.width != w || m.texture.height != h) {
        *mirror = None;
        match Texture::empty(gl, TextureFormat::Rgba8, w, h, MemoryClass::Video) {
            Ok(texture) => {
                // `bgr0` leaves byte 3 undefined (`mpv/render.h`); forcing alpha swizzle to ONE
                // guarantees shaders sample `a == 1.0` without touching pixels on the CPU.
                texture.set_swizzle([glow::RED, glow::GREEN, glow::BLUE, glow::ONE]);
                *mirror = Some(SwGlMirror { texture, serial: 0 });
            }
            Err(error) => {
                log::warn!("software video texture of {w}x{h}: {error}");
                return;
            }
        }
    }
    let Some(m) = mirror.as_mut() else { return };
    if m.serial == serial {
        return;
    }
    if let Err(error) = m.texture.write_bgra(frame.bytes(), frame.stride()) {
        log::warn!("software video upload of {w}x{h}: {error}");
        return;
    }
    m.serial = serial;
}

/// Clamps `(width, height)` to `max_width` while keeping aspect ratio and positive dimensions.
fn clamp_dimensions(width: u32, height: u32, max_width: u32) -> (u32, u32) {
    if max_width > 0 && width > max_width {
        let h = ((u64::from(height) * u64::from(max_width)) / u64::from(width)).max(1) as u32;
        (max_width, h)
    } else {
        (width, height)
    }
}

/// What libmpv's threads share with the stream.
struct Signal {
    fresh: AtomicBool,
    waker: Option<Waker>,
}

/// A playing video and its current frame (GPU texture or 64-byte-aligned CPU `bgr0` buffer).
pub struct VideoStream {
    api: &'static Api,
    backend: Backend,
    handle: *mut mpv::Handle,
    render: *mut mpv::RenderContext,
    /// Leaked into libmpv's callback for as long as `render` lives.
    signal: *const Signal,
    max_width: u32,
    /// Who holds the stream, and whether each wants it paused.
    holders: Vec<(u64, bool)>,
    paused: bool,
    ended: bool,
    /// Counts the frames rendered so far.
    serial: u64,
    /// A file was started part way in: once it plays, loops go back to its beginning.
    restart_at_zero: bool,
    /// The size frames are shown at, as the player last announced it.
    shown: (Option<i64>, Option<i64>),
    /// How long one copy of the video is on the tape that plays; `None` when the
    /// file plays as itself.
    copy: Option<f64>,
    /// The file that plays, held open: its descriptor is the short name the tape
    /// calls it by, which the player opens some time after it is told to.
    file: Option<std::fs::File>,
}

/// What the player's announcements of the frame's width and height are marked with.
const WIDTH: u64 = 1;
const HEIGHT: u64 = 2;

unsafe extern "C" fn proc_address(context: *mut c_void, name: *const c_char) -> *mut c_void {
    // SAFETY: `context` is the `Gl` handed to libmpv at creation, which outlives the
    // render context; `name` is a NUL-terminated string from libmpv.
    unsafe {
        let gl = &*(context as *const Gl);
        gl.proc_address(CStr::from_ptr(name)) as *mut c_void
    }
}

unsafe extern "C" fn on_update(context: *mut c_void) {
    // SAFETY: `context` is the `Signal` leaked at creation and freed only after the
    // callback is unset.
    let signal = unsafe { &*(context as *const Signal) };
    signal.fresh.store(true, Ordering::Release);
    if let Some(waker) = &signal.waker {
        waker.wake();
    }
}

impl VideoStream {
    /// Starts playing `path` in a loop on `gl`. When `gl` is a software rasterizer
    /// (`llvmpipe`), frames are rendered with libmpv's software backend (`zimg`/SIMD)
    /// and uploaded into a GL texture rather than running mpv's GLSL YUV pipeline on CPU.
    pub fn open(
        gl: &Gl,
        path: &Path,
        options: &VideoOptions,
        waker: Option<Waker>,
    ) -> Result<Self, VideoError> {
        if is_software_gl(gl) {
            Self::open_inner(Some(gl), true, path, options, waker)
        } else {
            Self::open_inner(Some(gl), false, path, options, waker)
        }
    }

    /// Starts playing `path` in a loop with `MPV_RENDER_API_TYPE_SW` directly into
    /// CPU memory (`bgr0` / `WL_SHM_FORMAT_XRGB8888`), creating no OpenGL or EGL context.
    pub fn open_sw(path: &Path, options: &VideoOptions, waker: Option<Waker>) -> Result<Self, VideoError> {
        Self::open_inner(None, true, path, options, waker)
    }

    fn open_inner(
        gl: Option<&Gl>,
        software: bool,
        path: &Path,
        options: &VideoOptions,
        waker: Option<Waker>,
    ) -> Result<Self, VideoError> {
        let api = mpv::api().ok_or_else(|| VideoError("libmpv is not installed".to_owned()))?;
        let text = |value: &str| {
            CString::new(value).map_err(|_| VideoError("a NUL byte in a video option".to_owned()))
        };
        // SAFETY: every pointer handed to libmpv is a live NUL-terminated string or a
        // struct that outlives the call; results are checked before use.
        unsafe {
            let handle = (api.create)();
            if handle.is_null() {
                return Err(VideoError("libmpv could not create a player".to_owned()));
            }
            let fail = |code: c_int, what: &str| {
                VideoError(format!("{what}: {}", CStr::from_ptr((api.error_string)(code)).to_string_lossy()))
            };
            let decode_threads = if options.decode_threads == 0 {
                if software { 2 } else { 3 }
            } else {
                options.decode_threads.clamp(1, 16)
            };
            let threads = decode_threads.to_string();
            let zimg_threads = decode_threads.clamp(1, 4).to_string();
            let audio_on = options.audio && options.volume > 0.0;
            let volume = format!("{:.0}", options.volume.clamp(0.0, 100.0));
            let hwdec = if !software && options.hardware_decode { "auto-safe" } else { "no" };
            let interop = if !software && options.hardware_decode { "auto" } else { "no" };
            let demuxer_bytes = if software { "2MiB" } else { "4MiB" };

            let common: &[(&str, &str)] = &[
                ("vo", "libmpv"),
                ("hwdec", hwdec),
                // Without this the renderer sets up every GPU decoder's interop at start
                // (a CUDA context on NVIDIA: a hundred megabytes of video memory) in case
                // it is ever wanted.
                ("gpu-hwdec-interop", interop),
                ("loop-file", "inf"),
                ("terminal", "no"),
                ("msg-level", "all=no"),
                ("input-default-bindings", "no"),
                ("input-vo-keyboard", "no"),
                ("osc", "no"),
                ("osd-level", "0"),
                ("sid", "no"),
                ("aid", if audio_on { "auto" } else { "no" }),
                ("volume", &volume),
                ("audio-client-name", "wepaper"),
                ("vd-lavc-dr", "no"),
                ("video-sync", "audio"),
                ("audio-buffer", "0.1"),
                // A wallpaper loops a local file: reading ahead only costs memory.
                ("cache", "no"),
                ("demuxer-max-bytes", demuxer_bytes),
                ("demuxer-max-back-bytes", "0"),
                ("demuxer-readahead-secs", "0"),
                ("vd-lavc-threads", &threads),
                ("load-scripts", "no"),
                // The player's own scripts (statistics, a console, menus) are for a
                // window somebody sits at: each is a thread and a script engine.
                ("load-stats-overlay", "no"),
                ("load-console", "no"),
                ("load-osd-console", "no"),
                ("load-auto-profiles", "no"),
                ("load-select", "no"),
                ("load-positioning", "no"),
                ("load-commands", "no"),
                ("load-context-menu", "no"),
                ("config", "no"),
                ("ytdl", "no"),
            ];
            let gl_settings: &[(&str, &str)] = &[
                // The plainest renderer: planes in, one pass, no intermediate buffers,
                // nothing mapped or cached on the GPU beyond the frame itself.
                ("gpu-dumb-mode", "yes"),
                ("dither", "no"),
                ("deband", "no"),
                ("scale", "bilinear"),
                ("dscale", "bilinear"),
                ("cscale", "bilinear"),
                ("fbo-format", "rgba8"),
                ("opengl-pbo", "no"),
                ("gpu-shader-cache", "no"),
                ("icc-profile-auto", "no"),
                ("hdr-compute-peak", "no"),
            ];
            let sw_settings: &[(&str, &str)] = &[
                // Prefer zimg's SIMD YUV->BGR0 & bilinear scaler with dithering off: random
                // dithering burns CPU and defeats dirty-rect/identical-frame skipping.
                ("sws-allow-zimg", "yes"),
                ("zimg-scaler", "bilinear"),
                ("zimg-scaler-chroma", "bilinear"),
                ("zimg-dither", "no"),
                ("zimg-fast", "yes"),
                ("zimg-threads", &zimg_threads),
                ("sws-scaler", "bilinear"),
                ("sws-fast", "yes"),
                // We compute aspect-matched frame sizes ourselves; avoid 1px letterbox bars
                // and checkerboard background tiles.
                ("keepaspect", "no"),
                ("background", "color"),
                ("background-color", "#FF000000"),
                ("video-timing-offset", "0"),
            ];
            let extra = if software { sw_settings } else { gl_settings };
            for (name, value) in common.iter().chain(extra) {
                let (name_c, value_c) = (text(name)?, text(value)?);
                // An option this libmpv does not know is not worth failing over.
                let _ = (api.set_option_string)(handle, name_c.as_ptr(), value_c.as_ptr());
            }
            let code = (api.initialize)(handle);
            if code < 0 {
                mpv::dismiss(api, handle, ());
                return Err(fail(code, "libmpv did not start"));
            }

            let mut render = std::ptr::null_mut();
            let backend = if software {
                let api_type = c"sw";
                let mut params = [
                    mpv::RenderParam {
                        kind: mpv::RENDER_PARAM_API_TYPE,
                        data: api_type.as_ptr() as *mut c_void,
                    },
                    mpv::RenderParam { kind: mpv::RENDER_PARAM_INVALID, data: std::ptr::null_mut() },
                ];
                let code = (api.render_context_create)(&mut render, handle, params.as_mut_ptr());
                if code < 0 {
                    mpv::dismiss(api, handle, ());
                    return Err(fail(code, "libmpv could not create a software renderer"));
                }
                Backend::Sw { frame: None, gl: gl.cloned(), gl_mirror: None }
            } else {
                let gl = gl.ok_or_else(|| {
                    mpv::dismiss(api, handle, ());
                    VideoError("OpenGL video rendering requires a GL context".to_owned())
                })?;
                // The `Gl` clone libmpv resolves functions through lives for the duration of creation.
                let gl_box = Box::into_raw(Box::new(gl.clone()));
                let mut init = mpv::OpenglInitParams {
                    get_proc_address: proc_address,
                    get_proc_address_ctx: gl_box.cast(),
                };
                let api_type = c"opengl";
                let mut params = [
                    mpv::RenderParam {
                        kind: mpv::RENDER_PARAM_API_TYPE,
                        data: api_type.as_ptr() as *mut c_void,
                    },
                    mpv::RenderParam {
                        kind: mpv::RENDER_PARAM_OPENGL_INIT_PARAMS,
                        data: (&raw mut init).cast(),
                    },
                    mpv::RenderParam { kind: mpv::RENDER_PARAM_INVALID, data: std::ptr::null_mut() },
                ];
                let code = (api.render_context_create)(&mut render, handle, params.as_mut_ptr());
                // libmpv copied what it needs; the context pointer is only read during creation.
                drop(Box::from_raw(gl_box));
                gl.invalidate();
                if code < 0 {
                    mpv::dismiss(api, handle, ());
                    return Err(fail(code, "libmpv could not render with this OpenGL context"));
                }
                Backend::Gl { gl: gl.clone(), target: None }
            };

            let signal = Box::into_raw(Box::new(Signal { fresh: AtomicBool::new(false), waker }));
            (api.render_context_set_update_callback)(render, Some(on_update), signal.cast());
            // The size of a frame is announced, not asked for: see `poll`.
            (api.observe_property)(handle, WIDTH, c"dwidth".as_ptr(), mpv::FORMAT_INT64);
            (api.observe_property)(handle, HEIGHT, c"dheight".as_ptr(), mpv::FORMAT_INT64);

            let mut stream = Self {
                api,
                backend,
                handle,
                render,
                signal,
                max_width: options.max_width,
                holders: Vec::new(),
                paused: false,
                ended: false,
                serial: 0,
                restart_at_zero: false,
                shown: (None, None),
                copy: None,
                file: None,
            };
            // Not the file but a tape of it: the end of one copy runs into the start
            // of the next without the player seeking.
            let file = CString::new(stream.tape(path))
                .map_err(|_| VideoError("a NUL byte in a video's path".to_owned()))?;
            let mut command = [c"loadfile".as_ptr(), file.as_ptr(), std::ptr::null()];
            let code = (api.command)(handle, command.as_mut_ptr());
            if code < 0 {
                return Err(fail(code, &format!("{} did not open", path.display())));
            }
            Ok(stream)
        }
    }

    /// What the player is told to open to play `path` in a loop; the stream notes
    /// what it needs of it.
    fn tape(&mut self, path: &Path) -> Vec<u8> {
        self.file = std::fs::File::open(path).ok();
        // The file by its descriptor, or by its own name when it does not open (the
        // player will say why).
        let alias = self.file.as_ref().map(|file| format!("/proc/self/fd/{}", file.as_raw_fd()));
        let tape = tape::of(path, alias.as_deref().map_or(path, Path::new));
        self.copy = tape.copy;
        if tape.copy.is_none() {
            self.file = None;
        }
        tape.address
    }

    fn property_i64(&self, name: &CStr) -> Option<i64> {
        let mut value = 0i64;
        // SAFETY: `value` is an i64, which is what FORMAT_INT64 writes.
        let code = unsafe {
            (self.api.get_property)(self.handle, name.as_ptr(), mpv::FORMAT_INT64, (&raw mut value).cast())
        };
        (code >= 0).then_some(value)
    }

    fn property_f64(&self, name: &CStr) -> Option<f64> {
        let mut value = 0f64;
        // SAFETY: `value` is an f64, which is what FORMAT_DOUBLE writes.
        let code = unsafe {
            (self.api.get_property)(self.handle, name.as_ptr(), mpv::FORMAT_DOUBLE, (&raw mut value).cast())
        };
        (code >= 0).then_some(value)
    }

    /// Sent, not waited for: the player's thread may be busy for longer than a frame.
    fn set(&self, name: &CStr, value: &str) {
        let Ok(value) = CString::new(value) else { return };
        let mut pointer: *const std::ffi::c_char = value.as_ptr();
        // SAFETY: the name and the value are NUL-terminated and live for the call, which
        // copies them; a string property takes a pointer to the string's pointer.
        unsafe {
            (self.api.set_property_async)(
                self.handle,
                0,
                name.as_ptr(),
                mpv::FORMAT_STRING,
                (&raw mut pointer).cast(),
            )
        };
    }

    /// Reads all queued libmpv events without blocking so the queue stays empty even
    /// while the stream is paused.
    pub fn drain_events(&mut self) {
        // SAFETY: the handle is alive; a zero timeout never blocks.
        unsafe {
            loop {
                let event = &*(self.api.wait_event)(self.handle, 0.0);
                match event.event_id {
                    mpv::EVENT_NONE => break,
                    mpv::EVENT_FILE_LOADED if self.restart_at_zero => {
                        self.restart_at_zero = false;
                        self.set(c"start", "none");
                    }
                    mpv::EVENT_SHUTDOWN => self.ended = true,
                    // A size that goes away for a moment (the player seeks) is kept:
                    // the frames that follow are the same size.
                    mpv::EVENT_PROPERTY_CHANGE => {
                        let change = event.data.cast::<mpv::EventProperty>();
                        if !change.is_null()
                            && (*change).format == mpv::FORMAT_INT64
                            && !(*change).data.is_null()
                        {
                            let value = Some(*(*change).data.cast::<i64>());
                            match event.reply_userdata {
                                WIDTH => self.shown.0 = value,
                                HEIGHT => self.shown.1 = value,
                                _ => {}
                            }
                        }
                    }
                    // Why a file ended is in the event's data; a file that loops only
                    // ends when it cannot be played.
                    mpv::EVENT_END_FILE => {
                        let end = event.data.cast::<mpv::EndFile>();
                        if !end.is_null() && (*end).reason == mpv::END_FILE_REASON_ERROR {
                            self.ended = true;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// Draws the newest frame into the texture or CPU buffer if there is one. Returns
    /// whether the frame changed. Call once a frame on the render thread.
    pub fn poll(&mut self) -> bool {
        self.poll_or_redraw(false)
    }

    /// Like [`poll`](Self::poll), and when `force` is `true` also redraws the last frame
    /// if its buffer was evicted (e.g. after [`trim_paused`](Self::trim_paused)) or resized.
    pub fn poll_or_redraw(&mut self, force: bool) -> bool {
        self.drain_events();
        // SAFETY: the signal lives until the stream is dropped.
        let fresh = unsafe { (*self.signal).fresh.swap(false, Ordering::AcqRel) };
        let has_update = if fresh {
            // SAFETY: `self.render` is alive.
            unsafe { (self.api.render_context_update)(self.render) & mpv::RENDER_UPDATE_FRAME != 0 }
        } else {
            false
        };
        let needs_redraw = force
            && self.serial > 0
            && self.shown.0.is_some()
            && self.shown.1.is_some()
            && self.needs_buffer();
        if !has_update && !needs_redraw {
            return false;
        }
        // The player's output thread now waits for this frame to be drawn, for up to
        // a fifth of a second, and its core may be waiting for that thread: asking
        // the core anything here would wait for both. So the size is the one it
        // announced; it is asked for only when a first frame beats the announcement.
        if self.shown.0.is_none() || self.shown.1.is_none() {
            self.shown = (self.property_i64(c"dwidth"), self.property_i64(c"dheight"));
        }
        let (Some(width), Some(height)) = self.shown else {
            return false;
        };
        if width <= 0 || height <= 0 {
            return false;
        }
        // Frames are stored no larger than they will be shown.
        let (w, h) = clamp_dimensions(width as u32, height as u32, self.max_width);
        match &mut self.backend {
            Backend::Gl { gl, target } => {
                if target.as_ref().is_none_or(|t| t.width() != w || t.height() != h) {
                    *target = None;
                    match Target::new_in_class(gl, w, h, TextureFormat::Rgba8, MemoryClass::Video) {
                        Ok(made) => *target = Some(made),
                        Err(error) => {
                            log::warn!("video frame of {w}x{h}: {error}");
                            return false;
                        }
                    }
                }
                let Some(target) = target.as_ref() else { return false };
                // libmpv's own "top" is our texture's first row, as with pictures from files.
                let mut fbo = mpv::OpenglFbo {
                    fbo: target.framebuffer().0.get() as c_int,
                    w: w as c_int,
                    h: h as c_int,
                    internal_format: 0,
                };
                let mut flip: c_int = 0;
                // Left to itself libmpv sleeps in the call until the frame's display time,
                // which would hold up everything else this thread draws.
                let mut block: c_int = 0;
                let mut params = [
                    mpv::RenderParam { kind: mpv::RENDER_PARAM_OPENGL_FBO, data: (&raw mut fbo).cast() },
                    mpv::RenderParam { kind: mpv::RENDER_PARAM_FLIP_Y, data: (&raw mut flip).cast() },
                    mpv::RenderParam {
                        kind: mpv::RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
                        data: (&raw mut block).cast(),
                    },
                    mpv::RenderParam { kind: mpv::RENDER_PARAM_INVALID, data: std::ptr::null_mut() },
                ];
                // SAFETY: the render context is alive and our GL context is current; the
                // parameters point at locals that outlive the call.
                unsafe { (self.api.render_context_render)(self.render, params.as_mut_ptr()) };
                // libmpv left the context's state as it pleased.
                gl.invalidate();
            }
            Backend::Sw { frame, gl, gl_mirror } => {
                if frame.as_ref().is_none_or(|f| f.size() != (w, h)) {
                    *frame = CpuFrame::new(w, h);
                    if frame.is_none() {
                        log::warn!("software video frame of {w}x{h}: out of memory");
                        return false;
                    }
                }
                let Some(buf) = frame.as_mut() else { return false };
                let mut size: [c_int; 2] = [w as c_int, h as c_int];
                let format = c"bgr0";
                let mut stride: usize = buf.stride();
                let mut block: c_int = 0;
                let mut params = [
                    mpv::RenderParam { kind: mpv::RENDER_PARAM_SW_SIZE, data: (&raw mut size).cast() },
                    mpv::RenderParam {
                        kind: mpv::RENDER_PARAM_SW_FORMAT,
                        data: format.as_ptr() as *mut c_void,
                    },
                    mpv::RenderParam { kind: mpv::RENDER_PARAM_SW_STRIDE, data: (&raw mut stride).cast() },
                    mpv::RenderParam { kind: mpv::RENDER_PARAM_SW_POINTER, data: buf.as_mut_ptr().cast() },
                    mpv::RenderParam {
                        kind: mpv::RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
                        data: (&raw mut block).cast(),
                    },
                    mpv::RenderParam { kind: mpv::RENDER_PARAM_INVALID, data: std::ptr::null_mut() },
                ];
                // SAFETY: the SW render context is alive, `buf` owns `stride * h` writable
                // 64-byte-aligned bytes, and all parameter pointers outlive the call.
                unsafe { (self.api.render_context_render)(self.render, params.as_mut_ptr()) };
                self.serial += 1;
                if let Some(gl) = gl.as_ref() {
                    upload_sw_to_gl(gl, gl_mirror, buf, self.serial);
                }
                return true;
            }
        }
        self.serial += 1;
        true
    }

    fn needs_buffer(&self) -> bool {
        let Some((w, h)) = self.target_size() else { return false };
        match &self.backend {
            Backend::Gl { target, .. } => target.as_ref().is_none_or(|t| (t.width(), t.height()) != (w, h)),
            Backend::Sw { frame, .. } => frame.as_ref().is_none_or(|f| f.size() != (w, h)),
        }
    }

    /// Whether this stream uses libmpv's software (`MPV_RENDER_API_TYPE_SW`) backend.
    pub fn is_software(&self) -> bool {
        matches!(self.backend, Backend::Sw { .. })
    }

    /// How many frames have been drawn so far: holders compare it to know a new one came.
    pub fn serial(&self) -> u64 {
        self.serial
    }

    /// Whether a frame is currently held in memory (GPU texture or CPU buffer).
    pub fn has_frame(&self) -> bool {
        match &self.backend {
            Backend::Gl { target, .. } => target.is_some(),
            Backend::Sw { frame, .. } => frame.is_some(),
        }
    }

    /// The current frame as a GPU texture, once there is one (available in GL mode and
    /// for software streams attached to a software GL context).
    pub fn texture(&self) -> Option<&Texture> {
        match &self.backend {
            Backend::Gl { target, .. } => target.as_ref().map(|t| &t.texture),
            Backend::Sw { gl_mirror, .. } => gl_mirror.as_ref().map(|m| &m.texture),
        }
    }

    /// Ensures a software stream's current frame is mirrored into a texture on `gl` and
    /// returns it. Useful when a pure-CPU stream is later sampled by a lazy GL context.
    pub fn ensure_gl_texture(&mut self, gl: &Gl) -> Option<&Texture> {
        let serial = self.serial;
        match &mut self.backend {
            Backend::Gl { target, .. } => target.as_ref().map(|t| &t.texture),
            Backend::Sw { frame, gl: stored_gl, gl_mirror } => {
                if stored_gl.is_none() {
                    *stored_gl = Some(gl.clone());
                }
                if let Some(buf) = frame.as_ref() {
                    upload_sw_to_gl(gl, gl_mirror, buf, serial);
                }
                gl_mirror.as_ref().map(|m| &m.texture)
            }
        }
    }

    /// The current CPU `bgr0` frame, for software-rendered streams.
    pub fn cpu_frame(&self) -> Option<&CpuFrame> {
        match &self.backend {
            Backend::Sw { frame, .. } => frame.as_ref(),
            Backend::Gl { .. } => None,
        }
    }

    /// Bytes currently held in CPU frame memory for this stream.
    pub fn cpu_bytes(&self) -> u64 {
        match &self.backend {
            Backend::Sw { frame: Some(frame), .. } => frame.byte_len() as u64,
            _ => 0,
        }
    }

    /// The size frames are currently stored at; `None` before the first frame or while trimmed.
    pub fn size(&self) -> Option<(u32, u32)> {
        match &self.backend {
            Backend::Gl { target, .. } => target.as_ref().map(|t| (t.width(), t.height())),
            Backend::Sw { frame, .. } => frame.as_ref().map(CpuFrame::size),
        }
    }

    /// The video's announced display dimensions (`dwidth`, `dheight`), before `max_width` capping.
    pub fn native_size(&self) -> Option<(u32, u32)> {
        match self.shown {
            (Some(w), Some(h)) if w > 0 && h > 0 => Some((w as u32, h as u32)),
            _ => None,
        }
    }

    /// The rendered frame dimensions after applying `max_width` to [`native_size`](Self::native_size).
    pub fn target_size(&self) -> Option<(u32, u32)> {
        let (w, h) = self.native_size()?;
        Some(clamp_dimensions(w, h, self.max_width))
    }

    /// Updates the maximum frame width; takes effect on the next frame or forced redraw.
    pub fn set_max_width(&mut self, max_width: u32) {
        self.max_width = max_width;
    }

    /// Whether the file stopped and will not play again (it could not be read).
    pub fn ended(&self) -> bool {
        self.ended
    }

    /// Whether all holders currently want this stream paused.
    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// Frees this stream's rendered frame buffer when paused (GPU FBO target or CPU `bgr0`
    /// buffer + GL mirror). Returns `true` if memory was freed. The buffer is recreated
    /// cleanly on resume or on a forced redraw while paused.
    pub fn trim_paused(&mut self) -> bool {
        if !self.paused {
            return false;
        }
        match &mut self.backend {
            Backend::Gl { target, .. } => target.take().is_some(),
            Backend::Sw { frame, gl_mirror, .. } => {
                let freed = frame.take().is_some();
                let freed_mirror = gl_mirror.take().is_some();
                freed || freed_mirror
            }
        }
    }

    /// The width of the video as stored in its file, when libmpv knows it.
    pub fn source_width(&self) -> Option<u32> {
        self.property_i64(c"width").filter(|w| *w > 0).map(|w| w as u32)
    }

    /// Carries on from the same moment in another file: a cheaper copy of the same video.
    pub fn switch_to(&mut self, path: &Path) {
        // Where the tape is, and from that where the video is in its own time.
        let position = tape::within(self.property_f64(c"time-pos").unwrap_or(0.0), self.copy);
        let Ok(file) = CString::new(self.tape(path)) else { return };
        self.set(c"start", &format!("{position:.3}"));
        let mut command = [c"loadfile".as_ptr(), file.as_ptr(), c"replace".as_ptr(), std::ptr::null()];
        // SAFETY: the handle is alive and the strings outlive the call.
        unsafe { (self.api.command)(self.handle, command.as_mut_ptr()) };
        self.restart_at_zero = true;
    }

    /// The video's frame rate, when libmpv knows it.
    pub fn frame_rate(&self) -> Option<f64> {
        self.property_f64(c"container-fps").filter(|fps| *fps > 0.0)
    }

    /// Registers a holder and returns its key for [`hold_paused`](Self::hold_paused).
    pub fn join(&mut self) -> u64 {
        let key = self.holders.iter().map(|(k, _)| k + 1).max().unwrap_or(1);
        self.holders.push((key, false));
        self.apply_pause();
        key
    }

    /// Removes a holder.
    pub fn leave(&mut self, key: u64) {
        self.holders.retain(|(k, _)| *k != key);
        self.apply_pause();
    }

    /// Says whether one holder wants the video paused. It pauses only when all do:
    /// freezing one output must not freeze the video on another.
    pub fn hold_paused(&mut self, key: u64, paused: bool) {
        if let Some(holder) = self.holders.iter_mut().find(|(k, _)| *k == key) {
            holder.1 = paused;
        }
        self.apply_pause();
    }

    fn apply_pause(&mut self) {
        let paused = !self.holders.is_empty() && self.holders.iter().all(|(_, paused)| *paused);
        if paused != self.paused {
            self.paused = paused;
            self.set(c"pause", if paused { "yes" } else { "no" });
        }
    }

    /// Sets the volume, 0 to 100.
    pub fn set_volume(&self, volume: f32) {
        self.set(c"volume", &format!("{:.0}", volume.clamp(0.0, 100.0)));
    }

    /// Switches the sound track on or off. Off, it is not decoded at all.
    pub fn set_audio(&self, on: bool) {
        self.set(c"aid", if on { "auto" } else { "no" });
    }

    /// Plays faster or slower; 1 is normal.
    pub fn set_speed(&self, speed: f32) {
        self.set(c"speed", &format!("{:.3}", speed.clamp(0.01, 100.0)));
    }
}

impl Drop for VideoStream {
    fn drop(&mut self) {
        // SAFETY: both pointers are alive; the renderer goes before the player, the
        // callback is unset before its data is freed, and nothing uses them after.
        unsafe {
            (self.api.render_context_set_update_callback)(self.render, None, std::ptr::null_mut());
            (self.api.render_context_free)(self.render);
            // The player goes on a thread of its own, and the file it reads goes after it.
            mpv::dismiss(self.api, self.handle, self.file.take());
            drop(Box::from_raw(self.signal as *mut Signal));
        }
        match &mut self.backend {
            Backend::Gl { gl, target } => {
                *target = None;
                gl.invalidate();
            }
            Backend::Sw { frame, gl_mirror, .. } => {
                *frame = None;
                *gl_mirror = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_frame_pointer_and_stride_are_64_byte_aligned() {
        for (w, h) in [(1, 1), (17, 9), (1280, 720), (1920, 1080), (1366, 768)] {
            let frame = CpuFrame::new(w, h).expect("frame allocated");
            assert_eq!(frame.size(), (w, h));
            assert_eq!(frame.stride() % 64, 0, "stride for width {w}");
            assert!(frame.stride() >= w as usize * 4);
            assert_eq!(frame.bytes().as_ptr() as usize % 64, 0, "ptr for {w}x{h}");
            assert_eq!(frame.byte_len(), frame.stride() * h as usize);
            assert_eq!(frame.bytes().len(), frame.byte_len());
        }
        assert!(CpuFrame::new(0, 10).is_none());
        assert!(CpuFrame::new(10, 0).is_none());
    }

    #[test]
    fn dimensions_clamp_without_upscaling() {
        assert_eq!(clamp_dimensions(3840, 2160, 1920), (1920, 1080));
        assert_eq!(clamp_dimensions(1920, 1080, 2560), (1920, 1080));
        assert_eq!(clamp_dimensions(1280, 720, 0), (1280, 720));
        assert_eq!(clamp_dimensions(1920, 1080, 1280), (1280, 720));
    }
}
