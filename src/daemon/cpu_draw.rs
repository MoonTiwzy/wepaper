//! Zero-VRAM CPU (`wl_shm` + lazy software GL) monitor presentation loop.

use std::time::{Duration, Instant};

use wepaper_engine::scene::FrameInput;
use wepaper_engine::{Fill, Wallpaper, gpu};

use super::backend::paint_wallpaper;
use super::scene_pool::{RenderedShared, SharedShmKey, shared_frame_contiguous};
use super::{
    Backend, Daemon, SlotMedia, control, fade, fill_to_fit, look, look_framing, shm, shrink_for_video,
};

impl Daemon {
    pub(super) fn draw_monitors_cpu(&mut self, now: Instant, wake: &mut Option<Instant>) -> bool {
        self.head_ids.clear();
        self.head_ids.extend(self.display.heads.iter().map(|h| h.id));
        let head_ids = std::mem::take(&mut self.head_ids);
        let has_shaders = self.has_enabled_shader_plugin();
        let has_waker = self.backend.has_waker();

        // Pre-scan which outputs can share a single `SharedShmEntry` (2+ monitors with identical scene/video).
        let mut shm_key_counts: Vec<(SharedShmKey, usize)> = Vec::new();
        for &id in &head_ids {
            let Some(head) = self.display.heads.iter().find(|h| h.id == id) else { continue };
            let Some(sheet) = head.sheet.as_ref().filter(|s| s.is_configured()) else { continue };
            let Some(slot) = self.slots.get(&id) else { continue };
            if slot.paused || slot.ghost.is_some() {
                continue;
            }
            let key = self.cpu_shared_shm_key(sheet, slot, has_shaders);
            if let Some(key) = key {
                match shm_key_counts.iter_mut().find(|(k, _)| *k == key) {
                    Some((_, count)) => *count += 1,
                    None => shm_key_counts.push((key, 1)),
                }
            }
        }

        // Track shared chains already handled during this round.
        let mut rendered_shared: Vec<RenderedShared> = Vec::new();
        let mut any_gl_draw = false;

        for &id in &head_ids {
            let Some(head_idx) = self.display.heads.iter().position(|h| h.id == id) else { continue };
            let (
                is_configured,
                frame_pending,
                pointer,
                pointer_down,
                pointer_dirty,
                has_viewport,
                phys_px,
                render_px,
            ) = {
                let head = &self.display.heads[head_idx];
                let Some(sheet) = head.sheet.as_ref() else { continue };
                (
                    sheet.is_configured(),
                    sheet.frame_pending,
                    head.pointer,
                    head.pointer_down,
                    head.pointer_dirty,
                    sheet.has_viewport(),
                    sheet.pixels(),
                    sheet.render_pixels(self.settings.render_scale),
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
            } else if !force && !self.video_woke && has_waker {
                let video_pending = matches!(
                    &slot.media,
                    SlotMedia::Video(Wallpaper::Video(video))
                        if video.has_fresh_frame() || video.seen() != video.stream().borrow().serial()
                );
                if !video_pending {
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

            let (fill, look, paused, rate, media_scene_id) = {
                let slot_mut = self.slots.get_mut(&id).expect("checked");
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

            let shared_match = {
                let sheet = self.display.heads[head_idx].sheet.as_ref().expect("checked");
                let slot = self.slots.get(&id).expect("checked");
                (!slot.paused && slot.ghost.is_none())
                    .then(|| self.cpu_shared_shm_key(sheet, slot, has_shaders))
                    .flatten()
                    .and_then(|k| {
                        shm_key_counts.iter().find(|(cand, c)| cand == &k && *c >= 2).map(|(_, c)| (k, *c))
                    })
            };

            if let Some(sid) = media_scene_id {
                // Scene rendered via lazy Mesa `llvmpipe` offscreen FBO -> `wl_shm`.
                let Some(input) =
                    self.step_scene_once(sid, pointer, pointer_down, rate, timer_target, paused, now)
                else {
                    continue;
                };
                if let Some(slot_mut) = self.slots.get_mut(&id) {
                    slot_mut.clock = input.time;
                }
                let want_frame_cb = !paused
                    && (self.slots.get(&id).is_some_and(|s| s.ghost.is_some())
                        || self.shared_scenes.get(&sid).is_some_and(|s| s.activity.continuous)
                        || self.shaders_use_time());
                let drew_gl = self.present_cpu_scene(
                    id,
                    head_idx,
                    sid,
                    render_px,
                    fill,
                    look,
                    &input,
                    force,
                    want_frame_cb,
                    shared_match.map(|(k, _)| k),
                    &mut rendered_shared,
                    now,
                );
                any_gl_draw |= drew_gl;
            } else if !has_shaders {
                // Pure Zero-VRAM CPU video path (`MPV_RENDER_API_TYPE_SW` -> `wl_shm`, ZERO EGL/GL!).
                self.present_cpu_video(
                    id,
                    head_idx,
                    phys_px,
                    render_px,
                    has_viewport,
                    fill,
                    look,
                    paused,
                    force,
                    shared_match,
                    &mut rendered_shared,
                    now,
                );
            } else {
                // CPU video with an enabled GLSL output shader plugin: lazily init Mesa software GL.
                let drew_gl =
                    self.present_cpu_video_shaded(id, head_idx, render_px, fill, look, paused, force, now);
                any_gl_draw |= drew_gl;
            }
        }

        self.head_ids = head_ids;
        self.head_ids.clear();
        any_gl_draw
    }

    #[allow(clippy::too_many_arguments)]
    fn present_cpu_scene(
        &mut self,
        id: u32,
        head_idx: usize,
        sid: u64,
        size: (u32, u32),
        fill: Fill,
        look: look::Look,
        input: &FrameInput,
        force: bool,
        want_frame_cb: bool,
        shared_key: Option<SharedShmKey>,
        rendered_shared: &mut Vec<RenderedShared>,
        now: Instant,
    ) -> bool {
        let compositor = self.display.compositor.clone();
        let queue = self.display.queue.clone();
        let req_id = want_frame_cb.then_some(id);

        if let Some(key) = shared_key
            && let Some(owner_id) = self.get_or_create_shared_shm(key, size)
        {
            let mut drew_gl = false;
            let pos = if let Some(p) = rendered_shared.iter().position(|r| r.owner_id == owner_id) {
                p
            } else {
                // First monitor in the shared group renders once into `scratch_bgra` and diffs into shared chain.
                let (back, has_committed) = self
                    .shared_shm
                    .get(&owner_id)
                    .map_or((None, false), |e| (e.chain.acquire_back(), e.chain.has_committed()));
                if let Some(back) = back {
                    let rendered = {
                        let Backend::Cpu { gl: Some(gl), scratch_bgra, .. } = &mut self.backend else {
                            return false;
                        };
                        if gl.make_current_surfaceless().is_err() {
                            return false;
                        }
                        let Ok(target) = gl.engine.pool().take(size.0, size.1, gpu::TextureFormat::Rgba8)
                        else {
                            return false;
                        };
                        let ok = self.shared_scenes.get_mut(&sid).is_some_and(|shared| {
                            shared.wallpaper.set_fill(fill);
                            shared.wallpaper.set_frame(look.frame());
                            paint_wallpaper(
                                gl,
                                &mut shared.wallpaper,
                                look,
                                input.time,
                                input,
                                Some(target.framebuffer()),
                                size,
                                true,
                                true,
                            )
                        });
                        if ok {
                            scratch_bgra.resize(size.0 as usize * size.1 as usize * 4, 0);
                            target.read_bgra_into(scratch_bgra);
                        }
                        gl.engine.pool().give(target);
                        ok
                    };
                    if !rendered {
                        return false;
                    }
                    drew_gl = true;
                    let Backend::Cpu { scratch_bgra, .. } = &self.backend else { return false };
                    let entry = self.shared_shm.get_mut(&owner_id).expect("created above");
                    let force_write = !entry.chain.has_committed();
                    let stride = entry.chain.stride();
                    let (prev, dst) = entry.chain.back_and_prev(back);
                    let damage = shm::flip_and_diff_bgra(
                        scratch_bgra,
                        size.0 as usize * 4,
                        (!force_write).then_some(prev).flatten(),
                        dst,
                        size.0,
                        size.1,
                        stride,
                    );
                    let slot_to_commit = if !damage.is_empty() {
                        entry.frame_serial += 1;
                        entry.last_damage = damage.clone();
                        Some(back)
                    } else {
                        None
                    };
                    rendered_shared.push(RenderedShared {
                        owner_id,
                        back_slot: slot_to_commit,
                        damage,
                        committed_primary: false,
                        back_busy: false,
                    });
                    rendered_shared.len() - 1
                } else if has_committed {
                    // Back slot is still held by a staggered head: do NOT early-return, let
                    // behind heads commit `last_committed_slot()` so they release the old slot.
                    rendered_shared.push(RenderedShared {
                        owner_id,
                        back_slot: None,
                        damage: shm::DamageRects::empty(),
                        committed_primary: true,
                        back_busy: true,
                    });
                    rendered_shared.len() - 1
                } else {
                    if let Some(slot_mut) = self.slots.get_mut(&id) {
                        slot_mut.stale = true;
                    }
                    return false;
                }
            };

            let rs = &mut rendered_shared[pos];
            let entry = self.shared_shm.get_mut(&owner_id).expect("exists");
            let sheet = self.display.heads[head_idx].sheet.as_mut().expect("checked");
            let (slot_stale, prev_shared) =
                self.slots.get(&id).map_or((true, (0, 0)), |s| (s.stale, s.last_shared_frame));
            let slot_behind = prev_shared != (owner_id, entry.frame_serial);
            let contiguous = shared_frame_contiguous(prev_shared, owner_id, entry.frame_serial);
            let force_full = slot_stale || !sheet.shm_shared || !contiguous;
            if let Some(back_slot) = rs.back_slot {
                let buffer = entry.chain.buffer_for(id, back_slot, &queue);
                let committed = sheet.commit_shm(
                    &compositor,
                    &queue,
                    &buffer,
                    size,
                    None,
                    &rs.damage,
                    force_full,
                    req_id,
                );
                if committed {
                    entry.chain.mark_committed_for(id, back_slot, !rs.committed_primary);
                    rs.committed_primary = true;
                    sheet.shm = None;
                    sheet.shm_shared = true;
                    sheet.resized = false;
                    let serial = entry.frame_serial;
                    if let Some(slot_mut) = self.slots.get_mut(&id) {
                        slot_mut.last_shared_frame = (owner_id, serial);
                    }
                    self.record_monitor_presented(id, head_idx, now);
                } else {
                    self.display.heads[head_idx].pointer_dirty = false;
                }
            } else if (slot_stale || !sheet.shm_shared || slot_behind)
                && let Some(prev_slot) = entry.chain.last_committed_slot()
            {
                let dmg = if force_full || entry.last_damage.is_empty() {
                    shm::DamageRects::full(size.0, size.1)
                } else {
                    entry.last_damage.clone()
                };
                let buffer = entry.chain.buffer_for(id, prev_slot, &queue);
                if sheet.commit_shm(
                    &compositor,
                    &queue,
                    &buffer,
                    size,
                    None,
                    &dmg,
                    force_full || entry.last_damage.is_empty(),
                    req_id,
                ) {
                    entry.chain.mark_committed_for(id, prev_slot, false);
                    sheet.shm = None;
                    sheet.shm_shared = true;
                    sheet.resized = false;
                    let serial = entry.frame_serial;
                    if let Some(slot_mut) = self.slots.get_mut(&id) {
                        slot_mut.last_shared_frame = (owner_id, serial);
                    }
                    self.record_monitor_presented(id, head_idx, now);
                }
            } else if rs.back_busy {
                // Caught-up head waiting on another head to release the back slot: keep `due = now`
                // and preserve `stale`/`pointer_dirty` so it renders immediately once released.
                if let Some(slot_mut) = self.slots.get_mut(&id) {
                    slot_mut.due = now;
                }
            } else {
                // Identical frame already shown on this head: skip commit completely!
                self.display.heads[head_idx].pointer_dirty = false;
                if let Some(slot_mut) = self.slots.get_mut(&id) {
                    slot_mut.stale = false;
                }
            }
            return drew_gl;
        }

        // Per-monitor `wl_shm` scene path.
        let shm_global = match self.display.shm.clone() {
            Some(s) => s,
            None => return false,
        };
        let fitted = self.display.heads[head_idx]
            .sheet
            .as_mut()
            .is_some_and(|sheet| sheet.fit_shm(&shm_global, &compositor, &queue, id, size));
        if !fitted {
            return false;
        }
        let Some(back) = self.display.heads[head_idx]
            .sheet
            .as_ref()
            .and_then(|s| s.shm.as_ref())
            .and_then(shm::ShmChain::acquire_back)
        else {
            if let Some(slot_mut) = self.slots.get_mut(&id) {
                slot_mut.stale = true;
            }
            return false;
        };

        let rendered = {
            let Backend::Cpu { gl: Some(gl), scratch_bgra, .. } = &mut self.backend else { return false };
            if gl.make_current_surfaceless().is_err() {
                return false;
            }
            let Ok(target) = gl.engine.pool().take(size.0, size.1, gpu::TextureFormat::Rgba8) else {
                return false;
            };
            let ok = self.shared_scenes.get_mut(&sid).is_some_and(|shared| {
                shared.wallpaper.set_fill(fill);
                shared.wallpaper.set_frame(look.frame());
                paint_wallpaper(
                    gl,
                    &mut shared.wallpaper,
                    look,
                    input.time,
                    input,
                    Some(target.framebuffer()),
                    size,
                    force,
                    true,
                )
            });
            if ok {
                scratch_bgra.resize(size.0 as usize * size.1 as usize * 4, 0);
                target.read_bgra_into(scratch_bgra);
            }
            gl.engine.pool().give(target);
            ok
        };
        if !rendered {
            return false;
        }

        let Backend::Cpu { scratch_bgra, .. } = &self.backend else { return false };
        let sheet = self.display.heads[head_idx].sheet.as_mut().expect("fitted");
        let force_full = self.slots.get(&id).is_some_and(|s| s.stale) || sheet.buffer_size != size;
        let chain = sheet.shm.as_mut().expect("fitted");
        let stride = chain.stride();
        let (prev, dst) = chain.back_and_prev(back);
        let ghost_blend = self.slots.get_mut(&id).and_then(|slot| {
            let ghost = slot.ghost.as_mut()?;
            if ghost.size() != size {
                slot.ghost = None;
                return None;
            }
            match ghost.left(now) {
                Some(left) => Some(left),
                None => {
                    slot.ghost = None;
                    None
                }
            }
        });
        let damage = if let Some(left) = ghost_blend
            && let Some((ghost_px, _)) =
                self.slots.get(&id).and_then(|s| s.ghost.as_ref()).and_then(|g| g.picture.as_cpu())
        {
            // Flip bottom-up GL readback into `dst`, mix old CPU ghost over it, then diff against `prev`.
            let _ =
                shm::flip_and_diff_bgra(scratch_bgra, size.0 as usize * 4, None, dst, size.0, size.1, stride);
            fade::mix_strided(
                dst,
                stride,
                ghost_px,
                size.0 as usize * 4,
                size.0 as usize * 4,
                size.1 as usize,
                1.0 - left,
            );
            match prev.filter(|_| !force_full) {
                Some(prev) => shm::diff_xrgb(prev, dst, size.0, size.1, stride),
                None => shm::DamageRects::full(size.0, size.1),
            }
        } else {
            shm::flip_and_diff_bgra(
                scratch_bgra,
                size.0 as usize * 4,
                prev.filter(|_| !force_full),
                dst,
                size.0,
                size.1,
                stride,
            )
        };
        let buffer = chain.buffer(back).clone();
        let committed =
            sheet.commit_shm(&compositor, &queue, &buffer, size, None, &damage, force_full, req_id);
        if committed {
            if let Some(chain) = sheet.shm.as_mut() {
                chain.mark_committed(back);
            }
            if let Some(slot_mut) = self.slots.get_mut(&id) {
                slot_mut.last_shared_frame = (0, 0);
            }
            self.record_monitor_presented(id, head_idx, now);
        } else {
            self.display.heads[head_idx].pointer_dirty = false;
            if let Some(slot_mut) = self.slots.get_mut(&id) {
                slot_mut.stale = false;
            }
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn present_cpu_video(
        &mut self,
        id: u32,
        head_idx: usize,
        phys_px: (u32, u32),
        render_px: (u32, u32),
        has_viewport: bool,
        fill: Fill,
        look: look::Look,
        paused: bool,
        force: bool,
        shared_key: Option<(SharedShmKey, usize)>,
        rendered_shared: &mut Vec<RenderedShared>,
        now: Instant,
    ) {
        let (stream, prev_seen) = match self.slots.get(&id).map(|s| &s.media) {
            Some(SlotMedia::Video(Wallpaper::Video(video))) => (video.stream().clone(), video.seen()),
            _ => return,
        };
        let target_fps = f64::from(self.settings.fps);
        let (frame_size, is_new_frame, stream_serial, holder_count) = {
            let mut s = stream.borrow_mut();
            s.set_target_fps(target_fps);
            if let Some((size, has_new)) = s.prepare_sw(force) {
                (size, has_new, s.serial(), s.holder_count())
            } else {
                // Another output sharing this stream may already have rendered a newer frame
                // that this instance has not presented yet (e.g. staggered refresh rates).
                let serial = s.serial();
                if serial > prev_seen
                    && let Some(size) = s.size().or_else(|| s.target_size())
                {
                    (size, false, serial, s.holder_count())
                } else {
                    return;
                }
            }
        };
        let fit = fill_to_fit(fill);
        let framing = look_framing(&look);
        let has_ghost = self.slots.get(&id).is_some_and(|s| s.ghost.is_some());
        let viewport_src = if has_viewport && !has_ghost && look.plain_picture() {
            wepaper_ipc::Cut::new(frame_size, phys_px, fit, framing).viewport_source()
        } else {
            None
        };
        let target_size = match viewport_src {
            Some(_) => frame_size,
            None => shrink_for_video(render_px, Some(frame_size), fill, &look, has_viewport, has_ghost),
        };
        let compositor = self.display.compositor.clone();
        let queue = self.display.queue.clone();
        let req_id = (!paused).then_some(id);

        if let Some((key, group_count)) = shared_key {
            let shared_size = match &key {
                SharedShmKey::VideoFast { size, .. } | SharedShmKey::VideoCut { size, .. } => *size,
                SharedShmKey::Scene { size, .. } => *size,
            };
            if shared_size == target_size
                && let Some(owner_id) = self.get_or_create_shared_shm(key, target_size)
            {
                let direct_shared = viewport_src.is_some() && holder_count == group_count;
                let pos = if let Some(p) = rendered_shared.iter().position(|r| r.owner_id == owner_id) {
                    p
                } else if !is_new_frame
                    && self
                        .shared_shm
                        .get(&owner_id)
                        .is_some_and(|e| e.chain.has_committed() && e.last_video_serial == stream_serial)
                {
                    // Frame already uploaded into this shared pool on an earlier round (async refresh rate).
                    rendered_shared.push(RenderedShared {
                        owner_id,
                        back_slot: None,
                        damage: shm::DamageRects::empty(),
                        committed_primary: true,
                        back_busy: false,
                    });
                    rendered_shared.len() - 1
                } else {
                    let (back, has_committed) = self
                        .shared_shm
                        .get(&owner_id)
                        .map_or((None, false), |e| (e.chain.acquire_back(), e.chain.has_committed()));
                    if let Some(back) = back {
                        let (damage, video_serial) = if direct_shared {
                            // Zero-copy SW path: mpv renders `bgr0` directly into the shared `wl_shm` slot.
                            let entry = self.shared_shm.get_mut(&owner_id).expect("created");
                            let force_write = !entry.chain.has_committed();
                            let stride = entry.chain.stride();
                            let (prev, dst) = entry.chain.back_and_prev(back);
                            let rendered_serial = {
                                let mut s = stream.borrow_mut();
                                if !s.render_sw_into(dst, target_size.0, target_size.1, stride) {
                                    return;
                                }
                                s.serial()
                            };
                            let damage = match prev.filter(|_| !force_write) {
                                Some(prev) => shm::diff_xrgb(prev, dst, target_size.0, target_size.1, stride),
                                None => shm::DamageRects::full(target_size.0, target_size.1),
                            };
                            (damage, rendered_serial)
                        } else {
                            let polled = match self.slots.get_mut(&id).map(|s| &mut s.media) {
                                Some(SlotMedia::Video(Wallpaper::Video(video))) => {
                                    video.poll_cpu(force || is_new_frame)
                                }
                                _ => false,
                            };
                            if !polled {
                                return;
                            }
                            let stream_ref = stream.borrow();
                            let Some(cpu_frame) = stream_ref.cpu_frame() else { return };
                            let video_serial = stream_ref.serial();
                            let entry = self.shared_shm.get_mut(&owner_id).expect("created");
                            let force_write = !entry.chain.has_committed();
                            let stride = entry.chain.stride();
                            let (prev, dst) = entry.chain.back_and_prev(back);
                            let damage = if viewport_src.is_some() {
                                shm::copy_and_diff_xrgb(
                                    cpu_frame.bytes(),
                                    cpu_frame.stride(),
                                    prev.filter(|_| !force_write),
                                    dst,
                                    target_size.0,
                                    target_size.1,
                                    stride,
                                )
                            } else {
                                wepaper_ipc::Cut::new(cpu_frame.size(), target_size, fit, framing)
                                    .apply_bgra_to_bgra_strided(
                                        cpu_frame.bytes(),
                                        cpu_frame.stride(),
                                        dst,
                                        stride,
                                    );
                                if !look.plain_picture() {
                                    look::apply_cpu_bgra(dst, stride, target_size.0, target_size.1, &look);
                                }
                                match prev.filter(|_| !force_write) {
                                    Some(prev) => {
                                        shm::diff_xrgb(prev, dst, target_size.0, target_size.1, stride)
                                    }
                                    None => shm::DamageRects::full(target_size.0, target_size.1),
                                }
                            };
                            (damage, video_serial)
                        };
                        let entry = self.shared_shm.get_mut(&owner_id).expect("created");
                        entry.last_video_serial = video_serial;
                        let slot_opt = if !damage.is_empty() {
                            entry.frame_serial += 1;
                            entry.last_damage = damage.clone();
                            Some(back)
                        } else {
                            None
                        };
                        rendered_shared.push(RenderedShared {
                            owner_id,
                            back_slot: slot_opt,
                            damage,
                            committed_primary: false,
                            back_busy: false,
                        });
                        rendered_shared.len() - 1
                    } else if has_committed {
                        // Back slot is still held by a staggered head: let behind heads catch up to
                        // `last_committed_slot()` and release the old slot so the new frame retries next.
                        rendered_shared.push(RenderedShared {
                            owner_id,
                            back_slot: None,
                            damage: shm::DamageRects::empty(),
                            committed_primary: true,
                            back_busy: true,
                        });
                        rendered_shared.len() - 1
                    } else {
                        if let Some(slot_mut) = self.slots.get_mut(&id) {
                            slot_mut.stale = true;
                        }
                        return;
                    }
                };
                let rs = &mut rendered_shared[pos];
                let entry = self.shared_shm.get_mut(&owner_id).expect("exists");
                let sheet = self.display.heads[head_idx].sheet.as_mut().expect("checked");
                let (slot_stale, prev_shared) =
                    self.slots.get(&id).map_or((true, (0, 0)), |s| (s.stale, s.last_shared_frame));
                let slot_behind = prev_shared != (owner_id, entry.frame_serial);
                let contiguous = shared_frame_contiguous(prev_shared, owner_id, entry.frame_serial);
                let force_full = slot_stale || !sheet.shm_shared || !contiguous;
                if let Some(back_slot) = rs.back_slot {
                    let buffer = entry.chain.buffer_for(id, back_slot, &queue);
                    let committed = sheet.commit_shm(
                        &compositor,
                        &queue,
                        &buffer,
                        target_size,
                        viewport_src,
                        &rs.damage,
                        force_full,
                        req_id,
                    );
                    if committed {
                        entry.chain.mark_committed_for(id, back_slot, !rs.committed_primary);
                        rs.committed_primary = true;
                        sheet.shm = None;
                        sheet.shm_shared = true;
                        sheet.resized = false;
                        let serial = entry.frame_serial;
                        if let Some(slot_mut) = self.slots.get_mut(&id) {
                            slot_mut.last_shared_frame = (owner_id, serial);
                        }
                        self.record_monitor_presented(id, head_idx, now);
                    }
                } else if (slot_stale || !sheet.shm_shared || slot_behind)
                    && let Some(prev_slot) = entry.chain.last_committed_slot()
                {
                    let dmg = if force_full || entry.last_damage.is_empty() {
                        shm::DamageRects::full(target_size.0, target_size.1)
                    } else {
                        entry.last_damage.clone()
                    };
                    let buffer = entry.chain.buffer_for(id, prev_slot, &queue);
                    if sheet.commit_shm(
                        &compositor,
                        &queue,
                        &buffer,
                        target_size,
                        viewport_src,
                        &dmg,
                        force_full || entry.last_damage.is_empty(),
                        req_id,
                    ) {
                        entry.chain.mark_committed_for(id, prev_slot, false);
                        sheet.shm = None;
                        sheet.shm_shared = true;
                        sheet.resized = false;
                        let serial = entry.frame_serial;
                        if let Some(slot_mut) = self.slots.get_mut(&id) {
                            slot_mut.last_shared_frame = (owner_id, serial);
                        }
                        self.record_monitor_presented(id, head_idx, now);
                        // If a newer video frame was deferred by `back_busy`, retry it once released.
                        if rs.back_busy
                            && let Some(slot_mut) = self.slots.get_mut(&id)
                        {
                            slot_mut.stale = true;
                        }
                    }
                } else if rs.back_busy {
                    // Caught-up head waiting on back slot release: retry immediately on release.
                    if let Some(slot_mut) = self.slots.get_mut(&id) {
                        slot_mut.stale = true;
                        slot_mut.due = now;
                    }
                } else if let Some(slot_mut) = self.slots.get_mut(&id) {
                    slot_mut.stale = false;
                }
                if !rs.back_busy {
                    let current_serial = stream.borrow().serial();
                    if let Some(SlotMedia::Video(Wallpaper::Video(video))) =
                        self.slots.get_mut(&id).map(|s| &mut s.media)
                    {
                        video.mark_seen(current_serial);
                    }
                }
                return;
            }
        }

        // Per-monitor CPU video presentation.
        let Some(shm_global) = self.display.shm.clone() else { return };
        let direct_single = viewport_src.is_some() && holder_count == 1;
        if direct_single {
            let fitted = self.display.heads[head_idx]
                .sheet
                .as_mut()
                .is_some_and(|sheet| sheet.fit_shm(&shm_global, &compositor, &queue, id, target_size));
            if !fitted {
                return;
            }
            let Some(back) = self.display.heads[head_idx]
                .sheet
                .as_ref()
                .and_then(|s| s.shm.as_ref())
                .and_then(shm::ShmChain::acquire_back)
            else {
                if let Some(slot_mut) = self.slots.get_mut(&id) {
                    slot_mut.stale = true;
                }
                return;
            };
            let sheet = self.display.heads[head_idx].sheet.as_mut().expect("fitted");
            let force_full = self.slots.get(&id).is_some_and(|s| s.stale) || sheet.buffer_size != target_size;
            let chain = sheet.shm.as_mut().expect("fitted");
            let stride = chain.stride();
            let (prev, dst) = chain.back_and_prev(back);
            let rendered_serial = {
                let mut s = stream.borrow_mut();
                if !s.render_sw_into(dst, target_size.0, target_size.1, stride) {
                    return;
                }
                s.serial()
            };
            let damage = match prev.filter(|_| !force_full) {
                Some(prev) => shm::diff_xrgb(prev, dst, target_size.0, target_size.1, stride),
                None => shm::DamageRects::full(target_size.0, target_size.1),
            };
            let buffer = chain.buffer(back).clone();
            let committed = sheet.commit_shm(
                &compositor,
                &queue,
                &buffer,
                target_size,
                viewport_src,
                &damage,
                force_full,
                req_id,
            );
            if let Some(SlotMedia::Video(Wallpaper::Video(video))) =
                self.slots.get_mut(&id).map(|s| &mut s.media)
            {
                video.mark_seen(rendered_serial);
            }
            if committed {
                if let Some(chain) = sheet.shm.as_mut() {
                    chain.mark_committed(back);
                }
                if let Some(slot_mut) = self.slots.get_mut(&id) {
                    slot_mut.last_shared_frame = (0, 0);
                }
                self.record_monitor_presented(id, head_idx, now);
            } else if let Some(slot_mut) = self.slots.get_mut(&id) {
                slot_mut.stale = false;
            }
            return;
        }

        // Fallback via `CpuFrame` (heterogeneous multi-holder, `Cut` bars/zoom, `!plain_picture`, or `ghost`).
        let ready = match self.slots.get_mut(&id).map(|s| &mut s.media) {
            Some(SlotMedia::Video(Wallpaper::Video(video))) => video.poll_cpu(force || is_new_frame),
            _ => false,
        };
        if !ready {
            return;
        }
        let stream_ref = stream.borrow();
        let Some(cpu_frame) = stream_ref.cpu_frame() else { return };
        let fitted = self.display.heads[head_idx]
            .sheet
            .as_mut()
            .is_some_and(|sheet| sheet.fit_shm(&shm_global, &compositor, &queue, id, target_size));
        if !fitted {
            return;
        }
        let Some(back) = self.display.heads[head_idx]
            .sheet
            .as_ref()
            .and_then(|s| s.shm.as_ref())
            .and_then(shm::ShmChain::acquire_back)
        else {
            if let Some(slot_mut) = self.slots.get_mut(&id) {
                slot_mut.stale = true;
            }
            return;
        };
        let sheet = self.display.heads[head_idx].sheet.as_mut().expect("fitted");
        let force_full = self.slots.get(&id).is_some_and(|s| s.stale) || sheet.buffer_size != target_size;
        let chain = sheet.shm.as_mut().expect("fitted");
        let stride = chain.stride();
        let (prev, dst) = chain.back_and_prev(back);
        let damage =
            if viewport_src.is_some() {
                shm::copy_and_diff_xrgb(
                    cpu_frame.bytes(),
                    cpu_frame.stride(),
                    prev.filter(|_| !force_full),
                    dst,
                    target_size.0,
                    target_size.1,
                    stride,
                )
            } else {
                wepaper_ipc::Cut::new(cpu_frame.size(), target_size, fit, framing)
                    .apply_bgra_to_bgra_strided(cpu_frame.bytes(), cpu_frame.stride(), dst, stride);
                if !look.plain_picture() {
                    look::apply_cpu_bgra(dst, stride, target_size.0, target_size.1, &look);
                }
                let ghost_blend = self.slots.get_mut(&id).and_then(|slot| {
                    let ghost = slot.ghost.as_mut()?;
                    if ghost.size() != target_size {
                        slot.ghost = None;
                        return None;
                    }
                    match ghost.left(now) {
                        Some(left) => Some(left),
                        None => {
                            slot.ghost = None;
                            None
                        }
                    }
                });
                if let Some(left) = ghost_blend
                    && let Some((ghost_px, _)) =
                        self.slots.get(&id).and_then(|s| s.ghost.as_ref()).and_then(|g| g.picture.as_cpu())
                {
                    fade::mix_strided(
                        dst,
                        stride,
                        ghost_px,
                        target_size.0 as usize * 4,
                        target_size.0 as usize * 4,
                        target_size.1 as usize,
                        1.0 - left,
                    );
                }
                match prev.filter(|_| !force_full) {
                    Some(prev) => shm::diff_xrgb(prev, dst, target_size.0, target_size.1, stride),
                    None => shm::DamageRects::full(target_size.0, target_size.1),
                }
            };
        drop(stream_ref);
        let buffer = chain.buffer(back).clone();
        let committed = sheet.commit_shm(
            &compositor,
            &queue,
            &buffer,
            target_size,
            viewport_src,
            &damage,
            force_full,
            req_id,
        );
        if committed {
            if let Some(chain) = sheet.shm.as_mut() {
                chain.mark_committed(back);
            }
            if let Some(slot_mut) = self.slots.get_mut(&id) {
                slot_mut.last_shared_frame = (0, 0);
            }
            self.record_monitor_presented(id, head_idx, now);
        } else if let Some(slot_mut) = self.slots.get_mut(&id) {
            slot_mut.stale = false;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn present_cpu_video_shaded(
        &mut self,
        id: u32,
        head_idx: usize,
        size: (u32, u32),
        _fill: Fill,
        look: look::Look,
        paused: bool,
        force: bool,
        now: Instant,
    ) -> bool {
        let (auto_tex, max_width, limits) = self.output_render_limits();
        if self
            .backend
            .ensure_cpu_gl(&self.settings, &self.plugins.manifests, auto_tex, limits, max_width)
            .is_err()
        {
            return false;
        }
        let compositor = self.display.compositor.clone();
        let queue = self.display.queue.clone();
        let Some(shm_global) = self.display.shm.clone() else { return false };
        let fitted = self.display.heads[head_idx]
            .sheet
            .as_mut()
            .is_some_and(|sheet| sheet.fit_shm(&shm_global, &compositor, &queue, id, size));
        if !fitted {
            return false;
        }
        let Some(back) = self.display.heads[head_idx]
            .sheet
            .as_ref()
            .and_then(|s| s.shm.as_ref())
            .and_then(shm::ShmChain::acquire_back)
        else {
            if let Some(slot_mut) = self.slots.get_mut(&id) {
                slot_mut.stale = true;
            }
            return false;
        };
        let clock = self.slots.get(&id).map_or(0.0, |s| s.clock);
        let input =
            FrameInput { time: clock, pointer: [0.5, 0.5], pointer_down: false, daytime: control::daytime() };
        let drew = {
            let Backend::Cpu { gl: Some(gl), scratch_bgra, .. } = &mut self.backend else { return false };
            if gl.make_current_surfaceless().is_err() {
                return false;
            }
            let Ok(target) = gl.engine.pool().take(size.0, size.1, gpu::TextureFormat::Rgba8) else {
                return false;
            };
            let ok = match self.slots.get_mut(&id).map(|s| &mut s.media) {
                Some(SlotMedia::Video(wallpaper)) => {
                    if let Wallpaper::Video(video) = wallpaper {
                        let _ = video.stream().borrow_mut().ensure_gl_texture(gl.engine.gl());
                    }
                    paint_wallpaper(
                        gl,
                        wallpaper,
                        look,
                        clock,
                        &input,
                        Some(target.framebuffer()),
                        size,
                        force,
                        false,
                    )
                }
                _ => false,
            };
            if ok {
                scratch_bgra.resize(size.0 as usize * size.1 as usize * 4, 0);
                target.read_bgra_into(scratch_bgra);
            }
            gl.engine.pool().give(target);
            ok
        };
        if !drew {
            return false;
        }
        let Backend::Cpu { scratch_bgra, .. } = &self.backend else { return false };
        let sheet = self.display.heads[head_idx].sheet.as_mut().expect("fitted");
        let force_full = self.slots.get(&id).is_some_and(|s| s.stale) || sheet.buffer_size != size;
        let chain = sheet.shm.as_mut().expect("fitted");
        let stride = chain.stride();
        let (prev, dst) = chain.back_and_prev(back);
        let damage = shm::flip_and_diff_bgra(
            scratch_bgra,
            size.0 as usize * 4,
            prev.filter(|_| !force_full),
            dst,
            size.0,
            size.1,
            stride,
        );
        let buffer = chain.buffer(back).clone();
        let req_id = (!paused).then_some(id);
        let committed =
            sheet.commit_shm(&compositor, &queue, &buffer, size, None, &damage, force_full, req_id);
        if committed {
            if let Some(chain) = sheet.shm.as_mut() {
                chain.mark_committed(back);
            }
            if let Some(slot_mut) = self.slots.get_mut(&id) {
                slot_mut.last_shared_frame = (0, 0);
            }
            self.record_monitor_presented(id, head_idx, now);
        } else if let Some(slot_mut) = self.slots.get_mut(&id) {
            slot_mut.stale = false;
        }
        true
    }

    fn record_monitor_presented(&mut self, id: u32, head_idx: usize, now: Instant) {
        self.display.heads[head_idx].pointer_dirty = false;
        if let Some(slot) = self.slots.get_mut(&id) {
            slot.stale = false;
            if slot.paused {
                slot.paused_since = Some(now);
                slot.pause_tier = 1;
            }
            slot.last_draw = now;
            if now.duration_since(slot.frames.0) >= Duration::from_secs(1) {
                slot.frames = (now, 0, slot.frames.1);
            }
            slot.frames.1 += 1;
            if slot.retiring.is_some() && slot.handed.is_none() {
                slot.handed = Some(Instant::now());
            }
        }
    }
}
