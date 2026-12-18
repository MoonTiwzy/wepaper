//! Video: zero-CUDA Vulkan Video (GPU hardware decode via DMA-BUF) and libmpv
//! (software decode and audio companion).
//!
//! Both `libvulkan.so.1` and `libmpv.so.2` are loaded at run time, so the engine starts
//! without either (and then has no video).
//!
//! One file is decoded once per process however many outputs and scenes show it:
//! [`VideoHub`] hands every asker the same [`VideoStream`].

#[cfg(feature = "vulkan-video")]
pub(crate) mod bitstream;
#[cfg(feature = "vulkan-video")]
#[allow(dead_code)]
pub(crate) mod demux;
mod hub;
pub(crate) mod mpv;
mod stream;
mod tape;
mod transcode;
#[cfg(feature = "vulkan-video")]
#[allow(dead_code)]
pub(crate) mod vk;
#[cfg(feature = "vulkan-video")]
pub(crate) mod vk_sys;
#[cfg(feature = "vulkan-video")]
pub(crate) mod vulkan;
mod wallpaper;

pub use hub::{SharedVideo, VideoHub};
pub use stream::{CpuFrame, DirectDmaBuf, VideoError, VideoOptions, VideoStream, Waker};
pub use transcode::Limits;
pub(crate) use wallpaper::VideoHold;
pub use wallpaper::VideoInstance;

/// Whether a video backend (Vulkan Video or `libmpv`) is available to play video with.
///
/// Probes `libvulkan.so.1` first (loader-only, zero ICD/DRI init) so calling `available()`
/// does not eagerly map `libmpv.so.2` and its media stack when Vulkan Video is present.
pub fn available() -> bool {
    #[cfg(feature = "vulkan-video")]
    if vulkan::library_available() {
        return true;
    }
    mpv::api().is_some()
}
