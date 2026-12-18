// Copyright 2023 The ChromiumOS Authors
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Stateless decoders.
//!
//! Stateless here refers to the backend API targeted by these decoders. The decoders themselves
//! hold the decoding state so the backend doesn't need to.

pub mod av1;
pub mod h264;
pub mod h265;

use std::fmt;

use crate::decoder::BlockingMode;
use crate::decoder::DecodedHandle;
use crate::decoder::DecoderEvent;
use crate::decoder::DynDecodedHandle;
use crate::decoder::ReadyFramesQueue;
use crate::decoder::StreamInfo;
use crate::Resolution;

/// Error returned by `new_picture` methods of the backend, usually to indicate which kind of
/// resource is needed before the picture can be successfully created.
#[derive(Debug)]
pub enum NewPictureError {
    /// Indicates that the backend needs one output buffer to be returned to the pool before it can
    /// proceed.
    OutOfOutputBuffers,
    /// An unrecoverable backend error has occurred.
    BackendError(String),
}

impl fmt::Display for NewPictureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfOutputBuffers => {
                write!(f, "need one output buffer to be returned before operation can proceed")
            }
            Self::BackendError(err) => f.write_str(err),
        }
    }
}

impl std::error::Error for NewPictureError {}

impl From<String> for NewPictureError {
    fn from(err: String) -> Self {
        Self::BackendError(err)
    }
}

impl From<&str> for NewPictureError {
    fn from(err: &str) -> Self {
        Self::BackendError(err.to_string())
    }
}

impl From<StatelessBackendError> for NewPictureError {
    fn from(err: StatelessBackendError) -> Self {
        match err {
            StatelessBackendError::Other(msg) => Self::BackendError(msg),
        }
    }
}

pub type NewPictureResult<T> = Result<T, NewPictureError>;

/// Error returned by stateless backend methods.
#[derive(Debug)]
pub enum StatelessBackendError {
    Other(String),
}

impl fmt::Display for StatelessBackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Other(err) => f.write_str(err),
        }
    }
}

impl std::error::Error for StatelessBackendError {}

impl From<String> for StatelessBackendError {
    fn from(err: String) -> Self {
        Self::Other(err)
    }
}

impl From<&str> for StatelessBackendError {
    fn from(err: &str) -> Self {
        Self::Other(err.to_string())
    }
}

/// Result type returned by stateless backend methods.
pub type StatelessBackendResult<T> = Result<T, StatelessBackendError>;

/// Decoder implementations use this enum to represent their decoding state.
#[derive(Clone, Default)]
enum DecodingState<F> {
    /// Decoder will ignore all input until format and resolution information passes by.
    #[default]
    AwaitingStreamInfo,
    /// Decoder is stopped until the client has confirmed the output format.
    AwaitingFormat(F),
    /// Decoder is currently decoding input.
    Decoding,
    /// Decoder has been reset after a flush, and can resume with the current parameters after
    /// seeing a key frame.
    Reset,
    /// Decoder has recently seen a DRC frame and is flushing and waiting for all frames to be
    /// output before performing the DRC operation.
    FlushingForDRC,
}

/// Error returned by the [`StatelessVideoDecoder::decode`] method.
#[derive(Debug)]
pub enum DecodeError {
    NotEnoughOutputBuffers(usize),
    CheckEvents,
    ParseFrameError(String),
    DecoderError(String),
    BackendError(StatelessBackendError),
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotEnoughOutputBuffers(n) => {
                write!(f, "not enough output buffers available to continue, need {n} more")
            }
            Self::CheckEvents => {
                write!(f, "cannot accept more input until pending events are processed")
            }
            Self::ParseFrameError(err) => write!(f, "error while parsing frame: {err}"),
            Self::DecoderError(err) => f.write_str(err),
            Self::BackendError(err) => fmt::Display::fmt(err, f),
        }
    }
}

impl std::error::Error for DecodeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::BackendError(err) => Some(err),
            _ => None,
        }
    }
}

/// Convenience conversion for codecs that process a single frame per decode call.
impl From<NewPictureError> for DecodeError {
    fn from(err: NewPictureError) -> Self {
        match err {
            NewPictureError::OutOfOutputBuffers => DecodeError::NotEnoughOutputBuffers(1),
            NewPictureError::BackendError(e) => DecodeError::BackendError(StatelessBackendError::Other(e)),
        }
    }
}

impl From<StatelessBackendError> for DecodeError {
    fn from(err: StatelessBackendError) -> Self {
        Self::BackendError(err)
    }
}

impl From<String> for DecodeError {
    fn from(err: String) -> Self {
        Self::DecoderError(err)
    }
}

impl From<&str> for DecodeError {
    fn from(err: &str) -> Self {
        Self::DecoderError(err.to_string())
    }
}

/// Specifies the type of picture that a backend will create for a given codec.
pub trait StatelessDecoderBackendPicture<Codec: StatelessCodec> {
    /// Backend-specific type representing a frame being decoded.
    type Picture;
}

/// Common trait shared by all stateless video decoder backends, providing codec-independent
/// methods.
pub trait StatelessDecoderBackend {
    /// The type that the backend returns as a result of a decode operation.
    type Handle: DecodedHandle;

    /// Returns the current decoding parameters, as parsed from the stream.
    fn stream_info(&self) -> Option<&StreamInfo>;

    /// Resets the backend decoder to accommodate for a format change event.
    fn reset_backend(&mut self) -> Result<(), String>;
}

/// Stateless video decoder interface.
pub trait StatelessVideoDecoder {
    /// Type of the [`DecodedHandle`]s that decoded frames are returned into.
    type Handle: DecodedHandle;

    /// Attempts to decode `bitstream` if the current conditions allow it.
    fn decode(
        &mut self,
        timestamp: u64,
        bitstream: &[u8],
        alloc_cb: &mut dyn FnMut() -> Option<<Self::Handle as DecodedHandle>::Frame>,
    ) -> Result<usize, DecodeError>;

    /// Flush the decoder i.e. finish processing all pending decode requests and make sure the
    /// resulting frames are ready to be retrieved via [`next_event`](Self::next_event).
    fn flush(&mut self) -> Result<(), DecodeError>;

    fn stream_info(&self) -> Option<&StreamInfo>;

    /// Returns the next event, if there is any pending.
    fn next_event(&mut self) -> Option<DecoderEvent<Self::Handle>>;

    /// Transforms the decoder into a [`StatelessVideoDecoder`] trait object.
    fn into_trait_object(self) -> DynStatelessVideoDecoder<<Self::Handle as DecodedHandle>::Frame>
    where
        Self: Sized + 'static,
        Self::Handle: 'static,
    {
        Box::new(DynStatelessVideoDecoderWrapper(self))
    }
}

/// Wrapper type for a `StatelessVideoDecoder` that can be turned into a trait object with a common
/// interface.
struct DynStatelessVideoDecoderWrapper<D: StatelessVideoDecoder>(D);

impl<D> StatelessVideoDecoder for DynStatelessVideoDecoderWrapper<D>
where
    D: StatelessVideoDecoder,
    <D as StatelessVideoDecoder>::Handle: 'static,
{
    type Handle = DynDecodedHandle<<D::Handle as DecodedHandle>::Frame>;

    fn decode(
        &mut self,
        timestamp: u64,
        bitstream: &[u8],
        alloc_cb: &mut dyn FnMut() -> Option<<Self::Handle as DecodedHandle>::Frame>,
    ) -> Result<usize, DecodeError> {
        self.0.decode(timestamp, bitstream, alloc_cb)
    }

    fn flush(&mut self) -> Result<(), DecodeError> {
        self.0.flush()
    }

    fn stream_info(&self) -> Option<&StreamInfo> {
        self.0.stream_info()
    }

    fn next_event(&mut self) -> Option<DecoderEvent<Self::Handle>> {
        self.0.next_event().map(|e| match e {
            DecoderEvent::FrameReady(h) => DecoderEvent::FrameReady(Box::new(h) as DynDecodedHandle<_>),
            DecoderEvent::FormatChanged => DecoderEvent::FormatChanged,
        })
    }
}

pub type DynStatelessVideoDecoder<D> = Box<dyn StatelessVideoDecoder<Handle = DynDecodedHandle<D>>>;

pub trait StatelessCodec {
    /// Type providing current format information for the codec: resolution, color format, etc.
    type FormatInfo;
    /// State that needs to be kept during a decoding operation, typed by backend.
    type DecoderState<H: DecodedHandle, P>;
}

/// A struct that serves as a basis to implement a stateless decoder.
pub struct StatelessDecoder<C, B>
where
    C: StatelessCodec,
    B: StatelessDecoderBackend + StatelessDecoderBackendPicture<C>,
{
    /// The current coded resolution.
    coded_resolution: Resolution,

    /// Whether the decoder should block on decode operations.
    blocking_mode: BlockingMode,

    ready_queue: ReadyFramesQueue<B::Handle>,

    decoding_state: DecodingState<C::FormatInfo>,

    /// The backend used for hardware acceleration.
    backend: B,

    /// Codec-specific state.
    codec: C::DecoderState<B::Handle, B::Picture>,
}

#[derive(Debug)]
pub enum NewStatelessDecoderError {
    DriverInitialization,
    Other(String),
}

impl fmt::Display for NewStatelessDecoderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DriverInitialization => write!(f, "failed to initialize the driver"),
            Self::Other(err) => f.write_str(err),
        }
    }
}

impl std::error::Error for NewStatelessDecoderError {}

impl<C, B> StatelessDecoder<C, B>
where
    C: StatelessCodec,
    B: StatelessDecoderBackend + StatelessDecoderBackendPicture<C>,
    C::DecoderState<B::Handle, B::Picture>: Default,
{
    pub fn new(backend: B, blocking_mode: BlockingMode) -> Result<Self, NewStatelessDecoderError> {
        Ok(Self {
            backend,
            blocking_mode,
            coded_resolution: Default::default(),
            decoding_state: Default::default(),
            ready_queue: ReadyFramesQueue::new(),
            codec: Default::default(),
        })
    }

    /// Borrow the underlying backend.
    pub fn backend(&self) -> &B {
        &self.backend
    }

    /// Mutably borrow the underlying backend.
    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    /// Switch the decoder into `AwaitingFormat` state, making it refuse any input until the
    /// `FormatChanged` event is processed.
    fn await_format_change(&mut self, format_info: C::FormatInfo) {
        self.decoding_state = DecodingState::AwaitingFormat(format_info);
    }

    /// If the decoder is in a flushing state, wait until `ready_queue` is empty and reset the
    /// backend before starting DRC.
    fn wait_for_drc_flush(&mut self) -> Result<(), DecodeError> {
        if matches!(self.decoding_state, DecodingState::FlushingForDRC) {
            if self.ready_queue.queue.is_empty() {
                self.backend.reset_backend()?;
                self.decoding_state = DecodingState::Reset;
            } else {
                return Err(DecodeError::CheckEvents);
            }
        }
        Ok(())
    }

    /// Returns the next pending event, if any, using `on_format_changed` as the format change
    /// callback if there is a resolution change event pending.
    fn query_next_event<F>(&mut self, on_format_changed: F) -> Option<DecoderEvent<B::Handle>>
    where
        Self: StatelessVideoDecoder<Handle = B::Handle>,
        C::FormatInfo: Clone,
        F: Fn(&mut Self, &C::FormatInfo) + 'static,
    {
        self.ready_queue.next().map(DecoderEvent::FrameReady).or_else(|| {
            if let DecodingState::AwaitingFormat(format_info) = self.decoding_state.clone() {
                on_format_changed(self, &format_info);
                self.decoding_state = DecodingState::Reset;
                Some(DecoderEvent::FormatChanged)
            } else {
                None
            }
        })
    }
}
