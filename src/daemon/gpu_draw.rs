//! Hardware EGL/OpenGL monitor presentation loop and shared GPU render-target fanout.

use std::time::{Duration, Instant};

use wepaper_engine::scene::FrameInput;
use wepaper_engine::{Fill, Frame, Wallpaper, gpu};

use super::backend::{paint_wallpaper, present_shared_target};
use super::look::Look;
use super::scene_pool::SharedGpuKey;
use super::wayland::Sheet;
use super::{Backend, Daemon, Slot, SlotMedia, control, fill_code, frame_bits, shrink_for_video};

/// Whether a live GPU output (EGL swapchain or active direct DMA-BUF surface) must wait for
/// the compositor's pending `wl_surface.frame` callback before submitting the next frame.
///
/// Bypassing `frame_pending` on an already-attached EGL surface under `eglSwapInterval(0)`
/// forces drivers to allocate extra swapchain backbuffers (+16-32 MiB/output permanently),
/// and on direct DMA-BUF surfaces wastes commits ahead of compositor scanout. Only fresh
/// surfaces (`!has_attached`) or compositor-mandated resizes (`resized`) may bypass it.
pub(super) fn should_wait_for_frame_cb(
    frame_pending: bool,
    has_attached: bool,
    resized: bool,
    stale: bool,
) -> bool {
    if !frame_pending {
        return false;
    }
    if !has_attached || resized { !stale } else { true }
}

/// Whether a GPU video output may bypass EGL/OpenGL completely and attach Vulkan Video
/// DMA-BUFs directly via `zwp_linux_dmabuf_v1` + `wp_viewporter`.
pub(super) fn direct_dmabuf_eligible(
    has_dmabuf: bool,
    has_viewport: bool,
    has_vulkan_dmabuf: bool,
    has_shaders: bool,
    has_ghost: bool,
    look: &Look,
    fill: Fill,
) -> bool {
    has_dmabuf
        && has_viewport
        && has_vulkan_dmabuf
        && !has_shaders
        && !has_ghost
        && look.plain_picture()
        && look.frame() == Frame::default()
        && matches!(fill, Fill::Cover | Fill::Stretch)
}

/// Whether `draw_monitors_gpu` should probe `poll_direct_dmabuf` on this output.
///
/// Suppresses per-frame `dup()` + pin/release churn once the compositor rejected this
/// stream's `(fourcc, modifier)`, until the wallpaper or hardware-decode setting resets it.
pub(super) fn should_probe_direct_dmabuf(eligible: bool, rejected_format: Option<(u32, u64)>) -> bool {
    eligible && rejected_format.is_none()
}

/// Quantizes a centered crop of `ideal_len` inside `buf_len` pixels to `1/256` (`wl_fixed_t`)
/// so wire encoding can never round past `[0, buf_len]` and always keeps `len >= 1.0`.
fn clamp_crop_axis(ideal_len: f64, buf_len: u32) -> (f64, f64) {
    let max_256 = u64::from(buf_len) * 256;
    let min_256 = 256u64.min(max_256);
    let len_256 = (ideal_len.clamp(0.0, f64::from(buf_len)) * 256.0).round() as u64;
    let len_256 = len_256.clamp(min_256, max_256);
    let offset_256 = (max_256 - len_256) / 2;
    (offset_256 as f64 / 256.0, len_256 as f64 / 256.0)
}

/// Computes the `wp_viewport.set_source` rectangle `(x, y, width, height)` for direct
/// `zwp_linux_dmabuf_v1` presentation of `buf_size` onto `out_size`.
///
/// - `Fill::Stretch` returns `None` (full buffer stretched across the output).
/// - `Fill::Cover` returns a centered aspect-matched crop strictly inside
///   `[0, buf_w] x [0, buf_h]` with `width >= 1.0 && height >= 1.0`, or `None` when the
///   aspect ratio already matches.
pub(super) fn dmabuf_viewport_source(
    buf_size: (u32, u32),
    out_size: (u32, u32),
    fill: Fill,
) -> Option<(f64, f64, f64, f64)> {
    if fill != Fill::Cover {
        return None;
    }
    let (bw, bh) = buf_size;
    let (ow, oh) = out_size;
    if bw == 0 || bh == 0 || ow == 0 || oh == 0 {
        return None;
    }
    let lhs = u64::from(bw) * u64::from(oh);
    let rhs = u64::from(ow) * u64::from(bh);
    if lhs == rhs {
        return None;
    }
    let (bw_f, bh_f) = (f64::from(bw), f64::from(bh));
    let (ow_f, oh_f) = (f64::from(ow), f64::from(oh));
    let (x, w, y, h) = if lhs > rhs {
        let (x, w) = clamp_crop_axis(bh_f * (ow_f / oh_f), bw);
        (x, w, 0.0, bh_f)
    } else {
        let (y, h) = clamp_crop_axis(bw_f * (oh_f / ow_f), bh);
        (0.0, bw_f, y, h)
    };
    if x == 0.0 && y == 0.0 && w == bw_f && h == bh_f {
        return None;
    }
    Some((x, y, w, h))
}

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
        self.drain_dmabuf_releases();
        self.drain_evicted_dmabuf_ids();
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
            if slot.paused
                || slot.ghost.is_some()
                || should_wait_for_frame_cb(
                    sheet.frame_pending,
                    sheet.egl.is_some() || sheet.has_dmabuf_active(),
                    sheet.resized,
                    slot.stale,
                )
            {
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
            let (
                is_configured,
                frame_pending,
                has_egl,
                has_dmabuf_active,
                has_viewport,
                out_pixels,
                resized,
                pointer,
                pointer_down,
                pointer_dirty,
            ) = {
                let head = &self.display.heads[head_idx];
                let Some(sheet) = head.sheet.as_ref() else { continue };
                (
                    sheet.is_configured(),
                    sheet.frame_pending,
                    sheet.egl.is_some(),
                    sheet.has_dmabuf_active(),
                    sheet.has_viewport(),
                    sheet.pixels(),
                    sheet.resized,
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
            if should_wait_for_frame_cb(frame_pending, has_egl || has_dmabuf_active, resized, slot.stale) {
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
            let (fill, look, paused, rate, media_scene_id, paused_ghost) = {
                let slot_mut = self.slots.get_mut(&id).expect("checked above");
                let paused_ghost = if slot_mut.paused { slot_mut.ghost.take() } else { None };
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
                    paused_ghost,
                )
            };
            if paused_ghost.is_some() {
                Self::retire_ghost_surfaceless(
                    &mut self.backend,
                    paused_ghost,
                    self.shared_scenes.is_empty(),
                );
            }

            // Zero-EGL direct `zwp_linux_dmabuf_v1` fast path for plain Vulkan Video outputs.
            let has_shaders = self.has_enabled_shader_plugin();
            let dmabuf_probe = self.slots.get(&id).is_some_and(|slot| {
                let eligible = matches!(
                    &slot.media,
                    SlotMedia::Video(wp)
                        if direct_dmabuf_eligible(
                            self.display.has_dmabuf(),
                            has_viewport,
                            wp.has_vulkan_dmabuf(),
                            has_shaders,
                            slot.ghost.is_some(),
                            &look,
                            fill,
                        )
                );
                should_probe_direct_dmabuf(eligible, slot.rejected_dmabuf_format)
            });
            if dmabuf_probe {
                let (polled, still_vulkan, evicted) = match self.slots.get_mut(&id).map(|s| &mut s.media) {
                    Some(SlotMedia::Video(wp)) => {
                        let buf = wp.poll_direct_dmabuf(force);
                        let evicted = wp.take_evicted_dmabuf_ids();
                        (buf, wp.has_vulkan_dmabuf(), evicted)
                    }
                    _ => (None, false, Vec::new()),
                };
                for evicted_id in evicted {
                    self.display.evict_dmabuf_buffer(evicted_id);
                }
                if let Some(buf) = polled {
                    let token = buf.token;
                    let fmt_mod = (buf.desc.fourcc, buf.desc.modifier);
                    if self.display.dmabuf_supports(fmt_mod.0, fmt_mod.1) {
                        let source =
                            dmabuf_viewport_source((buf.desc.width, buf.desc.height), out_pixels, fill);
                        let attach_res = {
                            let Backend::Gpu { gl, .. } = &mut self.backend else { continue };
                            if has_egl {
                                let _ = gl.make_current_surfaceless();
                            }
                            let res = self.display.attach_dmabuf(
                                id,
                                Some(&gl.context),
                                &buf.desc,
                                token,
                                source,
                                !paused,
                            );
                            if matches!(res, Ok(true)) {
                                gl.current_surface = None;
                            }
                            res
                        };
                        drop(buf);
                        match attach_res {
                            Ok(_dropped_egl) => {
                                // Drain any synchronously overwritten lease token pushed by
                                // `DmabufBufferCache::acquire` (including same-token forced redraws).
                                self.drain_dmabuf_releases();
                                self.display.heads[head_idx].pointer_dirty = false;
                                if let Some(slot_mut) = self.slots.get_mut(&id) {
                                    slot_mut.stale = false;
                                    slot_mut.last_draw = now;
                                    if now.duration_since(slot_mut.frames.0) >= Duration::from_secs(1) {
                                        slot_mut.frames = (now, 0, slot_mut.frames.1);
                                    }
                                    slot_mut.frames.1 += 1;
                                    if slot_mut.paused {
                                        slot_mut.paused_since = Some(now);
                                        slot_mut.pause_tier = 1;
                                    }
                                    if slot_mut.retiring.is_some() && slot_mut.handed.is_none() {
                                        slot_mut.handed = Some(Instant::now());
                                    }
                                    slot_mut.renew_swapchain = false;
                                }
                                continue;
                            }
                            Err(err) => {
                                log::debug!(
                                    "direct dmabuf attach failed on output {id} ({err}); falling back to EGL"
                                );
                                if let Some(SlotMedia::Video(wp)) =
                                    self.slots.get_mut(&id).map(|s| &mut s.media)
                                {
                                    wp.release_direct_token(token);
                                    wp.flush_direct_to_gl();
                                }
                            }
                        }
                    } else {
                        log::debug!(
                            "compositor does not advertise dmabuf fourcc=0x{:08x} mod=0x{:016x}; using EGL",
                            fmt_mod.0,
                            fmt_mod.1
                        );
                        drop(buf);
                        if let Some(slot_mut) = self.slots.get_mut(&id) {
                            slot_mut.rejected_dmabuf_format = Some(fmt_mod);
                            if let SlotMedia::Video(wp) = &mut slot_mut.media {
                                wp.release_direct_token(token);
                                wp.flush_direct_to_gl();
                            }
                        }
                    }
                } else if still_vulkan {
                    // Waiting for Frame 0 / next frame on active Vulkan stream: skip without creating EGL.
                    continue;
                }
            } else if has_dmabuf_active
                && let Some(SlotMedia::Video(wp)) = self.slots.get_mut(&id).map(|s| &mut s.media)
            {
                // Transitioning from direct DMA-BUF back to GL (look/Contain/shader/Ghost):
                // ensure the current frame imports immediately into GL's DmaBufTextureCache.
                wp.flush_direct_to_gl();
            }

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
                let drew_ghost = if let (Some(picture), Some(left)) = (ghost.picture.as_gpu(), left)
                    && gl.ensure_fade_pass().is_some()
                    && let Some(pass) = &mut gl.fade_pass
                {
                    pass.set("u_Amount", left);
                    gl.engine.lay_over(pass, picture, None, target_size);
                    true
                } else {
                    false
                };
                if !drew_ghost {
                    let expired = slot_mut.ghost.take();
                    slot_mut.renew_swapchain = true;
                    if let Some(expired) = expired {
                        Self::retire_ghost_with_gl(gl, expired, self.shared_scenes.is_empty());
                    }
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
            let presented = match gl.context.present(egl) {
                Err(error) => {
                    log::warn!("{error}");
                    false
                }
                Ok(()) => {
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
                    true
                }
            };
            if let Some(slot_mut) = self.slots.get_mut(&id)
                && slot_mut.retiring.is_some()
                && slot_mut.handed.is_none()
            {
                slot_mut.handed = Some(Instant::now());
            }
            let want_renew = presented
                && (self.slots.get(&id).is_some_and(|s| s.renew_swapchain && s.ghost.is_none())
                    || (gl.context.hoards_releases()
                        && self.display.heads[head_idx].sheet.as_mut().is_some_and(Sheet::shown_one)));
            if want_renew && gl.make_current_surfaceless().is_ok() {
                if let Some(sheet) = self.display.heads[head_idx].sheet.as_mut() {
                    sheet.renew();
                }
                if let Some(slot_mut) = self.slots.get_mut(&id) {
                    slot_mut.renew_swapchain = false;
                }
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

#[cfg(test)]
mod tests {
    use wepaper_engine::Fill;

    use super::super::look::Look;
    use super::super::wayland::valid_viewport_source;
    use super::{
        direct_dmabuf_eligible, dmabuf_viewport_source, should_probe_direct_dmabuf, should_wait_for_frame_cb,
    };

    #[test]
    fn frame_pending_is_respected_on_live_surfaces_and_bypassed_only_on_fresh_or_resized() {
        // Not pending -> never wait.
        assert!(!should_wait_for_frame_cb(false, true, false, false));
        assert!(!should_wait_for_frame_cb(false, true, false, true));
        // Live unresized surface (EGL or active direct dmabuf): ALWAYS wait for compositor frame
        // callback, even when stale.
        assert!(should_wait_for_frame_cb(true, true, false, false));
        assert!(should_wait_for_frame_cb(true, true, false, true));
        // Fresh attach (!has_attached) or compositor-mandated resize (resized): stale may bypass.
        assert!(!should_wait_for_frame_cb(true, false, false, true));
        assert!(!should_wait_for_frame_cb(true, true, true, true));
        assert!(should_wait_for_frame_cb(true, false, false, false));
        assert!(should_wait_for_frame_cb(true, true, true, false));
    }

    #[test]
    fn direct_dmabuf_eligibility_gates_shaders_ghosts_look_framing_and_contain() {
        let plain = Look::default();
        // Plain Cover and Stretch with dmabuf + viewport + vulkan qualify.
        assert!(direct_dmabuf_eligible(true, true, true, false, false, &plain, Fill::Cover));
        assert!(direct_dmabuf_eligible(true, true, true, false, false, &plain, Fill::Stretch));
        // Rate and volume do not affect picture/framing, so direct dmabuf remains eligible.
        let sped = Look { rate: 1.5, volume: 0.25, ..plain };
        assert!(direct_dmabuf_eligible(true, true, true, false, false, &sped, Fill::Cover));

        // Fill::Contain stays on GL for black letterboxing bars.
        assert!(!direct_dmabuf_eligible(true, true, true, false, false, &plain, Fill::Contain));
        // Missing compositor dmabuf / viewporter / vulkan stream disqualifies.
        assert!(!direct_dmabuf_eligible(false, true, true, false, false, &plain, Fill::Cover));
        assert!(!direct_dmabuf_eligible(true, false, true, false, false, &plain, Fill::Cover));
        assert!(!direct_dmabuf_eligible(true, true, false, false, false, &plain, Fill::Cover));
        // Enabled shader plugin or active crossfade ghost disqualifies.
        assert!(!direct_dmabuf_eligible(true, true, true, true, false, &plain, Fill::Cover));
        assert!(!direct_dmabuf_eligible(true, true, true, false, true, &plain, Fill::Cover));
        // Any color/mirror/zoom/shift look adjustment disqualifies.
        for custom in [
            Look { flip: true, ..plain },
            Look { brightness: 1.2, ..plain },
            Look { contrast: 0.9, ..plain },
            Look { saturation: 0.5, ..plain },
            Look { hue: 45.0, ..plain },
            Look { zoom: 1.5, ..plain },
            Look { shift: [0.1, 0.0], ..plain },
            Look { shift: [0.0, -0.2], ..plain },
        ] {
            assert!(
                !direct_dmabuf_eligible(true, true, true, false, false, &custom, Fill::Cover),
                "custom look should use GL: {custom:?}"
            );
        }
    }

    #[test]
    fn dmabuf_viewport_source_crops_cover_and_clamps_within_buffer_bounds() {
        // Stretch and Contain never emit a direct viewport source crop.
        assert_eq!(dmabuf_viewport_source((1920, 1080), (3440, 1440), Fill::Stretch), None);
        assert_eq!(dmabuf_viewport_source((1920, 1080), (1080, 1920), Fill::Stretch), None);
        assert_eq!(dmabuf_viewport_source((1920, 1080), (3440, 1440), Fill::Contain), None);

        // Exact aspect match (16:9 -> 16:9) requires no crop.
        assert_eq!(dmabuf_viewport_source((1920, 1080), (2560, 1440), Fill::Cover), None);
        assert_eq!(dmabuf_viewport_source((2560, 1440), (2560, 1440), Fill::Cover), None);

        // 16:9 video on 21:9 ultrawide -> vertical center crop, full width.
        let uw = dmabuf_viewport_source((1920, 1080), (3440, 1440), Fill::Cover).expect("ultrawide crop");
        assert_eq!(uw.0, 0.0);
        assert_eq!(uw.2, 1920.0);
        assert!((uw.3 - (1920.0 * 1440.0 / 3440.0)).abs() < 0.01, "uw={uw:?}");
        assert!((uw.1 - (1080.0 - uw.3) / 2.0).abs() < 0.01, "uw={uw:?}");
        assert!(valid_viewport_source((1920, 1080), Some(uw)).is_some());

        // 16:9 video on 9:16 portrait -> horizontal center crop, full height.
        let port = dmabuf_viewport_source((1920, 1080), (1080, 1920), Fill::Cover).expect("portrait crop");
        assert_eq!(port, (656.25, 0.0, 607.5, 1080.0));
        assert!(valid_viewport_source((1920, 1080), Some(port)).is_some());

        // 4:3 video on 16:9 landscape -> vertical center crop.
        let four_three =
            dmabuf_viewport_source((1600, 1200), (1920, 1080), Fill::Cover).expect("4:3 -> 16:9 crop");
        assert_eq!(four_three, (0.0, 150.0, 1600.0, 900.0));
        assert!(valid_viewport_source((1600, 1200), Some(four_three)).is_some());

        // Extreme aspect ratios stay strictly >= 1.0 px and within [0, buf_w] x [0, buf_h].
        let needle = dmabuf_viewport_source((100, 100), (1, 100_000), Fill::Cover).expect("needle crop");
        assert!(needle.2 >= 1.0 && needle.3 >= 1.0);
        assert!(needle.0 >= 0.0 && needle.1 >= 0.0);
        assert!(needle.0 + needle.2 <= 100.0 && needle.1 + needle.3 <= 100.0);
        assert!(valid_viewport_source((100, 100), Some(needle)).is_some());

        // Degenerate / 1x1 buffers never produce out-of-bounds rects.
        assert_eq!(dmabuf_viewport_source((1, 1), (1920, 1080), Fill::Cover), None);
        assert_eq!(dmabuf_viewport_source((0, 1080), (1920, 1080), Fill::Cover), None);
        assert_eq!(dmabuf_viewport_source((1920, 1080), (1920, 0), Fill::Cover), None);
    }

    #[test]
    fn rejected_dmabuf_format_suppresses_per_frame_reprobing_until_cleared() {
        assert!(should_probe_direct_dmabuf(true, None));
        assert!(!should_probe_direct_dmabuf(false, None));
        assert!(!should_probe_direct_dmabuf(true, Some((0x3432_5258, 0x0300_0000_0060_6014))));
        assert!(!should_probe_direct_dmabuf(false, Some((0x3432_5258, 0))));
    }
}
