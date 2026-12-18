//! Pure-Rust container demuxers for native Vulkan Video decoding: MP4/MOV (`re_mp4`)
//! and WebM/MKV (`matroska-demuxer`).
//!
//! Only the container index (`moov` for MP4, segment headers for MKV) is held in memory;
//! encoded samples are streamed from disk on demand. Packets emerge ready for stateless
//! parsers: H.264/HEVC in Annex-B with VPS/SPS/PPS before keyframes, AV1 with `av1C`
//! `configOBUs` prepended on keyframes when missing, and VP8/VP9 as stored.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

use super::bitstream::{self, NalConfig};

/// Video codec identified from container metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Codec {
    /// H.264 / AVC (`avc1`, `avc3`, `V_MPEG4/ISO/AVC`).
    H264,
    /// H.265 / HEVC (`hvc1`, `hev1`, `V_MPEGH/ISO/HEVC`).
    Hevc,
    /// VP9 (`vp09`, `V_VP9`).
    Vp9,
    /// AV1 (`av01`, `V_AV1`).
    Av1,
    /// VP8 (`vp08`, `V_VP8`).
    Vp8,
    /// Any other codec (falls back to `libmpv`).
    Other(String),
}

impl Codec {
    /// Numeric codec id for the Vulkan decoder (`1=H264, 2=HEVC, 3=VP9, 4=AV1`).
    pub(crate) fn vulkan_id(&self) -> Option<u32> {
        match self {
            Self::H264 => Some(1),
            Self::Hevc => Some(2),
            Self::Vp9 => Some(3),
            Self::Av1 => Some(4),
            Self::Vp8 | Self::Other(_) => None,
        }
    }

    /// Short display name for diagnostics.
    pub(crate) fn name(&self) -> &str {
        match self {
            Self::H264 => "h264",
            Self::Hevc => "hevc",
            Self::Vp9 => "vp9",
            Self::Av1 => "av1",
            Self::Vp8 => "vp8",
            Self::Other(other) => other,
        }
    }
}

/// MP4 edit-list (`elst`) playback span used for seamless looping and A/V sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EditSpan {
    /// Leading empty edit delay (`media_time < 0`) before the first displayed frame.
    pub(crate) lead_in: Duration,
    /// Media presentation timestamp (`media_time >= 0`) subtracted from raw sample CTS.
    pub(crate) media_start: Duration,
    /// Visible segment duration of one loop pass, when specified by the edit list.
    pub(crate) segment_duration: Option<Duration>,
    /// True when the edit list is at most leading empty edits followed by one media segment.
    pub(crate) simple: bool,
}

/// Container metadata discovered when opening a video file.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct VideoInfo {
    /// Announced display width in pixels (`0` if container omitted it).
    pub(crate) width: u32,
    /// Announced display height in pixels (`0` if container omitted it).
    pub(crate) height: u32,
    /// Playback duration of one loop pass, if known.
    pub(crate) duration: Option<Duration>,
    /// Estimated average frame rate in frames per second, if known.
    pub(crate) frame_rate: Option<f64>,
    /// Video codec.
    pub(crate) codec: Codec,
    /// Whether the container has at least one audio track (probed without reading audio tables).
    pub(crate) has_audio: bool,
    /// Parsed MP4 `elst` playback span (`None` for containers without an edit list).
    pub(crate) edit_span: Option<EditSpan>,
}

/// One encoded video packet ready for the decoder.
#[derive(Debug, Clone, Default)]
pub(crate) struct Packet {
    /// Encoded payload (Annex-B for H.264/HEVC, OBU stream for AV1, raw for VP8/VP9).
    pub(crate) data: Vec<u8>,
    /// Presentation timestamp in microseconds (adjusted by MP4 `elst`; may be negative for preroll).
    pub(crate) pts_us: i64,
    /// Clamped non-negative presentation timestamp (`Duration::from_micros(pts_us.max(0) as u64)`).
    pub(crate) pts: Duration,
    /// Whether this packet begins a random-access keyframe.
    pub(crate) keyframe: bool,
}

/// Common interface implemented by container demuxers.
pub(crate) trait Demuxer: Send {
    /// Container metadata.
    fn info(&self) -> &VideoInfo;

    /// Reads the next encoded video packet, returning `Ok(None)` at end of stream.
    fn next_packet(&mut self) -> Result<Option<Packet>, String>;

    /// Reads the next encoded video packet into `pkt`, reusing `pkt.data`'s capacity.
    fn next_packet_into(&mut self, pkt: &mut Packet) -> Result<bool, String>;

    /// Resets reading to the beginning of the stream for seamless looping.
    fn rewind(&mut self) -> Result<(), String>;

    /// Positions the demuxer at the nearest keyframe with presentation time `<= target`
    /// (falling back to stream start if no earlier keyframe is indexed).
    fn seek_keyframe(&mut self, target: Duration) -> Result<(), String>;

    /// Releases transient scratch buffers while paused or idle.
    fn idle(&mut self);

    /// End timestamp of the video frames actually observed so far (used for MKV/WebM files
    /// whose Segment duration reflects a longer audio track).
    fn frames_end(&self) -> Option<Duration> {
        None
    }

    /// Whether `info().duration` may come from another track (such as audio in WebM/MKV).
    fn duration_may_be_another_tracks(&self) -> bool {
        false
    }
}

/// How to convert a container sample into a decoder packet.
enum Framing {
    /// AVCC/HVCC length-prefixed NALs -> Annex-B.
    Nal(NalConfig),
    /// AV1 with out-of-band `configOBUs` (from `av1C` or MKV `CodecPrivate`).
    Av1(Vec<u8>),
    /// Pass-through (VP8, VP9, or AV1 without out-of-band `configOBUs`).
    Raw,
}

impl Framing {
    fn for_codec(codec: &Codec, config: Option<&[u8]>) -> Result<Self, String> {
        match codec {
            Codec::H264 => config
                .and_then(bitstream::parse_avcc)
                .map(Framing::Nal)
                .ok_or_else(|| "H.264 avcC missing or broken".to_owned()),
            Codec::Hevc => config
                .and_then(bitstream::parse_hvcc)
                .map(Framing::Nal)
                .ok_or_else(|| "HEVC hvcC missing or broken".to_owned()),
            Codec::Av1 => {
                Ok(config.and_then(bitstream::parse_av1c_config_obus).map_or(Framing::Raw, Framing::Av1))
            }
            _ => Ok(Framing::Raw),
        }
    }

    fn sniff_keyframe(&self, codec: &Codec, raw: &[u8]) -> bool {
        match (codec, self) {
            (Codec::H264, Framing::Nal(cfg)) => bitstream::avcc_is_keyframe(raw, cfg.length_size),
            (Codec::Hevc, Framing::Nal(cfg)) => bitstream::hvcc_is_keyframe(raw, cfg.length_size),
            (Codec::Av1, _) => bitstream::av1_is_keyframe(raw),
            (Codec::Vp9, _) => bitstream::vp9_is_keyframe(raw),
            (Codec::Vp8, _) => bitstream::vp8_is_keyframe(raw),
            _ => false,
        }
    }

    fn packet_into(&self, pkt: &mut Packet, pts_us: i64, keyframe: bool, scratch: &mut Vec<u8>) -> bool {
        match self {
            Framing::Nal(cfg) => {
                if bitstream::to_annexb_in_place(&mut pkt.data, cfg, keyframe, scratch).is_none() {
                    return false;
                }
            }
            Framing::Av1(config_obus) => {
                if keyframe {
                    bitstream::av1_prepend_config_obus(&mut pkt.data, config_obus, scratch);
                }
            }
            Framing::Raw => {}
        }
        pkt.pts_us = pts_us;
        pkt.pts = Duration::from_micros(pts_us.max(0) as u64);
        pkt.keyframe = keyframe;
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Container {
    Mp4,
    Matroska,
}

/// Sniffs the container format from magic bytes, falling back to the file extension.
fn sniff(path: &Path) -> Result<Container, String> {
    let mut head = [0u8; 12];
    let n = File::open(path).and_then(|mut f| f.read(&mut head)).map_err(|e| e.to_string())?;
    let head = &head[..n];
    if head.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
        return Ok(Container::Matroska);
    }
    if head.len() >= 8 && matches!(&head[4..8], b"ftyp" | b"moov" | b"mdat" | b"wide" | b"free" | b"skip") {
        return Ok(Container::Mp4);
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    match ext.as_str() {
        "mp4" | "m4v" | "mov" => Ok(Container::Mp4),
        "webm" | "mkv" => Ok(Container::Matroska),
        other => Err(format!("container .{other} is not supported")),
    }
}

/// Opens a pure-Rust container demuxer for `path` (MP4/MOV or WebM/MKV).
pub(crate) fn open(path: &Path) -> Result<Box<dyn Demuxer>, String> {
    Ok(match sniff(path)? {
        Container::Mp4 => Box::new(Mp4Demux::open(path)?),
        Container::Matroska => Box::new(MkvDemux::open(path)?),
    })
}

/// Computes an [`EditSpan`] from MP4 `elst` entries.
///
/// Note that `re_mp4` already normalizes each sample's `composition_timestamp` by
/// subtracting `min_composition_timestamp` (matching standard B-frame `elst` preroll
/// offsets), so packet timestamps start at `0` without subtracting `media_start` again.
fn parse_edit_span(
    edits: &[re_mp4::ElstEntry],
    movie_timescale: u32,
    track_timescale: u64,
) -> Option<EditSpan> {
    if edits.is_empty() {
        return None;
    }
    let mut lead_in_ticks = 0u64;
    let mut media_entry: Option<(u64, i64)> = None;
    let mut simple = true;

    for entry in edits {
        if entry.media_time < 0 {
            if media_entry.is_none() {
                lead_in_ticks = lead_in_ticks.saturating_add(entry.segment_duration);
            } else {
                simple = false;
                break;
            }
        } else if media_entry.is_none() {
            media_entry = Some((entry.segment_duration, entry.media_time));
        } else {
            simple = false;
            break;
        }
    }

    let lead_in = if movie_timescale > 0 && lead_in_ticks > 0 {
        Duration::try_from_secs_f64(lead_in_ticks as f64 / f64::from(movie_timescale)).unwrap_or_default()
    } else {
        Duration::ZERO
    };

    if !simple {
        return Some(EditSpan {
            lead_in,
            media_start: Duration::ZERO,
            segment_duration: None,
            simple: false,
        });
    }

    let Some((seg_ticks, media_time)) = media_entry else {
        return Some(EditSpan {
            lead_in,
            media_start: Duration::ZERO,
            segment_duration: None,
            simple: false,
        });
    };

    let media_start = if track_timescale > 0 && media_time > 0 {
        Duration::try_from_secs_f64(media_time as f64 / track_timescale as f64).unwrap_or_default()
    } else {
        Duration::ZERO
    };
    let segment_duration = if movie_timescale > 0 && seg_ticks > 0 {
        Duration::try_from_secs_f64(seg_ticks as f64 / f64::from(movie_timescale)).ok()
    } else {
        None
    };
    Some(EditSpan { lead_in, media_start, segment_duration, simple: true })
}

fn ticks_to_us(ticks: i64, timescale: u64) -> i64 {
    if timescale == 0 {
        return 0;
    }
    let scaled = (i128::from(ticks) * 1_000_000) / i128::from(timescale);
    scaled.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}

// ------------------------------------------------------------------ MP4 / MOV

/// MP4 / QuickTime demuxer backed by `re_mp4`.
pub(crate) struct Mp4Demux {
    file: BufReader<File>,
    /// Current stream offset of `file`, or `u64::MAX` when unknown.
    pos: u64,
    info: VideoInfo,
    framing: Framing,
    samples: Vec<re_mp4::Sample>,
    next: usize,
    scratch: Vec<u8>,
}

impl Mp4Demux {
    /// Opens an MP4/MOV file, indexing only the selected video track's sample table.
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| e.to_string())?;
        let size = file.metadata().map_err(|e| e.to_string())?.len();
        let mut reader = BufReader::new(file);
        // Only parse sample tables for video tracks: audio tracks can hold millions of tiny entries.
        let video =
            |trak: &re_mp4::TrakBox| trak.mdia.minf.stbl.stsd.kind() == Some(re_mp4::TrackKind::Video);
        let mp4 = re_mp4::Mp4::read_tracks(&mut reader, size, video).map_err(|e| format!("MP4: {e}"))?;

        let has_audio = mp4.has_audio_track();
        let movie_timescale = mp4.movie_timescale();
        // Prefer an enabled multi-frame video track over disabled or 1-frame poster/attached_pic
        // tracks, breaking ties by lowest track_id.
        let track = mp4
            .tracks()
            .values()
            .filter(|t| t.kind == Some(re_mp4::TrackKind::Video))
            .max_by_key(|t| {
                let enabled = t.trak(&mp4).tkhd.flags & (re_mp4::TrackFlag::TrackEnabled as u32) != 0;
                (enabled, t.samples.len() > 1, std::cmp::Reverse(t.track_id))
            })
            .ok_or_else(|| "no video track in MP4".to_owned())?;
        let id = track.track_id;
        let track_timescale = track.timescale;
        let track_duration_secs = (track_timescale > 0 && track.duration > 0)
            .then(|| track.duration as f64 / track_timescale as f64);
        let width = u32::from(track.width);
        let height = u32::from(track.height);

        let codec = codec_from_mp4(track, &mp4);
        let config = track.raw_codec_config(&mp4);
        let framing = Framing::for_codec(&codec, config.as_deref())?;

        let (samples, edits) =
            mp4.into_tracks().remove(&id).map(|t| (t.samples, t.edits)).unwrap_or_default();

        let edit_span = parse_edit_span(&edits, movie_timescale, track_timescale);
        let raw_duration = track_duration_secs.and_then(|secs| Duration::try_from_secs_f64(secs).ok());
        let duration = edit_span.filter(|e| e.simple).and_then(|e| e.segment_duration).or(raw_duration);
        let frame_rate = track_duration_secs
            .filter(|secs| *secs > 0.0 && samples.len() >= 2)
            .map(|secs| samples.len() as f64 / secs)
            .filter(|fps| fps.is_finite() && *fps > 0.0);

        let info = VideoInfo { width, height, duration, frame_rate, codec, has_audio, edit_span };
        let pos = reader.stream_position().unwrap_or(u64::MAX);
        Ok(Self { file: reader, pos, info, framing, samples, next: 0, scratch: Vec::new() })
    }

    fn sample_pts_us(sample: &re_mp4::Sample) -> i64 {
        ticks_to_us(sample.composition_timestamp, sample.timescale)
    }
}

fn codec_from_mp4(track: &re_mp4::Track, mp4: &re_mp4::Mp4) -> Codec {
    use re_mp4::StsdBoxContent as S;
    match &track.trak(mp4).mdia.minf.stbl.stsd.contents {
        S::Av01(_) => Codec::Av1,
        S::Avc1(_) | S::Avc3(_) => Codec::H264,
        S::Hev1(_) | S::Hvc1(_) => Codec::Hevc,
        S::Vp08(_) => Codec::Vp8,
        S::Vp09(_) => Codec::Vp9,
        other => Codec::Other(format!("{other:?}").chars().take(16).collect()),
    }
}

impl Demuxer for Mp4Demux {
    fn info(&self) -> &VideoInfo {
        &self.info
    }

    fn next_packet(&mut self) -> Result<Option<Packet>, String> {
        let mut pkt = Packet::default();
        Ok(self.next_packet_into(&mut pkt)?.then_some(pkt))
    }

    fn next_packet_into(&mut self, pkt: &mut Packet) -> Result<bool, String> {
        while let Some(s) = self.samples.get(self.next).copied() {
            self.next += 1;
            if s.size == 0 || s.size > 256 * 1024 * 1024 {
                continue;
            }
            if self.pos != s.offset {
                let cur = self.pos;
                self.pos = u64::MAX;
                if cur != u64::MAX && s.offset > cur && s.offset - cur <= 4096 {
                    self.file.seek_relative((s.offset - cur) as i64).map_err(|e| e.to_string())?;
                } else {
                    self.file.seek(SeekFrom::Start(s.offset)).map_err(|e| e.to_string())?;
                }
            }
            self.pos = u64::MAX;
            pkt.data.resize(s.size as usize, 0);
            self.file.read_exact(&mut pkt.data).map_err(|e| format!("MP4 sample {}: {e}", s.id))?;
            self.pos = s.offset.saturating_add(s.size);
            let pts_us = Self::sample_pts_us(&s);
            if self.framing.packet_into(pkt, pts_us, s.is_sync, &mut self.scratch) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn rewind(&mut self) -> Result<(), String> {
        self.next = 0;
        Ok(())
    }

    fn seek_keyframe(&mut self, target: Duration) -> Result<(), String> {
        let target_us = target.as_micros().min(i64::MAX as u128) as i64;
        let mut best = 0usize;
        for (idx, sample) in self.samples.iter().enumerate() {
            if sample.is_sync && Self::sample_pts_us(sample) <= target_us {
                best = idx;
            }
        }
        self.next = best;
        Ok(())
    }

    fn idle(&mut self) {
        self.scratch = Vec::new();
    }
}

// ------------------------------------------------------------------ WebM / MKV

/// WebM / Matroska demuxer backed by `matroska-demuxer`.
pub(crate) struct MkvDemux {
    mkv: matroska_demuxer::MatroskaFile<BufReader<File>>,
    /// Kept open so rewind re-reads the same inode even if the path is replaced.
    file: File,
    track: u64,
    /// Nanoseconds per Matroska timestamp tick.
    scale_ns: u64,
    info: VideoInfo,
    framing: Framing,
    /// Header-removal bytes prepended to each frame (Matroska `ContentCompAlgo::Stripping`).
    stripped: Vec<u8>,
    frame: matroska_demuxer::Frame,
    scratch: Vec<u8>,
    /// True before the first video frame after open, rewind, or seek.
    first: bool,
    /// Track `DefaultDuration` in nanoseconds, if present.
    default_ns: Option<u64>,
    frames_end: Option<Duration>,
    others: bool,
}

impl MkvDemux {
    /// Opens a WebM/MKV file and selects the primary video track.
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| e.to_string())?;
        let mkv = Self::read(&file)?;

        let has_audio = mkv.tracks().iter().any(|t| t.track_type() == matroska_demuxer::TrackType::Audio);
        // Prefer a video track with a known codec over an attached still/cover track
        // (e.g. V_MJPEG / V_PNG), falling back to the first video track for Other reporting.
        let entry = mkv
            .tracks()
            .iter()
            .filter(|t| t.track_type() == matroska_demuxer::TrackType::Video)
            .find(|t| !matches!(codec_from_mkv(t.codec_id()), Codec::Other(_)))
            .or_else(|| mkv.tracks().iter().find(|t| t.track_type() == matroska_demuxer::TrackType::Video))
            .ok_or_else(|| "no video track in MKV".to_owned())?;

        let codec = codec_from_mkv(entry.codec_id());
        let stripped = Stripped::from_track(entry)?;
        let private = entry.codec_private().map(|private| [&stripped.private[..], private].concat());
        let framing = Framing::for_codec(&codec, private.as_deref())?;
        let (width, height) = entry
            .video()
            .map(|v| (v.pixel_width().get() as u32, v.pixel_height().get() as u32))
            .unwrap_or((0, 0));
        let scale_ns = mkv.info().timestamp_scale().get();
        let duration = mkv
            .info()
            .duration()
            .filter(|d| *d > 0.0)
            .and_then(|d| Duration::try_from_secs_f64(d * scale_ns as f64 / 1e9).ok());
        let track = entry.track_number().get();
        let default_ns = entry.default_duration().map(|d| d.get());
        let frame_rate = default_ns.filter(|ns| *ns > 0).map(|ns| 1e9 / ns as f64);
        let others = mkv.tracks().len() > 1;

        Ok(Self {
            info: VideoInfo { width, height, duration, frame_rate, codec, has_audio, edit_span: None },
            framing,
            stripped: stripped.frames,
            track,
            scale_ns,
            frame: Default::default(),
            scratch: Vec::new(),
            first: true,
            default_ns,
            frames_end: None,
            others,
            mkv,
            file,
        })
    }

    fn read(file: &File) -> Result<matroska_demuxer::MatroskaFile<BufReader<File>>, String> {
        let mut file = file.try_clone().map_err(|e| e.to_string())?;
        file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
        matroska_demuxer::MatroskaFile::open(BufReader::new(file)).map_err(|e| format!("MKV: {e}"))
    }
}

/// Matroska `ContentEncodings` header-stripping prefix; rejects compressed or encrypted tracks.
#[derive(Default)]
struct Stripped {
    frames: Vec<u8>,
    private: Vec<u8>,
}

impl Stripped {
    const FRAMES: u64 = 1;
    const PRIVATE: u64 = 2;

    fn from_track(entry: &matroska_demuxer::TrackEntry) -> Result<Self, String> {
        use matroska_demuxer::{ContentCompAlgo, ContentEncAlgo, ContentEncodingValue};

        let mut applied = entry
            .content_encodings()
            .unwrap_or_default()
            .iter()
            .filter(|e| e.scope() & (Self::FRAMES | Self::PRIVATE) != 0);
        let Some(encoding) = applied.next() else {
            return Ok(Self::default());
        };
        if applied.next().is_some() {
            return Err("MKV: the video track has several content encodings, not supported".to_owned());
        }
        let bytes = match encoding.encoding() {
            ContentEncodingValue::Compression(c) if c.algo() == ContentCompAlgo::Stripping => {
                c.settings().unwrap_or_default().to_vec()
            }
            ContentEncodingValue::Compression(c) => {
                return Err(format!("MKV: the video track is compressed ({:?}), not supported", c.algo()));
            }
            ContentEncodingValue::Encryption(e) if e.algo() == ContentEncAlgo::NotEncrypted => Vec::new(),
            ContentEncodingValue::Encryption(_) => {
                return Err("MKV: the video track is encrypted".to_owned());
            }
            ContentEncodingValue::Unknown => {
                return Err("MKV: the video track has an unknown content encoding".to_owned());
            }
        };
        let scope = |bit| if encoding.scope() & bit != 0 { bytes.clone() } else { Vec::new() };
        Ok(Self { frames: scope(Self::FRAMES), private: scope(Self::PRIVATE) })
    }
}

fn codec_from_mkv(id: &str) -> Codec {
    match id {
        "V_AV1" => Codec::Av1,
        "V_MPEG4/ISO/AVC" => Codec::H264,
        "V_MPEGH/ISO/HEVC" => Codec::Hevc,
        "V_VP8" => Codec::Vp8,
        "V_VP9" => Codec::Vp9,
        other => Codec::Other(other.to_owned()),
    }
}

impl Demuxer for MkvDemux {
    fn info(&self) -> &VideoInfo {
        &self.info
    }

    fn next_packet(&mut self) -> Result<Option<Packet>, String> {
        let mut pkt = Packet::default();
        Ok(self.next_packet_into(&mut pkt)?.then_some(pkt))
    }

    fn next_packet_into(&mut self, pkt: &mut Packet) -> Result<bool, String> {
        loop {
            let more = self.mkv.next_frame(&mut self.frame).map_err(|e| format!("MKV: {e}"))?;
            if !more {
                return Ok(false);
            }
            if self.frame.track != self.track {
                continue;
            }
            let pts_ns = self.frame.timestamp.saturating_mul(self.scale_ns);
            let pts = Duration::from_nanos(pts_ns);
            let own = self
                .frame
                .duration
                .map(|d| d.saturating_mul(self.scale_ns))
                .or(self.default_ns)
                .map(|ns| pts.saturating_add(Duration::from_nanos(ns)));
            self.frames_end = self.frames_end.max(own);
            pkt.data.clear();
            if !self.stripped.is_empty() {
                pkt.data.extend_from_slice(&self.stripped);
            }
            pkt.data.extend_from_slice(&self.frame.data);
            // `is_keyframe` is only populated for SimpleBlock; for BlockGroup sniff raw
            // headers so mid-stream keyframes still get parameter sets / configOBUs.
            let key = self
                .frame
                .is_keyframe
                .unwrap_or_else(|| self.first || self.framing.sniff_keyframe(&self.info.codec, &pkt.data));
            self.first = false;
            let pts_us = (pts_ns / 1_000).min(i64::MAX as u64) as i64;
            if self.framing.packet_into(pkt, pts_us, key, &mut self.scratch) {
                return Ok(true);
            }
        }
    }

    fn rewind(&mut self) -> Result<(), String> {
        self.first = true;
        self.frames_end = None;
        self.mkv = Self::read(&self.file)?;
        Ok(())
    }

    fn seek_keyframe(&mut self, _target: Duration) -> Result<(), String> {
        // `MatroskaFile::seek`'s narrow phase discards frames strictly before `target`,
        // which can skip the preceding keyframe and corrupt inter-frame decode. Rewinding
        // to the stream start guarantees a valid keyframe for the caller to decode forward.
        self.rewind()
    }

    fn idle(&mut self) {
        self.scratch = Vec::new();
        self.frame.data = Vec::new();
    }

    fn frames_end(&self) -> Option<Duration> {
        self.frames_end
    }

    fn duration_may_be_another_tracks(&self) -> bool {
        self.others
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + body.len());
        out.extend_from_slice(&((8 + body.len()) as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out
    }

    fn full_bx(kind: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
        let mut payload = Vec::with_capacity(4 + body.len());
        payload.push(version);
        payload.extend_from_slice(&flags.to_be_bytes()[1..]);
        payload.extend_from_slice(body);
        bx(kind, &payload)
    }

    fn visual_entry(kind: &[u8; 4], w: u16, h: u16, children: &[u8]) -> Vec<u8> {
        let mut body = vec![0u8; 78];
        body[6..8].copy_from_slice(&1u16.to_be_bytes());
        body[24..26].copy_from_slice(&w.to_be_bytes());
        body[26..28].copy_from_slice(&h.to_be_bytes());
        body[28..32].copy_from_slice(&0x0048_0000u32.to_be_bytes());
        body[32..36].copy_from_slice(&0x0048_0000u32.to_be_bytes());
        body[40..42].copy_from_slice(&1u16.to_be_bytes());
        body[74..76].copy_from_slice(&0x0018u16.to_be_bytes());
        body[76..78].copy_from_slice(&0xFFFFu16.to_be_bytes());
        body.extend_from_slice(children);
        bx(kind, &body)
    }

    #[allow(clippy::too_many_arguments)]
    fn build_mp4_trak(
        track_id: u32,
        flags: u32,
        width: u16,
        height: u16,
        timescale: u32,
        duration: u32,
        entry: &[u8],
        samples: &[(&[u8], u32, i32, bool)],
        sample_offsets: &[u32],
        elst_entries: &[(u32, i32)],
    ) -> Vec<u8> {
        let mut tkhd = vec![0u8; 80];
        tkhd[8..12].copy_from_slice(&track_id.to_be_bytes());
        tkhd[16..20].copy_from_slice(&duration.to_be_bytes());
        tkhd[72..76].copy_from_slice(&(u32::from(width) << 16).to_be_bytes());
        tkhd[76..80].copy_from_slice(&(u32::from(height) << 16).to_be_bytes());
        let tkhd = full_bx(b"tkhd", 0, flags, &tkhd);

        let mut mdhd = vec![0u8; 20];
        mdhd[8..12].copy_from_slice(&timescale.to_be_bytes());
        mdhd[12..16].copy_from_slice(&duration.to_be_bytes());
        let mdhd = full_bx(b"mdhd", 0, 0, &mdhd);

        let mut hdlr = vec![0u8; 21];
        hdlr[4..8].copy_from_slice(b"vide");
        let hdlr = full_bx(b"hdlr", 0, 0, &hdlr);

        let mut stsd_body = 1u32.to_be_bytes().to_vec();
        stsd_body.extend_from_slice(entry);
        let stsd = full_bx(b"stsd", 0, 0, &stsd_body);

        let mut stts_body = (samples.len() as u32).to_be_bytes().to_vec();
        for &(_, delta, _, _) in samples {
            stts_body.extend_from_slice(&1u32.to_be_bytes());
            stts_body.extend_from_slice(&delta.to_be_bytes());
        }
        let stts = full_bx(b"stts", 0, 0, &stts_body);

        let has_ctts = samples.iter().any(|&(_, _, cts_off, _)| cts_off != 0);
        let ctts = if has_ctts {
            let mut body = (samples.len() as u32).to_be_bytes().to_vec();
            for &(_, _, cts_off, _) in samples {
                body.extend_from_slice(&1u32.to_be_bytes());
                body.extend_from_slice(&cts_off.to_be_bytes());
            }
            full_bx(b"ctts", 1, 0, &body)
        } else {
            Vec::new()
        };

        let mut stsc_body = 1u32.to_be_bytes().to_vec();
        stsc_body.extend_from_slice(&1u32.to_be_bytes());
        stsc_body.extend_from_slice(&1u32.to_be_bytes());
        stsc_body.extend_from_slice(&1u32.to_be_bytes());
        let stsc = full_bx(b"stsc", 0, 0, &stsc_body);

        let mut stsz_body = 0u32.to_be_bytes().to_vec();
        stsz_body.extend_from_slice(&(samples.len() as u32).to_be_bytes());
        for &(data, _, _, _) in samples {
            stsz_body.extend_from_slice(&(data.len() as u32).to_be_bytes());
        }
        let stsz = full_bx(b"stsz", 0, 0, &stsz_body);

        let mut stco_body = (sample_offsets.len() as u32).to_be_bytes().to_vec();
        for &off in sample_offsets {
            stco_body.extend_from_slice(&off.to_be_bytes());
        }
        let stco = full_bx(b"stco", 0, 0, &stco_body);

        let syncs: Vec<u32> = samples
            .iter()
            .enumerate()
            .filter_map(|(i, &(_, _, _, sync))| sync.then_some((i + 1) as u32))
            .collect();
        let stss = if syncs.len() < samples.len() {
            let mut body = (syncs.len() as u32).to_be_bytes().to_vec();
            for s in syncs {
                body.extend_from_slice(&s.to_be_bytes());
            }
            full_bx(b"stss", 0, 0, &body)
        } else {
            Vec::new()
        };

        let dref = full_bx(b"dref", 0, 0, &[&1u32.to_be_bytes()[..], &full_bx(b"url ", 0, 1, &[])].concat());
        let dinf = bx(b"dinf", &dref);
        let stbl = bx(b"stbl", &[stsd, stts, ctts, stsc, stsz, stco, stss].concat());
        let minf = bx(b"minf", &[dinf, stbl].concat());
        let mdia = bx(b"mdia", &[mdhd, hdlr, minf].concat());

        let edts = if elst_entries.is_empty() {
            Vec::new()
        } else {
            let mut elst_body = (elst_entries.len() as u32).to_be_bytes().to_vec();
            for &(seg_dur, media_time) in elst_entries {
                elst_body.extend_from_slice(&seg_dur.to_be_bytes());
                elst_body.extend_from_slice(&media_time.to_be_bytes());
                elst_body.extend_from_slice(&1u16.to_be_bytes());
                elst_body.extend_from_slice(&0u16.to_be_bytes());
            }
            bx(b"edts", &full_bx(b"elst", 0, 0, &elst_body))
        };

        bx(b"trak", &[tkhd, edts, mdia].concat())
    }

    fn build_mp4_file(
        mvhd_timescale: u32,
        mvhd_duration: u32,
        mdat_payload: &[u8],
        traks: &[Vec<u8>],
    ) -> Vec<u8> {
        let ftyp = bx(b"ftyp", b"isom\x00\x00\x02\x00isom");
        let mdat = bx(b"mdat", mdat_payload);
        let mut mvhd = vec![0u8; 96];
        mvhd[8..12].copy_from_slice(&mvhd_timescale.to_be_bytes());
        mvhd[12..16].copy_from_slice(&mvhd_duration.to_be_bytes());
        let mvhd = full_bx(b"mvhd", 0, 0, &mvhd);
        let mut moov_body = mvhd;
        for t in traks {
            moov_body.extend_from_slice(t);
        }
        let moov = bx(b"moov", &moov_body);
        [ftyp, mdat, moov].concat()
    }

    fn audio_trak(track_id: u32) -> Vec<u8> {
        let mut tkhd = vec![0u8; 80];
        tkhd[8..12].copy_from_slice(&track_id.to_be_bytes());
        let tkhd = full_bx(b"tkhd", 0, 1, &tkhd);
        let mut hdlr = vec![0u8; 21];
        hdlr[4..8].copy_from_slice(b"soun");
        let hdlr = full_bx(b"hdlr", 0, 0, &hdlr);
        let mdhd = full_bx(b"mdhd", 0, 0, &[0u8; 20]);
        let stsd = full_bx(b"stsd", 0, 0, &0u32.to_be_bytes());
        let stts = full_bx(b"stts", 0, 0, &0u32.to_be_bytes());
        let stsc = full_bx(b"stsc", 0, 0, &0u32.to_be_bytes());
        let stsz = full_bx(b"stsz", 0, 0, &[0u8; 8]);
        let stco = full_bx(b"stco", 0, 0, &0u32.to_be_bytes());
        let dref = full_bx(b"dref", 0, 0, &[&1u32.to_be_bytes()[..], &full_bx(b"url ", 0, 1, &[])].concat());
        let dinf = bx(b"dinf", &dref);
        let stbl = bx(b"stbl", &[stsd, stts, stsc, stsz, stco].concat());
        let minf = bx(b"minf", &[dinf, stbl].concat());
        let mdia = bx(b"mdia", &[mdhd, hdlr, minf].concat());
        bx(b"trak", &[tkhd, mdia].concat())
    }

    #[test]
    fn mp4_elst_pts_adjustment_and_keyframe_seek() {
        // Two GOPs of H.264 with B-frame CTS offset (elst media_time = 2002 @ 60000 timescale)
        // plus a 41ms leading empty edit (media_time = -1 @ 1000 movie timescale) + audio track.
        // H.264 Main profile (0x4d) avcC with 1 SPS and 1 PPS.
        let mut avcc = vec![1, 0x4d, 0x40, 0x28, 0xff, 0xe1];
        avcc.extend_from_slice(&3u16.to_be_bytes());
        avcc.extend_from_slice(&[0x67, 0x4d, 0x40]);
        avcc.push(1);
        avcc.extend_from_slice(&2u16.to_be_bytes());
        avcc.extend_from_slice(&[0x68, 0xeb]);
        let entry = visual_entry(b"avc1", 1920, 1080, &bx(b"avcC", &avcc));

        let idr0: &[u8] = &[0, 0, 0, 2, 0x65, 0x01];
        let delta1: &[u8] = &[0, 0, 0, 2, 0x41, 0x02];
        let idr2: &[u8] = &[0, 0, 0, 2, 0x65, 0x03];
        let delta3: &[u8] = &[0, 0, 0, 2, 0x41, 0x04];

        let mut mdat_data = Vec::new();
        let ftyp_and_mdat_hdr = 20u32 + 8; // ftyp (20B) + mdat header (8B)
        let mut offsets = Vec::new();
        for pkt in [idr0, delta1, idr2, delta3] {
            offsets.push(ftyp_and_mdat_hdr + mdat_data.len() as u32);
            mdat_data.extend_from_slice(pkt);
        }

        // DTS = 0, 1001, 2002, 3003; CTS offset = +2002 on all -> raw CTS = 2002, 3003, 4004, 5005.
        let samples = [
            (idr0, 1001u32, 2002i32, true),
            (delta1, 1001, 2002, false),
            (idr2, 1001, 2002, true),
            (delta3, 1001, 2002, false),
        ];
        // Leading empty edit 41ms + visible segment 67ms starting at media_time 2002.
        let elst = [(41u32, -1i32), (67u32, 2002i32)];
        let vtrak = build_mp4_trak(1, 3, 1920, 1080, 60_000, 4004, &entry, &samples, &offsets, &elst);
        let atrak = audio_trak(2);
        let bytes = build_mp4_file(1000, 108, &mdat_data, &[vtrak, atrak]);

        let path = std::env::temp_dir().join(format!("wepaper-demux-elst-{}.mp4", std::process::id()));
        std::fs::write(&path, &bytes).unwrap();
        let mut d = open(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        let info = d.info().clone();
        assert_eq!(info.codec, Codec::H264);
        assert_eq!(info.codec.vulkan_id(), Some(1));
        assert_eq!((info.width, info.height), (1920, 1080));
        assert!(info.has_audio);
        assert_eq!(info.duration, Some(Duration::from_millis(67)));
        let span = info.edit_span.expect("elst parsed");
        assert!(span.simple);
        assert_eq!(span.lead_in, Duration::from_millis(41));
        assert_eq!(span.segment_duration, Some(Duration::from_millis(67)));
        assert!((info.frame_rate.unwrap() - 59.94).abs() < 0.2);

        // First displayed frame aligns to pts_us == 0 after subtracting elst media_time 2002.
        let p0 = d.next_packet().unwrap().unwrap();
        assert!(p0.keyframe);
        assert_eq!(p0.pts_us, 0);
        assert!(p0.data.starts_with(&[0, 0, 0, 1, 0x67, 0x4d, 0x40]));
        let p1 = d.next_packet().unwrap().unwrap();
        assert!(!p1.keyframe);
        assert_eq!(p1.pts_us, 16_683); // 1001 / 60000 s
        let p2 = d.next_packet().unwrap().unwrap();
        assert!(p2.keyframe);
        assert_eq!(p2.pts_us, 33_366); // 2002 / 60000 s

        // Seek to 40ms lands on keyframe index 2 (33.366ms), NOT delta frame 3.
        d.seek_keyframe(Duration::from_millis(40)).unwrap();
        let sought = d.next_packet().unwrap().unwrap();
        assert!(sought.keyframe);
        assert_eq!(sought.pts_us, 33_366);

        // Seek to 20ms lands on keyframe index 0 (0ms).
        d.seek_keyframe(Duration::from_millis(20)).unwrap();
        let sought0 = d.next_packet().unwrap().unwrap();
        assert!(sought0.keyframe);
        assert_eq!(sought0.pts_us, 0);
    }

    #[test]
    fn mp4_av01_colr_before_av1c_and_attached_pic_skip() {
        let seq = [0x0au8, 0x03, 0x00, 0x00, 0x00];
        let mut av1c = vec![0x81, 0x04, 0x0c, 0x00];
        av1c.extend_from_slice(&seq);
        let colr = bx(b"colr", b"nclx\x00\x01\x00\x01\x00\x01\x00");
        let av01_entry = visual_entry(b"av01", 3840, 2160, &[colr, bx(b"av1C", &av1c)].concat());
        let poster_entry = visual_entry(b"av01", 640, 360, &bx(b"av1C", &av1c));

        let frame0: &[u8] = &[0x32, 0x02, 0x00, 0xaa];
        let frame1: &[u8] = &[0x32, 0x02, 0x20, 0xbb];
        let poster: &[u8] = &[0x32, 0x02, 0x00, 0xff];

        let base = 20u32 + 8;
        let mdat = [poster, frame0, frame1].concat();
        let poster_trak = build_mp4_trak(
            1,
            3,
            640,
            360,
            1000,
            1000,
            &poster_entry,
            &[(poster, 1000, 0, true)],
            &[base],
            &[],
        );
        let main_trak = build_mp4_trak(
            2,
            3,
            3840,
            2160,
            24_000,
            2000,
            &av01_entry,
            &[(frame0, 1000, 0, true), (frame1, 1000, 0, false)],
            &[base + poster.len() as u32, base + (poster.len() + frame0.len()) as u32],
            &[],
        );
        let bytes = build_mp4_file(1000, 83, &mdat, &[poster_trak, main_trak]);

        let path = std::env::temp_dir().join(format!("wepaper-demux-av1-{}.mp4", std::process::id()));
        std::fs::write(&path, &bytes).unwrap();
        let mut d = open(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        assert_eq!(d.info().codec, Codec::Av1);
        assert_eq!((d.info().width, d.info().height), (3840, 2160));
        assert!(!d.info().has_audio);

        let p0 = d.next_packet().unwrap().unwrap();
        assert!(p0.keyframe);
        assert_eq!(p0.data, [seq.as_slice(), frame0].concat());
        let p1 = d.next_packet().unwrap().unwrap();
        assert!(!p1.keyframe);
        assert_eq!(p1.data, frame1);
    }

    #[test]
    fn mkv_blockgroup_keyframe_sniff_and_rewind() {
        fn el(id: &[u8], body: &[u8]) -> Vec<u8> {
            let mut v = id.to_vec();
            v.push(0x01);
            v.extend_from_slice(&(body.len() as u64).to_be_bytes()[1..]);
            v.extend_from_slice(body);
            v
        }
        fn uint(id: &[u8], n: u64) -> Vec<u8> {
            el(id, &n.to_be_bytes())
        }

        let seq = [0x0au8, 0x03, 0x00, 0x00, 0x00];
        let mut av1c = vec![0x81, 0x04, 0x0c, 0x00];
        av1c.extend_from_slice(&seq);

        let header = [
            uint(&[0x42, 0x86], 1),
            uint(&[0x42, 0xF7], 1),
            uint(&[0x42, 0xF2], 4),
            uint(&[0x42, 0xF3], 8),
            el(&[0x42, 0x82], b"matroska"),
            uint(&[0x42, 0x87], 4),
            uint(&[0x42, 0x85], 2),
        ]
        .concat();
        let info = [
            uint(&[0x2A, 0xD7, 0xB1], 1_000_000),
            el(&[0x44, 0x89], &100.0f64.to_be_bytes()),
            el(&[0x4D, 0x80], b"test"),
            el(&[0x57, 0x41], b"test"),
        ]
        .concat();
        let size = [uint(&[0xB0], 1280), uint(&[0xBA], 720)].concat();
        let vtrack = [
            uint(&[0xD7], 1),
            uint(&[0x73, 0xC5], 1),
            uint(&[0x83], 1),
            el(&[0x86], b"V_AV1"),
            uint(&[0x23, 0xE3, 0x83], 33_333_333), // 30 fps DefaultDuration
            el(&[0xE0], &size),
            el(&[0x63, 0xA2], &av1c),
        ]
        .concat();
        let tracks = el(&[0xAE], &vtrack);

        let kf: &[u8] = &[0x32, 0x02, 0x00, 0x11];
        let pf: &[u8] = &[0x32, 0x02, 0x20, 0x22];
        // BlockGroup (0xA0) -> Block (0xA1): matroska-demuxer yields is_keyframe == None.
        let bg = |at: u16, payload: &[u8]| {
            let [hi, lo] = at.to_be_bytes();
            let block = el(&[0xA1], &[&[0x81, hi, lo, 0x00][..], payload].concat());
            el(&[0xA0], &block)
        };
        let cluster = [uint(&[0xE7], 0), bg(0, kf), bg(33, pf), bg(66, kf)].concat();
        let segment = [
            el(&[0x15, 0x49, 0xA9, 0x66], &info),
            el(&[0x16, 0x54, 0xAE, 0x6B], &tracks),
            el(&[0x1F, 0x43, 0xB6, 0x75], &cluster),
        ]
        .concat();
        let file = [el(&[0x1A, 0x45, 0xDF, 0xA3], &header), el(&[0x18, 0x53, 0x80, 0x67], &segment)].concat();

        let path = std::env::temp_dir().join(format!("wepaper-demux-bg-{}.mkv", std::process::id()));
        std::fs::write(&path, &file).unwrap();
        let mut d = open(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        assert_eq!(d.info().codec, Codec::Av1);
        assert!(!d.info().has_audio);
        assert!((d.info().frame_rate.unwrap() - 30.0).abs() < 0.1);

        let p0 = d.next_packet().unwrap().unwrap();
        assert!(p0.keyframe);
        assert_eq!(p0.data, [seq.as_slice(), kf].concat());
        let p1 = d.next_packet().unwrap().unwrap();
        assert!(!p1.keyframe);
        assert_eq!(p1.data, pf);
        let p2 = d.next_packet().unwrap().unwrap();
        assert!(p2.keyframe, "mid-stream BlockGroup keyframe sniffed");
        assert_eq!(p2.data, [seq.as_slice(), kf].concat());

        // Cue-less seek falls back cleanly to stream start.
        d.seek_keyframe(Duration::from_millis(50)).unwrap();
        let r0 = d.next_packet().unwrap().unwrap();
        assert_eq!(r0.pts, Duration::ZERO);
    }

    #[test]
    fn real_workshop_mp4_demux_smoke() {
        let Some(video_path) = crate::locate::steam_libraries().into_iter().find_map(|lib| {
            let workshop = lib.join("steamapps/workshop/content/431960");
            std::fs::read_dir(workshop).ok()?.flatten().find_map(|entry| {
                std::fs::read_dir(entry.path()).ok()?.flatten().find_map(|f| {
                    let p = f.path();
                    matches!(p.extension().and_then(|e| e.to_str()), Some("mp4")).then_some(p)
                })
            })
        }) else {
            return;
        };
        let mut d = open(&video_path).expect("workshop mp4 opens");
        assert!(d.info().width > 0 && d.info().height > 0);
        assert!(d.info().codec.vulkan_id().is_some());
        let first = d.next_packet().unwrap().expect("first packet");
        assert!(first.keyframe);
        assert!(!first.data.is_empty());
        d.seek_keyframe(Duration::from_secs(1)).unwrap();
        let after_seek = d.next_packet().unwrap().expect("packet after seek");
        assert!(after_seek.keyframe);
    }
}
