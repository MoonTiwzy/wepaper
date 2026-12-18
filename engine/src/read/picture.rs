//! Pictures embedded in texture containers.

use std::fmt;

/// Pixel layout of a compact decoded picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PictureFormat {
    /// Four bytes per pixel (RGBA).
    Rgba8,
    /// Two bytes per pixel (grayscale + alpha).
    Rg8,
    /// One byte per pixel (grayscale).
    R8,
}

impl PictureFormat {
    /// Bytes per pixel for this layout.
    pub fn bytes_per_pixel(self) -> usize {
        match self {
            PictureFormat::Rgba8 => 4,
            PictureFormat::Rg8 => 2,
            PictureFormat::R8 => 1,
        }
    }
}

/// How a compact picture's stored channels map to `(R, G, B, A)` when sampled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PictureSwizzle {
    /// Identity `(R, G, B, A)`.
    Rgba,
    /// Grayscale stored in R: `(R, R, R, 1)`.
    Gray,
    /// Grayscale + alpha stored in RG: `(R, R, R, G)`.
    GrayAlpha,
}

/// A decoded picture kept in its narrowest 8-bit format (`R8`, `Rg8`, or `Rgba8`).
pub struct DecodedPicture {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Pixel format of [`data`](Self::data).
    pub format: PictureFormat,
    /// Swizzle required when sampling [`data`](Self::data) as RGBA.
    pub swizzle: PictureSwizzle,
    /// Tightly packed rows, top to bottom.
    pub data: Vec<u8>,
}

impl DecodedPicture {
    /// Expands this picture in place to 8-bit RGBA.
    pub fn into_rgba(mut self) -> Picture {
        let pixels = (self.width as usize) * (self.height as usize);
        match self.format {
            PictureFormat::Rgba8 => {}
            PictureFormat::Rg8 => expand_gray_alpha_in_place(&mut self.data, pixels),
            PictureFormat::R8 => expand_gray_in_place(&mut self.data, pixels),
        }
        Picture { width: self.width, height: self.height, rgba: self.data }
    }
}

/// A decoded picture: 8-bit RGBA, rows top to bottom.
pub struct Picture {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

/// Why a picture did not decode.
#[derive(Debug)]
pub struct PictureError(String);

impl fmt::Display for PictureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PictureError {}

/// Decodes a PNG or JPEG into 8-bit RGBA, told apart by its first bytes.
pub fn decode(data: &[u8]) -> Result<Picture, PictureError> {
    decode_compact(data).map(DecodedPicture::into_rgba)
}

/// Decodes a PNG or JPEG without expanding grayscale (`R8`) or grayscale-alpha (`Rg8`)
/// images to RGBA8. RGB images are expanded to RGBA8 in place without a second allocation.
pub fn decode_compact(data: &[u8]) -> Result<DecodedPicture, PictureError> {
    if data.starts_with(b"\x89PNG") {
        decode_png_compact(data)
    } else if data.starts_with(&[0xff, 0xd8]) {
        decode_jpeg_compact(data)
    } else {
        Err(PictureError("unsupported picture format (not PNG or JPEG)".to_owned()))
    }
}

/// Downsamples a tightly packed 8-bit image in place by 2x along each axis (2x2 box
/// filter, clamping dimensions to at least 1). Returns the new `(width, height)`.
pub fn downsample_2x(width: u32, height: u32, format: PictureFormat, data: &mut Vec<u8>) -> (u32, u32) {
    let (w, h) = (width as usize, height as usize);
    let bpp = format.bytes_per_pixel();
    if w == 0 || h == 0 || (w == 1 && h == 1) || data.len() < w * h * bpp {
        return (width, height);
    }
    let nw = (w / 2).max(1);
    let nh = (h / 2).max(1);
    for y in 0..nh {
        let sy0 = (y * 2).min(h - 1);
        let sy1 = (y * 2 + 1).min(h - 1);
        let row0 = sy0 * w;
        let row1 = sy1 * w;
        let dst_row = y * nw;
        for x in 0..nw {
            let sx0 = (x * 2).min(w - 1);
            let sx1 = (x * 2 + 1).min(w - 1);
            let i00 = (row0 + sx0) * bpp;
            let i10 = (row0 + sx1) * bpp;
            let i01 = (row1 + sx0) * bpp;
            let i11 = (row1 + sx1) * bpp;
            let dst = (dst_row + x) * bpp;
            for c in 0..bpp {
                let sum = u32::from(data[i00 + c])
                    + u32::from(data[i10 + c])
                    + u32::from(data[i01 + c])
                    + u32::from(data[i11 + c]);
                data[dst + c] = ((sum + 2) >> 2) as u8;
            }
        }
    }
    data.truncate(nw * nh * bpp);
    (nw as u32, nh as u32)
}

/// The largest side of a picture that is decoded: no GPU takes a larger texture, and
/// a header is not allowed to ask for gigabytes.
const MAX_SIDE: u32 = 16384;

/// Expands `pixels` tightly packed RGB bytes to RGBA8 in place, walking backwards so
/// no second allocation is required.
fn expand_rgb_in_place(buffer: &mut Vec<u8>, pixels: usize) {
    debug_assert_eq!(buffer.len(), pixels * 3);
    buffer.resize(pixels * 4, 255);
    for i in (0..pixels).rev() {
        let src = i * 3;
        let dst = i * 4;
        let (r, g, b) = (buffer[src], buffer[src + 1], buffer[src + 2]);
        buffer[dst] = r;
        buffer[dst + 1] = g;
        buffer[dst + 2] = b;
        buffer[dst + 3] = 255;
    }
}

/// Expands `pixels` grayscale bytes to RGBA8 in place.
fn expand_gray_in_place(buffer: &mut Vec<u8>, pixels: usize) {
    debug_assert_eq!(buffer.len(), pixels);
    buffer.resize(pixels * 4, 255);
    for i in (0..pixels).rev() {
        let g = buffer[i];
        let dst = i * 4;
        buffer[dst] = g;
        buffer[dst + 1] = g;
        buffer[dst + 2] = g;
        buffer[dst + 3] = 255;
    }
}

/// Expands `pixels` grayscale-alpha pairs to RGBA8 in place.
fn expand_gray_alpha_in_place(buffer: &mut Vec<u8>, pixels: usize) {
    debug_assert_eq!(buffer.len(), pixels * 2);
    buffer.resize(pixels * 4, 255);
    for i in (0..pixels).rev() {
        let src = i * 2;
        let dst = i * 4;
        let (g, a) = (buffer[src], buffer[src + 1]);
        buffer[dst] = g;
        buffer[dst + 1] = g;
        buffer[dst + 2] = g;
        buffer[dst + 3] = a;
    }
}

fn decode_png_compact(data: &[u8]) -> Result<DecodedPicture, PictureError> {
    let fail = |e: png::DecodingError| PictureError(format!("PNG: {e}"));
    let mut decoder = png::Decoder::new(std::io::Cursor::new(data));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(fail)?;
    let (width, height) = (reader.info().width, reader.info().height);
    if width > MAX_SIDE || height > MAX_SIDE {
        return Err(PictureError(format!("PNG: {width}x{height} is larger than any texture")));
    }
    let out_size = reader
        .output_buffer_size()
        .ok_or_else(|| PictureError("PNG: output buffer size overflow".to_owned()))?;
    let pixels = (width as usize) * (height as usize);
    // Reserve the final RGBA size upfront for RGB PNGs so in-place expansion never reallocates.
    let capacity =
        if reader.output_color_type().0 == png::ColorType::Rgb { out_size.max(pixels * 4) } else { out_size };
    let mut buffer = Vec::with_capacity(capacity);
    buffer.resize(out_size, 0);
    let info = reader.next_frame(&mut buffer).map_err(fail)?;
    buffer.truncate(info.buffer_size());
    let pixels = (info.width as usize) * (info.height as usize);
    let (format, swizzle) = match info.color_type {
        png::ColorType::Rgba => {
            if buffer.len() != pixels * 4 {
                return Err(PictureError("PNG: unexpected amount of pixel data".to_owned()));
            }
            (PictureFormat::Rgba8, PictureSwizzle::Rgba)
        }
        png::ColorType::Rgb => {
            if buffer.len() != pixels * 3 {
                return Err(PictureError("PNG: unexpected amount of pixel data".to_owned()));
            }
            expand_rgb_in_place(&mut buffer, pixels);
            (PictureFormat::Rgba8, PictureSwizzle::Rgba)
        }
        png::ColorType::Grayscale => {
            if buffer.len() != pixels {
                return Err(PictureError("PNG: unexpected amount of pixel data".to_owned()));
            }
            (PictureFormat::R8, PictureSwizzle::Gray)
        }
        png::ColorType::GrayscaleAlpha => {
            if buffer.len() != pixels * 2 {
                return Err(PictureError("PNG: unexpected amount of pixel data".to_owned()));
            }
            (PictureFormat::Rg8, PictureSwizzle::GrayAlpha)
        }
        png::ColorType::Indexed => return Err(PictureError("PNG: palette was not expanded".to_owned())),
    };
    Ok(DecodedPicture { width: info.width, height: info.height, format, swizzle, data: buffer })
}

fn decode_jpeg_compact(data: &[u8]) -> Result<DecodedPicture, PictureError> {
    use zune_jpeg::zune_core::{colorspace::ColorSpace, options::DecoderOptions};
    let options = DecoderOptions::default()
        .set_max_width(MAX_SIDE as usize)
        .set_max_height(MAX_SIDE as usize)
        .jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(data, options);
    let mut pixels = decoder.decode().map_err(|e| PictureError(format!("JPEG: {e}")))?;
    let (width, height) =
        decoder.dimensions().ok_or_else(|| PictureError("JPEG: no dimensions".to_owned()))?;
    // A grey picture comes back with one byte a pixel whatever was asked for.
    let count = width * height;
    let (format, swizzle) = match pixels.len() {
        n if n == count * 4 => (PictureFormat::Rgba8, PictureSwizzle::Rgba),
        n if n == count * 3 => {
            expand_rgb_in_place(&mut pixels, count);
            (PictureFormat::Rgba8, PictureSwizzle::Rgba)
        }
        n if n == count => (PictureFormat::R8, PictureSwizzle::Gray),
        _ => return Err(PictureError("JPEG: unexpected amount of pixel data".to_owned())),
    };
    Ok(DecodedPicture { width: width as u32, height: height as u32, format, swizzle, data: pixels })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_png(width: u32, height: u32, color: png::ColorType, pixels: &[u8]) -> Vec<u8> {
        let mut encoded = Vec::new();
        let mut encoder = png::Encoder::new(&mut encoded, width, height);
        encoder.set_color(color);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(pixels).unwrap();
        drop(writer);
        encoded
    }

    #[test]
    fn compact_decode_keeps_gray_and_gray_alpha_and_expands_rgb_in_place() {
        let gray_png = make_png(2, 2, png::ColorType::Grayscale, &[10, 20, 30, 40]);
        let compact = decode_compact(&gray_png).unwrap();
        assert_eq!((compact.format, compact.swizzle), (PictureFormat::R8, PictureSwizzle::Gray));
        assert_eq!(compact.data, vec![10, 20, 30, 40]);
        let rgba = compact.into_rgba();
        assert_eq!(rgba.rgba, vec![10, 10, 10, 255, 20, 20, 20, 255, 30, 30, 30, 255, 40, 40, 40, 255]);

        let ga_png = make_png(2, 1, png::ColorType::GrayscaleAlpha, &[50, 128, 200, 64]);
        let compact = decode_compact(&ga_png).unwrap();
        assert_eq!((compact.format, compact.swizzle), (PictureFormat::Rg8, PictureSwizzle::GrayAlpha));
        assert_eq!(compact.data, vec![50, 128, 200, 64]);
        let rgba = compact.into_rgba();
        assert_eq!(rgba.rgba, vec![50, 50, 50, 128, 200, 200, 200, 64]);

        let rgb_png = make_png(2, 2, png::ColorType::Rgb, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        let compact = decode_compact(&rgb_png).unwrap();
        assert_eq!((compact.format, compact.swizzle), (PictureFormat::Rgba8, PictureSwizzle::Rgba));
        assert_eq!(compact.data, vec![1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255]);
    }

    #[test]
    fn downsample_2x_averages_blocks_in_place() {
        let mut data = vec![10, 20, 30, 40, 100, 120, 140, 160];
        let (nw, nh) = downsample_2x(4, 2, PictureFormat::R8, &mut data);
        assert_eq!((nw, nh), (2, 1));
        assert_eq!(data, vec![63, 93]);
    }
}
