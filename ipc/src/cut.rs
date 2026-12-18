//! An output's picture cut from a larger one, on the CPU: for a renderer plugin that
//! draws a page as a monitor would see it and gives a device the part its fill and
//! look frame, and for the daemon's snapshot of such a device. The same placement
//! as the engine's (`Frame`): the picture is fitted by the fill, enlarged by the zoom
//! about the output's middle and moved by the shifts.

use crate::Framing;

/// How a picture of another shape fills the output (the daemon's `fill`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fit {
    /// Covers the output, what does not fit is cropped.
    #[default]
    Cover,
    /// All of it, with bars.
    Contain,
    /// Covers the output, distorted.
    Stretch,
}

impl Fit {
    /// `cover`, `contain` or `stretch`.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "cover" => Some(Self::Cover),
            "contain" => Some(Self::Contain),
            "stretch" => Some(Self::Stretch),
            _ => None,
        }
    }

    /// The name on the wire.
    pub fn name(self) -> &'static str {
        match self {
            Self::Cover => "cover",
            Self::Contain => "contain",
            Self::Stretch => "stretch",
        }
    }
}

/// Where the pixels of an output come from in a picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cut {
    picture: (u32, u32),
    output: (u32, u32),
    /// The picture's size in output widths and heights, after the fill.
    span: (f32, f32),
    framing: Framing,
}

impl Cut {
    /// The cut of a `picture` large picture for an `output` large output.
    pub fn new(picture: (u32, u32), output: (u32, u32), fit: Fit, framing: Framing) -> Self {
        let (pw, ph) = (picture.0.max(1) as f32, picture.1.max(1) as f32);
        let (ow, oh) = (output.0.max(1) as f32, output.1.max(1) as f32);
        let scale = match fit {
            Fit::Cover => (ow / pw).max(oh / ph),
            Fit::Contain => (ow / pw).min(oh / ph),
            Fit::Stretch => 0.0,
        };
        let span = if fit == Fit::Stretch { (1.0, 1.0) } else { (pw * scale / ow, ph * scale / oh) };
        let zoom = if framing.zoom.is_finite() && framing.zoom > 0.0 { framing.zoom } else { 1.0 };
        Self { picture, output, span, framing: Framing { zoom, ..framing } }
    }

    /// Where the middle of the output's pixel `x`, `y` (from the top left) is in the
    /// picture, in its pixels from the top left; `None` where the picture is not.
    pub fn source(&self, x: u32, y: u32) -> Option<(f32, f32)> {
        // The output's point, in its widths and heights from the middle, up.
        let ux = (x as f32 + 0.5) / self.output.0.max(1) as f32 - 0.5;
        let uy = 0.5 - (y as f32 + 0.5) / self.output.1.max(1) as f32;
        // Before the zoom and the shifts, then in the picture's widths and heights.
        let vx = (ux - self.framing.shift_x) / self.framing.zoom / self.span.0;
        let vy = (uy - self.framing.shift_y) / self.framing.zoom / self.span.1;
        if vx.abs() > 0.5 || vy.abs() > 0.5 {
            return None;
        }
        Some(((vx + 0.5) * self.picture.0 as f32, (0.5 - vy) * self.picture.1 as f32))
    }

    /// The rectangle of `picture` (in source pixels: `x, y, width, height`) that maps
    /// onto the entire output, when nothing outside `picture` is visible.
    ///
    /// Suitable for Wayland `wp_viewport.set_source`: coordinates are quantized to
    /// 1/256 pixel (`wl_fixed`) and guaranteed to stay strictly within `[0..pw, 0..ph]`
    /// with positive dimensions. Returns `None` when black bars or borders would show
    /// (e.g. `Fit::Contain` on mismatched aspect ratios, or `zoom < 1.0`).
    pub fn viewport_source(&self) -> Option<(f64, f64, f64, f64)> {
        if self.picture.0 == 0 || self.picture.1 == 0 || self.output.0 == 0 || self.output.1 == 0 {
            return None;
        }
        let (pw, ph) = (f64::from(self.picture.0), f64::from(self.picture.1));
        let zoom = f64::from(self.framing.zoom);
        let shift_x = f64::from(self.framing.shift_x);
        let shift_y = f64::from(self.framing.shift_y);
        let (sx_span, sy_span) = (f64::from(self.span.0), f64::from(self.span.1));
        if !zoom.is_finite()
            || !shift_x.is_finite()
            || !shift_y.is_finite()
            || zoom <= 0.0
            || sx_span <= 0.0
            || sy_span <= 0.0
        {
            return None;
        }
        let sx0 = ((-0.5 - shift_x) / zoom / sx_span + 0.5) * pw;
        let sx1 = ((0.5 - shift_x) / zoom / sx_span + 0.5) * pw;
        let sy0 = (0.5 - (0.5 - shift_y) / zoom / sy_span) * ph;
        let sy1 = (0.5 - (-0.5 - shift_y) / zoom / sy_span) * ph;
        // Tolerance for floating-point rounding when edges align exactly with the picture.
        const EPS: f64 = 1e-4;
        if sx0 < -EPS || sy0 < -EPS || sx1 > pw + EPS || sy1 > ph + EPS {
            return None;
        }
        let quantize = |a: f64, b: f64, max: u32| -> (f64, f64) {
            let max256 = u64::from(max) * 256;
            let lo = (a.clamp(0.0, f64::from(max)) * 256.0).floor() as u64;
            let hi = (b.clamp(0.0, f64::from(max)) * 256.0).ceil() as u64;
            let hi = hi.min(max256);
            let mut lo = lo.min(max256.saturating_sub(1));
            let len = hi.saturating_sub(lo).max(1);
            if lo + len > max256 {
                lo = max256 - len;
            }
            (lo as f64 / 256.0, len as f64 / 256.0)
        };
        let (x, w) = quantize(sx0, sx1, self.picture.0);
        let (y, h) = quantize(sy0, sy1, self.picture.1);
        Some((x, y, w, h))
    }

    /// The output's picture: four bytes a pixel in the order of `picture`'s, black
    /// where the picture is not, sampled between the four nearest pixels.
    pub fn apply(&self, picture: &[u8]) -> Vec<u8> {
        let (ow, oh) = self.output;
        let stride = self.picture.0 as usize * 4;
        let dst_stride = ow as usize * 4;
        let mut out = vec![0u8; dst_stride * oh as usize];
        self.apply_bgra_to_bgra_strided(picture, stride, &mut out, dst_stride);
        out
    }

    /// Cuts tightly packed BGRA/BGR0 `picture` into `out` as tightly packed RGB (3 bytes/pixel),
    /// reusing `out`'s allocation.
    pub fn apply_bgra_to_rgb(&self, picture: &[u8], out: &mut Vec<u8>) {
        self.apply_bgra_to_rgb_strided(picture, self.picture.0 as usize * 4, out);
    }

    /// Cuts row-strided BGRA/BGR0 `picture` into `out` as tightly packed RGB (3 bytes/pixel),
    /// reusing `out`'s allocation.
    pub fn apply_bgra_to_rgb_strided(&self, picture: &[u8], stride: usize, out: &mut Vec<u8>) {
        let dst_stride = self.output.0 as usize * 3;
        out.resize(dst_stride * self.output.1 as usize, 0);
        self.resample::<3, true, false>(picture, stride, out, dst_stride);
    }

    /// Cuts tightly packed BGRA `picture` into `out` as tightly packed RGBA (4 bytes/pixel),
    /// preserving the alpha channel and reusing `out`'s allocation.
    pub fn apply_bgra_to_rgba(&self, picture: &[u8], out: &mut Vec<u8>) {
        let dst_stride = self.output.0 as usize * 4;
        out.resize(dst_stride * self.output.1 as usize, 0);
        self.resample::<4, true, false>(picture, self.picture.0 as usize * 4, out, dst_stride);
    }

    /// Cuts row-strided BGR0 `picture` (opaque, byte 3 ignored) into `out` as tightly packed
    /// RGBA with alpha set to `255`, reusing `out`'s allocation.
    pub fn apply_bgr0_to_rgba_strided(&self, picture: &[u8], stride: usize, out: &mut Vec<u8>) {
        let dst_stride = self.output.0 as usize * 4;
        out.resize(dst_stride * self.output.1 as usize, 0);
        self.resample::<4, true, true>(picture, stride, out, dst_stride);
    }

    /// Cuts row-strided 4-byte pixels (`picture`, `src_stride`) directly into `dst`
    /// (`dst_stride`) keeping channel order, without allocating.
    pub fn apply_bgra_to_bgra_strided(
        &self,
        picture: &[u8],
        src_stride: usize,
        dst: &mut [u8],
        dst_stride: usize,
    ) {
        self.resample::<4, false, false>(picture, src_stride, dst, dst_stride);
    }

    /// Fixed-point bilinear resampling with affine stepping hoisted out of the inner loop.
    fn resample<const OUT_BPP: usize, const SWAP_RB: bool, const OPAQUE_ALPHA: bool>(
        &self,
        picture: &[u8],
        src_stride: usize,
        dst: &mut [u8],
        dst_stride: usize,
    ) {
        let (pw, ph) = (self.picture.0 as usize, self.picture.1 as usize);
        let (ow, oh) = (self.output.0 as usize, self.output.1 as usize);
        if ow == 0 || oh == 0 || dst_stride < ow * OUT_BPP || dst.len() < dst_stride * oh {
            return;
        }
        let fill_black_row = |row: &mut [u8]| {
            if OUT_BPP == 3 {
                row[..ow * 3].fill(0);
            } else {
                for px in row[..ow * 4].as_chunks_mut::<4>().0 {
                    *px = [0, 0, 0, 255];
                }
            }
        };
        if pw == 0 || ph == 0 || src_stride < pw * 4 || picture.len() < src_stride * (ph - 1) + pw * 4 {
            for y in 0..oh {
                fill_black_row(&mut dst[y * dst_stride..(y + 1) * dst_stride]);
            }
            return;
        }

        // Affine mapping: source pixel center at output (x, y) is (sx_start + x*sx_step, sy_start + y*sy_step).
        let zoom = f64::from(self.framing.zoom);
        let (sx_span, sy_span) = (f64::from(self.span.0), f64::from(self.span.1));
        let (pw_f, ph_f) = (pw as f64, ph as f64);
        let (ow_f, oh_f) = (ow as f64, oh as f64);
        let sx_step = pw_f / (ow_f * zoom * sx_span);
        let sx_start = ((0.5 / ow_f - 0.5 - f64::from(self.framing.shift_x)) / zoom / sx_span + 0.5) * pw_f;
        let sy_step = ph_f / (oh_f * zoom * sy_span);
        let sy_start = (0.5 - (0.5 - 0.5 / oh_f - f64::from(self.framing.shift_y)) / zoom / sy_span) * ph_f;
        if !sx_start.is_finite()
            || !sy_start.is_finite()
            || !sx_step.is_finite()
            || !sy_step.is_finite()
            || sx_step <= 0.0
            || sy_step <= 0.0
        {
            for y in 0..oh {
                fill_black_row(&mut dst[y * dst_stride..(y + 1) * dst_stride]);
            }
            return;
        }

        #[cfg(target_arch = "x86_64")]
        let use_avx2 = is_x86_feature_detected!("avx2");

        // 1:1 identity fast path: no scaling, no offset, same dimensions.
        let identity = pw == ow
            && ph == oh
            && (sx_step - 1.0).abs() < 1e-6
            && (sy_step - 1.0).abs() < 1e-6
            && (sx_start - 0.5).abs() < 1e-5
            && (sy_start - 0.5).abs() < 1e-5;
        if identity {
            for y in 0..oh {
                let srow = &picture[y * src_stride..y * src_stride + ow * 4];
                let drow = &mut dst[y * dst_stride..y * dst_stride + ow * OUT_BPP];
                if OUT_BPP == 4 && !SWAP_RB && !OPAQUE_ALPHA {
                    drow.copy_from_slice(srow);
                } else {
                    #[cfg(target_arch = "x86_64")]
                    if use_avx2 {
                        // SAFETY: runtime feature check above verified AVX2 support.
                        unsafe { identity_row_avx2::<OUT_BPP, SWAP_RB, OPAQUE_ALPHA>(srow, drow) };
                        continue;
                    }
                    identity_row_scalar::<OUT_BPP, SWAP_RB, OPAQUE_ALPHA>(srow, drow);
                }
            }
            return;
        }

        // Exact inclusive/exclusive output coordinate range where `vx.abs() <= 0.5` and `vy.abs() <= 0.5`.
        let valid_span = |start: f64, step: f64, limit: f64, count: usize| -> (usize, usize) {
            // Valid when 0.0 <= start + i * step <= limit (matching source()'s vx/vy in [-0.5, 0.5]).
            let lo = if start >= 0.0 { 0 } else { ((-start) / step).ceil().max(0.0) as usize };
            let hi = if start > limit {
                0
            } else {
                (((limit - start) / step).floor() as isize).saturating_add(1).clamp(0, count as isize)
                    as usize
            };
            let lo = lo.min(count);
            (lo, hi.max(lo))
        };
        let (x_lo, x_hi) = valid_span(sx_start, sx_step, pw_f, ow);
        let (y_lo, y_hi) = valid_span(sy_start, sy_step, ph_f, oh);

        for y in 0..y_lo {
            fill_black_row(&mut dst[y * dst_stride..(y + 1) * dst_stride]);
        }
        for y in y_hi..oh {
            fill_black_row(&mut dst[y * dst_stride..(y + 1) * dst_stride]);
        }
        if x_lo >= x_hi || y_lo >= y_hi {
            for y in y_lo..y_hi {
                fill_black_row(&mut dst[y * dst_stride..(y + 1) * dst_stride]);
            }
            return;
        }

        // 16.16 fixed-point stepping along X (fits comfortably in i64 for widths up to 8192).
        const SHIFT: u32 = 16;
        const SCALE: f64 = 65536.0;
        let max_fx = ((pw - 1) as i64) << SHIFT;
        let step_fx = (sx_step * SCALE).round().max(0.0) as i64;
        let base_fx = ((sx_start + (x_lo as f64) * sx_step - 0.5) * SCALE).round() as i64;
        let max_x = pw - 1;
        let max_y = ph - 1;

        // Precompute horizontal tap table once for all rows and bound the active source column range.
        let active_out = x_hi - x_lo;
        let last_fx = base_fx.saturating_add(step_fx.saturating_mul((active_out - 1) as i64));
        let src_x_min = (base_fx.clamp(0, max_fx) >> SHIFT) as usize;
        let src_x_max = (((last_fx.clamp(0, max_fx) >> SHIFT) as usize) + 1).min(max_x);
        let active_src = src_x_max - src_x_min + 1;

        let mut taps = Vec::with_capacity(active_out);
        let mut fx = base_fx;
        for _ in 0..active_out {
            let cfx = fx.clamp(0, max_fx);
            fx = fx.saturating_add(step_fx);
            let x0 = (cfx >> SHIFT) as usize;
            let x1 = (x0 + 1).min(max_x);
            let wx = ((((cfx & 0xFFFF) as u32) + 128) >> 8) as u16;
            taps.push(XTap { o0: ((x0 - src_x_min) * 4) as u32, o1: ((x1 - src_x_min) * 4) as u32, wx });
        }
        // Vertically blended active source columns: exact `r0 * (256 - wy) + r1 * wy <= 65280`.
        let mut vrow = vec![0u16; active_src * 4];
        let src_byte_lo = src_x_min * 4;
        let src_byte_hi = (src_x_max + 1) * 4;

        for y in y_lo..y_hi {
            let drow = &mut dst[y * dst_stride..y * dst_stride + ow * OUT_BPP];
            // Fill left and right bars, if any.
            if x_lo > 0 {
                if OUT_BPP == 3 {
                    drow[..x_lo * 3].fill(0);
                } else {
                    for px in drow[..x_lo * 4].as_chunks_mut::<4>().0 {
                        *px = [0, 0, 0, 255];
                    }
                }
            }
            if x_hi < ow {
                if OUT_BPP == 3 {
                    drow[x_hi * 3..].fill(0);
                } else {
                    for px in drow[x_hi * 4..].as_chunks_mut::<4>().0 {
                        *px = [0, 0, 0, 255];
                    }
                }
            }

            let fy = (sy_start + (y as f64) * sy_step - 0.5).clamp(0.0, max_y as f64);
            let y0 = fy as usize;
            let y1 = (y0 + 1).min(max_y);
            let wy = ((fy - y0 as f64) * 256.0).round() as u16;
            let r0 = &picture[y0 * src_stride + src_byte_lo..y0 * src_stride + src_byte_hi];
            let r1 = &picture[y1 * src_stride + src_byte_lo..y1 * src_stride + src_byte_hi];
            let out_span = &mut drow[x_lo * OUT_BPP..x_hi * OUT_BPP];

            #[cfg(target_arch = "x86_64")]
            if use_avx2 {
                // SAFETY: runtime check verified AVX2 support; `r0`, `r1`, `vrow` have identical
                // length `active_src * 4`, every tap `o0`/`o1` is `<= (active_src - 1) * 4`, and
                // `out_span.len() == taps.len() * OUT_BPP`.
                unsafe {
                    blend_vertical_avx2(r0, r1, &mut vrow, wy);
                    resample_horiz_avx2::<OUT_BPP, SWAP_RB, OPAQUE_ALPHA>(&vrow, &taps, out_span);
                }
                continue;
            }
            blend_vertical_scalar(r0, r1, &mut vrow, wy);
            resample_horiz_scalar::<OUT_BPP, SWAP_RB, OPAQUE_ALPHA>(&vrow, &taps, out_span);
        }
    }
}

/// Precomputed horizontal bilinear tap into the vertically blended row buffer (`vrow`).
#[derive(Clone, Copy)]
struct XTap {
    /// Offset in `u16` elements (`pixel_index * 4`) of the left source pixel in `vrow`.
    o0: u32,
    /// Offset in `u16` elements (`pixel_index * 4`) of the right source pixel in `vrow`.
    o1: u32,
    /// Right pixel weight in `0..=256`.
    wx: u16,
}

#[inline]
fn identity_row_scalar<const OUT_BPP: usize, const SWAP_RB: bool, const OPAQUE_ALPHA: bool>(
    srow: &[u8],
    drow: &mut [u8],
) {
    if OUT_BPP == 3 {
        for (sp, dp) in srow.as_chunks::<4>().0.iter().zip(drow.as_chunks_mut::<3>().0) {
            if SWAP_RB {
                dp[0] = sp[2];
                dp[1] = sp[1];
                dp[2] = sp[0];
            } else {
                dp[0] = sp[0];
                dp[1] = sp[1];
                dp[2] = sp[2];
            }
        }
    } else {
        for (sp, dp) in srow.as_chunks::<4>().0.iter().zip(drow.as_chunks_mut::<4>().0) {
            if SWAP_RB {
                dp[0] = sp[2];
                dp[1] = sp[1];
                dp[2] = sp[0];
            } else {
                dp[0] = sp[0];
                dp[1] = sp[1];
                dp[2] = sp[2];
            }
            dp[3] = if OPAQUE_ALPHA { 255 } else { sp[3] };
        }
    }
}

#[inline]
fn blend_vertical_scalar(r0: &[u8], r1: &[u8], vrow: &mut [u16], wy: u16) {
    let inv_wy = 256 - wy;
    for ((dst, &a), &b) in vrow.iter_mut().zip(r0.iter()).zip(r1.iter()) {
        *dst = u16::from(a) * inv_wy + u16::from(b) * wy;
    }
}

#[inline]
fn resample_horiz_scalar<const OUT_BPP: usize, const SWAP_RB: bool, const OPAQUE_ALPHA: bool>(
    vrow: &[u16],
    taps: &[XTap],
    out: &mut [u8],
) {
    let mut dst_off = 0usize;
    for tap in taps {
        let o0 = tap.o0 as usize;
        let o1 = tap.o1 as usize;
        let wx = u32::from(tap.wx);
        let inv_wx = 256 - wx;
        let blend = |c: usize| -> u8 {
            let v = u32::from(vrow[o0 + c]) * inv_wx + u32::from(vrow[o1 + c]) * wx;
            ((v + 32768) >> 16) as u8
        };
        if SWAP_RB {
            out[dst_off] = blend(2);
            out[dst_off + 1] = blend(1);
            out[dst_off + 2] = blend(0);
        } else {
            out[dst_off] = blend(0);
            out[dst_off + 1] = blend(1);
            out[dst_off + 2] = blend(2);
        }
        if OUT_BPP == 4 {
            out[dst_off + 3] = if OPAQUE_ALPHA { 255 } else { blend(3) };
        }
        dst_off += OUT_BPP;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn identity_row_avx2<const OUT_BPP: usize, const SWAP_RB: bool, const OPAQUE_ALPHA: bool>(
    srow: &[u8],
    drow: &mut [u8],
) {
    use std::arch::x86_64::*;

    let pixels = srow.len() / 4;
    debug_assert_eq!(srow.len(), pixels * 4);
    debug_assert_eq!(drow.len(), pixels * OUT_BPP);

    let mut i = 0usize;
    let src_ptr = srow.as_ptr();
    let dst_ptr = drow.as_mut_ptr();

    if OUT_BPP == 4 {
        let shuf128 = _mm_setr_epi8(2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11, 14, 13, 12, 15);
        let shuf = _mm256_broadcastsi128_si256(shuf128);
        let alpha_ff = _mm256_set1_epi32(0xFF00_0000u32 as i32);
        while i + 8 <= pixels {
            // SAFETY: `i + 8 <= pixels`, so `i * 4 + 32 <= srow.len()` and `drow.len()`.
            unsafe {
                let mut v = _mm256_loadu_si256(src_ptr.add(i * 4).cast());
                if SWAP_RB {
                    v = _mm256_shuffle_epi8(v, shuf);
                }
                if OPAQUE_ALPHA {
                    v = _mm256_or_si256(v, alpha_ff);
                }
                _mm256_storeu_si256(dst_ptr.add(i * 4).cast(), v);
            }
            i += 8;
        }
    } else {
        let shuf128 = if SWAP_RB {
            _mm_setr_epi8(2, 1, 0, 6, 5, 4, 10, 9, 8, 14, 13, 12, -1, -1, -1, -1)
        } else {
            _mm_setr_epi8(0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14, -1, -1, -1, -1)
        };
        let shuf = _mm256_broadcastsi128_si256(shuf128);
        while i + 8 <= pixels {
            // SAFETY: `i + 8 <= pixels`, so `i * 4 + 32 <= srow.len()` and `i * 3 + 24 <= drow.len()`.
            // `_mm_storeu_si128` writes bytes `0..16` and `_mm_storel_epi64` writes bytes `16..24`.
            unsafe {
                let v = _mm256_loadu_si256(src_ptr.add(i * 4).cast());
                let packed = _mm256_shuffle_epi8(v, shuf);
                let p0 = _mm256_castsi256_si128(packed);
                let p1 = _mm256_extracti128_si256::<1>(packed);
                let lo16 = _mm_or_si128(p0, _mm_slli_si128::<12>(p1));
                let hi8 = _mm_srli_si128::<4>(p1);
                let out_p = dst_ptr.add(i * 3);
                _mm_storeu_si128(out_p.cast(), lo16);
                _mm_storel_epi64(out_p.add(16).cast(), hi8);
            }
            i += 8;
        }
    }

    if i < pixels {
        identity_row_scalar::<OUT_BPP, SWAP_RB, OPAQUE_ALPHA>(&srow[i * 4..], &mut drow[i * OUT_BPP..]);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn blend_vertical_avx2(r0: &[u8], r1: &[u8], vrow: &mut [u16], wy: u16) {
    use std::arch::x86_64::*;

    let len = vrow.len();
    debug_assert_eq!(r0.len(), len);
    debug_assert_eq!(r1.len(), len);

    let wy_v = _mm256_set1_epi16(wy as i16);
    let iwy_v = _mm256_set1_epi16((256 - wy) as i16);
    let p0 = r0.as_ptr();
    let p1 = r1.as_ptr();
    let dst = vrow.as_mut_ptr();

    let mut i = 0usize;
    while i + 32 <= len {
        // SAFETY: `i + 32 <= len`, so both 16-byte source loads and 32-byte destination stores
        // are strictly within bounds. `a * (256 - wy) + b * wy <= 255 * 256 = 65280 <= u16::MAX`.
        unsafe {
            let a0 = _mm256_cvtepu8_epi16(_mm_loadu_si128(p0.add(i).cast()));
            let b0 = _mm256_cvtepu8_epi16(_mm_loadu_si128(p1.add(i).cast()));
            let s0 = _mm256_add_epi16(_mm256_mullo_epi16(a0, iwy_v), _mm256_mullo_epi16(b0, wy_v));
            _mm256_storeu_si256(dst.add(i).cast(), s0);

            let a1 = _mm256_cvtepu8_epi16(_mm_loadu_si128(p0.add(i + 16).cast()));
            let b1 = _mm256_cvtepu8_epi16(_mm_loadu_si128(p1.add(i + 16).cast()));
            let s1 = _mm256_add_epi16(_mm256_mullo_epi16(a1, iwy_v), _mm256_mullo_epi16(b1, wy_v));
            _mm256_storeu_si256(dst.add(i + 16).cast(), s1);
        }
        i += 32;
    }
    while i + 16 <= len {
        // SAFETY: `i + 16 <= len`, so the 16-byte loads and 32-byte store are in bounds.
        unsafe {
            let a0 = _mm256_cvtepu8_epi16(_mm_loadu_si128(p0.add(i).cast()));
            let b0 = _mm256_cvtepu8_epi16(_mm_loadu_si128(p1.add(i).cast()));
            let s0 = _mm256_add_epi16(_mm256_mullo_epi16(a0, iwy_v), _mm256_mullo_epi16(b0, wy_v));
            _mm256_storeu_si256(dst.add(i).cast(), s0);
        }
        i += 16;
    }
    if i < len {
        blend_vertical_scalar(&r0[i..], &r1[i..], &mut vrow[i..], wy);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn resample_horiz_avx2<const OUT_BPP: usize, const SWAP_RB: bool, const OPAQUE_ALPHA: bool>(
    vrow: &[u16],
    taps: &[XTap],
    out: &mut [u8],
) {
    use std::arch::x86_64::*;

    let n = taps.len();
    debug_assert_eq!(out.len(), n * OUT_BPP);

    let round = _mm256_set1_epi32(32768);
    let alpha_ff = _mm_set1_epi32(0xFF00_0000u32 as i32);
    // Input byte layout after packus_epi32 + packus_epi16 is `[px0, px2, px1, px3]`.
    let shuf4_swap = _mm_setr_epi8(2, 1, 0, 3, 10, 9, 8, 11, 6, 5, 4, 7, 14, 13, 12, 15);
    let shuf3 = if SWAP_RB {
        _mm_setr_epi8(2, 1, 0, 10, 9, 8, 6, 5, 4, 14, 13, 12, -1, -1, -1, -1)
    } else {
        _mm_setr_epi8(0, 1, 2, 8, 9, 10, 4, 5, 6, 12, 13, 14, -1, -1, -1, -1)
    };

    let vp = vrow.as_ptr();
    let dst = out.as_mut_ptr();
    let mut k = 0usize;
    let mut out_off = 0usize;

    while k + 4 <= n {
        let t0 = taps[k];
        let t1 = taps[k + 1];
        let t2 = taps[k + 2];
        let t3 = taps[k + 3];
        debug_assert!(t0.o0 as usize + 4 <= vrow.len() && t0.o1 as usize + 4 <= vrow.len());
        debug_assert!(t1.o0 as usize + 4 <= vrow.len() && t1.o1 as usize + 4 <= vrow.len());
        debug_assert!(t2.o0 as usize + 4 <= vrow.len() && t2.o1 as usize + 4 <= vrow.len());
        debug_assert!(t3.o0 as usize + 4 <= vrow.len() && t3.o1 as usize + 4 <= vrow.len());

        // SAFETY: caller guarantees every tap `o0`/`o1` indexes a 4-`u16` pixel within `vrow`,
        // and `k + 4 <= n` ensures `out_off + 4 * OUT_BPP <= out.len()`.
        // Arithmetic `(a << 8) + (b - a) * wx + 32768` equals `a * (256 - wx) + b * wx + 32768`
        // and stays strictly within `[32768, 16_744_448]` (no `i32` overflow).
        unsafe {
            let a01 = _mm256_cvtepu16_epi32(_mm_unpacklo_epi64(
                _mm_loadl_epi64(vp.add(t0.o0 as usize).cast()),
                _mm_loadl_epi64(vp.add(t1.o0 as usize).cast()),
            ));
            let b01 = _mm256_cvtepu16_epi32(_mm_unpacklo_epi64(
                _mm_loadl_epi64(vp.add(t0.o1 as usize).cast()),
                _mm_loadl_epi64(vp.add(t1.o1 as usize).cast()),
            ));
            let wx01 = _mm256_set_m128i(_mm_set1_epi32(i32::from(t1.wx)), _mm_set1_epi32(i32::from(t0.wx)));
            let sum01 = _mm256_add_epi32(
                _mm256_add_epi32(
                    _mm256_slli_epi32::<8>(a01),
                    _mm256_mullo_epi32(_mm256_sub_epi32(b01, a01), wx01),
                ),
                round,
            );
            let res01 = _mm256_srli_epi32::<16>(sum01);

            let a23 = _mm256_cvtepu16_epi32(_mm_unpacklo_epi64(
                _mm_loadl_epi64(vp.add(t2.o0 as usize).cast()),
                _mm_loadl_epi64(vp.add(t3.o0 as usize).cast()),
            ));
            let b23 = _mm256_cvtepu16_epi32(_mm_unpacklo_epi64(
                _mm_loadl_epi64(vp.add(t2.o1 as usize).cast()),
                _mm_loadl_epi64(vp.add(t3.o1 as usize).cast()),
            ));
            let wx23 = _mm256_set_m128i(_mm_set1_epi32(i32::from(t3.wx)), _mm_set1_epi32(i32::from(t2.wx)));
            let sum23 = _mm256_add_epi32(
                _mm256_add_epi32(
                    _mm256_slli_epi32::<8>(a23),
                    _mm256_mullo_epi32(_mm256_sub_epi32(b23, a23), wx23),
                ),
                round,
            );
            let res23 = _mm256_srli_epi32::<16>(sum23);

            // In-lane pack yields `[px0, px2]` in low 128 and `[px1, px3]` in high 128.
            let p16 = _mm256_packus_epi32(res01, res23);
            let bytes = _mm_packus_epi16(_mm256_castsi256_si128(p16), _mm256_extracti128_si256::<1>(p16));

            if OUT_BPP == 4 {
                let mut px = if SWAP_RB {
                    _mm_shuffle_epi8(bytes, shuf4_swap)
                } else {
                    _mm_shuffle_epi32::<0xD8>(bytes)
                };
                if OPAQUE_ALPHA {
                    px = _mm_or_si128(px, alpha_ff);
                }
                _mm_storeu_si128(dst.add(out_off).cast(), px);
            } else {
                let px = _mm_shuffle_epi8(bytes, shuf3);
                let out_p = dst.add(out_off);
                _mm_storel_epi64(out_p.cast(), px);
                let hi4 = _mm_extract_epi32::<2>(px) as u32;
                std::ptr::write_unaligned(out_p.add(8).cast::<u32>(), hi4);
            }
        }

        k += 4;
        out_off += 4 * OUT_BPP;
    }

    if k < n {
        resample_horiz_scalar::<OUT_BPP, SWAP_RB, OPAQUE_ALPHA>(vrow, &taps[k..], &mut out[out_off..]);
    }
}

/// The colour at `at` (pixels from the top left, pixel middles at .5) of a picture
/// of four bytes a pixel, between its four nearest pixels.
pub fn sample(picture: &[u8], size: (u32, u32), at: (f32, f32)) -> [u8; 4] {
    let (w, h) = (size.0.max(1) as usize, size.1.max(1) as usize);
    if picture.len() < w * h * 4 {
        return [0, 0, 0, 255];
    }
    let fx = (at.0 - 0.5).clamp(0.0, (w - 1) as f32);
    let fy = (at.1 - 0.5).clamp(0.0, (h - 1) as f32);
    let (x0, y0) = (fx as usize, fy as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
    let px = |x: usize, y: usize, c: usize| f32::from(picture[(y * w + x) * 4 + c]);
    let mut pixel = [0u8; 4];
    for (c, value) in pixel.iter_mut().enumerate() {
        let top = px(x0, y0, c) * (1.0 - tx) + px(x1, y0, c) * tx;
        let bottom = px(x0, y1, c) * (1.0 - tx) + px(x1, y1, c) * tx;
        *value = (top * (1.0 - ty) + bottom * ty).round() as u8;
    }
    pixel
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain() -> Framing {
        Framing { zoom: 1.0, shift_x: 0.0, shift_y: 0.0 }
    }

    #[track_caller]
    fn near(a: Option<(f32, f32)>, b: (f32, f32)) {
        let a = a.expect("inside the picture");
        assert!((a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3, "{a:?} != {b:?}");
    }

    #[test]
    fn stretched_the_pixels_meet() {
        let cut = Cut::new((4, 2), (4, 2), Fit::Stretch, plain());
        near(cut.source(0, 0), (0.5, 0.5));
        near(cut.source(3, 1), (3.5, 1.5));
    }

    #[test]
    fn a_wide_picture_covers_a_square_by_its_middle() {
        // 16:9 onto 9x9: the middle nine columns.
        let cut = Cut::new((16, 9), (9, 9), Fit::Cover, plain());
        near(cut.source(0, 0), (4.0, 0.5));
        near(cut.source(8, 8), (12.0, 8.5));
        near(cut.source(4, 4), (8.0, 4.5));
    }

    #[test]
    fn contained_it_leaves_bars() {
        let cut = Cut::new((16, 9), (16, 16), Fit::Contain, plain());
        assert_eq!(cut.source(8, 0), None, "a bar above");
        // Row 8.5 of 16 is 5 rows into the 9 the picture spans in the middle.
        near(cut.source(0, 8), (0.5, 5.0));
    }

    #[test]
    fn the_zoom_enlarges_about_the_middle_and_the_shifts_move_it() {
        let zoomed = Cut::new((100, 100), (100, 100), Fit::Stretch, Framing { zoom: 2.0, ..plain() });
        near(zoomed.source(0, 0), (25.25, 25.25));
        // Moved a quarter of the output right: the left quarter of the picture is in the middle.
        let moved = Cut::new((100, 100), (100, 100), Fit::Stretch, Framing { shift_x: 0.25, ..plain() });
        near(moved.source(50, 50), (25.5, 50.5));
        // Moved up: what was lower comes into the middle.
        let up = Cut::new((100, 100), (100, 100), Fit::Stretch, Framing { shift_y: 0.25, ..plain() });
        near(up.source(50, 50), (50.5, 75.5));
        // Shrunk: the picture is small in the middle, black around.
        let small = Cut::new((100, 100), (100, 100), Fit::Stretch, Framing { zoom: 0.5, ..plain() });
        assert_eq!(small.source(0, 0), None);
    }

    #[test]
    fn the_cut_samples_between_pixels() {
        // Black and white side by side, in the middle half grey.
        let picture = [0, 0, 0, 255, 255, 255, 255, 255];
        assert_eq!(sample(&picture, (2, 1), (1.0, 0.5)), [128, 128, 128, 255]);
        assert_eq!(sample(&picture, (2, 1), (0.5, 0.5)), [0, 0, 0, 255]);
        let out = Cut::new((2, 1), (4, 1), Fit::Stretch, plain()).apply(&picture);
        assert_eq!(out.len(), 16);
        assert_eq!(&out[..4], &[0, 0, 0, 255]);
        assert_eq!(&out[12..], &[255, 255, 255, 255]);
        // Outside the picture: black.
        let shrunk =
            Cut::new((2, 1), (4, 1), Fit::Stretch, Framing { zoom: 0.25, ..plain() }).apply(&picture);
        assert_eq!(&shrunk[..4], &[0, 0, 0, 255]);
    }

    #[test]
    fn viewport_source_covers_and_crops_within_bounds_and_rejects_bars() {
        // Exact aspect match (1080p on 1440p): full source rect.
        let exact = Cut::new((1920, 1080), (2560, 1440), Fit::Cover, plain()).viewport_source().unwrap();
        assert_eq!(exact, (0.0, 0.0, 1920.0, 1080.0));

        // 16:9 video covering 2560x1080 ultrawide: vertical crop 135..945 (height 810).
        let (x, y, w, h) =
            Cut::new((1920, 1080), (2560, 1080), Fit::Cover, plain()).viewport_source().unwrap();
        assert!((x - 0.0).abs() < 1e-3 && (y - 135.0).abs() < 1e-2);
        assert!((w - 1920.0).abs() < 1e-3 && (h - 810.0).abs() < 1e-2);
        assert!(x >= 0.0 && y >= 0.0 && x + w <= 1920.0 && y + h <= 1080.0);

        // 2x zoom: middle quarter.
        let zoomed = Cut::new((1920, 1080), (2560, 1440), Fit::Cover, Framing { zoom: 2.0, ..plain() })
            .viewport_source()
            .unwrap();
        assert_eq!(zoomed, (480.0, 270.0, 960.0, 540.0));

        // Contain with mismatched aspect exposes black bars -> None.
        assert_eq!(Cut::new((1920, 1080), (1920, 1920), Fit::Contain, plain()).viewport_source(), None);
        // Zoom < 1 exposes borders -> None.
        assert_eq!(
            Cut::new((1920, 1080), (2560, 1440), Fit::Cover, Framing { zoom: 0.9, ..plain() })
                .viewport_source(),
            None
        );
        // Shift past edge -> None.
        assert_eq!(
            Cut::new((1920, 1080), (2560, 1440), Fit::Cover, Framing { shift_x: 0.1, ..plain() })
                .viewport_source(),
            None
        );
        // Extreme zoom stays quantized within bounds and positive size.
        let (x, y, w, h) =
            Cut::new((1920, 1080), (2560, 1440), Fit::Cover, Framing { zoom: 20.0, ..plain() })
                .viewport_source()
                .unwrap();
        assert!(w > 0.0 && h > 0.0 && x + w <= 1920.0 && y + h <= 1080.0);

        // NaN shifts are rejected instead of slipping past comparisons.
        assert_eq!(
            Cut::new((1920, 1080), (2560, 1440), Fit::Cover, Framing { shift_x: f32::NAN, ..plain() })
                .viewport_source(),
            None
        );
        assert_eq!(
            Cut::new((1920, 1080), (2560, 1440), Fit::Cover, Framing { shift_y: f32::NAN, ..plain() })
                .viewport_source(),
            None
        );
    }

    #[test]
    fn strided_bgra_conversions_match_tight_and_reuse_buffers() {
        // 2x2 BGR0 frame with 64-byte padded stride (garbage in byte 3).
        let stride = 64usize;
        let mut src = vec![0xAAu8; stride * 2];
        // Row 0: blue (B=255,G=0,R=0,X=0x11), red (B=0,G=0,R=255,X=0x22)
        src[0..8].copy_from_slice(&[255, 0, 0, 0x11, 0, 0, 255, 0x22]);
        // Row 1: green (B=0,G=255,R=0,X=0x33), white (B=255,G=255,R=255,X=0x44)
        src[stride..stride + 8].copy_from_slice(&[0, 255, 0, 0x33, 255, 255, 255, 0x44]);

        let cut = Cut::new((2, 2), (2, 2), Fit::Stretch, plain());
        let mut rgb = Vec::new();
        cut.apply_bgra_to_rgb_strided(&src, stride, &mut rgb);
        assert_eq!(rgb, [0, 0, 255, 255, 0, 0, 0, 255, 0, 255, 255, 255]);

        let mut rgba = Vec::new();
        cut.apply_bgr0_to_rgba_strided(&src, stride, &mut rgba);
        assert_eq!(rgba, [0, 0, 255, 255, 255, 0, 0, 255, 0, 255, 0, 255, 255, 255, 255, 255]);

        // Scaled 2x2 -> 4x2 into strided destination.
        let scaled = Cut::new((2, 2), (4, 2), Fit::Stretch, plain());
        let dst_stride = 64usize;
        let mut dst = vec![0u8; dst_stride * 2];
        scaled.apply_bgra_to_bgra_strided(&src, stride, &mut dst, dst_stride);
        // Row 0 left pixel = blue, right pixel = red.
        assert_eq!(&dst[0..3], &[255, 0, 0]);
        assert_eq!(&dst[12..15], &[0, 0, 255]);
        // Row 1 left pixel = green, right pixel = white.
        assert_eq!(&dst[dst_stride..dst_stride + 3], &[0, 255, 0]);
        assert_eq!(&dst[dst_stride + 12..dst_stride + 15], &[255, 255, 255]);

        // Reusing `rgb` keeps capacity without extra allocation on second call.
        let scaled_rgb = Cut::new((2, 2), (4, 2), Fit::Contain, plain());
        scaled_rgb.apply_bgra_to_rgb_strided(&src, stride, &mut rgb);
        assert_eq!(rgb.len(), 4 * 2 * 3);
        let cap = rgb.capacity();
        scaled_rgb.apply_bgra_to_rgb_strided(&src, stride, &mut rgb);
        assert_eq!(rgb.capacity(), cap);
        // Left & right bars on 4x2 Contain of 2x2 are black.
        assert_eq!(&rgb[0..3], &[0, 0, 0]);
        assert_eq!(&rgb[9..12], &[0, 0, 0]);
    }

    fn pattern_bgra(w: usize, h: usize, stride: usize) -> Vec<u8> {
        let mut buf = vec![0xCDu8; stride * h];
        let mut s = 0x9E37_79B9_7F4A_7C15u64;
        for y in 0..h {
            for x in 0..w {
                let off = y * stride + x * 4;
                for c in 0..4 {
                    s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    buf[off + c] = (s >> 56) as u8;
                }
            }
        }
        // Inject boundary extremes (0 and 255) on first and last pixels.
        if w > 0 && h > 0 {
            buf[0..4].copy_from_slice(&[255, 255, 255, 255]);
            if w > 1 {
                buf[4..8].copy_from_slice(&[0, 255, 0, 128]);
            }
            let last = (h - 1) * stride + (w - 1) * 4;
            buf[last..last + 4].copy_from_slice(&[255, 0, 255, 0]);
        }
        buf
    }

    /// Reference 4-tap bilinear resampler matching the exact fixed-point math of `Cut::resample`.
    fn reference_4tap<const OUT_BPP: usize, const SWAP_RB: bool, const OPAQUE_ALPHA: bool>(
        cut: &Cut,
        picture: &[u8],
        src_stride: usize,
        dst_stride: usize,
    ) -> Vec<u8> {
        let (pw, ph) = (cut.picture.0 as usize, cut.picture.1 as usize);
        let (ow, oh) = (cut.output.0 as usize, cut.output.1 as usize);
        let mut dst = vec![0x5Au8; dst_stride * oh];
        let zoom = f64::from(cut.framing.zoom);
        let (sx_span, sy_span) = (f64::from(cut.span.0), f64::from(cut.span.1));
        let (pw_f, ph_f, ow_f, oh_f) = (pw as f64, ph as f64, ow as f64, oh as f64);
        let sx_step = pw_f / (ow_f * zoom * sx_span);
        let sx_start = ((0.5 / ow_f - 0.5 - f64::from(cut.framing.shift_x)) / zoom / sx_span + 0.5) * pw_f;
        let sy_step = ph_f / (oh_f * zoom * sy_span);
        let sy_start = (0.5 - (0.5 - 0.5 / oh_f - f64::from(cut.framing.shift_y)) / zoom / sy_span) * ph_f;

        let valid_span = |start: f64, step: f64, limit: f64, count: usize| -> (usize, usize) {
            let lo = if start >= 0.0 { 0 } else { ((-start) / step).ceil().max(0.0) as usize };
            let hi = if start > limit {
                0
            } else {
                (((limit - start) / step).floor() as isize).saturating_add(1).clamp(0, count as isize)
                    as usize
            };
            let lo = lo.min(count);
            (lo, hi.max(lo))
        };
        let (x_lo, x_hi) = valid_span(sx_start, sx_step, pw_f, ow);
        let (y_lo, y_hi) = valid_span(sy_start, sy_step, ph_f, oh);

        let max_fx = ((pw - 1) as i64) << 16;
        let step_fx = (sx_step * 65536.0).round().max(0.0) as i64;
        let base_fx = ((sx_start + (x_lo as f64) * sx_step - 0.5) * 65536.0).round() as i64;

        for y in 0..oh {
            let drow = &mut dst[y * dst_stride..y * dst_stride + ow * OUT_BPP];
            if y < y_lo || y >= y_hi || x_lo >= x_hi {
                if OUT_BPP == 3 {
                    drow.fill(0);
                } else {
                    for px in drow.as_chunks_mut::<4>().0 {
                        *px = [0, 0, 0, 255];
                    }
                }
                continue;
            }
            if x_lo > 0 {
                if OUT_BPP == 3 {
                    drow[..x_lo * 3].fill(0);
                } else {
                    for px in drow[..x_lo * 4].as_chunks_mut::<4>().0 {
                        *px = [0, 0, 0, 255];
                    }
                }
            }
            if x_hi < ow {
                if OUT_BPP == 3 {
                    drow[x_hi * 3..].fill(0);
                } else {
                    for px in drow[x_hi * 4..].as_chunks_mut::<4>().0 {
                        *px = [0, 0, 0, 255];
                    }
                }
            }
            let fy = (sy_start + (y as f64) * sy_step - 0.5).clamp(0.0, (ph - 1) as f64);
            let y0 = fy as usize;
            let y1 = (y0 + 1).min(ph - 1);
            let wy = ((fy - y0 as f64) * 256.0).round() as u32;
            let inv_wy = 256 - wy;
            let row0 = &picture[y0 * src_stride..y0 * src_stride + pw * 4];
            let row1 = &picture[y1 * src_stride..y1 * src_stride + pw * 4];

            let mut fx = base_fx;
            for x in x_lo..x_hi {
                let cfx = fx.clamp(0, max_fx);
                fx = fx.saturating_add(step_fx);
                let x0 = (cfx >> 16) as usize;
                let x1 = (x0 + 1).min(pw - 1);
                let wx = (((cfx & 0xFFFF) as u32) + 128) >> 8;
                let inv_wx = 256 - wx;
                let (o0, o1) = (x0 * 4, x1 * 4);
                let blend = |c: usize| -> u8 {
                    let v = u32::from(row0[o0 + c]) * (inv_wx * inv_wy)
                        + u32::from(row0[o1 + c]) * (wx * inv_wy)
                        + u32::from(row1[o0 + c]) * (inv_wx * wy)
                        + u32::from(row1[o1 + c]) * (wx * wy);
                    ((v + 32768) >> 16) as u8
                };
                let dst_off = x * OUT_BPP;
                if SWAP_RB {
                    drow[dst_off] = blend(2);
                    drow[dst_off + 1] = blend(1);
                    drow[dst_off + 2] = blend(0);
                } else {
                    drow[dst_off] = blend(0);
                    drow[dst_off + 1] = blend(1);
                    drow[dst_off + 2] = blend(2);
                }
                if OUT_BPP == 4 {
                    drow[dst_off + 3] = if OPAQUE_ALPHA { 255 } else { blend(3) };
                }
            }
        }
        dst
    }

    #[test]
    fn separable_and_simd_kernels_match_4tap_scalar_bit_for_bit() {
        let cases = [
            // 1:1 identity across unaligned/odd/SIMD-multiple widths.
            ((1, 1), (1, 1), Fit::Stretch, plain()),
            ((7, 3), (7, 3), Fit::Stretch, plain()),
            ((8, 2), (8, 2), Fit::Stretch, plain()),
            ((17, 5), (17, 5), Fit::Cover, plain()),
            ((33, 4), (33, 4), Fit::Contain, plain()),
            // Downscale, upscale, Cover, Contain, zoom & shifts, odd widths.
            ((19, 13), (7, 5), Fit::Stretch, plain()),
            ((7, 5), (19, 13), Fit::Stretch, plain()),
            ((65, 37), (33, 29), Fit::Cover, plain()),
            ((37, 21), (53, 41), Fit::Contain, plain()),
            ((48, 32), (35, 23), Fit::Cover, Framing { zoom: 1.75, shift_x: 0.12, shift_y: -0.08 }),
            ((31, 19), (41, 27), Fit::Cover, Framing { zoom: 0.6, shift_x: -0.15, shift_y: 0.1 }),
            ((64, 16), (17, 9), Fit::Stretch, Framing { zoom: 4.5, shift_x: 0.0, shift_y: 0.0 }),
        ];

        for (pic, out, fit, framing) in cases {
            let cut = Cut::new(pic, out, fit, framing);
            let src_stride = pic.0 as usize * 4 + 28; // non-tight, non-64B-aligned stride
            let src = pattern_bgra(pic.0 as usize, pic.1 as usize, src_stride);

            // 1) BGRA -> BGRA (4, false, false), strided with padding guard bytes.
            let dst_stride4 = out.0 as usize * 4 + 16;
            let expected = reference_4tap::<4, false, false>(&cut, &src, src_stride, dst_stride4);
            let mut got = vec![0x5Au8; dst_stride4 * out.1 as usize];
            cut.apply_bgra_to_bgra_strided(&src, src_stride, &mut got, dst_stride4);
            assert_eq!(got, expected, "bgra->bgra {pic:?}->{out:?} {fit:?} {framing:?}");

            // 2) BGRA -> RGB (3, true, false), tight.
            let expected_rgb = reference_4tap::<3, true, false>(&cut, &src, src_stride, out.0 as usize * 3);
            let mut got_rgb = Vec::new();
            cut.apply_bgra_to_rgb_strided(&src, src_stride, &mut got_rgb);
            assert_eq!(got_rgb, expected_rgb, "bgra->rgb {pic:?}->{out:?} {fit:?} {framing:?}");

            // 3) BGR0 -> RGBA opaque (4, true, true), tight.
            let expected_rgba_op =
                reference_4tap::<4, true, true>(&cut, &src, src_stride, out.0 as usize * 4);
            let mut got_rgba_op = Vec::new();
            cut.apply_bgr0_to_rgba_strided(&src, src_stride, &mut got_rgba_op);
            assert_eq!(got_rgba_op, expected_rgba_op, "bgr0->rgba {pic:?}->{out:?} {fit:?} {framing:?}");

            // 4) BGRA -> RGBA preserving alpha (4, true, false), tight source.
            let tight_src = pattern_bgra(pic.0 as usize, pic.1 as usize, pic.0 as usize * 4);
            let expected_rgba =
                reference_4tap::<4, true, false>(&cut, &tight_src, pic.0 as usize * 4, out.0 as usize * 4);
            let mut got_rgba = Vec::new();
            cut.apply_bgra_to_rgba(&tight_src, &mut got_rgba);
            assert_eq!(got_rgba, expected_rgba, "bgra->rgba {pic:?}->{out:?} {fit:?} {framing:?}");
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn avx2_helpers_match_scalar_bit_for_bit() {
        if !is_x86_feature_detected!("avx2") {
            return;
        }
        // Identity rows across edge widths (including 0, 1, 7, 8, 9, 15, 16, 17, 31, 33).
        for w in [0usize, 1, 2, 3, 4, 7, 8, 9, 15, 16, 17, 31, 32, 33, 65] {
            let src = pattern_bgra(w, 1, w * 4);
            macro_rules! check_id {
                ($bpp:expr, $swap:expr, $opaque:expr) => {{
                    let mut sc = vec![0xCCu8; w * $bpp];
                    let mut avx = vec![0xCCu8; w * $bpp];
                    identity_row_scalar::<$bpp, $swap, $opaque>(&src, &mut sc);
                    // SAFETY: guarded by `is_x86_feature_detected!("avx2")` above.
                    unsafe { identity_row_avx2::<$bpp, $swap, $opaque>(&src, &mut avx) };
                    assert_eq!(avx, sc, "identity w={w} bpp={} swap={} opaque={}", $bpp, $swap, $opaque);
                }};
            }
            check_id!(3, true, false);
            check_id!(3, false, false);
            check_id!(4, true, false);
            check_id!(4, true, true);
            check_id!(4, false, true);
            check_id!(4, false, false);
        }

        // Vertical blend across edge lengths and weights including 0 and 256.
        for px in [1usize, 3, 4, 5, 8, 9, 15, 16, 17, 33] {
            let len = px * 4;
            let r0 = pattern_bgra(px, 1, len);
            let r1 = pattern_bgra(px, 2, len)[len..].to_vec();
            for wy in [0u16, 1, 63, 128, 193, 255, 256] {
                let mut sc = vec![0u16; len];
                let mut avx = vec![0u16; len];
                blend_vertical_scalar(&r0, &r1, &mut sc, wy);
                // SAFETY: guarded by `is_x86_feature_detected!("avx2")` above.
                unsafe { blend_vertical_avx2(&r0, &r1, &mut avx, wy) };
                assert_eq!(avx, sc, "vertical px={px} wy={wy}");
            }
        }

        // Horizontal resample across edge tap counts (1..=35) and all template combinations.
        let src_px = 29usize;
        let r0 = pattern_bgra(src_px, 1, src_px * 4);
        let r1 = pattern_bgra(src_px, 2, src_px * 4)[src_px * 4..].to_vec();
        let mut vrow = vec![0u16; src_px * 4];
        blend_vertical_scalar(&r0, &r1, &mut vrow, 173);

        for n in [1usize, 2, 3, 4, 5, 7, 8, 9, 15, 16, 17, 35] {
            let taps: Vec<XTap> = (0..n)
                .map(|i| {
                    let x0 = (i * 3) % src_px;
                    let x1 = (x0 + 1).min(src_px - 1);
                    let wx = ((i * 37) % 257) as u16;
                    XTap { o0: (x0 * 4) as u32, o1: (x1 * 4) as u32, wx }
                })
                .collect();
            macro_rules! check_h {
                ($bpp:expr, $swap:expr, $opaque:expr) => {{
                    let mut sc = vec![0x77u8; n * $bpp];
                    let mut avx = vec![0x77u8; n * $bpp];
                    resample_horiz_scalar::<$bpp, $swap, $opaque>(&vrow, &taps, &mut sc);
                    // SAFETY: guarded by `is_x86_feature_detected!("avx2")` above; all tap
                    // offsets are `< src_px * 4 == vrow.len()`.
                    unsafe { resample_horiz_avx2::<$bpp, $swap, $opaque>(&vrow, &taps, &mut avx) };
                    assert_eq!(avx, sc, "horiz n={n} bpp={} swap={} opaque={}", $bpp, $swap, $opaque);
                }};
            }
            check_h!(3, true, false);
            check_h!(3, false, false);
            check_h!(4, true, false);
            check_h!(4, true, true);
            check_h!(4, false, true);
            check_h!(4, false, false);
        }
    }

    #[test]
    fn extreme_zoom_and_shifts_never_overflow() {
        let src = pattern_bgra(8, 8, 32);
        let extreme_framings = [
            Framing { zoom: f32::MIN_POSITIVE, shift_x: 0.0, shift_y: 0.0 },
            Framing { zoom: 1e-30, shift_x: 0.25, shift_y: -0.25 },
            Framing { zoom: 1e30, shift_x: 0.0, shift_y: 0.0 },
            Framing { zoom: f32::MAX, shift_x: 0.0, shift_y: 0.0 },
            Framing { zoom: f32::INFINITY, shift_x: 0.0, shift_y: 0.0 },
            Framing { zoom: f32::NAN, shift_x: f32::NAN, shift_y: f32::INFINITY },
            Framing { zoom: 0.0, shift_x: f32::MAX, shift_y: f32::MIN },
            Framing { zoom: -5.0, shift_x: 0.0, shift_y: 0.0 },
            Framing { zoom: 1e-38, shift_x: 0.0, shift_y: 0.0 },
        ];
        for framing in extreme_framings {
            for fit in [Fit::Cover, Fit::Contain, Fit::Stretch] {
                let cut = Cut::new((8, 8), (13, 9), fit, framing);
                let out = cut.apply(&src);
                assert_eq!(out.len(), 13 * 9 * 4);
                let mut rgb = Vec::new();
                cut.apply_bgra_to_rgb_strided(&src, 32, &mut rgb);
                assert_eq!(rgb.len(), 13 * 9 * 3);
                let mut rgba = Vec::new();
                cut.apply_bgr0_to_rgba_strided(&src, 32, &mut rgba);
                assert_eq!(rgba.len(), 13 * 9 * 4);
            }
        }
    }
}
