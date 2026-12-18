//! Tiered VRAM and SHM reclamation for paused outputs.

use std::time::{Duration, Instant};

use wepaper_engine::gpu;
use wepaper_engine::scene::FrameInput;

use super::backend::paint_wallpaper;
use super::settings::Renderer;
use super::{Backend, Daemon, SlotMedia, control, shm, wayland};

/// Delay after pausing before replacing a live swapchain / double-buffered shm chain
/// with a single frozen `wl_shm` snapshot (`pause_vram = true`).
const PAUSE_TIER2_DELAY: Duration = Duration::from_millis(1500);

/// Delay after pausing before evicting GPU textures and paused video frame buffers
/// (`pause_vram = true`).
const PAUSE_TIER3_DELAY: Duration = Duration::from_secs(3);

/// Maximum width of a frozen `wl_shm` pause snapshot on GPU outputs.
const PAUSE_SNAPSHOT_MAX_WIDTH: u32 = 1280;

/// Whether every slot sharing `target_stream_id` is paused at Tier 3, making it safe to
/// tear down the shared underlying `VideoStream` without pulling memory out from under
/// another monitor still showing a Tier-1/Tier-2 direct DMA-BUF frame.
fn shared_video_all_tier3(
    target_stream_id: usize,
    slots: impl IntoIterator<Item = (Option<usize>, bool, u8)>,
) -> bool {
    slots
        .into_iter()
        .filter(|(stream_id, _, _)| *stream_id == Some(target_stream_id))
        .all(|(_, paused, tier)| paused && tier >= 3)
}

/// Computes downscaled even snapshot dimensions for GPU Tier-2 pause reclamation.
fn pause_snapshot_size(base: (u32, u32)) -> (u32, u32) {
    if base.0 <= PAUSE_SNAPSHOT_MAX_WIDTH {
        return (base.0.max(2), base.1.max(2));
    }
    let scale = PAUSE_SNAPSHOT_MAX_WIDTH as f32 / base.0 as f32;
    wayland::scaled_pixels(base, scale.clamp(0.25, 1.0))
}

/// Samples up to a 16x16 grid of a top-down BGR0 (`wl_shm` XRGB8888) buffer and returns an
/// opaque full-range `[r, g, b, u32::MAX]` color for `wp_single_pixel_buffer_v1`.
fn mean_bgr0_to_u32_rgba(pixels: &[u8], size: (u32, u32), stride: usize) -> [u32; 4] {
    const BLACK: [u32; 4] = [0, 0, 0, u32::MAX];
    let (w, h) = (size.0 as usize, size.1 as usize);
    if w == 0 || h == 0 || stride < w.saturating_mul(4) {
        return BLACK;
    }
    let needed = (h - 1).saturating_mul(stride).saturating_add(w * 4);
    if pixels.len() < needed {
        return BLACK;
    }
    let gx = w.min(16);
    let gy = h.min(16);
    let (mut sum_r, mut sum_g, mut sum_b) = (0u64, 0u64, 0u64);
    for iy in 0..gy {
        let y = ((iy * 2 + 1) * h) / (gy * 2);
        let row = y * stride;
        for ix in 0..gx {
            let x = ((ix * 2 + 1) * w) / (gx * 2);
            let off = row + x * 4;
            sum_b += u64::from(pixels[off]);
            sum_g += u64::from(pixels[off + 1]);
            sum_r += u64::from(pixels[off + 2]);
        }
    }
    let count = (gx * gy) as u64;
    let to_u32 = |sum: u64| (((sum + count / 2) / count).min(255) as u32) * 0x0101_0101;
    [to_u32(sum_r), to_u32(sum_g), to_u32(sum_b), u32::MAX]
}

impl Daemon {
    /// Advances Tier 2 (swapchain teardown / shm shrink) and Tier 3 (texture & video eviction)
    /// for paused outputs when `config/pause_vram` is enabled.
    pub(super) fn advance_pause_tiers(&mut self, now: Instant, wake: &mut Option<Instant>) {
        if !self.settings.pause_vram {
            return;
        }
        let mut any_tier3_evicted = false;
        let head_ids: Vec<u32> = self.display.heads.iter().map(|h| h.id).collect();
        for id in head_ids {
            let (paused_since, tier, has_media) = match self.slots.get(&id) {
                Some(slot) if slot.paused => (slot.paused_since, slot.pause_tier, slot.media.is_some()),
                _ => continue,
            };
            if !has_media || tier >= 3 {
                continue;
            }
            let Some(since) = paused_since else { continue };
            // Tier 2: replace live swapchain / double-buffered shm chain with a single frozen snapshot.
            if tier < 2 {
                let due_t2 = since + PAUSE_TIER2_DELAY;
                if now < due_t2 {
                    *wake = Some(wake.map_or(due_t2, |at| at.min(due_t2)));
                    continue;
                }
                self.enter_monitor_tier2(id);
                if let Some(slot) = self.slots.get_mut(&id) {
                    slot.pause_tier = 2;
                }
            }
            // Tier 3: evict textures / paused video frames when all sharers are paused.
            let tier_now = self.slots.get(&id).map_or(0, |s| s.pause_tier);
            if tier_now == 2 {
                let due_t3 = since + PAUSE_TIER3_DELAY;
                if now < due_t3 {
                    *wake = Some(wake.map_or(due_t3, |at| at.min(due_t3)));
                    continue;
                }
                if let Some(slot) = self.slots.get_mut(&id) {
                    slot.pause_tier = 3;
                }
                any_tier3_evicted |= self.try_evict_slot_tier3(id);
            }
        }
        // Paused devices also participate in Tier-3 texture/video eviction.
        let device_ids: Vec<u32> = self.devices.iter().map(|d| d.id).collect();
        for id in device_ids {
            let (paused_since, tier, has_media) = match self.slots.get(&id) {
                Some(slot) if slot.paused => (slot.paused_since, slot.pause_tier, slot.media.is_some()),
                _ => continue,
            };
            if !has_media || tier >= 3 {
                continue;
            }
            let Some(since) = paused_since else { continue };
            let due_t3 = since + PAUSE_TIER3_DELAY;
            if now < due_t3 {
                *wake = Some(wake.map_or(due_t3, |at| at.min(due_t3)));
                continue;
            }
            if let Some(slot) = self.slots.get_mut(&id) {
                slot.pause_tier = 3;
            }
            any_tier3_evicted |= self.try_evict_slot_tier3(id);
        }
        let any_paused_video_pre_tier3 = self
            .slots
            .values()
            .any(|s| s.paused && s.pause_tier < 3 && matches!(s.media, SlotMedia::Video(_)));
        if any_tier3_evicted || (self.deferred_pause_trim && !any_paused_video_pre_tier3) {
            self.drain_dmabuf_releases();
            if any_paused_video_pre_tier3 {
                // Another monitor's video is still paused pre-Tier-3 (may hold a live direct DMA-BUF):
                // eligible streams already trimmed in `try_evict_slot_tier3`, so only trim idle GL
                // targets/caches and defer global `VideoHub::trim_paused()` for embedded scene videos.
                self.deferred_pause_trim = true;
                self.backend.trim();
                self.backend.finish_gl();
            } else {
                self.deferred_pause_trim = false;
                self.backend.trim_paused();
            }
            // SAFETY: returns free allocator arenas to the OS; no live pointers invalidated.
            unsafe { libc::malloc_trim(0) };
        }
    }

    /// Reacts to a `covered` transition on an already-paused output:
    /// - `false -> true` at Tier >= 2: downgrades any `wl_shm` snapshot to a 4-byte single-pixel
    ///   buffer immediately (zero GL render, preserves Tier-3 texture eviction).
    /// - `true -> false` while displaying a 1x1 blank: marks the output stale so one visible
    ///   frozen frame is drawn immediately, then re-enters Tier 2 (`ShmSnapshot`) after delay.
    pub(super) fn apply_covered_transition(
        &mut self,
        id: u32,
        prev_covered: bool,
        covered: bool,
        now: Instant,
    ) {
        if prev_covered == covered {
            return;
        }
        let (paused, has_media, tier, scene_id) = match self.slots.get(&id) {
            Some(slot) => (slot.paused, slot.media.is_some(), slot.pause_tier, slot.media.scene_id()),
            None => return,
        };
        if !paused || !has_media {
            return;
        }
        if covered {
            if self.settings.pause_vram && tier >= 2 {
                let _ = self.enter_monitor_single_pixel(id);
            }
            return;
        }
        // Uncovered while still paused: restore a real frozen frame if blanked to 1x1.
        let is_single_pixel = self
            .display
            .heads
            .iter()
            .find(|h| h.id == id)
            .and_then(|h| h.sheet.as_ref())
            .is_some_and(wayland::Sheet::has_single_pixel_pause);
        if is_single_pixel {
            if let Some(slot) = self.slots.get_mut(&id) {
                slot.stale = true;
                slot.paused_since = Some(now);
                slot.pause_tier = 1;
            }
            if let Some(sid) = scene_id
                && let Some(shared) = self.shared_scenes.get_mut(&sid)
            {
                shared.evicted = false;
                shared.idle_sleeping = false;
            }
        }
    }

    /// Replaces a paused monitor's live swapchain, `wl_shm` chain, or snapshot with a 1x1 opaque
    /// `wp_single_pixel_buffer_v1` (~4 bytes compositor VRAM). Returns `true` if attached or already active.
    fn enter_monitor_single_pixel(&mut self, id: u32) -> bool {
        if !self.display.has_single_pixel() {
            return false;
        }
        let Some(head_idx) = self.display.heads.iter().position(|h| h.id == id) else { return false };
        let Some(sheet) =
            self.display.heads[head_idx].sheet.as_ref().filter(|s| s.is_configured() && s.has_viewport())
        else {
            return false;
        };
        if sheet.has_single_pixel_pause() {
            return true;
        }
        if sheet.egl.is_none()
            && sheet.shm.is_none()
            && !sheet.shm_shared
            && !sheet.has_dmabuf_active()
            && !sheet.has_snapshot_pause()
        {
            return false;
        }
        let rgba = match self.active_renderer {
            Renderer::Gpu => [0, 0, 0, u32::MAX],
            Renderer::Cpu => {
                if let Some((px, sz, stride)) = sheet.shm.as_ref().and_then(shm::ShmChain::last_frame) {
                    mean_bgr0_to_u32_rgba(px, sz, stride)
                } else if sheet.shm_shared
                    && let Some(owner_id) = self.slots.get(&id).map(|s| s.last_shared_frame.0)
                    && let Some(entry) = self.shared_shm.get(&owner_id)
                    && let Some((px, sz, stride)) = entry.chain.last_frame()
                {
                    mean_bgr0_to_u32_rgba(px, sz, stride)
                } else {
                    [0, 0, 0, u32::MAX]
                }
            }
        };
        let Some(pixel) = self.display.create_single_pixel(id, rgba) else { return false };
        let compositor = self.display.compositor.clone();
        let queue = self.display.queue.clone();
        match self.active_renderer {
            Renderer::Gpu => {
                let Backend::Gpu { gl, .. } = &mut self.backend else { return false };
                let entered = self.display.heads[head_idx].sheet.as_mut().is_some_and(|s| {
                    s.enter_pause_single_pixel(Some(&gl.context), &compositor, &queue, pixel)
                });
                if entered {
                    gl.current_surface = None;
                    gl.engine.trim();
                    let _ = self.connection.flush();
                }
                entered
            }
            Renderer::Cpu => {
                let entered = self.display.heads[head_idx]
                    .sheet
                    .as_mut()
                    .is_some_and(|s| s.enter_pause_single_pixel(None, &compositor, &queue, pixel));
                if entered {
                    if let Some(slot) = self.slots.get_mut(&id) {
                        slot.last_shared_frame = (0, 0);
                    }
                    self.prune_shared_shm();
                    let _ = self.connection.flush();
                }
                entered
            }
        }
    }

    fn enter_monitor_tier2(&mut self, id: u32) {
        if self.slots.get(&id).is_some_and(|s| s.covered) && self.enter_monitor_single_pixel(id) {
            return;
        }
        if self.display.shm.is_none() {
            return;
        }
        let Some(head_idx) = self.display.heads.iter().position(|h| h.id == id) else { return };
        let Some(sheet) = self.display.heads[head_idx].sheet.as_ref().filter(|s| s.is_configured()) else {
            return;
        };
        let pointer = self.display.heads[head_idx].pointer;
        let pointer_down = self.display.heads[head_idx].pointer_down;
        let render_base = sheet.render_pixels(self.settings.render_scale);

        match self.active_renderer {
            Renderer::Gpu => {
                let was_dmabuf = sheet.has_dmabuf_active();
                if sheet.egl.is_none() && !was_dmabuf {
                    return;
                }
                let snap_size =
                    if sheet.has_viewport() { pause_snapshot_size(render_base) } else { render_base };
                let Some(slot) = self.slots.get(&id) else { return };
                let look = slot.shown.look;
                let fill = slot.shown.fill.unwrap_or(self.settings.fill);
                let clock = match &slot.media {
                    SlotMedia::Scene(sid) => self.shared_scenes.get(sid).map_or(slot.clock, |s| s.clock),
                    _ => slot.clock,
                };
                let Backend::Gpu { gl, .. } = &mut self.backend else { return };
                if gl.make_current_surfaceless().is_err() {
                    return;
                }
                let Ok(target) = gl.engine.pool().take(snap_size.0, snap_size.1, gpu::TextureFormat::Rgba8)
                else {
                    return;
                };
                let input = FrameInput { time: clock, pointer, pointer_down, daytime: control::daytime() };
                let slot = self.slots.get_mut(&id).expect("checked above");
                let drew = match &mut slot.media {
                    SlotMedia::Scene(sid) => self.shared_scenes.get_mut(sid).is_some_and(|shared| {
                        shared.wallpaper.set_fill(fill);
                        shared.wallpaper.set_frame(look.frame());
                        paint_wallpaper(
                            gl,
                            &mut shared.wallpaper,
                            look,
                            clock,
                            &input,
                            Some(target.framebuffer()),
                            snap_size,
                            true,
                            true,
                        )
                    }),
                    SlotMedia::Video(wallpaper) => {
                        if was_dmabuf {
                            wallpaper.flush_direct_to_gl();
                        }
                        paint_wallpaper(
                            gl,
                            wallpaper,
                            look,
                            clock,
                            &input,
                            Some(target.framebuffer()),
                            snap_size,
                            true,
                            false,
                        )
                    }
                    SlotMedia::None => false,
                };
                let mut scratch_bgra = Vec::new();
                if drew {
                    let needed = snap_size.0 as usize * snap_size.1 as usize * 4;
                    scratch_bgra.resize(needed, 0);
                    target.read_bgra_into(&mut scratch_bgra);
                }
                gl.engine.pool().give(target);
                if !drew {
                    return;
                }
                let Ok(mut snapshot) = self.display.create_snapshot(id, snap_size.0, snap_size.1) else {
                    return;
                };
                snapshot.copy_from_bottom_up(&scratch_bgra, snap_size.0 as usize * 4);
                drop(scratch_bgra);
                let Backend::Gpu { gl, .. } = &mut self.backend else { return };
                let compositor = self.display.compositor.clone();
                let queue = self.display.queue.clone();
                if let Some(sheet) = self.display.heads[head_idx].sheet.as_mut() {
                    sheet.enter_pause_snapshot(Some(&gl.context), &compositor, &queue, snapshot, None);
                }
                gl.current_surface = None;
                gl.engine.trim();
                let _ = self.connection.flush();
            }
            Renderer::Cpu => {
                // Shrink a double-buffered `wl_shm` chain (or shared pool attachment) down to
                // a single frozen `ShmSnapshot` slot, preserving any active `viewport_source` crop.
                let viewport_src = sheet.viewport_source();
                let mut copied: Option<(Vec<u8>, (u32, u32), usize)> = None;
                if let Some((px, sz, stride)) = sheet.shm.as_ref().and_then(shm::ShmChain::last_frame) {
                    copied = Some((px.to_vec(), sz, stride));
                } else if sheet.shm_shared
                    && let Some(owner_id) = self.slots.get(&id).map(|s| s.last_shared_frame.0)
                    && let Some(entry) = self.shared_shm.get(&owner_id)
                    && let Some((px, sz, stride)) = entry.chain.last_frame()
                {
                    copied = Some((px.to_vec(), sz, stride));
                }
                let Some((pixels, size, stride)) = copied else { return };
                let Ok(mut snapshot) = self.display.create_snapshot(id, size.0, size.1) else { return };
                snapshot.copy_from_top_down(&pixels, stride);
                let compositor = self.display.compositor.clone();
                let queue = self.display.queue.clone();
                if let Some(sheet) = self.display.heads[head_idx].sheet.as_mut() {
                    sheet.enter_pause_snapshot(None, &compositor, &queue, snapshot, viewport_src);
                }
                if let Some(slot) = self.slots.get_mut(&id) {
                    slot.last_shared_frame = (0, 0);
                }
                self.prune_shared_shm();
                let _ = self.connection.flush();
            }
        }
    }

    fn try_evict_slot_tier3(&mut self, id: u32) -> bool {
        let Some(slot) = self.slots.get(&id) else { return false };
        match &slot.media {
            SlotMedia::None => false,
            SlotMedia::Scene(sid) => {
                let sid = *sid;
                let all_tier3 = self
                    .slots
                    .values()
                    .filter(|s| s.media.scene_id() == Some(sid))
                    .all(|s| s.paused && s.pause_tier >= 3);
                if !all_tier3 {
                    return false;
                }
                if let Some(gl) = self.backend.gl_mut() {
                    let _ = gl.make_current_surfaceless();
                }
                if let Some(shared) = self.shared_scenes.get_mut(&sid)
                    && !shared.evicted
                {
                    shared.wallpaper.evict_textures();
                    shared.evicted = true;
                    return true;
                }
                false
            }
            SlotMedia::Video(wp) => {
                let stream_id = wp.video_stream_id();
                self.release_slot_dmabuf(id);
                if let Some(target_sid) = stream_id {
                    let all_tier3 = shared_video_all_tier3(
                        target_sid,
                        self.slots.values().map(|s| {
                            let sid = match &s.media {
                                SlotMedia::Video(w) => w.video_stream_id(),
                                _ => None,
                            };
                            (sid, s.paused, s.pause_tier)
                        }),
                    );
                    if !all_tier3 {
                        return false;
                    }
                }
                if let Some(gl) = self.backend.gl_mut() {
                    let _ = gl.make_current_surfaceless();
                }
                if let Some(SlotMedia::Video(wallpaper)) = self.slots.get_mut(&id).map(|s| &mut s.media) {
                    wallpaper.evict_textures();
                    return true;
                }
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pause_snapshot_size_caps_large_monitors_and_keeps_even_dims() {
        assert_eq!(pause_snapshot_size((2560, 1440)), (1280, 720));
        assert_eq!(pause_snapshot_size((3840, 2160)), (1280, 720));
        assert_eq!(pause_snapshot_size((1280, 720)), (1280, 720));
        assert_eq!(pause_snapshot_size((800, 600)), (800, 600));
    }

    #[test]
    fn mean_bgr0_maps_channels_and_handles_padded_strides_and_empty_inputs() {
        // Pure BGR0 solid pixel: B=0x10, G=0x80, R=0xFF, X=0x00 with 8-byte row padding.
        let mut buf = vec![0u8; 4 * 24];
        for y in 0..4 {
            for x in 0..4 {
                let off = y * 24 + x * 4;
                buf[off] = 0x10;
                buf[off + 1] = 0x80;
                buf[off + 2] = 0xFF;
                buf[off + 3] = 0x00;
            }
        }
        assert_eq!(
            mean_bgr0_to_u32_rgba(&buf, (4, 4), 24),
            [0xFFFF_FFFF, 0x8080_8080, 0x1010_1010, u32::MAX]
        );
        // Empty / truncated buffers safely fall back to opaque black.
        assert_eq!(mean_bgr0_to_u32_rgba(&[], (0, 0), 0), [0, 0, 0, u32::MAX]);
        assert_eq!(mean_bgr0_to_u32_rgba(&buf[..8], (4, 4), 24), [0, 0, 0, u32::MAX]);
        assert_eq!(mean_bgr0_to_u32_rgba(&buf, (4, 4), 8), [0, 0, 0, u32::MAX]);
        // Larger-than-16x16 grid averages top-half black + bottom-half white to ~50% gray.
        let (w, h) = (32u32, 32u32);
        let mut split = vec![0u8; (w * h * 4) as usize];
        for y in (h / 2)..h {
            for x in 0..w {
                let off = ((y * w + x) * 4) as usize;
                split[off] = 200;
                split[off + 1] = 100;
                split[off + 2] = 50;
            }
        }
        assert_eq!(
            mean_bgr0_to_u32_rgba(&split, (w, h), (w * 4) as usize),
            [25 * 0x0101_0101, 50 * 0x0101_0101, 100 * 0x0101_0101, u32::MAX]
        );
    }

    #[test]
    fn shared_video_all_tier3_blocks_eviction_until_every_sharer_reaches_tier3() {
        // Two monitors sharing stream 0x100: Monitor 1 at Tier 3, Monitor 2 paused at Tier 1 -> blocked.
        assert!(!shared_video_all_tier3(0x100, [(Some(0x100), true, 3), (Some(0x100), true, 1)]));
        // Monitor 2 still unpaused -> blocked.
        assert!(!shared_video_all_tier3(0x100, [(Some(0x100), true, 3), (Some(0x100), false, 0)]));
        // Monitor 2 at Tier 2 (snapshot captured, not yet Tier 3) -> blocked.
        assert!(!shared_video_all_tier3(0x100, [(Some(0x100), true, 3), (Some(0x100), true, 2)]));
        // Both monitors sharing stream 0x100 at Tier 3, while an unrelated stream 0x200 is active -> allowed.
        assert!(shared_video_all_tier3(
            0x100,
            [(Some(0x100), true, 3), (Some(0x100), true, 3), (Some(0x200), false, 0), (None, false, 0)]
        ));
    }
}
