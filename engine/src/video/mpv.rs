//! The part of libmpv's C API the engine uses, bound by hand.
//!
//! The API is small and stable (opaque handles, strings, a few plain structs), so
//! there is nothing a generator would add but build time.

use std::ffi::{c_char, c_int, c_void};
use std::sync::OnceLock;

/// `mpv_handle`: one player.
#[repr(C)]
pub(crate) struct Handle {
    _opaque: [u8; 0],
}

/// `mpv_render_context`: a player's renderer on our GL context.
#[repr(C)]
pub(crate) struct RenderContext {
    _opaque: [u8; 0],
}

/// `mpv_render_param`: a tagged pointer.
#[repr(C)]
pub(crate) struct RenderParam {
    pub(crate) kind: c_int,
    pub(crate) data: *mut c_void,
}

/// `mpv_opengl_init_params`.
#[repr(C)]
pub(crate) struct OpenglInitParams {
    pub(crate) get_proc_address: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
    pub(crate) get_proc_address_ctx: *mut c_void,
}

/// `mpv_opengl_fbo`.
#[repr(C)]
pub(crate) struct OpenglFbo {
    pub(crate) fbo: c_int,
    pub(crate) w: c_int,
    pub(crate) h: c_int,
    pub(crate) internal_format: c_int,
}

/// `mpv_event`.
#[repr(C)]
pub(crate) struct Event {
    pub(crate) event_id: c_int,
    pub(crate) error: c_int,
    pub(crate) reply_userdata: u64,
    pub(crate) data: *mut c_void,
}

pub(crate) const RENDER_PARAM_INVALID: c_int = 0;
pub(crate) const RENDER_PARAM_API_TYPE: c_int = 1;
pub(crate) const RENDER_PARAM_OPENGL_INIT_PARAMS: c_int = 2;
pub(crate) const RENDER_PARAM_OPENGL_FBO: c_int = 3;
pub(crate) const RENDER_PARAM_FLIP_Y: c_int = 4;
pub(crate) const RENDER_PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;
pub(crate) const RENDER_PARAM_SW_SIZE: c_int = 17;
pub(crate) const RENDER_PARAM_SW_FORMAT: c_int = 18;
pub(crate) const RENDER_PARAM_SW_STRIDE: c_int = 19;
pub(crate) const RENDER_PARAM_SW_POINTER: c_int = 20;
pub(crate) const RENDER_UPDATE_FRAME: u64 = 1;
/// What `Event::data` points at for [`EVENT_END_FILE`] (`mpv_event_end_file`): only its
/// first fields are read.
#[repr(C)]
pub(crate) struct EndFile {
    /// Why playback of the file ended (`mpv_end_file_reason`).
    pub(crate) reason: c_int,
    /// What went wrong, when the reason is an error.
    pub(crate) error: c_int,
}

/// `MPV_END_FILE_REASON_EOF`: the file played to its end.
pub(crate) const END_FILE_REASON_EOF: c_int = 0;
/// `MPV_END_FILE_REASON_ERROR`: the file could not be played.
pub(crate) const END_FILE_REASON_ERROR: c_int = 4;

pub(crate) const EVENT_NONE: c_int = 0;
pub(crate) const EVENT_SHUTDOWN: c_int = 1;
pub(crate) const EVENT_END_FILE: c_int = 7;
pub(crate) const EVENT_FILE_LOADED: c_int = 8;
pub(crate) const EVENT_PROPERTY_CHANGE: c_int = 22;

/// What `Event::data` points at for [`EVENT_PROPERTY_CHANGE`] (`mpv_event_property`).
#[repr(C)]
pub(crate) struct EventProperty {
    pub(crate) name: *const c_char,
    /// The format of `data`; `FORMAT_NONE` while the property has no value.
    pub(crate) format: c_int,
    pub(crate) data: *mut c_void,
}
pub(crate) const FORMAT_STRING: c_int = 1;
pub(crate) const FORMAT_INT64: c_int = 4;
pub(crate) const FORMAT_DOUBLE: c_int = 5;

/// The functions, resolved once.
pub(crate) struct Api {
    _library: libloading::Library,
    pub(crate) create: unsafe extern "C" fn() -> *mut Handle,
    pub(crate) initialize: unsafe extern "C" fn(*mut Handle) -> c_int,
    pub(crate) terminate_destroy: unsafe extern "C" fn(*mut Handle),
    pub(crate) set_option_string: unsafe extern "C" fn(*mut Handle, *const c_char, *const c_char) -> c_int,
    /// Does not wait for the player: the answer comes as an event nobody needs.
    pub(crate) set_property_async:
        unsafe extern "C" fn(*mut Handle, u64, *const c_char, c_int, *mut c_void) -> c_int,
    pub(crate) get_property: unsafe extern "C" fn(*mut Handle, *const c_char, c_int, *mut c_void) -> c_int,
    pub(crate) observe_property: unsafe extern "C" fn(*mut Handle, u64, *const c_char, c_int) -> c_int,
    pub(crate) command: unsafe extern "C" fn(*mut Handle, *mut *const c_char) -> c_int,
    pub(crate) command_async: unsafe extern "C" fn(*mut Handle, u64, *mut *const c_char) -> c_int,
    pub(crate) wait_event: unsafe extern "C" fn(*mut Handle, f64) -> *mut Event,
    pub(crate) error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    pub(crate) render_context_create:
        unsafe extern "C" fn(*mut *mut RenderContext, *mut Handle, *mut RenderParam) -> c_int,
    pub(crate) render_context_set_update_callback:
        unsafe extern "C" fn(*mut RenderContext, Option<unsafe extern "C" fn(*mut c_void)>, *mut c_void),
    pub(crate) render_context_update: unsafe extern "C" fn(*mut RenderContext) -> u64,
    pub(crate) render_context_render: unsafe extern "C" fn(*mut RenderContext, *mut RenderParam) -> c_int,
    pub(crate) render_context_free: unsafe extern "C" fn(*mut RenderContext),
}

// SAFETY: the table holds function pointers into a library that stays loaded, and the
// library handle itself; libmpv's functions may be called from any thread.
unsafe impl Send for Api {}
// SAFETY: as above; nothing in the table is mutated after it is built.
unsafe impl Sync for Api {}

/// libmpv, loaded on first use; `None` when it is not installed.
pub(crate) fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| {
        let api = ["libmpv.so.2", "libmpv.so"].into_iter().find_map(load);
        if api.is_none() {
            log::warn!("libmpv is not installed: no video, no sound");
        }
        api
    })
    .as_ref()
}

fn load(name: &str) -> Option<Api> {
    // SAFETY: loading libmpv runs its initialisers, which have no preconditions. Each
    // symbol is given the signature mpv's headers declare for it.
    unsafe {
        let library = libloading::Library::new(name).ok()?;
        macro_rules! symbol {
            ($name:literal) => {
                *library.get(concat!($name, "\0").as_bytes()).ok()?
            };
        }
        Some(Api {
            create: symbol!("mpv_create"),
            initialize: symbol!("mpv_initialize"),
            terminate_destroy: symbol!("mpv_terminate_destroy"),
            set_option_string: symbol!("mpv_set_option_string"),
            set_property_async: symbol!("mpv_set_property_async"),
            get_property: symbol!("mpv_get_property"),
            observe_property: symbol!("mpv_observe_property"),
            command: symbol!("mpv_command"),
            command_async: symbol!("mpv_command_async"),
            wait_event: symbol!("mpv_wait_event"),
            error_string: symbol!("mpv_error_string"),
            render_context_create: symbol!("mpv_render_context_create"),
            render_context_set_update_callback: symbol!("mpv_render_context_set_update_callback"),
            render_context_update: symbol!("mpv_render_context_update"),
            render_context_render: symbol!("mpv_render_context_render"),
            render_context_free: symbol!("mpv_render_context_free"),
            _library: library,
        })
    }
}

/// A player to be shut down, on its way to the thread that does it, with what it
/// needs until it is gone.
struct Leaving<T>(&'static Api, *mut Handle, T);
// SAFETY: a handle may be used from any thread, and this one is used by nobody else.
unsafe impl<T: Send> Send for Leaving<T> {}

impl<T> Leaving<T> {
    fn go(self) {
        // SAFETY: what `dismiss` was promised.
        unsafe { (self.0.terminate_destroy)(self.1) };
        drop(self.2);
    }
}

/// Shuts a player down without waiting for it. libmpv's own call returns when the
/// player's threads are gone, and a player caught in its audio output never gets
/// there: whoever asked for a sound to stop would stand with it.
///
/// `needs` is what the player reads from to its last moment (the file it plays, held
/// open under a name of ours): it is let go of once the player is gone.
///
/// # Safety
/// `handle` is a live player and nothing uses it afterwards; a render context made
/// for it is already freed.
pub(crate) unsafe fn dismiss<T: Send + 'static>(api: &'static Api, handle: *mut Handle, needs: T) {
    let leaving = Leaving(api, handle, needs);
    let spawned = std::thread::Builder::new().name("wepaper-dismiss".into()).spawn(move || leaving.go());
    if spawned.is_err() {
        // No thread to wait on: the player stays, which is better than standing with it.
        log::warn!("a player could not be shut down");
    }
}
