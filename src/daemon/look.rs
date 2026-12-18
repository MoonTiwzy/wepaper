//! How an output shows its wallpaper, whatever the wallpaper is.
//!
//! The speed it plays at, how loud it is next to the others, which part of it the
//! output shows (enlarged, moved), and what is done to the finished picture: mirrored,
//! its colours shifted. The part shown is the wallpaper's own framing: the wallpaper
//! is drawn that way, so what the fill cropped comes into view and nothing is blurred.
//! The mirror and the colours are one pass over the frame, and an output without them
//! has no such pass and no buffer for it.

use wepaper_engine::Fill;
use wepaper_engine::post::PostPass;
use wepaper_json::{Value, obj};

/// One output's look. `Default` is the plain one: the wallpaper as it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// How fast the wallpaper plays: 1 as it was made, 0 stands still.
    pub rate: f32,
    /// The wallpaper's share of the volume, 0 to 1.
    pub volume: f32,
    /// Mirrored left to right.
    pub flip: bool,
    /// Enlarged about the output's middle: 1 as the fill has it, 2 twice as large,
    /// 0.5 half as large (more of the wallpaper, and its background around it).
    pub zoom: f32,
    /// Moved, in widths and heights of the output: 0.5 is half a screen right or up.
    pub shift: [f32; 2],
    /// Colours: 1 is as it is for the first three, the hue turns in degrees.
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub hue: f32,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            rate: 1.0,
            volume: 1.0,
            flip: false,
            zoom: 1.0,
            shift: [0.0, 0.0],
            brightness: 1.0,
            contrast: 1.0,
            saturation: 1.0,
            hue: 0.0,
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[inline]
unsafe fn mirror_row_4_avx2(row: &mut [u8]) {
    use std::arch::x86_64::*;

    let rev = _mm256_setr_epi32(7, 6, 5, 4, 3, 2, 1, 0);
    let ptr = row.as_mut_ptr();
    let mut left = 0usize;
    let mut right = row.len();
    while left + 32 <= right.saturating_sub(32) {
        let r_at = right - 32;
        // SAFETY: `left + 32 <= r_at` and `right <= row.len()`, so the two 32-byte blocks
        // are disjoint and strictly inside `row`.
        unsafe {
            let a = _mm256_loadu_si256(ptr.add(left).cast::<__m256i>());
            let b = _mm256_loadu_si256(ptr.add(r_at).cast::<__m256i>());
            _mm256_storeu_si256(ptr.add(left).cast::<__m256i>(), _mm256_permutevar8x32_epi32(b, rev));
            _mm256_storeu_si256(ptr.add(r_at).cast::<__m256i>(), _mm256_permutevar8x32_epi32(a, rev));
        }
        left += 32;
        right = r_at;
    }
    if left < right {
        row[left..right].as_chunks_mut::<4>().0.reverse();
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn mirror_rows_avx2(rgba: &mut [u8], row_bytes: usize) {
    for row in rgba.chunks_exact_mut(row_bytes) {
        // SAFETY: caller guaranteed AVX2 support.
        unsafe { mirror_row_4_avx2(row) };
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn mirror_rows_strided_4_avx2(buf: &mut [u8], stride: usize, row_bytes: usize, height: usize) {
    for y in 0..height {
        let at = y * stride;
        let Some(row) = buf.get_mut(at..at + row_bytes) else { break };
        // SAFETY: caller guaranteed AVX2 support.
        unsafe { mirror_row_4_avx2(row) };
    }
}

/// Mirrors an RGBA/BGRA picture `width` pixels wide left to right, in place: what
/// the look's pass does to a mirrored output's frame, for a snapshot, which has no pass.
pub fn mirror_rows(rgba: &mut [u8], width: usize) {
    if width <= 1 {
        return;
    }
    let row_bytes = width * 4;
    #[cfg(target_arch = "x86_64")]
    if width >= 16 && std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 availability was just verified at runtime.
        unsafe { mirror_rows_avx2(rgba, row_bytes) };
        return;
    }
    for row in rgba.chunks_exact_mut(row_bytes) {
        row.as_chunks_mut::<4>().0.reverse();
    }
}

fn mirror_rows_strided_4(buf: &mut [u8], stride: usize, width: usize, height: usize) {
    let row_bytes = width.saturating_mul(4);
    if width <= 1 || stride < row_bytes {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if width >= 16 && std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 availability was just verified at runtime.
        unsafe { mirror_rows_strided_4_avx2(buf, stride, row_bytes, height) };
        return;
    }
    for y in 0..height {
        let at = y * stride;
        let Some(row) = buf.get_mut(at..at + row_bytes) else { break };
        row.as_chunks_mut::<4>().0.reverse();
    }
}

fn mirror_rows_rgb(rgb: &mut [u8], width: usize) {
    if width <= 1 {
        return;
    }
    for row in rgb.chunks_exact_mut(width * 3) {
        row.as_chunks_mut::<3>().0.reverse();
    }
}

fn brightness_contrast_lut(brightness: f32, contrast: f32) -> [u8; 256] {
    let mut lut = [0u8; 256];
    for (i, slot) in lut.iter_mut().enumerate() {
        let v = (((i as f32 / 255.0 - 0.5) * contrast + 0.5) * brightness).clamp(0.0, 1.0);
        *slot = (v * 255.0).round() as u8;
    }
    lut
}

/// Fused Q12 fixed-point affine colour matrix `M * [r, g, b] + bias` matching [`SHADER`].
fn color_matrix(look: &Look) -> ([[i32; 3]; 3], i32) {
    const K: f32 = 0.57735;
    const K2: f32 = K * K;
    const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];
    const Q: f32 = 4096.0;

    let (s, c) = look.hue.to_radians().sin_cos();
    let d = (1.0 - c) * K2;
    let ks = K * s;
    let h = [[c + d, d - ks, d + ks], [d + ks, c + d, d - ks], [d - ks, d + ks, c + d]];
    let sat = look.saturation;
    let inv = 1.0 - sat;
    let s_mat: [[f32; 3]; 3] =
        std::array::from_fn(|i| std::array::from_fn(|j| inv * LUMA[j] + if i == j { sat } else { 0.0 }));
    let scale = look.contrast * look.brightness;
    let m: [[i32; 3]; 3] = std::array::from_fn(|i| {
        std::array::from_fn(|j| {
            let sum = s_mat[i][0] * h[0][j] + s_mat[i][1] * h[1][j] + s_mat[i][2] * h[2][j];
            (sum * scale * Q).round() as i32
        })
    });
    let bias = (0.5 * (1.0 - look.contrast) * look.brightness * 255.0 * Q).round() as i32 + 2048;
    (m, bias)
}

fn apply_matrix_bgra_scalar(
    buf: &mut [u8],
    stride: usize,
    row_bytes: usize,
    h: usize,
    m: &[[i32; 3]; 3],
    bias: i32,
) {
    for y in 0..h {
        let at = y * stride;
        let Some(row) = buf.get_mut(at..at + row_bytes) else { break };
        apply_matrix_bgra_row_scalar(row, m, bias);
    }
}

#[inline]
fn apply_matrix_bgra_row_scalar(row: &mut [u8], m: &[[i32; 3]; 3], bias: i32) {
    for px in row.as_chunks_mut::<4>().0 {
        let (b, g, r) = (i32::from(px[0]), i32::from(px[1]), i32::from(px[2]));
        let r_out = ((m[0][0] * r + m[0][1] * g + m[0][2] * b + bias) >> 12).clamp(0, 255) as u8;
        let g_out = ((m[1][0] * r + m[1][1] * g + m[1][2] * b + bias) >> 12).clamp(0, 255) as u8;
        let b_out = ((m[2][0] * r + m[2][1] * g + m[2][2] * b + bias) >> 12).clamp(0, 255) as u8;
        px[0] = b_out;
        px[1] = g_out;
        px[2] = r_out;
    }
}

/// Applies the Q12 3x3 colour matrix to strided `BGRA` rows, 8 pixels per AVX2 iteration,
/// bit-exact with [`apply_matrix_bgra_row_scalar`], preserving byte 3 (`A`/`X`).
///
/// # Safety
/// Caller must ensure AVX2 is supported on the running CPU.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn apply_matrix_bgra_avx2(
    buf: &mut [u8],
    stride: usize,
    row_bytes: usize,
    h: usize,
    m: &[[i32; 3]; 3],
    bias: i32,
) {
    use std::arch::x86_64::*;

    let m00 = _mm256_set1_epi32(m[0][0]);
    let m01 = _mm256_set1_epi32(m[0][1]);
    let m02 = _mm256_set1_epi32(m[0][2]);
    let m10 = _mm256_set1_epi32(m[1][0]);
    let m11 = _mm256_set1_epi32(m[1][1]);
    let m12 = _mm256_set1_epi32(m[1][2]);
    let m20 = _mm256_set1_epi32(m[2][0]);
    let m21 = _mm256_set1_epi32(m[2][1]);
    let m22 = _mm256_set1_epi32(m[2][2]);
    let v_bias = _mm256_set1_epi32(bias);
    let mask_ff = _mm256_set1_epi32(0xFF);
    let mask_a = _mm256_set1_epi32(0xFF00_0000u32 as i32);
    let zero = _mm256_setzero_si256();
    let chunks = row_bytes / 32;
    let done = chunks * 32;

    for y in 0..h {
        let at = y * stride;
        let Some(row) = buf.get_mut(at..at + row_bytes) else { break };
        let mut ptr = row.as_mut_ptr();
        for _ in 0..chunks {
            // SAFETY: `chunks * 32 <= row_bytes == row.len()`; unaligned 32-byte access stays in bounds.
            unsafe {
                let v = _mm256_loadu_si256(ptr.cast::<__m256i>());
                let b = _mm256_and_si256(v, mask_ff);
                let g = _mm256_and_si256(_mm256_srli_epi32::<8>(v), mask_ff);
                let r = _mm256_and_si256(_mm256_srli_epi32::<16>(v), mask_ff);
                let a = _mm256_and_si256(v, mask_a);

                let r_acc = _mm256_add_epi32(
                    _mm256_add_epi32(_mm256_mullo_epi32(m00, r), _mm256_mullo_epi32(m01, g)),
                    _mm256_add_epi32(_mm256_mullo_epi32(m02, b), v_bias),
                );
                let g_acc = _mm256_add_epi32(
                    _mm256_add_epi32(_mm256_mullo_epi32(m10, r), _mm256_mullo_epi32(m11, g)),
                    _mm256_add_epi32(_mm256_mullo_epi32(m12, b), v_bias),
                );
                let b_acc = _mm256_add_epi32(
                    _mm256_add_epi32(_mm256_mullo_epi32(m20, r), _mm256_mullo_epi32(m21, g)),
                    _mm256_add_epi32(_mm256_mullo_epi32(m22, b), v_bias),
                );

                let r_out = _mm256_min_epi32(_mm256_max_epi32(_mm256_srai_epi32::<12>(r_acc), zero), mask_ff);
                let g_out = _mm256_min_epi32(_mm256_max_epi32(_mm256_srai_epi32::<12>(g_acc), zero), mask_ff);
                let b_out = _mm256_min_epi32(_mm256_max_epi32(_mm256_srai_epi32::<12>(b_acc), zero), mask_ff);

                let out = _mm256_or_si256(
                    _mm256_or_si256(b_out, _mm256_slli_epi32::<8>(g_out)),
                    _mm256_or_si256(_mm256_slli_epi32::<16>(r_out), a),
                );
                _mm256_storeu_si256(ptr.cast::<__m256i>(), out);
                ptr = ptr.add(32);
            }
        }
        if done < row_bytes {
            apply_matrix_bgra_row_scalar(&mut row[done..], m, bias);
        }
    }
}

#[inline]
fn apply_matrix_rgb_scalar(buf: &mut [u8], m: &[[i32; 3]; 3], bias: i32) {
    for px in buf.as_chunks_mut::<3>().0 {
        let (r, g, b) = (i32::from(px[0]), i32::from(px[1]), i32::from(px[2]));
        let r_out = ((m[0][0] * r + m[0][1] * g + m[0][2] * b + bias) >> 12).clamp(0, 255) as u8;
        let g_out = ((m[1][0] * r + m[1][1] * g + m[1][2] * b + bias) >> 12).clamp(0, 255) as u8;
        let b_out = ((m[2][0] * r + m[2][1] * g + m[2][2] * b + bias) >> 12).clamp(0, 255) as u8;
        px[0] = r_out;
        px[1] = g_out;
        px[2] = b_out;
    }
}

/// Applies the Q12 3x3 colour matrix strictly in place to tightly packed `RGB` pixels,
/// 8 pixels (24 bytes) per AVX2 iteration with zero over-read or over-write,
/// bit-exact with [`apply_matrix_rgb_scalar`].
///
/// # Safety
/// Caller must ensure AVX2 is supported on the running CPU.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn apply_matrix_rgb_avx2(buf: &mut [u8], m: &[[i32; 3]; 3], bias: i32) {
    use std::arch::x86_64::*;

    let chunks = buf.len() / 24;
    if chunks > 0 {
        let m00 = _mm256_set1_epi32(m[0][0]);
        let m01 = _mm256_set1_epi32(m[0][1]);
        let m02 = _mm256_set1_epi32(m[0][2]);
        let m10 = _mm256_set1_epi32(m[1][0]);
        let m11 = _mm256_set1_epi32(m[1][1]);
        let m12 = _mm256_set1_epi32(m[1][2]);
        let m20 = _mm256_set1_epi32(m[2][0]);
        let m21 = _mm256_set1_epi32(m[2][1]);
        let m22 = _mm256_set1_epi32(m[2][2]);
        let v_bias = _mm256_set1_epi32(bias);
        let mask_ff = _mm256_set1_epi32(0xFF);
        let zero = _mm256_setzero_si256();
        // Lane 0 holds bytes [0..16] (px 0..3 at 0..12); lane 1 holds bytes [8..24] (px 4..7 at 4..16).
        #[rustfmt::skip]
        let unpack_shuf = _mm256_setr_epi8(
            0, 1, 2, -1, 3, 4, 5, -1, 6, 7, 8, -1, 9, 10, 11, -1,
            4, 5, 6, -1, 7, 8, 9, -1, 10, 11, 12, -1, 13, 14, 15, -1,
        );
        #[rustfmt::skip]
        let pack_shuf = _mm256_setr_epi8(
            0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14, -1, -1, -1, -1,
            0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14, -1, -1, -1, -1,
        );
        let mut ptr = buf.as_mut_ptr();
        for _ in 0..chunks {
            // SAFETY: `chunks * 24 <= buf.len()`. Loads read `[0..16]` and `[8..24]`,
            // stores write `[0..16]` and `[16..24]`: strictly within the 24-byte chunk.
            unsafe {
                let lo128 = _mm_loadu_si128(ptr.cast::<__m128i>());
                let hi128 = _mm_loadu_si128(ptr.add(8).cast::<__m128i>());
                let v = _mm256_shuffle_epi8(_mm256_set_m128i(hi128, lo128), unpack_shuf);
                let r = _mm256_and_si256(v, mask_ff);
                let g = _mm256_and_si256(_mm256_srli_epi32::<8>(v), mask_ff);
                let b = _mm256_srli_epi32::<16>(v);

                let r_acc = _mm256_add_epi32(
                    _mm256_add_epi32(_mm256_mullo_epi32(m00, r), _mm256_mullo_epi32(m01, g)),
                    _mm256_add_epi32(_mm256_mullo_epi32(m02, b), v_bias),
                );
                let g_acc = _mm256_add_epi32(
                    _mm256_add_epi32(_mm256_mullo_epi32(m10, r), _mm256_mullo_epi32(m11, g)),
                    _mm256_add_epi32(_mm256_mullo_epi32(m12, b), v_bias),
                );
                let b_acc = _mm256_add_epi32(
                    _mm256_add_epi32(_mm256_mullo_epi32(m20, r), _mm256_mullo_epi32(m21, g)),
                    _mm256_add_epi32(_mm256_mullo_epi32(m22, b), v_bias),
                );

                let r_out = _mm256_min_epi32(_mm256_max_epi32(_mm256_srai_epi32::<12>(r_acc), zero), mask_ff);
                let g_out = _mm256_min_epi32(_mm256_max_epi32(_mm256_srai_epi32::<12>(g_acc), zero), mask_ff);
                let b_out = _mm256_min_epi32(_mm256_max_epi32(_mm256_srai_epi32::<12>(b_acc), zero), mask_ff);

                let packed = _mm256_or_si256(
                    _mm256_or_si256(r_out, _mm256_slli_epi32::<8>(g_out)),
                    _mm256_slli_epi32::<16>(b_out),
                );
                let compact = _mm256_shuffle_epi8(packed, pack_shuf);
                let p0 = _mm256_castsi256_si128(compact);
                let p1 = _mm256_extracti128_si256::<1>(compact);
                let out_lo = _mm_or_si128(p0, _mm_slli_si128::<12>(p1));
                let out_hi = _mm_srli_si128::<4>(p1);
                _mm_storeu_si128(ptr.cast::<__m128i>(), out_lo);
                _mm_storel_epi64(ptr.add(16).cast::<__m128i>(), out_hi);
                ptr = ptr.add(24);
            }
        }
    }
    let done = chunks * 24;
    if done < buf.len() {
        apply_matrix_rgb_scalar(&mut buf[done..], m, bias);
    }
}

/// Applies `look` (mirror and colour adjustments) in place to a row-strided
/// `XRGB8888`/`BGRA` buffer (bytes `[B, G, R, A]`), leaving the fourth byte untouched.
pub fn apply_cpu_bgra(buf: &mut [u8], stride: usize, width: u32, height: u32, look: &Look) {
    if look.plain_picture() || width == 0 || height == 0 {
        return;
    }
    let (w, h) = (width as usize, height as usize);
    let row_bytes = w.saturating_mul(4);
    if stride < row_bytes {
        return;
    }
    if look.flip {
        mirror_rows_strided_4(buf, stride, w, h);
    }
    let plain_color =
        look.brightness == 1.0 && look.contrast == 1.0 && look.saturation == 1.0 && look.hue == 0.0;
    if plain_color {
        return;
    }
    if look.hue == 0.0 && look.saturation == 1.0 {
        let lut = brightness_contrast_lut(look.brightness, look.contrast);
        for y in 0..h {
            let at = y * stride;
            let Some(row) = buf.get_mut(at..at + row_bytes) else { break };
            for px in row.as_chunks_mut::<4>().0 {
                px[0] = lut[usize::from(px[0])];
                px[1] = lut[usize::from(px[1])];
                px[2] = lut[usize::from(px[2])];
            }
        }
        return;
    }
    let (m, bias) = color_matrix(look);
    #[cfg(target_arch = "x86_64")]
    if w >= 8 && std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 availability was just verified at runtime.
        unsafe { apply_matrix_bgra_avx2(buf, stride, row_bytes, h, &m, bias) };
        return;
    }
    apply_matrix_bgra_scalar(buf, stride, row_bytes, h, &m, bias);
}

/// Applies `look` (mirror and colour adjustments) in place to a tightly packed
/// RGB buffer (`width` pixels per row, bytes `[R, G, B]`).
pub fn apply_cpu_rgb(buf: &mut [u8], width: u32, look: &Look) {
    if look.plain_picture() || width == 0 {
        return;
    }
    if look.flip {
        mirror_rows_rgb(buf, width as usize);
    }
    let plain_color =
        look.brightness == 1.0 && look.contrast == 1.0 && look.saturation == 1.0 && look.hue == 0.0;
    if plain_color {
        return;
    }
    if look.hue == 0.0 && look.saturation == 1.0 {
        let lut = brightness_contrast_lut(look.brightness, look.contrast);
        for px in buf.as_chunks_mut::<3>().0 {
            px[0] = lut[usize::from(px[0])];
            px[1] = lut[usize::from(px[1])];
            px[2] = lut[usize::from(px[2])];
        }
        return;
    }
    let (m, bias) = color_matrix(look);
    #[cfg(target_arch = "x86_64")]
    if buf.len() >= 24 && std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 availability was just verified at runtime.
        unsafe { apply_matrix_rgb_avx2(buf, &m, bias) };
        return;
    }
    apply_matrix_rgb_scalar(buf, &m, bias);
}

/// The names of a look's values, as the control tree has them.
pub const KEYS: [&str; 10] =
    ["rate", "volume", "flip", "zoom", "shift_x", "shift_y", "brightness", "contrast", "saturation", "hue"];

impl Look {
    /// Whether the picture is left as the wallpaper drew it: no pass is needed.
    /// (The zoom and the shifts are the wallpaper's framing, not the pass's.)
    pub fn plain_picture(&self) -> bool {
        let plain = Self::default();
        Self { rate: plain.rate, volume: plain.volume, zoom: plain.zoom, shift: plain.shift, ..*self }
            == plain
    }

    /// The part of the wallpaper the output shows. The mirror is done to the finished
    /// frame, so under it the wallpaper is moved the other way to end up where asked.
    pub fn frame(&self) -> wepaper_engine::Frame {
        let side = if self.flip { -1.0 } else { 1.0 };
        wepaper_engine::Frame { zoom: self.zoom, shift: [self.shift[0] * side, self.shift[1]] }
    }

    /// This look with the part shown taken from a snapshot's framing.
    pub fn framed(&self, framing: wepaper_ipc::Framing) -> Self {
        Self { zoom: framing.zoom, shift: [framing.shift_x, framing.shift_y], ..*self }
    }

    /// What a renderer plugin drawing for a device is told of the part it shows:
    /// it cuts the device's frames from the page itself.
    pub fn plugin_frame(&self, fill: Fill) -> Value {
        obj! {
            "cmd" => "frame",
            "fill" => fill.name(),
            "zoom" => self.zoom,
            "shift_x" => self.shift[0],
            "shift_y" => self.shift[1],
        }
    }

    /// The part shown, as a snapshot's framing.
    pub fn framing(&self) -> wepaper_ipc::Framing {
        wepaper_ipc::Framing { zoom: self.zoom, shift_x: self.shift[0], shift_y: self.shift[1] }
    }

    /// The value called `key`, `None` for a name that is not one of [`KEYS`].
    pub fn get(&self, key: &str) -> Option<Value> {
        Some(match key {
            "rate" => Value::from(self.rate),
            "volume" => Value::from(self.volume),
            "flip" => Value::from(self.flip),
            "zoom" => Value::from(self.zoom),
            "shift_x" => Value::from(self.shift[0]),
            "shift_y" => Value::from(self.shift[1]),
            "brightness" => Value::from(self.brightness),
            "contrast" => Value::from(self.contrast),
            "saturation" => Value::from(self.saturation),
            "hue" => Value::from(self.hue),
            _ => return None,
        })
    }

    /// Sets the value called `key`; `null` puts it back to plain.
    pub fn set(&mut self, key: &str, value: &Value) -> Result<(), String> {
        let plain = Self::default();
        let number = |least: f32, most: f32, plain: f32| -> Result<f32, String> {
            match value {
                Value::Null => Ok(plain),
                other => other
                    .as_f64()
                    .map(|number| number as f32)
                    .filter(|number| number.is_finite())
                    .map(|number| number.clamp(least, most))
                    .ok_or(format!("{key} takes a number from {least} to {most}")),
            }
        };
        match key {
            "rate" => self.rate = number(0.0, 8.0, plain.rate)?,
            "volume" => self.volume = number(0.0, 1.0, plain.volume)?,
            "flip" => {
                self.flip = match value {
                    Value::Null => false,
                    other => other.as_bool().ok_or("flip takes true or false")?,
                }
            }
            "zoom" => self.zoom = number(0.05, 20.0, plain.zoom)?,
            "shift_x" => self.shift[0] = number(-20.0, 20.0, 0.0)?,
            "shift_y" => self.shift[1] = number(-20.0, 20.0, 0.0)?,
            "brightness" => self.brightness = number(0.0, 4.0, plain.brightness)?,
            "contrast" => self.contrast = number(0.0, 4.0, plain.contrast)?,
            "saturation" => self.saturation = number(0.0, 4.0, plain.saturation)?,
            "hue" => self.hue = number(-360.0, 360.0, plain.hue)?,
            _ => return Err(format!("a look has no \"{key}\" (it has {})", KEYS.join(", "))),
        }
        Ok(())
    }

    /// The look as the tree and the state file hold it.
    pub fn to_value(self) -> Value {
        let mut out = obj! {};
        if let Value::Object(map) = &mut out {
            for key in KEYS {
                map.insert(key.to_owned(), self.get(key).unwrap_or(Value::Null));
            }
        }
        out
    }

    /// The look a state file holds; what it does not hold, or holds wrongly, is plain.
    pub fn from_value(value: &Value) -> Self {
        let mut look = Self::default();
        for key in KEYS {
            let _ = look.set(key, value.get(key));
        }
        look
    }

    /// Hands the picture's part of the look to the pass that applies it.
    pub fn apply(&self, pass: &mut PostPass) {
        let (hue_sin, hue_cos) = self.hue.to_radians().sin_cos();
        for (name, value) in [
            ("u_Flip", f32::from(u8::from(self.flip))),
            ("u_Brightness", self.brightness),
            ("u_Contrast", self.contrast),
            ("u_Saturation", self.saturation),
            ("u_HueCos", hue_cos),
            ("u_HueSin", hue_sin),
        ] {
            pass.set(name, value);
        }
    }
}

/// The pass: the frame mirrored, then its colours.
pub const SHADER: &str = "#version 330 core
uniform sampler2D u_Frame;
uniform float u_Flip;
uniform float u_Brightness;
uniform float u_Contrast;
uniform float u_Saturation;
uniform float u_HueCos;
uniform float u_HueSin;
in vec2 v_TexCoord;
out vec4 color;
void main() {
    vec2 at = v_TexCoord;
    if (u_Flip > 0.5) at.x = 1.0 - at.x;
    vec3 rgb = texture(u_Frame, at).rgb;
    // The hue turns about the grey axis.
    vec3 axis = vec3(0.57735);
    rgb = rgb * u_HueCos + cross(axis, rgb) * u_HueSin + axis * dot(axis, rgb) * (1.0 - u_HueCos);
    float grey = dot(rgb, vec3(0.2126, 0.7152, 0.0722));
    rgb = mix(vec3(grey), rgb, u_Saturation);
    rgb = (rgb - 0.5) * u_Contrast + 0.5;
    color = vec4(clamp(rgb * u_Brightness, 0.0, 1.0), 1.0);
}
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_look_nobody_touched_needs_no_pass() {
        assert!(Look::default().plain_picture());
        // Speed and loudness are not the picture's.
        let look = Look { rate: 0.5, volume: 0.2, ..Look::default() };
        assert!(look.plain_picture());
        assert!(!Look { flip: true, ..Look::default() }.plain_picture());
        assert!(!Look { hue: 30.0, ..Look::default() }.plain_picture());
        // The zoom and the shifts frame the wallpaper itself: no pass for them either.
        assert!(Look { zoom: 2.0, shift: [0.3, -0.1], ..Look::default() }.plain_picture());
    }

    #[test]
    fn a_plugin_drawing_for_a_device_is_told_the_fill_and_the_part_shown() {
        let look = Look { zoom: 2.5, shift: [0.2, -0.1], hue: 40.0, ..Look::default() };
        assert_eq!(
            look.plugin_frame(Fill::Contain).to_json(),
            obj! { "cmd" => "frame", "fill" => "contain", "zoom" => 2.5f32, "shift_x" => 0.2f32, "shift_y" => -0.1f32 }
                .to_json()
        );
    }

    #[test]
    fn a_mirrored_snapshot_is_mirrored_row_by_row() {
        // Two rows of three pixels: 1 2 3 / 4 5 6.
        let mut rgba: Vec<u8> = (1..=6).flat_map(|p| [p, p, p, 255]).collect();
        mirror_rows(&mut rgba, 3);
        let firsts: Vec<u8> = rgba.chunks(4).map(|p| p[0]).collect();
        assert_eq!(firsts, [3, 2, 1, 6, 5, 4]);
    }

    #[test]
    fn a_snapshot_framing_replaces_only_the_part_shown() {
        let look = Look { flip: true, zoom: 1.5, shift: [0.25, -0.5], hue: 90.0, ..Look::default() };
        let framed = look.framed(wepaper_ipc::Framing { zoom: 0.5, shift_x: 0.25, shift_y: 0.1 });
        assert_eq!(framed, Look { zoom: 0.5, shift: [0.25, 0.1], ..look });
        // Mirrored, the wallpaper is moved the other way, as for the output itself.
        assert_eq!(framed.frame(), wepaper_engine::Frame { zoom: 0.5, shift: [-0.25, 0.1] });
        assert_eq!(framed.framing(), wepaper_ipc::Framing { zoom: 0.5, shift_x: 0.25, shift_y: 0.1 });
    }

    #[test]
    fn the_frame_is_the_zoom_and_the_shifts_and_follows_the_mirror() {
        let look = Look { zoom: 1.5, shift: [0.25, -0.5], ..Look::default() };
        assert_eq!(look.frame(), wepaper_engine::Frame { zoom: 1.5, shift: [0.25, -0.5] });
        assert_eq!(Look { flip: true, ..look }.frame().shift, [-0.25, -0.5]);
        assert_eq!(Look::default().frame(), wepaper_engine::Frame::default());
        let mut wide = Look::default();
        assert!(wide.set("zoom", &Value::from(0.01)).is_ok() && wide.zoom == 0.05);
        assert!(wide.set("shift_x", &Value::from(50.0)).is_ok() && wide.shift[0] == 20.0);
    }

    #[test]
    fn values_are_set_by_name_kept_in_range_and_put_back_by_null() {
        let mut look = Look::default();
        assert!(look.set("rate", &Value::from(2.0)).is_ok() && look.rate == 2.0);
        assert!(look.set("volume", &Value::from(7.0)).is_ok() && look.volume == 1.0);
        assert!(look.set("flip", &Value::from(true)).is_ok() && look.flip);
        assert!(look.set("shift_x", &Value::from(-0.25)).is_ok() && look.shift == [-0.25, 0.0]);
        assert!(look.set("flip", &Value::from(3.0)).is_err());
        assert!(look.set("zoom", &Value::from("big")).is_err());
        assert!(look.set("tint", &Value::from(1.0)).unwrap_err().contains("saturation"));
        for key in KEYS {
            look.set(key, &Value::Null).unwrap();
        }
        assert_eq!(look, Look::default());
    }

    #[test]
    fn a_look_comes_back_from_what_was_written_of_it() {
        let look =
            Look { rate: 1.5, flip: true, zoom: 2.0, shift: [0.1, -0.2], hue: 90.0, ..Look::default() };
        assert_eq!(Look::from_value(&look.to_value()), look);
        // A state file from before there were looks.
        assert_eq!(Look::from_value(&Value::Null), Look::default());
    }

    fn shader_ref_pixel(rgb: [u8; 3], look: &Look) -> [u8; 3] {
        let (mut r, mut g, mut b) = (rgb[0] as f32 / 255.0, rgb[1] as f32 / 255.0, rgb[2] as f32 / 255.0);
        let k = 0.57735f32;
        let (s, c) = look.hue.to_radians().sin_cos();
        let dot = k * (r + g + b);
        let (cx, cy, cz) = (k * (b - g), k * (r - b), k * (g - r));
        let (nr, ng, nb) = (
            r * c + cx * s + k * dot * (1.0 - c),
            g * c + cy * s + k * dot * (1.0 - c),
            b * c + cz * s + k * dot * (1.0 - c),
        );
        let grey = nr * 0.2126 + ng * 0.7152 + nb * 0.0722;
        r = grey + (nr - grey) * look.saturation;
        g = grey + (ng - grey) * look.saturation;
        b = grey + (nb - grey) * look.saturation;
        let finish = |v: f32| (((v - 0.5) * look.contrast + 0.5) * look.brightness).clamp(0.0, 1.0);
        [
            (finish(r) * 255.0).round() as u8,
            (finish(g) * 255.0).round() as u8,
            (finish(b) * 255.0).round() as u8,
        ]
    }

    #[test]
    fn cpu_look_matches_shader_for_rgb_and_strided_bgra() {
        let samples = [[255, 0, 0], [40, 180, 90], [10, 20, 240], [200, 200, 200]];
        for look in [
            Look { brightness: 1.4, contrast: 0.8, ..Look::default() },
            Look { flip: true, ..Look::default() },
            Look {
                flip: true,
                hue: 75.0,
                saturation: 1.5,
                contrast: 1.2,
                brightness: 0.9,
                ..Look::default()
            },
            Look { hue: -120.0, saturation: 0.0, contrast: 1.0, brightness: 1.0, ..Look::default() },
        ] {
            let mut rgb: Vec<u8> = samples.iter().flatten().copied().collect();
            apply_cpu_rgb(&mut rgb, 2, &look);
            let mut bgra = Vec::new();
            for row in samples.as_chunks::<2>().0 {
                for p in row {
                    bgra.extend_from_slice(&[p[2], p[1], p[0], 0x7F]);
                }
                bgra.extend_from_slice(&[0xEE, 0xFF]); // stride padding
            }
            apply_cpu_bgra(&mut bgra, 10, 2, 2, &look);

            let mut expected = samples;
            if look.flip {
                expected[0..2].reverse();
                expected[2..4].reverse();
            }
            for (idx, exp_in) in expected.iter().enumerate() {
                let want = shader_ref_pixel(*exp_in, &look);
                let got_rgb = [rgb[idx * 3], rgb[idx * 3 + 1], rgb[idx * 3 + 2]];
                let (y, x) = (idx / 2, idx % 2);
                let at = y * 10 + x * 4;
                let got_bgra = [bgra[at + 2], bgra[at + 1], bgra[at]];
                assert_eq!(bgra[at + 3], 0x7F, "alpha preserved");
                for c in 0..3 {
                    assert!(
                        got_rgb[c].abs_diff(want[c]) <= 1,
                        "rgb mismatch look={look:?} got={got_rgb:?} want={want:?}"
                    );
                    assert!(
                        got_bgra[c].abs_diff(want[c]) <= 1,
                        "bgra mismatch look={look:?} got={got_bgra:?} want={want:?}"
                    );
                }
            }
            assert_eq!(&bgra[8..10], &[0xEE, 0xFF]);
            assert_eq!(&bgra[18..20], &[0xEE, 0xFF]);
        }
    }

    #[test]
    fn avx2_mirror_matches_scalar_across_edge_widths_and_strides() {
        for width in [0usize, 1, 2, 7, 8, 15, 16, 17, 23, 24, 31, 32, 33, 48, 65] {
            let height = 3usize;
            let row_bytes = width * 4;
            let mut tight: Vec<u8> = (0..row_bytes * height).map(|i| ((i * 29 + 7) & 0xff) as u8).collect();
            let mut tight_ref = tight.clone();
            mirror_rows(&mut tight, width);
            if width > 1 {
                for row in tight_ref.chunks_exact_mut(row_bytes) {
                    row.as_chunks_mut::<4>().0.reverse();
                }
            }
            assert_eq!(tight, tight_ref, "tight width={width}");

            let stride = row_bytes + 12;
            let mut strided = vec![0xAAu8; stride * height];
            for y in 0..height {
                for x in 0..row_bytes {
                    strided[y * stride + x] = ((y * 53 + x * 17 + 3) & 0xff) as u8;
                }
            }
            let mut strided_ref = strided.clone();
            mirror_rows_strided_4(&mut strided, stride, width, height);
            if width > 1 {
                for y in 0..height {
                    strided_ref[y * stride..y * stride + row_bytes].as_chunks_mut::<4>().0.reverse();
                }
            }
            assert_eq!(strided, strided_ref, "strided width={width}");
        }
    }

    #[test]
    fn avx2_color_matrix_is_bit_exact_with_scalar_for_bgra_and_rgb() {
        let looks = [
            Look { hue: 75.0, saturation: 1.5, contrast: 1.2, brightness: 0.9, ..Look::default() },
            Look { hue: -145.0, saturation: 3.8, contrast: 3.9, brightness: 4.0, ..Look::default() },
            Look { hue: 180.0, saturation: 0.0, contrast: 0.2, brightness: 0.5, ..Look::default() },
            Look {
                flip: true,
                hue: 33.0,
                saturation: 2.2,
                contrast: 1.7,
                brightness: 1.3,
                ..Look::default()
            },
        ];
        for look in looks {
            let (m, bias) = color_matrix(&look);
            for width in [1u32, 7, 8, 9, 15, 16, 17, 23, 24, 33, 64] {
                let height = 3u32;
                let w = width as usize;
                let h = height as usize;
                let row_bytes = w * 4;
                let stride = row_bytes + 12;
                let mut bgra = vec![0xCCu8; stride * h];
                for y in 0..h {
                    for x in 0..row_bytes {
                        bgra[y * stride + x] = ((y * 89 + x * 31 + 11) & 0xff) as u8;
                    }
                }
                let mut bgra_ref = bgra.clone();
                apply_cpu_bgra(&mut bgra, stride, width, height, &look);
                if look.flip && w > 1 {
                    for y in 0..h {
                        bgra_ref[y * stride..y * stride + row_bytes].as_chunks_mut::<4>().0.reverse();
                    }
                }
                apply_matrix_bgra_scalar(&mut bgra_ref, stride, row_bytes, h, &m, bias);
                assert_eq!(bgra, bgra_ref, "bgra width={width} look={look:?}");

                // Tightly packed RGB with sentinel byte after slice to prove strictly in-place 24B ops.
                let rgb_len = w * h * 3;
                let mut rgb_backing: Vec<u8> =
                    (0..rgb_len + 1).map(|i| ((i * 43 + 19) & 0xff) as u8).collect();
                rgb_backing[rgb_len] = 0x5A;
                let mut rgb_ref = rgb_backing[..rgb_len].to_vec();
                apply_cpu_rgb(&mut rgb_backing[..rgb_len], width, &look);
                if look.flip {
                    mirror_rows_rgb(&mut rgb_ref, w);
                }
                apply_matrix_rgb_scalar(&mut rgb_ref, &m, bias);
                assert_eq!(&rgb_backing[..rgb_len], rgb_ref.as_slice(), "rgb width={width} look={look:?}");
                assert_eq!(rgb_backing[rgb_len], 0x5A, "sentinel untouched");
            }
        }
    }
}
