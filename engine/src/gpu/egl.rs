//! EGL: the display connection, the one context, and window surfaces.

use std::cell::Cell;
use std::collections::HashSet;
use std::ffi::c_void;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use khronos_egl as egl;

use super::context::Loader;
use super::dmabuf::{
    DmaBufDesc, DrmDeviceId, EGL_LINUX_DMA_BUF_EXT, build_egl_attribs, build_egl_khr_attribs,
};
use super::{Gl, GpuError};

pub(super) type Egl = egl::DynamicInstance<egl::EGL1_5>;

const PLATFORM_DEVICE: egl::Enum = 0x313F;
const PLATFORM_SURFACELESS: egl::Enum = 0x31DD;
const PLATFORM_WAYLAND: egl::Enum = 0x31D8;
const EGL_DEVICE_EXT: egl::Int = 0x322C;
const DRM_DEVICE_FILE: egl::Int = 0x3233;
const DRM_RENDER_NODE_FILE: egl::Int = 0x3377;
/// `EGL_EXT_pixel_format_float`: tells fixed-point configs apart from FP16/FP32 ones.
const COLOR_COMPONENT_TYPE_EXT: egl::Int = 0x3339;
const COLOR_COMPONENT_TYPE_FIXED_EXT: egl::Int = 0x333A;

type QueryDisplayAttribExt =
    unsafe extern "system" fn(egl::EGLDisplay, egl::Int, *mut egl::Attrib) -> egl::Boolean;
type QueryDeviceStringExt = unsafe extern "system" fn(*mut c_void, egl::Int) -> *const std::ffi::c_char;
type QueryDmaBufModifiersExt = unsafe extern "system" fn(
    egl::EGLDisplay,
    egl::Int,
    egl::Int,
    *mut u64,
    *mut egl::Boolean,
    *mut egl::Int,
) -> egl::Boolean;
type CreateImageKhr = unsafe extern "system" fn(
    egl::EGLDisplay,
    egl::EGLContext,
    egl::Enum,
    egl::EGLClientBuffer,
    *const egl::Int,
) -> egl::EGLImage;
type DestroyImageKhr = unsafe extern "system" fn(egl::EGLDisplay, egl::EGLImage) -> egl::Boolean;
type EglImageTargetTexture2dOes = unsafe extern "system" fn(u32, *mut c_void);
type EglImageTargetTexStorageExt = unsafe extern "system" fn(u32, *mut c_void, *const i32);

/// An imported `EGLImage` together with whether it was created via `eglCreateImageKHR`.
#[derive(Debug, Clone, Copy)]
pub(super) struct EglImageHandle {
    image: egl::Image,
    khr: bool,
}

/// EGL-to-OpenGL DMA-BUF interop state held on [`Gl`], guarded against use after [`Context`] drop.
pub(super) struct EglBridge {
    egl: Rc<Egl>,
    display: egl::Display,
    alive: Rc<Cell<bool>>,
    has_dmabuf_import: bool,
    has_dmabuf_modifiers: bool,
    query_dmabuf_modifiers: Option<QueryDmaBufModifiersExt>,
    khr_image: Option<(CreateImageKhr, DestroyImageKhr)>,
    oes_target: Option<EglImageTargetTexture2dOes>,
    ext_storage: Option<EglImageTargetTexStorageExt>,
}

impl EglBridge {
    /// Probes EGL display extensions and GL `EGLImage` target entry points for a hardware context.
    pub(super) fn probe(
        egl: Rc<Egl>,
        display: egl::Display,
        alive: Rc<Cell<bool>>,
        gl_extensions: &HashSet<String>,
        loader: &Loader,
    ) -> Self {
        let display_exts =
            egl.query_string(Some(display), egl::EXTENSIONS).ok().and_then(|s| s.to_str().ok()).unwrap_or("");
        let has_dmabuf_import = has_extension_token(display_exts, "EGL_EXT_image_dma_buf_import");
        let has_dmabuf_modifiers =
            has_dmabuf_import && has_extension_token(display_exts, "EGL_EXT_image_dma_buf_import_modifiers");
        let has_image_base = has_extension_token(display_exts, "EGL_KHR_image_base");

        let query_dmabuf_modifiers = if has_dmabuf_modifiers {
            egl.get_proc_address("eglQueryDmaBufModifiersEXT").map(|addr| {
                // SAFETY: `EGL_EXT_image_dma_buf_import_modifiers` is advertised and this is its
                // documented C signature (`PFNEGLQUERYDMABUFMODIFIERSEXTPROC`).
                unsafe { std::mem::transmute::<extern "system" fn(), QueryDmaBufModifiersExt>(addr) }
            })
        } else {
            None
        };

        let khr_image = if has_image_base {
            match (egl.get_proc_address("eglCreateImageKHR"), egl.get_proc_address("eglDestroyImageKHR")) {
                (Some(create), Some(destroy)) => {
                    // SAFETY: `EGL_KHR_image_base` is advertised and these are its documented C signatures.
                    let create =
                        unsafe { std::mem::transmute::<extern "system" fn(), CreateImageKhr>(create) };
                    // SAFETY: `EGL_KHR_image_base` is advertised and this matches `PFNEGLDESTROYIMAGEKHRPROC`.
                    let destroy =
                        unsafe { std::mem::transmute::<extern "system" fn(), DestroyImageKhr>(destroy) };
                    Some((create, destroy))
                }
                _ => None,
            }
        } else {
            None
        };

        let oes_target = if gl_extensions.contains("GL_OES_EGL_image") {
            let addr = loader(c"glEGLImageTargetTexture2DOES");
            if addr.is_null() {
                None
            } else {
                // SAFETY: `GL_OES_EGL_image` is advertised by the current GL context and `addr` is non-null.
                Some(unsafe { std::mem::transmute::<*const c_void, EglImageTargetTexture2dOes>(addr) })
            }
        } else {
            None
        };

        let ext_storage = if gl_extensions.contains("GL_EXT_EGL_image_storage") {
            let addr = loader(c"glEGLImageTargetTexStorageEXT");
            if addr.is_null() {
                None
            } else {
                // SAFETY: `GL_EXT_EGL_image_storage` is advertised by the current GL context and `addr` is non-null.
                Some(unsafe { std::mem::transmute::<*const c_void, EglImageTargetTexStorageExt>(addr) })
            }
        } else {
            None
        };

        Self {
            egl,
            display,
            alive,
            has_dmabuf_import,
            has_dmabuf_modifiers,
            query_dmabuf_modifiers,
            khr_image,
            oes_target,
            ext_storage,
        }
    }

    pub(super) fn can_import_dmabuf(&self) -> bool {
        self.has_dmabuf_import && (self.oes_target.is_some() || self.ext_storage.is_some())
    }

    pub(super) fn has_dmabuf_modifiers(&self) -> bool {
        self.has_dmabuf_modifiers
    }

    pub(super) fn has_oes_target(&self) -> bool {
        self.oes_target.is_some()
    }

    pub(super) fn has_ext_storage(&self) -> bool {
        self.ext_storage.is_some()
    }

    /// Queries the DRM render or card node backing this EGL display via `EGL_EXT_device_query`.
    pub(super) fn query_drm_device(&self) -> Option<DrmDeviceId> {
        if !self.alive.get() {
            return None;
        }
        let client_exts =
            self.egl.query_string(None, egl::EXTENSIONS).ok().and_then(|s| s.to_str().ok()).unwrap_or("");
        if !client_exts.is_empty() && !has_extension_token(client_exts, "EGL_EXT_device_query") {
            return None;
        }
        let query_display = self.egl.get_proc_address("eglQueryDisplayAttribEXT")?;
        let query_device = self.egl.get_proc_address("eglQueryDeviceStringEXT")?;
        // SAFETY: `EGL_EXT_device_query` is advertised and these match `PFNEGLQUERYDISPLAYATTRIBEXTPROC`
        // and `PFNEGLQUERYDEVICESTRINGEXTPROC`.
        let (query_display, query_device) = unsafe {
            (
                std::mem::transmute::<extern "system" fn(), QueryDisplayAttribExt>(query_display),
                std::mem::transmute::<extern "system" fn(), QueryDeviceStringExt>(query_device),
            )
        };
        let mut device_attrib: egl::Attrib = 0;
        // SAFETY: `self.display` is initialized and alive; `device_attrib` is valid out storage.
        let ok = unsafe { query_display(self.display.as_ptr(), EGL_DEVICE_EXT, &mut device_attrib) };
        if ok == egl::FALSE || device_attrib == 0 {
            return None;
        }
        let device = device_attrib as *mut c_void;
        let device_exts = query_device_string_opt(query_device, device, egl::EXTENSIONS);
        let try_render = device_exts
            .as_deref()
            .is_none_or(|exts| has_extension_token(exts, "EGL_EXT_device_drm_render_node"));
        let try_primary =
            device_exts.as_deref().is_none_or(|exts| has_extension_token(exts, "EGL_EXT_device_drm"));

        if try_render
            && let Some(path) = query_device_string_opt(query_device, device, DRM_RENDER_NODE_FILE)
            && let Some(id) = drm_device_from_path(&path, false)
        {
            return Some(id);
        }
        if try_primary
            && let Some(path) = query_device_string_opt(query_device, device, DRM_DEVICE_FILE)
            && let Some(id) = drm_device_from_path(&path, true)
        {
            return Some(id);
        }
        None
    }

    /// Queries `(modifier, external_only)` pairs supported by EGL for DRM `fourcc`.
    pub(super) fn query_dmabuf_modifiers(&self, fourcc: u32) -> Vec<(u64, bool)> {
        if !self.alive.get() || !self.has_dmabuf_modifiers {
            return Vec::new();
        }
        let Some(query_fn) = self.query_dmabuf_modifiers else {
            return Vec::new();
        };
        let mut count: egl::Int = 0;
        // SAFETY: `self.display` is alive; passing `max_modifiers = 0` and null output buffers
        // queries the modifier count per `EGL_EXT_image_dma_buf_import_modifiers`.
        let ok = unsafe {
            query_fn(
                self.display.as_ptr(),
                fourcc as egl::Int,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut count,
            )
        };
        if ok == egl::FALSE || count <= 0 {
            return Vec::new();
        }
        let capacity = (count as usize).min(4096);
        let mut modifiers = vec![0u64; capacity];
        let mut external_only = vec![egl::FALSE; capacity];
        let mut actual: egl::Int = 0;
        // SAFETY: both output slices hold `capacity` elements and `self.display` is alive.
        let ok = unsafe {
            query_fn(
                self.display.as_ptr(),
                fourcc as egl::Int,
                capacity as egl::Int,
                modifiers.as_mut_ptr(),
                external_only.as_mut_ptr(),
                &mut actual,
            )
        };
        if ok == egl::FALSE || actual <= 0 {
            return Vec::new();
        }
        let len = (actual as usize).min(capacity);
        (0..len).map(|i| (modifiers[i], external_only[i] != egl::FALSE)).collect()
    }

    /// Creates an `EGLImage` backed by a validated Linux DMA-BUF descriptor.
    pub(super) fn create_dmabuf_image(&self, desc: &DmaBufDesc) -> Result<EglImageHandle, GpuError> {
        if !self.alive.get() {
            return Err(GpuError("EGL context has already been destroyed".to_owned()));
        }
        if !self.can_import_dmabuf() {
            return Err(GpuError("this EGL/OpenGL context cannot import DMA-BUF textures".to_owned()));
        }
        let attribs = build_egl_attribs(desc, self.has_dmabuf_modifiers);
        // SAFETY: `EGL_NO_CONTEXT` and null `ClientBuffer` are required by `EGL_EXT_image_dma_buf_import`
        // for `EGL_LINUX_DMA_BUF_EXT`.
        let no_ctx = unsafe { egl::Context::from_ptr(egl::NO_CONTEXT) };
        // SAFETY: null client buffer is required for `EGL_LINUX_DMA_BUF_EXT`.
        let null_buf = unsafe { egl::ClientBuffer::from_ptr(std::ptr::null_mut()) };
        match self.egl.create_image(self.display, no_ctx, EGL_LINUX_DMA_BUF_EXT, null_buf, attribs.as_slice())
        {
            Ok(image) => Ok(EglImageHandle { image, khr: false }),
            Err(primary_err) => {
                if let Some((create_khr, _)) = self.khr_image {
                    let khr_attribs = build_egl_khr_attribs(desc, self.has_dmabuf_modifiers);
                    // SAFETY: `create_khr` was loaded for `EGL_KHR_image_base`, `self.display` is
                    // alive, and `khr_attribs` is `EGL_NONE`-terminated.
                    let raw = unsafe {
                        create_khr(
                            self.display.as_ptr(),
                            egl::NO_CONTEXT,
                            EGL_LINUX_DMA_BUF_EXT,
                            std::ptr::null_mut(),
                            khr_attribs.as_slice().as_ptr(),
                        )
                    };
                    if raw != egl::NO_IMAGE {
                        // SAFETY: `raw` is a non-null `EGLImageKHR` just returned by `eglCreateImageKHR`.
                        let image = unsafe { egl::Image::from_ptr(raw) };
                        return Ok(EglImageHandle { image, khr: true });
                    }
                    let khr_err =
                        self.egl.get_error().map_or_else(|| "unknown error".to_owned(), |e| e.to_string());
                    return Err(GpuError(format!(
                        "eglCreateImage ({primary_err}) and eglCreateImageKHR ({khr_err}) failed for DMA-BUF"
                    )));
                }
                Err(fail("eglCreateImage failed for DMA-BUF", primary_err))
            }
        }
    }

    /// Destroys an `EGLImage` if the backing EGL display is still alive.
    pub(super) fn destroy_image(&self, handle: EglImageHandle) {
        if !self.alive.get() {
            return;
        }
        if handle.khr
            && let Some((_, destroy_khr)) = self.khr_image
        {
            // SAFETY: `self.alive` guarantees `self.display` is live and `handle.image` came from it.
            let _ = unsafe { destroy_khr(self.display.as_ptr(), handle.image.as_ptr()) };
            return;
        }
        let _ = self.egl.destroy_image(self.display, handle.image);
    }

    /// Binds `handle` to the currently bound `GL_TEXTURE_2D` via `glEGLImageTargetTexture2DOES`.
    pub(super) fn bind_image_oes(&self, handle: EglImageHandle) -> Result<(), GpuError> {
        if !self.alive.get() {
            return Err(GpuError("EGL context has already been destroyed".to_owned()));
        }
        let Some(target_2d) = self.oes_target else {
            return Err(GpuError("glEGLImageTargetTexture2DOES is unavailable".to_owned()));
        };
        // SAFETY: caller bound a live `GL_TEXTURE_2D` on the current context and `handle.image` is live.
        unsafe { target_2d(glow::TEXTURE_2D, handle.image.as_ptr()) };
        Ok(())
    }

    /// Binds `handle` to a newly created, currently bound `GL_TEXTURE_2D` via `glEGLImageTargetTexStorageEXT`.
    pub(super) fn bind_image_ext_storage(&self, handle: EglImageHandle) -> Result<(), GpuError> {
        if !self.alive.get() {
            return Err(GpuError("EGL context has already been destroyed".to_owned()));
        }
        let Some(tex_storage) = self.ext_storage else {
            return Err(GpuError("glEGLImageTargetTexStorageEXT is unavailable".to_owned()));
        };
        // SAFETY: caller bound a newly created `GL_TEXTURE_2D` on the current context, `handle.image`
        // is live, and a null attrib list requests default immutable storage.
        unsafe { tex_storage(glow::TEXTURE_2D, handle.image.as_ptr(), std::ptr::null()) };
        Ok(())
    }
}

/// Returns `true` when space-delimited `extensions` contains the exact extension token `name`.
pub(super) fn has_extension_token(extensions: &str, name: &str) -> bool {
    !name.is_empty() && extensions.split_ascii_whitespace().any(|token| token == name)
}

fn query_device_string_opt(
    query: QueryDeviceStringExt,
    device: *mut c_void,
    name: egl::Int,
) -> Option<String> {
    // SAFETY: `device` is a live `EGLDeviceEXT` from the active display; the returned string
    // is owned by the EGL driver and remains valid across the call.
    let ptr = unsafe { query(device, name) };
    if ptr.is_null() {
        return None;
    }
    // SAFETY: `ptr` is a non-null NUL-terminated string returned by `eglQueryDeviceStringEXT`.
    let text = unsafe { std::ffi::CStr::from_ptr(ptr) }.to_str().ok()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn path_is_render_node(path: &Path) -> bool {
    path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with("renderD"))
}

fn stat_device_rdev(path: &Path) -> Option<(i64, i64)> {
    let rdev = std::fs::metadata(path).ok()?.rdev();
    Some((i64::from(libc::major(rdev)), i64::from(libc::minor(rdev))))
}

fn find_sibling_render_node(card_path: &Path) -> Option<PathBuf> {
    let name = card_path.file_name()?;
    let drm_dir = Path::new("/sys/class/drm").join(name).join("device/drm");
    let entries = std::fs::read_dir(drm_dir).ok()?;
    for entry in entries.flatten() {
        let file = entry.file_name();
        if file.to_str().is_some_and(|s| s.starts_with("renderD")) {
            return Some(Path::new("/dev/dri").join(file));
        }
    }
    None
}

fn drm_device_from_path(path: &str, prefer_render_sibling: bool) -> Option<DrmDeviceId> {
    if path.is_empty() {
        return None;
    }
    let path_buf = PathBuf::from(path);
    if path_is_render_node(&path_buf) {
        let (major, minor) = stat_device_rdev(&path_buf)?;
        return Some(DrmDeviceId { render_node: Some(path_buf), major, minor, is_render: true });
    }
    if prefer_render_sibling
        && let Some(render_path) = find_sibling_render_node(&path_buf)
        && let Some((major, minor)) = stat_device_rdev(&render_path)
    {
        return Some(DrmDeviceId { render_node: Some(render_path), major, minor, is_render: true });
    }
    let (major, minor) = stat_device_rdev(&path_buf)?;
    Some(DrmDeviceId { render_node: None, major, minor, is_render: false })
}

/// The process's OpenGL context and the display it lives on.
pub struct Context {
    egl: Rc<Egl>,
    display: egl::Display,
    config: egl::Config,
    context: egl::Context,
    gl: Gl,
    /// A human-readable note on what the context runs on.
    pub description: String,
    /// Window surfaces are to be made anew now and then: see [`Context::hoards_releases`].
    hoards_releases: bool,
    /// Terminate `display` and release the EGL thread on drop (software surfaceless contexts only).
    terminate_on_drop: bool,
    /// Shared with [`EglBridge`]; cleared in [`Drop`] before the display/context is torn down.
    bridge_alive: Rc<Cell<bool>>,
}

/// A window the context can draw to.
pub struct Surface {
    egl: Rc<Egl>,
    display: egl::Display,
    surface: egl::Surface,
}

fn fail(what: &str, error: impl std::fmt::Display) -> GpuError {
    GpuError(format!("{what}: {error}"))
}

fn load() -> Result<Rc<Egl>, GpuError> {
    // SAFETY: libEGL's initialisers have no preconditions; the library stays loaded
    // for as long as the returned instance lives.
    let egl = unsafe { Egl::load_required() }.map_err(|e| fail("libEGL could not be loaded", e))?;
    Ok(Rc::new(egl))
}

impl Context {
    /// A context that draws to no window: for rendering frames to files and for tests.
    ///
    /// `device` picks a GPU by its DRM node (`/dev/dri/card1`, `/dev/dri/renderD128`);
    /// without it the first device that gives a desktop OpenGL context is used.
    pub fn headless(device: Option<&str>) -> Result<Self, GpuError> {
        let egl = load()?;
        let mut errors = Vec::new();
        for (display, name) in headless_displays(&egl, device) {
            match Self::on_display(egl.clone(), display, false, name.clone()) {
                Ok(context) => return Ok(context),
                Err(error) => errors.push(format!("{name}: {error}")),
            }
        }
        Err(GpuError(format!("no GPU gave an OpenGL 3.3 context ({})", errors.join("; "))))
    }

    /// A surfaceless software OpenGL context (`llvmpipe` / `softpipe` / `swrast`).
    ///
    /// Uses `EGL_MESA_platform_surfaceless` alone and never enumerates DRM devices or
    /// opens a Wayland EGL display, so hardware GPUs are never touched. Refuses any
    /// context whose `GL_RENDERER` is not a software rasteriser.
    pub fn software() -> Result<Self, GpuError> {
        let egl = load()?;
        // SAFETY: the surfaceless platform takes no native display.
        let display = unsafe {
            egl.get_platform_display(PLATFORM_SURFACELESS, std::ptr::null_mut(), &[egl::ATTRIB_NONE])
        }
        .map_err(|e| fail("no surfaceless EGL display for software rendering", e))?;
        let mut context = Self::on_display(egl, display, false, "software".to_owned())?;
        if !context.gl.caps().software {
            return Err(GpuError(format!(
                "software rendering requested, but EGL returned a hardware GPU ({})",
                context.gl.caps().renderer
            )));
        }
        context.terminate_on_drop = true;
        Ok(context)
    }

    /// A context on a Wayland connection.
    ///
    /// # Safety
    /// `wl_display` must be a live `wl_display*` that outlives the context.
    pub unsafe fn wayland(wl_display: *mut c_void) -> Result<Self, GpuError> {
        let egl = load()?;
        // SAFETY: the caller vouches for `wl_display`.
        let display = unsafe { egl.get_platform_display(PLATFORM_WAYLAND, wl_display, &[egl::ATTRIB_NONE]) }
            .map_err(|e| fail("no EGL display for the Wayland connection", e))?;
        let mut context = Self::on_display(egl, display, true, "wayland".to_owned())?;
        // The library is in the process by now: making the display loaded it.
        context.hoards_releases = std::fs::read_to_string("/proc/self/maps")
            .is_ok_and(|maps| maps.lines().filter_map(nvidia_surfaces).any(version_hoards));
        Ok(context)
    }

    /// Whether a window surface keeps every buffer release the compositor sends for as
    /// long as it lives, so that one that lives long must be made anew now and then.
    ///
    /// NVIDIA's library for Wayland surfaces, up to 1.0.2, gives each surface a queue for
    /// the releases and never reads it when the compositor has explicit sync: 224 bytes a
    /// frame, two gigabytes after a day on two monitors. Destroying the surface is the one
    /// thing that empties the queue.
    pub fn hoards_releases(&self) -> bool {
        self.hoards_releases
    }

    fn on_display(egl: Rc<Egl>, display: egl::Display, window: bool, name: String) -> Result<Self, GpuError> {
        egl.initialize(display).map_err(|e| fail("eglInitialize", e))?;
        egl.bind_api(egl::OPENGL_API).map_err(|e| fail("desktop OpenGL is not available", e))?;
        let surface_type = if window { egl::WINDOW_BIT } else { egl::PBUFFER_BIT };
        #[rustfmt::skip]
        let config_attributes = [
            egl::SURFACE_TYPE, surface_type,
            egl::RENDERABLE_TYPE, egl::OPENGL_BIT,
            egl::RED_SIZE, 8, egl::GREEN_SIZE, 8, egl::BLUE_SIZE, 8,
            egl::NONE,
        ];
        let config = choose_minimal_config(&egl, display, &config_attributes, window)?;
        // A compatibility context draws exactly like a core one and, on drivers that
        // have it, also compiles shaders leniently. Core is the fallback.
        let attributes = |profile: egl::Int| {
            [
                egl::CONTEXT_MAJOR_VERSION,
                3,
                egl::CONTEXT_MINOR_VERSION,
                3,
                egl::CONTEXT_OPENGL_PROFILE_MASK,
                profile,
                egl::NONE,
            ]
        };
        let (context, compatibility) = match egl.create_context(
            display,
            config,
            None,
            &attributes(egl::CONTEXT_OPENGL_COMPATIBILITY_PROFILE_BIT),
        ) {
            Ok(context) => (context, true),
            Err(_) => {
                let context = egl
                    .create_context(display, config, None, &attributes(egl::CONTEXT_OPENGL_CORE_PROFILE_BIT))
                    .map_err(|e| fail("eglCreateContext", e))?;
                (context, false)
            }
        };
        egl.make_current(display, None, None, Some(context))
            .map_err(|e| fail("eglMakeCurrent without a surface", e))?;
        let lookup = {
            let egl = egl.clone();
            move |symbol: &str| {
                egl.get_proc_address(symbol).map_or(std::ptr::null(), |address| address as *const c_void)
            }
        };
        // SAFETY: the context made current above is the one these functions belong to.
        let raw = unsafe { glow::Context::from_loader_function(&lookup) };
        let bridge_alive = Rc::new(Cell::new(true));
        let gl = Gl::new(
            raw,
            compatibility,
            Box::new(move |name| name.to_str().map_or(std::ptr::null(), &lookup)),
            egl.clone(),
            display,
            bridge_alive.clone(),
        );
        let description = format!("{} ({}, {name})", gl.caps().renderer, gl.caps().version);
        Ok(Self {
            egl,
            display,
            config,
            context,
            gl,
            description,
            hoards_releases: false,
            terminate_on_drop: false,
            bridge_alive,
        })
    }

    /// The handle everything else draws through.
    pub fn gl(&self) -> &Gl {
        &self.gl
    }

    /// A surface for a `wl_egl_window`.
    ///
    /// # Safety
    /// `wl_egl_window` must be a live `wl_egl_window*` that outlives the surface.
    pub unsafe fn window_surface(&self, wl_egl_window: *mut c_void) -> Result<Surface, GpuError> {
        // SAFETY: the caller vouches for the window.
        let surface = unsafe {
            self.egl.create_platform_window_surface(
                self.display,
                self.config,
                wl_egl_window,
                &[egl::ATTRIB_NONE],
            )
        }
        .map_err(|e| fail("eglCreatePlatformWindowSurface", e))?;
        Ok(Surface { egl: self.egl.clone(), display: self.display, surface })
    }

    /// Directs drawing at `surface`, or at nothing but framebuffer objects.
    pub fn make_current(&self, surface: Option<&Surface>) -> Result<(), GpuError> {
        let surface = surface.map(|s| s.surface);
        self.egl
            .make_current(self.display, surface, surface, Some(self.context))
            .map_err(|e| fail("eglMakeCurrent", e))?;
        self.gl.surface_changed();
        if surface.is_some() {
            // A context first made current without a surface draws its default
            // framebuffer to nowhere until told otherwise.
            self.gl.draw_to_back_buffer();
        }
        Ok(())
    }

    /// Shows what was drawn to `surface`. Never waits for the display: pacing is the caller's.
    pub fn present(&self, surface: &Surface) -> Result<(), GpuError> {
        self.egl.swap_buffers(self.display, surface.surface).map_err(|e| fail("eglSwapBuffers", e))
    }

    /// Makes [`present`](Self::present) return at once instead of waiting for the display.
    pub fn disable_vsync(&self) {
        let _ = self.egl.swap_interval(self.display, 0);
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        self.bridge_alive.set(false);
        let _ = self.egl.make_current(self.display, None, None, None);
        let _ = self.egl.destroy_context(self.display, self.context);
        if self.terminate_on_drop {
            let _ = self.egl.terminate(self.display);
            let _ = self.egl.release_thread();
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        let _ = self.egl.destroy_surface(self.display, self.surface);
    }
}

/// The version in the name of NVIDIA's library for Wayland surfaces, when a line of
/// `/proc/self/maps` names it: `1.0.2` of `/usr/lib/libnvidia-egl-wayland2.so.1.0.2`.
fn nvidia_surfaces(line: &str) -> Option<&str> {
    let version = line.rsplit('/').next()?.strip_prefix("libnvidia-egl-wayland2.so")?;
    Some(version.trim_start_matches('.').split(' ').next().unwrap_or_default())
}

/// Whether the library of this version keeps the releases: every one up to 1.0.2 does.
/// A name that does not say the version counts as one that does: a surface made anew
/// for nothing costs a few buffers, the queue costs the memory of the machine.
fn version_hoards(version: &str) -> bool {
    let parts: Vec<Option<u32>> = version.split('.').map(|part| part.parse().ok()).collect();
    match parts[..] {
        [Some(major), Some(minor), Some(patch), ..] => (major, minor, patch) <= (1, 0, 2),
        _ => true,
    }
}

/// The displays a headless context can be made on, most specific first.
fn headless_displays(egl: &Egl, wanted: Option<&str>) -> Vec<(egl::Display, String)> {
    type QueryDevices = unsafe extern "system" fn(egl::Int, *mut *mut c_void, *mut egl::Int) -> egl::Boolean;
    type QueryDeviceString = unsafe extern "system" fn(*mut c_void, egl::Int) -> *const std::ffi::c_char;
    let mut displays = Vec::new();
    if let (Some(query), Some(describe)) =
        (egl.get_proc_address("eglQueryDevicesEXT"), egl.get_proc_address("eglQueryDeviceStringEXT"))
    {
        // SAFETY: these are the documented signatures of EGL_EXT_device_enumeration
        // and EGL_EXT_device_query, which the driver said it has by returning them.
        let (query, describe) = unsafe {
            (
                std::mem::transmute::<extern "system" fn(), QueryDevices>(query),
                std::mem::transmute::<extern "system" fn(), QueryDeviceString>(describe),
            )
        };
        let mut devices = [std::ptr::null_mut(); 16];
        let mut count = 0;
        // SAFETY: `devices` has room for the 16 entries asked for.
        if unsafe { query(16, devices.as_mut_ptr(), &mut count) } != 0 {
            for &device in &devices[..count.clamp(0, 16) as usize] {
                // SAFETY: `device` came from the query above; the string is the driver's and outlives the call.
                let file = unsafe {
                    let text = describe(device, DRM_DEVICE_FILE);
                    if text.is_null() {
                        String::new()
                    } else {
                        std::ffi::CStr::from_ptr(text).to_string_lossy().into_owned()
                    }
                };
                if wanted.is_some_and(|w| !same_gpu(w, &file)) {
                    continue;
                }
                // SAFETY: a device handle is the native display of the device platform.
                let display =
                    unsafe { egl.get_platform_display(PLATFORM_DEVICE, device, &[egl::ATTRIB_NONE]) };
                if let Ok(display) = display {
                    displays.push((display, if file.is_empty() { "device".to_owned() } else { file }));
                }
            }
        }
    }
    if wanted.is_none() {
        // SAFETY: the surfaceless platform takes no native display.
        if let Ok(display) = unsafe {
            egl.get_platform_display(PLATFORM_SURFACELESS, std::ptr::null_mut(), &[egl::ATTRIB_NONE])
        } {
            displays.push((display, "surfaceless".to_owned()));
        }
    }
    displays
}

/// Attributes of a candidate EGL config used to pick the leanest 8-bit surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ConfigDesc {
    red: i32,
    green: i32,
    blue: i32,
    alpha: i32,
    depth: i32,
    stencil: i32,
    sample_buffers: i32,
    samples: i32,
    float: bool,
}

/// Picks the smallest fixed-point 8-bit config: no depth, no stencil, no MSAA, and
/// no alpha on window surfaces (`XRGB8888`, falling back to `ARGB8888`).
///
/// `eglChooseConfig` sorts larger R+G+B ahead of smaller buffers, which lets drivers
/// hand back 10-bit, FP16 or depth+stencil configs when only `R8/G8/B8` is asked for.
fn pick_config_index(candidates: &[ConfigDesc], window: bool) -> Option<usize> {
    candidates
        .iter()
        .enumerate()
        .min_by_key(|&(_, cfg)| {
            let not_fixed = i32::from(cfg.float);
            let not_exact_rgb8 = i32::from(!(cfg.red == 8 && cfg.green == 8 && cfg.blue == 8));
            let alpha_rank = if window {
                match cfg.alpha {
                    0 => 0,
                    8 => 1,
                    _ => 2,
                }
            } else {
                i32::from(cfg.alpha != 0)
            };
            (
                not_fixed,
                not_exact_rgb8,
                cfg.depth.max(0) + cfg.stencil.max(0),
                cfg.sample_buffers.max(0),
                cfg.samples.max(0),
                alpha_rank,
                cfg.red + cfg.green + cfg.blue + cfg.alpha,
            )
        })
        .map(|(index, _)| index)
}

fn choose_minimal_config(
    egl: &Egl,
    display: egl::Display,
    attributes: &[egl::Int],
    window: bool,
) -> Result<egl::Config, GpuError> {
    let count = egl.matching_config_count(display, attributes).map_err(|e| fail("eglChooseConfig", e))?;
    if count == 0 {
        return Err(GpuError("no matching EGL config".to_owned()));
    }
    let mut configs = Vec::with_capacity(count);
    egl.choose_config(display, attributes, &mut configs).map_err(|e| fail("eglChooseConfig", e))?;
    if configs.is_empty() {
        return Err(GpuError("no matching EGL config".to_owned()));
    }
    let attr = |config: egl::Config, name: egl::Int| -> i32 {
        egl.get_config_attrib(display, config, name).unwrap_or(0)
    };
    let descs: Vec<ConfigDesc> = configs
        .iter()
        .map(|&config| {
            let float = egl
                .get_config_attrib(display, config, COLOR_COMPONENT_TYPE_EXT)
                .is_ok_and(|kind| kind != COLOR_COMPONENT_TYPE_FIXED_EXT);
            ConfigDesc {
                red: attr(config, egl::RED_SIZE),
                green: attr(config, egl::GREEN_SIZE),
                blue: attr(config, egl::BLUE_SIZE),
                alpha: attr(config, egl::ALPHA_SIZE),
                depth: attr(config, egl::DEPTH_SIZE),
                stencil: attr(config, egl::STENCIL_SIZE),
                sample_buffers: attr(config, egl::SAMPLE_BUFFERS),
                samples: attr(config, egl::SAMPLES),
                float,
            }
        })
        .collect();
    let chosen = pick_config_index(&descs, window).unwrap_or(0);
    Ok(configs[chosen])
}

/// Whether two DRM nodes (`card1`, `renderD128`) belong to one GPU.
fn same_gpu(a: &str, b: &str) -> bool {
    let device = |node: &str| {
        let name = std::path::Path::new(node).file_name()?.to_owned();
        std::fs::canonicalize(std::path::Path::new("/sys/class/drm").join(name).join("device")).ok()
    };
    a == b || (device(a).is_some() && device(a) == device(b))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{
        ConfigDesc, has_extension_token, nvidia_surfaces, path_is_render_node, pick_config_index,
        version_hoards,
    };

    #[test]
    fn extension_token_matching_is_exact() {
        let exts = "EGL_EXT_image_dma_buf_import_modifiers EGL_KHR_image_base\tEGL_EXT_device_query";
        assert!(!has_extension_token(exts, "EGL_EXT_image_dma_buf_import"));
        assert!(has_extension_token(exts, "EGL_EXT_image_dma_buf_import_modifiers"));
        assert!(has_extension_token(exts, "EGL_KHR_image_base"));
        assert!(has_extension_token(exts, "EGL_EXT_device_query"));
        assert!(!has_extension_token(exts, "EGL_KHR_image"));
        assert!(!has_extension_token(exts, ""));
        assert!(!has_extension_token("", "EGL_KHR_image_base"));
    }

    #[test]
    fn render_node_paths_are_distinguished_from_cards() {
        assert!(path_is_render_node(Path::new("/dev/dri/renderD128")));
        assert!(path_is_render_node(Path::new("/dev/dri/renderD129")));
        assert!(!path_is_render_node(Path::new("/dev/dri/card0")));
        assert!(!path_is_render_node(Path::new("/dev/dri/card1")));
        assert!(!path_is_render_node(Path::new("")));
    }

    #[test]
    fn minimal_config_avoids_float_wide_depth_stencil_msaa_and_alpha() {
        let base = ConfigDesc {
            red: 8,
            green: 8,
            blue: 8,
            alpha: 0,
            depth: 0,
            stencil: 0,
            sample_buffers: 0,
            samples: 0,
            float: false,
        };
        let configs = [
            ConfigDesc { red: 16, green: 16, blue: 16, alpha: 16, float: true, ..base },
            ConfigDesc { red: 10, green: 10, blue: 10, alpha: 2, ..base },
            ConfigDesc { alpha: 8, depth: 24, stencil: 8, ..base },
            ConfigDesc { alpha: 0, samples: 4, sample_buffers: 1, ..base },
            ConfigDesc { alpha: 8, ..base },
            base,
        ];
        assert_eq!(pick_config_index(&configs, true), Some(5));
        // Without an alpha=0 config, falls back to clean 8-8-8-8 with no depth/stencil/MSAA.
        assert_eq!(pick_config_index(&configs[..5], true), Some(4));
        // Empty list returns None.
        assert_eq!(pick_config_index(&[], true), None);
    }

    #[test]
    fn the_library_that_keeps_releases_is_told_by_its_file() {
        let line = |file: &str| format!("7f9bb81bf000-7f9bb81c1000 r--p 0000c000 00:24 103361    {file}");
        let hoards = |file: &str| nvidia_surfaces(&line(file)).map(version_hoards);
        assert_eq!(hoards("/usr/lib/libnvidia-egl-wayland2.so.1.0.2"), Some(true));
        assert_eq!(hoards("/usr/lib/libnvidia-egl-wayland2.so.1.0.2 (deleted)"), Some(true));
        assert_eq!(hoards("/usr/lib/libnvidia-egl-wayland2.so.1.0.0"), Some(true));
        assert_eq!(
            hoards("/nix/store/abc-egl-wayland2-1.0.3/lib/libnvidia-egl-wayland2.so.1.0.3"),
            Some(false)
        );
        assert_eq!(hoards("/usr/lib/libnvidia-egl-wayland2.so.1.1.0"), Some(false));
        // No version in the name: taken for one that keeps them.
        assert_eq!(hoards("/usr/lib/libnvidia-egl-wayland2.so.1"), Some(true));
        assert_eq!(hoards("/usr/lib/libnvidia-egl-wayland.so.1.1.24"), None);
        assert_eq!(hoards("/usr/lib/libEGL_mesa.so.0.0.0"), None);
    }
}
