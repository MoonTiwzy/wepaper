//! Shared-memory (`wl_shm`) buffers and dirty-tile diffing.
//!
//! Used in two places:
//! - CPU rendering mode (`renderer = "cpu"`): double-buffered `XRGB8888` `memfd` pools
//!   with `wl_buffer.release` refcounting and fast tile diffing so identical frames skip
//!   `wl_surface.commit` completely and partial updates upload only the changed tiles.
//! - GPU pause reclamation (`pause_vram = true`): a single-slot `ShmSnapshot` that holds
//!   the frozen picture while the output's EGL swapchain is torn down.

use std::collections::HashMap;
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU32, Ordering};

use wayland_client::QueueHandle;
use wayland_client::protocol::{wl_buffer, wl_shm, wl_shm_pool};

use super::wayland::Display;

/// Tile edge length in pixels for dirty-region detection.
const TILE: u32 = 64;

/// Maximum individual damage rectangles emitted before collapsing to a single bounding box.
pub const MAX_DAMAGE_RECTS: usize = 8;

/// Monotonic generation counter so stale `wl_buffer.release` events from a resized or
/// replaced pool can never decrement a newer pool's `in_use` counts.
static NEXT_GENERATION: AtomicU32 = AtomicU32::new(1);

fn next_generation() -> u32 {
    NEXT_GENERATION.fetch_add(1, Ordering::Relaxed)
}

/// 64-byte aligned byte stride for `width` `XRGB8888` pixels.
///
/// Matches `MPV_RENDER_API_TYPE_SW` SIMD alignment requirements and Hyprland's
/// `GL_UNPACK_ROW_LENGTH = stride / 4` upload path.
pub fn aligned_stride(width: u32) -> usize {
    ((width as usize) * 4 + 63) & !63
}

/// Which owner a `wl_buffer` belongs to when `wl_buffer.release` arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BufferKind {
    /// A slot of a `Sheet`'s own `ShmChain`.
    Sheet,
    /// A single-slot pause snapshot on a `Sheet`.
    Snapshot,
    /// A slot of a daemon-level shared `ShmChain` attached to multiple identical outputs.
    Shared,
    /// A single-pixel pause buffer (`wp_single_pixel_buffer_v1`) held on an occluded `Sheet`.
    SinglePixel,
}

/// User data attached to every `wl_buffer` created by `shm.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BufferTag {
    /// Head id (for `Sheet`/`Snapshot`) or shared-pool id (for `Shared`).
    pub owner_id: u32,
    /// Surface head id that owns this `wl_buffer` handle (equals `owner_id` for `Sheet`/`Snapshot`).
    pub head_id: u32,
    /// Slot index within the pool (`0` or `1`).
    pub slot: u8,
    /// Unique pool generation.
    pub generation: u32,
    /// Which table receives the release event.
    pub kind: BufferKind,
}

/// A damage rectangle in buffer pixel coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    fn union(self, other: Self) -> Self {
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = (self.x + self.width).max(other.x + other.width);
        let y1 = (self.y + self.height).max(other.y + other.height);
        Self { x: x0, y: y0, width: x1 - x0, height: y1 - y0 }
    }
}

/// Stack-allocated list of up to [`MAX_DAMAGE_RECTS`] damage rectangles (zero heap allocations).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DamageRects {
    rects: [Rect; MAX_DAMAGE_RECTS],
    len: usize,
    collapsed: bool,
}

impl DamageRects {
    /// No changed pixels: the caller must skip `wl_surface.commit`.
    pub const fn empty() -> Self {
        const ZERO: Rect = Rect { x: 0, y: 0, width: 0, height: 0 };
        Self { rects: [ZERO; MAX_DAMAGE_RECTS], len: 0, collapsed: false }
    }

    /// Full-buffer damage (first frame or size change).
    pub fn full(width: u32, height: u32) -> Self {
        let mut out = Self::empty();
        if width > 0 && height > 0 {
            out.push(Rect { x: 0, y: 0, width: width as i32, height: height as i32 });
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn as_slice(&self) -> &[Rect] {
        &self.rects[..self.len]
    }

    /// Appends `rect`, merging vertically when horizontally aligned and adjacent, or
    /// collapsing to a single bounding box once [`MAX_DAMAGE_RECTS`] would be exceeded.
    pub fn push(&mut self, rect: Rect) {
        if rect.width <= 0 || rect.height <= 0 {
            return;
        }
        if self.collapsed {
            self.rects[0] = self.rects[0].union(rect);
            return;
        }
        for existing in &mut self.rects[..self.len] {
            if existing.x == rect.x && existing.width == rect.width && existing.y + existing.height == rect.y
            {
                existing.height += rect.height;
                return;
            }
        }
        if self.len < MAX_DAMAGE_RECTS {
            self.rects[self.len] = rect;
            self.len += 1;
            return;
        }
        let mut merged = rect;
        for existing in &self.rects[..self.len] {
            merged = merged.union(*existing);
        }
        self.rects[0] = merged;
        self.len = 1;
        self.collapsed = true;
    }
}

/// Bitmask selecting the 3 RGB bytes of each `XRGB8888` pixel while ignoring byte 3 (`X`/`A`).
const RGB_MASK_U32: u32 = u32::from_ne_bytes([0xFF, 0xFF, 0xFF, 0x00]);
const RGB_MASK_U64: u64 = (RGB_MASK_U32 as u64) | ((RGB_MASK_U32 as u64) << 32);
const RGB_MASK_U128: u128 = (RGB_MASK_U64 as u128) | ((RGB_MASK_U64 as u128) << 64);

/// Fast portable RGB-only equality check across two equal-length slices of `XRGB8888` pixels (`len % 4 == 0`).
#[inline]
fn spans_equal_rgb_scalar(a: &[u8], b: &[u8]) -> bool {
    debug_assert_eq!(a.len(), b.len());
    let (a16, a_rem) = a.as_chunks::<16>();
    let (b16, b_rem) = b.as_chunks::<16>();
    for (ca, cb) in a16.iter().zip(b16) {
        let va = u128::from_ne_bytes(*ca);
        let vb = u128::from_ne_bytes(*cb);
        if ((va ^ vb) & RGB_MASK_U128) != 0 {
            return false;
        }
    }
    let (a4, _) = a_rem.as_chunks::<4>();
    let (b4, _) = b_rem.as_chunks::<4>();
    for (ca, cb) in a4.iter().zip(b4) {
        let va = u32::from_ne_bytes(*ca);
        let vb = u32::from_ne_bytes(*cb);
        if ((va ^ vb) & RGB_MASK_U32) != 0 {
            return false;
        }
    }
    true
}

#[inline]
fn tile_equal_rgb_256_scalar(a: &[u8; 256], b: &[u8; 256]) -> bool {
    spans_equal_rgb_scalar(a, b)
}

/// Branchless AVX2 RGB-only equality check across a full 64-pixel tile row (256 bytes).
///
/// # Safety
/// Caller must ensure AVX2 is available on the current CPU.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn tile_equal_rgb_256_avx2(a: &[u8; 256], b: &[u8; 256]) -> bool {
    use std::arch::x86_64::{
        __m256i, _mm256_loadu_si256, _mm256_or_si256, _mm256_set1_epi32, _mm256_testz_si256, _mm256_xor_si256,
    };
    let mask = _mm256_set1_epi32(RGB_MASK_U32 as i32);
    let pa = a.as_ptr();
    let pb = b.as_ptr();
    // SAFETY: `a` and `b` are 256-byte arrays, so unaligned 32-byte loads at offsets
    // `0, 32, ..., 224` are strictly in-bounds; AVX2 is guaranteed by `target_feature`.
    unsafe {
        let d0 = _mm256_xor_si256(
            _mm256_loadu_si256(pa.cast::<__m256i>()),
            _mm256_loadu_si256(pb.cast::<__m256i>()),
        );
        let d1 = _mm256_xor_si256(
            _mm256_loadu_si256(pa.add(32).cast::<__m256i>()),
            _mm256_loadu_si256(pb.add(32).cast::<__m256i>()),
        );
        let d2 = _mm256_xor_si256(
            _mm256_loadu_si256(pa.add(64).cast::<__m256i>()),
            _mm256_loadu_si256(pb.add(64).cast::<__m256i>()),
        );
        let d3 = _mm256_xor_si256(
            _mm256_loadu_si256(pa.add(96).cast::<__m256i>()),
            _mm256_loadu_si256(pb.add(96).cast::<__m256i>()),
        );
        let d4 = _mm256_xor_si256(
            _mm256_loadu_si256(pa.add(128).cast::<__m256i>()),
            _mm256_loadu_si256(pb.add(128).cast::<__m256i>()),
        );
        let d5 = _mm256_xor_si256(
            _mm256_loadu_si256(pa.add(160).cast::<__m256i>()),
            _mm256_loadu_si256(pb.add(160).cast::<__m256i>()),
        );
        let d6 = _mm256_xor_si256(
            _mm256_loadu_si256(pa.add(192).cast::<__m256i>()),
            _mm256_loadu_si256(pb.add(192).cast::<__m256i>()),
        );
        let d7 = _mm256_xor_si256(
            _mm256_loadu_si256(pa.add(224).cast::<__m256i>()),
            _mm256_loadu_si256(pb.add(224).cast::<__m256i>()),
        );
        let lo = _mm256_or_si256(_mm256_or_si256(d0, d1), _mm256_or_si256(d2, d3));
        let hi = _mm256_or_si256(_mm256_or_si256(d4, d5), _mm256_or_si256(d6, d7));
        _mm256_testz_si256(_mm256_or_si256(lo, hi), mask) != 0
    }
}

/// 4x-unrolled AVX2 RGB-only equality check across two equal-length slices of `XRGB8888` pixels.
///
/// # Safety
/// Caller must ensure AVX2 is available on the current CPU.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn spans_equal_rgb_avx2(a: &[u8], b: &[u8]) -> bool {
    use std::arch::x86_64::{
        __m256i, _mm256_loadu_si256, _mm256_or_si256, _mm256_set1_epi32, _mm256_testz_si256, _mm256_xor_si256,
    };
    debug_assert_eq!(a.len(), b.len());
    let len = a.len().min(b.len());
    let mask = _mm256_set1_epi32(RGB_MASK_U32 as i32);
    let mut off = 0usize;
    let pa = a.as_ptr();
    let pb = b.as_ptr();

    while off + 128 <= len {
        // SAFETY: `off + 128 <= len <= a.len().min(b.len())`, so all four unaligned 32-byte
        // loads on `pa` and `pb` are strictly in-bounds; AVX2 is guaranteed by `target_feature`.
        let equal = unsafe {
            let d0 = _mm256_xor_si256(
                _mm256_loadu_si256(pa.add(off).cast::<__m256i>()),
                _mm256_loadu_si256(pb.add(off).cast::<__m256i>()),
            );
            let d1 = _mm256_xor_si256(
                _mm256_loadu_si256(pa.add(off + 32).cast::<__m256i>()),
                _mm256_loadu_si256(pb.add(off + 32).cast::<__m256i>()),
            );
            let d2 = _mm256_xor_si256(
                _mm256_loadu_si256(pa.add(off + 64).cast::<__m256i>()),
                _mm256_loadu_si256(pb.add(off + 64).cast::<__m256i>()),
            );
            let d3 = _mm256_xor_si256(
                _mm256_loadu_si256(pa.add(off + 96).cast::<__m256i>()),
                _mm256_loadu_si256(pb.add(off + 96).cast::<__m256i>()),
            );
            let acc = _mm256_or_si256(_mm256_or_si256(d0, d1), _mm256_or_si256(d2, d3));
            _mm256_testz_si256(acc, mask) != 0
        };
        if !equal {
            return false;
        }
        off += 128;
    }

    while off + 32 <= len {
        // SAFETY: `off + 32 <= len <= a.len().min(b.len())`, so both unaligned 32-byte loads
        // are strictly in-bounds; AVX2 is guaranteed by `target_feature`.
        let equal = unsafe {
            let d = _mm256_xor_si256(
                _mm256_loadu_si256(pa.add(off).cast::<__m256i>()),
                _mm256_loadu_si256(pb.add(off).cast::<__m256i>()),
            );
            _mm256_testz_si256(d, mask) != 0
        };
        if !equal {
            return false;
        }
        off += 32;
    }

    spans_equal_rgb_scalar(&a[off..len], &b[off..len])
}

#[inline]
fn has_avx2() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::is_x86_feature_detected!("avx2")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

/// Shared tile-strip diff body instantiated with direct calls so AVX2 intrinsics inline cleanly.
macro_rules! diff_xrgb_body {
    ($prev:expr, $curr:expr, $width:expr, $height:expr, $stride:expr, $start_y:expr, $spans_eq:expr, $tile256_eq:expr) => {{
        let mut damage = DamageRects::empty();
        let row_bytes = $width as usize * 4;
        if $width == 0 || $height == 0 || $stride < row_bytes {
            return damage;
        }
        let needed = ($height as usize - 1) * $stride + row_bytes;
        if $prev.len() < needed || $curr.len() < needed {
            return DamageRects::full($width, $height);
        }
        let tiles_x = $width.div_ceil(TILE) as usize;
        // Fixed stack bitset covering up to 16384 px wide (256 tiles of 64 px).
        let mut dirty_cols = [false; 256];
        let track_cols = tiles_x <= dirty_cols.len();
        let first_ty = $start_y / TILE;
        let tiles_y = $height.div_ceil(TILE);

        for ty in first_ty..tiles_y {
            let y0 = (ty * TILE).max($start_y);
            let y1 = ((ty + 1) * TILE).min($height);
            let mut strip_min_y = u32::MAX;
            let mut strip_max_y = 0u32;
            let mut dirty_count = 0usize;

            if track_cols {
                dirty_cols[..tiles_x].fill(false);
            }

            for y in y0..y1 {
                let off = y as usize * $stride;
                let p_row = &$prev[off..off + row_bytes];
                let c_row = &$curr[off..off + row_bytes];
                if $spans_eq(p_row, c_row) {
                    continue;
                }
                if strip_min_y == u32::MAX {
                    strip_min_y = y;
                }
                strip_max_y = y;

                if track_cols {
                    for (tx, dirty) in dirty_cols[..tiles_x].iter_mut().enumerate() {
                        if *dirty {
                            continue;
                        }
                        let bx0 = tx * (TILE as usize * 4);
                        let bx1 = (bx0 + TILE as usize * 4).min(row_bytes);
                        let same = if bx1 - bx0 == 256 {
                            let pa: &[u8; 256] = p_row[bx0..bx1].try_into().expect("256-byte tile");
                            let ca: &[u8; 256] = c_row[bx0..bx1].try_into().expect("256-byte tile");
                            $tile256_eq(pa, ca)
                        } else {
                            $spans_eq(&p_row[bx0..bx1], &c_row[bx0..bx1])
                        };
                        if !same {
                            *dirty = true;
                            dirty_count += 1;
                        }
                    }
                    if dirty_count == tiles_x {
                        // Every tile column in this strip is already dirty: reverse-scan for exact `strip_max_y`.
                        for ry in (y + 1..y1).rev() {
                            let roff = ry as usize * $stride;
                            if !$spans_eq(&$prev[roff..roff + row_bytes], &$curr[roff..roff + row_bytes]) {
                                strip_max_y = ry;
                                break;
                            }
                        }
                        break;
                    }
                } else {
                    for ry in (y + 1..y1).rev() {
                        let roff = ry as usize * $stride;
                        if !$spans_eq(&$prev[roff..roff + row_bytes], &$curr[roff..roff + row_bytes]) {
                            strip_max_y = ry;
                            break;
                        }
                    }
                    break;
                }
            }

            if strip_min_y == u32::MAX {
                continue;
            }
            let rect_y = strip_min_y as i32;
            let rect_h = (strip_max_y - strip_min_y + 1) as i32;
            if !track_cols {
                damage.push(Rect { x: 0, y: rect_y, width: $width as i32, height: rect_h });
                continue;
            }
            let mut tx = 0;
            while tx < tiles_x {
                if !dirty_cols[tx] {
                    tx += 1;
                    continue;
                }
                let start = tx;
                while tx < tiles_x && dirty_cols[tx] {
                    tx += 1;
                }
                let x0 = (start as u32 * TILE) as i32;
                let x1 = ((tx as u32 * TILE).min($width)) as i32;
                damage.push(Rect { x: x0, y: rect_y, width: x1 - x0, height: rect_h });
            }
        }
        damage
    }};
}

fn diff_xrgb_from_scalar(
    prev: &[u8],
    curr: &[u8],
    width: u32,
    height: u32,
    stride: usize,
    start_y: u32,
) -> DamageRects {
    diff_xrgb_body!(
        prev,
        curr,
        width,
        height,
        stride,
        start_y,
        spans_equal_rgb_scalar,
        tile_equal_rgb_256_scalar
    )
}

/// # Safety
/// Caller must ensure AVX2 is available on the current CPU.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn diff_xrgb_from_avx2(
    prev: &[u8],
    curr: &[u8],
    width: u32,
    height: u32,
    stride: usize,
    start_y: u32,
) -> DamageRects {
    // SAFETY: AVX2 is guaranteed by `#[target_feature(enable = "avx2")]` on this function.
    unsafe {
        diff_xrgb_body!(
            prev,
            curr,
            width,
            height,
            stride,
            start_y,
            spans_equal_rgb_avx2,
            tile_equal_rgb_256_avx2
        )
    }
}

/// Computes minimal `64x64`-tile damage rectangles between `prev` and `curr` starting at `start_y`.
///
/// Both buffers are top-down `XRGB8888` with byte stride `stride` (`>= width * 4`).
pub fn diff_xrgb(prev: &[u8], curr: &[u8], width: u32, height: u32, stride: usize) -> DamageRects {
    diff_xrgb_from(prev, curr, width, height, stride, 0, has_avx2())
}

fn diff_xrgb_from(
    prev: &[u8],
    curr: &[u8],
    width: u32,
    height: u32,
    stride: usize,
    start_y: u32,
    use_avx2: bool,
) -> DamageRects {
    #[cfg(target_arch = "x86_64")]
    if use_avx2 {
        // SAFETY: `use_avx2` was verified via `is_x86_feature_detected!("avx2")`.
        return unsafe { diff_xrgb_from_avx2(prev, curr, width, height, stride, start_y) };
    }
    let _ = use_avx2;
    diff_xrgb_from_scalar(prev, curr, width, height, stride, start_y)
}

fn find_first_diff_flipped_scalar(
    src_bottom_up: &[u8],
    src_stride: usize,
    prev: &[u8],
    dst_stride: usize,
    row_bytes: usize,
    h: usize,
) -> Option<usize> {
    for y in 0..h {
        let src_y = h - 1 - y;
        let s = &src_bottom_up[src_y * src_stride..src_y * src_stride + row_bytes];
        let p = &prev[y * dst_stride..y * dst_stride + row_bytes];
        if !spans_equal_rgb_scalar(s, p) {
            return Some(y);
        }
    }
    None
}

/// # Safety
/// Caller must ensure AVX2 is available on the current CPU.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn find_first_diff_flipped_avx2(
    src_bottom_up: &[u8],
    src_stride: usize,
    prev: &[u8],
    dst_stride: usize,
    row_bytes: usize,
    h: usize,
) -> Option<usize> {
    for y in 0..h {
        let src_y = h - 1 - y;
        let s = &src_bottom_up[src_y * src_stride..src_y * src_stride + row_bytes];
        let p = &prev[y * dst_stride..y * dst_stride + row_bytes];
        // SAFETY: AVX2 is guaranteed by `#[target_feature(enable = "avx2")]` on this function.
        if !unsafe { spans_equal_rgb_avx2(s, p) } {
            return Some(y);
        }
    }
    None
}

fn find_first_diff_top_down_scalar(
    src: &[u8],
    src_stride: usize,
    prev: &[u8],
    dst_stride: usize,
    row_bytes: usize,
    h: usize,
) -> Option<usize> {
    for y in 0..h {
        let s = &src[y * src_stride..y * src_stride + row_bytes];
        let p = &prev[y * dst_stride..y * dst_stride + row_bytes];
        if !spans_equal_rgb_scalar(s, p) {
            return Some(y);
        }
    }
    None
}

/// # Safety
/// Caller must ensure AVX2 is available on the current CPU.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn find_first_diff_top_down_avx2(
    src: &[u8],
    src_stride: usize,
    prev: &[u8],
    dst_stride: usize,
    row_bytes: usize,
    h: usize,
) -> Option<usize> {
    for y in 0..h {
        let s = &src[y * src_stride..y * src_stride + row_bytes];
        let p = &prev[y * dst_stride..y * dst_stride + row_bytes];
        // SAFETY: AVX2 is guaranteed by `#[target_feature(enable = "avx2")]` on this function.
        if !unsafe { spans_equal_rgb_avx2(s, p) } {
            return Some(y);
        }
    }
    None
}

/// Fused bottom-up GL readback -> top-down `XRGB8888` copy + dirty-region diff.
///
/// When `prev` is `Some` and every row matches, returns an empty [`DamageRects`]
/// without writing a single byte into `dst` (avoiding dirtying `wl_shm` pages).
pub fn flip_and_diff_bgra(
    src_bottom_up: &[u8],
    src_stride: usize,
    prev: Option<&[u8]>,
    dst: &mut [u8],
    width: u32,
    height: u32,
    dst_stride: usize,
) -> DamageRects {
    let row_bytes = width as usize * 4;
    if width == 0 || height == 0 || src_stride < row_bytes || dst_stride < row_bytes {
        return DamageRects::empty();
    }
    let h = height as usize;
    let Some(prev) = prev else {
        for y in 0..h {
            let src_y = h - 1 - y;
            let s = &src_bottom_up[src_y * src_stride..src_y * src_stride + row_bytes];
            let d = &mut dst[y * dst_stride..y * dst_stride + row_bytes];
            d.copy_from_slice(s);
        }
        return DamageRects::full(width, height);
    };

    let use_avx2 = has_avx2();
    // Pass 1: find first differing row without touching `dst`.
    let first_diff = {
        #[cfg(target_arch = "x86_64")]
        if use_avx2 {
            // SAFETY: `use_avx2` was verified via `is_x86_feature_detected!("avx2")`.
            unsafe { find_first_diff_flipped_avx2(src_bottom_up, src_stride, prev, dst_stride, row_bytes, h) }
        } else {
            find_first_diff_flipped_scalar(src_bottom_up, src_stride, prev, dst_stride, row_bytes, h)
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            find_first_diff_flipped_scalar(src_bottom_up, src_stride, prev, dst_stride, row_bytes, h)
        }
    };
    let Some(y_first) = first_diff else {
        return DamageRects::empty();
    };

    // Prefix rows 0..y_first already match `prev`; copy sequentially so `dst` is complete.
    if y_first > 0 {
        let prefix = y_first * dst_stride;
        dst[..prefix].copy_from_slice(&prev[..prefix]);
    }
    for y in y_first..h {
        let src_y = h - 1 - y;
        let s = &src_bottom_up[src_y * src_stride..src_y * src_stride + row_bytes];
        let d = &mut dst[y * dst_stride..y * dst_stride + row_bytes];
        d.copy_from_slice(s);
    }
    diff_xrgb_from(prev, dst, width, height, dst_stride, y_first as u32, use_avx2)
}

/// Top-down `XRGB8888`/`bgr0` copy + dirty-region diff (skips writing `dst` when identical).
pub fn copy_and_diff_xrgb(
    src: &[u8],
    src_stride: usize,
    prev: Option<&[u8]>,
    dst: &mut [u8],
    width: u32,
    height: u32,
    dst_stride: usize,
) -> DamageRects {
    let row_bytes = width as usize * 4;
    if width == 0 || height == 0 || src_stride < row_bytes || dst_stride < row_bytes {
        return DamageRects::empty();
    }
    let h = height as usize;
    let Some(prev) = prev else {
        if src_stride == dst_stride {
            let total = (h - 1) * dst_stride + row_bytes;
            dst[..total].copy_from_slice(&src[..total]);
        } else {
            for y in 0..h {
                let s = &src[y * src_stride..y * src_stride + row_bytes];
                let d = &mut dst[y * dst_stride..y * dst_stride + row_bytes];
                d.copy_from_slice(s);
            }
        }
        return DamageRects::full(width, height);
    };

    let use_avx2 = has_avx2();
    let first_diff = {
        #[cfg(target_arch = "x86_64")]
        if use_avx2 {
            // SAFETY: `use_avx2` was verified via `is_x86_feature_detected!("avx2")`.
            unsafe { find_first_diff_top_down_avx2(src, src_stride, prev, dst_stride, row_bytes, h) }
        } else {
            find_first_diff_top_down_scalar(src, src_stride, prev, dst_stride, row_bytes, h)
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            find_first_diff_top_down_scalar(src, src_stride, prev, dst_stride, row_bytes, h)
        }
    };
    let Some(y_first) = first_diff else {
        return DamageRects::empty();
    };

    if y_first > 0 {
        let prefix = y_first * dst_stride;
        dst[..prefix].copy_from_slice(&prev[..prefix]);
    }
    if src_stride == dst_stride {
        let start = y_first * dst_stride;
        let end = (h - 1) * dst_stride + row_bytes;
        dst[start..end].copy_from_slice(&src[start..end]);
    } else {
        for y in y_first..h {
            let s = &src[y * src_stride..y * src_stride + row_bytes];
            let d = &mut dst[y * dst_stride..y * dst_stride + row_bytes];
            d.copy_from_slice(s);
        }
    }
    diff_xrgb_from(prev, dst, width, height, dst_stride, y_first as u32, use_avx2)
}

/// An anonymous shared memory mapping backed by `memfd_create`.
pub struct MmapPool {
    fd: OwnedFd,
    ptr: NonNull<u8>,
    len: usize,
}

impl MmapPool {
    /// Allocates `len` zero-filled bytes of anonymous shared memory.
    pub fn new(len: usize) -> Result<Self, String> {
        if len == 0 || len > i32::MAX as usize {
            return Err(format!("invalid wl_shm pool size: {len}"));
        }
        let fd = create_shm_fd()?;
        // SAFETY: `fd` is a valid newly created memfd owned by us.
        if unsafe { libc::ftruncate(fd.as_fd().as_raw_fd(), len as libc::off_t) } < 0 {
            return Err(format!("ftruncate wl_shm pool ({len} B): {}", std::io::Error::last_os_error()));
        }
        // SAFETY: maps `len` bytes of the valid `fd` read/write shared; checked for `MAP_FAILED`.
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd.as_fd().as_raw_fd(),
                0,
            )
        };
        if ptr == libc::MAP_FAILED || ptr.is_null() {
            return Err(format!("mmap wl_shm pool ({len} B): {}", std::io::Error::last_os_error()));
        }
        let ptr = NonNull::new(ptr.cast::<u8>()).expect("non-null after check");
        Ok(Self { fd, ptr, len })
    }

    pub fn fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.fd.as_fd()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn as_slice(&self) -> &[u8] {
        // SAFETY: `self.ptr` points to a live `self.len`-byte mmap for the lifetime of `self`.
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), self.len) }
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: `&mut self` guarantees exclusive access to the `self.len`-byte mmap.
        unsafe { std::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len) }
    }
}

impl Drop for MmapPool {
    fn drop(&mut self) {
        // SAFETY: `self.ptr` and `self.len` came from a successful `mmap` in `MmapPool::new`.
        unsafe { libc::munmap(self.ptr.as_ptr().cast(), self.len) };
    }
}

use std::os::fd::AsRawFd;

fn create_shm_fd() -> Result<OwnedFd, String> {
    // SAFETY: NUL-terminated static name with valid `MFD_CLOEXEC` flag.
    let fd = unsafe { libc::memfd_create(c"wepaper-shm".as_ptr(), libc::MFD_CLOEXEC) };
    if fd >= 0 {
        // SAFETY: `fd` is a newly created descriptor owned by nobody else.
        return Ok(unsafe { OwnedFd::from_raw_fd(fd) });
    }
    // Fallback for kernels without memfd_create.
    let name = format!("/wepaper-shm-{}-{}", std::process::id(), next_generation());
    let cname = std::ffi::CString::new(name).map_err(|e| e.to_string())?;
    // SAFETY: valid NUL-terminated POSIX shm name, immediately unlinked on success.
    let fd = unsafe {
        let fd = libc::shm_open(cname.as_ptr(), libc::O_RDWR | libc::O_CREAT | libc::O_EXCL, 0o600);
        if fd >= 0 {
            libc::shm_unlink(cname.as_ptr());
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags >= 0 {
                libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
            }
        }
        fd
    };
    if fd < 0 {
        return Err(format!("could not create wl_shm memfd: {}", std::io::Error::last_os_error()));
    }
    // SAFETY: `fd` is a fresh descriptor owned by nobody else.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

struct ShmSlot {
    buffer: wl_buffer::WlBuffer,
    in_use: bool,
}

/// Double-buffered `wl_shm` pool for single-surface zero-allocation CPU presentation.
///
/// Keeps the last committed frame in one slot and draws into the other, enabling exact
/// frame-to-frame diffing with zero extra shadow buffer.
pub struct ShmChain {
    pool_mem: MmapPool,
    wl_pool: wl_shm_pool::WlShmPool,
    slots: [ShmSlot; 2],
    width: u32,
    height: u32,
    stride: usize,
    slot_bytes: usize,
    last_committed: Option<usize>,
    generation: u32,
}

impl ShmChain {
    /// Creates a double-buffered `XRGB8888` pool for `width x height`.
    pub fn new(
        shm: &wl_shm::WlShm,
        queue: &QueueHandle<Display>,
        owner_id: u32,
        kind: BufferKind,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let width = width.max(1);
        let height = height.max(1);
        let stride = aligned_stride(width);
        let slot_bytes = stride
            .checked_mul(height as usize)
            .ok_or_else(|| format!("wl_shm buffer size overflow ({width}x{height})"))?;
        let total = slot_bytes
            .checked_mul(2)
            .ok_or_else(|| format!("wl_shm pool size overflow ({width}x{height})"))?;
        let pool_mem = MmapPool::new(total)?;
        let generation = next_generation();
        let wl_pool = shm.create_pool(pool_mem.fd(), total as i32, queue, ());
        let make_slot = |slot: u8, offset: usize| ShmSlot {
            buffer: wl_pool.create_buffer(
                offset as i32,
                width as i32,
                height as i32,
                stride as i32,
                wl_shm::Format::Xrgb8888,
                queue,
                BufferTag { owner_id, head_id: owner_id, slot, generation, kind },
            ),
            in_use: false,
        };
        let slots = [make_slot(0, 0), make_slot(1, slot_bytes)];
        Ok(Self {
            pool_mem,
            wl_pool,
            slots,
            width,
            height,
            stride,
            slot_bytes,
            last_committed: None,
            generation,
        })
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn stride(&self) -> usize {
        self.stride
    }

    pub fn bytes(&self) -> u64 {
        self.pool_mem.len() as u64
    }

    /// Selects the free back slot (`1 - last_committed`, or `0` on the first frame).
    /// Returns `None` if the back slot is still held by the compositor.
    pub fn acquire_back(&self) -> Option<usize> {
        let candidate = self.last_committed.map_or(0, |last| 1 - last);
        (!self.slots[candidate].in_use).then_some(candidate)
    }

    /// Returns `(prev_committed_slice, back_slot_mut_slice)` with zero borrow conflicts.
    pub fn back_and_prev(&mut self, back: usize) -> (Option<&[u8]>, &mut [u8]) {
        let (first, second) = self.pool_mem.as_mut_slice().split_at_mut(self.slot_bytes);
        let has_prev = self.last_committed == Some(1 - back);
        if back == 0 {
            (has_prev.then_some(&second[..self.slot_bytes]), &mut first[..self.slot_bytes])
        } else {
            (has_prev.then_some(&first[..self.slot_bytes]), &mut second[..self.slot_bytes])
        }
    }

    /// The `wl_buffer` for `slot`.
    pub fn buffer(&self, slot: usize) -> &wl_buffer::WlBuffer {
        &self.slots[slot].buffer
    }

    /// Marks `slot` as attached & committed.
    pub fn mark_committed(&mut self, slot: usize) {
        self.slots[slot].in_use = true;
        self.last_committed = Some(slot);
    }

    /// Handles a `wl_buffer.release` event matching this pool's generation.
    pub fn on_release(&mut self, slot: u8, generation: u32) {
        if generation != self.generation {
            return;
        }
        if let Some(entry) = self.slots.get_mut(slot as usize) {
            entry.in_use = false;
        }
    }

    /// The last committed frame's pixels, size, and byte stride (if any frame was committed).
    pub fn last_frame(&self) -> Option<(&[u8], (u32, u32), usize)> {
        let slot = self.last_committed?;
        let offset = slot * self.slot_bytes;
        Some((
            &self.pool_mem.as_slice()[offset..offset + self.slot_bytes],
            (self.width, self.height),
            self.stride,
        ))
    }

    /// Copies the last committed frame tightly (`width * 4` bytes/row) for CPU transitions or snapshots.
    pub fn clone_last_tight(&self) -> Option<(Vec<u8>, (u32, u32))> {
        let (pixels, (w, h), stride) = self.last_frame()?;
        let row_bytes = w as usize * 4;
        let mut out = vec![0u8; row_bytes * h as usize];
        for y in 0..h as usize {
            out[y * row_bytes..(y + 1) * row_bytes]
                .copy_from_slice(&pixels[y * stride..y * stride + row_bytes]);
        }
        Some((out, (w, h)))
    }
}

impl Drop for ShmChain {
    fn drop(&mut self) {
        for slot in &self.slots {
            slot.buffer.destroy();
        }
        self.wl_pool.destroy();
    }
}

struct SharedHeadBuffers {
    buffers: [wl_buffer::WlBuffer; 2],
    in_use: [bool; 2],
}

impl Drop for SharedHeadBuffers {
    fn drop(&mut self) {
        for buffer in &self.buffers {
            buffer.destroy();
        }
    }
}

/// Multi-surface shared `wl_shm` pool backed by ONE `MmapPool` + `wl_shm_pool` with
/// per-`(head_id, slot)` `wl_buffer` objects so every surface receives unambiguous 1:1
/// `wl_buffer.release` events per Wayland spec while sharing zero-copy pixel memory.
pub struct SharedShmChain {
    pool_mem: MmapPool,
    wl_pool: wl_shm_pool::WlShmPool,
    owner_id: u32,
    width: u32,
    height: u32,
    stride: usize,
    slot_bytes: usize,
    last_committed: Option<usize>,
    generation: u32,
    heads: HashMap<u32, SharedHeadBuffers>,
}

impl SharedShmChain {
    /// Creates a shared double-buffered `XRGB8888` pool for `width x height`.
    pub fn new(
        shm: &wl_shm::WlShm,
        queue: &QueueHandle<Display>,
        owner_id: u32,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let width = width.max(1);
        let height = height.max(1);
        let stride = aligned_stride(width);
        let slot_bytes = stride
            .checked_mul(height as usize)
            .ok_or_else(|| format!("wl_shm shared buffer size overflow ({width}x{height})"))?;
        let total = slot_bytes
            .checked_mul(2)
            .ok_or_else(|| format!("wl_shm shared pool size overflow ({width}x{height})"))?;
        let pool_mem = MmapPool::new(total)?;
        let generation = next_generation();
        let wl_pool = shm.create_pool(pool_mem.fd(), total as i32, queue, ());
        Ok(Self {
            pool_mem,
            wl_pool,
            owner_id,
            width,
            height,
            stride,
            slot_bytes,
            last_committed: None,
            generation,
            heads: HashMap::new(),
        })
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn stride(&self) -> usize {
        self.stride
    }

    pub fn bytes(&self) -> u64 {
        self.pool_mem.len() as u64
    }

    pub fn has_committed(&self) -> bool {
        self.last_committed.is_some()
    }

    pub fn last_committed_slot(&self) -> Option<usize> {
        self.last_committed
    }

    /// Selects the free back slot iff NO surface currently holds a `wl_buffer` for that slot.
    pub fn acquire_back(&self) -> Option<usize> {
        let candidate = self.last_committed.map_or(0, |last| 1 - last);
        self.heads.values().all(|head| !head.in_use[candidate]).then_some(candidate)
    }

    /// Returns `(prev_committed_slice, back_slot_mut_slice)` with zero borrow conflicts.
    pub fn back_and_prev(&mut self, back: usize) -> (Option<&[u8]>, &mut [u8]) {
        let (first, second) = self.pool_mem.as_mut_slice().split_at_mut(self.slot_bytes);
        let has_prev = self.last_committed == Some(1 - back);
        if back == 0 {
            (has_prev.then_some(&second[..self.slot_bytes]), &mut first[..self.slot_bytes])
        } else {
            (has_prev.then_some(&first[..self.slot_bytes]), &mut second[..self.slot_bytes])
        }
    }

    /// Returns the dedicated `wl_buffer` for `(head_id, slot)`, creating the head's pair on first use.
    pub fn buffer_for(
        &mut self,
        head_id: u32,
        slot: usize,
        queue: &QueueHandle<Display>,
    ) -> wl_buffer::WlBuffer {
        let (owner_id, width, height, stride, slot_bytes, generation) =
            (self.owner_id, self.width, self.height, self.stride, self.slot_bytes, self.generation);
        let wl_pool = &self.wl_pool;
        let entry = self.heads.entry(head_id).or_insert_with(|| {
            let make = |s: u8, offset: usize| {
                wl_pool.create_buffer(
                    offset as i32,
                    width as i32,
                    height as i32,
                    stride as i32,
                    wl_shm::Format::Xrgb8888,
                    queue,
                    BufferTag { owner_id, head_id, slot: s, generation, kind: BufferKind::Shared },
                )
            };
            SharedHeadBuffers { buffers: [make(0, 0), make(1, slot_bytes)], in_use: [false, false] }
        });
        entry.buffers[slot].clone()
    }

    /// Marks `slot` as in-use for `head_id`, optionally updating `last_committed`.
    pub fn mark_committed_for(&mut self, head_id: u32, slot: usize, update_last: bool) {
        if let Some(entry) = self.heads.get_mut(&head_id) {
            entry.in_use[slot] = true;
        }
        if update_last {
            self.last_committed = Some(slot);
        }
    }

    /// Handles a `wl_buffer.release` event for `(head_id, slot)` matching this pool's generation.
    pub fn on_release(&mut self, head_id: u32, slot: u8, generation: u32) {
        if generation != self.generation {
            return;
        }
        if let Some(entry) = self.heads.get_mut(&head_id)
            && let Some(flag) = entry.in_use.get_mut(slot as usize)
        {
            *flag = false;
        }
    }

    /// Immediately detaches and destroys `head_id`'s `wl_buffer` handles (e.g. when its surface is gone).
    pub fn detach_head(&mut self, head_id: u32) {
        self.heads.remove(&head_id);
    }

    /// Destroys `wl_buffer` handles for heads no longer attached to this pool once neither slot is in use.
    pub fn prune_idle_heads(&mut self, mut keep: impl FnMut(u32) -> bool) {
        self.heads.retain(|&head_id, entry| keep(head_id) || entry.in_use[0] || entry.in_use[1]);
    }

    /// Whether any surface currently holds either slot of this pool.
    pub fn any_in_use(&self) -> bool {
        self.heads.values().any(|entry| entry.in_use[0] || entry.in_use[1])
    }

    /// The last committed frame's pixels, size, and byte stride (if any frame was committed).
    pub fn last_frame(&self) -> Option<(&[u8], (u32, u32), usize)> {
        let slot = self.last_committed?;
        let offset = slot * self.slot_bytes;
        Some((
            &self.pool_mem.as_slice()[offset..offset + self.slot_bytes],
            (self.width, self.height),
            self.stride,
        ))
    }

    /// Copies the last committed frame tightly (`width * 4` bytes/row) for CPU transitions or snapshots.
    pub fn clone_last_tight(&self) -> Option<(Vec<u8>, (u32, u32))> {
        let (pixels, (w, h), stride) = self.last_frame()?;
        let row_bytes = w as usize * 4;
        let mut out = vec![0u8; row_bytes * h as usize];
        for y in 0..h as usize {
            out[y * row_bytes..(y + 1) * row_bytes]
                .copy_from_slice(&pixels[y * stride..y * stride + row_bytes]);
        }
        Some((out, (w, h)))
    }
}

impl Drop for SharedShmChain {
    fn drop(&mut self) {
        self.heads.clear();
        self.wl_pool.destroy();
    }
}

/// A single-buffer `wl_shm` snapshot held on a paused surface (GPU pause reclamation or
/// CPU paused single-slot shrink).
pub struct ShmSnapshot {
    pool_mem: MmapPool,
    wl_pool: wl_shm_pool::WlShmPool,
    buffer: wl_buffer::WlBuffer,
    width: u32,
    height: u32,
    stride: usize,
    generation: u32,
    in_use: bool,
}

impl ShmSnapshot {
    /// Allocates a single `XRGB8888` `wl_shm` buffer ready to be filled before committing.
    pub fn new(
        shm: &wl_shm::WlShm,
        queue: &QueueHandle<Display>,
        head_id: u32,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let width = width.max(1);
        let height = height.max(1);
        let stride = aligned_stride(width);
        let total = stride
            .checked_mul(height as usize)
            .ok_or_else(|| format!("wl_shm snapshot overflow ({width}x{height})"))?;
        let pool_mem = MmapPool::new(total)?;
        let generation = next_generation();
        let wl_pool = shm.create_pool(pool_mem.fd(), total as i32, queue, ());
        let buffer = wl_pool.create_buffer(
            0,
            width as i32,
            height as i32,
            stride as i32,
            wl_shm::Format::Xrgb8888,
            queue,
            BufferTag { owner_id: head_id, head_id, slot: 0, generation, kind: BufferKind::Snapshot },
        );
        Ok(Self { pool_mem, wl_pool, buffer, width, height, stride, generation, in_use: false })
    }

    /// Copies tight or strided top-down `XRGB8888`/`BGRA` rows into this snapshot.
    pub fn copy_from_top_down(&mut self, src: &[u8], src_stride: usize) {
        let row_bytes = self.width as usize * 4;
        let dst = self.pool_mem.as_mut_slice();
        for y in 0..self.height as usize {
            dst[y * self.stride..y * self.stride + row_bytes]
                .copy_from_slice(&src[y * src_stride..y * src_stride + row_bytes]);
        }
    }

    /// Copies bottom-up GL `BGRA` rows into this snapshot (flipping Y to top-down).
    pub fn copy_from_bottom_up(&mut self, src: &[u8], src_stride: usize) {
        let row_bytes = self.width as usize * 4;
        let h = self.height as usize;
        let dst = self.pool_mem.as_mut_slice();
        for y in 0..h {
            let src_y = h - 1 - y;
            dst[y * self.stride..y * self.stride + row_bytes]
                .copy_from_slice(&src[src_y * src_stride..src_y * src_stride + row_bytes]);
        }
    }

    pub fn buffer(&self) -> &wl_buffer::WlBuffer {
        &self.buffer
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn bytes(&self) -> u64 {
        self.pool_mem.len() as u64
    }

    pub fn mark_committed(&mut self) {
        self.in_use = true;
    }

    pub fn on_release(&mut self, generation: u32) -> bool {
        if generation == self.generation {
            self.in_use = false;
            true
        } else {
            false
        }
    }

    pub fn is_in_use(&self) -> bool {
        self.in_use
    }
}

impl Drop for ShmSnapshot {
    fn drop(&mut self) {
        self.buffer.destroy();
        self.wl_pool.destroy();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel_at(buf: &mut [u8], stride: usize, x: u32, y: u32, bgra: [u8; 4]) {
        let off = y as usize * stride + x as usize * 4;
        buf[off..off + 4].copy_from_slice(&bgra);
    }

    #[test]
    fn stride_is_64_byte_aligned() {
        assert_eq!(aligned_stride(1), 64);
        assert_eq!(aligned_stride(16), 64);
        assert_eq!(aligned_stride(17), 128);
        assert_eq!(aligned_stride(1280), 5120);
        assert_eq!(aligned_stride(1920), 7680);
        assert_eq!(aligned_stride(2560), 10240);
    }

    #[test]
    fn identical_frames_skip_commit_even_when_alpha_differs() {
        let (w, h) = (130, 70);
        let stride = aligned_stride(w);
        let mut a = vec![0u8; stride * h as usize];
        let mut b = vec![0u8; stride * h as usize];
        for y in 0..h {
            for x in 0..w {
                pixel_at(&mut a, stride, x, y, [10, 20, 30, 0]);
                pixel_at(&mut b, stride, x, y, [10, 20, 30, 255]);
            }
        }
        assert!(diff_xrgb(&a, &b, w, h, stride).is_empty());
    }

    #[test]
    fn opposite_corners_emit_two_tight_rects() {
        let (w, h) = (256, 192);
        let stride = aligned_stride(w);
        let a = vec![0u8; stride * h as usize];
        let mut b = a.clone();
        pixel_at(&mut b, stride, 5, 10, [1, 2, 3, 255]);
        pixel_at(&mut b, stride, 250, 180, [4, 5, 6, 255]);
        let damage = diff_xrgb(&a, &b, w, h, stride);
        assert_eq!(
            damage.as_slice(),
            &[Rect { x: 0, y: 10, width: 64, height: 1 }, Rect { x: 192, y: 180, width: 64, height: 1 },]
        );
    }

    #[test]
    fn vertical_dirty_column_coalesces_across_tile_rows() {
        let (w, h) = (128, 128);
        let stride = aligned_stride(w);
        let a = vec![0u8; stride * h as usize];
        let mut b = a.clone();
        for y in 60..68 {
            pixel_at(&mut b, stride, 10, y, [9, 9, 9, 255]);
        }
        let damage = diff_xrgb(&a, &b, w, h, stride);
        assert_eq!(damage.as_slice(), &[Rect { x: 0, y: 60, width: 64, height: 8 }]);
    }

    #[test]
    fn exceeding_max_rects_collapses_to_bounding_box() {
        let (w, h) = (640, 640);
        let stride = aligned_stride(w);
        let a = vec![0u8; stride * h as usize];
        let mut b = a.clone();
        // 10 diagonal tiles > MAX_DAMAGE_RECTS (8).
        for i in 0..10u32 {
            pixel_at(&mut b, stride, i * 64 + 3, i * 64 + 5, [7, 8, 9, 255]);
        }
        let damage = diff_xrgb(&a, &b, w, h, stride);
        assert_eq!(damage.as_slice(), &[Rect { x: 0, y: 5, width: 640, height: 9 * 64 + 1 }]);
    }

    #[test]
    fn flip_and_diff_skips_dst_write_when_unchanged_and_flips_when_changed() {
        let (w, h) = (5, 4);
        let src_stride = w as usize * 4;
        let dst_stride = aligned_stride(w);
        // Bottom-up source where row 0 is bottom (y=3 in top-down) and row 3 is top (y=0).
        let mut src = vec![0u8; src_stride * h as usize];
        for sy in 0..h {
            for x in 0..w {
                pixel_at(&mut src, src_stride, x, sy, [sy as u8, x as u8, 42, 255]);
            }
        }
        let mut prev = vec![0xAAu8; dst_stride * h as usize];
        let first = flip_and_diff_bgra(&src, src_stride, None, &mut prev, w, h, dst_stride);
        assert_eq!(first.as_slice(), &[Rect { x: 0, y: 0, width: 5, height: 4 }]);
        // Top row (y=0) came from src bottom-up row 3.
        assert_eq!(&prev[0..4], &[3, 0, 42, 255]);

        // Unchanged: sentinel `dst` must stay untouched.
        let mut dst = vec![0x55u8; dst_stride * h as usize];
        let same = flip_and_diff_bgra(&src, src_stride, Some(&prev), &mut dst, w, h, dst_stride);
        assert!(same.is_empty());
        assert!(dst.iter().all(|&b| b == 0x55), "identical frame must not dirty dst pages");

        // Change pixel at bottom-up row 0 (top-down y=3), x=2.
        pixel_at(&mut src, src_stride, 2, 0, [99, 88, 77, 255]);
        let changed = flip_and_diff_bgra(&src, src_stride, Some(&prev), &mut dst, w, h, dst_stride);
        assert_eq!(changed.as_slice(), &[Rect { x: 0, y: 3, width: 5, height: 1 }]);
        // Prefix rows were copied from `prev` and row 3 got the flipped pixel.
        assert_eq!(&dst[0..4], &[3, 0, 42, 255]);
        assert_eq!(&dst[3 * dst_stride + 8..3 * dst_stride + 12], &[99, 88, 77, 255]);
    }

    #[test]
    fn copy_and_diff_top_down_respects_padded_stride() {
        let (w, h) = (65, 3);
        let src_stride = w as usize * 4;
        let dst_stride = aligned_stride(w);
        let mut src = vec![0u8; src_stride * h as usize];
        pixel_at(&mut src, src_stride, 64, 1, [11, 22, 33, 0]);
        let mut prev = vec![0u8; dst_stride * h as usize];
        assert!(!copy_and_diff_xrgb(&src, src_stride, None, &mut prev, w, h, dst_stride).is_empty());

        let mut dst = vec![0xEEu8; dst_stride * h as usize];
        assert!(copy_and_diff_xrgb(&src, src_stride, Some(&prev), &mut dst, w, h, dst_stride).is_empty());
        assert!(dst.iter().all(|&b| b == 0xEE));

        pixel_at(&mut src, src_stride, 64, 2, [44, 55, 66, 0]);
        let damage = copy_and_diff_xrgb(&src, src_stride, Some(&prev), &mut dst, w, h, dst_stride);
        assert_eq!(damage.as_slice(), &[Rect { x: 64, y: 2, width: 1, height: 1 }]);
        assert_eq!(&dst[2 * dst_stride + 64 * 4..2 * dst_stride + 64 * 4 + 4], &[44, 55, 66, 0]);
    }

    #[test]
    fn mmap_pool_allocates_zeroed_shared_memory() {
        let mut pool = MmapPool::new(4096).expect("memfd allocation");
        assert_eq!(pool.len(), 4096);
        assert!(pool.as_slice().iter().all(|&b| b == 0));
        pool.as_mut_slice()[123] = 0xAB;
        assert_eq!(pool.as_slice()[123], 0xAB);
    }

    #[test]
    fn double_buffered_mmap_slots_are_both_64_byte_aligned() {
        for (w, h) in [(1u32, 1u32), (17, 9), (65, 65), (1280, 720), (1366, 768), (1920, 1080)] {
            let stride = aligned_stride(w);
            let slot_bytes = stride * h as usize;
            let mut pool = MmapPool::new(slot_bytes * 2).expect("memfd allocation");
            let (slot0, slot1) = pool.as_mut_slice().split_at_mut(slot_bytes);
            assert_eq!(stride % 64, 0, "stride alignment for {w}x{h}");
            assert_eq!(slot_bytes % 64, 0, "slot_bytes alignment for {w}x{h}");
            assert_eq!(slot0.as_ptr() as usize % 64, 0, "slot 0 ptr alignment for {w}x{h}");
            assert_eq!(slot1.as_ptr() as usize % 64, 0, "slot 1 ptr alignment for {w}x{h}");
            assert_eq!(slot0.len(), slot_bytes);
            assert_eq!(slot1.len(), slot_bytes);
        }
    }

    #[test]
    fn full_strip_reverse_scan_preserves_exact_strip_bounds() {
        // Every column in strip 0 (rows 0..64) differs at row 5, and row 40 also differs,
        // while rows 41..64 match: reverse-scan must stop at exact y=40.
        let (w, h) = (192, 128);
        let stride = aligned_stride(w);
        let a = vec![0u8; stride * h as usize];
        let mut b = a.clone();
        for tx in 0..3u32 {
            pixel_at(&mut b, stride, tx * 64 + 7, 5, [1, 2, 3, 255]);
        }
        pixel_at(&mut b, stride, 130, 40, [4, 5, 6, 255]);
        // Strip 1: all columns differ at row 64 and nothing differs in 65..128 -> height must be 1.
        for tx in 0..3u32 {
            pixel_at(&mut b, stride, tx * 64, 64, [9, 8, 7, 255]);
        }
        let damage = diff_xrgb(&a, &b, w, h, stride);
        assert_eq!(
            damage.as_slice(),
            &[Rect { x: 0, y: 5, width: 192, height: 36 }, Rect { x: 0, y: 64, width: 192, height: 1 }]
        );
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn avx2_diff_and_spans_equal_match_scalar_bit_for_bit() {
        if !std::is_x86_feature_detected!("avx2") {
            return;
        }
        // Exhaustively test every byte position (including alpha-only diffs) across edge pixel counts.
        for pixels in [0usize, 1, 3, 4, 7, 8, 15, 16, 31, 32, 33, 63, 64, 65, 97, 128] {
            let len = pixels * 4;
            let a: Vec<u8> = (0..len).map(|i| ((i * 29 + 11) & 0xff) as u8).collect();
            let mut b = a.clone();
            // Flip all alpha bytes: both scalar and AVX2 must treat them as equal.
            for px in b.as_chunks_mut::<4>().0 {
                px[3] ^= 0xFF;
            }
            // SAFETY: checked `is_x86_feature_detected!("avx2")` above.
            let eq_avx2 = unsafe { spans_equal_rgb_avx2(&a, &b) };
            assert_eq!(eq_avx2, spans_equal_rgb_scalar(&a, &b));
            assert!(eq_avx2);
            if pixels == 64 {
                let a256: &[u8; 256] = a.as_slice().try_into().unwrap();
                let b256: &[u8; 256] = b.as_slice().try_into().unwrap();
                // SAFETY: checked `is_x86_feature_detected!("avx2")` above.
                assert!(unsafe { tile_equal_rgb_256_avx2(a256, b256) });
            }
            // Flip each RGB byte individually at boundary positions.
            for byte_idx in (0..len).filter(|i| i % 4 != 3) {
                if pixels > 33 && byte_idx > 16 && byte_idx + 16 < len && byte_idx % 13 != 0 {
                    continue;
                }
                b[byte_idx] ^= 0x01;
                let s = spans_equal_rgb_scalar(&a, &b);
                // SAFETY: checked `is_x86_feature_detected!("avx2")` above.
                let v = unsafe { spans_equal_rgb_avx2(&a, &b) };
                assert_eq!(v, s, "pixels={pixels} byte_idx={byte_idx}");
                assert!(!v);
                if pixels == 64 {
                    let a256: &[u8; 256] = a.as_slice().try_into().unwrap();
                    let b256: &[u8; 256] = b.as_slice().try_into().unwrap();
                    // SAFETY: checked `is_x86_feature_detected!("avx2")` above.
                    assert!(!unsafe { tile_equal_rgb_256_avx2(a256, b256) });
                }
                b[byte_idx] ^= 0x01;
            }
        }

        // Compare full `diff_xrgb_from_avx2` vs `diff_xrgb_from_scalar` across widths, start_y, and patterns.
        for (w, h) in [(1u32, 1u32), (17, 65), (64, 64), (65, 130), (192, 129), (300, 140)] {
            let stride = aligned_stride(w);
            let a: Vec<u8> = (0..stride * h as usize).map(|i| ((i * 31 + 7) & 0xff) as u8).collect();
            for pattern in 0..4u32 {
                let mut b = a.clone();
                // Alpha noise everywhere must produce identical empty/partial rects.
                for y in 0..h {
                    for x in 0..w {
                        b[y as usize * stride + x as usize * 4 + 3] ^= 0xA5;
                    }
                }
                match pattern {
                    0 => {} // identical RGB
                    1 => pixel_at(&mut b, stride, w - 1, h - 1, [1, 2, 3, 0]),
                    2 => {
                        // Partial strip + full strip
                        pixel_at(&mut b, stride, 0, 0, [9, 9, 9, 0]);
                        for tx in 0..w.div_ceil(TILE) {
                            let x = (tx * TILE).min(w - 1);
                            pixel_at(&mut b, stride, x, (h / 2).min(h - 1), [5, 6, 7, 0]);
                        }
                    }
                    _ => {
                        // Sparse multi-tile motion
                        for i in 0..10u32 {
                            pixel_at(&mut b, stride, (i * 37) % w, (i * 19) % h, [i as u8, 42, 99, 0]);
                        }
                    }
                }
                for start_y in [0, h / 2, h.saturating_sub(1)] {
                    let want = diff_xrgb_from_scalar(&a, &b, w, h, stride, start_y);
                    // SAFETY: checked `is_x86_feature_detected!("avx2")` above.
                    let got = unsafe { diff_xrgb_from_avx2(&a, &b, w, h, stride, start_y) };
                    assert_eq!(got, want, "w={w} h={h} pattern={pattern} start_y={start_y}");
                }
            }
        }
    }
}
