//! bng-fastbc7: replaces BeamNG.drive's DirectXTex BC7 encoder with Intel's ISPC BC7 encoder
//! running on all cores. Loaded with `LD_PRELOAD` into the native Linux build.
//!
//! BeamNG compresses terrain material textures on first level load through
//! `DirectX::Compress(const Image*, size_t, const TexMetadata&, DXGI_FORMAT, TEX_COMPRESS_FLAGS,
//! float, ScratchImage&)`. The executable exports that symbol, so we find it with `dlsym`, check
//! that its first instructions are the ones we expect, and detour it with `retour`. BC7 requests we
//! can serve exactly are encoded here; everything else goes to the original.

mod dx;
mod encode;
mod log;

use std::ffi::{CStr, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use dx::{CompressFn, Image, InitializeFn, LoadScanlineFn, ReleaseFn, ScratchImage, TexMetadata};
use retour::GenericDetour;

/// The game's DirectXTex functions we use.
#[derive(Clone, Copy)]
pub(crate) struct Game {
    pub initialize: InitializeFn,
    pub release: ReleaseFn,
    pub load_scanline: Option<LoadScanlineFn>,
}

static DETOUR: OnceLock<GenericDetour<CompressFn>> = OnceLock::new();
static GAME: OnceLock<Game> = OnceLock::new();
static CONFIG: OnceLock<encode::Config> = OnceLock::new();

static FAST_CALLS: AtomicU64 = AtomicU64::new(0);
static FAST_US: AtomicU64 = AtomicU64::new(0);
static ORIGINAL_CALLS: AtomicU64 = AtomicU64::new(0);
static ORIGINAL_US: AtomicU64 = AtomicU64::new(0);

const COMPRESS_SYM: &CStr =
    c"_ZN7DirectX8CompressEPKNS_5ImageEmRKNS_11TexMetadataE11DXGI_FORMATNS_18TEX_COMPRESS_FLAGSEfRNS_12ScratchImageE";
const INITIALIZE_SYM: &CStr =
    c"_ZN7DirectX12ScratchImage10InitializeERKNS_11TexMetadataENS_8CP_FLAGSE";
const RELEASE_SYM: &CStr = c"_ZN7DirectX12ScratchImage7ReleaseEv";
/// Older DirectXTex (BeamNG 0.40) exports `DirectX::_LoadScanline`; newer ones
/// `DirectX::Internal::LoadScanline`.
const LOAD_SCANLINE_SYMS: [&CStr; 2] = [
    c"_ZN7DirectX13_LoadScanlineEPDv4_fmPKvm11DXGI_FORMAT",
    c"_ZN7DirectX8Internal12LoadScanlineEPDv4_fmPKvm11DXGI_FORMAT",
];

/// The prologue of `DirectX::Compress` in the builds we have checked: endbr64; push r15; push r14;
/// push r13; push r12; push rbp; push rbx; sub rsp,0x58. A different prologue means a different
/// build of DirectXTex, whose struct layouts we have not checked.
const KNOWN_PROLOGUE: [u8; 18] = [
    0xf3, 0x0f, 0x1e, 0xfa, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x55, 0x53, 0x48, 0x83,
    0xec, 0x58,
];

/// The detour target: same signature as `DirectX::Compress`.
unsafe extern "C" fn hook_compress(
    src: *const Image,
    nimages: usize,
    metadata: *const TexMetadata,
    format: u32,
    flags: u64,
    threshold: f32,
    out: *mut ScratchImage,
) -> i32 {
    let start = Instant::now();
    let config = CONFIG
        .get()
        .expect("configured before the detour is enabled");
    let game = GAME.get().expect("resolved before the detour is enabled");
    // SAFETY: the game passes valid pointers, as it would to the original.
    let (images, md) = unsafe { (std::slice::from_raw_parts(src, nimages.max(1)), &*metadata) };

    let reason = if config.log_only {
        Some("log mode")
    } else {
        encode::unsupported_reason(images, nimages, md, format, flags, game)
    };

    if reason.is_none() {
        // SAFETY: as above; `out` is the caller's ScratchImage.
        let result = catch_unwind(AssertUnwindSafe(|| unsafe {
            encode::fast_compress(&images[..nimages], md, format, &mut *out, game, config)
        }));
        let us = start.elapsed().as_micros() as u64;
        FAST_CALLS.fetch_add(1, Ordering::Relaxed);
        FAST_US.fetch_add(us, Ordering::Relaxed);
        let hr = match result {
            Ok(hr) => hr,
            Err(_) => dx::E_FAIL,
        };
        log::line(format_args!(
            "fast     {}x{} mips={} n={} fmt {}->{} flags={:#x} profile={} threads={}: {:.1} ms hr={:#x}{}",
            md.width,
            md.height,
            md.mip_levels,
            nimages,
            md.format,
            format,
            flags,
            config.profile.name,
            config.threads,
            us as f64 / 1000.0,
            hr as u32,
            if result.is_err() { " (panicked)" } else { "" }
        ));
        if hr >= 0 {
            return hr;
        }
        // Never leave the game without a texture: fall through to the original.
    }

    let start = Instant::now();
    // SAFETY: calls the original function with the caller's arguments.
    let hr = unsafe {
        DETOUR
            .get()
            .unwrap()
            .call(src, nimages, metadata, format, flags, threshold, out)
    };
    let us = start.elapsed().as_micros() as u64;
    ORIGINAL_CALLS.fetch_add(1, Ordering::Relaxed);
    ORIGINAL_US.fetch_add(us, Ordering::Relaxed);
    log::line(format_args!(
        "original {}x{} mips={} n={} fmt {}->{} flags={:#x} ({}): {:.1} ms hr={:#x}",
        md.width,
        md.height,
        md.mip_levels,
        nimages,
        md.format,
        format,
        flags,
        reason.unwrap_or("fast path failed"),
        us as f64 / 1000.0,
        hr as u32
    ));
    hr
}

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

fn install() -> Result<(), String> {
    let target = dlsym(COMPRESS_SYM);
    let initialize = dlsym(INITIALIZE_SYM);
    let release = dlsym(RELEASE_SYM);
    if target.is_null() || initialize.is_null() || release.is_null() {
        return Err(format!(
            "DirectXTex symbols missing (Compress={target:?} Initialize={initialize:?} Release={release:?})"
        ));
    }
    let load_scanline = LOAD_SCANLINE_SYMS
        .iter()
        .map(|s| dlsym(s))
        .find(|p| !p.is_null());

    // SAFETY: the symbol points at executable code at least this long.
    let prologue = unsafe { std::slice::from_raw_parts(target as *const u8, KNOWN_PROLOGUE.len()) };
    if prologue != KNOWN_PROLOGUE && std::env::var_os("BNG_FASTBC7_FORCE").is_none() {
        return Err("unexpected prologue at DirectX::Compress (game updated?); BNG_FASTBC7_FORCE=1 overrides".into());
    }

    // SAFETY: the addresses come from the game's own exports with the signatures in `dx`.
    let game = unsafe {
        Game {
            initialize: std::mem::transmute::<*mut c_void, InitializeFn>(initialize),
            release: std::mem::transmute::<*mut c_void, ReleaseFn>(release),
            load_scanline: load_scanline
                .map(|p| std::mem::transmute::<*mut c_void, LoadScanlineFn>(p)),
        }
    };
    let _ = GAME.set(game);

    // SAFETY: `target` is DirectX::Compress, whose signature `CompressFn` mirrors.
    let detour = unsafe {
        let target: CompressFn = std::mem::transmute::<*mut c_void, CompressFn>(target);
        GenericDetour::<CompressFn>::new(target, hook_compress as CompressFn)
            .map_err(|e| format!("detour: {e}"))?
    };
    let detour = DETOUR.get_or_init(|| detour);
    // SAFETY: runs from the library constructor, before the game starts any thread.
    unsafe { detour.enable() }.map_err(|e| format!("enable detour: {e}"))
}

extern "C" fn summary() {
    log::line(format_args!(
        "summary: fast {} calls {:.0} ms, original {} calls {:.0} ms",
        FAST_CALLS.load(Ordering::Relaxed),
        FAST_US.load(Ordering::Relaxed) as f64 / 1000.0,
        ORIGINAL_CALLS.load(Ordering::Relaxed),
        ORIGINAL_US.load(Ordering::Relaxed) as f64 / 1000.0
    ));
}

#[ctor::ctor(unsafe)]
fn init() {
    if std::env::var_os("BNG_FASTBC7_DISABLE").is_some() || !is_main_beamng_process() {
        return;
    }
    log::open();
    let config = CONFIG.get_or_init(encode::Config::from_env);
    let result = catch_unwind(install).unwrap_or_else(|_| Err("panicked while installing".into()));
    match &result {
        Ok(()) => log::line(format_args!(
            "bng-fastbc7 {} installed: mode={} profile={} threads={}",
            env!("CARGO_PKG_VERSION"),
            if config.log_only { "log" } else { "fast" },
            config.profile.name,
            config.threads
        )),
        Err(e) => log::line(format_args!(
            "bng-fastbc7 {} NOT installed: {e}",
            env!("CARGO_PKG_VERSION")
        )),
    }
    // SAFETY: registers a plain extern "C" function.
    unsafe { libc::atexit(summary) };
}

/// Lets other tools check the library version.
#[unsafe(no_mangle)]
pub extern "C" fn bng_fastbc7_version() -> *const std::ffi::c_char {
    concat!(env!("CARGO_PKG_VERSION"), "\0").as_ptr().cast()
}

/// For `tools/selftest.cpp`: runs the fast path against a real DirectXTex build, with that
/// build's `ScratchImage` functions standing in for the game's. Returns the HRESULT, or 1 if the
/// request would have gone to the original encoder.
///
/// # Safety
/// The pointers must be what `DirectX::Compress` would receive, and the function pointers must
/// have the signatures in `dx`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bng_fastbc7_selftest(
    src: *const Image,
    nimages: usize,
    metadata: *const TexMetadata,
    format: u32,
    flags: u64,
    out: *mut ScratchImage,
    initialize: Option<InitializeFn>,
    release: Option<ReleaseFn>,
    load_scanline: Option<LoadScanlineFn>,
    profile: *const std::ffi::c_char,
    threads: i32,
) -> i32 {
    let mut config = encode::Config::from_env();
    if !profile.is_null() {
        // SAFETY: caller passes a C string.
        let name = unsafe { CStr::from_ptr(profile) }.to_string_lossy();
        if let Some(p) = encode::Profile::by_name(&name) {
            config.profile = p;
        }
    }
    if threads > 0 {
        config.threads = threads as usize;
    }
    // SAFETY: caller contract.
    let (images, md) = unsafe { (std::slice::from_raw_parts(src, nimages.max(1)), &*metadata) };
    let (Some(initialize), Some(release)) = (initialize, release) else {
        // Without the allocation functions we can only answer whether we would take the request.
        let dummy = Game {
            initialize: dx::unreachable_initialize,
            release: dx::unreachable_release,
            load_scanline,
        };
        return if encode::unsupported_reason(images, nimages, md, format, flags, &dummy).is_some() {
            1
        } else {
            0
        };
    };
    let game = Game {
        initialize,
        release,
        load_scanline,
    };
    if encode::unsupported_reason(images, nimages, md, format, flags, &game).is_some() {
        return 1;
    }
    // SAFETY: caller contract.
    unsafe { encode::fast_compress(&images[..nimages], md, format, &mut *out, &game, &config) }
}
