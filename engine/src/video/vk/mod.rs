//! Vulkan Video (`VK_KHR_video_decode_queue`) stateless hardware video decoder
//! with compute YCbCr -> RGB conversion and zero-copy DMA-BUF export.

pub mod compute;
pub mod device;
pub mod output;
pub mod session;
pub mod shader;
pub mod vp9_parser;

mod av1;
mod h264;
mod h265;
mod vp9;

use std::os::fd::OwnedFd;
use std::sync::Arc;

use crate::gpu::DmaBufDesc;
use crate::video::vk_sys as vk;

use compute::{ComputePipeline, ConvertRequest};
use device::VkContext;
use output::OutputRing;
use session::{DisplayTarget, VideoSession};
use shader::{ChromaSiting, ColorMatrix};

/// Supported Vulkan Video decode codecs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VkCodec {
    /// H.264 / AVC (`VK_KHR_video_decode_h264`).
    H264,
    /// H.265 / HEVC (`VK_KHR_video_decode_h265`).
    H265,
    /// VP9 (`VK_KHR_video_decode_vp9`).
    Vp9,
    /// AV1 (`VK_KHR_video_decode_av1`).
    Av1,
}

impl VkCodec {
    /// Corresponding `VK_VIDEO_CODEC_OPERATION_DECODE_*_BIT_KHR`.
    #[inline]
    pub const fn codec_op(self) -> vk::VkFlags {
        match self {
            Self::H264 => vk::VK_VIDEO_CODEC_OPERATION_DECODE_H264_BIT_KHR,
            Self::H265 => vk::VK_VIDEO_CODEC_OPERATION_DECODE_H265_BIT_KHR,
            Self::Vp9 => vk::VK_VIDEO_CODEC_OPERATION_DECODE_VP9_BIT_KHR,
            Self::Av1 => vk::VK_VIDEO_CODEC_OPERATION_DECODE_AV1_BIT_KHR,
        }
    }

    /// Short lowercase codec label for diagnostics.
    #[inline]
    pub const fn name(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::H265 => "h265",
            Self::Vp9 => "vp9",
            Self::Av1 => "av1",
        }
    }
}

/// Outcome of feeding one encoded packet to a [`CodecPipeline`] or [`VkDecoder`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeStatus {
    /// Packet decoded cleanly (zero or more display-ready frames emitted).
    Ok,
    /// Codec needs more packets before producing a frame (parameter sets or reorder delay).
    NeedMoreData,
    /// Stream profile, bit depth, or resolution is unsupported by Vulkan Video; caller
    /// should fall back cleanly to software decoding.
    Unsupported,
}

/// A decoded picture inside the codec's active [`VideoSession`] ready for compute
/// color conversion, cropping, scaling, and DMA-BUF output.
#[derive(Clone, Copy, Debug)]
pub struct ReadyPicture {
    /// Decoded YCbCr surface location (`DpbSlot` in COINCIDE or `AuxDst` in DISTINCT / film grain).
    pub target: DisplayTarget,
    /// Presentation timestamp in microseconds.
    pub pts_us: i64,
    /// Display crop X offset in luma pixels.
    pub crop_x: u32,
    /// Display crop Y offset in luma pixels.
    pub crop_y: u32,
    /// Display crop width in luma pixels.
    pub crop_w: u32,
    /// Display crop height in luma pixels.
    pub crop_h: u32,
    /// Horizontal chroma subsampling divisor (`2` for 4:2:0 / 4:2:2, `1` for 4:4:4 / Mono).
    pub sub_x: u32,
    /// Vertical chroma subsampling divisor (`2` for 4:2:0, `1` for 4:2:2 / 4:4:4 / Mono).
    pub sub_y: u32,
    /// Sample bit depth (`8`, `10`, or `12`).
    pub bit_depth: u8,
    /// `false` = limited/TV range, `true` = full/PC range.
    pub full_range: bool,
    /// YCbCr -> RGB color matrix.
    pub matrix: ColorMatrix,
    /// Chroma sample siting relative to luma pixels.
    pub siting: ChromaSiting,
}

/// Per-codec stateless Vulkan Video decoder implemented by `h264`, `h265`, `av1`, and `vp9`.
pub trait CodecPipeline: Send {
    /// Parse and decode one encoded access unit / packet, pushing display-ready pictures
    /// in presentation order into `out`.
    fn decode_packet(
        &mut self,
        data: &[u8],
        pts_us: i64,
        out: &mut Vec<ReadyPicture>,
    ) -> Result<DecodeStatus, String>;

    /// Drain all buffered reorder pictures in presentation order into `out` (EOS).
    fn flush(&mut self, out: &mut Vec<ReadyPicture>) -> Result<(), String>;

    /// Reset DPB and reorder queues for a seek / discontinuity while keeping the
    /// `VkVideoSessionKHR` alive (issues `RESET_BIT` when a session exists).
    fn reset(&mut self) -> Result<(), String>;

    /// Read-only borrow of the active [`VideoSession`] once created from stream headers.
    fn session(&self) -> Option<&VideoSession>;

    /// Mutable borrow of the active [`VideoSession`] once created from stream headers.
    fn session_mut(&mut self) -> Option<&mut VideoSession>;

    /// Called immediately after `ComputePipeline` finishes reading `target` (compute fence
    /// already waited), so the codec can recycle `AuxDst` or unreferenced DPB slots.
    fn finish_display(&mut self, target: DisplayTarget);

    /// Release transient scratch memory during soft idle, keeping the `VkVideoSessionKHR`
    /// and active DPB state intact for mid-GOP resume.
    fn trim_idle(&mut self) {
        if let Some(sess) = self.session_mut() {
            sess.trim_idle();
        }
    }
}

/// Decoded zero-copy DMA-BUF video frame emitted by [`VkDecoder`].
pub struct VkOutputFrame {
    /// DMA-BUF geometry, FourCC, DRM modifier, and borrowed plane descriptors.
    pub desc: DmaBufDesc,
    /// Owned DMA-BUF file descriptor(s) backing `desc.planes`, kept alive while displayed.
    pub owned_fds: Vec<OwnedFd>,
    /// Output-ring release token passed back to [`VkDecoder::release_buffer`].
    pub token: u64,
    /// Presentation timestamp in microseconds.
    pub pts_us: i64,
    /// Native display crop dimensions `(width, height)` before `max_width` downscaling.
    pub native_size: (u32, u32),
}

/// Compute output dimensions clamped to `max_width` while preserving aspect ratio.
///
/// Never upscales; `max_width == 0` preserves native dimensions.
pub fn compute_out_size(src: (u32, u32), max_width: u32) -> (u32, u32) {
    let w = src.0.max(1);
    let h = src.1.max(1);
    if max_width > 0 && w > max_width {
        let dst_h = ((u64::from(h) * u64::from(max_width)) / u64::from(w)).max(1) as u32;
        (max_width, dst_h)
    } else {
        (w, h)
    }
}

fn create_codec_pipeline(codec: VkCodec, ctx: Arc<VkContext>) -> Result<Box<dyn CodecPipeline>, String> {
    match codec {
        VkCodec::H264 => Ok(Box::new(h264::H264VkDecoder::new(ctx)?)),
        VkCodec::H265 => Ok(Box::new(h265::H265VkDecoder::new(ctx)?)),
        VkCodec::Av1 => Ok(Box::new(av1::Av1VkDecoder::new(ctx)?)),
        VkCodec::Vp9 => Ok(Box::new(vp9::Vp9VkDecoder::new(ctx)?)),
    }
}

/// Top-level per-stream Vulkan Video decoder sharing an `Arc<VkContext>` and owning
/// a codec pipeline, compute YCbCr -> RGB converter, and zero-copy DMA-BUF output ring.
pub struct VkDecoder {
    // Drop order matches declaration order: destroy compute pipeline, codec session, and
    // DMA-BUF output ring BEFORE dropping our `Arc<VkContext>` reference.
    compute: ComputePipeline,
    codec: Box<dyn CodecPipeline>,
    output: OutputRing,
    ctx: Arc<VkContext>,
    codec_kind: VkCodec,
    initial_size: (u32, u32),
    max_width: u32,
}

impl VkDecoder {
    /// Create a per-stream Vulkan Video decoder on the shared `ctx` for `codec`.
    ///
    /// Fails early if `ctx` does not support `codec` or DMA-BUF external memory export.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        ctx: Arc<VkContext>,
        codec: VkCodec,
        width: u32,
        height: u32,
        max_width: u32,
        allowed_xr24: Vec<u64>,
        allowed_ar24: Vec<u64>,
    ) -> Result<Self, String> {
        if !ctx.supports_codec(codec) {
            return Err(format!("Vulkan device does not support {} decode", codec.name()));
        }
        if !ctx.supports_dmabuf_export() {
            return Err("Vulkan device lacks DMA-BUF external memory export".to_owned());
        }
        let codec_pipe = create_codec_pipeline(codec, Arc::clone(&ctx))?;
        let compute = ComputePipeline::new(Arc::clone(&ctx))?;
        let output = OutputRing::new(Arc::clone(&ctx), allowed_xr24, allowed_ar24);
        Ok(Self {
            compute,
            codec: codec_pipe,
            output,
            ctx,
            codec_kind: codec,
            initial_size: (width, height),
            max_width,
        })
    }

    /// Active codec variant for this decoder.
    #[inline]
    pub fn codec(&self) -> VkCodec {
        self.codec_kind
    }

    /// Initial container-announced dimensions `(width, height)` supplied to [`Self::new`].
    #[inline]
    pub fn initial_size(&self) -> (u32, u32) {
        self.initial_size
    }

    /// Shared [`VkContext`] backing this decoder.
    #[inline]
    pub fn context(&self) -> &Arc<VkContext> {
        &self.ctx
    }

    /// Update the maximum output width applied by the compute color-conversion pass
    /// (`0` disables downscaling).
    pub fn set_max_width(&mut self, max_width: u32) {
        self.max_width = max_width;
    }

    /// Decode one encoded packet into display-ready YCbCr pictures without running compute
    /// RGB conversion yet (enables pacing / dropping before allocating DMA-BUF surfaces).
    ///
    /// Every [`ReadyPicture`] pushed into `out` MUST be passed to either
    /// [`Self::convert_picture`] or [`Self::discard_picture`] before further decodes rely
    /// on its DPB / `AuxDst` slot being recycled.
    pub fn decode_packet_raw(
        &mut self,
        data: &[u8],
        pts_us: i64,
        out: &mut Vec<ReadyPicture>,
    ) -> Result<DecodeStatus, String> {
        self.codec.decode_packet(data, pts_us, out)
    }

    /// Drain all buffered reorder pictures at end-of-stream without running compute conversion.
    pub fn flush_raw(&mut self, out: &mut Vec<ReadyPicture>) -> Result<(), String> {
        self.codec.flush(out)
    }

    /// Convert a single decoded [`ReadyPicture`] into a zero-copy DMA-BUF frame and
    /// immediately release its display target back to the codec (on both success and error).
    pub fn convert_picture(&mut self, pic: ReadyPicture) -> Result<VkOutputFrame, String> {
        if pic.crop_w == 0 || pic.crop_h == 0 {
            self.codec.finish_display(pic.target);
            return Err("decoded picture has zero display dimensions".to_owned());
        }
        let (dst_w, dst_h) = compute_out_size((pic.crop_w, pic.crop_h), self.max_width);
        let req = ConvertRequest {
            target: pic.target,
            crop_x: pic.crop_x,
            crop_y: pic.crop_y,
            crop_w: pic.crop_w,
            crop_h: pic.crop_h,
            dst_w,
            dst_h,
            sub_x: pic.sub_x,
            sub_y: pic.sub_y,
            bit_depth: pic.bit_depth,
            full_range: pic.full_range,
            matrix: pic.matrix,
            siting: pic.siting,
            flip_y: false,
        };

        let conv = {
            let Some(sess) = self.codec.session_mut() else {
                self.codec.finish_display(pic.target);
                return Err("codec emitted ReadyPicture without an active VideoSession".to_owned());
            };
            self.compute.convert_to_dmabuf(sess, &mut self.output, &req)
        };
        // Compute fence has already signaled; release display target immediately regardless of outcome.
        self.codec.finish_display(pic.target);

        let frame = conv?;
        Ok(VkOutputFrame {
            desc: frame.desc,
            owned_fds: frame.owned_fds,
            token: frame.token,
            pts_us: pic.pts_us,
            native_size: (pic.crop_w, pic.crop_h),
        })
    }

    /// Release a decoded [`ReadyPicture`] back to the codec without converting it to DMA-BUF.
    pub fn discard_picture(&mut self, pic: ReadyPicture) {
        self.codec.finish_display(pic.target);
    }

    /// Decode one encoded packet and append every display-ready zero-copy DMA-BUF frame to `out`.
    pub fn decode_packet(
        &mut self,
        data: &[u8],
        pts_us: i64,
        out: &mut Vec<VkOutputFrame>,
    ) -> Result<DecodeStatus, String> {
        let mut pics: Vec<ReadyPicture> = Vec::with_capacity(2);
        let status = self.decode_packet_raw(data, pts_us, &mut pics)?;
        self.emit_pictures(&pics, out)?;
        Ok(status)
    }

    /// Drain all buffered reorder frames at end-of-stream into `out`.
    pub fn flush(&mut self, out: &mut Vec<VkOutputFrame>) -> Result<(), String> {
        let mut pics: Vec<ReadyPicture> = Vec::new();
        self.flush_raw(&mut pics)?;
        self.emit_pictures(&pics, out)
    }

    /// Reset decoder DPB and reorder queues for a seek or loop wrap.
    pub fn reset(&mut self) -> Result<(), String> {
        self.codec.reset()
    }

    /// Return a previously leased DMA-BUF output-ring token for reuse.
    pub fn release_buffer(&mut self, token: u64) {
        self.output.release(token);
    }

    /// Drain DMA-BUF `buffer_id`s destroyed by the output ring so OpenGL texture caches
    /// can promptly drop their imported `EGLImage`s.
    pub fn take_evicted_buffers(&mut self) -> Vec<u64> {
        self.output.take_evicted_buffers()
    }

    /// Total `DEVICE_LOCAL` `VkDeviceMemory` bytes currently allocated by this decoder stream
    /// (active [`VideoSession`] plus DMA-BUF [`OutputRing`]).
    pub fn vram_bytes(&self) -> u64 {
        let sess_bytes = self.codec.session().map_or(0, VideoSession::vram_bytes);
        sess_bytes.saturating_add(self.output.vram_bytes())
    }

    /// Release idle DMA-BUF ring buffers, Tier-2 scratch, and transient decode staging
    /// while keeping compositor-held DMA-BUFs and active DPB state intact.
    pub fn trim_idle(&mut self) {
        self.output.trim_free();
        self.codec.trim_idle();
    }

    fn emit_pictures(&mut self, pics: &[ReadyPicture], out: &mut Vec<VkOutputFrame>) -> Result<(), String> {
        for (idx, &pic) in pics.iter().enumerate() {
            match self.convert_picture(pic) {
                Ok(frame) => out.push(frame),
                Err(err) => {
                    for &rem in &pics[idx + 1..] {
                        self.discard_picture(rem);
                    }
                    return Err(err);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_out_size_clamps_to_max_width_preserving_aspect_ratio() {
        assert_eq!(compute_out_size((3840, 2160), 0), (3840, 2160));
        assert_eq!(compute_out_size((3840, 2160), 2560), (2560, 1440));
        assert_eq!(compute_out_size((3840, 2160), 1920), (1920, 1080));
        assert_eq!(compute_out_size((1920, 1080), 1920), (1920, 1080));
        assert_eq!(compute_out_size((1280, 720), 1920), (1280, 720));
        assert_eq!(compute_out_size((1000, 10), 10), (10, 1));
    }

    #[test]
    fn vk_codec_ops_and_names_match_vulkan_constants() {
        assert_eq!(VkCodec::H264.codec_op(), vk::VK_VIDEO_CODEC_OPERATION_DECODE_H264_BIT_KHR);
        assert_eq!(VkCodec::H265.codec_op(), vk::VK_VIDEO_CODEC_OPERATION_DECODE_H265_BIT_KHR);
        assert_eq!(VkCodec::Vp9.codec_op(), vk::VK_VIDEO_CODEC_OPERATION_DECODE_VP9_BIT_KHR);
        assert_eq!(VkCodec::Av1.codec_op(), vk::VK_VIDEO_CODEC_OPERATION_DECODE_AV1_BIT_KHR);
        assert_eq!(VkCodec::H264.name(), "h264");
        assert_eq!(VkCodec::H265.name(), "h265");
        assert_eq!(VkCodec::Vp9.name(), "vp9");
        assert_eq!(VkCodec::Av1.name(), "av1");
    }
}
