//! Zero-CUDA Vulkan Video backend: lazy shared device/instance pool, dedicated
//! decode worker thread, DMA-BUF texture caching, audio-only companion
//! synchronization, and Tier-3 0-MiB teardown.
//!
//! Hardware decoding runs strictly through Vulkan Video (`libvulkan.so.1`, never CUDA)
//! and exports zero-copy single-plane DMA-BUF frames imported into Desktop OpenGL 3.3
//! `GL_TEXTURE_2D` via [`DmaBufTextureCache`]. When muted, silent, or used as a scene
//! texture, `libmpv.so.2` is never loaded.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::CStr;
use std::fs::File;
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::audio::Sound;
use crate::gpu::{
    DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_XRGB8888, DmaBufDesc, DmaBufTextureCache,
    DrmDeviceId, Gl, MemoryClass, Texture,
};

use super::demux::{self, Codec, Demuxer, Packet, VideoInfo};
use super::stream::{DirectDmaBuf, VideoOptions, Waker, clamp_dimensions};
use super::tape;
use super::vk::device::VkContext;
use super::vk::{DecodeStatus, ReadyPicture, VkCodec, VkDecoder, VkOutputFrame};

/// Drift deadband (seconds) within which video runs at nominal rate without slew.
const AV_DEADBAND_SECS: f64 = 0.025;
/// Drift threshold (seconds) above which audio is re-synced with a one-shot exact seek.
const AV_RESYNC_SECS: f64 = 0.50;
/// Proportional gain mapping drift seconds into playback speed slew (`1.0 - drift * gain`).
const AV_SLEW_GAIN: f64 = 0.25;
/// Minimum and maximum smooth playback slew multiplier around `1.0`.
const AV_SLEW_MIN: f64 = 0.96;
const AV_SLEW_MAX: f64 = 1.04;
/// Minimum interval between large-drift audio re-sync seeks so audio never oscillates.
const AV_RESYNC_COOLDOWN: Duration = Duration::from_secs(2);
/// Stall threshold above which the pacing clock re-anchors instead of fast-forwarding.
const PACING_STALL_RESET_SECS: f64 = 0.50;
/// Default frame step (30 fps) when a container reports no frame rate or equal PTS values.
const DEFAULT_FRAME_STEP_US: i64 = 33_333;
/// Bounded wait used ONLY on rare Tier-3 restore-on-forced-draw paths (`Request::Snapshot`
/// or paused-scene uncover) so the resumed frame is imported on the first draw pass.
const TIER3_RESTORE_WAIT: Duration = Duration::from_millis(500);
/// Lead time before a frame's pacing deadline at which compute conversion runs, keeping
/// decoded pictures in DPB until just before presentation (0 extra `OutputRing` VRAM while sleeping).
const PRE_CONVERT_LEAD: Duration = Duration::from_millis(2);

/// Returns `true` when `libvulkan.so.1` (or `libvulkan.so`) can be loaded dynamically.
///
/// Only opens the loader library with `RTLD_NODELETE`; never enumerates physical devices,
/// opens `/dev/dri`, or initializes a Vulkan ICD.
pub(crate) fn library_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        const CANDIDATES: [&CStr; 2] = [c"libvulkan.so.1", c"libvulkan.so"];
        for name in CANDIDATES {
            // SAFETY: `name` is a static NUL-terminated library name; `RTLD_NODELETE` keeps
            // the loader resident if opened so Vulkan ICD static destructors never race exit.
            let handle = unsafe {
                libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL | libc::RTLD_NODELETE)
            };
            if !handle.is_null() {
                return true;
            }
        }
        false
    })
}

/// Maps a demuxed container [`Codec`] to a Vulkan Video [`VkCodec`], returning `None`
/// for codecs that must fall back to software decoding (such as VP8).
fn codec_to_vk(codec: &Codec) -> Option<VkCodec> {
    match codec {
        Codec::H264 => Some(VkCodec::H264),
        Codec::Hevc => Some(VkCodec::H265),
        Codec::Vp9 => Some(VkCodec::Vp9),
        Codec::Av1 => Some(VkCodec::Av1),
        Codec::Vp8 | Codec::Other(_) => None,
    }
}

/// Action chosen by audio-guided smooth A/V drift correction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum AvSyncAction {
    /// Adjust video pacing multiplier smoothly (`0.96..=1.04`, `1.0` inside deadband).
    Slew(f64),
    /// Drift exceeded [`AV_RESYNC_SECS`]: issue an exact seek on the audio companion.
    SeekAudio(f64),
}

/// Computes smooth audio-guided pacing correction from video and audio loop positions.
///
/// Never seeks audio for small/moderate drift (matching mpv's smooth slew behavior); only
/// requests an audio seek when drift exceeds [`AV_RESYNC_SECS`] and cooldown has elapsed.
pub(crate) fn compute_av_sync_action(
    video_pos: f64,
    audio_pos: f64,
    period: Option<f64>,
    last_seek: Option<Instant>,
    now: Instant,
) -> AvSyncAction {
    if !video_pos.is_finite() || !audio_pos.is_finite() {
        return AvSyncAction::Slew(1.0);
    }
    let drift = Sound::wrap_diff(video_pos, audio_pos, period);
    let abs_drift = drift.abs();
    if abs_drift <= AV_DEADBAND_SECS {
        return AvSyncAction::Slew(1.0);
    }
    if abs_drift > AV_RESYNC_SECS {
        let cooled = last_seek.is_none_or(|prev| now.saturating_duration_since(prev) >= AV_RESYNC_COOLDOWN);
        if cooled {
            return AvSyncAction::SeekAudio(video_pos.max(0.0));
        }
    }
    let slew = (1.0 - drift * AV_SLEW_GAIN).clamp(AV_SLEW_MIN, AV_SLEW_MAX);
    AvSyncAction::Slew(slew)
}

/// Monotonic presentation pacing clock for the decode worker thread.
///
/// Maps continuous presentation timestamps (including seamless loop offsets) onto wall-clock
/// deadlines scaled by `rate * slew`, re-anchoring smoothly whenever speed changes or the
/// process resumes from pause/suspend.
#[derive(Debug, Clone)]
struct PacingClock {
    origin_wall: Option<Instant>,
    origin_pts_us: i64,
    last_pts_us: i64,
    last_speed: f64,
    frame_step_us: i64,
}

impl PacingClock {
    fn new(frame_rate: Option<f64>) -> Self {
        let step = frame_rate
            .filter(|fps| fps.is_finite() && *fps >= 1.0 && *fps <= 1000.0)
            .map_or(DEFAULT_FRAME_STEP_US, |fps| (1_000_000.0 / fps).round().max(1_000.0) as i64);
        Self { origin_wall: None, origin_pts_us: 0, last_pts_us: 0, last_speed: 1.0, frame_step_us: step }
    }

    /// Clears the wall-clock anchor so the next presented frame displays immediately.
    fn reset(&mut self) {
        self.origin_wall = None;
    }

    /// Computes when `continuous_pts_us` should be presented.
    ///
    /// Returns `None` when the frame is due now (updating `last_pts_us`), or `Some(deadline)`
    /// when the worker should sleep until `deadline`.
    fn next_deadline(
        &mut self,
        continuous_pts_us: i64,
        now: Instant,
        rate: f32,
        slew: f64,
    ) -> Option<Instant> {
        let eff_rate = if rate.is_finite() && rate > 0.0 { f64::from(rate) } else { 1.0 };
        let eff_slew = if slew.is_finite() && slew > 0.0 { slew } else { 1.0 };
        let speed = (eff_rate * eff_slew).clamp(0.01, 100.0);

        let Some(origin_wall) = self.origin_wall else {
            self.origin_wall = Some(now);
            self.origin_pts_us = continuous_pts_us;
            self.last_pts_us = continuous_pts_us;
            self.last_speed = speed;
            return None;
        };

        let effective_pts = if continuous_pts_us <= self.last_pts_us {
            self.last_pts_us.saturating_add(self.frame_step_us)
        } else {
            continuous_pts_us
        };

        // Re-anchor cleanly when playback speed or slew changes so the clock never jumps,
        // clamping to `effective_pts` so a stall + speed change never leaps ahead of media time.
        let origin_wall = if (speed - self.last_speed).abs() > 1e-4 {
            let elapsed_wall = now.saturating_duration_since(origin_wall).as_secs_f64().min(3600.0);
            let projected_pts =
                self.origin_pts_us.saturating_add((elapsed_wall * self.last_speed * 1_000_000.0) as i64);
            self.origin_wall = Some(now);
            self.origin_pts_us = projected_pts.min(effective_pts);
            self.last_speed = speed;
            now
        } else {
            origin_wall
        };

        let delta_us = effective_pts.saturating_sub(self.origin_pts_us);
        if delta_us <= 0 {
            self.origin_wall = Some(now);
            self.origin_pts_us = effective_pts;
            self.last_pts_us = effective_pts;
            return None;
        }
        let target_offset_secs = (delta_us as f64 / 1_000_000.0) / speed;
        let target_wall = origin_wall + Duration::from_secs_f64(target_offset_secs);
        if now >= target_wall {
            let behind_secs = now.saturating_duration_since(target_wall).as_secs_f64();
            if behind_secs > PACING_STALL_RESET_SECS {
                self.origin_wall = Some(now);
                self.origin_pts_us = effective_pts;
            }
            self.last_pts_us = effective_pts;
            None
        } else {
            Some(target_wall)
        }
    }
}

/// Computes the single-pass loop duration in microseconds from container metadata and
/// observed video frame timestamps.
fn compute_loop_duration_us(
    info: &VideoInfo,
    frames_end: Option<Duration>,
    duration_may_be_other_track: bool,
    last_pass_pts_us: i64,
    frame_step_us: i64,
) -> i64 {
    let container_us = if duration_may_be_other_track {
        frames_end.or(info.duration)
    } else {
        info.edit_span.filter(|e| e.simple).and_then(|e| e.segment_duration).or(info.duration).or(frames_end)
    }
    .map(|d| d.as_micros().min(i64::MAX as u128) as i64)
    .filter(|&us| us > 0);

    let observed_us = last_pass_pts_us.max(0).saturating_add(frame_step_us.max(1_000));
    match container_us {
        Some(c) if c >= last_pass_pts_us => c,
        _ => observed_us,
    }
}

/// Parameters handed to [`VulkanRuntimeFactory::open_session`] when starting a stream.
#[derive(Debug, Clone)]
pub(crate) struct VulkanOpenConfig {
    /// Canonical path to the local video file.
    pub(crate) path: PathBuf,
    /// DRM render/primary node of the active EGL display, for `VK_EXT_physical_device_drm`.
    pub(crate) drm_device: Option<DrmDeviceId>,
    /// EGL `GL_TEXTURE_2D`-compatible modifiers (`!external_only`, tiled first) for `XR24`.
    pub(crate) allowed_modifiers_xr24: Vec<u64>,
    /// EGL `GL_TEXTURE_2D`-compatible modifiers (`!external_only`, tiled first) for `AR24`.
    pub(crate) allowed_modifiers_ar24: Vec<u64>,
    /// Maximum rendered width (0 = native); used by the compute pass to cap output ring VRAM.
    pub(crate) max_width: u32,
    /// Initial playback offset in seconds (non-zero on live backend swap or `switch_to`).
    pub(crate) start_secs: f64,
    /// Playback speed multiplier (`1.0` = nominal).
    pub(crate) rate: f32,
    /// Whether the stream starts paused.
    pub(crate) paused: bool,
    /// Shared eventfd poked by the decode worker whenever a new frame is ready.
    pub(crate) waker: Option<Waker>,
}

/// One decoded zero-copy DMA-BUF frame published by a [`VulkanDecodeSession`].
pub(crate) struct VulkanFrame {
    /// DMA-BUF geometry, FourCC, DRM modifier, and borrowed plane descriptors.
    pub(crate) desc: DmaBufDesc,
    /// Owned DMA-BUF file descriptors backing `desc.planes`, kept alive while displayed.
    pub(crate) owned_fds: Vec<OwnedFd>,
    /// Decoder output-ring release token passed back to [`VulkanDecodeSession::release_token`].
    pub(crate) token: u64,
    /// Presentation position within the current loop pass, in seconds (`>= 0.0`).
    pub(crate) pts_secs: f64,
    /// Coded/display video dimensions before `max_width` capping.
    pub(crate) native_size: (u32, u32),
    /// Container/stream frame rate when known.
    pub(crate) frame_rate: Option<f64>,
}

/// Result of polling a [`VulkanDecodeSession`] for a ready frame.
pub(crate) enum VulkanPollOutcome {
    /// No newer frame is ready yet.
    None,
    /// A decoded DMA-BUF frame is ready to import and present.
    Frame(VulkanFrame),
    /// Stream cannot be decoded on Vulkan Video (unsupported profile/chroma/extent/device);
    /// caller should fall back cleanly to zero-CUDA software `libmpv`.
    Fallback(String),
    /// Unrecoverable playback failure after frames were already presented.
    Ended,
}

/// Shared Vulkan instance + logical device owned lazily by [`VulkanDevicePool`].
///
/// Dropping this handle destroys BOTH `VkDevice` AND `VkInstance`, releasing the final
/// driver-reserved MiB on idle/Tier-3 pause (`0 MiB` VRAM).
pub(crate) trait VulkanRuntimeInstance: Send + Sync {
    /// Downcast helper for extracting the concrete shared runtime inside [`VulkanRuntimeFactory`].
    fn as_any(&self) -> &dyn Any;
}

/// Concrete shared Vulkan runtime holding the process-shared `Arc<VkContext>`.
struct NativeVulkanRuntime {
    ctx: Arc<VkContext>,
}

impl VulkanRuntimeInstance for NativeVulkanRuntime {
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Per-stream Vulkan Video decode worker handle.
pub(crate) trait VulkanDecodeSession {
    /// Whether the source container advertises an audio track (probed with zero extra I/O).
    fn has_audio_track(&self) -> bool;
    /// Single-pass loop duration in seconds (honoring MP4 `elst` edit lists when present).
    fn loop_duration(&self) -> Option<f64>;
    /// Announced display dimensions `(width, height)` before `max_width` capping.
    fn native_size(&self) -> Option<(u32, u32)>;
    /// Stored video width in the file, when known.
    fn source_width(&self) -> Option<u32>;
    /// Stream frame rate in frames per second, when known.
    fn frame_rate(&self) -> Option<f64>;
    /// Whether the decode worker has a fresh frame waiting to be polled.
    fn has_fresh_frame(&self) -> bool;
    /// Polls for a newly decoded frame (or requests a redraw of the paused resume frame).
    fn poll_frame(&mut self, force_redraw: bool) -> VulkanPollOutcome;
    /// Like [`poll_frame`](Self::poll_frame), waiting up to `timeout` on the worker condvar
    /// for a frame or terminal outcome. Used strictly on rare Tier-3 restore-on-forced-draw
    /// paths, never during normal playback.
    fn wait_frame(&mut self, force_redraw: bool, timeout: Duration) -> VulkanPollOutcome {
        let _ = timeout;
        self.poll_frame(force_redraw)
    }
    /// Returns a previously leased output-ring slot token to the decoder for reuse.
    fn release_token(&mut self, token: u64);
    /// Drains DMA-BUF `buffer_id`s destroyed by the output ring so OpenGL texture caches
    /// can promptly drop their imported `EGLImage`s without pinning freed BOs.
    fn take_evicted_buffers(&mut self) -> Vec<u64> {
        Vec::new()
    }
    /// Pauses or resumes decoding and pacing.
    fn set_paused(&mut self, paused: bool);
    /// Updates the maximum output width applied by the YUV->BGRA compute shader.
    fn set_max_width(&mut self, max_width: u32);
    /// Updates playback speed (`1.0` = nominal).
    fn set_rate(&mut self, rate: f32);
    /// Updates audio-guided smooth clock slew (`0.96..=1.04`).
    fn set_slew(&mut self, slew: f64);
    /// Releases `VkVideoSessionKHR`, DPB, output ring, and staging buffers for Tier-3 pause
    /// while preserving demuxer metadata so resume can seek to `resume_pts_secs`.
    fn teardown_for_pause(&mut self);
    /// Lazily recreates the Vulkan Video session on resume or forced redraw after Tier-3,
    /// seeking to `start_secs` within the loop.
    fn resume_from_pause(
        &mut self,
        start_secs: f64,
        runtime: &dyn VulkanRuntimeInstance,
    ) -> Result<(), String>;
    /// Current Vulkan `VkDeviceMemory` held by this session (session + DPB + output ring).
    fn vram_bytes(&self) -> u64;
}

/// Factory creating the shared [`VulkanRuntimeInstance`] and per-stream [`VulkanDecodeSession`]s.
pub(crate) trait VulkanRuntimeFactory: Send + Sync {
    fn create_runtime(&self, drm: Option<&DrmDeviceId>) -> Result<Box<dyn VulkanRuntimeInstance>, String>;
    fn open_session(
        &self,
        runtime: &dyn VulkanRuntimeInstance,
        config: &VulkanOpenConfig,
    ) -> Result<Box<dyn VulkanDecodeSession>, String>;
}

/// Terminal or fallback notification published from the decode worker thread.
enum WorkerTerminal {
    Fallback(String),
    Ended,
}

/// Mutex-protected command and output mailbox shared between [`NativeVulkanSession`]
/// and its `"vk-video"` decode worker thread.
struct WorkerState {
    stop: bool,
    paused: bool,
    rate: f32,
    slew: f64,
    max_width: u32,
    max_width_dirty: bool,
    force_redraw: bool,
    released_tokens: Vec<u64>,
    evicted_buffers: Vec<u64>,
    latest: Option<VulkanFrame>,
    terminal: Option<WorkerTerminal>,
}

struct WorkerShared {
    vram_bytes: AtomicU64,
    fresh: AtomicBool,
    state: Mutex<WorkerState>,
    cv: Condvar,
    waker: Option<Waker>,
}

impl WorkerShared {
    fn notify_waker(&self) {
        self.fresh.store(true, Ordering::Release);
        if let Some(waker) = &self.waker {
            waker.wake();
        }
    }

    fn push_evicted_buffers(&self, evicted: Vec<u64>) {
        if evicted.is_empty() {
            return;
        }
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for id in evicted {
            if id != 0 && !st.evicted_buffers.contains(&id) {
                st.evicted_buffers.push(id);
            }
        }
    }

    fn drain_evicted_from_decoder(&self, decoder: &mut VkDecoder) {
        let evicted = decoder.take_evicted_buffers();
        if !evicted.is_empty() {
            self.push_evicted_buffers(evicted);
        }
    }

    fn drain_released_tokens(&self, decoder: &mut VkDecoder, scratch: &mut Vec<u64>) {
        scratch.clear();
        if let Ok(mut st) = self.state.lock()
            && !st.released_tokens.is_empty()
        {
            std::mem::swap(&mut st.released_tokens, scratch);
        }
        if !scratch.is_empty() {
            for tok in scratch.drain(..) {
                if tok != 0 {
                    decoder.release_buffer(tok);
                }
            }
            self.drain_evicted_from_decoder(decoder);
            self.vram_bytes.store(decoder.vram_bytes(), Ordering::Release);
        }
    }

    fn publish_frame(&self, frame: VulkanFrame, decoder: &mut VkDecoder) {
        let superseded = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.force_redraw = false;
            st.latest.replace(frame)
        };
        if let Some(old) = superseded {
            if old.token != 0 {
                decoder.release_buffer(old.token);
            }
            drop(old.owned_fds);
            self.drain_evicted_from_decoder(decoder);
        }
        self.cv.notify_all();
        self.notify_waker();
    }

    fn publish_terminal(&self, terminal: WorkerTerminal) {
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.terminal.is_none() {
                st.terminal = Some(terminal);
            }
        }
        self.cv.notify_all();
        self.notify_waker();
    }
}

/// Active `"vk-video"` worker thread handle owned by [`NativeVulkanSession`].
struct ActiveWorker {
    shared: Arc<WorkerShared>,
    join: Option<JoinHandle<()>>,
}

impl ActiveWorker {
    /// Stops and synchronously joins the worker thread so its [`VkDecoder`] and
    /// `Arc<VkContext>` clone are guaranteed to be dropped before this call returns.
    fn stop_and_join(&mut self) {
        {
            let mut st = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            st.stop = true;
        }
        self.shared.cv.notify_all();
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
        self.shared.fresh.store(false, Ordering::Release);
        self.shared.vram_bytes.store(0, Ordering::Release);
    }
}

impl Drop for ActiveWorker {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

/// Worker loop running on the `"vk-video"` thread for one stream.
///
/// Owns the [`VkDecoder`] and [`Demuxer`] exclusively; releases every unconsumed or
/// queued DMA-BUF ring token before returning so `VkDecoder` and `Arc<VkContext>` drop
/// cleanly when stopped or torn down for Tier-3 pause.
fn run_decode_worker(
    shared: Arc<WorkerShared>,
    mut demuxer: Box<dyn Demuxer>,
    mut decoder: VkDecoder,
    info: VideoInfo,
    start_secs: f64,
) {
    let mut packet = Packet::default();
    let mut ready: VecDeque<ReadyPicture> = VecDeque::with_capacity(4);
    let mut decode_batch: Vec<ReadyPicture> = Vec::with_capacity(4);
    let mut token_scratch: Vec<u64> = Vec::with_capacity(8);
    // Holds an already-converted frame only if paused inside the <= 2ms post-convert window.
    let mut pending_converted: Option<(VkOutputFrame, i64, i64)> = None;

    let mut clock = PacingClock::new(info.frame_rate);
    let mut loop_base_us: i64 = 0;
    let mut last_pass_pts_us: i64 = 0;
    let mut frames_in_pass: u64 = 0;
    let mut produced_any = false;
    let mut did_idle_trim = false;
    let mut preroll_rewound = false;

    let mut preroll_target_us: i64 = if start_secs.is_finite() && start_secs > 0.001 {
        let target = Duration::from_secs_f64(start_secs);
        if let Err(err) = demuxer.seek_keyframe(target) {
            log::debug!("vulkan video initial seek to {start_secs:.3}s failed ({err}); starting at 0");
            0
        } else {
            (start_secs * 1_000_000.0).round() as i64
        }
    } else {
        0
    };

    let update_vram = |dec: &VkDecoder| {
        shared.vram_bytes.store(dec.vram_bytes(), Ordering::Release);
    };
    update_vram(&decoder);

    'worker: loop {
        shared.drain_released_tokens(&mut decoder, &mut token_scratch);

        // Read control state and sleep while paused (after Frame 0 has been emitted).
        let (paused, rate, slew, force_redraw) = {
            let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.stop {
                break 'worker;
            }
            if st.max_width_dirty {
                let mw = st.max_width;
                st.max_width_dirty = false;
                drop(st);
                decoder.set_max_width(mw);
                shared.drain_evicted_from_decoder(&mut decoder);
                update_vram(&decoder);
                continue 'worker;
            }
            let paused_now = st.paused || st.rate <= 0.0;
            if paused_now && produced_any && !st.force_redraw {
                if !did_idle_trim {
                    did_idle_trim = true;
                    drop(st);
                    decoder.trim_idle();
                    shared.drain_evicted_from_decoder(&mut decoder);
                    demuxer.idle();
                    clock.reset();
                    update_vram(&decoder);
                    continue 'worker;
                }
                while !st.stop
                    && (st.paused || st.rate <= 0.0)
                    && !st.force_redraw
                    && st.released_tokens.is_empty()
                    && !st.max_width_dirty
                {
                    st = shared.cv.wait(st).unwrap_or_else(|e| e.into_inner());
                }
                if st.stop {
                    break 'worker;
                }
                if !st.released_tokens.is_empty() || st.max_width_dirty {
                    continue 'worker;
                }
                if !(st.paused || st.rate <= 0.0) {
                    did_idle_trim = false;
                    clock.reset();
                }
            }
            (st.paused || st.rate <= 0.0, st.rate, st.slew, st.force_redraw)
        };

        // If a frame was converted just before a pause arrived, publish it immediately on resume/redraw.
        if let Some((frame, pass_pts_us, continuous_pts_us)) = pending_converted.take() {
            clock.reset();
            let _ = clock.next_deadline(continuous_pts_us, Instant::now(), rate, slew);
            let published = VulkanFrame {
                desc: frame.desc,
                owned_fds: frame.owned_fds,
                token: frame.token,
                pts_secs: pass_pts_us as f64 / 1_000_000.0,
                native_size: frame.native_size,
                frame_rate: info.frame_rate,
            };
            produced_any = true;
            shared.publish_frame(published, &mut decoder);
            update_vram(&decoder);
            continue 'worker;
        }

        // Fill local `ReadyPicture` queue from demuxer + Vulkan Video decoder without running
        // compute conversion yet (0 extra OutputRing VRAM while pictures wait in DPB).
        while ready.is_empty() {
            shared.drain_released_tokens(&mut decoder, &mut token_scratch);
            if shared.state.lock().is_ok_and(|st| st.stop) {
                break 'worker;
            }
            decode_batch.clear();
            match demuxer.next_packet_into(&mut packet) {
                Ok(true) => match decoder.decode_packet_raw(&packet.data, packet.pts_us, &mut decode_batch) {
                    Ok(DecodeStatus::Unsupported) => {
                        for pic in decode_batch.drain(..) {
                            decoder.discard_picture(pic);
                        }
                        shared.publish_terminal(WorkerTerminal::Fallback(format!(
                            "{} stream profile/resolution unsupported by Vulkan Video",
                            decoder.codec().name()
                        )));
                        break 'worker;
                    }
                    Ok(DecodeStatus::Ok | DecodeStatus::NeedMoreData) => {
                        ready.extend(decode_batch.drain(..));
                        update_vram(&decoder);
                    }
                    Err(err) => {
                        for pic in decode_batch.drain(..) {
                            decoder.discard_picture(pic);
                        }
                        let terminal = if produced_any {
                            WorkerTerminal::Fallback(format!("vulkan decode error: {err}"))
                        } else {
                            WorkerTerminal::Fallback(err)
                        };
                        shared.publish_terminal(terminal);
                        break 'worker;
                    }
                },
                Ok(false) => {
                    // End of pass: flush remaining B-frame reorder queue first.
                    if let Err(err) = decoder.flush_raw(&mut decode_batch) {
                        for pic in decode_batch.drain(..) {
                            decoder.discard_picture(pic);
                        }
                        shared
                            .publish_terminal(WorkerTerminal::Fallback(format!("vulkan flush error: {err}")));
                        break 'worker;
                    }
                    if !decode_batch.is_empty() {
                        ready.extend(decode_batch.drain(..));
                        update_vram(&decoder);
                        break;
                    }
                    if frames_in_pass == 0 && !produced_any {
                        // If a resume/seek target landed past the last frame, wrap cleanly once to Frame 0.
                        if preroll_target_us > 0 && !preroll_rewound {
                            preroll_rewound = true;
                            preroll_target_us = 0;
                            if let Err(err) = demuxer.rewind() {
                                shared.publish_terminal(WorkerTerminal::Fallback(format!(
                                    "demux rewind after preroll failed: {err}"
                                )));
                                break 'worker;
                            }
                            if let Err(err) = decoder.reset() {
                                shared.publish_terminal(WorkerTerminal::Fallback(format!(
                                    "vulkan reset after preroll failed: {err}"
                                )));
                                break 'worker;
                            }
                            shared.drain_evicted_from_decoder(&mut decoder);
                            update_vram(&decoder);
                            continue;
                        }
                        shared.publish_terminal(WorkerTerminal::Fallback(
                            "vulkan video produced zero frames".to_owned(),
                        ));
                        break 'worker;
                    }
                    if frames_in_pass == 0 {
                        shared.publish_terminal(WorkerTerminal::Ended);
                        break 'worker;
                    }
                    let pass_us = compute_loop_duration_us(
                        &info,
                        demuxer.frames_end(),
                        demuxer.duration_may_be_another_tracks(),
                        last_pass_pts_us,
                        clock.frame_step_us,
                    );
                    loop_base_us = loop_base_us.saturating_add(pass_us);
                    last_pass_pts_us = 0;
                    frames_in_pass = 0;
                    preroll_target_us = 0;
                    if let Err(err) = demuxer.rewind() {
                        shared.publish_terminal(WorkerTerminal::Fallback(format!(
                            "demux rewind failed: {err}"
                        )));
                        break 'worker;
                    }
                    if let Err(err) = decoder.reset() {
                        shared.publish_terminal(WorkerTerminal::Fallback(format!(
                            "vulkan reset on loop failed: {err}"
                        )));
                        break 'worker;
                    }
                    shared.drain_evicted_from_decoder(&mut decoder);
                    update_vram(&decoder);
                }
                Err(err) => {
                    shared.publish_terminal(WorkerTerminal::Fallback(format!("demux error: {err}")));
                    break 'worker;
                }
            }
        }

        let Some(pic) = ready.pop_front() else {
            continue 'worker;
        };

        // Preroll skip until `start_secs`: discard directly in DPB without compute or OutputRing alloc.
        if preroll_target_us > 0 && pic.pts_us < preroll_target_us {
            decoder.discard_picture(pic);
            continue 'worker;
        }
        preroll_target_us = 0;

        let pass_pts_us = pic.pts_us.max(0);
        last_pass_pts_us = last_pass_pts_us.max(pass_pts_us);
        frames_in_pass += 1;
        let continuous_pts_us = loop_base_us.saturating_add(pass_pts_us);

        // Stage 1 & 2: pace while picture sits in DPB until `PRE_CONVERT_LEAD` (~2ms) before
        // deadline, draining released tokens and waiting while `st.latest` is still unconsumed.
        let mut cur_rate = rate;
        let mut cur_slew = slew;
        let mut clock_advanced = false;
        let mut forced_mid_pace = force_redraw;

        if produced_any && !paused && !force_redraw {
            loop {
                let now = Instant::now();
                let Some(deadline) = clock.next_deadline(continuous_pts_us, now, cur_rate, cur_slew) else {
                    clock_advanced = true;
                    break;
                };
                let convert_at = deadline.checked_sub(PRE_CONVERT_LEAD).unwrap_or(now);
                let wait = convert_at.saturating_duration_since(now);

                let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                if st.stop {
                    drop(st);
                    decoder.discard_picture(pic);
                    break 'worker;
                }
                if !st.released_tokens.is_empty() {
                    std::mem::swap(&mut st.released_tokens, &mut token_scratch);
                    drop(st);
                    for tok in token_scratch.drain(..) {
                        if tok != 0 {
                            decoder.release_buffer(tok);
                        }
                    }
                    shared.drain_evicted_from_decoder(&mut decoder);
                    update_vram(&decoder);
                    continue;
                }
                if st.max_width_dirty {
                    let mw = st.max_width;
                    st.max_width_dirty = false;
                    drop(st);
                    decoder.set_max_width(mw);
                    shared.drain_evicted_from_decoder(&mut decoder);
                    update_vram(&decoder);
                    continue;
                }
                if st.force_redraw {
                    forced_mid_pace = true;
                    break;
                }
                if st.paused || st.rate <= 0.0 {
                    // Paused mid-pacing-sleep: hold `pic` in `ready` without allocating an OutputRing slot.
                    drop(st);
                    ready.push_front(pic);
                    continue 'worker;
                }
                if (st.rate - cur_rate).abs() > 1e-4 || (st.slew - cur_slew).abs() > 1e-4 {
                    cur_rate = st.rate;
                    cur_slew = st.slew;
                    continue;
                }
                if wait.is_zero() {
                    // Within `PRE_CONVERT_LEAD` of deadline: if the previous frame is still unconsumed
                    // in `st.latest`, wait up to `deadline` so the main thread can take it and release
                    // its buffer back into the 2-slot OutputRing before we convert the next frame.
                    let remain = deadline.saturating_duration_since(Instant::now());
                    if st.latest.is_some() && !remain.is_zero() {
                        let (st_after, _) =
                            shared.cv.wait_timeout(st, remain).unwrap_or_else(|e| e.into_inner());
                        if st_after.stop {
                            drop(st_after);
                            decoder.discard_picture(pic);
                            break 'worker;
                        }
                        if (st_after.paused || st_after.rate <= 0.0) && !st_after.force_redraw {
                            drop(st_after);
                            ready.push_front(pic);
                            continue 'worker;
                        }
                        cur_rate = st_after.rate;
                        cur_slew = st_after.slew;
                        continue;
                    }
                    break;
                }
                let (st_after, _) = shared.cv.wait_timeout(st, wait).unwrap_or_else(|e| e.into_inner());
                if st_after.stop {
                    drop(st_after);
                    decoder.discard_picture(pic);
                    break 'worker;
                }
                if (st_after.paused || st_after.rate <= 0.0) && !st_after.force_redraw {
                    drop(st_after);
                    ready.push_front(pic);
                    continue 'worker;
                }
                cur_rate = st_after.rate;
                cur_slew = st_after.slew;
            }
        }

        // Stage 3: drain any just-arrived tokens, then convert ONE picture to DMA-BUF.
        shared.drain_released_tokens(&mut decoder, &mut token_scratch);
        let frame = match decoder.convert_picture(pic) {
            Ok(frame) => {
                shared.drain_evicted_from_decoder(&mut decoder);
                update_vram(&decoder);
                frame
            }
            Err(err) => {
                shared.drain_evicted_from_decoder(&mut decoder);
                shared.publish_terminal(WorkerTerminal::Fallback(format!(
                    "vulkan compute convert error: {err}"
                )));
                break 'worker;
            }
        };

        // Stage 4: finish any remaining <= 2ms wait up to exact deadline (and advance clock once).
        if !clock_advanced {
            if produced_any && !paused && !forced_mid_pace {
                loop {
                    let now = Instant::now();
                    let Some(deadline) = clock.next_deadline(continuous_pts_us, now, cur_rate, cur_slew)
                    else {
                        break;
                    };
                    let wait = deadline.saturating_duration_since(now);
                    let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                    if st.stop {
                        drop(st);
                        if frame.token != 0 {
                            decoder.release_buffer(frame.token);
                        }
                        drop(frame.owned_fds);
                        break 'worker;
                    }
                    if !st.released_tokens.is_empty() {
                        std::mem::swap(&mut st.released_tokens, &mut token_scratch);
                        drop(st);
                        for tok in token_scratch.drain(..) {
                            if tok != 0 {
                                decoder.release_buffer(tok);
                            }
                        }
                        shared.drain_evicted_from_decoder(&mut decoder);
                        update_vram(&decoder);
                        continue;
                    }
                    if st.force_redraw {
                        drop(st);
                        clock.reset();
                        let _ = clock.next_deadline(continuous_pts_us, Instant::now(), cur_rate, cur_slew);
                        break;
                    }
                    if st.paused || st.rate <= 0.0 {
                        drop(st);
                        pending_converted = Some((frame, pass_pts_us, continuous_pts_us));
                        continue 'worker;
                    }
                    if (st.rate - cur_rate).abs() > 1e-4 || (st.slew - cur_slew).abs() > 1e-4 {
                        cur_rate = st.rate;
                        cur_slew = st.slew;
                        continue;
                    }
                    let (st_after, _) = shared.cv.wait_timeout(st, wait).unwrap_or_else(|e| e.into_inner());
                    if st_after.stop {
                        drop(st_after);
                        if frame.token != 0 {
                            decoder.release_buffer(frame.token);
                        }
                        drop(frame.owned_fds);
                        break 'worker;
                    }
                    if (st_after.paused || st_after.rate <= 0.0) && !st_after.force_redraw {
                        drop(st_after);
                        pending_converted = Some((frame, pass_pts_us, continuous_pts_us));
                        continue 'worker;
                    }
                    cur_rate = st_after.rate;
                    cur_slew = st_after.slew;
                }
            } else {
                // Anchor pacing clock at Frame 0 or forced redraw.
                if forced_mid_pace {
                    clock.reset();
                }
                let _ = clock.next_deadline(continuous_pts_us, Instant::now(), cur_rate, cur_slew);
            }
        }

        let published = VulkanFrame {
            desc: frame.desc,
            owned_fds: frame.owned_fds,
            token: frame.token,
            pts_secs: pass_pts_us as f64 / 1_000_000.0,
            native_size: frame.native_size,
            frame_rate: info.frame_rate,
        };
        produced_any = true;
        shared.publish_frame(published, &mut decoder);
        update_vram(&decoder);
    }

    // Discard every unconsumed DPB picture and release every queued DMA-BUF token before
    // dropping `decoder` and its `Arc<VkContext>` clone so Vulkan destroys to exact 0 MiB VRAM.
    for pic in ready.drain(..) {
        decoder.discard_picture(pic);
    }
    for pic in decode_batch.drain(..) {
        decoder.discard_picture(pic);
    }
    if let Some((frame, _, _)) = pending_converted.take() {
        if frame.token != 0 {
            decoder.release_buffer(frame.token);
        }
        drop(frame.owned_fds);
    }
    let leftover = {
        let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::swap(&mut st.released_tokens, &mut token_scratch);
        st.latest.take()
    };
    if let Some(f) = leftover {
        if f.token != 0 {
            decoder.release_buffer(f.token);
        }
        drop(f.owned_fds);
    }
    for tok in token_scratch.drain(..) {
        if tok != 0 {
            decoder.release_buffer(tok);
        }
    }
    shared.drain_evicted_from_decoder(&mut decoder);
    drop(decoder);
    drop(demuxer);
    shared.vram_bytes.store(0, Ordering::Release);
}

/// Per-stream native Vulkan Video decode session backed by [`VkDecoder`] on a
/// dedicated `"vk-video"` worker thread.
struct NativeVulkanSession {
    path: PathBuf,
    codec: VkCodec,
    info: VideoInfo,
    allowed_xr24: Vec<u64>,
    allowed_ar24: Vec<u64>,
    waker: Option<Waker>,
    max_width: u32,
    rate: f32,
    slew: f64,
    paused: bool,
    worker: Option<ActiveWorker>,
}

impl NativeVulkanSession {
    fn open(ctx: Arc<VkContext>, config: &VulkanOpenConfig) -> Result<Self, String> {
        let demuxer = demux::open(&config.path)?;
        let info = demuxer.info().clone();
        let codec = codec_to_vk(&info.codec)
            .ok_or_else(|| format!("codec {} is not supported by Vulkan Video", info.codec.name()))?;
        if !ctx.supports_codec(codec) {
            return Err(format!("Vulkan device does not support {} decode", codec.name()));
        }
        if !ctx.supports_dmabuf_export() {
            return Err("Vulkan device lacks DMA-BUF external memory export".to_owned());
        }
        let decoder = VkDecoder::new(
            ctx,
            codec,
            info.width,
            info.height,
            config.max_width,
            config.allowed_modifiers_xr24.clone(),
            config.allowed_modifiers_ar24.clone(),
        )?;
        let worker = Self::spawn_worker(
            demuxer,
            decoder,
            info.clone(),
            config.max_width,
            config.start_secs,
            config.rate,
            1.0,
            config.paused,
            config.waker.clone(),
        )?;
        Ok(Self {
            path: config.path.clone(),
            codec,
            info,
            allowed_xr24: config.allowed_modifiers_xr24.clone(),
            allowed_ar24: config.allowed_modifiers_ar24.clone(),
            waker: config.waker.clone(),
            max_width: config.max_width,
            rate: config.rate,
            slew: 1.0,
            paused: config.paused,
            worker: Some(worker),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_worker(
        demuxer: Box<dyn Demuxer>,
        decoder: VkDecoder,
        info: VideoInfo,
        max_width: u32,
        start_secs: f64,
        rate: f32,
        slew: f64,
        paused: bool,
        waker: Option<Waker>,
    ) -> Result<ActiveWorker, String> {
        let shared = Arc::new(WorkerShared {
            vram_bytes: AtomicU64::new(decoder.vram_bytes()),
            fresh: AtomicBool::new(false),
            state: Mutex::new(WorkerState {
                stop: false,
                paused,
                rate,
                slew,
                max_width,
                max_width_dirty: false,
                force_redraw: paused,
                released_tokens: Vec::with_capacity(4),
                evicted_buffers: Vec::with_capacity(4),
                latest: None,
                terminal: None,
            }),
            cv: Condvar::new(),
            waker,
        });
        let worker_shared = Arc::clone(&shared);
        let handle = thread::Builder::new()
            .name("vk-video".to_owned())
            .spawn(move || run_decode_worker(worker_shared, demuxer, decoder, info, start_secs))
            .map_err(|e| format!("failed to spawn vk-video worker thread: {e}"))?;
        Ok(ActiveWorker { shared, join: Some(handle) })
    }
}

impl VulkanDecodeSession for NativeVulkanSession {
    fn has_audio_track(&self) -> bool {
        self.info.has_audio
    }

    fn loop_duration(&self) -> Option<f64> {
        self.info
            .edit_span
            .filter(|e| e.simple)
            .and_then(|e| e.segment_duration)
            .or(self.info.duration)
            .map(|d| d.as_secs_f64())
            .filter(|d| d.is_finite() && *d > 0.0)
    }

    fn native_size(&self) -> Option<(u32, u32)> {
        (self.info.width > 0 && self.info.height > 0).then_some((self.info.width, self.info.height))
    }

    fn source_width(&self) -> Option<u32> {
        (self.info.width > 0).then_some(self.info.width)
    }

    fn frame_rate(&self) -> Option<f64> {
        self.info.frame_rate.filter(|fps| fps.is_finite() && *fps > 0.0)
    }

    fn has_fresh_frame(&self) -> bool {
        self.worker.as_ref().is_some_and(|w| w.shared.fresh.load(Ordering::Acquire))
    }

    fn poll_frame(&mut self, force_redraw: bool) -> VulkanPollOutcome {
        self.wait_frame(force_redraw, Duration::ZERO)
    }

    fn wait_frame(&mut self, force_redraw: bool, timeout: Duration) -> VulkanPollOutcome {
        let Some(worker) = &self.worker else {
            return VulkanPollOutcome::None;
        };
        wait_worker_frame(&worker.shared, force_redraw, timeout)
    }

    fn release_token(&mut self, token: u64) {
        if token == 0 {
            return;
        }
        if let Some(worker) = &self.worker {
            {
                let mut st = worker.shared.state.lock().unwrap_or_else(|e| e.into_inner());
                st.released_tokens.push(token);
            }
            worker.shared.cv.notify_one();
        }
    }

    fn take_evicted_buffers(&mut self) -> Vec<u64> {
        let Some(worker) = &self.worker else {
            return Vec::new();
        };
        let mut st = worker.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.evicted_buffers.is_empty() { Vec::new() } else { std::mem::take(&mut st.evicted_buffers) }
    }

    fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        if let Some(worker) = &self.worker {
            {
                let mut st = worker.shared.state.lock().unwrap_or_else(|e| e.into_inner());
                st.paused = paused;
            }
            worker.shared.cv.notify_one();
        }
    }

    fn set_max_width(&mut self, max_width: u32) {
        self.max_width = max_width;
        if let Some(worker) = &self.worker {
            {
                let mut st = worker.shared.state.lock().unwrap_or_else(|e| e.into_inner());
                st.max_width = max_width;
                st.max_width_dirty = true;
            }
            worker.shared.cv.notify_one();
        }
    }

    fn set_rate(&mut self, rate: f32) {
        self.rate = rate;
        if let Some(worker) = &self.worker {
            {
                let mut st = worker.shared.state.lock().unwrap_or_else(|e| e.into_inner());
                st.rate = rate;
            }
            worker.shared.cv.notify_one();
        }
    }

    fn set_slew(&mut self, slew: f64) {
        self.slew = slew;
        if let Some(worker) = &self.worker {
            {
                let mut st = worker.shared.state.lock().unwrap_or_else(|e| e.into_inner());
                st.slew = slew;
            }
            worker.shared.cv.notify_one();
        }
    }

    fn teardown_for_pause(&mut self) {
        if let Some(mut worker) = self.worker.take() {
            worker.stop_and_join();
        }
    }

    fn resume_from_pause(
        &mut self,
        start_secs: f64,
        runtime: &dyn VulkanRuntimeInstance,
    ) -> Result<(), String> {
        self.teardown_for_pause();
        let native = runtime
            .as_any()
            .downcast_ref::<NativeVulkanRuntime>()
            .ok_or_else(|| "unexpected Vulkan runtime instance type".to_owned())?;
        let ctx = Arc::clone(&native.ctx);
        let demuxer = demux::open(&self.path)?;
        let decoder = VkDecoder::new(
            ctx,
            self.codec,
            self.info.width,
            self.info.height,
            self.max_width,
            self.allowed_xr24.clone(),
            self.allowed_ar24.clone(),
        )?;
        let worker = Self::spawn_worker(
            demuxer,
            decoder,
            self.info.clone(),
            self.max_width,
            start_secs,
            self.rate,
            self.slew,
            self.paused,
            self.waker.clone(),
        )?;
        self.worker = Some(worker);
        Ok(())
    }

    fn vram_bytes(&self) -> u64 {
        self.worker.as_ref().map_or(0, |w| w.shared.vram_bytes.load(Ordering::Acquire))
    }
}

impl Drop for NativeVulkanSession {
    fn drop(&mut self) {
        self.teardown_for_pause();
    }
}

/// Polls `shared` for a ready frame or terminal event, waiting up to `timeout` on
/// `shared.cv` when `timeout > Duration::ZERO`.
fn wait_worker_frame(shared: &WorkerShared, force_redraw: bool, timeout: Duration) -> VulkanPollOutcome {
    let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    if force_redraw && st.latest.is_none() && st.terminal.is_none() && !st.force_redraw {
        st.force_redraw = true;
        shared.cv.notify_one();
    }
    if !timeout.is_zero() {
        let deadline = Instant::now() + timeout;
        while st.latest.is_none() && st.terminal.is_none() && !st.stop {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let (next_st, res) = shared
                .cv
                .wait_timeout(st, deadline.saturating_duration_since(now))
                .unwrap_or_else(|e| e.into_inner());
            st = next_st;
            if res.timed_out() {
                break;
            }
        }
    }
    if let Some(frame) = st.latest.take() {
        if st.terminal.is_none() {
            shared.fresh.store(false, Ordering::Release);
        }
        shared.cv.notify_one();
        return VulkanPollOutcome::Frame(frame);
    }
    if let Some(term) = st.terminal.take() {
        shared.fresh.store(false, Ordering::Release);
        return match term {
            WorkerTerminal::Fallback(reason) => VulkanPollOutcome::Fallback(reason),
            WorkerTerminal::Ended => VulkanPollOutcome::Ended,
        };
    }
    shared.fresh.store(false, Ordering::Release);
    VulkanPollOutcome::None
}

/// Production [`VulkanRuntimeFactory`] wired to the shared `vk` Vulkan Video core.
struct NativeVulkanFactory;

impl VulkanRuntimeFactory for NativeVulkanFactory {
    fn create_runtime(&self, drm: Option<&DrmDeviceId>) -> Result<Box<dyn VulkanRuntimeInstance>, String> {
        let ctx = VkContext::create(drm.cloned())?;
        log::debug!(
            "vulkan video initialized on {} ({}, drm={:?})",
            ctx.driver.device_name,
            ctx.driver.driver_name,
            ctx.drm_device_id()
        );
        Ok(Box::new(NativeVulkanRuntime { ctx }))
    }

    fn open_session(
        &self,
        runtime: &dyn VulkanRuntimeInstance,
        config: &VulkanOpenConfig,
    ) -> Result<Box<dyn VulkanDecodeSession>, String> {
        let native = runtime
            .as_any()
            .downcast_ref::<NativeVulkanRuntime>()
            .ok_or_else(|| "unexpected Vulkan runtime instance type".to_owned())?;
        let session = NativeVulkanSession::open(Arc::clone(&native.ctx), config)?;
        Ok(Box::new(session))
    }
}

/// Lazy shared Vulkan instance + device pool owned by [`super::VideoHub`].
///
/// Tracks the number of live, untrimmed Vulkan decode streams. Once `active_sessions` drops
/// to `0` (on Tier-3 `trim_paused()` or when the last Vulkan stream drops), `destroy_if_idle`
/// drops `runtime`, destroying both `VkDevice` and `VkInstance` to reclaim `0 MiB` VRAM.
pub(crate) struct VulkanDevicePool {
    factory: Box<dyn VulkanRuntimeFactory>,
    runtime: Option<Box<dyn VulkanRuntimeInstance>>,
    active_sessions: usize,
}

impl VulkanDevicePool {
    /// Creates a lazy pool backed by the native Vulkan Video runtime factory.
    pub(crate) fn new() -> Self {
        Self::with_factory(Box::new(NativeVulkanFactory))
    }

    /// Creates a lazy pool backed by an explicit factory (used for integration and CPU tests).
    pub(crate) fn with_factory(factory: Box<dyn VulkanRuntimeFactory>) -> Self {
        Self { factory, runtime: None, active_sessions: 0 }
    }

    /// Lazily initializes the shared Vulkan runtime and opens one decode session.
    ///
    /// On session open failure when no other session is active, drops any newly created
    /// runtime immediately so a failed probe never leaks an idle `VkInstance`.
    pub(crate) fn open_session(
        &mut self,
        config: &VulkanOpenConfig,
    ) -> Result<Box<dyn VulkanDecodeSession>, String> {
        if self.runtime.is_none() {
            self.runtime = Some(self.factory.create_runtime(config.drm_device.as_ref())?);
        }
        let runtime = self.runtime.as_deref().expect("runtime initialized above");
        match self.factory.open_session(runtime, config) {
            Ok(session) => {
                self.active_sessions += 1;
                Ok(session)
            }
            Err(err) => {
                self.destroy_if_idle();
                Err(err)
            }
        }
    }

    /// Lazily re-initializes the shared Vulkan runtime (if dropped at Tier-3) and resumes
    /// `session` at `start_secs`, incrementing `active_sessions` on success.
    pub(crate) fn resume_session(
        &mut self,
        session: &mut dyn VulkanDecodeSession,
        drm: Option<&DrmDeviceId>,
        start_secs: f64,
    ) -> Result<(), String> {
        if self.runtime.is_none() {
            self.runtime = Some(self.factory.create_runtime(drm)?);
        }
        let runtime = self.runtime.as_deref().expect("runtime initialized above");
        match session.resume_from_pause(start_secs, runtime) {
            Ok(()) => {
                self.active_sessions += 1;
                Ok(())
            }
            Err(err) => {
                self.destroy_if_idle();
                Err(err)
            }
        }
    }

    /// Marks one session inactive (entered Tier-3 pause or dropped) and immediately tears
    /// down the shared `VkDevice` + `VkInstance` if zero active sessions remain.
    pub(crate) fn release_session(&mut self) -> bool {
        self.active_sessions = self.active_sessions.saturating_sub(1);
        self.destroy_if_idle()
    }

    /// Destroys the shared Vulkan runtime (`VkDevice` + `VkInstance`) when zero active
    /// untrimmed streams remain. Returns `true` if a live runtime was dropped.
    pub(crate) fn destroy_if_idle(&mut self) -> bool {
        if self.active_sessions == 0 && self.runtime.is_some() {
            self.runtime = None;
            true
        } else {
            false
        }
    }

    /// Number of active (untrimmed) Vulkan decode sessions currently sharing this pool.
    #[allow(dead_code)]
    pub(crate) fn active_sessions(&self) -> usize {
        self.active_sessions
    }

    /// Whether a shared Vulkan `VkInstance` + `VkDevice` is currently resident.
    #[allow(dead_code)]
    pub(crate) fn has_live_runtime(&self) -> bool {
        self.runtime.is_some()
    }
}

/// Latest decoded DMA-BUF frame leased by [`VulkanBackend`], shared cleanly between
/// OpenGL rendering and zero-GL direct `zwp_linux_dmabuf_v1` Wayland presentation.
struct CurrentFrame {
    desc: DmaBufDesc,
    owned_fds: Vec<OwnedFd>,
    token: u64,
    native_size: (u32, u32),
    gl_imported: bool,
    gl_fence: Option<glow::Fence>,
}

/// Superseded output-ring lease waiting for prior OpenGL draws to finish before
/// returning its token to the 2-buffer `OutputRing`.
struct RetiringGlLease {
    token: u64,
    fence: glow::Fence,
    _owned_fds: Vec<OwnedFd>,
}

/// Maximum evicted DMA-BUF `buffer_id`s retained in [`EvictedIdQueue`] awaiting drain by
/// the Wayland direct-presentation cache (`DmabufBufferCache`).
const MAX_PENDING_EVICTED_IDS: usize = 64;

/// Bounded, deduplicated FIFO queue of destroyed `OutputRing` DMA-BUF `buffer_id`s
/// forwarded from the decode worker to the compositor's `wl_buffer` cache.
#[derive(Debug, Default)]
struct EvictedIdQueue {
    ids: Vec<u64>,
}

impl EvictedIdQueue {
    fn push(&mut self, id: u64) {
        if id == 0 || self.ids.contains(&id) {
            return;
        }
        if self.ids.len() >= MAX_PENDING_EVICTED_IDS {
            self.ids.remove(0);
        }
        self.ids.push(id);
    }

    fn extend(&mut self, ids: impl IntoIterator<Item = u64>) {
        for id in ids {
            self.push(id);
        }
    }

    fn take(&mut self) -> Vec<u64> {
        if self.ids.is_empty() { Vec::new() } else { std::mem::take(&mut self.ids) }
    }
}

/// Pure-CPU refcount table tracking active Wayland `DirectDmaBuf` holds per `token`
/// across one or more outputs (e.g. dual monitors presenting the same frame).
#[derive(Debug, Default)]
struct DirectHoldTracker {
    entries: Vec<(u64, u32)>,
}

impl DirectHoldTracker {
    fn pin(&mut self, token: u64) {
        if token == 0 {
            return;
        }
        if let Some((_, count)) = self.entries.iter_mut().find(|(t, _)| *t == token) {
            *count = count.saturating_add(1);
        } else {
            self.entries.push((token, 1));
        }
    }

    /// Decrements `token`'s direct hold count, returning `true` only when `token` was
    /// tracked and its refcount just dropped to `0`.
    fn release(&mut self, token: u64) -> bool {
        let Some(pos) = self.entries.iter().position(|(t, _)| *t == token) else {
            return false;
        };
        if self.entries[pos].1 > 1 {
            self.entries[pos].1 -= 1;
            false
        } else {
            self.entries.swap_remove(pos);
            true
        }
    }

    fn is_held(&self, token: u64) -> bool {
        self.entries.iter().any(|&(t, count)| t == token && count > 0)
    }

    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn drain_tokens(&mut self) -> Vec<u64> {
        self.entries.drain(..).map(|(t, _)| t).collect()
    }
}

/// Pure-CPU guard deciding whether `VulkanBackend::trim_paused` may tear down the
/// decode session and `VkContext` without invalidating live direct-DMA-BUF `wl_buffer`s.
fn can_trim_paused(ended: bool, paused: bool, trimmed: bool, has_direct_holds: bool) -> bool {
    !ended && paused && !trimmed && !has_direct_holds
}

/// Read-only presence probe for the cached GL texture (never flips `gl_sampled_since_fence`).
fn probe_gl_texture<T>(slot: Option<&T>) -> bool {
    slot.is_some()
}

/// Borrowing accessor for the cached GL texture that records sampling in `sampled_flag`.
fn borrow_gl_texture<'a, T>(slot: Option<&'a T>, sampled_flag: &Cell<bool>) -> Option<&'a T> {
    let tex = slot?;
    sampled_flag.set(true);
    Some(tex)
}

/// Duplicates `src_fds` (`F_DUPFD_CLOEXEC`) and remaps `desc.planes[..plane_count]` to
/// point at the freshly owned descriptors for independent direct Wayland attachment.
fn clone_dmabuf_fds(
    mut desc: DmaBufDesc,
    src_fds: &[OwnedFd],
) -> Result<(DmaBufDesc, Vec<OwnedFd>), std::io::Error> {
    let mut new_fds = Vec::with_capacity(src_fds.len());
    for fd in src_fds {
        new_fds.push(fd.try_clone()?);
    }
    let plane_count = usize::from(desc.plane_count).min(desc.planes.len());
    for plane in &mut desc.planes[..plane_count] {
        if let Some(idx) = src_fds.iter().position(|f| f.as_raw_fd() == plane.fd) {
            plane.fd = new_fds[idx].as_raw_fd();
        }
    }
    Ok((desc, new_fds))
}

/// Pure-CPU predicate deciding whether `token` is free to return to `OutputRing`.
fn token_is_pinned(
    token: u64,
    current_token: Option<u64>,
    direct_holds: &DirectHoldTracker,
    retiring_gl_tokens: impl IntoIterator<Item = u64>,
) -> bool {
    current_token == Some(token)
        || direct_holds.is_held(token)
        || retiring_gl_tokens.into_iter().any(|t| t == token)
}

/// Zero-CUDA Vulkan Video backend for one [`super::VideoStream`].
pub(crate) struct VulkanBackend {
    gl: Gl,
    pool: Rc<RefCell<VulkanDevicePool>>,
    session: Box<dyn VulkanDecodeSession>,
    dmabuf_cache: DmaBufTextureCache,
    current: Option<CurrentFrame>,
    direct_holds: DirectHoldTracker,
    pending_evicted_dmabuf_ids: EvictedIdQueue,
    retiring_gl: Vec<RetiringGlLease>,
    /// Set whenever `texture()` is borrowed; cleared by `mark_gl_drawn()` so scene video
    /// textures (which sample `texture()` without calling `mark_gl_drawn()`) still get a
    /// protective `GLsync` fence on frame retirement.
    gl_sampled_since_fence: Cell<bool>,
    audio_companion: Option<Sound>,
    path: PathBuf,
    audio_wanted: bool,
    volume: f32,
    rate: f32,
    paused: bool,
    trimmed: bool,
    /// `true` after Tier-3 resume until the first post-resume video frame decodes,
    /// preventing `audio_companion` from starting ahead of seek/preroll.
    awaiting_resume_frame: bool,
    ended: bool,
    fallback_reason: Option<String>,
    first_frame_decoded: bool,
    current_pts_secs: f64,
    native_size: Option<(u32, u32)>,
    frame_rate: Option<f64>,
    max_width: u32,
    accounted_vram: u64,
    last_audio_seek: Option<Instant>,
    last_slew: f64,
}

/// Computes the EGL `GL_TEXTURE_2D` DMA-BUF modifier allowlist for `fourcc`.
///
/// When `EGL_EXT_image_dma_buf_import_modifiers` is absent, restricts Vulkan export strictly
/// to [`DRM_FORMAT_MOD_LINEAR`] so `OutputRing` never picks a tiled modifier that EGL rejects.
fn allowed_2d_modifiers(gl: &Gl, fourcc: u32) -> Vec<u64> {
    if gl.caps().dmabuf_modifiers {
        gl.query_dmabuf_2d_modifiers(fourcc)
    } else {
        vec![DRM_FORMAT_MOD_LINEAR]
    }
}

impl VulkanBackend {
    /// Opens a zero-CUDA Vulkan Video stream on `gl` when DMA-BUF `GL_TEXTURE_2D` import is supported.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn open(
        gl: &Gl,
        pool: &Rc<RefCell<VulkanDevicePool>>,
        path: &Path,
        options: &VideoOptions,
        waker: Option<Waker>,
        start_secs: f64,
        rate: f32,
        paused: bool,
    ) -> Result<Self, String> {
        if gl.caps().software {
            return Err("software OpenGL context cannot use Vulkan Video".to_owned());
        }
        if !gl.caps().dmabuf_import {
            return Err("EGL DMA-BUF GL_TEXTURE_2D import is unavailable".to_owned());
        }
        let config = VulkanOpenConfig {
            path: path.to_owned(),
            drm_device: gl.drm_device().cloned(),
            allowed_modifiers_xr24: allowed_2d_modifiers(gl, DRM_FORMAT_XRGB8888),
            allowed_modifiers_ar24: allowed_2d_modifiers(gl, DRM_FORMAT_ARGB8888),
            max_width: options.max_width,
            start_secs: if start_secs.is_finite() && start_secs > 0.0 { start_secs } else { 0.0 },
            rate: sanitize_rate(rate),
            paused,
            waker,
        };
        let session = pool.borrow_mut().open_session(&config)?;
        let native_size = session.native_size();
        let frame_rate = session.frame_rate();
        let initial_vram = session.vram_bytes();
        let mut backend = Self {
            gl: gl.clone(),
            pool: pool.clone(),
            session,
            dmabuf_cache: DmaBufTextureCache::new(),
            current: None,
            direct_holds: DirectHoldTracker::default(),
            pending_evicted_dmabuf_ids: EvictedIdQueue::default(),
            retiring_gl: Vec::with_capacity(4),
            gl_sampled_since_fence: Cell::new(false),
            audio_companion: None,
            path: path.to_owned(),
            audio_wanted: options.audio && options.volume > 0.0,
            volume: sanitize_volume(options.volume),
            rate: config.rate,
            paused,
            trimmed: false,
            awaiting_resume_frame: false,
            ended: false,
            fallback_reason: None,
            first_frame_decoded: false,
            current_pts_secs: config.start_secs,
            native_size,
            frame_rate,
            max_width: options.max_width,
            accounted_vram: 0,
            last_audio_seek: None,
            last_slew: 1.0,
        };
        backend.sync_vram_accounting(initial_vram);
        Ok(backend)
    }

    fn sync_vram_accounting(&mut self, new_bytes: u64) {
        if new_bytes == self.accounted_vram {
            return;
        }
        let delta = if new_bytes >= self.accounted_vram {
            (new_bytes - self.accounted_vram).min(i64::MAX as u64) as i64
        } else {
            -((self.accounted_vram - new_bytes).min(i64::MAX as u64) as i64)
        };
        self.gl.account(MemoryClass::Video, delta);
        self.accounted_vram = new_bytes;
    }

    fn is_token_pinned(&self, token: u64) -> bool {
        token_is_pinned(
            token,
            self.current.as_ref().map(|c| c.token),
            &self.direct_holds,
            self.retiring_gl.iter().map(|r| r.token),
        )
    }

    fn release_token_if_unpinned(&mut self, token: u64) {
        if token != 0 && !self.is_token_pinned(token) {
            self.session.release_token(token);
        }
    }

    /// Drains destroyed `OutputRing` buffer IDs into `DmaBufTextureCache::evict` AND queues
    /// them for the Wayland direct-presentation `wl_buffer` cache (`take_evicted_dmabuf_ids`),
    /// preventing zombie DMA-BUF BO pinning in both GL and direct modes; also refreshes
    /// `MemoryClass::Video` accounting.
    fn sync_live_vram_and_evictions(&mut self) {
        let evicted = self.session.take_evicted_buffers();
        if !evicted.is_empty() {
            let evict_gl = !self.dmabuf_cache.is_empty();
            for id in evicted {
                if evict_gl {
                    self.dmabuf_cache.evict(id);
                }
                self.pending_evicted_dmabuf_ids.push(id);
            }
        }
        if !self.trimmed && !self.ended {
            let vram = self.session.vram_bytes();
            self.sync_vram_accounting(vram);
        }
    }

    /// Drains all destroyed `OutputRing` DMA-BUF `buffer_id`s queued for Wayland
    /// `DmabufBufferCache` eviction (pulling any fresh worker evictions first).
    pub(crate) fn take_evicted_dmabuf_ids(&mut self) -> Vec<u64> {
        self.sync_live_vram_and_evictions();
        self.pending_evicted_dmabuf_ids.take()
    }

    /// Non-blocking poll of any in-flight `GLsync` fences on superseded frames, releasing
    /// their `OutputRing` tokens as soon as the GPU finishes sampling them.
    fn drain_retiring_gl(&mut self) {
        if self.retiring_gl.is_empty() {
            return;
        }
        let mut released_tokens = Vec::new();
        let mut i = 0;
        while i < self.retiring_gl.len() {
            if self.gl.poll_sync_signaled(self.retiring_gl[i].fence) {
                let done = self.retiring_gl.swap_remove(i);
                self.gl.delete_sync(done.fence);
                drop(done._owned_fds);
                released_tokens.push(done.token);
            } else {
                i += 1;
            }
        }
        for token in released_tokens {
            self.release_token_if_unpinned(token);
        }
    }

    /// Retires a superseded `CurrentFrame`, gating its `OutputRing` token release behind
    /// `GLsync` completion if OpenGL sampled it and behind `direct_holds` if Wayland still
    /// scans it out.
    fn retire_current(&mut self, prev: CurrentFrame) {
        let sampled_after_fence = self.gl_sampled_since_fence.replace(false);
        if prev.gl_imported {
            if !sampled_after_fence {
                if let Some(fence) = prev.gl_fence {
                    if self.gl.poll_sync_signaled(fence) {
                        self.gl.delete_sync(fence);
                    } else {
                        self.retiring_gl.push(RetiringGlLease {
                            token: prev.token,
                            fence,
                            _owned_fds: prev.owned_fds,
                        });
                        return;
                    }
                }
            } else {
                if let Some(old_fence) = prev.gl_fence {
                    self.gl.delete_sync(old_fence);
                }
                if let Some(fence) = self.gl.fence_sync() {
                    self.retiring_gl.push(RetiringGlLease {
                        token: prev.token,
                        fence,
                        _owned_fds: prev.owned_fds,
                    });
                    return;
                }
            }
        } else if let Some(old_fence) = prev.gl_fence {
            self.gl.delete_sync(old_fence);
        }
        drop(prev.owned_fds);
        self.release_token_if_unpinned(prev.token);
    }

    /// Mandatory teardown order before `teardown_for_pause` / `VkDevice` destroy:
    /// delete all `GLsync` fences, clear `DmaBufTextureCache` + `glFinish`, then release
    /// every unique leased token back to `OutputRing`.
    fn teardown_leases_and_gl(&mut self) {
        self.gl_sampled_since_fence.set(false);
        let mut tokens: Vec<u64> = Vec::with_capacity(4);
        let mut push_unique = |tok: u64| {
            if tok != 0 && !tokens.contains(&tok) {
                tokens.push(tok);
            }
        };
        let prev_current = self.current.take();
        if let Some(cur) = &prev_current {
            if let Some(fence) = cur.gl_fence {
                self.gl.delete_sync(fence);
            }
            push_unique(cur.token);
        }
        for lease in self.retiring_gl.drain(..) {
            self.gl.delete_sync(lease.fence);
            push_unique(lease.token);
        }
        for tok in self.direct_holds.drain_tokens() {
            push_unique(tok);
        }
        self.dmabuf_cache.release_for_device_destroy(&self.gl);
        drop(prev_current);
        for tok in tokens {
            self.session.release_token(tok);
        }
        let evicted = self.session.take_evicted_buffers();
        self.pending_evicted_dmabuf_ids.extend(evicted);
    }

    fn apply_slew(&mut self, slew: f64) {
        if (slew - self.last_slew).abs() >= 1e-4 {
            self.last_slew = slew;
            self.session.set_slew(slew);
        }
    }

    /// Starts, updates, pauses, or tears down the lazy audio-only `libmpv` companion.
    ///
    /// Guarantees `mpv::api()` is NEVER touched while muted, zero-volume, silent, or
    /// used as a scene texture (`audio_wanted == false`).
    fn sync_audio_companion(&mut self) {
        let audible = self.audio_wanted && self.volume > 0.0 && self.session.has_audio_track();
        if !audible || self.trimmed {
            if self.audio_companion.take().is_some() {
                self.last_audio_seek = None;
                self.apply_slew(1.0);
            }
            return;
        }
        let effective_paused = self.paused || self.rate <= 0.0;
        if let Some(sound) = &mut self.audio_companion {
            sound.set_volume(self.volume);
            sound.set_speed(self.rate);
            sound.set_paused(effective_paused);
            if effective_paused {
                self.apply_slew(1.0);
            }
            return;
        }
        // Only spawn once Frame 0 (or post-Tier-3 resume frame) has decoded and playback runs unpaused.
        if !self.first_frame_decoded || self.awaiting_resume_frame || effective_paused {
            return;
        }
        self.audio_companion =
            spawn_audio_companion(&self.path, self.current_pts_secs, self.rate, self.volume);
        self.last_audio_seek = None;
    }

    fn poll_audio_sync(&mut self, now: Instant) {
        let Some(sound) = &mut self.audio_companion else {
            return;
        };
        sound.poll_events();
        if sound.is_ended() {
            self.audio_companion = None;
            self.last_audio_seek = None;
            self.apply_slew(1.0);
            return;
        }
        if self.paused || self.rate <= 0.0 || !self.first_frame_decoded {
            self.apply_slew(1.0);
            return;
        }
        let Some(audio_pos) = sound.extrapolated_pos(now, self.rate) else {
            return;
        };
        let period = sound.copy_len().or_else(|| self.session.loop_duration());
        match compute_av_sync_action(self.current_pts_secs, audio_pos, period, self.last_audio_seek, now) {
            AvSyncAction::Slew(slew) => self.apply_slew(slew),
            AvSyncAction::SeekAudio(target) => {
                sound.seek_absolute(target);
                self.last_audio_seek = Some(now);
                self.apply_slew(1.0);
            }
        }
    }

    fn ensure_resumed(&mut self) -> bool {
        if self.ended {
            return false;
        }
        if !self.trimmed {
            return true;
        }
        let drm = self.gl.drm_device().cloned();
        let resumed =
            self.pool.borrow_mut().resume_session(&mut *self.session, drm.as_ref(), self.current_pts_secs);
        match resumed {
            Ok(()) => {
                self.trimmed = false;
                self.awaiting_resume_frame = true;
                let vram = self.session.vram_bytes();
                self.sync_vram_accounting(vram);
                true
            }
            Err(reason) => {
                self.fallback_reason = Some(format!("vulkan resume failed: {reason}"));
                false
            }
        }
    }

    /// Marks the backend permanently ended after a failed software fallback, tearing down
    /// GL DMA-BUF caches, worker thread, and pool session so `VkContext` is released.
    pub(crate) fn mark_ended(&mut self) {
        self.audio_companion = None;
        self.last_audio_seek = None;
        self.last_slew = 1.0;
        self.awaiting_resume_frame = false;
        self.teardown_leases_and_gl();
        finalize_ended_session(
            &mut self.ended,
            &mut self.trimmed,
            &mut self.fallback_reason,
            &mut *self.session,
            &self.pool,
        );
        self.sync_vram_accounting(0);
    }

    /// Drains non-blocking audio companion events, signaled GL fences, and worker evictions
    /// without pulling a new video frame.
    pub(crate) fn drain_events(&mut self) {
        if self.ended {
            return;
        }
        self.poll_audio_sync(Instant::now());
        self.drain_retiring_gl();
        self.sync_live_vram_and_evictions();
    }

    /// Polls the decode worker for a new DMA-BUF frame without touching OpenGL or
    /// `DmaBufTextureCache`. Returns `true` when a newer frame arrived.
    pub(crate) fn poll_worker_only(&mut self, force: bool) -> bool {
        if self.ended || self.fallback_reason.is_some() {
            return false;
        }
        let now = Instant::now();
        self.poll_audio_sync(now);
        self.drain_retiring_gl();
        self.sync_live_vram_and_evictions();

        let needs_restore = self.trimmed && (force || !self.paused);
        if needs_restore && !self.ensure_resumed() {
            return false;
        }
        if self.trimmed {
            return false;
        }

        let restore_wait = force && self.current.is_none() && self.first_frame_decoded;
        let outcome = if restore_wait {
            self.session.wait_frame(true, TIER3_RESTORE_WAIT)
        } else {
            self.session.poll_frame(false)
        };
        match outcome {
            VulkanPollOutcome::None => false,
            VulkanPollOutcome::Ended => {
                self.mark_ended();
                false
            }
            VulkanPollOutcome::Fallback(reason) => {
                self.fallback_reason = Some(reason);
                false
            }
            VulkanPollOutcome::Frame(frame) => {
                let next = CurrentFrame {
                    desc: frame.desc,
                    owned_fds: frame.owned_fds,
                    token: frame.token,
                    native_size: frame.native_size,
                    gl_imported: false,
                    gl_fence: None,
                };
                if let Some(prev) = self.current.replace(next) {
                    self.retire_current(prev);
                }
                if frame.native_size.0 > 0 && frame.native_size.1 > 0 {
                    self.native_size = Some(frame.native_size);
                }
                if frame.frame_rate.is_some_and(|fps| fps.is_finite() && fps > 0.0) {
                    self.frame_rate = frame.frame_rate;
                }
                if frame.pts_secs.is_finite() && frame.pts_secs >= 0.0 {
                    self.current_pts_secs = frame.pts_secs;
                }
                self.first_frame_decoded = true;
                self.awaiting_resume_frame = false;
                self.sync_live_vram_and_evictions();
                self.sync_audio_companion();
                true
            }
        }
    }

    /// Polls the decode worker for a new DMA-BUF frame and imports it into [`DmaBufTextureCache`].
    ///
    /// Returns `true` when a new frame arrived and `VideoStream::serial` should advance.
    pub(crate) fn poll_or_redraw(&mut self, force: bool) -> bool {
        let advanced = self.poll_worker_only(force);
        if self.ended || self.fallback_reason.is_some() {
            return false;
        }
        let needs_import = self
            .current
            .as_ref()
            .is_some_and(|cur| !cur.gl_imported || self.dmabuf_cache.current().is_none());
        if needs_import {
            let desc = self.current.as_ref().expect("checked above").desc;
            match self.dmabuf_cache.import(&self.gl, &desc) {
                Ok(_) => {
                    if let Some(cur) = self.current.as_mut() {
                        cur.gl_imported = true;
                    }
                }
                Err(error) => {
                    if let Some(failed) = self.current.take() {
                        self.retire_current(failed);
                    }
                    self.fallback_reason = Some(format!("EGL DMA-BUF import failed: {error}"));
                    return false;
                }
            }
        }
        advanced
    }

    /// Pins and returns a duplicated [`DirectDmaBuf`] handle for the current decoded frame
    /// without importing into OpenGL's `DmaBufTextureCache`.
    pub(crate) fn acquire_current_direct(&mut self) -> Option<DirectDmaBuf> {
        if self.ended || self.trimmed || self.fallback_reason.is_some() {
            return None;
        }
        let cur = self.current.as_ref()?;
        let (desc, fds) = match clone_dmabuf_fds(cur.desc, &cur.owned_fds) {
            Ok(cloned) => cloned,
            Err(err) => {
                log::warn!("dup direct DMA-BUF fd failed: {err}");
                return None;
            }
        };
        let token = cur.token;
        let native_size = cur.native_size;
        self.direct_holds.pin(token);
        Some(DirectDmaBuf { desc, fds, token, native_size })
    }

    /// Decrements the Wayland direct-presentation refcount for `token`, releasing it back
    /// to the worker's `OutputRing` once no direct hold, current frame, or GL fence needs it.
    pub(crate) fn release_direct_token(&mut self, token: u64) {
        self.drain_retiring_gl();
        self.sync_live_vram_and_evictions();
        if self.direct_holds.release(token) {
            self.release_token_if_unpinned(token);
        }
    }

    /// Prepares the stream for switching from direct Wayland DMA-BUF presentation back to
    /// OpenGL rendering without touching GL until the subsequent `draw()` runs.
    pub(crate) fn flush_direct_to_gl(&mut self) {
        self.drain_retiring_gl();
        self.sync_live_vram_and_evictions();
    }

    /// Records a non-blocking `GLsync` fence on the current frame after an OpenGL draw
    /// sampled its imported DMA-BUF texture, and drains any already-signaled retiring fences.
    pub(crate) fn mark_gl_drawn(&mut self) {
        if let Some(cur) = self.current.as_mut()
            && cur.gl_imported
        {
            if let Some(old_fence) = cur.gl_fence.take() {
                self.gl.delete_sync(old_fence);
            }
            cur.gl_fence = self.gl.fence_sync();
            self.gl_sampled_since_fence.set(false);
        }
        self.drain_retiring_gl();
    }

    /// Takes any pending fallback reason requesting seamless swap to zero-CUDA `MpvBackend`.
    pub(crate) fn take_fallback_reason(&mut self) -> Option<String> {
        self.fallback_reason.take()
    }

    pub(crate) fn has_fresh_frame(&self) -> bool {
        !self.ended && !self.trimmed && self.session.has_fresh_frame()
    }

    pub(crate) fn has_frame(&self) -> bool {
        self.current.is_some() || self.dmabuf_cache.current().is_some()
    }

    /// Read-only check whether an imported `GL_TEXTURE_2D` is resident in `dmabuf_cache`,
    /// without marking `gl_sampled_since_fence` as sampled.
    pub(crate) fn has_gl_texture(&self) -> bool {
        probe_gl_texture(self.dmabuf_cache.current())
    }

    pub(crate) fn texture(&self) -> Option<&Texture> {
        borrow_gl_texture(self.dmabuf_cache.current(), &self.gl_sampled_since_fence)
    }

    pub(crate) fn size(&self) -> Option<(u32, u32)> {
        self.dmabuf_cache
            .current()
            .map(|t| (t.width, t.height))
            .or_else(|| self.current.as_ref().map(|c| (c.desc.width, c.desc.height)))
    }

    pub(crate) fn native_size(&self) -> Option<(u32, u32)> {
        self.native_size.or_else(|| self.session.native_size())
    }

    pub(crate) fn target_size(&self) -> Option<(u32, u32)> {
        let (w, h) = self.native_size()?;
        Some(clamp_dimensions(w, h, self.max_width))
    }

    pub(crate) fn source_width(&self) -> Option<u32> {
        self.session.source_width().or_else(|| self.native_size.map(|(w, _)| w))
    }

    pub(crate) fn frame_rate(&self) -> Option<f64> {
        self.frame_rate.or_else(|| self.session.frame_rate())
    }

    pub(crate) fn ended(&self) -> bool {
        self.ended
    }

    pub(crate) fn current_pos(&self) -> f64 {
        self.current_pts_secs
    }

    pub(crate) fn set_max_width(&mut self, max_width: u32) {
        self.max_width = max_width;
        if !self.ended {
            self.session.set_max_width(max_width);
        }
    }

    pub(crate) fn set_paused(&mut self, paused: bool) {
        if self.ended || self.paused == paused {
            return;
        }
        self.paused = paused;
        if paused {
            // Reclaim non-active EGLImage cache slots immediately on Tier-1 pause (even when
            // `pause_vram = false`) while keeping the displayed frozen texture resident.
            if !self.dmabuf_cache.is_empty() {
                let active = self.dmabuf_cache.active_buffer_id();
                self.dmabuf_cache.evict_all_except(active);
            }
        } else if self.trimmed {
            self.session.set_paused(false);
            let _ = self.ensure_resumed();
            return;
        }
        if !self.trimmed {
            self.session.set_paused(paused);
        }
        self.drain_retiring_gl();
        self.sync_live_vram_and_evictions();
        self.sync_audio_companion();
    }

    pub(crate) fn set_audio(&mut self, on: bool) {
        self.audio_wanted = on;
        if !self.ended {
            self.sync_audio_companion();
        }
    }

    pub(crate) fn set_volume(&mut self, volume: f32) {
        self.volume = sanitize_volume(volume);
        if !self.ended {
            self.sync_audio_companion();
        }
    }

    pub(crate) fn set_speed(&mut self, speed: f32) {
        let rate = sanitize_rate(speed);
        self.rate = rate;
        if !self.ended {
            self.session.set_rate(rate);
            self.sync_audio_companion();
        }
    }

    /// Tier-3 pause VRAM eviction: destroys imported DMA-BUF GL textures (`glFinish`),
    /// drops the audio companion, tears down `VkVideoSessionKHR` + DPB + output ring,
    /// and destroys the shared `VkDevice` + `VkInstance` if zero active streams remain.
    ///
    /// Refuses to tear down while any Wayland output still holds a live direct DMA-BUF
    /// `wl_buffer` lease (`!self.direct_holds.is_empty()`).
    pub(crate) fn trim_paused(&mut self) -> bool {
        if !can_trim_paused(self.ended, self.paused, self.trimmed, !self.direct_holds.is_empty()) {
            return false;
        }
        self.audio_companion = None;
        self.last_audio_seek = None;
        self.last_slew = 1.0;
        self.awaiting_resume_frame = false;

        let had_frame = self.current.is_some() || !self.dmabuf_cache.is_empty();
        // Mandatory teardown order: delete GLsyncs + destroy GL textures & EGLImages + glFinish
        // BEFORE releasing output tokens, joining worker, or destroying VkDevice & VkInstance.
        self.teardown_leases_and_gl();
        self.session.teardown_for_pause();
        self.sync_vram_accounting(0);
        self.trimmed = true;
        let dropped_runtime = self.pool.borrow_mut().release_session();
        had_frame || dropped_runtime || self.first_frame_decoded
    }
}

impl Drop for VulkanBackend {
    fn drop(&mut self) {
        self.audio_companion = None;
        self.teardown_leases_and_gl();
        if !self.trimmed {
            self.session.teardown_for_pause();
            self.trimmed = true;
            let _ = self.pool.borrow_mut().release_session();
        }
        self.sync_vram_accounting(0);
    }
}

fn finalize_ended_session(
    ended: &mut bool,
    trimmed: &mut bool,
    fallback_reason: &mut Option<String>,
    session: &mut dyn VulkanDecodeSession,
    pool: &Rc<RefCell<VulkanDevicePool>>,
) {
    *ended = true;
    *fallback_reason = None;
    if !*trimmed {
        session.teardown_for_pause();
        *trimmed = true;
        let _ = pool.borrow_mut().release_session();
    }
}

fn sanitize_volume(volume: f32) -> f32 {
    if volume.is_finite() { volume.clamp(0.0, 100.0) } else { 0.0 }
}

fn sanitize_rate(rate: f32) -> f32 {
    if rate.is_finite() && rate >= 0.0 { rate.clamp(0.0, 100.0) } else { 1.0 }
}

fn spawn_audio_companion(path: &Path, start_secs: f64, rate: f32, volume: f32) -> Option<Sound> {
    let mut held_file = File::open(path).ok();
    let alias = held_file.as_ref().map(|file| format!("/proc/self/fd/{}", file.as_raw_fd()));
    let tape = tape::of(path, alias.as_deref().map_or(path, Path::new));
    if tape.copy.is_none() {
        held_file = None;
    }
    Sound::play_synced(&tape.address, held_file, tape.copy, start_secs, rate, volume, false)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    struct MockRuntime {
        drops: Arc<AtomicUsize>,
    }

    impl VulkanRuntimeInstance for MockRuntime {
        fn as_any(&self) -> &dyn Any {
            self
        }
    }

    impl Drop for MockRuntime {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::AcqRel);
        }
    }

    struct MockSession {
        teardowns: Arc<AtomicUsize>,
        resumes: Arc<AtomicUsize>,
        vram: u64,
    }

    impl VulkanDecodeSession for MockSession {
        fn has_audio_track(&self) -> bool {
            false
        }
        fn loop_duration(&self) -> Option<f64> {
            Some(10.0)
        }
        fn native_size(&self) -> Option<(u32, u32)> {
            Some((1920, 1080))
        }
        fn source_width(&self) -> Option<u32> {
            Some(1920)
        }
        fn frame_rate(&self) -> Option<f64> {
            Some(60.0)
        }
        fn has_fresh_frame(&self) -> bool {
            false
        }
        fn poll_frame(&mut self, _force_redraw: bool) -> VulkanPollOutcome {
            VulkanPollOutcome::None
        }
        fn release_token(&mut self, _token: u64) {}
        fn set_paused(&mut self, _paused: bool) {}
        fn set_max_width(&mut self, _max_width: u32) {}
        fn set_rate(&mut self, _rate: f32) {}
        fn set_slew(&mut self, _slew: f64) {}
        fn teardown_for_pause(&mut self) {
            self.teardowns.fetch_add(1, Ordering::AcqRel);
            self.vram = 0;
        }
        fn resume_from_pause(
            &mut self,
            _start_secs: f64,
            _runtime: &dyn VulkanRuntimeInstance,
        ) -> Result<(), String> {
            self.resumes.fetch_add(1, Ordering::AcqRel);
            self.vram = 24 * 1024 * 1024;
            Ok(())
        }
        fn vram_bytes(&self) -> u64 {
            self.vram
        }
    }

    struct MockFactory {
        created: Arc<AtomicUsize>,
        dropped: Arc<AtomicUsize>,
        teardowns: Arc<AtomicUsize>,
        resumes: Arc<AtomicUsize>,
        fail_open: bool,
    }

    impl VulkanRuntimeFactory for MockFactory {
        fn create_runtime(
            &self,
            _drm: Option<&DrmDeviceId>,
        ) -> Result<Box<dyn VulkanRuntimeInstance>, String> {
            self.created.fetch_add(1, Ordering::AcqRel);
            Ok(Box::new(MockRuntime { drops: self.dropped.clone() }))
        }

        fn open_session(
            &self,
            _runtime: &dyn VulkanRuntimeInstance,
            _config: &VulkanOpenConfig,
        ) -> Result<Box<dyn VulkanDecodeSession>, String> {
            if self.fail_open {
                return Err("unsupported profile".to_owned());
            }
            Ok(Box::new(MockSession {
                teardowns: self.teardowns.clone(),
                resumes: self.resumes.clone(),
                vram: 24 * 1024 * 1024,
            }))
        }
    }

    fn dummy_config() -> VulkanOpenConfig {
        VulkanOpenConfig {
            path: PathBuf::from("/tmp/nonexistent.mp4"),
            drm_device: None,
            allowed_modifiers_xr24: Vec::new(),
            allowed_modifiers_ar24: Vec::new(),
            max_width: 1920,
            start_secs: 0.0,
            rate: 1.0,
            paused: false,
            waker: None,
        }
    }

    #[test]
    fn codec_mapping_accepts_all_four_vulkan_codecs_and_rejects_vp8() {
        assert_eq!(codec_to_vk(&Codec::H264), Some(VkCodec::H264));
        assert_eq!(codec_to_vk(&Codec::Hevc), Some(VkCodec::H265));
        assert_eq!(codec_to_vk(&Codec::Vp9), Some(VkCodec::Vp9));
        assert_eq!(codec_to_vk(&Codec::Av1), Some(VkCodec::Av1));
        assert_eq!(codec_to_vk(&Codec::Vp8), None);
        assert_eq!(codec_to_vk(&Codec::Other("mpeg4".to_owned())), None);
    }

    #[test]
    fn pacing_clock_schedules_rates_slew_stalls_and_loop_continuity() {
        let t0 = Instant::now();
        let mut clock = PacingClock::new(Some(60.0));
        // Frame 0 always displays immediately.
        assert_eq!(clock.next_deadline(0, t0, 1.0, 1.0), None);
        // 100 ms ahead at 1x speed -> deadline ~100 ms later.
        let due = clock.next_deadline(100_000, t0 + Duration::from_millis(10), 1.0, 1.0).unwrap();
        let wait_ms = due.duration_since(t0).as_millis();
        assert!((99..=101).contains(&wait_ms), "wait_ms={wait_ms}");
        // Due at t0 + 100 ms.
        assert_eq!(clock.next_deadline(100_000, t0 + Duration::from_millis(100), 1.0, 1.0), None);

        // Doubling speed halves remaining wait from the re-anchored moment without jumping.
        let due_2x = clock.next_deadline(200_000, t0 + Duration::from_millis(100), 2.0, 1.0).unwrap();
        let delta_2x = due_2x.duration_since(t0 + Duration::from_millis(100)).as_millis();
        assert!((49..=51).contains(&delta_2x), "delta_2x={delta_2x}");

        // Large stall (> 0.5 s) re-anchors instead of emitting a catch-up burst.
        let t_resume = t0 + Duration::from_secs(5);
        assert_eq!(clock.next_deadline(200_000, t_resume, 1.0, 1.0), None);
        let after_stall = clock.next_deadline(300_000, t_resume, 1.0, 1.0).unwrap();
        let after_ms = after_stall.duration_since(t_resume).as_millis();
        assert!((99..=101).contains(&after_ms), "after_ms={after_ms}");
    }

    #[test]
    fn loop_duration_prefers_simple_elst_or_frames_end_for_mkv() {
        let mp4_info = VideoInfo {
            width: 1920,
            height: 1080,
            duration: Some(Duration::from_secs(12)),
            frame_rate: Some(60.0),
            codec: Codec::H264,
            has_audio: true,
            edit_span: Some(demux::EditSpan {
                lead_in: Duration::ZERO,
                media_start: Duration::ZERO,
                segment_duration: Some(Duration::from_secs(10)),
                simple: true,
            }),
        };
        assert_eq!(compute_loop_duration_us(&mp4_info, None, false, 9_983_333, 16_667), 10_000_000);
        // MKV where container duration comes from a longer audio track uses observed frames_end.
        let mkv_info = VideoInfo { edit_span: None, ..mp4_info };
        assert_eq!(
            compute_loop_duration_us(&mkv_info, Some(Duration::from_secs(8)), true, 7_950_000, 16_667),
            8_000_000
        );
    }

    #[test]
    fn av_sync_deadband_smooth_slew_wrap_and_resync_cooldown() {
        let t0 = Instant::now();
        // Inside 25 ms deadband -> exact nominal rate 1.0.
        assert_eq!(compute_av_sync_action(2.010, 2.000, Some(10.0), None, t0), AvSyncAction::Slew(1.0));
        assert_eq!(compute_av_sync_action(2.000, 2.020, Some(10.0), None, t0), AvSyncAction::Slew(1.0));

        // Video ahead by +100 ms -> gentle slowdown (< 1.0).
        let AvSyncAction::Slew(slow) = compute_av_sync_action(2.100, 2.000, Some(10.0), None, t0) else {
            panic!("expected smooth slew");
        };
        assert!((slow - 0.975).abs() < 1e-6, "slow={slow}");

        // Video behind across loop wrap boundary (video=9.95, audio=0.05 -> drift = -0.10s) -> gentle speedup.
        let AvSyncAction::Slew(fast) = compute_av_sync_action(9.950, 0.050, Some(10.0), None, t0) else {
            panic!("expected smooth slew");
        };
        assert!((fast - 1.025).abs() < 1e-6, "fast={fast}");

        // Moderate drift clamps at [0.96, 1.04].
        assert_eq!(
            compute_av_sync_action(2.400, 2.000, Some(10.0), None, t0),
            AvSyncAction::Slew(AV_SLEW_MIN)
        );
        assert_eq!(
            compute_av_sync_action(2.000, 2.400, Some(10.0), None, t0),
            AvSyncAction::Slew(AV_SLEW_MAX)
        );

        // Large drift (> 0.50 s) triggers audio seek, then obeys 2 s cooldown.
        assert_eq!(compute_av_sync_action(5.0, 2.0, Some(10.0), None, t0), AvSyncAction::SeekAudio(5.0));
        let t_soon = t0 + Duration::from_millis(500);
        assert_eq!(
            compute_av_sync_action(5.0, 2.0, Some(10.0), Some(t0), t_soon),
            AvSyncAction::Slew(AV_SLEW_MIN)
        );
        let t_later = t0 + AV_RESYNC_COOLDOWN;
        assert_eq!(
            compute_av_sync_action(5.0, 2.0, Some(10.0), Some(t0), t_later),
            AvSyncAction::SeekAudio(5.0)
        );

        // Non-finite positions never poison the clock.
        assert_eq!(compute_av_sync_action(f64::NAN, 1.0, Some(10.0), None, t0), AvSyncAction::Slew(1.0));
    }

    #[test]
    fn device_pool_lazy_lifecycle_destroys_instance_only_when_zero_active() {
        let created = Arc::new(AtomicUsize::new(0));
        let dropped = Arc::new(AtomicUsize::new(0));
        let teardowns = Arc::new(AtomicUsize::new(0));
        let resumes = Arc::new(AtomicUsize::new(0));

        let mut pool = VulkanDevicePool::with_factory(Box::new(MockFactory {
            created: created.clone(),
            dropped: dropped.clone(),
            teardowns: teardowns.clone(),
            resumes: resumes.clone(),
            fail_open: false,
        }));

        // Lazy: zero Vulkan instance until the first session opens.
        assert!(!pool.has_live_runtime());
        assert_eq!(created.load(Ordering::Acquire), 0);

        let mut s1 = pool.open_session(&dummy_config()).expect("s1");
        let mut s2 = pool.open_session(&dummy_config()).expect("s2");
        assert!(pool.has_live_runtime());
        assert_eq!(pool.active_sessions(), 2);
        assert_eq!(created.load(Ordering::Acquire), 1);

        // Trimming s1 keeps the shared VkDevice + VkInstance alive while s2 runs.
        s1.teardown_for_pause();
        assert!(!pool.release_session());
        assert!(pool.has_live_runtime());
        assert_eq!(pool.active_sessions(), 1);
        assert_eq!(dropped.load(Ordering::Acquire), 0);

        // Trimming s2 drops active_sessions to 0 -> VkDevice + VkInstance destroyed immediately (0 MiB!).
        s2.teardown_for_pause();
        assert!(pool.release_session());
        assert!(!pool.has_live_runtime());
        assert_eq!(pool.active_sessions(), 0);
        assert_eq!(dropped.load(Ordering::Acquire), 1);

        // Resuming s1 lazily recreates the shared Vulkan runtime.
        pool.resume_session(&mut *s1, None, 3.5).expect("resume s1");
        assert!(pool.has_live_runtime());
        assert_eq!(pool.active_sessions(), 1);
        assert_eq!(created.load(Ordering::Acquire), 2);
        assert_eq!(resumes.load(Ordering::Acquire), 1);

        assert!(pool.release_session());
        assert_eq!(dropped.load(Ordering::Acquire), 2);
    }

    #[test]
    fn device_pool_drops_newly_created_runtime_on_failed_first_open() {
        let created = Arc::new(AtomicUsize::new(0));
        let dropped = Arc::new(AtomicUsize::new(0));
        let mut pool = VulkanDevicePool::with_factory(Box::new(MockFactory {
            created: created.clone(),
            dropped: dropped.clone(),
            teardowns: Arc::new(AtomicUsize::new(0)),
            resumes: Arc::new(AtomicUsize::new(0)),
            fail_open: true,
        }));

        assert!(pool.open_session(&dummy_config()).is_err());
        assert_eq!(created.load(Ordering::Acquire), 1);
        assert_eq!(dropped.load(Ordering::Acquire), 1);
        assert!(!pool.has_live_runtime());
        assert_eq!(pool.active_sessions(), 0);
    }

    #[test]
    fn wait_worker_frame_wakes_immediately_on_frame_or_fallback_and_respects_timeout() {
        let shared = Arc::new(WorkerShared {
            vram_bytes: AtomicU64::new(0),
            fresh: AtomicBool::new(false),
            state: Mutex::new(WorkerState {
                stop: false,
                paused: true,
                rate: 1.0,
                slew: 1.0,
                max_width: 0,
                max_width_dirty: false,
                force_redraw: false,
                released_tokens: Vec::new(),
                evicted_buffers: Vec::new(),
                latest: None,
                terminal: None,
            }),
            cv: Condvar::new(),
            waker: None,
        });

        // Non-blocking poll returns None immediately and sets `force_redraw`.
        assert!(matches!(wait_worker_frame(&shared, true, Duration::ZERO), VulkanPollOutcome::None));
        assert!(shared.state.lock().unwrap().force_redraw);

        // Bounded wait wakes promptly when the worker publishes a resumed frame.
        let producer = Arc::clone(&shared);
        let t = thread::spawn(move || {
            thread::sleep(Duration::from_millis(15));
            {
                let mut st = producer.state.lock().unwrap();
                st.force_redraw = false;
                st.latest = Some(VulkanFrame {
                    desc: DmaBufDesc::single_plane(
                        7,
                        640,
                        360,
                        DRM_FORMAT_XRGB8888,
                        DRM_FORMAT_MOD_LINEAR,
                        -1,
                        0,
                        640 * 4,
                    ),
                    owned_fds: Vec::new(),
                    token: 42,
                    pts_secs: 2.5,
                    native_size: (640, 360),
                    frame_rate: Some(60.0),
                });
            }
            producer.cv.notify_all();
        });
        let start = Instant::now();
        let outcome = wait_worker_frame(&shared, true, Duration::from_millis(500));
        t.join().unwrap();
        assert!(start.elapsed() < Duration::from_millis(250));
        match outcome {
            VulkanPollOutcome::Frame(frame) => {
                assert_eq!(frame.desc.buffer_id, 7);
                assert_eq!(frame.token, 42);
                assert!((frame.pts_secs - 2.5).abs() < 1e-9);
            }
            _ => panic!("expected Frame from wait_worker_frame"),
        }

        // Bounded wait wakes immediately on Fallback terminal event too.
        shared.publish_terminal(WorkerTerminal::Fallback("unsupported 4:4:4".to_owned()));
        match wait_worker_frame(&shared, false, Duration::from_millis(500)) {
            VulkanPollOutcome::Fallback(msg) => assert!(msg.contains("4:4:4")),
            _ => panic!("expected Fallback"),
        }

        // Bounded wait returns None cleanly on timeout when nothing arrives.
        let t_out = Instant::now();
        assert!(matches!(
            wait_worker_frame(&shared, false, Duration::from_millis(15)),
            VulkanPollOutcome::None
        ));
        assert!(t_out.elapsed() >= Duration::from_millis(10));
    }

    #[test]
    fn ended_fallback_tears_down_session_and_releases_runtime_once() {
        let created = Arc::new(AtomicUsize::new(0));
        let dropped = Arc::new(AtomicUsize::new(0));
        let teardowns = Arc::new(AtomicUsize::new(0));
        let resumes = Arc::new(AtomicUsize::new(0));

        let pool = Rc::new(RefCell::new(VulkanDevicePool::with_factory(Box::new(MockFactory {
            created: created.clone(),
            dropped: dropped.clone(),
            teardowns: teardowns.clone(),
            resumes: resumes.clone(),
            fail_open: false,
        }))));

        let mut session = pool.borrow_mut().open_session(&dummy_config()).expect("session");
        assert!(pool.borrow().has_live_runtime());
        assert_eq!(pool.borrow().active_sessions(), 1);

        let mut ended = false;
        let mut trimmed = false;
        let mut fallback_reason = Some("software fallback failed".to_owned());

        // Failed fallback marks ended, clears pending fallback_reason, tears down the
        // decode session, and destroys the idle VkContext immediately (0 MiB).
        finalize_ended_session(&mut ended, &mut trimmed, &mut fallback_reason, &mut *session, &pool);
        assert!(ended);
        assert!(trimmed);
        assert_eq!(fallback_reason, None);
        assert_eq!(teardowns.load(Ordering::Acquire), 1);
        assert!(!pool.borrow().has_live_runtime());
        assert_eq!(pool.borrow().active_sessions(), 0);
        assert_eq!(dropped.load(Ordering::Acquire), 1);

        // Subsequent teardown (e.g. Drop after mark_ended) is a strict no-op.
        finalize_ended_session(&mut ended, &mut trimmed, &mut fallback_reason, &mut *session, &pool);
        assert_eq!(teardowns.load(Ordering::Acquire), 1);
        assert_eq!(dropped.load(Ordering::Acquire), 1);
    }

    #[test]
    fn direct_hold_refcounts_and_gl_retire_gate_release_token_once() {
        let mut holds = DirectHoldTracker::default();
        let mut current: Option<u64> = Some(10);
        let mut retiring_gl: Vec<u64> = Vec::new();
        let mut released: Vec<u64> = Vec::new();

        // Two outputs borrow token 10 via direct DMA-BUF presentation.
        holds.pin(10);
        holds.pin(10);
        assert!(token_is_pinned(10, current, &holds, retiring_gl.iter().copied()));

        // Frame 11 supersedes Frame 10, while GL also still has an unsignaled draw on 10.
        current = Some(11);
        retiring_gl.push(10);
        assert!(token_is_pinned(10, current, &holds, retiring_gl.iter().copied()));

        // Output A releases 10 -> count 2 -> 1 (still pinned by Output B + GL).
        assert!(!holds.release(10));
        assert!(token_is_pinned(10, current, &holds, retiring_gl.iter().copied()));

        // Output B releases 10 -> count 1 -> 0, but GL fence still pending!
        assert!(holds.release(10));
        assert!(token_is_pinned(10, current, &holds, retiring_gl.iter().copied()));

        // Duplicate stale release of 10 is a strict no-op.
        assert!(!holds.release(10));

        // GL fence signals -> 10 is now completely unpinned and releases exactly once.
        retiring_gl.retain(|&t| t != 10);
        if !token_is_pinned(10, current, &holds, retiring_gl.iter().copied()) {
            released.push(10);
        }
        assert_eq!(released, vec![10]);

        // Direct hold released while token 11 is STILL current must NOT release 11 yet.
        holds.pin(11);
        assert!(holds.release(11));
        assert!(token_is_pinned(11, current, &holds, retiring_gl.iter().copied()));
        // Replacing current with Frame 12 now makes 11 unpinned -> releases immediately.
        current = Some(12);
        if !token_is_pinned(11, current, &holds, retiring_gl.iter().copied()) {
            released.push(11);
        }
        assert_eq!(released, vec![10, 11]);
    }

    #[test]
    fn worker_evicted_buffers_deduplicate_and_latest_take_wakes_worker() {
        let shared = Arc::new(WorkerShared {
            vram_bytes: AtomicU64::new(0),
            fresh: AtomicBool::new(false),
            state: Mutex::new(WorkerState {
                stop: false,
                paused: false,
                rate: 1.0,
                slew: 1.0,
                max_width: 0,
                max_width_dirty: false,
                force_redraw: false,
                released_tokens: Vec::new(),
                evicted_buffers: Vec::new(),
                latest: Some(VulkanFrame {
                    desc: DmaBufDesc::single_plane(
                        99,
                        320,
                        180,
                        DRM_FORMAT_XRGB8888,
                        DRM_FORMAT_MOD_LINEAR,
                        -1,
                        0,
                        320 * 4,
                    ),
                    owned_fds: Vec::new(),
                    token: 5,
                    pts_secs: 1.0,
                    native_size: (320, 180),
                    frame_rate: Some(60.0),
                }),
                terminal: None,
            }),
            cv: Condvar::new(),
            waker: None,
        });

        shared.push_evicted_buffers(vec![0, 11, 12, 11, 0, 13]);
        let drained = std::mem::take(&mut shared.state.lock().unwrap().evicted_buffers);
        assert_eq!(drained, vec![11, 12, 13]);

        // Taking `latest` via `wait_worker_frame` wakes a worker sleeping while `st.latest.is_some()`.
        let waiter = Arc::clone(&shared);
        let t = thread::spawn(move || {
            let st = waiter.state.lock().unwrap();
            let start = Instant::now();
            let (st_after, _) =
                waiter.cv.wait_timeout_while(st, Duration::from_millis(500), |s| s.latest.is_some()).unwrap();
            assert!(st_after.latest.is_none());
            start.elapsed()
        });
        thread::sleep(Duration::from_millis(15));
        assert!(matches!(wait_worker_frame(&shared, false, Duration::ZERO), VulkanPollOutcome::Frame(_)));
        let waited = t.join().unwrap();
        assert!(waited < Duration::from_millis(250), "worker did not wake promptly: {waited:?}");
    }

    #[test]
    fn clone_dmabuf_fds_remaps_planes_and_preserves_geometry() {
        // SAFETY: plain `eventfd(2)` syscall creating an unowned descriptor.
        let raw_fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        assert!(raw_fd >= 0);
        // SAFETY: fresh fd returned by `eventfd`.
        let owned: OwnedFd = unsafe { std::os::fd::FromRawFd::from_raw_fd(raw_fd) };
        let orig_fd = owned.as_raw_fd();
        let src_desc = DmaBufDesc::single_plane(
            77,
            1920,
            1080,
            DRM_FORMAT_XRGB8888,
            DRM_FORMAT_MOD_LINEAR,
            orig_fd,
            0,
            1920 * 4,
        );
        let (cloned_desc, cloned_fds) = clone_dmabuf_fds(src_desc, &[owned]).expect("dup fd");
        assert_eq!(cloned_fds.len(), 1);
        assert_ne!(cloned_fds[0].as_raw_fd(), orig_fd);
        assert_eq!(cloned_desc.planes[0].fd, cloned_fds[0].as_raw_fd());
        assert_eq!(cloned_desc.buffer_id, 77);
        assert_eq!((cloned_desc.width, cloned_desc.height), (1920, 1080));
        assert_eq!(cloned_desc.fourcc, DRM_FORMAT_XRGB8888);
    }

    #[test]
    fn evicted_dmabuf_id_queue_deduplicates_bounds_to_cap_and_drains() {
        let mut queue = EvictedIdQueue::default();
        assert!(queue.take().is_empty());

        // Ignores 0 and duplicates.
        queue.extend([0, 5, 6, 5, 0, 7]);
        assert_eq!(queue.take(), vec![5, 6, 7]);
        assert!(queue.take().is_empty());

        // Pushing more than MAX_PENDING_EVICTED_IDS retains the newest 64 unique IDs.
        for id in 1..=(MAX_PENDING_EVICTED_IDS as u64 + 10) {
            queue.push(id);
        }
        // Re-pushing an already queued ID is a no-op and does not evict anything.
        queue.push(MAX_PENDING_EVICTED_IDS as u64 + 5);
        let drained = queue.take();
        assert_eq!(drained.len(), MAX_PENDING_EVICTED_IDS);
        assert_eq!(drained.first().copied(), Some(11));
        assert_eq!(drained.last().copied(), Some(MAX_PENDING_EVICTED_IDS as u64 + 10));
        assert!(queue.take().is_empty());
    }

    #[test]
    fn trim_paused_guard_blocks_teardown_while_direct_holds_are_live() {
        let mut holds = DirectHoldTracker::default();
        assert!(holds.is_empty());
        assert!(can_trim_paused(false, true, false, !holds.is_empty()));
        assert!(!can_trim_paused(false, false, false, !holds.is_empty()));
        assert!(!can_trim_paused(true, true, false, !holds.is_empty()));
        assert!(!can_trim_paused(false, true, true, !holds.is_empty()));

        // Live direct Wayland DMA-BUF hold on another monitor MUST block Tier-3 trim.
        holds.pin(42);
        assert!(!holds.is_empty());
        assert!(!can_trim_paused(false, true, false, !holds.is_empty()));

        // Once the direct hold is released, Tier-3 trim is permitted again.
        assert!(holds.release(42));
        assert!(holds.is_empty());
        assert!(can_trim_paused(false, true, false, !holds.is_empty()));
    }

    #[test]
    fn has_gl_texture_read_only_probe_does_not_flip_gl_sampled_flag() {
        let sampled = Cell::new(false);
        let dummy_tex = 123u32;

        // Read-only `probe_gl_texture` (used by `VulkanBackend::has_gl_texture`) never flips `sampled`.
        assert!(!probe_gl_texture::<u32>(None));
        assert!(!sampled.get());
        assert!(probe_gl_texture(Some(&dummy_tex)));
        assert!(!sampled.get());

        // Borrowing `None` leaves `sampled` false, while borrowing `Some` marks it sampled.
        assert!(borrow_gl_texture::<u32>(None, &sampled).is_none());
        assert!(!sampled.get());
        assert_eq!(borrow_gl_texture(Some(&dummy_tex), &sampled), Some(&dummy_tex));
        assert!(sampled.get());
    }
}
