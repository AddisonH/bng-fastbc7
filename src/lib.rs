//! bng-tune: performance fixes for the native Linux build of BeamNG.drive, loaded with
//! `LD_PRELOAD`. Each lives in its own module and can be turned off on its own.

mod bc7;
mod log;
mod ui;

use std::ffi::{CStr, c_void};

fn is_main_beamng_process() -> bool {
    let Ok(exe) = std::fs::read_link("/proc/self/exe") else {
        return false;
    };
    if !exe.to_string_lossy().contains("BeamNG.drive.x64") {
        return false;
    }
    // CEF helper processes run the same binary with --type=...
    let Ok(cmdline) = std::fs::read("/proc/self/cmdline") else {
        return false;
    };
    !cmdline
        .split(|&b| b == 0)
        .any(|arg| arg.starts_with(b"--type="))
}

fn dlsym(name: &CStr) -> *mut c_void {
    // SAFETY: plain symbol lookup in the global scope.
    unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) }
}

#[ctor::ctor(unsafe)]
fn init() {
    if std::env::var_os("BNG_TUNE_DISABLE").is_some() || !is_main_beamng_process() {
        return;
    }
    log::open();
    if std::env::var_os("BNG_TUNE_BC7_DISABLE").is_none() {
        bc7::init();
    }
    if std::env::var_os("BNG_TUNE_UI_DISABLE").is_none() {
        ui::init();
    }
}

/// Lets other tools check the library version.
#[unsafe(no_mangle)]
pub extern "C" fn bng_tune_version() -> *const std::ffi::c_char {
    concat!(env!("CARGO_PKG_VERSION"), "\0").as_ptr().cast()
}
