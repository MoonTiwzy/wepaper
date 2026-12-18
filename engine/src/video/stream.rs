//! One playing video.

use std::alloc::{Layout, alloc_zeroed, dealloc};
#[cfg(feature = "vulkan-video")]
use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::Path;
#[cfg(feature = "vulkan-video")]
use std::path::PathBuf;
#[cfg(feature = "vulkan-video")]
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::Fill;
use crate::gpu::{Blend, Depth, DmaBufDesc, Gl, MemoryClass, Target, Texture, TextureFormat};

use super::mpv::{self, Api};
use super::tape;
#[cfg(feature = "vulkan-video")]
use super::vulkan::{VulkanBackend, VulkanDevicePool};

/// Hardware decode options forced on `libmpv` so `libcuda.so` is never loaded by fallback paths.
const MPV_HWDEC: &str = "no";
const MPV_GPU_HWDEC_INTEROP: &str = "no";

/// Why a video does not play.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoError(pub String);

/// A zero-copy Vulkan Video DMA-BUF frame handed directly to Wayland
/// (`zwp_linux_dmabuf_v1`) without importing into OpenGL or touching EGL swapchains.
///
/// `desc.buffer_id` is stable per underlying `OutputRing` buffer (suitable as a
/// `wl_buffer` cache key), while `token` is a per-frame lease that must be passed to
/// [`VideoStream::release_direct_token`] (or [`VideoInstance::release_direct_token`])
/// once the compositor releases the buffer or attachment is skipped.
pub struct DirectDmaBuf {
    /// DMA-BUF dimensions, DRM FourCC, DRM format modifier, monotonic `buffer_id`,
    /// and plane descriptors whose `fd`s borrow from [`fds`](Self::fds).
    pub desc: DmaBufDesc,
    /// Owned DMA-BUF file descriptors backing `desc.planes[..desc.plane_count]`.
    pub fds: Vec<OwnedFd>,
    /// Per-frame output-ring lease token to pass to `release_direct_token(token)`.
    pub token: u64,
    /// Native video display dimensions `(width, height)` before `max_width` capping.
    pub native_size: (u32, u32),
}

impl std::fmt::Display for VideoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for VideoError {}

/// Something a thread can poke to wake the loop that draws: an eventfd.
///
/// Decoders say "a new frame is ready" from their own threads; the daemon sleeps in
/// `poll` on this descriptor among others.
#[derive(Debug, Clone)]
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
    /// Decode on the GPU via zero-CUDA Vulkan Video when supported. Off by default.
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

    #[cfg(test)]
    fn as_mut_ptr(&mut self) -> *mut u8 {
        self.ptr
    }

    fn as_mut_ptr_inner(&mut self) -> *mut u8 {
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

enum MpvTarget {
    Gl {
        gl: Gl,
        target: Option<Target>,
    },
    Sw {
        frame: Option<CpuFrame>,
        /// Dimensions of the last software-rendered frame (including direct `render_sw_into`
        /// where `frame` stays `None`). Cleared in `trim_paused`.
        last_sw_size: Option<(u32, u32)>,
        /// Optional GL handle when this stream feeds a software-GL scene (`llvmpipe`).
        /// Pure CPU video wallpapers and devices leave this `None` so no GL texture is ever made.
        gl: Option<Gl>,
        gl_mirror: Option<SwGlMirror>,
    },
}

/// State of dynamic `vd-lavc-skipframe=nonref` on high-FPS software streams.
#[derive(Debug, Clone, Copy, PartialEq)]
enum SkipFrameState {
    /// Not skipping non-reference frames; eligible once `container-fps` is known.
    Inactive,
    /// Skipping non-reference frames since `enabled_at`; verified after 1 second of playback.
    Active { enabled_at: Instant, verified: bool },
    /// Disabled for the current file after `estimated-vf-fps` fell below the cap threshold.
    Blocked,
}

fn should_skip_nonref(container_fps: f64, target_fps: f64) -> bool {
    target_fps.is_finite()
        && target_fps > 0.0
        && container_fps.is_finite()
        && container_fps > 30.5
        && container_fps >= target_fps * 1.9
}

fn skip_nonref_healthy(estimated_vf_fps: f64, target_fps: f64) -> bool {
    estimated_vf_fps.is_finite() && estimated_vf_fps >= target_fps * 0.8
}

/// Tracks async `keepaspect`/`panscan` synchronization with libmpv's core thread.
///
/// Direct-to-FBO rendering is only eligible when both `wanted` and `applied` match the
/// caller's requested [`Fill`]; any in-flight `set_property_async` update falls back to
/// the offscreen quad until libmpv confirms it via `MPV_EVENT_SET_PROPERTY_REPLY`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MpvFillState {
    wanted: Option<Fill>,
    applied: Option<Fill>,
    generation: u64,
}

impl MpvFillState {
    fn new(software: bool) -> Self {
        let initial = if software { None } else { Some(Fill::Cover) };
        Self { wanted: initial, applied: initial, generation: 0 }
    }

    fn is_ready(&self, fill: Fill) -> bool {
        self.wanted == Some(fill) && self.applied == Some(fill)
    }

    fn is_pending(&self) -> bool {
        self.wanted != self.applied
    }

    /// Records a new fill request and returns a non-zero reply token if libmpv must be updated.
    fn request(&mut self, fill: Fill) -> Option<u64> {
        if self.wanted == Some(fill) {
            return None;
        }
        self.wanted = Some(fill);
        // Clear `applied` so an ABA transition (e.g. Cover -> Stretch -> Cover) cannot treat
        // Cover as ready while the intermediate Stretch command is still in libmpv's queue.
        self.applied = None;
        self.generation = self.generation.wrapping_add(1).max(1);
        Some(self.generation)
    }

    /// Processes an `MPV_EVENT_SET_PROPERTY_REPLY` from libmpv.
    fn on_reply(&mut self, reply_userdata: u64, error: c_int) {
        if reply_userdata != 0 && reply_userdata == self.generation && error >= 0 {
            self.applied = self.wanted;
        }
    }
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
pub(crate) fn clamp_dimensions(width: u32, height: u32, max_width: u32) -> (u32, u32) {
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

/// What the player's announcements of the frame's width and height are marked with.
const WIDTH: u64 = 1;
const HEIGHT: u64 = 2;
/// `MPV_EVENT_SET_PROPERTY_REPLY` (`mpv/client.h`).
const EVENT_SET_PROPERTY_REPLY: c_int = 4;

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

/// Zero-CUDA `libmpv` video backend (OpenGL or `MPV_RENDER_API_TYPE_SW`).
///
/// Always forces `hwdec=no` and `gpu-hwdec-interop=no` so `libmpv` never loads `libcuda.so`
/// or opens a CUDA/NVDEC context.
struct MpvBackend {
    api: &'static Api,
    target: MpvTarget,
    handle: *mut mpv::Handle,
    render: *mut mpv::RenderContext,
    /// Leaked into libmpv's callback for as long as `render` lives.
    signal: *const Signal,
    max_width: u32,
    paused: bool,
    ended: bool,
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
    /// Async `keepaspect`/`panscan` fill state synced with libmpv in GL mode.
    mpv_fill: MpvFillState,
    /// Latched `MPV_RENDER_UPDATE_FRAME` for software streams so deferred backbuffers never drop frames.
    pending_sw_frame: bool,
    /// Output FPS cap used for guarded `vd-lavc-skipframe=nonref` on software streams (`0.0` = uncapped).
    target_fps: f64,
    /// Lifecycle of dynamic `vd-lavc-skipframe=nonref`.
    skipframe_state: SkipFrameState,
    /// Whether `container-fps` has been checked for the current media file.
    skipframe_probed: bool,
}

impl MpvBackend {
    #[allow(clippy::too_many_arguments)]
    fn open_inner(
        gl: Option<&Gl>,
        software: bool,
        path: &Path,
        options: &VideoOptions,
        waker: Option<Waker>,
        start_secs: f64,
        rate: f32,
        paused: bool,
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
            let audio_on = options.audio && options.volume > 0.0;
            let volume = format!("{:.0}", options.volume.clamp(0.0, 100.0));
            let speed = format!("{:.3}", if rate.is_finite() { rate.clamp(0.01, 100.0) } else { 1.0 });
            let start_pos = if start_secs.is_finite() && start_secs > 0.001 {
                Some(format!("{start_secs:.3}"))
            } else {
                None
            };
            let demuxer_bytes = if software { "2MiB" } else { "4MiB" };

            let common: &[(&str, &str)] = &[
                ("vo", "libmpv"),
                // Hardware decoding uses Vulkan Video directly; libmpv stays software-only so
                // CUDA/NVDEC interop is never probed or loaded.
                ("hwdec", MPV_HWDEC),
                ("gpu-hwdec-interop", MPV_GPU_HWDEC_INTEROP),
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
                ("speed", &speed),
                ("pause", if paused { "yes" } else { "no" }),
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
                // Match Fill::Cover on Frame 0 for direct-to-FBO rendering and avoid default tiles.
                ("background", "color"),
                ("background-color", "#FF000000"),
                ("keepaspect", "yes"),
                ("panscan", "1.0"),
            ];
            let sw_settings: &[(&str, &str)] = &[
                // Prefer libswscale's AVX2 fast-bilinear path over zimg: avoids spawning a
                // dedicated zimg worker thread and stays deterministic (no random dithering).
                ("sws-allow-zimg", "no"),
                ("sws-scaler", "fast-bilinear"),
                ("sws-fast", "yes"),
                ("zimg-scaler", "bilinear"),
                ("zimg-scaler-chroma", "bilinear"),
                ("zimg-dither", "no"),
                ("zimg-fast", "yes"),
                ("zimg-threads", "1"),
                // Skip in-loop deblocking only on non-reference B-frames (zero drift on refs).
                ("vd-lavc-skiploopfilter", "nonref"),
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
            if let Some(start) = &start_pos {
                let start_c = text(start)?;
                let _ = (api.set_option_string)(handle, c"start".as_ptr(), start_c.as_ptr());
            }
            let code = (api.initialize)(handle);
            if code < 0 {
                mpv::dismiss(api, handle, ());
                return Err(fail(code, "libmpv did not start"));
            }

            let mut render = std::ptr::null_mut();
            let target = if software {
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
                MpvTarget::Sw { frame: None, last_sw_size: None, gl: gl.cloned(), gl_mirror: None }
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
                MpvTarget::Gl { gl: gl.clone(), target: None }
            };

            let signal = Box::into_raw(Box::new(Signal { fresh: AtomicBool::new(false), waker }));
            (api.render_context_set_update_callback)(render, Some(on_update), signal.cast());
            // The size of a frame is announced, not asked for: see `poll`.
            (api.observe_property)(handle, WIDTH, c"dwidth".as_ptr(), mpv::FORMAT_INT64);
            (api.observe_property)(handle, HEIGHT, c"dheight".as_ptr(), mpv::FORMAT_INT64);

            let mut mpv = Self {
                api,
                target,
                handle,
                render,
                signal,
                max_width: options.max_width,
                paused,
                ended: false,
                restart_at_zero: start_pos.is_some(),
                shown: (None, None),
                copy: None,
                file: None,
                mpv_fill: MpvFillState::new(software),
                pending_sw_frame: false,
                target_fps: 0.0,
                skipframe_state: SkipFrameState::Inactive,
                skipframe_probed: false,
            };
            // Not the file but a tape of it: the end of one copy runs into the start
            // of the next without the player seeking.
            let file = CString::new(mpv.tape(path))
                .map_err(|_| VideoError("a NUL byte in a video's path".to_owned()))?;
            let mut command = [c"loadfile".as_ptr(), file.as_ptr(), std::ptr::null()];
            let code = (api.command)(handle, command.as_mut_ptr());
            if code < 0 {
                return Err(fail(code, &format!("{} did not open", path.display())));
            }
            Ok(mpv)
        }
    }

    fn tape(&mut self, path: &Path) -> Vec<u8> {
        self.file = std::fs::File::open(path).ok();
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

    fn set(&self, name: &CStr, value: &str) {
        self.set_with_reply(name, value, 0);
    }

    fn set_with_reply(&self, name: &CStr, value: &str, reply_userdata: u64) {
        let Ok(value) = CString::new(value) else { return };
        let mut pointer: *const std::ffi::c_char = value.as_ptr();
        // SAFETY: the name and the value are NUL-terminated and live for the call, which
        // copies them; a string property takes a pointer to the string's pointer.
        unsafe {
            (self.api.set_property_async)(
                self.handle,
                reply_userdata,
                name.as_ptr(),
                mpv::FORMAT_STRING,
                (&raw mut pointer).cast(),
            )
        };
    }

    fn is_software(&self) -> bool {
        matches!(self.target, MpvTarget::Sw { .. })
    }

    fn drain_events(&mut self) {
        // SAFETY: the handle is alive; a zero timeout never blocks.
        unsafe {
            loop {
                let event = &*(self.api.wait_event)(self.handle, 0.0);
                match event.event_id {
                    mpv::EVENT_NONE => break,
                    EVENT_SET_PROPERTY_REPLY => {
                        self.mpv_fill.on_reply(event.reply_userdata, event.error);
                    }
                    mpv::EVENT_FILE_LOADED => {
                        if self.restart_at_zero {
                            self.restart_at_zero = false;
                            self.set(c"start", "none");
                        }
                        if self.is_software() {
                            self.skipframe_probed = false;
                            if self.target_fps > 0.0
                                && matches!(self.skipframe_state, SkipFrameState::Inactive)
                            {
                                self.maybe_enable_skipframe();
                            }
                        }
                    }
                    mpv::EVENT_SHUTDOWN => self.ended = true,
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

    fn direct_fill_ready(&self, fill: Fill) -> bool {
        self.mpv_fill.is_ready(fill)
    }

    fn sync_mpv_fill(&mut self, fill: Fill) {
        let Some(token) = self.mpv_fill.request(fill) else {
            return;
        };
        match fill {
            Fill::Cover => {
                self.set_with_reply(c"keepaspect", "yes", 0);
                self.set_with_reply(c"panscan", "1.0", token);
            }
            Fill::Contain => {
                self.set_with_reply(c"keepaspect", "yes", 0);
                self.set_with_reply(c"panscan", "0.0", token);
            }
            Fill::Stretch => {
                self.set_with_reply(c"keepaspect", "no", 0);
                self.set_with_reply(c"panscan", "0.0", token);
            }
        }
    }

    fn set_target_fps(&mut self, max_fps: f64, serial: u64) {
        let max_fps = if max_fps.is_finite() && max_fps > 0.0 { max_fps } else { 0.0 };
        if (max_fps - self.target_fps).abs() < 1e-3 {
            return;
        }
        self.target_fps = max_fps;
        if !self.is_software() {
            return;
        }
        if max_fps == 0.0 {
            if matches!(self.skipframe_state, SkipFrameState::Active { .. }) {
                self.set(c"vd-lavc-skipframe", "default");
            }
            self.skipframe_state = SkipFrameState::Inactive;
            self.skipframe_probed = false;
            return;
        }
        match self.skipframe_state {
            SkipFrameState::Active { .. } => {
                if self.frame_rate().is_some_and(|fps| should_skip_nonref(fps, max_fps)) {
                    self.skipframe_state =
                        SkipFrameState::Active { enabled_at: Instant::now(), verified: false };
                } else {
                    self.set(c"vd-lavc-skipframe", "default");
                    self.skipframe_state = SkipFrameState::Inactive;
                    self.skipframe_probed = false;
                }
            }
            SkipFrameState::Inactive | SkipFrameState::Blocked => {
                self.skipframe_state = SkipFrameState::Inactive;
                self.skipframe_probed = false;
                if serial > 0 {
                    self.maybe_enable_skipframe();
                }
            }
        }
    }

    fn maybe_enable_skipframe(&mut self) {
        if !self.is_software()
            || self.paused
            || self.target_fps <= 0.0
            || !matches!(self.skipframe_state, SkipFrameState::Inactive)
        {
            return;
        }
        let Some(fps) = self.frame_rate() else { return };
        self.skipframe_probed = true;
        if should_skip_nonref(fps, self.target_fps) {
            self.set(c"vd-lavc-skipframe", "nonref");
            self.skipframe_state = SkipFrameState::Active { enabled_at: Instant::now(), verified: false };
        }
    }

    fn check_skipframe_guard(&mut self) {
        if !self.is_software() || self.paused || self.target_fps <= 0.0 {
            return;
        }
        if !self.skipframe_probed && matches!(self.skipframe_state, SkipFrameState::Inactive) {
            self.maybe_enable_skipframe();
            return;
        }
        if let SkipFrameState::Active { enabled_at, verified: false } = self.skipframe_state {
            let elapsed = enabled_at.elapsed();
            if elapsed < Duration::from_secs(1) {
                return;
            }
            if let Some(vf_fps) = self.property_f64(c"estimated-vf-fps").filter(|fps| *fps > 0.0) {
                if skip_nonref_healthy(vf_fps, self.target_fps) {
                    self.skipframe_state = SkipFrameState::Active { enabled_at, verified: true };
                } else {
                    log::debug!(
                        "disabling vd-lavc-skipframe=nonref: estimated-vf-fps {vf_fps:.1} < {:.1}",
                        self.target_fps * 0.8
                    );
                    self.set(c"vd-lavc-skipframe", "default");
                    self.skipframe_state = SkipFrameState::Blocked;
                }
            } else if elapsed >= Duration::from_secs(3) {
                self.set(c"vd-lavc-skipframe", "default");
                self.skipframe_state = SkipFrameState::Blocked;
            }
        }
    }

    /// Returns `(drew, has_new_frame)`.
    fn render_direct_to(
        &mut self,
        to: Option<glow::Framebuffer>,
        size: (u32, u32),
        fill: Fill,
        force: bool,
        serial: u64,
    ) -> (bool, bool) {
        if self.is_software() || size.0 == 0 || size.1 == 0 {
            return (false, false);
        }
        let (Ok(w_i32), Ok(h_i32)) = (c_int::try_from(size.0), c_int::try_from(size.1)) else {
            return (false, false);
        };
        self.drain_events();
        if !self.direct_fill_ready(fill) {
            self.sync_mpv_fill(fill);
            return (false, false);
        }
        // SAFETY: `self.signal` lives until the backend is dropped.
        let fresh = unsafe { (*self.signal).fresh.swap(false, Ordering::AcqRel) };
        let has_update = if fresh {
            // SAFETY: `self.render` is alive.
            unsafe { (self.api.render_context_update)(self.render) & mpv::RENDER_UPDATE_FRAME != 0 }
        } else {
            false
        };
        if !has_update && (!force || serial == 0) {
            return (false, false);
        }
        let MpvTarget::Gl { gl, target } = &mut self.target else { return (false, false) };
        // Drop any stale offscreen target immediately (e.g. after multi-output or zoom ends).
        *target = None;
        // Enforce standard GL defaults per `mpv/render_gl.h:49-59`.
        gl.set_scissor(None);
        gl.set_blend(Blend::None);
        gl.set_depth(Depth::default());
        gl.set_cull(false);
        gl.bind_framebuffer(to, size);
        let mut fbo = mpv::OpenglFbo {
            fbo: to.map_or(0, |f| f.0.get() as c_int),
            w: w_i32,
            h: h_i32,
            internal_format: 0,
        };
        let mut flip: c_int = 1;
        let mut block: c_int = 0;
        let mut params = [
            mpv::RenderParam { kind: mpv::RENDER_PARAM_OPENGL_FBO, data: (&raw mut fbo).cast() },
            mpv::RenderParam { kind: mpv::RENDER_PARAM_FLIP_Y, data: (&raw mut flip).cast() },
            mpv::RenderParam { kind: mpv::RENDER_PARAM_BLOCK_FOR_TARGET_TIME, data: (&raw mut block).cast() },
            mpv::RenderParam { kind: mpv::RENDER_PARAM_INVALID, data: std::ptr::null_mut() },
        ];
        // SAFETY: `self.render` is alive, our GL context is current with `to` bound, and all
        // parameter pointers point at locals that outlive the call.
        let rc = unsafe { (self.api.render_context_render)(self.render, params.as_mut_ptr()) };
        gl.invalidate();
        if rc < 0 {
            log::warn!("direct video render of {}x{} failed: {rc}", size.0, size.1);
            return (false, false);
        }
        if self.shown.0.is_none() || self.shown.1.is_none() {
            self.shown = (self.property_i64(c"dwidth"), self.property_i64(c"dheight"));
        }
        (true, has_update)
    }

    fn prepare_sw(&mut self, force: bool, serial: u64) -> Option<((u32, u32), bool)> {
        if !self.is_software() {
            return None;
        }
        self.drain_events();
        // SAFETY: `self.signal` lives until the backend is dropped.
        let fresh = unsafe { (*self.signal).fresh.swap(false, Ordering::AcqRel) };
        if fresh {
            // SAFETY: `self.render` is alive.
            if unsafe { (self.api.render_context_update)(self.render) & mpv::RENDER_UPDATE_FRAME != 0 } {
                self.pending_sw_frame = true;
            }
        }
        if !self.pending_sw_frame && (!force || serial == 0) {
            return None;
        }
        if self.shown.0.is_none() || self.shown.1.is_none() {
            self.shown = (self.property_i64(c"dwidth"), self.property_i64(c"dheight"));
        }
        let (Some(width), Some(height)) = self.shown else {
            return None;
        };
        if width <= 0 || height <= 0 {
            return None;
        }
        let size = clamp_dimensions(width as u32, height as u32, self.max_width);
        Some((size, self.pending_sw_frame))
    }

    fn render_sw_into(&mut self, dst: &mut [u8], width: u32, height: u32, stride: usize) -> bool {
        if !self.is_software() || width == 0 || height == 0 {
            return false;
        }
        let (Ok(w_i32), Ok(h_i32)) = (c_int::try_from(width), c_int::try_from(height)) else {
            return false;
        };
        let Some(row_bytes) = usize::try_from(width).ok().and_then(|w| w.checked_mul(4)) else {
            return false;
        };
        if stride < row_bytes || !stride.is_multiple_of(4) || !(dst.as_ptr() as usize).is_multiple_of(4) {
            return false;
        }
        let Some(required) = stride.checked_mul(height as usize) else {
            return false;
        };
        if dst.len() < required {
            return false;
        }
        let mut size: [c_int; 2] = [w_i32, h_i32];
        let format = c"bgr0";
        let mut sw_stride: usize = stride;
        let mut block: c_int = 0;
        let mut params = [
            mpv::RenderParam { kind: mpv::RENDER_PARAM_SW_SIZE, data: (&raw mut size).cast() },
            mpv::RenderParam { kind: mpv::RENDER_PARAM_SW_FORMAT, data: format.as_ptr() as *mut c_void },
            mpv::RenderParam { kind: mpv::RENDER_PARAM_SW_STRIDE, data: (&raw mut sw_stride).cast() },
            mpv::RenderParam { kind: mpv::RENDER_PARAM_SW_POINTER, data: dst.as_mut_ptr().cast() },
            mpv::RenderParam { kind: mpv::RENDER_PARAM_BLOCK_FOR_TARGET_TIME, data: (&raw mut block).cast() },
            mpv::RenderParam { kind: mpv::RENDER_PARAM_INVALID, data: std::ptr::null_mut() },
        ];
        // SAFETY: `self.render` is a live SW render context, `dst` is 4-byte-aligned with at
        // least `stride * height` writable bytes and `stride >= width * 4`, and all parameter
        // pointers point to locals that outlive the call.
        let rc = unsafe { (self.api.render_context_render)(self.render, params.as_mut_ptr()) };
        if rc < 0 {
            log::warn!("software video direct render of {width}x{height} failed: {rc}");
            return false;
        }
        self.pending_sw_frame = false;
        if let MpvTarget::Sw { frame, last_sw_size, gl_mirror, .. } = &mut self.target {
            *frame = None;
            *gl_mirror = None;
            *last_sw_size = Some((width, height));
        }
        self.check_skipframe_guard();
        true
    }

    fn poll_or_redraw(&mut self, force: bool, serial: u64) -> bool {
        self.drain_events();
        // SAFETY: the signal lives until the backend is dropped.
        let fresh = unsafe { (*self.signal).fresh.swap(false, Ordering::AcqRel) };
        let mut has_update = if fresh {
            // SAFETY: `self.render` is alive.
            unsafe { (self.api.render_context_update)(self.render) & mpv::RENDER_UPDATE_FRAME != 0 }
        } else {
            false
        };
        if self.is_software() {
            if has_update {
                self.pending_sw_frame = true;
            }
            has_update = self.pending_sw_frame;
        }
        let needs_redraw =
            force && serial > 0 && self.shown.0.is_some() && self.shown.1.is_some() && self.needs_buffer();
        if !has_update && !needs_redraw {
            return false;
        }
        if self.shown.0.is_none() || self.shown.1.is_none() {
            self.shown = (self.property_i64(c"dwidth"), self.property_i64(c"dheight"));
        }
        let (Some(width), Some(height)) = self.shown else {
            return false;
        };
        if width <= 0 || height <= 0 {
            return false;
        }
        let (w, h) = clamp_dimensions(width as u32, height as u32, self.max_width);
        if !self.is_software() && !self.mpv_fill.is_pending() {
            self.sync_mpv_fill(Fill::Stretch);
        }
        match &mut self.target {
            MpvTarget::Gl { gl, target } => {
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
                gl.set_scissor(None);
                gl.set_blend(Blend::None);
                gl.set_depth(Depth::default());
                gl.set_cull(false);
                let mut fbo = mpv::OpenglFbo {
                    fbo: target.framebuffer().0.get() as c_int,
                    w: w as c_int,
                    h: h as c_int,
                    internal_format: 0,
                };
                let mut flip: c_int = 0;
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
                gl.invalidate();
                true
            }
            MpvTarget::Sw { frame, last_sw_size, gl, gl_mirror } => {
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
                    mpv::RenderParam {
                        kind: mpv::RENDER_PARAM_SW_POINTER,
                        data: buf.as_mut_ptr_inner().cast(),
                    },
                    mpv::RenderParam {
                        kind: mpv::RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
                        data: (&raw mut block).cast(),
                    },
                    mpv::RenderParam { kind: mpv::RENDER_PARAM_INVALID, data: std::ptr::null_mut() },
                ];
                // SAFETY: the SW render context is alive, `buf` owns `stride * h` writable
                // 64-byte-aligned bytes, and all parameter pointers outlive the call.
                let rc = unsafe { (self.api.render_context_render)(self.render, params.as_mut_ptr()) };
                if rc < 0 {
                    log::warn!("software video render of {w}x{h} failed: {rc}");
                    return false;
                }
                self.pending_sw_frame = false;
                *last_sw_size = Some((w, h));
                if let Some(gl) = gl.as_ref() {
                    upload_sw_to_gl(gl, gl_mirror, buf, serial + 1);
                }
                self.check_skipframe_guard();
                true
            }
        }
    }

    fn needs_buffer(&self) -> bool {
        let Some((w, h)) = self.target_size() else { return false };
        match &self.target {
            MpvTarget::Gl { target, .. } => target.as_ref().is_none_or(|t| (t.width(), t.height()) != (w, h)),
            MpvTarget::Sw { frame, .. } => frame.as_ref().is_none_or(|f| f.size() != (w, h)),
        }
    }

    fn has_fresh_frame(&self) -> bool {
        // SAFETY: `self.signal` lives until the backend is dropped.
        self.pending_sw_frame || unsafe { (*self.signal).fresh.load(Ordering::Acquire) }
    }

    fn has_frame(&self) -> bool {
        match &self.target {
            MpvTarget::Gl { target, .. } => target.is_some(),
            MpvTarget::Sw { frame, last_sw_size, .. } => frame.is_some() || last_sw_size.is_some(),
        }
    }

    fn texture(&self) -> Option<&Texture> {
        match &self.target {
            MpvTarget::Gl { target, .. } => target.as_ref().map(|t| &t.texture),
            MpvTarget::Sw { gl_mirror, .. } => gl_mirror.as_ref().map(|m| &m.texture),
        }
    }

    fn ensure_gl_texture(&mut self, gl: &Gl, serial: u64) -> Option<&Texture> {
        if matches!(&self.target, MpvTarget::Sw { frame: None, .. }) && serial > 0 {
            let _ = self.poll_or_redraw(true, serial);
        }
        match &mut self.target {
            MpvTarget::Gl { target, .. } => target.as_ref().map(|t| &t.texture),
            MpvTarget::Sw { frame, gl: stored_gl, gl_mirror, .. } => {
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

    fn detach_gl(&mut self) {
        if let MpvTarget::Sw { gl, gl_mirror, .. } = &mut self.target {
            *gl_mirror = None;
            *gl = None;
        }
    }

    fn cpu_frame(&self) -> Option<&CpuFrame> {
        match &self.target {
            MpvTarget::Sw { frame, .. } => frame.as_ref(),
            MpvTarget::Gl { .. } => None,
        }
    }

    fn cpu_bytes(&self) -> u64 {
        match &self.target {
            MpvTarget::Sw { frame: Some(frame), .. } => frame.byte_len() as u64,
            _ => 0,
        }
    }

    fn size(&self) -> Option<(u32, u32)> {
        match &self.target {
            MpvTarget::Gl { target, .. } => target.as_ref().map(|t| (t.width(), t.height())),
            MpvTarget::Sw { frame, last_sw_size, .. } => frame.as_ref().map(CpuFrame::size).or(*last_sw_size),
        }
    }

    fn native_size(&self) -> Option<(u32, u32)> {
        match self.shown {
            (Some(w), Some(h)) if w > 0 && h > 0 => Some((w as u32, h as u32)),
            _ => None,
        }
    }

    fn target_size(&self) -> Option<(u32, u32)> {
        let (w, h) = self.native_size()?;
        Some(clamp_dimensions(w, h, self.max_width))
    }

    fn set_max_width(&mut self, max_width: u32) {
        self.max_width = max_width;
    }

    fn trim_paused(&mut self) -> bool {
        if !self.paused {
            return false;
        }
        match &mut self.target {
            MpvTarget::Gl { target, .. } => target.take().is_some(),
            MpvTarget::Sw { frame, last_sw_size, gl_mirror, .. } => {
                let freed = frame.take().is_some();
                let freed_mirror = gl_mirror.take().is_some();
                *last_sw_size = None;
                freed || freed_mirror
            }
        }
    }

    fn source_width(&self) -> Option<u32> {
        self.property_i64(c"width").filter(|w| *w > 0).map(|w| w as u32)
    }

    fn frame_rate(&self) -> Option<f64> {
        self.property_f64(c"container-fps").filter(|fps| *fps > 0.0)
    }

    fn current_pos(&self) -> f64 {
        tape::within(self.property_f64(c"time-pos").unwrap_or(0.0), self.copy)
    }

    fn switch_to(&mut self, path: &Path) {
        if matches!(self.skipframe_state, SkipFrameState::Active { .. }) {
            self.set(c"vd-lavc-skipframe", "default");
        }
        self.skipframe_state = SkipFrameState::Inactive;
        self.skipframe_probed = false;
        let position = self.current_pos();
        let Ok(file) = CString::new(self.tape(path)) else { return };
        self.set(c"start", &format!("{position:.3}"));
        let mut command = [c"loadfile".as_ptr(), file.as_ptr(), c"replace".as_ptr(), std::ptr::null()];
        // SAFETY: the handle is alive and the strings outlive the call.
        unsafe { (self.api.command)(self.handle, command.as_mut_ptr()) };
        self.restart_at_zero = true;
    }

    fn set_paused(&mut self, paused: bool) {
        if paused != self.paused {
            self.paused = paused;
            self.set(c"pause", if paused { "yes" } else { "no" });
            if !paused {
                match self.skipframe_state {
                    SkipFrameState::Active { verified: false, .. } => {
                        self.skipframe_state =
                            SkipFrameState::Active { enabled_at: Instant::now(), verified: false };
                    }
                    SkipFrameState::Inactive if !self.skipframe_probed && self.target_fps > 0.0 => {
                        self.maybe_enable_skipframe();
                    }
                    _ => {}
                }
            }
        }
    }

    fn set_volume(&self, volume: f32) {
        self.set(c"volume", &format!("{:.0}", volume.clamp(0.0, 100.0)));
    }

    fn set_audio(&self, on: bool) {
        self.set(c"aid", if on { "auto" } else { "no" });
    }

    fn set_speed(&self, speed: f32) {
        self.set(c"speed", &format!("{:.3}", speed.clamp(0.01, 100.0)));
    }
}

impl Drop for MpvBackend {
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
        match &mut self.target {
            MpvTarget::Gl { gl, target } => {
                *target = None;
                gl.invalidate();
            }
            MpvTarget::Sw { frame, gl_mirror, .. } => {
                *frame = None;
                *gl_mirror = None;
            }
        }
    }
}

/// Active decoding backend inside a [`VideoStream`].
enum StreamBackend {
    Mpv(Box<MpvBackend>),
    #[cfg(feature = "vulkan-video")]
    Vulkan(Box<VulkanBackend>),
}

/// One active consumer holding a [`VideoStream`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Holder {
    key: u64,
    paused: bool,
    /// `true` for video wallpapers; `false` for scene video textures (which stay silent).
    heard: bool,
}

/// Computes whether audio decoding should currently be enabled for `holders`.
///
/// While the whole stream is paused (`all_paused == true`), preserves a paused audio
/// companion/track if any heard holder exists so single-output unpause is instant.
/// While the stream is actively running (`all_paused == false`), enables audio only when
/// at least one *unpaused* heard holder exists so a paused video wallpaper never leaks
/// sound when an unpaused silent scene embeds the same video file.
fn effective_audio_enabled(
    holders: &[Holder],
    opened_heard: bool,
    all_paused: bool,
    audio: bool,
    volume: f32,
) -> bool {
    if !audio || !volume.is_finite() || volume <= 0.0 {
        return false;
    }
    if holders.is_empty() {
        return opened_heard;
    }
    if all_paused { holders.iter().any(|h| h.heard) } else { holders.iter().any(|h| h.heard && !h.paused) }
}

/// A playing video and its current frame (zero-copy Vulkan DMA-BUF texture, libmpv GL
/// texture, or 64-byte-aligned CPU `bgr0` buffer).
pub struct VideoStream {
    backend: StreamBackend,
    #[cfg(feature = "vulkan-video")]
    path: PathBuf,
    #[cfg(feature = "vulkan-video")]
    gl: Option<Gl>,
    #[cfg(feature = "vulkan-video")]
    waker: Option<Waker>,
    #[cfg(feature = "vulkan-video")]
    options: VideoOptions,
    /// Who holds the stream, whether each wants it paused, and whether each wants audio.
    holders: Vec<Holder>,
    /// Whether this stream was opened for an audible holder before its first `join*`.
    opened_heard: bool,
    paused: bool,
    audio: bool,
    volume: f32,
    #[cfg(feature = "vulkan-video")]
    rate: f32,
    #[cfg(feature = "vulkan-video")]
    max_width: u32,
    #[cfg(feature = "vulkan-video")]
    target_fps: f64,
    /// Counts the frames rendered so far; never resets across backend swaps.
    serial: u64,
    #[cfg(feature = "vulkan-video")]
    vk_pool: Option<Rc<RefCell<VulkanDevicePool>>>,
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
        #[cfg(feature = "vulkan-video")]
        let vk_pool = Rc::new(RefCell::new(VulkanDevicePool::new()));
        Self::open_with_hub(
            gl,
            path,
            options,
            waker,
            options.audio,
            #[cfg(feature = "vulkan-video")]
            &vk_pool,
        )
    }

    pub(crate) fn open_with_hub(
        gl: &Gl,
        path: &Path,
        options: &VideoOptions,
        waker: Option<Waker>,
        heard: bool,
        #[cfg(feature = "vulkan-video")] vk_pool: &Rc<RefCell<VulkanDevicePool>>,
    ) -> Result<Self, VideoError> {
        let software = is_software_gl(gl);
        let initial_audio = options.audio && options.volume > 0.0 && heard;
        let effective_opts = VideoOptions { audio: initial_audio, ..options.clone() };

        #[cfg(feature = "vulkan-video")]
        let mut backend: Option<StreamBackend> = None;
        #[cfg(feature = "vulkan-video")]
        if !software && effective_opts.hardware_decode {
            match VulkanBackend::open(gl, vk_pool, path, &effective_opts, waker.clone(), 0.0, 1.0, false) {
                Ok(vk) => backend = Some(StreamBackend::Vulkan(Box::new(vk))),
                Err(reason) => {
                    log::debug!(
                        "vulkan video unavailable for {} ({reason}); using software decode",
                        path.display()
                    );
                }
            }
        }

        let backend = {
            #[cfg(feature = "vulkan-video")]
            {
                match backend {
                    Some(vk) => vk,
                    None => StreamBackend::Mpv(Box::new(MpvBackend::open_inner(
                        Some(gl),
                        software,
                        path,
                        &effective_opts,
                        waker.clone(),
                        0.0,
                        1.0,
                        false,
                    )?)),
                }
            }
            #[cfg(not(feature = "vulkan-video"))]
            {
                StreamBackend::Mpv(Box::new(MpvBackend::open_inner(
                    Some(gl),
                    software,
                    path,
                    &effective_opts,
                    waker.clone(),
                    0.0,
                    1.0,
                    false,
                )?))
            }
        };

        Ok(Self {
            backend,
            #[cfg(feature = "vulkan-video")]
            path: path.to_owned(),
            #[cfg(feature = "vulkan-video")]
            gl: Some(gl.clone()),
            #[cfg(feature = "vulkan-video")]
            waker,
            #[cfg(feature = "vulkan-video")]
            options: effective_opts,
            holders: Vec::new(),
            opened_heard: heard,
            paused: false,
            audio: initial_audio,
            volume: options.volume.clamp(0.0, 100.0),
            #[cfg(feature = "vulkan-video")]
            rate: 1.0,
            #[cfg(feature = "vulkan-video")]
            max_width: options.max_width,
            #[cfg(feature = "vulkan-video")]
            target_fps: 0.0,
            serial: 0,
            #[cfg(feature = "vulkan-video")]
            vk_pool: Some(vk_pool.clone()),
        })
    }

    /// Starts playing `path` in a loop with `MPV_RENDER_API_TYPE_SW` directly into
    /// CPU memory (`bgr0` / `WL_SHM_FORMAT_XRGB8888`), creating no OpenGL or EGL context.
    pub fn open_sw(path: &Path, options: &VideoOptions, waker: Option<Waker>) -> Result<Self, VideoError> {
        let mpv = MpvBackend::open_inner(None, true, path, options, waker.clone(), 0.0, 1.0, false)?;
        Ok(Self {
            backend: StreamBackend::Mpv(Box::new(mpv)),
            #[cfg(feature = "vulkan-video")]
            path: path.to_owned(),
            #[cfg(feature = "vulkan-video")]
            gl: None,
            #[cfg(feature = "vulkan-video")]
            waker,
            #[cfg(feature = "vulkan-video")]
            options: options.clone(),
            holders: Vec::new(),
            opened_heard: options.audio,
            paused: false,
            audio: options.audio && options.volume > 0.0,
            volume: options.volume.clamp(0.0, 100.0),
            #[cfg(feature = "vulkan-video")]
            rate: 1.0,
            #[cfg(feature = "vulkan-video")]
            max_width: options.max_width,
            #[cfg(feature = "vulkan-video")]
            target_fps: 0.0,
            serial: 0,
            #[cfg(feature = "vulkan-video")]
            vk_pool: None,
        })
    }

    /// Whether this stream uses libmpv's software (`MPV_RENDER_API_TYPE_SW`) backend.
    pub fn is_software(&self) -> bool {
        matches!(&self.backend, StreamBackend::Mpv(mpv) if mpv.is_software())
    }

    /// Whether this stream currently decodes on the GPU via Vulkan Video.
    pub fn is_hardware(&self) -> bool {
        #[cfg(feature = "vulkan-video")]
        {
            matches!(self.backend, StreamBackend::Vulkan(_))
        }
        #[cfg(not(feature = "vulkan-video"))]
        {
            false
        }
    }

    /// Whether direct-to-FBO libmpv rendering applies to this stream.
    ///
    /// Vulkan Video already exposes a zero-copy `GL_TEXTURE_2D` backed by DMA-BUF, so
    /// single-output drawing uses the standard quad path with zero intermediate FBO.
    pub(crate) fn supports_direct_render(&self) -> bool {
        matches!(&self.backend, StreamBackend::Mpv(mpv) if !mpv.is_software())
    }

    /// Whether any active holder wants this stream's soundtrack heard.
    pub(crate) fn has_heard_holders(&self) -> bool {
        if self.holders.is_empty() {
            self.opened_heard
        } else {
            self.holders.iter().any(|holder| holder.heard)
        }
    }

    #[cfg(feature = "vulkan-video")]
    fn current_options(&self) -> VideoOptions {
        VideoOptions {
            hardware_decode: self.options.hardware_decode,
            max_width: self.max_width,
            audio: effective_audio_enabled(
                &self.holders,
                self.opened_heard,
                self.paused,
                self.audio,
                self.volume,
            ),
            volume: self.volume,
            decode_threads: self.options.decode_threads,
        }
    }

    #[cfg(feature = "vulkan-video")]
    fn fallback_vulkan_to_mpv(&mut self, reason: &str) -> bool {
        let start_secs = match &self.backend {
            StreamBackend::Vulkan(vk) => vk.current_pos(),
            StreamBackend::Mpv(_) => return false,
        };
        let Some(gl) = self.gl.clone() else {
            if let StreamBackend::Vulkan(vk) = &mut self.backend {
                vk.mark_ended();
            }
            return false;
        };
        let opts = self.current_options();
        log::info!("vulkan video falling back to software decode for {} ({reason})", self.path.display());
        match MpvBackend::open_inner(
            Some(&gl),
            is_software_gl(&gl),
            &self.path,
            &opts,
            self.waker.clone(),
            start_secs,
            self.rate,
            self.paused,
        ) {
            Ok(mut mpv) => {
                if self.target_fps > 0.0 {
                    mpv.set_target_fps(self.target_fps, self.serial);
                }
                // Replacing `self.backend` drops `VulkanBackend`, running
                // `release_for_device_destroy` and destroying idle VkDevice+VkInstance.
                self.backend = StreamBackend::Mpv(Box::new(mpv));
                true
            }
            Err(error) => {
                log::warn!("software fallback for {} failed: {error}", self.path.display());
                // Mark the stream ended and tear down the failed Vulkan session so
                // `poll_all()` / `Wallpaper::failure()` never spin forever.
                if let StreamBackend::Vulkan(vk) = &mut self.backend {
                    vk.mark_ended();
                }
                false
            }
        }
    }

    /// Switches this GPU stream live between Vulkan Video and zero-CUDA software decode.
    ///
    /// Returns `true` if the stream is now using hardware decode.
    pub(crate) fn set_hardware_decode(&mut self, enable: bool) -> bool {
        #[cfg(feature = "vulkan-video")]
        {
            self.options.hardware_decode = enable;
        }
        #[cfg(not(feature = "vulkan-video"))]
        let _ = enable;
        if self.is_software() {
            return false;
        }
        #[cfg(feature = "vulkan-video")]
        {
            let Some(gl) = self.gl.clone() else { return false };
            if enable {
                if matches!(self.backend, StreamBackend::Vulkan(_)) {
                    return true;
                }
                let Some(vk_pool) = self.vk_pool.clone() else { return false };
                let pos = match &self.backend {
                    StreamBackend::Mpv(mpv) => mpv.current_pos(),
                    StreamBackend::Vulkan(vk) => vk.current_pos(),
                };
                let opts = self.current_options();
                match VulkanBackend::open(
                    &gl,
                    &vk_pool,
                    &self.path,
                    &opts,
                    self.waker.clone(),
                    pos,
                    self.rate,
                    self.paused,
                ) {
                    Ok(vk) => {
                        self.backend = StreamBackend::Vulkan(Box::new(vk));
                        return true;
                    }
                    Err(reason) => {
                        log::debug!(
                            "live vulkan video switch skipped for {} ({reason})",
                            self.path.display()
                        );
                        return false;
                    }
                }
            } else if matches!(self.backend, StreamBackend::Vulkan(_)) {
                let _ = self.fallback_vulkan_to_mpv("hardware decode disabled");
            }
        }
        self.is_hardware()
    }

    /// Reads all queued backend events without blocking so queues stay empty while paused.
    pub fn drain_events(&mut self) {
        #[cfg(feature = "vulkan-video")]
        let fallback = match &mut self.backend {
            StreamBackend::Mpv(mpv) => {
                mpv.drain_events();
                None
            }
            StreamBackend::Vulkan(vk) => {
                vk.drain_events();
                vk.take_fallback_reason()
            }
        };
        #[cfg(feature = "vulkan-video")]
        if let Some(reason) = fallback {
            let _ = self.fallback_vulkan_to_mpv(&reason);
        }
        #[cfg(not(feature = "vulkan-video"))]
        match &mut self.backend {
            StreamBackend::Mpv(mpv) => mpv.drain_events(),
        }
    }

    pub(crate) fn direct_fill_ready(&self, fill: Fill) -> bool {
        match &self.backend {
            StreamBackend::Mpv(mpv) => mpv.direct_fill_ready(fill),
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(_) => false,
        }
    }

    pub(crate) fn sync_mpv_fill(&mut self, fill: Fill) {
        match &mut self.backend {
            StreamBackend::Mpv(mpv) => mpv.sync_mpv_fill(fill),
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(_) => {}
        }
    }

    /// Sets the output FPS cap used to opportunistically drop non-reference B-frames
    /// (`vd-lavc-skipframe=nonref`) on high-FPS software streams (`0.0` = uncapped).
    pub fn set_target_fps(&mut self, max_fps: f64) {
        let max_fps = if max_fps.is_finite() && max_fps > 0.0 { max_fps } else { 0.0 };
        #[cfg(feature = "vulkan-video")]
        {
            self.target_fps = max_fps;
        }
        match &mut self.backend {
            StreamBackend::Mpv(mpv) => mpv.set_target_fps(max_fps, self.serial),
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(_) => {}
        }
    }

    /// Renders directly into `to` (`None` for the default framebuffer) with `FLIP_Y = 1`,
    /// avoiding an intermediate offscreen [`Target`] for single-output libmpv GL video without
    /// custom zoom/shift framing.
    pub fn render_direct_to(
        &mut self,
        to: Option<glow::Framebuffer>,
        size: (u32, u32),
        fill: Fill,
        force: bool,
    ) -> bool {
        match &mut self.backend {
            StreamBackend::Mpv(mpv) => {
                let (drew, updated) = mpv.render_direct_to(to, size, fill, force, self.serial);
                if drew && updated {
                    self.serial += 1;
                }
                drew
            }
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(_) => false,
        }
    }

    /// Polls a software stream for an available frame without allocating a [`CpuFrame`].
    pub fn prepare_sw(&mut self, force: bool) -> Option<((u32, u32), bool)> {
        match &mut self.backend {
            StreamBackend::Mpv(mpv) => mpv.prepare_sw(force, self.serial),
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(_) => None,
        }
    }

    /// Renders the current software video frame (`bgr0`) directly into `dst` (e.g. a
    /// 64-byte-aligned `wl_shm` backbuffer), eliminating an intermediate [`CpuFrame`].
    pub fn render_sw_into(&mut self, dst: &mut [u8], width: u32, height: u32, stride: usize) -> bool {
        match &mut self.backend {
            StreamBackend::Mpv(mpv) => {
                let ok = mpv.render_sw_into(dst, width, height, stride);
                if ok {
                    self.serial += 1;
                }
                ok
            }
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(_) => false,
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
        match &mut self.backend {
            StreamBackend::Mpv(mpv) => {
                if mpv.poll_or_redraw(force, self.serial) {
                    self.serial += 1;
                    true
                } else {
                    false
                }
            }
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(vk) => {
                let updated = vk.poll_or_redraw(force);
                if let Some(reason) = vk.take_fallback_reason() {
                    if self.fallback_vulkan_to_mpv(&reason) {
                        return self.poll_or_redraw(force);
                    }
                    return false;
                }
                if updated {
                    self.serial += 1;
                    true
                } else {
                    false
                }
            }
        }
    }

    /// How many frames have been drawn so far: holders compare it to know a new one came.
    pub fn serial(&self) -> u64 {
        self.serial
    }

    /// Number of active holders sharing this stream.
    pub fn holder_count(&self) -> usize {
        self.holders.len()
    }

    /// Whether the decoder has announced a new frame that has not yet been rendered.
    pub fn has_fresh_frame(&self) -> bool {
        match &self.backend {
            StreamBackend::Mpv(mpv) => mpv.has_fresh_frame(),
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(vk) => vk.has_fresh_frame(),
        }
    }

    /// Whether a frame is currently held in memory (GPU texture or CPU buffer).
    pub fn has_frame(&self) -> bool {
        match &self.backend {
            StreamBackend::Mpv(mpv) => mpv.has_frame(),
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(vk) => vk.has_frame(),
        }
    }

    /// The current frame as a GPU texture, once there is one.
    pub fn texture(&self) -> Option<&Texture> {
        match &self.backend {
            StreamBackend::Mpv(mpv) => mpv.texture(),
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(vk) => vk.texture(),
        }
    }

    /// Whether this stream is backed by an active Vulkan Video decoder capable of
    /// zero-GL direct `zwp_linux_dmabuf_v1` presentation.
    pub fn has_vulkan_dmabuf(&self) -> bool {
        #[cfg(feature = "vulkan-video")]
        {
            matches!(&self.backend, StreamBackend::Vulkan(vk) if !vk.ended())
        }
        #[cfg(not(feature = "vulkan-video"))]
        {
            false
        }
    }

    /// Polls the Vulkan Video worker for a newer zero-copy DMA-BUF frame (or borrows the
    /// current frame on `force_redraw` or multi-monitor fanout) WITHOUT importing into
    /// OpenGL's `DmaBufTextureCache`.
    ///
    /// Each returned [`DirectDmaBuf`] increments the active direct refcount on its
    /// `token`; the caller must pair every `Some(buf)` with [`release_direct_token`](Self::release_direct_token).
    /// Returns `None` if non-Vulkan, no frame is ready yet, or Vulkan fell back to software.
    pub fn poll_direct_dmabuf(&mut self, force_redraw: bool) -> Option<DirectDmaBuf> {
        self.poll_direct_dmabuf_inner(force_redraw, None)
    }

    pub(crate) fn poll_direct_dmabuf_for_instance(
        &mut self,
        force_redraw: bool,
        seen: u64,
    ) -> Option<DirectDmaBuf> {
        self.poll_direct_dmabuf_inner(force_redraw, Some(seen))
    }

    fn poll_direct_dmabuf_inner(&mut self, force_redraw: bool, seen: Option<u64>) -> Option<DirectDmaBuf> {
        #[cfg(feature = "vulkan-video")]
        {
            let StreamBackend::Vulkan(vk) = &mut self.backend else {
                return None;
            };
            let updated = vk.poll_worker_only(force_redraw);
            if let Some(reason) = vk.take_fallback_reason() {
                let _ = self.fallback_vulkan_to_mpv(&reason);
                return None;
            }
            if updated {
                self.serial += 1;
            }
            if let Some(prev_seen) = seen
                && self.serial == prev_seen
                && !force_redraw
            {
                return None;
            }
            match &mut self.backend {
                StreamBackend::Vulkan(vk) => vk.acquire_current_direct(),
                StreamBackend::Mpv(_) => None,
            }
        }
        #[cfg(not(feature = "vulkan-video"))]
        {
            let _ = (force_redraw, seen);
            None
        }
    }

    /// Decrements the direct-presentation refcount for `token`, returning the underlying
    /// `OutputRing` buffer to the Vulkan decode worker once no Wayland output, current
    /// slot, or in-flight GL draw still references it.
    pub fn release_direct_token(&mut self, token: u64) {
        #[cfg(feature = "vulkan-video")]
        if let StreamBackend::Vulkan(vk) = &mut self.backend {
            vk.release_direct_token(token);
        }
        #[cfg(not(feature = "vulkan-video"))]
        let _ = token;
    }

    /// Prepares a Vulkan Video stream transitioning from direct Wayland DMA-BUF
    /// presentation back to OpenGL rendering (for `look`, `Ghost` fades, shaders, or
    /// modifier fallback) so the next GL `draw()` seamlessly imports into `DmaBufTextureCache`.
    pub fn flush_direct_to_gl(&mut self) {
        #[cfg(feature = "vulkan-video")]
        if let StreamBackend::Vulkan(vk) = &mut self.backend {
            vk.flush_direct_to_gl();
        }
    }

    /// Drains destroyed `OutputRing` DMA-BUF `buffer_id`s so Wayland's `DmabufBufferCache`
    /// can promptly destroy orphaned `wl_buffer`s without pinning freed BOs in VRAM.
    pub fn take_evicted_dmabuf_ids(&mut self) -> Vec<u64> {
        #[cfg(feature = "vulkan-video")]
        {
            match &mut self.backend {
                StreamBackend::Vulkan(vk) => vk.take_evicted_dmabuf_ids(),
                StreamBackend::Mpv(_) => Vec::new(),
            }
        }
        #[cfg(not(feature = "vulkan-video"))]
        {
            Vec::new()
        }
    }

    /// Whether a GPU texture is currently resident for OpenGL drawing (read-only;
    /// unlike [`texture`](Self::texture), does not mark the current frame as sampled).
    pub fn has_gl_texture(&self) -> bool {
        match &self.backend {
            StreamBackend::Mpv(mpv) => mpv.texture().is_some(),
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(vk) => vk.has_gl_texture(),
        }
    }

    /// Records a non-blocking `GLsync` fence after an OpenGL draw sampled this stream's
    /// current DMA-BUF texture, ensuring the 2-slot `OutputRing` waits for GPU completion.
    pub(crate) fn mark_gl_drawn(&mut self) {
        #[cfg(feature = "vulkan-video")]
        if let StreamBackend::Vulkan(vk) = &mut self.backend {
            vk.mark_gl_drawn();
        }
    }

    /// Ensures the current frame is available as a texture on `gl` and returns it.
    pub fn ensure_gl_texture(&mut self, gl: &Gl) -> Option<&Texture> {
        #[cfg(feature = "vulkan-video")]
        if matches!(&self.backend, StreamBackend::Vulkan(vk) if !vk.has_gl_texture()) && self.serial > 0 {
            let _ = self.poll_or_redraw(true);
        }
        let serial = self.serial;
        match &mut self.backend {
            StreamBackend::Mpv(mpv) => mpv.ensure_gl_texture(gl, serial),
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(vk) => vk.texture(),
        }
    }

    /// Detaches any lazily attached GL context and mirror texture from a software stream.
    pub fn detach_gl(&mut self) {
        match &mut self.backend {
            StreamBackend::Mpv(mpv) => mpv.detach_gl(),
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(_) => {}
        }
    }

    /// The current CPU `bgr0` frame, for software-rendered streams.
    pub fn cpu_frame(&self) -> Option<&CpuFrame> {
        match &self.backend {
            StreamBackend::Mpv(mpv) => mpv.cpu_frame(),
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(_) => None,
        }
    }

    /// Bytes currently held in CPU frame memory for this stream.
    pub fn cpu_bytes(&self) -> u64 {
        match &self.backend {
            StreamBackend::Mpv(mpv) => mpv.cpu_bytes(),
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(_) => 0,
        }
    }

    /// The size frames are currently stored at; `None` before the first frame or while trimmed.
    pub fn size(&self) -> Option<(u32, u32)> {
        match &self.backend {
            StreamBackend::Mpv(mpv) => mpv.size(),
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(vk) => vk.size(),
        }
    }

    /// The video's announced display dimensions (`dwidth`, `dheight`), before `max_width` capping.
    pub fn native_size(&self) -> Option<(u32, u32)> {
        match &self.backend {
            StreamBackend::Mpv(mpv) => mpv.native_size(),
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(vk) => vk.native_size(),
        }
    }

    /// The rendered frame dimensions after applying `max_width` to [`native_size`](Self::native_size).
    pub fn target_size(&self) -> Option<(u32, u32)> {
        match &self.backend {
            StreamBackend::Mpv(mpv) => mpv.target_size(),
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(vk) => vk.target_size(),
        }
    }

    /// Updates the maximum frame width; takes effect on the next frame or forced redraw.
    pub fn set_max_width(&mut self, max_width: u32) {
        #[cfg(feature = "vulkan-video")]
        {
            self.max_width = max_width;
        }
        match &mut self.backend {
            StreamBackend::Mpv(mpv) => mpv.set_max_width(max_width),
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(vk) => vk.set_max_width(max_width),
        }
    }

    /// Whether the file stopped and will not play again (it could not be read).
    pub fn ended(&self) -> bool {
        match &self.backend {
            StreamBackend::Mpv(mpv) => mpv.ended,
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(vk) => vk.ended(),
        }
    }

    /// Whether all holders currently want this stream paused.
    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// Frees this stream's rendered frame buffers (and Vulkan Video session/DPB/runtime
    /// when idle) while paused. Returns `true` if memory was freed.
    pub fn trim_paused(&mut self) -> bool {
        if !self.paused {
            return false;
        }
        match &mut self.backend {
            StreamBackend::Mpv(mpv) => mpv.trim_paused(),
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(vk) => vk.trim_paused(),
        }
    }

    /// The width of the video as stored in its file, when known.
    pub fn source_width(&self) -> Option<u32> {
        match &self.backend {
            StreamBackend::Mpv(mpv) => mpv.source_width(),
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(vk) => vk.source_width(),
        }
    }

    /// Carries on from the same moment in another file: a cheaper copy of the same video.
    ///
    /// When `hardware_decode` is enabled on a GPU stream, attempts to upgrade a fallback
    /// `Mpv` stream into `Vulkan` if the transcoded copy now fits hardware capabilities.
    pub fn switch_to(&mut self, path: &Path) {
        #[cfg(feature = "vulkan-video")]
        {
            self.path = path.to_owned();
        }
        #[cfg(feature = "vulkan-video")]
        if !self.is_software()
            && self.options.hardware_decode
            && let (Some(gl), Some(vk_pool)) = (self.gl.clone(), self.vk_pool.clone())
        {
            let pos = match &self.backend {
                StreamBackend::Mpv(mpv) => mpv.current_pos(),
                StreamBackend::Vulkan(vk) => vk.current_pos(),
            };
            let opts = self.current_options();
            match VulkanBackend::open(
                &gl,
                &vk_pool,
                path,
                &opts,
                self.waker.clone(),
                pos,
                self.rate,
                self.paused,
            ) {
                Ok(vk) => {
                    self.backend = StreamBackend::Vulkan(Box::new(vk));
                    return;
                }
                Err(reason) => {
                    log::debug!("vulkan video switch_to {} skipped ({reason})", path.display());
                    if matches!(self.backend, StreamBackend::Vulkan(_)) {
                        let _ = self.fallback_vulkan_to_mpv(&reason);
                        return;
                    }
                }
            }
        }
        match &mut self.backend {
            StreamBackend::Mpv(mpv) => mpv.switch_to(path),
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(_) => {}
        }
    }

    /// The video's frame rate, when known.
    pub fn frame_rate(&self) -> Option<f64> {
        match &self.backend {
            StreamBackend::Mpv(mpv) => mpv.frame_rate(),
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(vk) => vk.frame_rate(),
        }
    }

    /// Registers a silent holder (e.g. a scene video texture) and returns its key.
    pub fn join(&mut self) -> u64 {
        self.join_with(false)
    }

    /// Registers an audible holder (a video wallpaper) and returns its key.
    pub(crate) fn join_heard(&mut self) -> u64 {
        self.join_with(true)
    }

    fn join_with(&mut self, heard: bool) -> u64 {
        let key = self.holders.iter().map(|h| h.key + 1).max().unwrap_or(1);
        self.holders.push(Holder { key, paused: false, heard });
        self.apply_pause();
        self.apply_audio();
        key
    }

    /// Removes a holder, pausing or silencing the stream if no matching holders remain.
    pub fn leave(&mut self, key: u64) {
        self.holders.retain(|h| h.key != key);
        self.apply_pause();
        if !self.has_heard_holders() && self.audio {
            self.audio = false;
        }
        self.apply_audio();
    }

    /// Says whether one holder wants the video paused. It pauses only when all do:
    /// freezing one output must not freeze the video on another.
    pub fn hold_paused(&mut self, key: u64, paused: bool) {
        if let Some(holder) = self.holders.iter_mut().find(|h| h.key == key) {
            holder.paused = paused;
        }
        self.apply_pause();
        self.apply_audio();
    }

    fn apply_pause(&mut self) {
        let paused = !self.holders.is_empty() && self.holders.iter().all(|h| h.paused);
        if paused != self.paused {
            self.paused = paused;
            match &mut self.backend {
                StreamBackend::Mpv(mpv) => mpv.set_paused(paused),
                #[cfg(feature = "vulkan-video")]
                StreamBackend::Vulkan(vk) => vk.set_paused(paused),
            }
        }
    }

    fn apply_audio(&mut self) {
        let on =
            effective_audio_enabled(&self.holders, self.opened_heard, self.paused, self.audio, self.volume);
        match &mut self.backend {
            StreamBackend::Mpv(mpv) => mpv.set_audio(on),
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(vk) => vk.set_audio(on),
        }
    }

    /// Sets the volume, 0 to 100.
    pub fn set_volume(&mut self, volume: f32) {
        let clamped = if volume.is_finite() { volume.clamp(0.0, 100.0) } else { 0.0 };
        self.volume = clamped;
        match &mut self.backend {
            StreamBackend::Mpv(mpv) => mpv.set_volume(clamped),
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(vk) => vk.set_volume(clamped),
        }
        self.apply_audio();
    }

    /// Switches the sound track on or off. Off, it is not decoded at all.
    pub fn set_audio(&mut self, on: bool) {
        self.audio = on && self.has_heard_holders();
        self.apply_audio();
    }

    /// Plays faster or slower; 1 is normal.
    pub fn set_speed(&mut self, speed: f32) {
        let clamped = if speed.is_finite() { speed.clamp(0.01, 100.0) } else { 1.0 };
        #[cfg(feature = "vulkan-video")]
        {
            self.rate = clamped;
        }
        match &mut self.backend {
            StreamBackend::Mpv(mpv) => mpv.set_speed(clamped),
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(vk) => vk.set_speed(clamped),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mpv_backend_forces_zero_cuda_settings() {
        assert_eq!(MPV_HWDEC, "no");
        assert_eq!(MPV_GPU_HWDEC_INTEROP, "no");
    }

    #[test]
    fn shared_video_silences_audio_when_heard_holder_pauses_under_active_scene() {
        let video_active = Holder { key: 1, paused: false, heard: true };
        let video_paused = Holder { key: 1, paused: true, heard: true };
        let scene_active = Holder { key: 2, paused: false, heard: false };
        let scene_paused = Holder { key: 2, paused: true, heard: false };

        // Video monitor + scene both playing -> audio stays on.
        assert!(effective_audio_enabled(&[video_active, scene_active], true, false, true, 50.0));
        // Video monitor paused while silent scene keeps stream running -> audio MUST silence.
        assert!(!effective_audio_enabled(&[video_paused, scene_active], true, false, true, 50.0));
        // Single-output video monitor paused (whole stream paused) -> keep paused companion alive.
        assert!(effective_audio_enabled(&[video_paused], true, true, true, 50.0));
        // Both video monitor and scene paused (whole stream paused) -> keep paused companion alive.
        assert!(effective_audio_enabled(&[video_paused, scene_paused], true, true, true, 50.0));
        // Scene-only -> always silent.
        assert!(!effective_audio_enabled(&[scene_active], false, false, true, 50.0));
        // Muted or zero volume -> always silent.
        assert!(!effective_audio_enabled(&[video_active], true, false, false, 50.0));
        assert!(!effective_audio_enabled(&[video_active], true, false, true, 0.0));
    }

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

    #[test]
    fn skipframe_policy_guards_high_fps_and_health() {
        assert!(should_skip_nonref(59.94, 30.0));
        assert!(should_skip_nonref(60.0, 30.0));
        assert!(should_skip_nonref(48.0, 24.0));
        assert!(should_skip_nonref(120.0, 60.0));
        // <= 30.5 fps floor: never drop nonref frames on standard 24/30 fps videos at low caps.
        assert!(!should_skip_nonref(30.0, 15.0));
        assert!(!should_skip_nonref(24.0, 12.0));
        assert!(!should_skip_nonref(30.5, 15.0));
        assert!(!should_skip_nonref(30.0, 30.0));
        assert!(!should_skip_nonref(50.0, 30.0));
        assert!(!should_skip_nonref(60.0, 0.0));
        assert!(!should_skip_nonref(60.0, f64::NAN));
        assert!(!should_skip_nonref(f64::NAN, 30.0));

        assert!(skip_nonref_healthy(30.0, 30.0));
        assert!(skip_nonref_healthy(24.0, 30.0));
        assert!(!skip_nonref_healthy(23.9, 30.0));
        assert!(!skip_nonref_healthy(f64::NAN, 30.0));
    }

    #[test]
    fn mpv_fill_state_waits_for_matching_async_reply() {
        let mut state = MpvFillState::new(false);
        assert!(state.is_ready(Fill::Cover));
        assert!(!state.is_ready(Fill::Contain));
        assert!(!state.is_pending());

        // Requesting Stretch (e.g. from poll_all) immediately marks Cover not ready.
        let tok1 = state.request(Fill::Stretch).expect("first transition token");
        assert!(state.is_pending());
        assert!(!state.is_ready(Fill::Cover));
        assert!(!state.is_ready(Fill::Stretch));
        assert_eq!(state.request(Fill::Stretch), None);

        // Requesting Cover while Stretch is still in flight supersedes tok1.
        let tok2 = state.request(Fill::Cover).expect("second transition token");
        assert_ne!(tok1, tok2);
        // Stale reply for tok1 must not mark Cover applied.
        state.on_reply(tok1, 0);
        assert!(!state.is_ready(Fill::Cover));
        // Error reply for tok2 must not mark Cover applied.
        state.on_reply(tok2, -1);
        assert!(!state.is_ready(Fill::Cover));
        // Success reply for tok2 confirms Cover.
        state.on_reply(tok2, 0);
        assert!(state.is_ready(Fill::Cover));
        assert!(!state.is_pending());
    }

    #[test]
    fn software_stream_zero_copy_prepare_latch_and_render() {
        let Some(video_path) = crate::locate::steam_libraries().into_iter().find_map(|lib| {
            let workshop = lib.join("steamapps/workshop/content/431960");
            std::fs::read_dir(workshop).ok()?.flatten().find_map(|entry| {
                std::fs::read_dir(entry.path()).ok()?.flatten().find_map(|f| {
                    let p = f.path();
                    matches!(p.extension().and_then(|e| e.to_str()), Some("mp4" | "webm")).then_some(p)
                })
            })
        }) else {
            return;
        };

        let opts = VideoOptions { max_width: 320, decode_threads: 2, ..VideoOptions::default() };
        let Ok(mut stream) = VideoStream::open_sw(&video_path, &opts, None) else { return };
        assert!(stream.is_software());
        assert!(!stream.is_hardware());
        assert_eq!(stream.holder_count(), 0);
        let key = stream.join();
        assert_eq!(stream.holder_count(), 1);
        assert!(!stream.has_heard_holders());

        // Adding a heard holder enables audio eligibility; removing it revokes audio immediately.
        let heard_key = stream.join_heard();
        assert!(stream.has_heard_holders());
        stream.set_volume(50.0);
        stream.set_audio(true);
        assert!(stream.audio);
        stream.leave(heard_key);
        assert!(!stream.has_heard_holders());
        assert!(!stream.audio, "dropping the last heard holder must silence the shared stream");

        // Wait up to 3s for Frame 0 decode via SW backend (0 GL/GPU).
        let deadline = Instant::now() + Duration::from_secs(3);
        let (w, h) = loop {
            if let Some((size, is_new)) = stream.prepare_sw(false) {
                assert!(is_new);
                break size;
            }
            if stream.ended() || Instant::now() >= deadline {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(w > 0 && w <= 320 && h > 0);

        // Calling prepare_sw again before rendering keeps the update latched.
        assert!(stream.has_fresh_frame());
        assert_eq!(stream.prepare_sw(false), Some(((w, h), true)));

        // Invalid render_sw_into calls fail cleanly without clearing the latch.
        let mut tiny = [0u8; 8];
        assert!(!stream.render_sw_into(&mut tiny, w, h, 4));
        assert!(stream.has_fresh_frame());

        // Direct zero-copy render into a 64-byte-aligned buffer leaves CpuFrame unallocated.
        let stride = CpuFrame::aligned_stride(w).expect("stride");
        let mut frame = CpuFrame::new(w, h).expect("aligned staging");
        let dst = unsafe {
            // SAFETY: `frame` owns `frame.byte_len()` writable bytes.
            std::slice::from_raw_parts_mut(frame.as_mut_ptr(), frame.byte_len())
        };
        assert!(stream.render_sw_into(dst, w, h, stride));
        assert_eq!(stream.serial(), 1);
        assert!(stream.cpu_frame().is_none());
        assert_eq!(stream.cpu_bytes(), 0);
        assert_eq!(stream.size(), Some((w, h)));
        assert!(stream.has_frame());

        // Dynamic skipframe cap toggling and detach_gl are safe on SW streams.
        stream.set_target_fps(30.0);
        stream.set_target_fps(0.0);
        stream.detach_gl();

        // Pausing + trim_paused clears last_sw_size; forced prepare_sw still works after serial > 0.
        stream.hold_paused(key, true);
        assert!(stream.is_paused());
        // Setting target_fps while paused must not activate skipframe until resumed.
        stream.set_target_fps(15.0);
        match &stream.backend {
            StreamBackend::Mpv(mpv) => assert_eq!(mpv.skipframe_state, SkipFrameState::Inactive),
            #[cfg(feature = "vulkan-video")]
            StreamBackend::Vulkan(_) => panic!("expected software mpv backend"),
        }
        let _ = stream.trim_paused();
        assert_eq!(stream.size(), None);
        assert!(!stream.has_frame());
        assert_eq!(stream.prepare_sw(true).map(|(s, _)| s), Some((w, h)));
        stream.leave(key);
        assert_eq!(stream.holder_count(), 0);
    }
}
