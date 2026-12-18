//! Deduplicated scenes, shared CPU `wl_shm` pools, engine limits, and scene activity stepping.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use wepaper_engine::scene::FrameInput;
use wepaper_engine::video::Limits;
use wepaper_engine::{SceneActivity, Wallpaper};

use super::settings::Renderer;
use super::wayland::Sheet;
use super::{
    Backend, Daemon, Slot, SlotMedia, control, fill_code, fill_to_fit, look_framing, look_visual_bits, shm,
    shrink_for_video,
};

/// Daytime-only scenes refresh at most this often when otherwise static.
const DAYTIME_IDLE_INTERVAL: Duration = Duration::from_secs(10);

/// Media-watching scenes poll for track changes at most this often when otherwise static.
const MEDIA_IDLE_INTERVAL: Duration = Duration::from_millis(500);

/// Audio-reactive scenes whose spectrum is currently silent poll at this cadence to detect sound start.
const AUDIO_SILENT_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// One simulated scene shared across every output showing the same folder, properties,
/// edits, and playback rate.
pub(super) struct SharedScene {
    pub(super) folder: PathBuf,
    pub(super) properties: BTreeMap<String, wepaper_json::Value>,
    pub(super) edits: BTreeMap<String, wepaper_json::Value>,
    pub(super) rate_bits: u32,
    pub(super) wallpaper: Wallpaper,
    pub(super) users: usize,
    pub(super) clock: f64,
    pub(super) last_tick: Instant,
    pub(super) last_daytime_draw: Instant,
    pub(super) activity: SceneActivity,
    pub(super) idle_sleeping: bool,
    pub(super) evicted: bool,
}

/// Key for sharing a single rendered `Target` across identical GPU outputs within one round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SharedGpuKey {
    pub(super) scene_id: u64,
    pub(super) size: (u32, u32),
    pub(super) fill: u8,
    pub(super) frame_bits: [u32; 3],
}

/// Key for sharing a single double-buffered `wl_shm` pool across multiple CPU outputs.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum SharedShmKey {
    Scene { scene_id: u64, size: (u32, u32), fill: u8, look_bits: [u32; 8] },
    VideoFast { stream_ptr: usize, size: (u32, u32) },
    VideoCut { stream_ptr: usize, size: (u32, u32), fill: u8, look_bits: [u32; 8] },
}

pub(super) struct SharedShmEntry {
    pub(super) key: SharedShmKey,
    pub(super) chain: shm::SharedShmChain,
    pub(super) last_used_round: u64,
    /// Monotonic counter incremented each time a new non-empty frame is written into `chain`.
    pub(super) frame_serial: u64,
    /// Damage of the most recent frame written into `chain`.
    pub(super) last_damage: shm::DamageRects,
    /// Video stream serial already copied into `chain` (avoids duplicate copies on async heads).
    pub(super) last_video_serial: u64,
    /// Retired pools are never matched by new frames and are dropped once unattached & released.
    pub(super) retired: bool,
}

pub(super) struct RenderedShared {
    pub(super) owner_id: u32,
    pub(super) back_slot: Option<usize>,
    pub(super) damage: shm::DamageRects,
    pub(super) committed_primary: bool,
    /// True when `acquire_back()` was `None` (another head still holds the back slot) so
    /// behind heads can still catch up to `last_committed_slot()` and release it.
    pub(super) back_busy: bool,
}

/// Whether `prev_shared` (`(owner_id, serial)`) is immediately prior to `(owner_id, frame_serial)`,
/// so incremental tile damage from `frame_serial` is valid without a full-surface upload.
pub(super) fn shared_frame_contiguous(prev_shared: (u32, u64), owner_id: u32, frame_serial: u64) -> bool {
    prev_shared.0 == owner_id && prev_shared.1.saturating_add(1) == frame_serial
}

/// Advances a scene's simulation clock for one step.
///
/// Continuous frames clamp `dt` to 0.25s so a laptop suspend never fast-forwards the scene.
/// Static scenes waking from idle sleep for a scheduled script timer (`timer_target`) catch up
/// directly to `target_clock` (up to 1 hour) so timers > 10s fire on the first wake instead of
/// shrinking asymptotically.
pub(super) fn advance_scene_clock(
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

impl Daemon {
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

    /// Computes automatic texture/video limits from active configured outputs and `render_scale`.
    pub(super) fn output_render_limits(&self) -> (u32, u32, Limits) {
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
                let _ = gl.make_current_surfaceless();
                gl.engine.set_max_texture_side(tex_max);
                gl.engine.set_auto_max_texture_side(auto_tex);
                gl.engine.set_compress_textures(compress);
                gl.engine.videos().set_hardware_decode(hw_decode);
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
            SlotMedia::Video(video) => {
                if let Some(gl) = self.backend.gl_mut() {
                    let _ = gl.make_current_surfaceless();
                }
                drop(video);
                true
            }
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

    pub(super) fn cpu_shared_shm_key(
        &self,
        sheet: &Sheet,
        slot: &Slot,
        has_shaders: bool,
    ) -> Option<SharedShmKey> {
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

    pub(super) fn get_or_create_shared_shm(&mut self, key: SharedShmKey, size: (u32, u32)) -> Option<u32> {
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

    /// Decides whether `SharedScene(sid)` needs a draw right now, or can sleep at 0 FPS.
    /// Returns `(should_draw, wake_from_timer_target)`.
    pub(super) fn scene_needs_draw(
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
    pub(super) fn step_scene_once(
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
}

#[cfg(test)]
mod tests {
    use super::*;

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
