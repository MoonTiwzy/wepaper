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

/// What a monitor showed when its wallpaper changed, laid over the new wallpaper
/// and let go of little by little.
pub struct Ghost {
    /// The old wallpaper's last picture, as the monitor showed it.
    pub picture: gpu::Target,
    pub lasts: Duration,
    /// When the new wallpaper drew its first frame: the change runs from there.
    pub began: Option<Instant>,
}

impl Ghost {
    /// How much of the old picture still shows at `now`, 1 to 0. `None` when the
    /// change is over.
    pub fn left(&mut self, now: Instant) -> Option<f32> {
        let began = *self.began.get_or_insert(now);
        let amount = eased(now.duration_since(began), self.lasts);
        (amount < 1.0).then_some(1.0 - amount)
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

/// Mixes `frame` with `from`, byte for byte: `amount` of `frame` (0 to 1), the rest
/// of `from`.
pub fn mix(frame: &mut [u8], from: &[u8], amount: f32) {
    let new = (amount.clamp(0.0, 1.0) * 256.0).round() as u32;
    let old = 256 - new;
    for (pixel, before) in frame.iter_mut().zip(from) {
        *pixel = ((u32::from(*pixel) * new + u32::from(*before) * old) >> 8) as u8;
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
}
