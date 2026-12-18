//! Hardware EGL/OpenGL monitor presentation loop and shared GPU render-target fanout.

use std::time::{Duration, Instant};

use wepaper_engine::scene::FrameInput;
use wepaper_engine::{Wallpaper, gpu};

use super::backend::{paint_wallpaper, present_shared_target};
use super::scene_pool::SharedGpuKey;
use super::wayland::Sheet;
use super::{Backend, Daemon, Slot, SlotMedia, control, fill_code, frame_bits, shrink_for_video};

impl Daemon {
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

    pub(super) fn draw_monitors_gpu(&mut self, now: Instant, wake: &mut Option<Instant>) -> bool {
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
            if slot.paused
                && let SlotMedia::Video(Wallpaper::Video(video)) = &slot.media
                && {
                    let stream = video.stream().borrow();
                    stream.serial() == 0 && !stream.has_fresh_frame()
                }
            {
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
                let video_pending = matches!(
                    &slot.media,
                    SlotMedia::Video(Wallpaper::Video(video))
                        if video.has_fresh_frame() || video.seen() != video.stream().borrow().serial()
                );
                if !video_pending {
                    // Video with no new frame and no stale/ghost: skip EGL context switch entirely.
                    continue;
                }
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
            } else {
                if let Some(sheet) = self.display.heads[head_idx].sheet.as_mut() {
                    // Release any Tier-2 pause backing once the resumed GPU frame has been presented.
                    sheet.clear_idle_pause_backing();
                }
                if let Some(slot_mut) = self.slots.get_mut(&id)
                    && slot_mut.paused
                {
                    slot_mut.paused_since = Some(now);
                    slot_mut.pause_tier = 1;
                }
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
}
