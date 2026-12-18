//! OpenGL: contexts, cached state, textures, programs and pooled render targets.
//!
//! One context serves the whole process. Every surface the daemon draws on is made
//! current against it in turn, so a texture, a compiled program or a video frame is
//! one object however many outputs show it. Everything here assumes that context is
//! current on the calling thread, which the single render thread guarantees.

mod context;
mod dmabuf;
mod egl;
mod mesh;
mod program;
mod target;
mod texture;

pub use context::{Blend, Caps, Depth, Gl, GpuError, Memory, MemoryClass};
pub use dmabuf::{
    DRM_FORMAT_ABGR8888, DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_INVALID, DRM_FORMAT_MOD_LINEAR,
    DRM_FORMAT_XBGR8888, DRM_FORMAT_XRGB8888, DmaBufDesc, DmaBufPlane, DmaBufTextureCache, DrmDeviceId,
    MAX_CACHED_BUFFERS, drm_fourcc, is_opaque_fourcc,
};
pub use egl::{Context, Surface};
pub use mesh::Mesh;
pub use program::{ATTRIBUTES, CompiledShader, Program, ProgramError, Uniform};
pub use target::{Target, TargetPool, bucket_side};
pub use texture::{Sampling, Texture, TextureFormat, TextureUpload};
