//! One wallpaper giving way to another: how far the change is, and the mixing.

use std::time::{Duration, Instant};

use wepaper_engine::gpu;

/// The pass that lays the old wallpaper's last picture over the new one: all of its
/// colour, as much of it as `u_Amount`.
pub const SHADER: &str = "#version 330 core
uniform sampler2D u_Frame;
uniform float u_Amount;
in vec2 v_TexCoord;
out vec4 color;
void main() { color = vec4(texture(u_Frame, v_TexCoord).rgb, u_Amount); }
";

/// Below this remaining share an 8-bit colour channel no longer changes.
const CUTOFF: f32 = 1.0 - 1.0 / 512.0;

/// What a monitor showed when its wallpaper changed: a GPU render target in GPU
/// mode, or a CPU `XRGB8888`/`BGRA` pixel buffer in software mode (zero VRAM).
pub enum GhostPicture {
    /// Offscreen GPU render target.
    Gpu(gpu::Target),
    /// Packed `XRGB8888`/`BGRA` pixels in CPU memory.
    Cpu { pixels: Vec<u8>, size: (u32, u32) },
}

impl GhostPicture {
    /// Width and height of the stored picture in pixels.
    pub fn size(&self) -> (u32, u32) {
        match self {
            Self::Gpu(target) => (target.width(), target.height()),
            Self::Cpu { size, .. } => *size,
        }
    }

    /// The GPU render target when GPU-backed.
    pub fn as_gpu(&self) -> Option<&gpu::Target> {
        match self {
            Self::Gpu(target) => Some(target),
            Self::Cpu { .. } => None,
        }
    }

    /// The pixel slice and `(width, height)` when CPU-backed.
    pub fn as_cpu(&self) -> Option<(&[u8], (u32, u32))> {
        match self {
            Self::Cpu { pixels, size } => Some((pixels.as_slice(), *size)),
            Self::Gpu(_) => None,
        }
    }
}

/// What a monitor showed when its wallpaper changed, laid over the new wallpaper
/// and let go of little by little.
pub struct Ghost {
    /// The old wallpaper's last picture, as the monitor showed it.
    pub picture: GhostPicture,
    pub lasts: Duration,
    /// When the new wallpaper drew its first frame: the change runs from there.
    pub began: Option<Instant>,
}

impl Ghost {
    /// A GPU-backed ghost from a render target.
    pub fn gpu(picture: gpu::Target, lasts: Duration) -> Self {
        Self { picture: GhostPicture::Gpu(picture), lasts, began: None }
    }

    /// A CPU-backed ghost from a packed `XRGB8888`/`BGRA` frame (zero VRAM).
    pub fn cpu(pixels: Vec<u8>, size: (u32, u32), lasts: Duration) -> Self {
        Self { picture: GhostPicture::Cpu { pixels, size }, lasts, began: None }
    }

    /// Width and height of the ghost picture in pixels.
    pub fn size(&self) -> (u32, u32) {
        self.picture.size()
    }

    /// How much of the old picture still shows at `now`, 1 to 0. `None` when the
    /// change is over.
    pub fn left(&mut self, now: Instant) -> Option<f32> {
        let began = *self.began.get_or_insert(now);
        let amount = eased(now.duration_since(began), self.lasts);
        (amount < CUTOFF).then_some(1.0 - amount)
    }

    /// Whether the change is already over at `now`, without starting its clock.
    pub fn expired(&self, now: Instant) -> bool {
        self.began.is_some_and(|began| eased(now.duration_since(began), self.lasts) >= CUTOFF)
    }
}

/// How far a change is `elapsed` into the time it `lasts`, from 0 (all of the old
/// wallpaper) to 1 (all of the new), slow at both ends.
pub fn eased(elapsed: Duration, lasts: Duration) -> f32 {
    if lasts.is_zero() {
        return 1.0;
    }
    let t = (elapsed.as_secs_f32() / lasts.as_secs_f32()).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline(always)]
fn blend8(dst: &mut [u8; 8], src: &[u8; 8], new64: u64, old64: u64) {
    const LO: u64 = 0x00FF_00FF_00FF_00FF;
    const HI: u64 = !LO;
    let a = u64::from_ne_bytes(*dst);
    let b = u64::from_ne_bytes(*src);
    let lo = (((a & LO) * new64 + (b & LO) * old64) >> 8) & LO;
    let hi = (((a >> 8) & LO) * new64 + ((b >> 8) & LO) * old64) & HI;
    *dst = (lo | hi).to_ne_bytes();
}

/// Mixes `frame` with `from`, byte for byte: `amount` of `frame` (0 to 1), the rest
/// of `from`. Bit-exact with `((frame * new + from * (256 - new)) >> 8)`.
pub fn mix(frame: &mut [u8], from: &[u8], amount: f32) {
    let len = frame.len().min(from.len());
    let frame = &mut frame[..len];
    let from = &from[..len];
    let new = (amount.clamp(0.0, 1.0) * 256.0).round() as u32;
    if new >= 256 {
        return;
    }
    if new == 0 {
        frame.copy_from_slice(from);
        return;
    }
    let old = 256 - new;
    let new64 = u64::from(new);
    let old64 = u64::from(old);

    let (dst32, dst_rem) = frame.as_chunks_mut::<32>();
    let (src32, src_rem) = from.as_chunks::<32>();
    for (d, s) in dst32.iter_mut().zip(src32) {
        let (d8, _) = d.as_chunks_mut::<8>();
        let (s8, _) = s.as_chunks::<8>();
        blend8(&mut d8[0], &s8[0], new64, old64);
        blend8(&mut d8[1], &s8[1], new64, old64);
        blend8(&mut d8[2], &s8[2], new64, old64);
        blend8(&mut d8[3], &s8[3], new64, old64);
    }
    let (dst8, dst_tail) = dst_rem.as_chunks_mut::<8>();
    let (src8, src_tail) = src_rem.as_chunks::<8>();
    for (d, s) in dst8.iter_mut().zip(src8) {
        blend8(d, s, new64, old64);
    }
    for (pixel, before) in dst_tail.iter_mut().zip(src_tail) {
        *pixel = ((u32::from(*pixel) * new + u32::from(*before) * old) >> 8) as u8;
    }
}

/// Mixes two row-strided buffers (`amount` of `frame`, the rest of `from`).
pub fn mix_strided(
    frame: &mut [u8],
    frame_stride: usize,
    from: &[u8],
    from_stride: usize,
    row_bytes: usize,
    height: usize,
    amount: f32,
) {
    if row_bytes == 0 || height == 0 || frame_stride < row_bytes || from_stride < row_bytes {
        return;
    }
    if frame_stride == row_bytes && from_stride == row_bytes {
        let total = row_bytes.saturating_mul(height);
        if total <= frame.len() && total <= from.len() {
            mix(&mut frame[..total], &from[..total], amount);
            return;
        }
    }
    for y in 0..height {
        let dst_at = y * frame_stride;
        let src_at = y * from_stride;
        let (Some(dst_row), Some(src_row)) =
            (frame.get_mut(dst_at..dst_at + row_bytes), from.get(src_at..src_at + row_bytes))
        else {
            break;
        };
        mix(dst_row, src_row, amount);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_starts_with_the_old_and_ends_with_the_new() {
        let lasts = Duration::from_millis(400);
        assert_eq!(eased(Duration::ZERO, lasts), 0.0);
        assert_eq!(eased(lasts, lasts), 1.0);
        assert_eq!(eased(lasts * 3, lasts), 1.0);
        assert_eq!(eased(lasts / 2, lasts), 0.5);
        // Slow at the ends: a quarter of the time is less than a quarter of the way.
        assert!(eased(lasts / 4, lasts) < 0.25);
        assert!(eased(lasts * 3 / 4, lasts) > 0.75);
        // No time to take: the new wallpaper is there at once.
        assert_eq!(eased(Duration::ZERO, Duration::ZERO), 1.0);
    }

    #[test]
    fn frames_are_mixed_byte_for_byte() {
        let from = [0u8, 100, 200, 255];
        let mut frame = [255u8, 100, 0, 255];
        mix(&mut frame, &from, 0.0);
        assert_eq!(frame, from, "none of the new");
        let mut frame = [255u8, 100, 0, 255];
        mix(&mut frame, &from, 1.0);
        assert_eq!(frame, [255, 100, 0, 255], "all of the new");
        let mut frame = [255u8, 100, 0, 255];
        mix(&mut frame, &from, 0.5);
        assert_eq!(frame, [127, 100, 100, 255], "half of each, and what is the same stays");
    }

    #[test]
    fn swar_mix_matches_scalar_across_lengths_and_weights() {
        for len in [0usize, 1, 3, 7, 8, 15, 31, 32, 33, 63, 64, 99] {
            let from: Vec<u8> = (0..len).map(|i| ((i * 37 + 13) & 0xff) as u8).collect();
            let orig: Vec<u8> = (0..len).map(|i| ((i * 53 + 211) & 0xff) as u8).collect();
            for step in [0u32, 1, 17, 64, 128, 191, 255, 256] {
                let amount = step as f32 / 256.0;
                let mut got = orig.clone();
                mix(&mut got, &from, amount);
                let new = (amount.clamp(0.0, 1.0) * 256.0).round() as u32;
                let old = 256 - new;
                let want: Vec<u8> = orig
                    .iter()
                    .zip(&from)
                    .map(|(&p, &b)| ((u32::from(p) * new + u32::from(b) * old) >> 8) as u8)
                    .collect();
                assert_eq!(got, want, "len={len} step={step}");
            }
        }
    }

    #[test]
    fn strided_mix_preserves_row_padding() {
        let mut dst = vec![100, 100, 100, 255, 0xAA, 0xBB, 200, 200, 200, 255, 0xCC, 0xDD];
        let from = vec![0, 0, 0, 255, 100, 100, 100, 255];
        mix_strided(&mut dst, 6, &from, 4, 4, 2, 0.5);
        assert_eq!(dst, [50, 50, 50, 255, 0xAA, 0xBB, 150, 150, 150, 255, 0xCC, 0xDD]);
    }

    #[test]
    fn cpu_ghost_ends_at_cutoff_and_reports_expired() {
        let began = Instant::now();
        let lasts = Duration::from_millis(500);
        let mut ghost = Ghost::cpu(vec![1; 16], (2, 2), lasts);
        assert_eq!(ghost.size(), (2, 2));
        assert!(ghost.picture.as_cpu().is_some());
        assert!(ghost.picture.as_gpu().is_none());
        assert!(!ghost.expired(began));
        assert_eq!(ghost.left(began), Some(1.0));
        assert!(!ghost.expired(began + lasts / 2));
        assert!(ghost.left(began + lasts).is_none());
        assert!(ghost.expired(began + lasts));
    }
}
