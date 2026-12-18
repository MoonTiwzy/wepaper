//! Linux DMA-BUF descriptors, EGL attribute encoding, and per-stream `GL_TEXTURE_2D` cache.

use std::os::fd::RawFd;
use std::path::PathBuf;

use glow::HasContext;
use khronos_egl as egl;

use super::{Gl, GpuError, Texture};

/// Builds a 32-bit DRM FourCC code from four ASCII bytes (little-endian).
pub const fn drm_fourcc(a: u8, b: u8, c: u8, d: u8) -> u32 {
    u32::from_le_bytes([a, b, c, d])
}

/// DRM FourCC `XR24`: 32-bit `[31:0] x:R:G:B 8:8:8:8` little-endian (opaque BGRX in memory).
pub const DRM_FORMAT_XRGB8888: u32 = drm_fourcc(b'X', b'R', b'2', b'4');
/// DRM FourCC `AR24`: 32-bit `[31:0] A:R:G:B 8:8:8:8` little-endian (BGRA in memory).
pub const DRM_FORMAT_ARGB8888: u32 = drm_fourcc(b'A', b'R', b'2', b'4');
/// DRM FourCC `XB24`: 32-bit `[31:0] x:B:G:R 8:8:8:8` little-endian (opaque RGBX in memory).
pub const DRM_FORMAT_XBGR8888: u32 = drm_fourcc(b'X', b'B', b'2', b'4');
/// DRM FourCC `AB24`: 32-bit `[31:0] A:B:G:R 8:8:8:8` little-endian (RGBA in memory).
pub const DRM_FORMAT_ABGR8888: u32 = drm_fourcc(b'A', b'B', b'2', b'4');

/// Linear (untiled) DRM format modifier (`0`).
pub const DRM_FORMAT_MOD_LINEAR: u64 = 0;
/// Sentinel meaning no explicit DRM format modifier is specified (`0x00ff_ffff_ffff_ffff`).
pub const DRM_FORMAT_MOD_INVALID: u64 = 0x00ff_ffff_ffff_ffff;

/// Default cap on cached DMA-BUF textures per stream (fits 2-4 steady ring slots without pinning stale buffers).
pub const MAX_CACHED_BUFFERS: usize = 4;

/// `EGL_EXT_image_dma_buf_import` target enum.
pub(super) const EGL_LINUX_DMA_BUF_EXT: egl::Enum = 0x3270;
/// `EGL_EXT_image_dma_buf_import` FourCC attribute.
pub(super) const EGL_LINUX_DRM_FOURCC_EXT: egl::Int = 0x3271;
/// `(FD, OFFSET, PITCH)` attributes for planes 0..=3 (`EGL_EXT_image_dma_buf_import[_modifiers]`).
pub(super) const EGL_DMA_BUF_PLANE_ATTRS: [(egl::Int, egl::Int, egl::Int); 4] =
    [(0x3272, 0x3273, 0x3274), (0x3275, 0x3276, 0x3277), (0x3278, 0x3279, 0x327A), (0x3440, 0x3441, 0x3442)];
/// `(MODIFIER_LO, MODIFIER_HI)` attributes for planes 0..=3 (`EGL_EXT_image_dma_buf_import_modifiers`).
pub(super) const EGL_DMA_BUF_MODIFIER_ATTRS: [(egl::Int, egl::Int); 4] =
    [(0x3443, 0x3444), (0x3445, 0x3446), (0x3447, 0x3448), (0x3449, 0x344A)];

/// Returns `true` when `fourcc` is an opaque RGBX format whose unused alpha channel must
/// sample as `1.0` (`DRM_FORMAT_XRGB8888` or `DRM_FORMAT_XBGR8888`).
pub const fn is_opaque_fourcc(fourcc: u32) -> bool {
    matches!(fourcc, DRM_FORMAT_XRGB8888 | DRM_FORMAT_XBGR8888)
}

/// DRM device identity backing the active EGL display, for matching a Vulkan physical
/// device via `VK_EXT_physical_device_drm`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrmDeviceId {
    /// Path to the DRM render node (`/dev/dri/renderD*`), when known.
    pub render_node: Option<PathBuf>,
    /// Major device number (`st_rdev`) of the matched DRM node.
    pub major: i64,
    /// Minor device number (`st_rdev`) of the matched DRM node.
    pub minor: i64,
    /// `true` when `major`/`minor` refer to a DRM render node (`renderD*`),
    /// `false` when they refer to a primary card node (`card*`).
    pub is_render: bool,
}

impl DrmDeviceId {
    /// Returns `true` when this DRM device matches the numbers reported by
    /// `VkPhysicalDeviceDrmPropertiesEXT`.
    pub fn matches_vk_drm(
        &self,
        has_primary: bool,
        primary_major: i64,
        primary_minor: i64,
        has_render: bool,
        render_major: i64,
        render_minor: i64,
    ) -> bool {
        if self.is_render {
            has_render && render_major == self.major && render_minor == self.minor
        } else {
            has_primary && primary_major == self.major && primary_minor == self.minor
        }
    }
}

/// One memory plane of a Linux DMA-BUF image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DmaBufPlane {
    /// Borrowed DMA-BUF file descriptor; EGL duplicates it internally and never closes it.
    pub fd: RawFd,
    /// Byte offset of this plane from the start of the DMA-BUF.
    pub offset: u32,
    /// Row stride (pitch) in bytes for this plane.
    pub stride: u32,
}

impl Default for DmaBufPlane {
    fn default() -> Self {
        Self { fd: -1, offset: 0, stride: 0 }
    }
}

/// Description of a Linux DMA-BUF image to import as a 2D OpenGL texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DmaBufDesc {
    /// Process-wide monotonic identifier for caching imported textures (`0` = uncached one-shot).
    ///
    /// Callers must never reuse a `buffer_id` across recreations (resize, idle teardown,
    /// or device destroy), or cached `EGLImage` bindings will alias stale memory.
    pub buffer_id: u64,
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// DRM pixel format FourCC (for example [`DRM_FORMAT_XRGB8888`] or [`DRM_FORMAT_ARGB8888`]).
    pub fourcc: u32,
    /// DRM format modifier, or [`DRM_FORMAT_MOD_INVALID`] for implicit tiling.
    pub modifier: u64,
    /// Number of active planes in [`planes`](Self::planes) (`1..=4`).
    pub plane_count: u8,
    /// Plane descriptors; only `planes[..plane_count as usize]` are read.
    pub planes: [DmaBufPlane; 4],
}

impl DmaBufDesc {
    /// Constructs a single-plane DMA-BUF descriptor.
    #[allow(clippy::too_many_arguments)]
    pub fn single_plane(
        buffer_id: u64,
        width: u32,
        height: u32,
        fourcc: u32,
        modifier: u64,
        fd: RawFd,
        offset: u32,
        stride: u32,
    ) -> Self {
        Self {
            buffer_id,
            width,
            height,
            fourcc,
            modifier,
            plane_count: 1,
            planes: [
                DmaBufPlane { fd, offset, stride },
                DmaBufPlane::default(),
                DmaBufPlane::default(),
                DmaBufPlane::default(),
            ],
        }
    }
}

/// Fixed-capacity stack buffer for EGL attribute lists (zero heap allocations per import).
pub(super) struct AttribList<T: Copy, const N: usize> {
    data: [T; N],
    len: usize,
}

impl<T: Copy, const N: usize> AttribList<T, N> {
    fn new(fill: T) -> Self {
        Self { data: [fill; N], len: 0 }
    }

    fn push(&mut self, value: T) {
        debug_assert!(self.len < N, "EGL attribute list capacity exceeded");
        self.data[self.len] = value;
        self.len += 1;
    }

    fn push_pair(&mut self, key: T, value: T) {
        self.push(key);
        self.push(value);
    }

    pub(super) fn as_slice(&self) -> &[T] {
        &self.data[..self.len]
    }
}

/// Validates a [`DmaBufDesc`] against GL texture limits and EGL modifier capabilities before
/// passing it into EGL.
pub(super) fn validate_dmabuf_desc(
    desc: &DmaBufDesc,
    max_texture_size: u32,
    has_modifiers: bool,
) -> Result<(), GpuError> {
    let limit = max_texture_size.min(i32::MAX as u32);
    if desc.width == 0 || desc.height == 0 || desc.width > limit || desc.height > limit {
        return Err(GpuError(format!(
            "DMA-BUF size {}x{} is outside what this GPU takes (up to {max_texture_size})",
            desc.width, desc.height
        )));
    }
    if desc.fourcc == 0 {
        return Err(GpuError("DMA-BUF fourcc must be non-zero".to_owned()));
    }
    if !(1..=4).contains(&desc.plane_count) {
        return Err(GpuError(format!("DMA-BUF plane count {} must be in 1..=4", desc.plane_count)));
    }
    if desc.plane_count == 4 && !has_modifiers {
        return Err(GpuError(
            "4-plane DMA-BUF import requires EGL_EXT_image_dma_buf_import_modifiers".to_owned(),
        ));
    }
    if !has_modifiers && desc.modifier != DRM_FORMAT_MOD_INVALID && desc.modifier != DRM_FORMAT_MOD_LINEAR {
        return Err(GpuError(format!(
            "explicit non-linear DRM modifier 0x{:016x} requires EGL_EXT_image_dma_buf_import_modifiers",
            desc.modifier
        )));
    }
    for (idx, plane) in desc.planes[..usize::from(desc.plane_count)].iter().enumerate() {
        if plane.fd < 0 {
            return Err(GpuError(format!("DMA-BUF plane {idx} has negative fd {}", plane.fd)));
        }
        if plane.stride == 0 {
            return Err(GpuError(format!("DMA-BUF plane {idx} has zero stride")));
        }
        if plane.offset > i32::MAX as u32 {
            return Err(GpuError(format!(
                "DMA-BUF plane {idx} offset {} exceeds EGLint range",
                plane.offset
            )));
        }
        if plane.stride > i32::MAX as u32 {
            return Err(GpuError(format!(
                "DMA-BUF plane {idx} stride {} exceeds EGLint range",
                plane.stride
            )));
        }
    }
    Ok(())
}

/// Builds an EGL 1.5 (`EGLAttrib` / `usize`) attribute list for `eglCreateImage` on
/// `EGL_LINUX_DMA_BUF_EXT`.
///
/// Never emits `EGL_IMAGE_PRESERVED_KHR` (invalid/unnecessary for DMA-BUF imports), omits
/// modifier keys when `modifier == DRM_FORMAT_MOD_INVALID` or `!has_modifiers`, and
/// zero-extends 32-bit modifier halves without sign-extension.
pub(super) fn build_egl_attribs(desc: &DmaBufDesc, has_modifiers: bool) -> AttribList<egl::Attrib, 48> {
    let mut list = AttribList::new(egl::ATTRIB_NONE);
    list.push_pair(egl::WIDTH as egl::Attrib, desc.width as egl::Attrib);
    list.push_pair(egl::HEIGHT as egl::Attrib, desc.height as egl::Attrib);
    list.push_pair(EGL_LINUX_DRM_FOURCC_EXT as egl::Attrib, desc.fourcc as egl::Attrib);

    let pass_modifiers = has_modifiers && desc.modifier != DRM_FORMAT_MOD_INVALID;
    let mod_lo = (desc.modifier & 0xFFFF_FFFF) as u32 as egl::Attrib;
    let mod_hi = (desc.modifier >> 32) as u32 as egl::Attrib;

    for (idx, plane) in desc.planes[..usize::from(desc.plane_count)].iter().enumerate() {
        let (fd_attr, offset_attr, pitch_attr) = EGL_DMA_BUF_PLANE_ATTRS[idx];
        list.push_pair(fd_attr as egl::Attrib, plane.fd as u32 as egl::Attrib);
        list.push_pair(offset_attr as egl::Attrib, plane.offset as egl::Attrib);
        list.push_pair(pitch_attr as egl::Attrib, plane.stride as egl::Attrib);
        if pass_modifiers {
            let (lo_attr, hi_attr) = EGL_DMA_BUF_MODIFIER_ATTRS[idx];
            list.push_pair(lo_attr as egl::Attrib, mod_lo);
            list.push_pair(hi_attr as egl::Attrib, mod_hi);
        }
    }
    list.push(egl::ATTRIB_NONE);
    list
}

/// Builds an `EGL_KHR_image_base` (`EGLint` / `i32`) attribute list for `eglCreateImageKHR`
/// fallback on `EGL_LINUX_DMA_BUF_EXT`.
pub(super) fn build_egl_khr_attribs(desc: &DmaBufDesc, has_modifiers: bool) -> AttribList<egl::Int, 48> {
    let mut list = AttribList::new(egl::NONE);
    list.push_pair(egl::WIDTH, desc.width as egl::Int);
    list.push_pair(egl::HEIGHT, desc.height as egl::Int);
    list.push_pair(EGL_LINUX_DRM_FOURCC_EXT, desc.fourcc as egl::Int);

    let pass_modifiers = has_modifiers && desc.modifier != DRM_FORMAT_MOD_INVALID;
    let mod_lo = (desc.modifier & 0xFFFF_FFFF) as u32 as egl::Int;
    let mod_hi = (desc.modifier >> 32) as u32 as egl::Int;

    for (idx, plane) in desc.planes[..usize::from(desc.plane_count)].iter().enumerate() {
        let (fd_attr, offset_attr, pitch_attr) = EGL_DMA_BUF_PLANE_ATTRS[idx];
        list.push_pair(fd_attr, plane.fd as egl::Int);
        list.push_pair(offset_attr, plane.offset as egl::Int);
        list.push_pair(pitch_attr, plane.stride as egl::Int);
        if pass_modifiers {
            let (lo_attr, hi_attr) = EGL_DMA_BUF_MODIFIER_ATTRS[idx];
            list.push_pair(lo_attr, mod_lo);
            list.push_pair(hi_attr, mod_hi);
        }
    }
    list.push(egl::NONE);
    list
}

/// Filters raw `(modifier, external_only)` pairs from `eglQueryDmaBufModifiersEXT` down to
/// modifiers usable with `GL_TEXTURE_2D` (`!external_only`, non-invalid, deduplicated),
/// placing tiled modifiers ahead of [`DRM_FORMAT_MOD_LINEAR`] while preserving driver order.
pub(super) fn filter_2d_modifiers(raw: &[(u64, bool)]) -> Vec<u64> {
    let mut tiled = Vec::with_capacity(raw.len());
    let mut has_linear = false;
    for &(modifier, external_only) in raw {
        if external_only || modifier == DRM_FORMAT_MOD_INVALID {
            continue;
        }
        if modifier == DRM_FORMAT_MOD_LINEAR {
            has_linear = true;
        } else if !tiled.contains(&modifier) {
            tiled.push(modifier);
        }
    }
    if has_linear {
        tiled.push(DRM_FORMAT_MOD_LINEAR);
    }
    tiled
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CacheKey {
    width: u32,
    height: u32,
    fourcc: u32,
    modifier: u64,
}

impl From<&DmaBufDesc> for CacheKey {
    fn from(desc: &DmaBufDesc) -> Self {
        Self { width: desc.width, height: desc.height, fourcc: desc.fourcc, modifier: desc.modifier }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveSlot {
    None,
    Cached(u64),
    Uncached,
}

struct CachedEntry<T> {
    buffer_id: u64,
    last_used: u64,
    item: T,
}

/// Pure-logic core of [`DmaBufTextureCache`], generic over the stored texture so all cache
/// invariants can be unit-tested without an OpenGL context.
struct CacheCore<T> {
    entries: Vec<CachedEntry<T>>,
    uncached: Option<T>,
    key: Option<CacheKey>,
    active: ActiveSlot,
    tick: u64,
    max_entries: usize,
}

impl<T> CacheCore<T> {
    fn new(max_entries: usize) -> Self {
        let cap = max_entries.max(1);
        Self {
            entries: Vec::with_capacity(cap.min(MAX_CACHED_BUFFERS)),
            uncached: None,
            key: None,
            active: ActiveSlot::None,
            tick: 0,
            max_entries: cap,
        }
    }

    fn import_with<E>(
        &mut self,
        desc: &DmaBufDesc,
        create: impl FnOnce(&DmaBufDesc) -> Result<T, E>,
    ) -> Result<&T, E> {
        let new_key = CacheKey::from(desc);

        if desc.buffer_id != 0
            && self.key == Some(new_key)
            && let Some(pos) = self.entries.iter().position(|entry| entry.buffer_id == desc.buffer_id)
        {
            self.uncached = None;
            self.tick += 1;
            self.entries[pos].last_used = self.tick;
            self.active = ActiveSlot::Cached(desc.buffer_id);
            return Ok(&self.entries[pos].item);
        }

        let item = create(desc)?;

        if desc.buffer_id == 0 {
            if self.key != Some(new_key) {
                self.entries.clear();
                self.key = None;
            }
            self.uncached = Some(item);
            self.active = ActiveSlot::Uncached;
            return Ok(self.uncached.as_ref().expect("just stored uncached entry"));
        }

        self.uncached = None;
        if self.key != Some(new_key) {
            self.entries.clear();
            self.key = Some(new_key);
        } else if self.entries.len() >= self.max_entries
            && let Some((lru_idx, _)) =
                self.entries.iter().enumerate().min_by_key(|(_, entry)| entry.last_used)
        {
            let evicted_id = self.entries[lru_idx].buffer_id;
            self.entries.swap_remove(lru_idx);
            if self.active == ActiveSlot::Cached(evicted_id) {
                self.active = ActiveSlot::None;
            }
        }

        self.tick += 1;
        self.entries.push(CachedEntry { buffer_id: desc.buffer_id, last_used: self.tick, item });
        self.active = ActiveSlot::Cached(desc.buffer_id);
        Ok(&self.entries.last().expect("just pushed cached entry").item)
    }

    fn current(&self) -> Option<&T> {
        match self.active {
            ActiveSlot::None => None,
            ActiveSlot::Uncached => self.uncached.as_ref(),
            ActiveSlot::Cached(id) => {
                self.entries.iter().find(|entry| entry.buffer_id == id).map(|entry| &entry.item)
            }
        }
    }

    fn active_buffer_id(&self) -> Option<u64> {
        match self.active {
            ActiveSlot::Cached(id) => Some(id),
            ActiveSlot::None | ActiveSlot::Uncached => None,
        }
    }

    fn evict(&mut self, buffer_id: u64) -> bool {
        if let Some(pos) = self.entries.iter().position(|entry| entry.buffer_id == buffer_id) {
            self.entries.swap_remove(pos);
            if self.active == ActiveSlot::Cached(buffer_id) {
                self.active = ActiveSlot::None;
            }
            if self.entries.is_empty() {
                self.key = None;
            }
            true
        } else {
            false
        }
    }

    fn evict_all_except(&mut self, keep: Option<u64>) -> usize {
        let mut evicted = usize::from(self.uncached.take().is_some());
        if self.active == ActiveSlot::Uncached {
            self.active = ActiveSlot::None;
        }
        let before = self.entries.len();
        match keep {
            Some(keep_id) => {
                self.entries.retain(|entry| entry.buffer_id == keep_id);
                if let ActiveSlot::Cached(active_id) = self.active
                    && active_id != keep_id
                {
                    self.active = ActiveSlot::None;
                }
            }
            None => {
                self.entries.clear();
                self.active = ActiveSlot::None;
            }
        }
        evicted += before - self.entries.len();
        if self.entries.is_empty() {
            self.key = None;
        }
        evicted
    }

    fn len(&self) -> usize {
        self.entries.len() + usize::from(self.uncached.is_some())
    }

    fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.uncached.is_none()
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.uncached = None;
        self.key = None;
        self.active = ActiveSlot::None;
    }
}

/// Per-stream cache mapping monotonic DMA-BUF `buffer_id`s to imported `GL_TEXTURE_2D`s.
///
/// Clears automatically on `(width, height, fourcc, modifier)` changes and evicts the
/// least-recently-used entry past [`MAX_CACHED_BUFFERS`]. Before destroying the Vulkan
/// device/instance that owns the underlying `VkDeviceMemory`, call
/// [`release_for_device_destroy`](Self::release_for_device_destroy).
pub struct DmaBufTextureCache {
    core: CacheCore<Texture>,
}

impl Default for DmaBufTextureCache {
    fn default() -> Self {
        Self::new()
    }
}

impl DmaBufTextureCache {
    /// Creates an empty cache capped at [`MAX_CACHED_BUFFERS`] entries.
    pub fn new() -> Self {
        Self::with_capacity(MAX_CACHED_BUFFERS)
    }

    /// Creates an empty cache capped at `max_entries` (clamped to at least 1).
    pub fn with_capacity(max_entries: usize) -> Self {
        Self { core: CacheCore::new(max_entries) }
    }

    /// Returns the cached `GL_TEXTURE_2D` for `desc.buffer_id`, or imports a new one via
    /// [`Texture::from_dmabuf`].
    ///
    /// A `buffer_id` of `0` performs an uncached one-shot import. Changing `(width, height,
    /// fourcc, modifier)` clears stale entries once the new import succeeds.
    pub fn import(&mut self, gl: &Gl, desc: &DmaBufDesc) -> Result<&Texture, GpuError> {
        self.core.import_with(desc, |d| Texture::from_dmabuf(gl, d))
    }

    /// Returns the most recently imported or selected texture for forced redraws (resize,
    /// ghost capture, Tier-2 snapshot, or `Request::Snapshot`).
    pub fn current(&self) -> Option<&Texture> {
        self.core.current()
    }

    /// Returns the cached `buffer_id` of [`current`](Self::current), or `None` if empty or uncached.
    pub fn active_buffer_id(&self) -> Option<u64> {
        self.core.active_buffer_id()
    }

    /// Removes and drops the cached texture for `buffer_id` (immediately running
    /// `glDeleteTextures` + `eglDestroyImage`), returning `true` if it was present.
    pub fn evict(&mut self, buffer_id: u64) -> bool {
        self.core.evict(buffer_id)
    }

    /// Removes and drops every cached or one-shot texture except `keep` (if present),
    /// returning the number of evicted textures.
    pub fn evict_all_except(&mut self, keep: Option<u64>) -> usize {
        self.core.evict_all_except(keep)
    }

    /// Number of currently imported DMA-BUF textures held by this cache.
    pub fn len(&self) -> usize {
        self.core.len()
    }

    /// `true` when no imported DMA-BUF textures are held.
    pub fn is_empty(&self) -> bool {
        self.core.is_empty()
    }

    /// Drops every imported texture (`glDeleteTextures` + `eglDestroyImage`).
    pub fn clear(&mut self) {
        self.core.clear();
    }

    /// Drops every imported texture (`glDeleteTextures` + `eglDestroyImage`) and drains the
    /// GL pipeline (`glFinish`) so Vulkan can safely free `VkDeviceMemory` and call
    /// `vkDestroyDevice()` / `vkDestroyInstance()`.
    ///
    /// Call only on teardown or Tier-3 pause eviction, never per frame.
    pub fn release_for_device_destroy(&mut self, gl: &Gl) {
        self.core.clear();
        if !gl.caps().software {
            // SAFETY: the GL context is current on this thread; `glFinish` retires all
            // commands that may still sample the just-deleted DMA-BUF textures before
            // Vulkan frees their backing memory.
            unsafe { gl.raw().finish() };
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::path::PathBuf;
    use std::rc::Rc;

    use khronos_egl as egl;

    use super::{
        CacheCore, DRM_FORMAT_ABGR8888, DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_INVALID, DRM_FORMAT_MOD_LINEAR,
        DRM_FORMAT_XBGR8888, DRM_FORMAT_XRGB8888, DmaBufDesc, DmaBufPlane, DrmDeviceId,
        EGL_DMA_BUF_MODIFIER_ATTRS, EGL_DMA_BUF_PLANE_ATTRS, EGL_LINUX_DRM_FOURCC_EXT, build_egl_attribs,
        build_egl_khr_attribs, drm_fourcc, filter_2d_modifiers, is_opaque_fourcc, validate_dmabuf_desc,
    };

    const EGL_IMAGE_PRESERVED_KHR: usize = 0x30D2;

    fn sample_desc(buffer_id: u64) -> DmaBufDesc {
        DmaBufDesc::single_plane(
            buffer_id,
            1920,
            1080,
            DRM_FORMAT_XRGB8888,
            0x0300_0000_0060_6015,
            42,
            0,
            1920 * 4,
        )
    }

    #[test]
    fn fourcc_and_opaque_helpers_match_drm() {
        assert_eq!(DRM_FORMAT_XRGB8888, drm_fourcc(b'X', b'R', b'2', b'4'));
        assert_eq!(DRM_FORMAT_ARGB8888, drm_fourcc(b'A', b'R', b'2', b'4'));
        assert_eq!(DRM_FORMAT_XBGR8888, drm_fourcc(b'X', b'B', b'2', b'4'));
        assert_eq!(DRM_FORMAT_ABGR8888, drm_fourcc(b'A', b'B', b'2', b'4'));
        assert_eq!(DRM_FORMAT_XRGB8888, 0x3432_5258);
        assert_eq!(DRM_FORMAT_MOD_LINEAR, 0);
        assert_eq!(DRM_FORMAT_MOD_INVALID, 0x00ff_ffff_ffff_ffff);
        assert!(is_opaque_fourcc(DRM_FORMAT_XRGB8888));
        assert!(is_opaque_fourcc(DRM_FORMAT_XBGR8888));
        assert!(!is_opaque_fourcc(DRM_FORMAT_ARGB8888));
        assert!(!is_opaque_fourcc(DRM_FORMAT_ABGR8888));
    }

    #[test]
    fn drm_device_id_matches_vulkan_properties() {
        let render = DrmDeviceId {
            render_node: Some(PathBuf::from("/dev/dri/renderD128")),
            major: 226,
            minor: 128,
            is_render: true,
        };
        assert!(render.matches_vk_drm(true, 226, 1, true, 226, 128));
        assert!(!render.matches_vk_drm(true, 226, 128, false, 226, 128));
        assert!(!render.matches_vk_drm(true, 226, 1, true, 226, 129));

        let primary = DrmDeviceId { render_node: None, major: 226, minor: 1, is_render: false };
        assert!(primary.matches_vk_drm(true, 226, 1, true, 226, 128));
        assert!(!primary.matches_vk_drm(false, 226, 1, true, 226, 1));
        assert!(!primary.matches_vk_drm(true, 226, 0, true, 226, 128));
    }

    #[test]
    fn validate_rejects_bad_dimensions_planes_and_modifiers() {
        let base = sample_desc(1);
        assert!(validate_dmabuf_desc(&base, 16384, true).is_ok());

        // Non-linear explicit modifier requires modifier extension.
        assert!(validate_dmabuf_desc(&base, 16384, false).is_err());

        // Linear and INVALID modifiers are allowed without modifier extension.
        let linear = DmaBufDesc { modifier: DRM_FORMAT_MOD_LINEAR, ..base };
        assert!(validate_dmabuf_desc(&linear, 16384, false).is_ok());
        let invalid = DmaBufDesc { modifier: DRM_FORMAT_MOD_INVALID, ..base };
        assert!(validate_dmabuf_desc(&invalid, 16384, false).is_ok());

        // Dimensions and fourcc checks.
        assert!(validate_dmabuf_desc(&DmaBufDesc { width: 0, ..base }, 16384, true).is_err());
        assert!(validate_dmabuf_desc(&DmaBufDesc { height: 0, ..base }, 16384, true).is_err());
        assert!(validate_dmabuf_desc(&DmaBufDesc { width: 16385, ..base }, 16384, true).is_err());
        assert!(validate_dmabuf_desc(&DmaBufDesc { fourcc: 0, ..base }, 16384, true).is_err());

        // Plane count bounds and 4-plane modifier gate.
        assert!(validate_dmabuf_desc(&DmaBufDesc { plane_count: 0, ..base }, 16384, true).is_err());
        assert!(validate_dmabuf_desc(&DmaBufDesc { plane_count: 5, ..base }, 16384, true).is_err());
        let four_planes = DmaBufDesc {
            plane_count: 4,
            modifier: DRM_FORMAT_MOD_LINEAR,
            planes: [DmaBufPlane { fd: 7, offset: 0, stride: 64 }; 4],
            ..base
        };
        assert!(validate_dmabuf_desc(&four_planes, 16384, true).is_ok());
        assert!(validate_dmabuf_desc(&four_planes, 16384, false).is_err());

        // Negative fd, zero stride, and EGLint overflow checks.
        let bad_fd =
            DmaBufDesc::single_plane(1, 64, 64, DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_LINEAR, -1, 0, 256);
        assert!(validate_dmabuf_desc(&bad_fd, 16384, true).is_err());
        let bad_stride =
            DmaBufDesc::single_plane(1, 64, 64, DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_LINEAR, 5, 0, 0);
        assert!(validate_dmabuf_desc(&bad_stride, 16384, true).is_err());
        let huge_offset = DmaBufDesc::single_plane(
            1,
            64,
            64,
            DRM_FORMAT_ARGB8888,
            DRM_FORMAT_MOD_LINEAR,
            5,
            i32::MAX as u32 + 1,
            256,
        );
        assert!(validate_dmabuf_desc(&huge_offset, 16384, true).is_err());
    }

    #[test]
    fn egl_attribs_encode_unsigned_modifiers_and_never_set_preserved() {
        // High bit 31 set in BOTH low and high 32-bit halves to verify zero sign extension.
        let modifier: u64 = 0x8300_0000_8060_6015;
        let desc = DmaBufDesc::single_plane(1, 1280, 720, DRM_FORMAT_ARGB8888, modifier, 9, 64, 5120);
        let attribs = build_egl_attribs(&desc, true);
        let slice = attribs.as_slice();

        assert_eq!(slice.last().copied(), Some(egl::ATTRIB_NONE));
        assert!(!slice.contains(&EGL_IMAGE_PRESERVED_KHR));
        assert_eq!(
            slice,
            &[
                egl::WIDTH as usize,
                1280,
                egl::HEIGHT as usize,
                720,
                EGL_LINUX_DRM_FOURCC_EXT as usize,
                DRM_FORMAT_ARGB8888 as usize,
                EGL_DMA_BUF_PLANE_ATTRS[0].0 as usize,
                9,
                EGL_DMA_BUF_PLANE_ATTRS[0].1 as usize,
                64,
                EGL_DMA_BUF_PLANE_ATTRS[0].2 as usize,
                5120,
                EGL_DMA_BUF_MODIFIER_ATTRS[0].0 as usize,
                0x8060_6015usize,
                EGL_DMA_BUF_MODIFIER_ATTRS[0].1 as usize,
                0x8300_0000usize,
                egl::ATTRIB_NONE,
            ]
        );

        let khr = build_egl_khr_attribs(&desc, true);
        assert_eq!(khr.as_slice().last().copied(), Some(egl::NONE));
        assert!(!khr.as_slice().contains(&(EGL_IMAGE_PRESERVED_KHR as i32)));
        assert_eq!(khr.as_slice()[13], 0x8060_6015u32 as i32);
        assert_eq!(khr.as_slice()[15], 0x8300_0000u32 as i32);
    }

    #[test]
    fn egl_attribs_omit_modifiers_when_invalid_or_unsupported_and_encode_plane3() {
        let invalid =
            DmaBufDesc::single_plane(1, 640, 480, DRM_FORMAT_XRGB8888, DRM_FORMAT_MOD_INVALID, 5, 0, 2560);
        let with_ext = build_egl_attribs(&invalid, true);
        assert_eq!(with_ext.as_slice().len(), 13);
        assert!(!with_ext.as_slice().contains(&(EGL_DMA_BUF_MODIFIER_ATTRS[0].0 as usize)));

        let linear_no_ext = DmaBufDesc { modifier: DRM_FORMAT_MOD_LINEAR, ..invalid };
        let without_ext = build_egl_attribs(&linear_no_ext, false);
        assert_eq!(without_ext.as_slice().len(), 13);
        assert!(!without_ext.as_slice().contains(&(EGL_DMA_BUF_MODIFIER_ATTRS[0].0 as usize)));

        // 4 planes with modifiers: verifies plane 3 uses 0x3440..0x3442 and 0x3449..0x344A.
        let four = DmaBufDesc {
            buffer_id: 2,
            width: 320,
            height: 240,
            fourcc: DRM_FORMAT_ABGR8888,
            modifier: 0x0100_0000_0000_0001,
            plane_count: 4,
            planes: [
                DmaBufPlane { fd: 10, offset: 0, stride: 1280 },
                DmaBufPlane { fd: 11, offset: 16, stride: 640 },
                DmaBufPlane { fd: 12, offset: 32, stride: 320 },
                DmaBufPlane { fd: 13, offset: 48, stride: 160 },
            ],
        };
        let four_attrs = build_egl_attribs(&four, true);
        let s = four_attrs.as_slice();
        assert_eq!(s.len(), 6 + 4 * 10 + 1);
        assert_eq!(s[36..46], [0x3440, 13, 0x3441, 48, 0x3442, 160, 0x3449, 1, 0x344A, 0x0100_0000]);
        assert_eq!(s[46], egl::ATTRIB_NONE);
    }

    #[test]
    fn filter_2d_modifiers_drops_external_only_and_prefers_tiled() {
        // NVIDIA-like: LINEAR is external_only=true, tiled modifiers are external_only=false.
        let nvidia = [
            (DRM_FORMAT_MOD_LINEAR, true),
            (0x0300_0000_0060_6015, false),
            (0x0300_0000_0060_6010, false),
            (0x0300_0000_0060_6015, false),
        ];
        assert_eq!(filter_2d_modifiers(&nvidia), vec![0x0300_0000_0060_6015, 0x0300_0000_0060_6010]);

        // Mesa-like: LINEAR and tiled both have external_only=false -> tiled preferred, LINEAR kept last.
        let mesa = [
            (DRM_FORMAT_MOD_LINEAR, false),
            (DRM_FORMAT_MOD_INVALID, false),
            (0x0100_0000_0000_0001, false),
            (0x0100_0000_0000_0002, true),
            (0x0100_0000_0000_0003, false),
        ];
        assert_eq!(
            filter_2d_modifiers(&mesa),
            vec![0x0100_0000_0000_0001, 0x0100_0000_0000_0003, DRM_FORMAT_MOD_LINEAR]
        );
    }

    struct MockTex {
        id: u64,
        drops: Rc<Cell<usize>>,
    }

    impl Drop for MockTex {
        fn drop(&mut self) {
            self.drops.set(self.drops.get() + 1);
        }
    }

    #[test]
    fn cache_hits_lru_evicts_and_invalidates_on_geometry_change() {
        let drops = Rc::new(Cell::new(0));
        let created = Cell::new(0usize);
        let mut cache: CacheCore<MockTex> = CacheCore::new(3);
        let import = |cache: &mut CacheCore<MockTex>, desc: &DmaBufDesc| -> u64 {
            let d = drops.clone();
            cache
                .import_with(desc, |desc| -> Result<MockTex, ()> {
                    created.set(created.get() + 1);
                    Ok(MockTex { id: desc.buffer_id, drops: d })
                })
                .unwrap()
                .id
        };

        assert!(cache.is_empty());
        assert_eq!(import(&mut cache, &sample_desc(10)), 10);
        assert_eq!(import(&mut cache, &sample_desc(20)), 20);
        assert_eq!(import(&mut cache, &sample_desc(30)), 30);
        assert_eq!(created.get(), 3);
        assert_eq!(cache.len(), 3);
        assert_eq!(cache.active_buffer_id(), Some(30));

        // Cache hit on 10 refreshes its LRU tick without creating a new texture.
        assert_eq!(import(&mut cache, &sample_desc(10)), 10);
        assert_eq!(created.get(), 3);
        assert_eq!(cache.active_buffer_id(), Some(10));
        assert_eq!(cache.current().map(|t| t.id), Some(10));

        // Importing 40 must evict LRU entry 20 (NOT 10, which was just refreshed).
        assert_eq!(import(&mut cache, &sample_desc(40)), 40);
        assert_eq!(created.get(), 4);
        assert_eq!(drops.get(), 1);
        assert_eq!(cache.len(), 3);
        assert!(!cache.evict(20));

        // Evicting a non-active entry drops it while preserving current().
        assert!(cache.evict(30));
        assert_eq!(drops.get(), 2);
        assert_eq!(cache.active_buffer_id(), Some(40));
        assert_eq!(cache.current().map(|t| t.id), Some(40));

        // Failed import leaves existing cache and current() untouched.
        let err = cache.import_with(&sample_desc(50), |_| -> Result<MockTex, &'static str> { Err("boom") });
        assert!(err.is_err());
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.active_buffer_id(), Some(40));

        // Geometry change drops all previous entries and stores the new one.
        let resized = DmaBufDesc { width: 1280, height: 720, ..sample_desc(60) };
        assert_eq!(import(&mut cache, &resized), 60);
        assert_eq!(drops.get(), 4);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.current().map(|t| t.id), Some(60));

        // Modifier change at identical dimensions also invalidates stale entries.
        let mod_changed = DmaBufDesc { modifier: DRM_FORMAT_MOD_LINEAR, ..resized };
        assert_eq!(import(&mut cache, &DmaBufDesc { buffer_id: 61, ..mod_changed }), 61);
        assert_eq!(drops.get(), 5);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.active_buffer_id(), Some(61));

        // Uncached one-shot (buffer_id == 0) is tracked in current() and replaced cleanly.
        let one_shot = DmaBufDesc { buffer_id: 0, ..mod_changed };
        assert_eq!(import(&mut cache, &one_shot), 0);
        assert_eq!(cache.active_buffer_id(), None);
        assert_eq!(cache.current().map(|t| t.id), Some(0));
        assert_eq!(cache.len(), 2);

        // Switching back to cached entry 61 drops the one-shot texture without re-importing 61.
        let prev_created = created.get();
        assert_eq!(import(&mut cache, &DmaBufDesc { buffer_id: 61, ..mod_changed }), 61);
        assert_eq!(created.get(), prev_created);
        assert_eq!(drops.get(), 6);
        assert_eq!(cache.len(), 1);

        // Evicting active entry clears current().
        assert!(cache.evict(61));
        assert_eq!(drops.get(), 7);
        assert!(cache.is_empty());
        assert!(cache.current().is_none());

        // Clear on zero-capacity clamped cache behaves cleanly.
        let mut tiny: CacheCore<MockTex> = CacheCore::new(0);
        assert_eq!(import(&mut tiny, &sample_desc(100)), 100);
        assert_eq!(import(&mut tiny, &sample_desc(101)), 101);
        assert_eq!(tiny.len(), 1);
        assert_eq!(tiny.active_buffer_id(), Some(101));
        tiny.clear();
        assert!(tiny.is_empty());
        assert_eq!(drops.get(), 9);
    }

    #[test]
    fn evict_all_except_preserves_selected_entry_and_drops_rest() {
        assert_eq!(super::MAX_CACHED_BUFFERS, 4);
        let drops = Rc::new(Cell::new(0));
        let mut cache: CacheCore<MockTex> = CacheCore::new(super::MAX_CACHED_BUFFERS);
        let import = |cache: &mut CacheCore<MockTex>, desc: &DmaBufDesc| {
            let d = drops.clone();
            cache
                .import_with(desc, |desc| -> Result<MockTex, ()> {
                    Ok(MockTex { id: desc.buffer_id, drops: d })
                })
                .unwrap();
        };

        import(&mut cache, &sample_desc(1));
        import(&mut cache, &sample_desc(2));
        import(&mut cache, &sample_desc(3));
        import(&mut cache, &sample_desc(4));
        // Add an uncached one-shot alongside the 4 cached slots.
        import(&mut cache, &sample_desc(0));
        assert_eq!(cache.len(), 5);
        assert_eq!(drops.get(), 0);

        // Keep buffer 3: drops 1, 2, 4, and the uncached slot; active uncached resets to None.
        assert_eq!(cache.evict_all_except(Some(3)), 4);
        assert_eq!(drops.get(), 4);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.active_buffer_id(), None);
        assert!(cache.current().is_none());

        // Re-select 3, import 5, then evict_all_except(Some(5)) keeps active 5 intact.
        import(&mut cache, &sample_desc(3));
        import(&mut cache, &sample_desc(5));
        assert_eq!(cache.active_buffer_id(), Some(5));
        assert_eq!(cache.evict_all_except(Some(5)), 1);
        assert_eq!(drops.get(), 5);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.active_buffer_id(), Some(5));
        assert_eq!(cache.current().map(|t| t.id), Some(5));

        // Keeping an absent id clears everything cleanly.
        assert_eq!(cache.evict_all_except(Some(999)), 1);
        assert!(cache.is_empty());
        assert!(cache.current().is_none());
        assert_eq!(drops.get(), 6);

        // `None` evicts all entries.
        import(&mut cache, &sample_desc(7));
        import(&mut cache, &sample_desc(8));
        assert_eq!(cache.evict_all_except(None), 2);
        assert!(cache.is_empty());
        assert_eq!(drops.get(), 8);
    }
}
