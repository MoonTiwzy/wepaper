//! Render targets and the pool effect chains borrow them from.

use std::cmp::Reverse;

use glow::HasContext;

use super::{Gl, GpuError, MemoryClass, Texture, TextureFormat};

/// Common render-target side buckets. Effect chains quantise down to one of these
/// so layers with slightly different authored sizes share pooled targets.
const BUCKETS: &[u32] = &[32, 64, 96, 128, 192, 256, 384, 512, 720, 1080, 1280, 1440, 1920, 2160, 2560, 3840];

/// Clamps `pixels` to `1..=max_side.max(1)` and rounds down to a shared pool bucket
/// (keeping tiny sizes `<= 32` exact).
pub fn bucket_side(pixels: u32, max_side: u32) -> u32 {
    let clamped = pixels.clamp(1, max_side.max(1));
    if clamped <= BUCKETS[0] {
        return clamped;
    }
    let last = *BUCKETS.last().expect("non-empty bucket table");
    if clamped > last {
        return ((clamped / 512) * 512).max(last);
    }
    match BUCKETS.binary_search(&clamped) {
        Ok(i) => BUCKETS[i],
        Err(i) => BUCKETS[i - 1],
    }
}

/// A texture that can be drawn into.
pub struct Target {
    gl: Gl,
    framebuffer: glow::Framebuffer,
    /// What was drawn.
    pub texture: Texture,
    /// How near what was drawn is, for a target a 3D scene is drawn in.
    depth: Option<glow::Renderbuffer>,
    class: MemoryClass,
    /// The frame it was last given back in; the pool trims by it.
    idle_since: u64,
}

impl Target {
    /// A target of the given size.
    pub fn new(gl: &Gl, width: u32, height: u32, format: TextureFormat) -> Result<Self, GpuError> {
        Self::make(gl, width, height, format, Kind::Plain, MemoryClass::Targets)
    }

    /// A target of the given size counted under `class` (for example [`MemoryClass::Video`]).
    pub fn new_in_class(
        gl: &Gl,
        width: u32,
        height: u32,
        format: TextureFormat,
        class: MemoryClass,
    ) -> Result<Self, GpuError> {
        Self::make(gl, width, height, format, Kind::Plain, class)
    }

    /// A target of the given size with a depth buffer: what a 3D scene is drawn in.
    pub fn with_depth(gl: &Gl, width: u32, height: u32, format: TextureFormat) -> Result<Self, GpuError> {
        Self::make(gl, width, height, format, Kind::Depth, MemoryClass::Targets)
    }

    fn make(
        gl: &Gl,
        width: u32,
        height: u32,
        format: TextureFormat,
        kind: Kind,
        class: MemoryClass,
    ) -> Result<Self, GpuError> {
        let levels = if kind == Kind::Mipmapped { u32::MAX } else { 1 };
        let texture = Texture::empty_levels(gl, format, width, height, class, levels)?;
        if kind == Kind::Mipmapped {
            // Reflections sample across mip levels via `textureLod(roughness)`; keep smooth interpolation.
            texture.set_trilinear();
        }
        let depth = kind == Kind::Depth;
        // SAFETY: the context is current; the texture and the renderbuffer attached are
        // alive for as long as this target.
        let (framebuffer, depth) = unsafe {
            let framebuffer = gl.raw().create_framebuffer().map_err(GpuError)?;
            gl.bind_framebuffer(Some(framebuffer), (width, height));
            gl.raw().framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(texture.raw()),
                0,
            );
            let depth = if depth {
                let buffer = gl.raw().create_renderbuffer().map_err(GpuError)?;
                gl.raw().bind_renderbuffer(glow::RENDERBUFFER, Some(buffer));
                gl.raw().renderbuffer_storage(
                    glow::RENDERBUFFER,
                    glow::DEPTH_COMPONENT24,
                    width as i32,
                    height as i32,
                );
                gl.raw().framebuffer_renderbuffer(
                    glow::FRAMEBUFFER,
                    glow::DEPTH_ATTACHMENT,
                    glow::RENDERBUFFER,
                    Some(buffer),
                );
                Some(buffer)
            } else {
                None
            };
            if gl.raw().check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
                gl.raw().delete_framebuffer(framebuffer);
                if let Some(buffer) = depth {
                    gl.raw().delete_renderbuffer(buffer);
                }
                gl.surface_changed();
                return Err(GpuError(format!("a {width}x{height} render target is not usable on this GPU")));
            }
            (framebuffer, depth)
        };
        if depth.is_some() {
            gl.account(class, Self::depth_bytes(width, height) as i64);
        }
        Ok(Self { gl: gl.clone(), framebuffer, texture, depth, class, idle_since: 0 })
    }

    /// What a depth buffer of this size takes: 24 bits of depth, stored in four bytes.
    fn depth_bytes(width: u32, height: u32) -> u64 {
        u64::from(width) * u64::from(height) * 4
    }

    /// Total video memory owned by this target (colour texture plus any depth buffer).
    pub fn bytes(&self) -> u64 {
        self.texture.bytes()
            + if self.depth.is_some() { Self::depth_bytes(self.width(), self.height()) } else { 0 }
    }

    /// Whether the target has a depth buffer.
    pub fn has_depth(&self) -> bool {
        self.depth.is_some()
    }

    /// How many levels its picture has: more than one for a mipmapped target.
    pub fn levels(&self) -> u32 {
        self.texture.levels
    }

    /// Makes the smaller levels of a mipmapped target from what was drawn into the largest.
    pub fn generate_mipmaps(&self) {
        self.gl.bind_texture(15, self.texture.raw());
        // SAFETY: the texture is alive and bound; its levels were allocated with it.
        unsafe { self.gl.raw().generate_mipmap(glow::TEXTURE_2D) };
    }

    fn kind(&self) -> Kind {
        match (self.depth.is_some(), self.levels() > 1) {
            (true, _) => Kind::Depth,
            (false, true) => Kind::Mipmapped,
            (false, false) => Kind::Plain,
        }
    }

    /// Directs drawing at this target.
    pub fn bind(&self) {
        self.gl.bind_framebuffer(Some(self.framebuffer), (self.texture.width, self.texture.height));
    }

    /// Fills the target with `color`.
    pub fn clear(&self, color: [f32; 4]) {
        self.bind();
        self.gl.set_scissor(None);
        // SAFETY: plain state and a clear on the framebuffer bound above.
        unsafe {
            self.gl.raw().clear_color(color[0], color[1], color[2], color[3]);
            self.gl.raw().clear(glow::COLOR_BUFFER_BIT);
        }
    }

    /// Width in pixels.
    pub fn width(&self) -> u32 {
        self.texture.width
    }

    /// Height in pixels.
    pub fn height(&self) -> u32 {
        self.texture.height
    }

    /// The GL framebuffer.
    pub fn framebuffer(&self) -> glow::Framebuffer {
        self.framebuffer
    }

    /// Copies this target's picture onto `to`, scaled to fit it.
    pub fn copy_to(&self, to: &Target) {
        self.blit(Some(to.framebuffer), (to.width(), to.height()));
    }

    /// Copies this target's picture onto `framebuffer` (`None`: the current surface) of `size`.
    pub fn blit(&self, framebuffer: Option<glow::Framebuffer>, size: (u32, u32)) {
        self.gl.copy_framebuffer(Some(self.framebuffer), (self.width(), self.height()), framebuffer, size);
    }

    /// Reads the picture back: RGBA, rows top to bottom as drawn with `y` up.
    pub fn read_rgba(&self) -> Vec<u8> {
        let (width, height) = (self.width() as usize, self.height() as usize);
        let mut pixels = vec![0u8; width * height * 4];
        self.bind();
        self.gl.pack_alignment(4);
        // SAFETY: the buffer holds width * height RGBA pixels, 4-byte aligned.
        unsafe {
            self.gl.raw().read_pixels(
                0,
                0,
                width as i32,
                height as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut pixels)),
            );
        }
        // GL's first row is the bottom one.
        let row = width * 4;
        for y in 0..height / 2 {
            let (top, bottom) = pixels.split_at_mut((height - 1 - y) * row);
            top[y * row..(y + 1) * row].swap_with_slice(&mut bottom[..row]);
        }
        pixels
    }

    /// Reads the picture directly into `dst` as raw bottom-up `BGRA` pixels (`width * height * 4` bytes).
    ///
    /// Panics if `dst` is smaller than `width * height * 4`.
    pub fn read_bgra_into(&self, dst: &mut [u8]) {
        let (width, height) = (self.width() as usize, self.height() as usize);
        let needed = width * height * 4;
        assert!(dst.len() >= needed, "read_bgra_into buffer too small: {} bytes, {needed} needed", dst.len());
        self.bind();
        self.gl.pack_alignment(4);
        // SAFETY: the framebuffer is bound and `dst` holds at least `width * height` 4-byte BGRA pixels.
        unsafe {
            self.gl.raw().read_pixels(
                0,
                0,
                width as i32,
                height as i32,
                glow::BGRA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut dst[..needed])),
            );
        }
    }

    /// Reads the picture as top-down tightly packed `RGB` (`width * height * 3` bytes) into `rgb_out`,
    /// reusing `rgba_scratch` for the 4-byte aligned GPU readback.
    pub fn read_rgb_into(&self, rgba_scratch: &mut Vec<u8>, rgb_out: &mut Vec<u8>) {
        let (width, height) = (self.width() as usize, self.height() as usize);
        if width == 0 || height == 0 {
            rgb_out.clear();
            return;
        }
        let rgba_len = width * height * 4;
        rgba_scratch.resize(rgba_len, 0);
        self.bind();
        self.gl.pack_alignment(4);
        // SAFETY: the framebuffer is bound and `rgba_scratch` holds `width * height` RGBA pixels.
        unsafe {
            self.gl.raw().read_pixels(
                0,
                0,
                width as i32,
                height as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut rgba_scratch[..rgba_len])),
            );
        }
        pack_rgba_bottom_up_to_rgb(&rgba_scratch[..rgba_len], width, height, rgb_out);
    }
}

/// Converts bottom-up tightly packed RGBA rows into top-down tightly packed RGB in `rgb_out`.
fn pack_rgba_bottom_up_to_rgb(rgba: &[u8], width: usize, height: usize, rgb_out: &mut Vec<u8>) {
    let row_rgba = width * 4;
    let row_rgb = width * 3;
    rgb_out.resize(height * row_rgb, 0);
    #[cfg(target_arch = "x86_64")]
    let use_avx2 = is_x86_feature_detected!("avx2");
    for (src_row, dst_row) in rgba.chunks_exact(row_rgba).rev().zip(rgb_out.chunks_exact_mut(row_rgb)) {
        #[cfg(target_arch = "x86_64")]
        if use_avx2 {
            // SAFETY: runtime `is_x86_feature_detected!("avx2")` succeeded above;
            // `src_row.len() == width * 4` and `dst_row.len() == width * 3`.
            unsafe { pack_rgba_to_rgb_row_avx2(src_row, dst_row) };
            continue;
        }
        pack_rgba_to_rgb_row_scalar(src_row, dst_row);
    }
}

fn pack_rgba_to_rgb_row_scalar(src: &[u8], dst: &mut [u8]) {
    for (px, out) in src.as_chunks::<4>().0.iter().zip(dst.as_chunks_mut::<3>().0.iter_mut()) {
        out.copy_from_slice(&px[..3]);
    }
}

/// Strips every 4th (alpha) byte from `src` (`width * 4` bytes) into `dst` (`width * 3` bytes)
/// using AVX2 `vpshufb`, 8 pixels (32B -> 24B) per iteration with exact 16B + 8B stores.
///
/// # Safety
/// Caller must ensure AVX2 is supported on the current CPU and `src.len() / 4 == dst.len() / 3`.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn pack_rgba_to_rgb_row_avx2(src: &[u8], dst: &mut [u8]) {
    use std::arch::x86_64::{
        _mm_or_si128, _mm_slli_si128, _mm_srli_si128, _mm_storel_epi64, _mm_storeu_si128,
        _mm256_castsi256_si128, _mm256_extracti128_si256, _mm256_loadu_si256, _mm256_setr_epi8,
        _mm256_shuffle_epi8,
    };
    let pixels = src.len() / 4;
    debug_assert_eq!(dst.len(), pixels * 3);
    let shuf = _mm256_setr_epi8(
        0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14, -1, -1, -1, -1, 0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14, -1,
        -1, -1, -1,
    );
    let chunks = pixels / 8;
    let src_ptr = src.as_ptr();
    let dst_ptr = dst.as_mut_ptr();
    for i in 0..chunks {
        // SAFETY: `i < pixels / 8` guarantees `i * 32 + 32 <= src.len()` and `i * 24 + 24 <= dst.len()`.
        // Writes strictly 16 + 8 = 24 bytes with zero over-read or over-write.
        unsafe {
            let v = _mm256_loadu_si256(src_ptr.add(i * 32).cast());
            let packed = _mm256_shuffle_epi8(v, shuf);
            let lo = _mm256_castsi256_si128(packed);
            let hi = _mm256_extracti128_si256::<1>(packed);
            let out0 = _mm_or_si128(lo, _mm_slli_si128::<12>(hi));
            let out1 = _mm_srli_si128::<4>(hi);
            let out = dst_ptr.add(i * 24);
            _mm_storeu_si128(out.cast(), out0);
            _mm_storel_epi64(out.add(16).cast(), out1);
        }
    }
    let done = chunks * 8;
    if done < pixels {
        pack_rgba_to_rgb_row_scalar(&src[done * 4..], &mut dst[done * 3..]);
    }
}

impl Drop for Target {
    fn drop(&mut self) {
        self.gl.surface_changed();
        // SAFETY: the framebuffer and renderbuffer belong to the process's one context, current on this thread.
        unsafe {
            self.gl.raw().delete_framebuffer(self.framebuffer);
            if let Some(depth) = self.depth {
                self.gl.raw().delete_renderbuffer(depth);
                self.gl.account(
                    self.class,
                    -(Self::depth_bytes(self.texture.width, self.texture.height) as i64),
                );
            }
        }
    }
}

/// What a target has besides its picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Plain,
    /// A depth buffer.
    Depth,
    /// Every smaller level of its picture.
    Mipmapped,
}

/// Targets handed out for the length of a layer's effect chain and taken back.
///
/// A layer needs its buffers only while its chain runs, so the layers of a frame can
/// take turns on the same few. What the pool holds is bounded by the deepest chain,
/// not by how many layers there are.
pub struct TargetPool {
    gl: Gl,
    free: Vec<Target>,
    frame: u64,
    lent: usize,
    /// The most targets that were out at once since the pool was made.
    pub peak_lent: usize,
}

/// A returned target nobody asked for in this many frames is freed.
const KEEP_FRAMES: u64 = 30;

/// Maximum idle video memory kept warm in the pool between frames (32 MiB).
const MAX_IDLE_BYTES: u64 = 32 << 20;

impl TargetPool {
    /// An empty pool.
    pub fn new(gl: &Gl) -> Self {
        Self { gl: gl.clone(), free: Vec::new(), frame: 0, lent: 0, peak_lent: 0 }
    }

    /// A target of exactly this size and format, reused if one is free.
    pub fn take(&mut self, width: u32, height: u32, format: TextureFormat) -> Result<Target, GpuError> {
        self.lend(width, height, format, Kind::Plain)
    }

    /// A target whose sides are clamped to `max_side` and rounded down via [`bucket_side`].
    pub fn take_bucketed(
        &mut self,
        width: u32,
        height: u32,
        max_side: u32,
        format: TextureFormat,
    ) -> Result<Target, GpuError> {
        let width = bucket_side(width, max_side);
        let height = bucket_side(height, max_side);
        self.lend(width, height, format, Kind::Plain)
    }

    /// The same with every smaller level of its picture.
    pub fn take_mipmapped(
        &mut self,
        width: u32,
        height: u32,
        format: TextureFormat,
    ) -> Result<Target, GpuError> {
        self.lend(width, height, format, Kind::Mipmapped)
    }

    /// The same with a depth buffer.
    pub fn take_with_depth(
        &mut self,
        width: u32,
        height: u32,
        format: TextureFormat,
    ) -> Result<Target, GpuError> {
        self.lend(width, height, format, Kind::Depth)
    }

    fn lend(
        &mut self,
        width: u32,
        height: u32,
        format: TextureFormat,
        kind: Kind,
    ) -> Result<Target, GpuError> {
        let fits = |t: &Target| {
            t.width() == width && t.height() == height && t.texture.format == format && t.kind() == kind
        };
        let target = match self.free.iter().position(fits) {
            Some(index) => self.free.swap_remove(index),
            None => Target::make(&self.gl, width, height, format, kind, MemoryClass::Targets)?,
        };
        self.lent += 1;
        self.peak_lent = self.peak_lent.max(self.lent);
        Ok(target)
    }

    /// Takes a target back for others to use.
    pub fn give(&mut self, mut target: Target) {
        target.texture.set_repeat(false);
        target.idle_since = self.frame;
        self.lent = self.lent.saturating_sub(1);
        self.free.push(target);
    }

    /// Marks the end of a frame and frees targets that sat unused for a while or
    /// push idle pool memory over the budget.
    pub fn end_frame(&mut self) {
        self.frame += 1;
        let frame = self.frame;
        self.free.retain(|t| frame - t.idle_since < KEEP_FRAMES);
        while self.idle_bytes() > MAX_IDLE_BYTES {
            let Some((index, _)) =
                self.free.iter().enumerate().min_by_key(|(_, t)| (t.idle_since, Reverse(t.bytes())))
            else {
                break;
            };
            self.free.swap_remove(index);
        }
    }

    /// Frees every target that is not lent out.
    pub fn trim(&mut self) {
        self.free.clear();
    }

    /// How many targets sit in the pool unused.
    pub fn idle(&self) -> usize {
        self.free.len()
    }

    /// Total video memory held by targets currently sitting unused in the pool.
    pub fn idle_bytes(&self) -> u64 {
        self.free.iter().map(Target::bytes).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::{BUCKETS, bucket_side, pack_rgba_bottom_up_to_rgb, pack_rgba_to_rgb_row_scalar};

    #[test]
    fn bucket_side_hits_standard_resolutions_and_caps() {
        for &exact in BUCKETS {
            assert_eq!(bucket_side(exact, 8192), exact);
        }
        assert_eq!(bucket_side(0, 1920), 1);
        assert_eq!(bucket_side(17, 1920), 17);
        assert_eq!(bucket_side(32, 1920), 32);
        assert_eq!(bucket_side(33, 1920), 32);
        assert_eq!(bucket_side(2500, 2560), 2160);
        assert_eq!(bucket_side(3840, 1440), 1440);
        assert_eq!(bucket_side(3900, 8192), 3840);
        assert_eq!(bucket_side(4096, 8192), 4096);
        assert_eq!(bucket_side(4500, 8192), 4096);
    }

    #[test]
    fn bucket_side_is_monotonic_and_bounded() {
        let mut prev = 0;
        for pixels in 1..=5000 {
            let bucket = bucket_side(pixels, 4096);
            assert!(bucket >= prev, "non-monotonic at {pixels}: {bucket} < {prev}");
            assert!(bucket <= pixels);
            assert!(bucket <= 4096);
            prev = bucket;
        }
    }

    #[test]
    fn pack_rgba_bottom_up_to_rgb_matches_scalar_across_widths() {
        for &width in &[1usize, 2, 3, 4, 7, 8, 9, 15, 16, 17, 31, 32, 33, 65, 480] {
            let height = 3;
            let src: Vec<u8> = (0..width * height * 4).map(|i| ((i * 73 + 19) & 0xFF) as u8).collect();
            let mut expected = vec![0u8; width * height * 3];
            for (s, d) in src.chunks_exact(width * 4).rev().zip(expected.chunks_exact_mut(width * 3)) {
                pack_rgba_to_rgb_row_scalar(s, d);
            }
            let mut actual = vec![0xAAu8; 17];
            pack_rgba_bottom_up_to_rgb(&src, width, height, &mut actual);
            assert_eq!(actual, expected, "mismatch at width={width}");
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn pack_rgba_to_rgb_avx2_bit_exact_with_scalar() {
        if !is_x86_feature_detected!("avx2") {
            return;
        }
        for width in 0..=131usize {
            let src: Vec<u8> = (0..width * 4).map(|i| ((i * 131 + 7) & 0xFF) as u8).collect();
            let mut scalar = vec![0x5Au8; width * 3];
            let mut simd = vec![0xA5u8; width * 3];
            pack_rgba_to_rgb_row_scalar(&src, &mut scalar);
            // SAFETY: AVX2 support was checked right above and slice lengths match `width`.
            unsafe { super::pack_rgba_to_rgb_row_avx2(&src, &mut simd) };
            assert_eq!(simd, scalar, "AVX2 mismatch at width={width}");
        }
    }
}
