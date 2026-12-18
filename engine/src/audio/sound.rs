//! Audio-only libmpv playback for scene sound layers and synced video companions.

use std::ffi::{CStr, CString, c_char};
use std::fs::File;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::video::mpv::{self, Api};

/// `observe_property` userdata tag for asynchronous `time-pos` updates.
const USERDATA_TIME_POS: u64 = 1;

/// Sound files playing through libmpv, without video.
///
/// Nothing here waits for the player. libmpv's plain calls return when the player's
/// own thread has got to them, and that thread can stand in the audio output for as
/// long as the sound server lets it: the engine, which draws on the thread that calls,
/// would stand with it. So a change is sent and not waited for, and a player is shut
/// down on a thread of its own.
pub struct Sound {
    api: &'static Api,
    handle: *mut mpv::Handle,
    /// The volume, pause, and speed last sent: only changes are sent.
    sent: (Option<String>, Option<bool>, Option<String>),
    looping: bool,
    /// File started part way in: clear `start` on `EVENT_FILE_LOADED` so later loops start at 0.
    restart_at_zero: bool,
    /// Optional open file held until dismissal (e.g. for `/proc/self/fd/N` EDL tape aliases).
    file: Option<File>,
    /// Single-pass duration when playing an EDL tape; `None` for plain files.
    copy: Option<f64>,
    /// Most recent observed `(position_secs, observed_at)` from non-blocking `time-pos` events.
    last_pos: Option<(f64, Instant)>,
    /// Whether playback terminated (EOF without loop, error, or shutdown).
    ended: bool,
}

/// The options of a player that only plays sound.
const SETTINGS: &[(&CStr, &CStr)] = &[
    (c"vid", c"no"),
    (c"vo", c"null"),
    (c"hwdec", c"no"),
    (c"gpu-hwdec-interop", c"no"),
    (c"sid", c"no"),
    (c"osc", c"no"),
    (c"osd-level", c"0"),
    (c"input-default-bindings", c"no"),
    (c"terminal", c"no"),
    (c"msg-level", c"all=no"),
    (c"config", c"no"),
    (c"load-scripts", c"no"),
    (c"ytdl", c"no"),
    // The player's own scripts are for a window somebody sits at.
    (c"load-stats-overlay", c"no"),
    (c"load-console", c"no"),
    (c"load-osd-console", c"no"),
    (c"load-auto-profiles", c"no"),
    (c"load-select", c"no"),
    (c"load-positioning", c"no"),
    (c"load-commands", c"no"),
    (c"load-context-menu", c"no"),
    (c"audio-client-name", c"wepaper"),
    (c"audio-buffer", c"0.1"),
    (c"cache", c"no"),
    (c"demuxer-max-bytes", c"1MiB"),
    (c"demuxer-max-back-bytes", c"0"),
    (c"demuxer-readahead-secs", c"0"),
];

fn text(path: &Path) -> Option<CString> {
    CString::new(path.as_os_str().as_bytes()).ok()
}

fn level(volume: f32) -> String {
    let clamped = if volume.is_finite() { volume.clamp(0.0, 100.0) } else { 0.0 };
    format!("{clamped:.0}")
}

fn format_speed(speed: f32) -> String {
    let clamped = if speed.is_finite() { speed.clamp(0.01, 100.0) } else { 1.0 };
    format!("{clamped:.3}")
}

fn sanitize_start(secs: f64) -> f64 {
    if secs.is_finite() && secs > 0.0 { secs } else { 0.0 }
}

fn normalize_pos(position: f64, copy: Option<f64>) -> f64 {
    match copy {
        _ if !position.is_finite() => 0.0,
        Some(copy) if copy > 0.0 => position.rem_euclid(copy),
        _ => position.max(0.0),
    }
}

fn extrapolate(last: (f64, Instant), now: Instant, paused: bool, rate: f32, copy: Option<f64>) -> f64 {
    let (pos, at) = last;
    if paused || !rate.is_finite() || rate <= 0.0 {
        return normalize_pos(pos, copy);
    }
    let dt = now.saturating_duration_since(at).as_secs_f64().min(0.5);
    let advanced = pos + dt * f64::from(rate.clamp(0.01, 100.0));
    normalize_pos(advanced, copy)
}

impl Sound {
    /// Starts playing `files` one after another, over and over when `looping`, at
    /// `volume` (0 to 100). `None` when libmpv is not there.
    pub fn play(files: &[PathBuf], looping: bool, volume: f32) -> Option<Self> {
        let api = mpv::api()?;
        let files: Vec<CString> = files.iter().filter_map(|file| text(file)).collect();
        let first = files.first()?;
        let volume = level(volume);
        let volume_c = CString::new(volume.as_str()).ok()?;
        // One file loops without a gap; several are a list that starts over.
        let (one, list) = match (looping, files.len()) {
            (false, _) => (c"no", c"no"),
            (true, 1) => (c"inf", c"no"),
            (true, _) => (c"no", c"inf"),
        };
        // SAFETY: every pointer handed to libmpv is a live NUL-terminated string, and
        // every command an array of them ending in a null; the handle is checked
        // before use and shut down on the failure path.
        unsafe {
            let handle = (api.create)();
            if handle.is_null() {
                return None;
            }
            let own: [(&CStr, &CStr); 3] =
                [(c"loop-file", one), (c"loop-playlist", list), (c"volume", volume_c.as_c_str())];
            for (name, value) in SETTINGS.iter().chain(&own) {
                let _ = (api.set_option_string)(handle, name.as_ptr(), value.as_ptr());
            }
            if (api.initialize)(handle) < 0 {
                mpv::dismiss(api, handle, ());
                return None;
            }
            let mut load = [c"loadfile".as_ptr(), first.as_ptr(), std::ptr::null()];
            let mut queued = (api.command_async)(handle, 0, load.as_mut_ptr()) >= 0;
            for file in &files[1..] {
                let mut append = [c"loadfile".as_ptr(), file.as_ptr(), c"append".as_ptr(), std::ptr::null()];
                queued &= (api.command_async)(handle, 0, append.as_mut_ptr()) >= 0;
            }
            if !queued {
                mpv::dismiss(api, handle, ());
                return None;
            }
            Some(Self {
                api,
                handle,
                sent: (Some(volume), Some(false), Some("1.000".to_owned())),
                looping,
                restart_at_zero: false,
                file: None,
                copy: None,
                last_pos: None,
                ended: false,
            })
        }
    }

    /// Starts an audio-only looping companion player synced to a video stream.
    ///
    /// `source` is either a file path's bytes or a libmpv `edl://` tape address. When `source`
    /// references `/proc/self/fd/N`, pass the backing `File` as `held_file` so it remains open
    /// until the player is dismissed on drop. `copy_len` (when `Some(len)` with `len > 0.0`)
    /// wraps observed `time-pos` into `[0, len)` for taped loops.
    ///
    /// Observes `time-pos` asynchronously so [`poll_events`](Self::poll_events) and
    /// [`last_pos`](Self::last_pos) never block the render thread.
    pub fn play_synced(
        source: &[u8],
        held_file: Option<File>,
        copy_len: Option<f64>,
        start_secs: f64,
        speed: f32,
        volume: f32,
        paused: bool,
    ) -> Option<Self> {
        if source.is_empty() {
            return None;
        }
        let source_c = CString::new(source).ok()?;
        let api = mpv::api()?;
        let copy = copy_len.filter(|c| c.is_finite() && *c > 0.0);
        let start = normalize_pos(sanitize_start(start_secs), copy);
        let restart_at_zero = start > 0.001;
        let start_c = restart_at_zero.then(|| CString::new(format!("{start:.3}")).ok()).flatten();
        let volume_s = level(volume);
        let volume_c = CString::new(volume_s.as_str()).ok()?;
        let speed_s = format_speed(speed);
        let speed_c = CString::new(speed_s.as_str()).ok()?;
        let pause_c = if paused { c"yes" } else { c"no" };

        // SAFETY: every pointer passed to libmpv is a live NUL-terminated CString;
        // `handle` is validated before use and dismissed (with `held_file`) on every error path.
        unsafe {
            let handle = (api.create)();
            if handle.is_null() {
                return None;
            }
            let own: [(&CStr, &CStr); 5] = [
                (c"loop-file", c"inf"),
                (c"loop-playlist", c"no"),
                (c"volume", volume_c.as_c_str()),
                (c"speed", speed_c.as_c_str()),
                (c"pause", pause_c),
            ];
            for (name, value) in SETTINGS.iter().chain(&own) {
                let _ = (api.set_option_string)(handle, name.as_ptr(), value.as_ptr());
            }
            if let Some(start_c) = start_c.as_ref() {
                let _ = (api.set_option_string)(handle, c"start".as_ptr(), start_c.as_ptr());
            }
            if (api.initialize)(handle) < 0 {
                mpv::dismiss(api, handle, held_file);
                return None;
            }
            let _ =
                (api.observe_property)(handle, USERDATA_TIME_POS, c"time-pos".as_ptr(), mpv::FORMAT_DOUBLE);
            let mut load = [c"loadfile".as_ptr(), source_c.as_ptr(), std::ptr::null()];
            if (api.command_async)(handle, 0, load.as_mut_ptr()) < 0 {
                mpv::dismiss(api, handle, held_file);
                return None;
            }
            Some(Self {
                api,
                handle,
                sent: (Some(volume_s), Some(paused), Some(speed_s)),
                looping: true,
                restart_at_zero: start_c.is_some(),
                file: held_file,
                copy,
                last_pos: None,
                ended: false,
            })
        }
    }

    /// Convenience wrapper around [`play_synced`](Self::play_synced) for a plain file path.
    pub fn play_synced_path(
        path: &Path,
        start_secs: f64,
        speed: f32,
        volume: f32,
        paused: bool,
    ) -> Option<Self> {
        Self::play_synced(path.as_os_str().as_bytes(), None, None, start_secs, speed, volume, paused)
    }

    fn set(&self, name: &CStr, value: &str) {
        let Ok(value) = CString::new(value) else { return };
        let mut pointer: *const c_char = value.as_ptr();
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

    /// Sets the volume, 0 to 100.
    pub fn set_volume(&mut self, volume: f32) {
        let volume = level(volume);
        if self.sent.0.as_ref() != Some(&volume) {
            self.set(c"volume", &volume);
            self.sent.0 = Some(volume);
        }
    }

    /// Pauses or resumes.
    pub fn set_paused(&mut self, paused: bool) {
        if self.sent.1 != Some(paused) {
            self.set(c"pause", if paused { "yes" } else { "no" });
            self.sent.1 = Some(paused);
        }
    }

    /// Sets playback speed (`0.01` to `100.0`; `1.0` is normal). Non-finite values default to `1.0`.
    pub fn set_speed(&mut self, speed: f32) {
        let speed = format_speed(speed);
        if self.sent.2.as_ref() != Some(&speed) {
            self.set(c"speed", &speed);
            self.sent.2 = Some(speed);
        }
    }

    /// Asynchronously seeks to `secs` seconds from the start of the track (wrapped into
    /// `[0, copy_len)` when playing an EDL tape). Clears any cached [`last_pos`](Self::last_pos)
    /// until libmpv reports the post-seek position.
    pub fn seek_absolute(&mut self, secs: f64) {
        let target = normalize_pos(sanitize_start(secs), self.copy);
        let Ok(pos) = CString::new(format!("{target:.3}")) else { return };
        let mut cmd =
            [c"seek".as_ptr(), pos.as_ptr(), c"absolute".as_ptr(), c"exact".as_ptr(), std::ptr::null()];
        // SAFETY: `self.handle` is alive and every CString pointer in `cmd` outlives the call.
        unsafe { (self.api.command_async)(self.handle, 0, cmd.as_mut_ptr()) };
        self.last_pos = None;
    }

    /// Drains pending libmpv events without blocking, updating [`last_pos`](Self::last_pos),
    /// clearing one-shot `start` offsets after initial load, and tracking playback errors/EOF.
    pub fn poll_events(&mut self) {
        loop {
            // SAFETY: the handle is alive; with no time to wait the call returns at once,
            // and the event it returns is valid until the next call.
            let event = unsafe { &*(self.api.wait_event)(self.handle, 0.0) };
            match event.event_id {
                mpv::EVENT_NONE => break,
                mpv::EVENT_FILE_LOADED => {
                    if self.restart_at_zero {
                        self.restart_at_zero = false;
                        self.set(c"start", "none");
                    }
                }
                mpv::EVENT_SHUTDOWN => {
                    self.ended = true;
                    break;
                }
                mpv::EVENT_PROPERTY_CHANGE if event.reply_userdata == USERDATA_TIME_POS => {
                    let change = event.data.cast::<mpv::EventProperty>();
                    // SAFETY: `EVENT_PROPERTY_CHANGE` passes a valid `mpv_event_property` pointer;
                    // when `format == FORMAT_DOUBLE` and `data != null`, `data` points to an `f64`.
                    unsafe {
                        if !change.is_null()
                            && (*change).format == mpv::FORMAT_DOUBLE
                            && !(*change).data.is_null()
                        {
                            let raw = *(*change).data.cast::<f64>();
                            if raw.is_finite() && raw >= 0.0 {
                                self.last_pos = Some((normalize_pos(raw, self.copy), Instant::now()));
                            }
                        }
                    }
                }
                mpv::EVENT_END_FILE if !event.data.is_null() => {
                    // SAFETY: an end-file event's data is an `mpv_event_end_file`.
                    let end = unsafe { &*event.data.cast::<mpv::EndFile>() };
                    if end.reason == mpv::END_FILE_REASON_ERROR {
                        // SAFETY: libmpv returns a static string for any code.
                        let why = unsafe { CStr::from_ptr((self.api.error_string)(end.error)) };
                        log::warn!("a sound could not be played: {}", why.to_string_lossy());
                    }
                    self.ended |= end.reason == mpv::END_FILE_REASON_ERROR
                        || (end.reason == mpv::END_FILE_REASON_EOF && !self.looping);
                }
                _ => {}
            }
        }
    }

    /// Most recent observed `(position_secs, observed_at)` from libmpv (`None` before first update
    /// or while an async seek is in flight). Wrapped into `[0, copy_len)` when taped.
    pub fn last_pos(&self) -> Option<(f64, Instant)> {
        self.last_pos
    }

    /// Extrapolates the current playback position in seconds at `now` given `rate`,
    /// returning `None` before libmpv announces a position. Holds steady when paused or `rate <= 0`.
    pub fn extrapolated_pos(&self, now: Instant, rate: f32) -> Option<f64> {
        let last = self.last_pos?;
        Some(extrapolate(last, now, self.sent.1 == Some(true), rate, self.copy))
    }

    /// Single-pass duration of the active EDL tape, if opened via a tape.
    pub fn copy_len(&self) -> Option<f64> {
        self.copy
    }

    /// Signed shortest distance `video_pos - audio_pos` modulo `period` (in `[-period/2, period/2)`),
    /// or plain `video_pos - audio_pos` when `period` is `None`.
    pub fn wrap_diff(video_pos: f64, audio_pos: f64, period: Option<f64>) -> f64 {
        let raw = video_pos - audio_pos;
        if !raw.is_finite() {
            return 0.0;
        }
        match period.filter(|p| p.is_finite() && *p > 0.0) {
            Some(p) => (raw + p * 0.5).rem_euclid(p) - p * 0.5,
            None => raw,
        }
    }

    /// Whether playback has already ended, without draining the event queue again.
    pub fn is_ended(&self) -> bool {
        self.ended
    }

    /// Whether the player is done: its file played to its end (the files of a loop
    /// end too, and the loop goes on), or a file could not be played.
    ///
    /// Asked every frame: this is also what empties the player's queue of events, and a
    /// full queue takes no more changes.
    pub fn ended(&mut self) -> bool {
        self.poll_events();
        self.ended
    }
}

impl crate::scene::Player for Sound {
    fn play(files: &[PathBuf], looping: bool, volume: f32) -> Option<Self> {
        Sound::play(files, looping, volume)
    }
    fn set_volume(&mut self, volume: f32) {
        Sound::set_volume(self, volume);
    }
    fn set_paused(&mut self, paused: bool) {
        Sound::set_paused(self, paused);
    }
    fn ended(&mut self) -> bool {
        Sound::ended(self)
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        // SAFETY: the handle is alive and nothing uses it afterwards; any held backing file
        // stays alive on the dismiss thread until libmpv finishes shutting down.
        unsafe { mpv::dismiss(self.api, self.handle, self.file.take()) };
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn settings_disable_video_and_gpu_interop() {
        assert!(SETTINGS.contains(&(c"vid", c"no")));
        assert!(SETTINGS.contains(&(c"vo", c"null")));
        assert!(SETTINGS.contains(&(c"hwdec", c"no")));
        assert!(SETTINGS.contains(&(c"gpu-hwdec-interop", c"no")));
    }

    #[test]
    fn level_and_speed_clamp_and_handle_non_finite() {
        assert_eq!(level(-10.0), "0");
        assert_eq!(level(0.0), "0");
        assert_eq!(level(42.4), "42");
        assert_eq!(level(100.0), "100");
        assert_eq!(level(250.0), "100");
        assert_eq!(level(f32::NAN), "0");
        assert_eq!(level(f32::INFINITY), "0");

        assert_eq!(format_speed(0.0), "0.010");
        assert_eq!(format_speed(-2.0), "0.010");
        assert_eq!(format_speed(0.5), "0.500");
        assert_eq!(format_speed(1.0), "1.000");
        assert_eq!(format_speed(8.0), "8.000");
        assert_eq!(format_speed(500.0), "100.000");
        assert_eq!(format_speed(f32::NAN), "1.000");
        assert_eq!(format_speed(f32::INFINITY), "1.000");
    }

    #[test]
    fn start_position_and_tape_normalization() {
        assert_eq!(sanitize_start(-5.0), 0.0);
        assert_eq!(sanitize_start(f64::NAN), 0.0);
        assert_eq!(sanitize_start(f64::INFINITY), 0.0);
        assert_eq!(sanitize_start(3.25), 3.25);

        assert!((normalize_pos(22.75, Some(7.5)) - 0.25).abs() < 1e-9);
        assert_eq!(normalize_pos(-1.0, None), 0.0);
        assert_eq!(normalize_pos(f64::NAN, Some(7.5)), 0.0);
        assert_eq!(normalize_pos(4.5, Some(0.0)), 4.5);
    }

    #[test]
    fn extrapolation_scales_clamps_and_freezes_when_paused() {
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_millis(100);
        // Normal playback at 2x speed wraps across 10.0s tape boundary.
        let p = extrapolate((9.9, t0), t1, false, 2.0, Some(10.0));
        assert!((p - 0.1).abs() < 1e-6, "p={p}");
        // Paused or zero rate holds the reported position.
        assert_eq!(extrapolate((4.2, t0), t1, true, 1.0, Some(10.0)), 4.2);
        assert_eq!(extrapolate((4.2, t0), t1, false, 0.0, Some(10.0)), 4.2);
        // Stalled polling caps dt at 0.5s.
        let t_late = t0 + Duration::from_secs(10);
        let capped = extrapolate((1.0, t0), t_late, false, 1.0, None);
        assert!((capped - 1.5).abs() < 1e-6, "capped={capped}");
    }

    #[test]
    fn wrap_diff_handles_loop_boundaries() {
        assert!((Sound::wrap_diff(0.05, 9.95, Some(10.0)) - 0.10).abs() < 1e-9);
        assert!((Sound::wrap_diff(9.95, 0.05, Some(10.0)) + 0.10).abs() < 1e-9);
        assert!((Sound::wrap_diff(3.0, 3.0, Some(10.0))).abs() < 1e-9);
        assert!((Sound::wrap_diff(3.5, 3.2, None) - 0.3).abs() < 1e-9);
        assert_eq!(Sound::wrap_diff(f64::NAN, 1.0, Some(10.0)), 0.0);
    }

    #[test]
    fn play_synced_rejects_empty_and_nul_sources() {
        assert!(Sound::play_synced(b"", None, None, 0.0, 1.0, 50.0, true).is_none());
        assert!(Sound::play_synced(b"bad\0path", None, None, 0.0, 1.0, 50.0, true).is_none());
    }
}
