//! UI hook: BeamNG.drive draws its UI with an offscreen CEF browser driven by external begin
//! frames, 30 a second while idle, and a UI frame takes two of them, so the menus run at 15 fps.
//! We create that browser without external begin frames instead, so Chromium paces its own
//! frames at `FRAME_RATE`; the game's message loop still collects them. The game's begin frames
//! are dropped.

#[allow(
    non_camel_case_types,
    non_snake_case,
    non_upper_case_globals,
    dead_code,
    clippy::all
)]
mod cef;

use std::ffi::{CStr, c_int, c_void};
use std::ptr::fn_addr_eq;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use cef::{
    _cef_dictionary_value_t, _cef_request_context_t, cef_browser_host_t, cef_browser_settings_t,
    cef_browser_t, cef_client_t, cef_life_span_handler_t, cef_string_t, cef_window_info_t,
};

use crate::log;

const FRAME_RATE: c_int = 60;

static ENABLED: AtomicBool = AtomicBool::new(false);

type CreateBrowserSync = unsafe extern "C" fn(
    *const cef_window_info_t,
    *mut cef_client_t,
    *const cef_string_t,
    *const cef_browser_settings_t,
    *mut _cef_dictionary_value_t,
    *mut _cef_request_context_t,
) -> *mut cef_browser_t;
type GetHost = unsafe extern "C" fn(*mut cef_browser_t) -> *mut cef_browser_host_t;
type GetLifeSpanHandler = unsafe extern "C" fn(*mut cef_client_t) -> *mut cef_life_span_handler_t;
type OnAfterCreated = unsafe extern "C" fn(*mut cef_life_span_handler_t, *mut cef_browser_t);
type VersionInfo = unsafe extern "C" fn(c_int) -> c_int;

static REAL_CREATE: OnceLock<Option<CreateBrowserSync>> = OnceLock::new();
static REAL_GET_HOST: OnceLock<GetHost> = OnceLock::new();
static REAL_GET_LSH: OnceLock<GetLifeSpanHandler> = OnceLock::new();
static REAL_AFTER_CREATED: OnceLock<OnAfterCreated> = OnceLock::new();

pub(crate) fn init() {
    ENABLED.store(true, Ordering::Relaxed);
}

fn next_symbol(name: &CStr) -> *mut c_void {
    // SAFETY: plain symbol lookup in the libraries after this one.
    unsafe { libc::dlsym(libc::RTLD_NEXT, name.as_ptr()) }
}

/// The struct layouts in `cef` are only valid for the CEF build they were generated from.
fn cef_matches_bindings() -> bool {
    let p = next_symbol(c"cef_version_info");
    if p.is_null() {
        return false;
    }
    // SAFETY: `cef_version_info` has this signature in every CEF version.
    let info = unsafe { std::mem::transmute::<*mut c_void, VersionInfo>(p) };
    // SAFETY: entries 0..=2 are the CEF major, minor and patch version.
    let running = unsafe { [info(0), info(1), info(2)] }.map(|v| v as u32);
    let expected = [
        cef::CEF_VERSION_MAJOR,
        cef::CEF_VERSION_MINOR,
        cef::CEF_VERSION_PATCH,
    ];
    if running != expected {
        log::line(format_args!(
            "ui: CEF {running:?} differs from the {expected:?} this was built for; not changing the UI"
        ));
    }
    running == expected
}

unsafe extern "C" fn no_begin_frame(_: *mut cef_browser_host_t) {}

unsafe extern "C" fn get_host(b: *mut cef_browser_t) -> *mut cef_browser_host_t {
    // SAFETY: only installed after REAL_GET_HOST is set; CEF passes its own browser.
    let h = unsafe { REAL_GET_HOST.get().unwrap()(b) };
    if let Some(h) = unsafe { h.as_mut() } {
        h.send_external_begin_frame = Some(no_begin_frame);
    }
    h
}

/// CEF hands the game a separate wrapper struct for each reference to the browser.
unsafe fn adopt(b: *mut cef_browser_t) {
    // SAFETY: CEF passes a valid browser or null.
    let Some(b) = (unsafe { b.as_mut() }) else {
        return;
    };
    let Some(real) = b.get_host else { return };
    if fn_addr_eq(real, get_host as GetHost)
        || !fn_addr_eq(*REAL_GET_HOST.get_or_init(|| real), real)
    {
        return;
    }
    b.get_host = Some(get_host);
}

unsafe extern "C" fn on_after_created(h: *mut cef_life_span_handler_t, b: *mut cef_browser_t) {
    // SAFETY: as in `adopt`; the real handler gets the same arguments.
    unsafe {
        adopt(b);
        REAL_AFTER_CREATED.get().unwrap()(h, b);
    }
}

unsafe extern "C" fn get_life_span_handler(c: *mut cef_client_t) -> *mut cef_life_span_handler_t {
    // SAFETY: only installed after REAL_GET_LSH is set; CEF passes the game's client.
    let h = unsafe { REAL_GET_LSH.get().unwrap()(c) };
    if let Some(h) = unsafe { h.as_mut() }
        && let Some(real) = h.on_after_created
        && !fn_addr_eq(real, on_after_created as OnAfterCreated)
        && fn_addr_eq(*REAL_AFTER_CREATED.get_or_init(|| real), real)
    {
        h.on_after_created = Some(on_after_created);
    }
    h
}

/// Copies of the game's settings for a self-paced browser, if this is the UI browser and we
/// know its layout.
unsafe fn self_paced(
    w: *const cef_window_info_t,
    s: *const cef_browser_settings_t,
) -> Option<(cef_window_info_t, cef_browser_settings_t)> {
    // SAFETY: the game passes valid structs or null.
    let (w, s) = unsafe { (w.as_ref()?, s.as_ref()?) };
    if w.windowless_rendering_enabled == 0 || w.external_begin_frame_enabled == 0 {
        return None;
    }
    if w.size != size_of::<cef_window_info_t>() || s.size != size_of::<cef_browser_settings_t>() {
        log::line(format_args!(
            "ui: unexpected CEF struct sizes {} and {}; not changing the UI",
            w.size, s.size
        ));
        return None;
    }
    if !cef_matches_bindings() {
        return None;
    }
    Some((
        cef_window_info_t {
            external_begin_frame_enabled: 0,
            ..*w
        },
        cef_browser_settings_t {
            windowless_frame_rate: FRAME_RATE,
            ..*s
        },
    ))
}

/// # Safety
/// Called by the game with the arguments of CEF's `cef_browser_host_create_browser_sync`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cef_browser_host_create_browser_sync(
    w: *const cef_window_info_t,
    c: *mut cef_client_t,
    url: *const cef_string_t,
    s: *const cef_browser_settings_t,
    extra: *mut _cef_dictionary_value_t,
    ctx: *mut _cef_request_context_t,
) -> *mut cef_browser_t {
    let real = *REAL_CREATE.get_or_init(|| {
        let p = next_symbol(c"cef_browser_host_create_browser_sync");
        // SAFETY: CEF's function of this name has this signature.
        (!p.is_null()).then(|| unsafe { std::mem::transmute::<*mut c_void, CreateBrowserSync>(p) })
    });
    let Some(real) = real else {
        return std::ptr::null_mut();
    };

    // SAFETY: the game's arguments are passed on unchanged or as patched copies.
    unsafe {
        let Some((wi, bs)) = ENABLED
            .load(Ordering::Relaxed)
            .then(|| self_paced(w, s))
            .flatten()
        else {
            return real(w, c, url, s, extra, ctx);
        };
        if let Some(client) = c.as_mut()
            && let Some(real_lsh) = client.get_life_span_handler
            && !fn_addr_eq(real_lsh, get_life_span_handler as GetLifeSpanHandler)
            && fn_addr_eq(*REAL_GET_LSH.get_or_init(|| real_lsh), real_lsh)
        {
            client.get_life_span_handler = Some(get_life_span_handler);
        }
        let b = real(&wi, c, url, &bs, extra, ctx);
        adopt(b);
        log::line(format_args!(
            "ui: the UI paces its own frames at {FRAME_RATE} fps"
        ));
        b
    }
}
