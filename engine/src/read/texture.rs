//! `.tex` texture containers.

use std::borrow::Cow;
use std::fmt;
use std::ops::Range;

use super::{FileHandle, lz4};

/// How the pixels of a texture are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PixelFormat {
    /// Four bytes a pixel.
    Rgba8,
    /// BC1: 8 bytes per 4x4 block.
    Dxt1,
    /// BC2: 16 bytes per 4x4 block.
    Dxt3,
    /// BC3: 16 bytes per 4x4 block.
    Dxt5,
    /// Two bytes a pixel.
    Rg8,
    /// One byte a pixel.
    R8,
}

impl PixelFormat {
    /// How many bytes a `width` x `height` level takes in this format.
    pub fn level_size(self, width: u32, height: u32) -> usize {
        let (w, h) = (width as usize, height as usize);
        let blocks = w.div_ceil(4).max(1) * h.div_ceil(4).max(1);
        match self {
            PixelFormat::Rgba8 => w * h * 4,
            PixelFormat::Rg8 => w * h * 2,
            PixelFormat::R8 => w * h,
            PixelFormat::Dxt1 => blocks * 8,
            PixelFormat::Dxt3 | PixelFormat::Dxt5 => blocks * 16,
        }
    }
}

/// Why a texture container could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextureError {
    /// The file ends before what its header promises.
    Truncated,
    /// A header the reader does not know.
    Unknown(String),
    /// A level's compressed data does not unpack.
    Corrupt,
    /// There is no such image or level.
    NoSuchLevel,
}

impl fmt::Display for TextureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TextureError::Truncated => f.write_str("texture file is cut short"),
            TextureError::Unknown(what) => write!(f, "unknown texture container: {what}"),
            TextureError::Corrupt => f.write_str("texture data is corrupt"),
            TextureError::NoSuchLevel => f.write_str("no such texture level"),
        }
    }
}

impl std::error::Error for TextureError {}

/// One level of detail. Its bytes stay in the file until [`TextureFile::pixels`] asks.
#[derive(Debug, Clone)]
pub struct Mip {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    range: Range<usize>,
    /// The size its LZ4 block unpacks to, when it is one.
    unpacked: Option<usize>,
}

impl Mip {
    /// Byte range of this level's stored payload within the `.tex` file.
    pub fn range(&self) -> Range<usize> {
        self.range.clone()
    }

    /// Uncompressed size in bytes when the payload is LZ4-compressed.
    pub fn unpacked(&self) -> Option<usize> {
        self.unpacked
    }
}

/// Kind of data written by [`TextureFile::read_mip_into`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MipData {
    /// Raw pixels ready for the GPU in this format.
    Raw(PixelFormat),
    /// Encoded PNG or JPEG bytes.
    Encoded,
    /// Encoded MP4 video bytes.
    Video,
}

/// One image of the container with its levels, largest first.
#[derive(Debug, Clone, Default)]
pub struct Image {
    /// The levels of detail.
    pub mips: Vec<Mip>,
}

/// One frame of an animated texture: a rectangle of one of the images.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpriteFrame {
    /// Which image of the container the frame is cut from.
    pub image: u32,
    /// How long the frame shows, in seconds.
    pub duration: f32,
    /// Left edge in pixels.
    pub x: f32,
    /// Top edge in pixels.
    pub y: f32,
    /// Width in pixels (negative when the frame is stored rotated).
    pub width: f32,
    /// Height in pixels.
    pub height: f32,
    /// The rotated frame's second axis: how far the width runs down, the height across.
    pub skew: (f32, f32),
}

/// The frames of an animated texture.
#[derive(Debug, Clone, Default)]
pub struct SpriteSheet {
    /// The frames in playing order.
    pub frames: Vec<SpriteFrame>,
}

impl SpriteSheet {
    /// How long one loop takes, in seconds.
    pub fn duration(&self) -> f32 {
        self.frames.iter().map(|f| f.duration).sum()
    }

    /// Which frame shows `time` seconds in; the animation loops.
    pub fn frame_at(&self, time: f32) -> usize {
        let total = self.duration();
        if total <= 0.0 || self.frames.is_empty() {
            return 0;
        }
        let mut left = time.rem_euclid(total);
        for (i, frame) in self.frames.iter().enumerate() {
            if left < frame.duration {
                return i;
            }
            left -= frame.duration;
        }
        self.frames.len() - 1
    }
}

/// What one level holds.
#[derive(Debug)]
pub enum Pixels<'a> {
    /// Pixels ready for the GPU in `format`.
    Raw {
        /// How `data` is laid out.
        format: PixelFormat,
        /// The pixels; borrowed from the file unless they had to be unpacked.
        data: Cow<'a, [u8]>,
    },
    /// A PNG or JPEG file: see [`super::picture::decode`].
    Encoded(&'a [u8]),
    /// An MP4 file: the texture is a video.
    Video(&'a [u8]),
}

/// A parsed texture container: what it holds and where, without its pixels.
#[derive(Debug, Clone)]
pub struct TextureFile {
    /// The format of raw levels.
    pub format: PixelFormat,
    /// Width of the stored texture (padded to what the format needs).
    pub width: u32,
    /// Height of the stored texture.
    pub height: u32,
    /// Width of the picture inside the texture.
    pub image_width: u32,
    /// Height of the picture inside the texture.
    pub image_height: u32,
    /// Sample without repeating.
    pub clamp: bool,
    /// Sample without filtering.
    pub nearest: bool,
    /// The images; more than one only for animated textures.
    pub images: Vec<Image>,
    /// The frames, when the texture is animated.
    pub sprites: Option<SpriteSheet>,
    /// Levels hold an MP4 file.
    pub video: bool,
    /// How many slices a volume texture has; 1 for a flat one.
    pub depth: u32,
    /// Levels hold an encoded picture, not pixels.
    encoded: bool,
}

const FLAG_NEAREST: u32 = 1;
const FLAG_CLAMP: u32 = 2;
const FLAG_ANIMATED: u32 = 4;
const FLAG_VIDEO: u32 = 0x20;
const FLAG_VOLUME: u32 = 0x40;
/// FreeImage's code for "no file format": the levels are raw pixels.
const KIND_RAW: i32 = -1;
/// The code Wallpaper Engine uses for MP4.
const KIND_MP4: i32 = 35;

trait HeaderSource {
    fn take_into(&mut self, dst: &mut [u8]) -> Result<(), TextureError>;
    fn skip(&mut self, count: usize) -> Result<usize, TextureError>;
    fn pos(&self) -> usize;
    fn len(&self) -> usize;

    fn u32(&mut self) -> Result<u32, TextureError> {
        let mut bytes = [0u8; 4];
        self.take_into(&mut bytes)?;
        Ok(u32::from_le_bytes(bytes))
    }

    fn f32(&mut self) -> Result<f32, TextureError> {
        Ok(f32::from_bits(self.u32()?))
    }

    /// A tag such as `TEXB0003`, written with a zero byte after it.
    fn tag(&mut self) -> Result<[u8; 8], TextureError> {
        let mut raw = [0u8; 9];
        self.take_into(&mut raw)?;
        let mut tag = [0u8; 8];
        tag.copy_from_slice(&raw[..8]);
        std::str::from_utf8(&tag).map_err(|_| TextureError::Unknown("unreadable tag".to_owned()))?;
        Ok(tag)
    }
}

struct SliceCursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl HeaderSource for SliceCursor<'_> {
    fn take_into(&mut self, dst: &mut [u8]) -> Result<(), TextureError> {
        let end = self.at.checked_add(dst.len()).ok_or(TextureError::Truncated)?;
        let slice = self.bytes.get(self.at..end).ok_or(TextureError::Truncated)?;
        dst.copy_from_slice(slice);
        self.at = end;
        Ok(())
    }

    fn skip(&mut self, count: usize) -> Result<usize, TextureError> {
        let start = self.at;
        let end = start.checked_add(count).ok_or(TextureError::Truncated)?;
        if end > self.bytes.len() {
            return Err(TextureError::Truncated);
        }
        self.at = end;
        Ok(start)
    }

    fn pos(&self) -> usize {
        self.at
    }

    fn len(&self) -> usize {
        self.bytes.len()
    }
}

/// Small stack-buffered cursor over a [`FileHandle`] that skips mip payloads without reading them.
struct HandleCursor<'a> {
    handle: &'a FileHandle<'a>,
    pos: u64,
    len: u64,
    buf: [u8; 256],
    buf_start: u64,
    buf_len: usize,
}

impl<'a> HandleCursor<'a> {
    fn new(handle: &'a FileHandle<'a>) -> Self {
        Self { handle, pos: 0, len: handle.len(), buf: [0; 256], buf_start: 0, buf_len: 0 }
    }
}

impl HeaderSource for HandleCursor<'_> {
    fn take_into(&mut self, dst: &mut [u8]) -> Result<(), TextureError> {
        let count = dst.len() as u64;
        let end = self.pos.checked_add(count).ok_or(TextureError::Truncated)?;
        if end > self.len {
            return Err(TextureError::Truncated);
        }
        let mut written = 0;
        while written < dst.len() {
            let buf_end = self.buf_start + self.buf_len as u64;
            if self.pos < self.buf_start || self.pos >= buf_end {
                let remaining = (self.len - self.pos) as usize;
                let to_read = remaining.min(self.buf.len());
                self.handle
                    .read_into(self.pos, &mut self.buf[..to_read])
                    .map_err(|_| TextureError::Truncated)?;
                self.buf_start = self.pos;
                self.buf_len = to_read;
            }
            let offset = (self.pos - self.buf_start) as usize;
            let avail = self.buf_len - offset;
            let take = avail.min(dst.len() - written);
            dst[written..written + take].copy_from_slice(&self.buf[offset..offset + take]);
            written += take;
            self.pos += take as u64;
        }
        Ok(())
    }

    fn skip(&mut self, count: usize) -> Result<usize, TextureError> {
        let start = self.pos;
        let end = start.checked_add(count as u64).ok_or(TextureError::Truncated)?;
        if end > self.len {
            return Err(TextureError::Truncated);
        }
        self.pos = end;
        usize::try_from(start).map_err(|_| TextureError::Truncated)
    }

    fn pos(&self) -> usize {
        self.pos as usize
    }

    fn len(&self) -> usize {
        self.len as usize
    }
}

fn tag_str(tag: &[u8; 8]) -> &str {
    std::str::from_utf8(tag).expect("validated UTF-8 tag")
}

impl TextureFile {
    /// Reads the container's headers from an in-memory buffer. No pixel data is touched.
    pub fn parse(bytes: &[u8]) -> Result<Self, TextureError> {
        let mut cursor = SliceCursor { bytes, at: 0 };
        Self::parse_from(&mut cursor)
    }

    /// Reads only the container's headers from `handle`, seeking past mip payloads
    /// without reading pixel data into memory.
    pub fn parse_handle(handle: &FileHandle<'_>) -> Result<Self, TextureError> {
        let mut cursor = HandleCursor::new(handle);
        Self::parse_from(&mut cursor)
    }

    fn parse_from(cursor: &mut impl HeaderSource) -> Result<Self, TextureError> {
        let (magic_raw, info_raw) = (cursor.tag()?, cursor.tag()?);
        let (magic, info) = (tag_str(&magic_raw), tag_str(&info_raw));
        if !magic.starts_with("TEXV") || !info.starts_with("TEXI") {
            return Err(TextureError::Unknown(format!("{magic}/{info}")));
        }
        let format = match cursor.u32()? {
            0 => PixelFormat::Rgba8,
            4 => PixelFormat::Dxt5,
            6 => PixelFormat::Dxt3,
            7 => PixelFormat::Dxt1,
            8 => PixelFormat::Rg8,
            9 => PixelFormat::R8,
            other => return Err(TextureError::Unknown(format!("pixel format {other}"))),
        };
        let flags = cursor.u32()?;
        let (width, height) = (cursor.u32()?, cursor.u32()?);
        let (image_width, image_height) = (cursor.u32()?, cursor.u32()?);
        // A volume (a colour lookup table) is stored as its slices side by side.
        let depth = if flags & FLAG_VOLUME != 0 { cursor.u32()? } else { 1 };
        // The picture's average colour.
        cursor.u32()?;

        let container_raw = cursor.tag()?;
        let container = tag_str(&container_raw);
        let version = match container {
            "TEXB0001" => 1,
            "TEXB0002" => 2,
            "TEXB0003" => 3,
            "TEXB0004" => 4,
            other => return Err(TextureError::Unknown(other.to_owned())),
        };
        let image_count = cursor.u32()?;
        let kind = if version >= 3 { cursor.u32()? as i32 } else { KIND_RAW };
        if version >= 4 {
            cursor.u32()?;
        }
        let video = flags & FLAG_VIDEO != 0 || kind == KIND_MP4;
        let mut images = Vec::new();
        for _ in 0..image_count {
            let mip_count = cursor.u32()?;
            let mut mips = Vec::new();
            for _ in 0..mip_count {
                let (mip_width, mip_height) = (cursor.u32()?, cursor.u32()?);
                if flags & FLAG_VOLUME != 0 {
                    cursor.u32()?;
                }
                let unpacked = if version >= 2 {
                    let (packed, size) = (cursor.u32()?, cursor.u32()?);
                    (packed != 0).then_some(size as usize)
                } else {
                    None
                };
                let length = cursor.u32()? as usize;
                let start = cursor.skip(length)?;
                mips.push(Mip {
                    width: mip_width,
                    height: mip_height,
                    range: start..start + length,
                    unpacked,
                });
            }
            images.push(Image { mips });
        }

        let sprites = if flags & FLAG_ANIMATED != 0 && cursor.pos() < cursor.len() {
            Some(parse_sprites(cursor)?)
        } else {
            None
        };
        Ok(Self {
            format,
            width,
            height,
            image_width,
            image_height,
            clamp: flags & FLAG_CLAMP != 0,
            nearest: flags & FLAG_NEAREST != 0,
            images,
            sprites,
            video,
            depth,
            encoded: kind != KIND_RAW && !video,
        })
    }

    /// Whether the levels hold an encoded picture (PNG, JPEG) rather than pixels.
    pub fn is_encoded(&self) -> bool {
        self.encoded
    }

    /// First mip level of `image` whose longest side is at most `max_side`, or the
    /// smallest available level if all levels exceed `max_side`. Returns `0` when
    /// `max_side == 0` or the image has no levels.
    pub fn mip_for_max_side(&self, image: usize, max_side: u32) -> usize {
        if max_side == 0 {
            return 0;
        }
        let Some(mips) = self.images.get(image).map(|i| i.mips.as_slice()) else {
            return 0;
        };
        if mips.is_empty() {
            return 0;
        }
        mips.iter().position(|mip| mip.width.max(mip.height) <= max_side).unwrap_or(mips.len() - 1)
    }

    /// The contents of level `level` of image `image`, unpacked when it was packed.
    ///
    /// `bytes` is the file [`parse`](Self::parse) read.
    pub fn pixels<'a>(
        &self,
        bytes: &'a [u8],
        image: usize,
        level: usize,
    ) -> Result<Pixels<'a>, TextureError> {
        let mip = self.images.get(image).and_then(|i| i.mips.get(level)).ok_or(TextureError::NoSuchLevel)?;
        let stored = bytes.get(mip.range.clone()).ok_or(TextureError::Truncated)?;
        let data = match mip.unpacked {
            Some(size) => Cow::Owned(lz4::decompress(stored, size).map_err(|_| TextureError::Corrupt)?),
            None => Cow::Borrowed(stored),
        };
        if self.video || self.encoded {
            // These are never packed in practice; if one is, it still has to outlive this call.
            let Cow::Borrowed(data) = data else {
                return Err(TextureError::Unknown("packed picture".to_owned()));
            };
            return Ok(if self.video { Pixels::Video(data) } else { Pixels::Encoded(data) });
        }
        Ok(Pixels::Raw { format: self.format, data })
    }

    /// Reads and (when LZ4-compressed) unpacks `level` of `image` directly from `handle`
    /// into `out`, reusing `scratch` and `out` across calls.
    pub fn read_mip_into(
        &self,
        handle: &FileHandle<'_>,
        image: usize,
        level: usize,
        scratch: &mut Vec<u8>,
        out: &mut Vec<u8>,
    ) -> Result<MipData, TextureError> {
        let mip = self.images.get(image).and_then(|i| i.mips.get(level)).ok_or(TextureError::NoSuchLevel)?;
        let len = mip.range.len();
        let offset = mip.range.start as u64;
        if let Some(size) = mip.unpacked {
            if self.video || self.encoded {
                return Err(TextureError::Unknown("packed picture".to_owned()));
            }
            scratch.resize(len, 0);
            handle.read_into(offset, scratch).map_err(|_| TextureError::Truncated)?;
            lz4::decompress_into(scratch, size, out).map_err(|_| TextureError::Corrupt)?;
            Ok(MipData::Raw(self.format))
        } else {
            out.resize(len, 0);
            handle.read_into(offset, out).map_err(|_| TextureError::Truncated)?;
            if self.video {
                Ok(MipData::Video)
            } else if self.encoded {
                Ok(MipData::Encoded)
            } else {
                Ok(MipData::Raw(self.format))
            }
        }
    }
}

fn parse_sprites<C: HeaderSource>(cursor: &mut C) -> Result<SpriteSheet, TextureError> {
    let tag_raw = cursor.tag()?;
    let tag = tag_str(&tag_raw);
    let version = match tag {
        "TEXS0001" => 1,
        "TEXS0002" => 2,
        "TEXS0003" => 3,
        other => return Err(TextureError::Unknown(other.to_owned())),
    };
    let count = cursor.u32()?;
    if version >= 3 {
        cursor.u32()?;
        cursor.u32()?;
    }
    let mut frames = Vec::new();
    for _ in 0..count {
        let image = cursor.u32()?;
        let duration = cursor.f32()?;
        // The first version stores the rectangle in whole pixels.
        let number = |cursor: &mut C| -> Result<f32, TextureError> {
            if version == 1 { cursor.u32().map(|v| v as i32 as f32) } else { cursor.f32() }
        };
        let (x, y, width, down, across, height) = (
            number(cursor)?,
            number(cursor)?,
            number(cursor)?,
            number(cursor)?,
            number(cursor)?,
            number(cursor)?,
        );
        frames.push(SpriteFrame { image, duration, x, y, width, height, skew: (down, across) });
    }
    Ok(SpriteSheet { frames })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::read::Files;

    fn sample_tex_bytes() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"TEXV0005\0");
        out.extend_from_slice(b"TEXI0001\0");
        out.extend_from_slice(&0u32.to_le_bytes()); // Rgba8
        out.extend_from_slice(&FLAG_CLAMP.to_le_bytes());
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // avg color
        out.extend_from_slice(b"TEXB0003\0");
        out.extend_from_slice(&1u32.to_le_bytes()); // image_count
        out.extend_from_slice(&(-1i32 as u32).to_le_bytes()); // raw
        out.extend_from_slice(&2u32.to_le_bytes()); // 2 mips
        // Mip 0: 4x4 uncompressed (64 bytes)
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // not packed
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&64u32.to_le_bytes());
        out.extend(std::iter::repeat_n(0xAAu8, 64));
        // Mip 1: 2x2 uncompressed (16 bytes)
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend(std::iter::repeat_n(0x55u8, 16));
        out
    }

    #[test]
    fn parse_handle_matches_parse_and_reads_single_mip() {
        let bytes = sample_tex_bytes();
        let full = TextureFile::parse(&bytes).unwrap();
        let mut files = Files::new();
        files.mount_memory([("tex/a.tex".to_owned(), bytes)]);
        let handle = files.open("tex/a.tex").unwrap();
        let streamed = TextureFile::parse_handle(&handle).unwrap();
        assert_eq!(full.width, streamed.width);
        assert_eq!(full.height, streamed.height);
        assert_eq!(full.images[0].mips.len(), streamed.images[0].mips.len());
        assert_eq!(full.images[0].mips[1].range(), streamed.images[0].mips[1].range());
        assert_eq!(streamed.mip_for_max_side(0, 2), 1);
        assert_eq!(streamed.mip_for_max_side(0, 4), 0);
        let mut scratch = Vec::new();
        let mut out = Vec::new();
        let kind = streamed.read_mip_into(&handle, 0, 1, &mut scratch, &mut out).unwrap();
        assert_eq!(kind, MipData::Raw(PixelFormat::Rgba8));
        assert_eq!(out, vec![0x55u8; 16]);
    }
}
