//! Textures.

use std::cell::Cell;

use glow::HasContext;

use super::dmabuf::{DmaBufDesc, is_opaque_fourcc, validate_dmabuf_desc};
use super::egl::EglImageHandle;
use super::{Gl, GpuError, MemoryClass};

const COMPRESSED_RGB_S3TC_DXT1: u32 = 0x83F0;
const COMPRESSED_RGBA_S3TC_DXT1: u32 = 0x83F1;
const COMPRESSED_RGBA_S3TC_DXT3: u32 = 0x83F2;
const COMPRESSED_RGBA_S3TC_DXT5: u32 = 0x83F3;

/// How a texture's pixels are stored on the GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextureFormat {
    /// Four bytes a pixel.
    Rgba8,
    /// Two bytes a pixel.
    Rg8,
    /// One byte a pixel.
    R8,
    /// BC1, compressed 8:1.
    Dxt1,
    /// BC2, compressed 4:1.
    Dxt3,
    /// BC3, compressed 4:1.
    Dxt5,
    /// BC4 / RGTC1 (single-channel red), compressed 2:1 vs R8 (OpenGL 3.0 core).
    Rgtc1,
    /// BC5 / RGTC2 (two-channel red+green), compressed 2:1 vs RG8 (OpenGL 3.0 core).
    Rgtc2,
    /// Four half floats a pixel: for buffers that hold more than 0..1.
    Rgba16F,
    /// Packed RGB float (11/11/10 bits), four bytes a pixel, no alpha.
    R11fG11fB10f,
}

impl TextureFormat {
    /// How many bytes a level of this size takes.
    pub fn level_size(self, width: u32, height: u32) -> u64 {
        let (w, h) = (u64::from(width), u64::from(height));
        let blocks = w.div_ceil(4).max(1) * h.div_ceil(4).max(1);
        match self {
            TextureFormat::Rgba8 => w * h * 4,
            TextureFormat::Rg8 => w * h * 2,
            TextureFormat::R8 => w * h,
            TextureFormat::Dxt1 | TextureFormat::Rgtc1 => blocks * 8,
            TextureFormat::Dxt3 | TextureFormat::Dxt5 | TextureFormat::Rgtc2 => blocks * 16,
            TextureFormat::Rgba16F => w * h * 8,
            TextureFormat::R11fG11fB10f => w * h * 4,
        }
    }

    /// (internal format, upload format, upload type); compressed formats have only the first.
    fn gl(self) -> (u32, u32, u32) {
        match self {
            TextureFormat::Rgba8 => (glow::RGBA8, glow::RGBA, glow::UNSIGNED_BYTE),
            TextureFormat::Rg8 => (glow::RG8, glow::RG, glow::UNSIGNED_BYTE),
            TextureFormat::R8 => (glow::R8, glow::RED, glow::UNSIGNED_BYTE),
            TextureFormat::Dxt1 => (COMPRESSED_RGBA_S3TC_DXT1, 0, 0),
            TextureFormat::Dxt3 => (COMPRESSED_RGBA_S3TC_DXT3, 0, 0),
            TextureFormat::Dxt5 => (COMPRESSED_RGBA_S3TC_DXT5, 0, 0),
            TextureFormat::Rgtc1 => (glow::COMPRESSED_RED_RGTC1, 0, 0),
            TextureFormat::Rgtc2 => (glow::COMPRESSED_RG_RGTC2, 0, 0),
            TextureFormat::Rgba16F => (glow::RGBA16F, glow::RGBA, glow::HALF_FLOAT),
            TextureFormat::R11fG11fB10f => {
                (glow::R11F_G11F_B10F, glow::RGB, glow::UNSIGNED_INT_10F_11F_11F_REV)
            }
        }
    }

    fn is_s3tc(self) -> bool {
        matches!(self, TextureFormat::Dxt1 | TextureFormat::Dxt3 | TextureFormat::Dxt5)
    }

    fn compressed(self) -> bool {
        matches!(
            self,
            TextureFormat::Dxt1
                | TextureFormat::Dxt3
                | TextureFormat::Dxt5
                | TextureFormat::Rgtc1
                | TextureFormat::Rgtc2
        )
    }
}

/// How a texture is sampled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Sampling {
    /// Do not repeat past the edges.
    pub clamp: bool,
    /// Do not filter between pixels.
    pub nearest: bool,
}

/// A texture being uploaded one mipmap level at a time.
///
/// Streaming levels lets callers release each decoded mip before decoding the next
/// instead of keeping the whole mip chain resident in RAM. If dropped before
/// [`finish`](Self::finish), the unfinished GL texture is deleted automatically.
pub struct TextureUpload {
    gl: Gl,
    raw: Option<glow::Texture>,
    width: u32,
    height: u32,
    format: TextureFormat,
    internal: u32,
    /// Uncompressed source pixel format when asking the driver to compress online.
    online_upload: Option<TextureFormat>,
    bytes: u64,
    levels: u32,
    max_level: u32,
}

impl TextureUpload {
    /// Uploads one mipmap `level` of size `width`x`height`.
    pub fn level(&mut self, level: u32, width: u32, height: u32, pixels: &[u8]) -> Result<(), GpuError> {
        if width == 0 || height == 0 {
            return Err(GpuError(format!("texture level {level} has zero size ({width}x{height})")));
        }
        let raw = self.raw.expect("texture upload already finished");
        let needed = match self.online_upload {
            Some(src_format) => src_format.level_size(width, height),
            None => self.format.level_size(width, height),
        };
        if (pixels.len() as u64) < needed {
            return Err(GpuError(format!(
                "texture level {level} holds {} bytes, {needed} needed",
                pixels.len()
            )));
        }
        let pixels = &pixels[..needed as usize];
        self.gl.bind_texture(15, raw);
        let level_bytes = if let Some(src_format) = self.online_upload {
            let (_, upload, kind) = src_format.gl();
            self.gl.tight_rows();
            // SAFETY: context is current, `raw` is bound on unit 15, rows are tight,
            // and `pixels` holds a full uncompressed `src_format` level.
            unsafe {
                self.gl.raw().tex_image_2d(
                    glow::TEXTURE_2D,
                    level as i32,
                    self.internal as i32,
                    width as i32,
                    height as i32,
                    0,
                    upload,
                    kind,
                    glow::PixelUnpackData::Slice(Some(pixels)),
                );
            }
            compressed_level_bytes(&self.gl, level, width, height, self.format, src_format)
        } else if self.format.compressed() {
            // SAFETY: context is current, `raw` is bound, and `pixels` holds the exact compressed byte count.
            unsafe {
                self.gl.raw().compressed_tex_image_2d(
                    glow::TEXTURE_2D,
                    level as i32,
                    self.internal as i32,
                    width as i32,
                    height as i32,
                    0,
                    pixels.len() as i32,
                    pixels,
                );
            }
            needed
        } else {
            let (_, upload, kind) = self.format.gl();
            self.gl.tight_rows();
            // SAFETY: context is current, `raw` is bound, rows are tight, and `pixels` holds the full level.
            unsafe {
                self.gl.raw().tex_image_2d(
                    glow::TEXTURE_2D,
                    level as i32,
                    self.internal as i32,
                    width as i32,
                    height as i32,
                    0,
                    upload,
                    kind,
                    glow::PixelUnpackData::Slice(Some(pixels)),
                );
            }
            needed
        };
        self.bytes += level_bytes;
        self.levels += 1;
        self.max_level = self.max_level.max(level);
        Ok(())
    }

    /// Completes the texture, sets sampling and optional channel swizzle, and accounts its video memory.
    pub fn finish(mut self, sampling: Sampling, swizzle: Option<[u32; 4]>) -> Result<Texture, GpuError> {
        if self.levels == 0 {
            return Err(GpuError("a texture needs at least one level".to_owned()));
        }
        let raw = self.raw.take().expect("texture upload already finished");
        self.gl.bind_texture(15, raw);
        // SAFETY: plain parameter change on the texture bound above.
        unsafe {
            self.gl.raw().tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, self.max_level as i32);
        }
        let texture = Texture {
            gl: self.gl.clone(),
            raw,
            width: self.width,
            height: self.height,
            format: self.format,
            bytes: self.bytes,
            class: MemoryClass::Textures,
            levels: self.levels,
            repeat: Cell::new(false),
            external: false,
            egl_image: None,
        };
        texture.set_sampling(sampling, self.levels > 1);
        if let Some(swizzle) = swizzle {
            texture.set_swizzle(swizzle);
        }
        self.gl.account(MemoryClass::Textures, self.bytes as i64);
        Ok(texture)
    }
}

impl Drop for TextureUpload {
    fn drop(&mut self) {
        if let Some(raw) = self.raw.take() {
            self.gl.forget_texture(raw);
            // SAFETY: the unfinished texture belongs to the current context.
            unsafe { self.gl.raw().delete_texture(raw) };
        }
    }
}

/// Queries the driver for the actual compressed byte size of `level` on the currently bound 2D texture.
fn compressed_level_bytes(
    gl: &Gl,
    level: u32,
    width: u32,
    height: u32,
    format: TextureFormat,
    uncompressed: TextureFormat,
) -> u64 {
    type GetTexLevelParameteriv = unsafe extern "system" fn(u32, i32, u32, *mut i32);
    let addr = gl.proc_address(c"glGetTexLevelParameteriv");
    if addr.is_null() {
        return format.level_size(width, height);
    }
    // SAFETY: `glGetTexLevelParameteriv` is a core OpenGL function with this signature
    // and the target texture is currently bound on `GL_TEXTURE_2D`.
    unsafe {
        let get_param: GetTexLevelParameteriv = std::mem::transmute(addr);
        let mut is_compressed = 0i32;
        get_param(glow::TEXTURE_2D, level as i32, glow::TEXTURE_COMPRESSED, &mut is_compressed);
        if is_compressed != 0 {
            let mut size = 0i32;
            get_param(glow::TEXTURE_2D, level as i32, glow::TEXTURE_COMPRESSED_IMAGE_SIZE, &mut size);
            if size > 0 {
                return size as u64;
            }
            return format.level_size(width, height);
        }
        uncompressed.level_size(width, height)
    }
}

/// A texture on the GPU. Deleted when dropped.
pub struct Texture {
    gl: Gl,
    raw: glow::Texture,
    /// Width of the largest level.
    pub width: u32,
    /// Height of the largest level.
    pub height: u32,
    /// Its storage format.
    pub format: TextureFormat,
    bytes: u64,
    class: MemoryClass,
    /// How many levels it has.
    pub levels: u32,
    /// Cached wrap mode (`true` = `GL_REPEAT`, `false` = `GL_CLAMP_TO_EDGE`).
    repeat: Cell<bool>,
    /// Externally backed (DMA-BUF / `EGLImage`) texture; rejects pixel overwrites.
    external: bool,
    /// Backing `EGLImage` handle, destroyed after `glDeleteTextures` in [`Drop`].
    egl_image: Option<EglImageHandle>,
}

impl Texture {
    fn start_upload(
        gl: &Gl,
        format: TextureFormat,
        internal: u32,
        online_upload: Option<TextureFormat>,
        width: u32,
        height: u32,
    ) -> Result<TextureUpload, GpuError> {
        let limit = gl.caps().max_texture_size;
        if width == 0 || height == 0 || width > limit || height > limit {
            return Err(GpuError(format!(
                "a {width}x{height} texture is outside what this GPU takes (up to {limit})"
            )));
        }
        // SAFETY: the context is current.
        let raw = unsafe { gl.raw().create_texture().map_err(GpuError)? };
        Ok(TextureUpload {
            gl: gl.clone(),
            raw: Some(raw),
            width,
            height,
            format,
            internal,
            online_upload,
            bytes: 0,
            levels: 0,
            max_level: 0,
        })
    }

    /// Starts uploading a texture one mipmap level at a time.
    pub fn begin_upload(
        gl: &Gl,
        format: TextureFormat,
        width: u32,
        height: u32,
    ) -> Result<TextureUpload, GpuError> {
        if format.is_s3tc() && !gl.caps().s3tc {
            return Err(GpuError("this GPU cannot use DXT-compressed textures".to_owned()));
        }
        let (internal, _, _) = format.gl();
        Self::start_upload(gl, format, internal, None, width, height)
    }

    /// Starts uploading RGBA8 mipmap levels to be compressed online by the driver into S3TC
    /// (`DXT1` when `opaque`, `DXT5` when translucent).
    pub fn begin_compressed_rgba_upload(
        gl: &Gl,
        width: u32,
        height: u32,
        opaque: bool,
    ) -> Result<TextureUpload, GpuError> {
        if !gl.caps().s3tc {
            return Err(GpuError("this GPU cannot use DXT-compressed textures".to_owned()));
        }
        let (format, internal) = if opaque {
            (TextureFormat::Dxt1, COMPRESSED_RGB_S3TC_DXT1)
        } else {
            (TextureFormat::Dxt5, COMPRESSED_RGBA_S3TC_DXT5)
        };
        Self::start_upload(gl, format, internal, Some(TextureFormat::Rgba8), width, height)
    }

    /// Starts uploading R8 mipmap levels to be compressed online into OpenGL 3.0 core `RGTC1` (BC4).
    pub fn begin_compressed_r8_upload(gl: &Gl, width: u32, height: u32) -> Result<TextureUpload, GpuError> {
        Self::start_upload(
            gl,
            TextureFormat::Rgtc1,
            glow::COMPRESSED_RED_RGTC1,
            Some(TextureFormat::R8),
            width,
            height,
        )
    }

    /// Starts uploading RG8 mipmap levels to be compressed online into OpenGL 3.0 core `RGTC2` (BC5).
    pub fn begin_compressed_rg8_upload(gl: &Gl, width: u32, height: u32) -> Result<TextureUpload, GpuError> {
        Self::start_upload(
            gl,
            TextureFormat::Rgtc2,
            glow::COMPRESSED_RG_RGTC2,
            Some(TextureFormat::Rg8),
            width,
            height,
        )
    }

    /// Uploads `levels` (width, height, pixels), largest first, as one texture.
    pub fn from_levels(
        gl: &Gl,
        format: TextureFormat,
        levels: &[(u32, u32, &[u8])],
        sampling: Sampling,
    ) -> Result<Self, GpuError> {
        Self::from_levels_swizzled(gl, format, levels, sampling, None)
    }

    /// Like [`from_levels`](Self::from_levels), with an optional `GL_TEXTURE_SWIZZLE_RGBA` mask.
    pub fn from_levels_swizzled(
        gl: &Gl,
        format: TextureFormat,
        levels: &[(u32, u32, &[u8])],
        sampling: Sampling,
        swizzle: Option<[u32; 4]>,
    ) -> Result<Self, GpuError> {
        let Some(&(width, height, _)) = levels.first() else {
            return Err(GpuError("a texture needs at least one level".to_owned()));
        };
        let mut upload = Self::begin_upload(gl, format, width, height)?;
        for (level, &(w, h, pixels)) in levels.iter().enumerate() {
            upload.level(level as u32, w, h, pixels)?;
        }
        upload.finish(sampling, swizzle)
    }

    /// Uploads RGBA8 `levels` and asks the driver to store them S3TC-compressed
    /// (`DXT1` when `opaque`, `DXT5` when translucent).
    pub fn from_rgba_compressed(
        gl: &Gl,
        levels: &[(u32, u32, &[u8])],
        sampling: Sampling,
        opaque: bool,
    ) -> Result<Self, GpuError> {
        let Some(&(width, height, _)) = levels.first() else {
            return Err(GpuError("a texture needs at least one level".to_owned()));
        };
        let mut upload = Self::begin_compressed_rgba_upload(gl, width, height, opaque)?;
        for (level, &(w, h, pixels)) in levels.iter().enumerate() {
            upload.level(level as u32, w, h, pixels)?;
        }
        upload.finish(sampling, None)
    }

    /// Uploads R8 `levels` and asks the driver to store them `RGTC1`-compressed (BC4),
    /// with an optional `GL_TEXTURE_SWIZZLE_RGBA` mask.
    pub fn from_r8_compressed(
        gl: &Gl,
        levels: &[(u32, u32, &[u8])],
        sampling: Sampling,
        swizzle: Option<[u32; 4]>,
    ) -> Result<Self, GpuError> {
        let Some(&(width, height, _)) = levels.first() else {
            return Err(GpuError("a texture needs at least one level".to_owned()));
        };
        let mut upload = Self::begin_compressed_r8_upload(gl, width, height)?;
        for (level, &(w, h, pixels)) in levels.iter().enumerate() {
            upload.level(level as u32, w, h, pixels)?;
        }
        upload.finish(sampling, swizzle)
    }

    /// Uploads RG8 `levels` and asks the driver to store them `RGTC2`-compressed (BC5),
    /// with an optional `GL_TEXTURE_SWIZZLE_RGBA` mask.
    pub fn from_rg8_compressed(
        gl: &Gl,
        levels: &[(u32, u32, &[u8])],
        sampling: Sampling,
        swizzle: Option<[u32; 4]>,
    ) -> Result<Self, GpuError> {
        let Some(&(width, height, _)) = levels.first() else {
            return Err(GpuError("a texture needs at least one level".to_owned()));
        };
        let mut upload = Self::begin_compressed_rg8_upload(gl, width, height)?;
        for (level, &(w, h, pixels)) in levels.iter().enumerate() {
            upload.level(level as u32, w, h, pixels)?;
        }
        upload.finish(sampling, swizzle)
    }

    /// A texture with storage and no contents, counted under `class`.
    pub fn empty(
        gl: &Gl,
        format: TextureFormat,
        width: u32,
        height: u32,
        class: MemoryClass,
    ) -> Result<Self, GpuError> {
        Self::empty_levels(gl, format, width, height, class, 1)
    }

    /// The same with `levels` levels, each half the size of the one before (and at
    /// least a pixel): what a picture sampled blurred by level is drawn into.
    pub fn empty_levels(
        gl: &Gl,
        format: TextureFormat,
        width: u32,
        height: u32,
        class: MemoryClass,
        levels: u32,
    ) -> Result<Self, GpuError> {
        let (internal, upload, kind) = format.gl();
        let levels = levels.clamp(1, 32 - width.max(height).max(1).leading_zeros());
        if format.compressed() || width == 0 || height == 0 || width.max(height) > gl.caps().max_texture_size
        {
            return Err(GpuError(format!("cannot make an empty {width}x{height} {format:?} texture")));
        }
        let mut bytes = 0;
        // SAFETY: the context is current; a null pixel pointer allocates without reading.
        let raw = unsafe {
            let raw = gl.raw().create_texture().map_err(GpuError)?;
            gl.bind_texture(15, raw);
            for level in 0..levels {
                let (w, h) = ((width >> level).max(1), (height >> level).max(1));
                gl.raw().tex_image_2d(
                    glow::TEXTURE_2D,
                    level as i32,
                    internal as i32,
                    w as i32,
                    h as i32,
                    0,
                    upload,
                    kind,
                    glow::PixelUnpackData::Slice(None),
                );
                bytes += format.level_size(w, h);
            }
            gl.raw().tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, levels as i32 - 1);
            raw
        };
        let texture = Self {
            gl: gl.clone(),
            raw,
            width,
            height,
            format,
            bytes,
            class,
            levels,
            repeat: Cell::new(false),
            external: false,
            egl_image: None,
        };
        texture.set_sampling(Sampling { clamp: true, nearest: false }, levels > 1);
        gl.account(class, bytes as i64);
        Ok(texture)
    }

    /// Imports a Linux DMA-BUF image as a zero-copy `GL_TEXTURE_2D` backed by an `EGLImage`.
    ///
    /// Configures mandatory 1-level completeness (`TEXTURE_MAX_LEVEL = 0`, `GL_LINEAR`,
    /// `GL_CLAMP_TO_EDGE`), forces opaque alpha swizzle (`[R, G, B, 1]`) for RGBX fourccs
    /// (`XR24`/`XB24`), marks the texture external (rejecting [`write`](Self::write) and
    /// [`write_bgra`](Self::write_bgra)), and leaves its GL byte count at `0` because the
    /// backing memory is accounted by the producer (for example Vulkan Video).
    pub fn from_dmabuf(gl: &Gl, desc: &DmaBufDesc) -> Result<Self, GpuError> {
        if !gl.caps().dmabuf_import {
            return Err(GpuError("this OpenGL context cannot import DMA-BUF textures".to_owned()));
        }
        validate_dmabuf_desc(desc, gl.caps().max_texture_size, gl.caps().dmabuf_modifiers)?;

        let egl_image = gl.create_dmabuf_image(desc)?;
        let raw = match bind_dmabuf_texture_2d(gl, egl_image) {
            Ok(raw) => raw,
            Err(err) => {
                gl.destroy_egl_image(egl_image);
                return Err(err);
            }
        };

        gl.bind_texture(15, raw);
        // SAFETY: `raw` is bound on `GL_TEXTURE_2D`; 1-level DMA-BUF textures require
        // `TEXTURE_MAX_LEVEL = 0` and non-mipmap filtering to be texture-complete.
        unsafe {
            gl.raw().tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, 0);
        }

        let texture = Self {
            gl: gl.clone(),
            raw,
            width: desc.width,
            height: desc.height,
            format: TextureFormat::Rgba8,
            bytes: 0,
            class: MemoryClass::Video,
            levels: 1,
            repeat: Cell::new(false),
            external: true,
            egl_image: Some(egl_image),
        };
        texture.set_sampling(Sampling { clamp: true, nearest: false }, false);
        if is_opaque_fourcc(desc.fourcc) {
            texture.set_swizzle([glow::RED, glow::GREEN, glow::BLUE, glow::ONE]);
        }
        Ok(texture)
    }

    /// Replaces the whole of level 0 with `pixels`.
    pub fn write(&self, pixels: &[u8]) -> Result<(), GpuError> {
        if self.external {
            return Err(GpuError("cannot write pixels into an externally backed texture".to_owned()));
        }
        let (_, upload, kind) = self.format.gl();
        if self.format.compressed() || (pixels.len() as u64) < self.format.level_size(self.width, self.height)
        {
            return Err(GpuError("pixel data does not match the texture".to_owned()));
        }
        self.gl.bind_texture(15, self.raw);
        self.gl.tight_rows();
        // SAFETY: the slice holds a full level, checked above.
        unsafe {
            self.gl.raw().tex_sub_image_2d(
                glow::TEXTURE_2D,
                0,
                0,
                0,
                self.width as i32,
                self.height as i32,
                upload,
                kind,
                glow::PixelUnpackData::Slice(Some(pixels)),
            );
        }
        Ok(())
    }

    /// Replaces level 0 of an `Rgba8` texture directly from `BGRA` pixels with row stride `stride_bytes`
    /// (pass `0` for tightly packed rows).
    pub fn write_bgra(&self, pixels: &[u8], stride_bytes: usize) -> Result<(), GpuError> {
        if self.external {
            return Err(GpuError("cannot write pixels into an externally backed texture".to_owned()));
        }
        if self.format != TextureFormat::Rgba8 {
            return Err(GpuError("BGRA upload requires an Rgba8 texture".to_owned()));
        }
        let row_bytes = (self.width as usize) * 4;
        let stride = if stride_bytes == 0 { row_bytes } else { stride_bytes };
        if stride < row_bytes || !stride.is_multiple_of(4) {
            return Err(GpuError(format!("invalid BGRA stride {stride} for row width {row_bytes} bytes")));
        }
        let needed = (self.height as usize - 1) * stride + row_bytes;
        if pixels.len() < needed {
            return Err(GpuError(format!("BGRA pixel buffer holds {} bytes, {needed} needed", pixels.len())));
        }
        let row_length = if stride == row_bytes { 0 } else { (stride / 4) as i32 };
        self.gl.bind_texture(15, self.raw);
        // SAFETY: `pixels` holds all `height` rows at `stride` bytes, and `UNPACK_ROW_LENGTH` is restored to 0.
        unsafe {
            let gl = self.gl.raw();
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
            if row_length != 0 {
                gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, row_length);
            }
            gl.tex_sub_image_2d(
                glow::TEXTURE_2D,
                0,
                0,
                0,
                self.width as i32,
                self.height as i32,
                glow::BGRA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(&pixels[..needed])),
            );
            if row_length != 0 {
                gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
            }
        }
        Ok(())
    }

    /// Sets `GL_TEXTURE_SWIZZLE_RGBA` (for example `[RED, RED, RED, ONE]` on an `R8` luminance texture).
    pub fn set_swizzle(&self, swizzle: [u32; 4]) {
        let values = swizzle.map(|channel| channel as i32);
        self.gl.bind_texture(15, self.raw);
        // SAFETY: plain parameter change on the texture bound above.
        unsafe {
            self.gl.raw().tex_parameter_i32_slice(glow::TEXTURE_2D, glow::TEXTURE_SWIZZLE_RGBA, &values);
        }
    }

    /// Forces trilinear mipmap filtering (`GL_LINEAR_MIPMAP_LINEAR`), even on software
    /// renderers where regular textures default to `GL_LINEAR_MIPMAP_NEAREST`.
    pub fn set_trilinear(&self) {
        self.gl.bind_texture(15, self.raw);
        // SAFETY: plain parameter change on the texture bound above.
        unsafe {
            self.gl.raw().tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::LINEAR_MIPMAP_LINEAR as i32,
            );
        }
    }

    /// Switches texture coordinate wrapping between `GL_REPEAT` (`true`) and `GL_CLAMP_TO_EDGE` (`false`).
    pub fn set_repeat(&self, repeat: bool) {
        if self.repeat.get() == repeat {
            return;
        }
        self.repeat.set(repeat);
        let wrap = if repeat { glow::REPEAT } else { glow::CLAMP_TO_EDGE } as i32;
        self.gl.bind_texture(15, self.raw);
        // SAFETY: plain parameter changes on the texture bound above.
        unsafe {
            let gl = self.gl.raw();
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, wrap);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, wrap);
        }
    }

    /// Changes how the texture is sampled.
    pub fn set_sampling(&self, sampling: Sampling, mipmaps: bool) {
        self.repeat.set(!sampling.clamp);
        let wrap = if sampling.clamp { glow::CLAMP_TO_EDGE } else { glow::REPEAT } as i32;
        let (min, mag) = match (sampling.nearest, mipmaps) {
            (true, _) => (glow::NEAREST, glow::NEAREST),
            (false, true) if self.gl.caps().software => (glow::LINEAR_MIPMAP_NEAREST, glow::LINEAR),
            (false, true) => (glow::LINEAR_MIPMAP_LINEAR, glow::LINEAR),
            (false, false) => (glow::LINEAR, glow::LINEAR),
        };
        self.gl.bind_texture(15, self.raw);
        // SAFETY: plain parameter changes on the texture bound above.
        unsafe {
            let gl = self.gl.raw();
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, wrap);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, wrap);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, min as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, mag as i32);
        }
    }

    /// The GL object.
    pub fn raw(&self) -> glow::Texture {
        self.raw
    }

    /// The video memory it takes.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Whether this texture is externally backed (imported from a DMA-BUF / `EGLImage`).
    pub fn is_external(&self) -> bool {
        self.external
    }
}

fn drain_gl_errors(gl: &Gl) {
    for _ in 0..16 {
        // SAFETY: `glGetError` has no preconditions on the current context.
        if unsafe { gl.raw().get_error() } == glow::NO_ERROR {
            break;
        }
    }
}

fn bind_dmabuf_texture_2d(gl: &Gl, egl_image: EglImageHandle) -> Result<glow::Texture, GpuError> {
    let try_bind = |use_oes: bool| -> Result<glow::Texture, (Option<u32>, GpuError)> {
        // SAFETY: the GL context is current on this thread.
        let raw = unsafe { gl.raw().create_texture() }.map_err(|e| (None, GpuError(e)))?;
        gl.bind_texture(15, raw);
        drain_gl_errors(gl);
        let call =
            if use_oes { gl.bind_egl_image_oes(egl_image) } else { gl.bind_egl_image_ext_storage(egl_image) };
        if let Err(err) = call {
            gl.forget_texture(raw);
            // SAFETY: `raw` was created above on the current context.
            unsafe { gl.raw().delete_texture(raw) };
            return Err((None, err));
        }
        // SAFETY: `glGetError` queries the result of the target bind above.
        let err = unsafe { gl.raw().get_error() };
        if err == glow::NO_ERROR {
            return Ok(raw);
        }
        gl.forget_texture(raw);
        // SAFETY: `raw` was created above on the current context.
        unsafe { gl.raw().delete_texture(raw) };
        let fn_name = if use_oes { "glEGLImageTargetTexture2DOES" } else { "glEGLImageTargetTexStorageEXT" };
        Err((Some(err), GpuError(format!("{fn_name} failed for DMA-BUF (GL error 0x{err:x})"))))
    };

    if gl.has_egl_image_oes() {
        match try_bind(true) {
            Ok(raw) => Ok(raw),
            Err((oes_code, oes_err)) if gl.has_egl_image_ext_storage() => match try_bind(false) {
                Ok(raw) => Ok(raw),
                Err((ext_code, ext_err)) => match (oes_code, ext_code) {
                    (Some(a), Some(b)) => Err(GpuError(format!(
                        "binding DMA-BUF EGLImage failed via glEGLImageTargetTexture2DOES (0x{a:x}) and glEGLImageTargetTexStorageEXT (0x{b:x})"
                    ))),
                    _ => Err(GpuError(format!("{oes_err}; fallback: {ext_err}"))),
                },
            },
            Err((_, err)) => Err(err),
        }
    } else if gl.has_egl_image_ext_storage() {
        try_bind(false).map_err(|(_, err)| err)
    } else {
        Err(GpuError("no GL EGLImage 2D target entry point available".to_owned()))
    }
}

impl Drop for Texture {
    fn drop(&mut self) {
        self.gl.forget_texture(self.raw);
        if self.bytes != 0 {
            self.gl.account(self.class, -(self.bytes as i64));
        }
        // SAFETY: the texture belongs to the process's one context, which is current on this thread.
        unsafe { self.gl.raw().delete_texture(self.raw) };
        if let Some(image) = self.egl_image.take() {
            self.gl.destroy_egl_image(image);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::TextureFormat;

    #[test]
    fn format_level_sizes_match_storage() {
        assert_eq!(TextureFormat::Rgba8.level_size(1920, 1080), 1920 * 1080 * 4);
        assert_eq!(TextureFormat::Rg8.level_size(1920, 1080), 1920 * 1080 * 2);
        assert_eq!(TextureFormat::R8.level_size(1920, 1080), 1920 * 1080);
        assert_eq!(TextureFormat::Rgba16F.level_size(1920, 1080), 1920 * 1080 * 8);
        assert_eq!(TextureFormat::R11fG11fB10f.level_size(1920, 1080), 1920 * 1080 * 4);
        assert_eq!(TextureFormat::Dxt1.level_size(4, 4), 8);
        assert_eq!(TextureFormat::Dxt1.level_size(1, 1), 8);
        assert_eq!(TextureFormat::Dxt5.level_size(5, 5), 4 * 16);
        assert_eq!(TextureFormat::Rgtc1.level_size(4, 4), 8);
        assert_eq!(TextureFormat::Rgtc1.level_size(1, 1), 8);
        assert_eq!(TextureFormat::Rgtc1.level_size(8192, 4602), 2048 * 1151 * 8);
        assert_eq!(TextureFormat::Rgtc2.level_size(5, 5), 4 * 16);
        assert_eq!(TextureFormat::Rgtc2.level_size(1920, 1080), 480 * 270 * 16);
        assert!(!TextureFormat::R11fG11fB10f.compressed());
        assert!(TextureFormat::Dxt1.compressed());
        assert!(TextureFormat::Dxt1.is_s3tc());
        assert!(TextureFormat::Rgtc1.compressed());
        assert!(TextureFormat::Rgtc2.compressed());
        assert!(!TextureFormat::Rgtc1.is_s3tc());
        assert!(!TextureFormat::Rgtc2.is_s3tc());
    }
}
