//! One decoder per file.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use crate::gpu::Gl;

use super::stream::{VideoError, VideoOptions, VideoStream, Waker, is_software_gl};
use super::transcode::{self, Job, Limits};
#[cfg(feature = "vulkan-video")]
use super::vulkan::VulkanDevicePool;

/// A stream that several outputs and scenes may be showing.
pub type SharedVideo = Rc<RefCell<VideoStream>>;

/// A stream and what is known about making it cheaper.
struct Playing {
    stream: Weak<RefCell<VideoStream>>,
    /// The file it plays is already within the limits, hardware-decoded, or cannot be made cheaper.
    settled: bool,
    /// Whether this stream was last observed decoding on GPU hardware (used to reset `settled`
    /// after a mid-stream Vulkan -> software fallback so `optimise()` can still transcode it).
    was_hardware: bool,
    job: Option<Job>,
}

/// Hands out streams, the same one to everybody who asks for the same file.
pub struct VideoHub {
    gl: Option<Gl>,
    streams: HashMap<PathBuf, Playing>,
    waker: Option<Waker>,
    /// Lazy shared Vulkan instance + device pool; torn down to 0 MiB when 0 streams are active.
    #[cfg(feature = "vulkan-video")]
    vk_pool: Rc<RefCell<VulkanDevicePool>>,
    /// Videos over these are re-encoded into `cache`.
    pub limits: Limits,
    /// Where cheaper copies are kept; `None` keeps none.
    pub cache: Option<PathBuf>,
    /// How streams opened from now on are played.
    pub options: VideoOptions,
    /// Output FPS cap applied to software streams for guarded `vd-lavc-skipframe=nonref`.
    target_fps: f64,
}

impl VideoHub {
    /// A hub backed by `gl` (auto-switches to software rendering if `gl` is a software rasterizer).
    pub fn new(gl: &Gl) -> Self {
        Self {
            gl: Some(gl.clone()),
            streams: HashMap::new(),
            waker: Waker::new().ok(),
            #[cfg(feature = "vulkan-video")]
            vk_pool: Rc::new(RefCell::new(VulkanDevicePool::new())),
            limits: Limits { max_width: 0, max_fps: 0.0 },
            cache: None,
            options: VideoOptions::default(),
            target_fps: 0.0,
        }
    }

    /// A pure-CPU hub using `MPV_RENDER_API_TYPE_SW` without any OpenGL or EGL context.
    pub fn new_sw() -> Self {
        Self {
            gl: None,
            streams: HashMap::new(),
            waker: Waker::new().ok(),
            #[cfg(feature = "vulkan-video")]
            vk_pool: Rc::new(RefCell::new(VulkanDevicePool::new())),
            limits: Limits { max_width: 0, max_fps: 0.0 },
            cache: None,
            options: VideoOptions { decode_threads: 0, ..VideoOptions::default() },
            target_fps: 0.0,
        }
    }

    /// Whether streams opened by this hub use libmpv's software (`MPV_RENDER_API_TYPE_SW`) backend.
    pub fn is_software(&self) -> bool {
        self.gl.as_ref().is_none_or(is_software_gl)
    }

    /// The stream playing `path`, started if nobody plays it yet. When a cheaper
    /// copy for the current limits is in the cache, that is what plays.
    ///
    /// `heard` is whether the asker wants the file's sound track played when sound
    /// is on. A video wallpaper does. A scene that uses a video as a picture does
    /// not: Wallpaper Engine plays no sound from a scene's video layers, and scenes
    /// bring their sound as layers of their own, often the very same music.
    pub fn open(&mut self, path: &Path, heard: bool) -> Result<SharedVideo, VideoError> {
        let key = path.canonicalize().unwrap_or_else(|_| path.to_owned());
        if let Some(playing) = self.streams.get_mut(&key)
            && let Some(stream) = playing.stream.upgrade()
        {
            if heard {
                let mut stream_ref = stream.borrow_mut();
                let audible = sounds(self.options.audio && self.options.volume > 0.0, true);
                if audible {
                    stream_ref.set_volume(self.options.volume);
                    stream_ref.set_audio(true);
                }
            }
            return Ok(stream);
        }
        let copy = self
            .cache
            .as_ref()
            .map(|dir| transcode::cached_path(dir, &key, self.limits))
            .filter(|copy| copy.is_file());
        let audio = sounds(self.options.audio && self.options.volume > 0.0, heard);
        let options = VideoOptions { audio, ..self.options.clone() };
        let source = copy.as_deref().unwrap_or(&key);
        let mut opened = match &self.gl {
            Some(gl) => VideoStream::open_with_hub(
                gl,
                source,
                &options,
                self.waker.clone(),
                heard,
                #[cfg(feature = "vulkan-video")]
                &self.vk_pool,
            )?,
            None => VideoStream::open_sw(source, &options, self.waker.clone())?,
        };
        if self.target_fps > 0.0 {
            opened.set_target_fps(self.target_fps);
        }
        // Skip background ffmpeg transcode while fixed-function Vulkan Video is active.
        let is_hw = opened.is_hardware();
        let settled = copy.is_some() || is_hw;
        let stream = Rc::new(RefCell::new(opened));
        self.sweep();
        self.streams
            .insert(key, Playing { stream: Rc::downgrade(&stream), settled, was_hardware: is_hw, job: None });
        Ok(stream)
    }

    /// Toggles GPU hardware video decoding live across existing streams and future opens.
    ///
    /// Has no effect on pure-CPU software hubs (which never touch Vulkan or GPU devices).
    pub fn set_hardware_decode(&mut self, enable: bool) {
        let effective = enable && !self.is_software();
        let changed = self.options.hardware_decode != effective;
        self.options.hardware_decode = effective;
        if !changed || self.is_software() {
            return;
        }
        self.sweep();
        for playing in self.streams.values_mut() {
            let Some(stream) = playing.stream.upgrade() else { continue };
            let now_hw = stream.borrow_mut().set_hardware_decode(effective);
            playing.was_hardware = now_hw;
            if now_hw {
                playing.settled = true;
                playing.job = None;
            } else if !effective {
                playing.settled = false;
            }
        }
        #[cfg(feature = "vulkan-video")]
        if !effective {
            self.vk_pool.borrow_mut().destroy_if_idle();
        }
    }

    /// Updates transcode `limits` and render `max_width` live across active streams.
    pub fn set_limits(&mut self, limits: Limits, max_width: u32) {
        self.options.max_width = max_width;
        let limits_changed = self.limits != limits;
        self.limits = limits;
        for playing in self.streams.values_mut() {
            let mut is_hw = false;
            if let Some(stream) = playing.stream.upgrade() {
                let mut stream = stream.borrow_mut();
                stream.set_max_width(max_width);
                is_hw = stream.is_hardware();
            }
            if limits_changed && !is_hw {
                playing.settled = false;
                playing.job = None;
            }
        }
    }

    /// Sets the decoder/transcoder thread cap (`0` = automatic).
    pub fn set_threads(&mut self, threads: u32) {
        self.options.decode_threads = threads;
    }

    /// Sets the output FPS cap used to opportunistically drop non-reference B-frames
    /// (`vd-lavc-skipframe=nonref`) on high-FPS software streams (`0.0` = uncapped).
    pub fn set_target_fps(&mut self, max_fps: f64) {
        let max_fps = if max_fps.is_finite() && max_fps > 0.0 { max_fps } else { 0.0 };
        self.target_fps = max_fps;
        for playing in self.streams.values() {
            if let Some(stream) = playing.stream.upgrade() {
                stream.borrow_mut().set_target_fps(max_fps);
            }
        }
    }

    /// Detaches lazily attached GL handles and mirror textures from all live software streams
    /// before tearing down an idle software EGL display (`llvmpipe`).
    pub fn detach_gl(&mut self) {
        self.sweep();
        for playing in self.streams.values() {
            if let Some(stream) = playing.stream.upgrade() {
                stream.borrow_mut().detach_gl();
            }
        }
    }

    /// Whether any live stream has a decoded frame waiting to be rendered.
    pub fn has_fresh_frame(&self) -> bool {
        self.streams
            .values()
            .filter_map(|playing| playing.stream.upgrade())
            .any(|stream| stream.borrow().has_fresh_frame())
    }

    /// Drops dead stream entries and stops any abandoned background re-encode immediately.
    pub fn sweep(&mut self) {
        self.streams.retain(|_, playing| playing.stream.strong_count() > 0);
        #[cfg(feature = "vulkan-video")]
        self.vk_pool.borrow_mut().destroy_if_idle();
    }

    /// Evicts rendered frame buffers (GPU FBO targets, Vulkan Video sessions/DPB, or CPU
    /// frames) on all paused streams, and tears down the shared Vulkan device/instance when
    /// zero active Vulkan streams remain. Returns how many streams freed memory.
    pub fn trim_paused(&mut self) -> usize {
        self.sweep();
        let mut freed = 0;
        for playing in self.streams.values() {
            if let Some(stream) = playing.stream.upgrade()
                && stream.borrow_mut().trim_paused()
            {
                freed += 1;
            }
        }
        #[cfg(feature = "vulkan-video")]
        self.vk_pool.borrow_mut().destroy_if_idle();
        freed
    }

    /// Drains pending decoder events across all active streams (keeps paused queues empty).
    pub fn drain_events(&mut self) {
        for playing in self.streams.values() {
            if let Some(stream) = playing.stream.upgrade() {
                stream.borrow_mut().drain_events();
            }
        }
    }

    /// Total bytes currently held in CPU frame buffers across live software streams.
    pub fn cpu_bytes(&self) -> u64 {
        self.streams
            .values()
            .filter_map(|playing| playing.stream.upgrade())
            .map(|stream| stream.borrow().cpu_bytes())
            .sum()
    }

    /// Looks after the cheaper copies: starts re-encoding software-decoded videos that
    /// turned out to be over the limits, and moves streams onto copies that are ready.
    /// Hardware-decoded Vulkan Video streams skip background re-encoding.
    pub fn optimise(&mut self) -> usize {
        let Some(dir) = self.cache.clone() else { return 0 };
        let limits = self.limits;
        let threads = self.options.decode_threads;
        let mut running = 0;
        // A video nothing plays any more is forgotten, and its re-encode with it.
        self.sweep();
        for (source, playing) in &mut self.streams {
            let Some(stream) = playing.stream.upgrade() else { continue };
            let is_hw = stream.borrow().is_hardware();
            if is_hw {
                playing.was_hardware = true;
                playing.settled = true;
                playing.job = None;
                continue;
            }
            // Mid-stream fallback from Vulkan Video to software decode makes this stream
            // eligible for background transcode (and potential re-upgrade via `switch_to`).
            reconcile_fallback_settled(&mut playing.was_hardware, &mut playing.settled, is_hw);
            if let Some(job) = &playing.job {
                match job.finished() {
                    None => running += 1,
                    Some(ok) => {
                        if ok {
                            let mut s = stream.borrow_mut();
                            s.switch_to(&job.target);
                            playing.was_hardware = s.is_hardware();
                            log::info!("{} now plays from its optimised copy", source.display());
                        }
                        playing.job = None;
                    }
                }
                continue;
            }
            if playing.settled {
                continue;
            }
            // What the video really is shows once it plays.
            let (width, fps) = {
                let stream = stream.borrow();
                (stream.source_width(), stream.frame_rate())
            };
            let (Some(width), Some(fps)) = (width, fps) else { continue };
            playing.settled = true;
            if limits.exceeded_by(width, fps) {
                let cached = transcode::cached_path(&dir, source, limits);
                if cached.is_file() {
                    let mut s = stream.borrow_mut();
                    s.switch_to(&cached);
                    playing.was_hardware = s.is_hardware();
                    log::info!("{} now plays from its optimised copy", source.display());
                    continue;
                }
                log::info!(
                    "{} is {width} wide at {fps:.0} fps: making a copy within {} wide, {:.0} fps",
                    source.display(),
                    limits.max_width,
                    limits.max_fps
                );
                playing.job = transcode::start(source, &cached, limits, threads);
                running += usize::from(playing.job.is_some());
            }
        }
        running
    }

    /// What is poked when any stream has a new frame.
    pub fn waker(&self) -> Option<&Waker> {
        self.waker.as_ref()
    }

    /// Draws every stream's newest frame and says whether all of them have shown one.
    ///
    /// What renders a single frame to a file waits on this: a video has nothing
    /// to show until its decoder delivers.
    pub fn poll_all(&mut self) -> bool {
        let mut ready = true;
        for stream in self.streams.values().filter_map(|playing| playing.stream.upgrade()) {
            let mut stream = stream.borrow_mut();
            stream.poll();
            ready &= stream.has_frame() || stream.ended();
        }
        ready
    }

    /// How many videos are being decoded.
    pub fn playing(&self) -> usize {
        self.streams.values().filter(|playing| playing.stream.strong_count() > 0).count()
    }

    /// Applies the sound settings to every playing stream.
    pub fn set_sound(&mut self, audio: bool, volume: f32) {
        self.options.audio = audio;
        self.options.volume = volume;
        let audible = audio && volume.is_finite() && volume > 0.0;
        for playing in self.streams.values() {
            let Some(stream) = playing.stream.upgrade() else { continue };
            let mut stream = stream.borrow_mut();
            let wants = sounds(audible, stream.has_heard_holders());
            if wants {
                stream.set_volume(volume);
                stream.set_audio(true);
            } else {
                stream.set_audio(false);
                stream.set_volume(0.0);
            }
        }
    }
}

/// Clears `settled` when a stream transitions from hardware Vulkan Video to software decode
/// mid-stream so `VideoHub::optimise` can create a capped copy (and upgrade back on `switch_to`).
fn reconcile_fallback_settled(was_hardware: &mut bool, settled: &mut bool, is_hardware: bool) {
    if *was_hardware && !is_hardware {
        *was_hardware = false;
        *settled = false;
    }
}

/// Whether a stream's sound track is decoded: sound is on, and one of those who
/// hold the stream wants to hear it.
fn sounds(on: bool, heard: bool) -> bool {
    on && heard
}

#[cfg(test)]
mod tests {
    use super::{VideoHub, reconcile_fallback_settled, sounds};

    #[test]
    fn mid_stream_vulkan_fallback_resets_settled_for_optimise() {
        let mut was_hardware = true;
        let mut settled = true;
        // Staying on hardware keeps settled untouched.
        reconcile_fallback_settled(&mut was_hardware, &mut settled, true);
        assert!(was_hardware && settled);
        // Mid-stream fallback to software clears both flags so `optimise()` runs.
        reconcile_fallback_settled(&mut was_hardware, &mut settled, false);
        assert!(!was_hardware && !settled);
        // Once software stream settles again, staying software leaves `settled = true`.
        settled = true;
        reconcile_fallback_settled(&mut was_hardware, &mut settled, false);
        assert!(!was_hardware && settled);
    }

    #[test]
    fn a_video_used_as_a_picture_stays_silent_when_sound_is_on() {
        assert!(sounds(true, true));
        assert!(!sounds(true, false));
        assert!(!sounds(false, true));
    }

    #[test]
    fn software_hub_starts_without_gl() {
        let mut hub = VideoHub::new_sw();
        assert!(hub.is_software());
        assert_eq!(hub.playing(), 0);
        assert_eq!(hub.cpu_bytes(), 0);
        assert_eq!(hub.trim_paused(), 0);
        hub.set_hardware_decode(true);
        assert!(!hub.options.hardware_decode, "software hub must never enable hardware decode");
        hub.drain_events();
        hub.set_target_fps(30.0);
        assert!(!hub.has_fresh_frame());
        hub.detach_gl();
        hub.sweep();
    }
}
