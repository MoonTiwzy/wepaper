//! The smooth random field turbulence reads, and the cheap sine oscillators use.

/// A smooth random vector at `point`, each component in `[-1, 1]`.
///
/// Value noise on the unit lattice: one hash per corner gives all three components,
/// so a sample costs eight hashes instead of twenty-four.
pub(crate) fn vector(point: [f32; 3]) -> [f32; 3] {
    let (weights, bits) = sample_corners(point);
    let mut sx = 0.0f32;
    let mut sy = 0.0f32;
    let mut sz = 0.0f32;
    for i in 0..8 {
        let w = weights[i];
        let b = bits[i];
        sx += w * (b & 0x3ff) as f32;
        sy += w * ((b >> 10) & 0x3ff) as f32;
        sz += w * ((b >> 20) & 0x3ff) as f32;
    }
    const SCALE: f32 = 2.0 / 1023.0;
    [
        (sx * SCALE - 1.0).clamp(-1.0, 1.0),
        (sy * SCALE - 1.0).clamp(-1.0, 1.0),
        (sz * SCALE - 1.0).clamp(-1.0, 1.0),
    ]
}

/// First two components of [`vector`] for 2D turbulence (`mask.z == 0`).
pub(crate) fn vector2(point: [f32; 3]) -> [f32; 2] {
    let (weights, bits) = sample_corners(point);
    let mut sx = 0.0f32;
    let mut sy = 0.0f32;
    for i in 0..8 {
        let w = weights[i];
        let b = bits[i];
        sx += w * (b & 0x3ff) as f32;
        sy += w * ((b >> 10) & 0x3ff) as f32;
    }
    const SCALE: f32 = 2.0 / 1023.0;
    [(sx * SCALE - 1.0).clamp(-1.0, 1.0), (sy * SCALE - 1.0).clamp(-1.0, 1.0)]
}

#[inline(always)]
fn sample_corners(point: [f32; 3]) -> ([f32; 8], [u32; 8]) {
    let x0 = floor(point[0]);
    let y0 = floor(point[1]);
    let z0 = floor(point[2]);
    let x1 = x0.wrapping_add(1);
    let y1 = y0.wrapping_add(1);
    let z1 = z0.wrapping_add(1);
    // Far from the origin the cell saturates and the fraction is no fraction any more;
    // clamped, the field is merely flat there.
    let bx1 = fade((point[0] - x0 as f32).clamp(0.0, 1.0));
    let by1 = fade((point[1] - y0 as f32).clamp(0.0, 1.0));
    let bz1 = fade((point[2] - z0 as f32).clamp(0.0, 1.0));
    let bx0 = 1.0 - bx1;
    let by0 = 1.0 - by1;
    let bz0 = 1.0 - bz1;

    let w00 = bx0 * by0;
    let w10 = bx1 * by0;
    let w01 = bx0 * by1;
    let w11 = bx1 * by1;

    let weights = [w00 * bz0, w10 * bz0, w01 * bz0, w11 * bz0, w00 * bz1, w10 * bz1, w01 * bz1, w11 * bz1];

    let hx0 = (x0 as u32).wrapping_mul(0x8da6_b343);
    let hx1 = (x1 as u32).wrapping_mul(0x8da6_b343);
    let hy0 = (y0 as u32).wrapping_mul(0xd816_3841);
    let hy1 = (y1 as u32).wrapping_mul(0xd816_3841);
    let hz0 = (z0 as u32).wrapping_mul(0xcb1a_b31f);
    let hz1 = (z1 as u32).wrapping_mul(0xcb1a_b31f);

    let yz00 = hy0 ^ hz0;
    let yz10 = hy1 ^ hz0;
    let yz01 = hy0 ^ hz1;
    let yz11 = hy1 ^ hz1;

    let bits = [
        mix_hash(hx0 ^ yz00),
        mix_hash(hx1 ^ yz00),
        mix_hash(hx0 ^ yz10),
        mix_hash(hx1 ^ yz10),
        mix_hash(hx0 ^ yz01),
        mix_hash(hx1 ^ yz01),
        mix_hash(hx0 ^ yz11),
        mix_hash(hx1 ^ yz11),
    ];
    (weights, bits)
}

/// The whole number at or below `x`. `f32::floor` is a library call on the baseline
/// x86-64 target, and this runs several times per particle per frame.
#[inline(always)]
fn floor(x: f32) -> i32 {
    let whole = x as i32;
    whole.wrapping_sub(i32::from(whole as f32 > x))
}

/// Smoothstep, so the field has no creases at cell borders.
#[inline(always)]
fn fade(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// Finalizes a lattice coordinate hash.
#[inline(always)]
fn mix_hash(mut h: u32) -> u32 {
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297a_2d39);
    h ^ (h >> 15)
}

/// The sine of `angle` to about three decimals, several times cheaper than the exact
/// one; oscillators run it for every particle every frame.
pub(crate) fn sin(angle: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    if !angle.is_finite() {
        return 0.0;
    }
    // Clamped for angles too large to wrap exactly: any value in range will do there.
    let x = (angle - TAU * floor(angle * (1.0 / TAU) + 0.5) as f32).clamp(-PI, PI);
    let y = (4.0 / PI) * x - (4.0 / (PI * PI)) * x * x.abs();
    0.225 * (y * y.abs() - y) + y
}

/// The cosine of `angle`, as cheap as [`sin`].
pub(crate) fn cos(angle: f32) -> f32 {
    sin(angle + std::f32::consts::FRAC_PI_2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_field_is_bounded_continuous_and_not_constant() {
        let mut low = f32::MAX;
        let mut high = f32::MIN;
        let mut previous = vector([0.0, 0.3, 0.7]);
        for step in 1..4000 {
            let at = vector([step as f32 * 0.01, 0.3, 0.7]);
            for axis in 0..3 {
                assert!((-1.0..=1.0).contains(&at[axis]));
                assert!((at[axis] - previous[axis]).abs() < 0.08, "a jump at step {step}");
                low = low.min(at[axis]);
                high = high.max(at[axis]);
            }
            previous = at;
        }
        assert!(low < -0.5 && high > 0.5);
        assert!(vector([f32::MAX, -f32::MAX, 1e30]).iter().all(|v| v.is_finite()));
        for step in 0..100 {
            let p = [step as f32 * 0.13 - 4.0, step as f32 * 0.07, step as f32 * 0.05];
            let v3 = vector(p);
            let v2 = vector2(p);
            assert_eq!([v3[0], v3[1]], v2);
        }
    }

    #[test]
    fn cheap_sine_stays_close_to_the_exact_one() {
        for step in -4000..4000 {
            let angle = step as f32 * 0.01;
            assert!((sin(angle) - angle.sin()).abs() < 2e-3, "sin({angle})");
            assert!((cos(angle) - angle.cos()).abs() < 2e-3, "cos({angle})");
        }
        assert_eq!(sin(f32::NAN), 0.0);
        assert!([1e12, -1e12, f32::MAX, f32::MIN].iter().all(|&huge| sin(huge).abs() <= 1.001));
        assert_eq!([floor(-0.5), floor(-1.0), floor(0.0), floor(2.9), floor(-2.1)], [-1, -1, 0, 2, -3]);
    }
}
