//! One decoder per file.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use crate::gpu::Gl;

use super::stream::{VideoError, VideoOptions, VideoStream, Waker, is_software_gl};
use super::transcode::{self, Job, Limits};

/// A stream that several outputs and scenes may be showing.
pub type SharedVideo = Rc<RefCell<VideoStream>>;

/// A stream and what is known about making it cheaper.
struct Playing {
    stream: Weak<RefCell<VideoStream>>,
    /// The file it plays is already within the limits, or cannot be made so.
    settled: bool,
    job: Option<Job>,
    /// Somebody who holds it wants its sound track heard.
    heard: bool,
}

/// Hands out streams, the same one to everybody who asks for the same file.
pub struct VideoHub {
    gl: Option<Gl>,
    streams: HashMap<PathBuf, Playing>,
    waker: Option<Waker>,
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
            if heard && !playing.heard {
                playing.heard = true;
                stream.borrow().set_audio(sounds(self.options.audio && self.options.volume > 0.0, true));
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
            Some(gl) => VideoStream::open(gl, source, &options, self.waker.clone())?,
            None => VideoStream::open_sw(source, &options, self.waker.clone())?,
        };
        if self.target_fps > 0.0 {
            opened.set_target_fps(self.target_fps);
        }
        let stream = Rc::new(RefCell::new(opened));
        self.sweep();
        self.streams.insert(
            key,
            Playing { stream: Rc::downgrade(&stream), settled: copy.is_some(), job: None, heard },
        );
        Ok(stream)
    }

    /// Updates transcode `limits` and render `max_width` live across active streams.
    pub fn set_limits(&mut self, limits: Limits, max_width: u32) {
        self.options.max_width = max_width;
        let limits_changed = self.limits != limits;
        self.limits = limits;
        for playing in self.streams.values_mut() {
            if let Some(stream) = playing.stream.upgrade() {
                stream.borrow_mut().set_max_width(max_width);
            }
            if limits_changed {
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
    }

    /// Evicts rendered frame buffers (GPU FBO targets or CPU frames) on all paused streams.
    /// Returns how many streams freed memory.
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
        freed
    }

    /// Drains pending libmpv events across all active streams (keeps paused queues empty).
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

    /// Looks after the cheaper copies: starts re-encoding videos that turned out
    /// to be over the limits, and moves streams onto copies that are ready. Call
    /// now and then; returns how many videos are being re-encoded.
    pub fn optimise(&mut self) -> usize {
        let Some(dir) = self.cache.clone() else { return 0 };
        let limits = self.limits;
        let threads = self.options.decode_threads;
        let mut running = 0;
        // A video nothing plays any more is forgotten, and its re-encode with it.
        self.sweep();
        for (source, playing) in &mut self.streams {
            let Some(stream) = playing.stream.upgrade() else { continue };
            if let Some(job) = &playing.job {
                match job.finished() {
                    None => running += 1,
                    Some(ok) => {
                        if ok {
                            stream.borrow_mut().switch_to(&job.target);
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
                    stream.borrow_mut().switch_to(&cached);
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
        let audible = audio && volume > 0.0;
        for playing in self.streams.values() {
            let Some(stream) = playing.stream.upgrade() else { continue };
            let stream = stream.borrow();
            stream.set_audio(sounds(audible, playing.heard));
            stream.set_volume(volume);
        }
    }
}

/// Whether a stream's sound track is decoded: sound is on, and one of those who
/// hold the stream wants to hear it.
fn sounds(on: bool, heard: bool) -> bool {
    on && heard
}

#[cfg(test)]
mod tests {
    use super::{VideoHub, sounds};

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
        hub.drain_events();
        hub.set_target_fps(30.0);
        assert!(!hub.has_fresh_frame());
        hub.detach_gl();
        hub.sweep();
    }
}
