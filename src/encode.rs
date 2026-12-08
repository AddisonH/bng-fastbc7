//! The replacement encoder: converts the game's source images to RGBA8 and encodes them to BC7
//! with Intel's ISPC encoder, in parallel over rows of 4x4 blocks of every mip level.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use intel_tex_2::RgbaSurface;
use intel_tex_2::bc7::{self, EncodeSettings};
use rayon::prelude::*;

use crate::Game;
use crate::dx::{self, Image, ScratchImage, TexMetadata};

#[derive(Clone, Copy)]
pub struct Profile {
    pub name: &'static str,
    opaque: fn() -> EncodeSettings,
    alpha: fn() -> EncodeSettings,
}

const PROFILES: [Profile; 5] = [
    Profile {
        name: "ultrafast",
        opaque: bc7::opaque_ultra_fast_settings,
        alpha: bc7::alpha_ultra_fast_settings,
    },
    Profile {
        name: "veryfast",
        opaque: bc7::opaque_very_fast_settings,
        alpha: bc7::alpha_very_fast_settings,
    },
    Profile {
        name: "fast",
        opaque: bc7::opaque_fast_settings,
        alpha: bc7::alpha_fast_settings,
    },
    Profile {
        name: "basic",
        opaque: bc7::opaque_basic_settings,
        alpha: bc7::alpha_basic_settings,
    },
    Profile {
        name: "slow",
        opaque: bc7::opaque_slow_settings,
        alpha: bc7::alpha_slow_settings,
    },
];

impl Profile {
    pub fn by_name(name: &str) -> Option<Profile> {
        PROFILES.iter().copied().find(|p| p.name == name)
    }
}

pub struct Config {
    pub log_only: bool,
    pub threads: usize,
    pub profile: Profile,
}

impl Config {
    pub fn from_env() -> Config {
        let threads = std::env::var("BNG_FASTBC7_THREADS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&n| n > 0)
            .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get()));
        let profile = std::env::var("BNG_FASTBC7_PROFILE")
            .ok()
            .and_then(|p| Profile::by_name(&p))
            .unwrap_or(PROFILES[3]);
        Config {
            log_only: std::env::var("BNG_FASTBC7_MODE").is_ok_and(|m| m == "log"),
            threads,
            profile,
        }
    }
}

fn pool(threads: usize) -> &'static rayon::ThreadPool {
    static POOL: OnceLock<rayon::ThreadPool> = OnceLock::new();
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("fastbc7-{i}"))
            .build()
            .expect("thread pool")
    })
}

fn is_direct_8888(f: u32) -> bool {
    matches!(
        f,
        dx::R8G8B8A8_UNORM
            | dx::R8G8B8A8_UNORM_SRGB
            | dx::B8G8R8A8_UNORM
            | dx::B8G8R8X8_UNORM
            | dx::B8G8R8A8_UNORM_SRGB
            | dx::B8G8R8X8_UNORM_SRGB
    )
}

/// Plain float/unorm formats the game's `_LoadScanline` expands to RGBA.
fn is_via_load_scanline(f: u32) -> bool {
    matches!(
        f,
        dx::R32G32B32A32_FLOAT
            | dx::R16G16B16A16_FLOAT
            | dx::R16G16B16A16_UNORM
            | dx::R10G10B10A2_UNORM
            | dx::R16G16_FLOAT
            | dx::R16G16_UNORM
            | dx::R32_FLOAT
            | dx::R8G8_UNORM
            | dx::R16_FLOAT
            | dx::R16_UNORM
            | dx::R8_UNORM
    )
}

/// Returns why the request must go to the original encoder, or `None` if we can serve it exactly.
pub fn unsupported_reason(
    images: &[Image],
    nimages: usize,
    md: &TexMetadata,
    format: u32,
    flags: u64,
    game: &Game,
) -> Option<&'static str> {
    if format != dx::BC7_UNORM && format != dx::BC7_UNORM_SRGB {
        return Some("not BC7");
    }
    if nimages == 0 || images.is_empty() {
        return Some("no images");
    }
    if md.dimension != dx::TEX_DIMENSION_TEXTURE2D {
        return Some("not 2D");
    }
    if !is_direct_8888(md.format) {
        if !is_via_load_scanline(md.format) {
            return Some("source format");
        }
        if game.load_scanline.is_none() {
            return Some("no _LoadScanline");
        }
    }
    if images[..nimages].iter().any(|i| i.format != md.format) {
        return Some("mixed formats");
    }
    // DirectXTex converts between gamma and linear only when exactly one side is sRGB.
    let srgb_in = dx::is_srgb(md.format) || flags & dx::TEX_COMPRESS_SRGB_IN != 0;
    let srgb_out = dx::is_srgb(format) || flags & dx::TEX_COMPRESS_SRGB_OUT != 0;
    if srgb_in != srgb_out {
        return Some("sRGB conversion");
    }
    None
}

#[repr(C, align(16))]
#[derive(Clone, Copy, Default)]
struct XmVector([f32; 4]);

/// Writes row `y` of `src` into `dst` as RGBA8 (`src.width` pixels).
fn convert_row(
    src: &Image,
    y: usize,
    dst: &mut [u8],
    scratch: &mut Vec<XmVector>,
    game: &Game,
) -> bool {
    let w = src.width;
    // SAFETY: `pixels` holds `height` rows of `row_pitch` bytes.
    let s = unsafe { std::slice::from_raw_parts(src.pixels.add(y * src.row_pitch), src.row_pitch) };
    let dst = &mut dst[..w * 4];
    match src.format {
        dx::R8G8B8A8_UNORM | dx::R8G8B8A8_UNORM_SRGB => dst.copy_from_slice(&s[..w * 4]),
        dx::B8G8R8A8_UNORM
        | dx::B8G8R8A8_UNORM_SRGB
        | dx::B8G8R8X8_UNORM
        | dx::B8G8R8X8_UNORM_SRGB => {
            let opaque = matches!(src.format, dx::B8G8R8X8_UNORM | dx::B8G8R8X8_UNORM_SRGB);
            for (d, s) in dst
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(s.as_chunks::<4>().0)
            {
                d.copy_from_slice(&[s[2], s[1], s[0], if opaque { 255 } else { s[3] }]);
            }
        }
        format => {
            let Some(load) = game.load_scanline else {
                return false;
            };
            scratch.resize(w, XmVector::default());
            // SAFETY: `scratch` holds `w` aligned XMVECTORs; `s` is one source row.
            if !unsafe {
                load(
                    scratch.as_mut_ptr().cast(),
                    w,
                    s.as_ptr(),
                    src.row_pitch,
                    format,
                )
            } {
                return false;
            }
            for (d, v) in dst.as_chunks_mut::<4>().0.iter_mut().zip(scratch.iter()) {
                for (d, v) in d.iter_mut().zip(v.0) {
                    *d = (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                }
            }
        }
    }
    true
}

/// Whether every pixel has alpha 255 (decides between the opaque and alpha encoder settings).
fn is_opaque(src: &Image, game: &Game) -> Option<bool> {
    if matches!(src.format, dx::B8G8R8X8_UNORM | dx::B8G8R8X8_UNORM_SRGB) {
        return Some(true);
    }
    let mut row = vec![0u8; src.width * 4];
    let mut scratch = Vec::new();
    for y in 0..src.height {
        if !convert_row(src, y, &mut row, &mut scratch, game) {
            return None;
        }
        if row.as_chunks::<4>().0.iter().any(|p| p[3] != 255) {
            return Some(false);
        }
    }
    Some(true)
}

/// One mip level to encode. Holds raw pointers into the game's images; each work item writes a
/// distinct row of blocks.
struct Job<'a> {
    src: &'a Image,
    dst: *mut u8,
    dst_pitch: usize,
    settings: &'a EncodeSettings,
}
// SAFETY: workers only read `src` and write disjoint block rows of `dst`.
unsafe impl Send for Job<'_> {}
unsafe impl Sync for Job<'_> {}

/// Encodes `images` (a full mip chain / array) into `out`, allocated with the game's
/// `ScratchImage::Initialize`.
///
/// # Safety
/// `images` must be valid DirectXTex images described by `md`, and `out` a valid ScratchImage.
pub unsafe fn fast_compress(
    images: &[Image],
    md: &TexMetadata,
    format: u32,
    out: &mut ScratchImage,
    game: &Game,
    config: &Config,
) -> i32 {
    // SAFETY: the game's own ScratchImage functions on the caller's ScratchImage.
    unsafe {
        (game.release)(out);
        let md2 = TexMetadata { format, ..*md };
        let hr = (game.initialize)(out, &md2, 0);
        if hr < 0 {
            return hr;
        }
    }
    let fail = |out: &mut ScratchImage| {
        // SAFETY: as above.
        unsafe { (game.release)(out) };
        dx::E_FAIL
    };
    if out.nimages != images.len() || out.image.is_null() {
        return fail(out);
    }
    // SAFETY: Initialize filled `nimages` images.
    let dst = unsafe { std::slice::from_raw_parts(out.image, out.nimages) };

    let opaque_settings = (config.profile.opaque)();
    let alpha_settings = (config.profile.alpha)();
    let mut jobs = Vec::with_capacity(images.len());
    for (s, d) in images.iter().zip(dst) {
        if s.width != d.width || s.height != d.height || s.pixels.is_null() || d.pixels.is_null() {
            return fail(out);
        }
        let Some(opaque) = is_opaque(s, game) else {
            return fail(out);
        };
        if d.row_pitch < s.width.div_ceil(4) * 16 {
            return fail(out);
        }
        jobs.push(Job {
            src: s,
            dst: d.pixels,
            dst_pitch: d.row_pitch,
            settings: if opaque {
                &opaque_settings
            } else {
                &alpha_settings
            },
        });
    }

    let items: Vec<(usize, usize)> = jobs
        .iter()
        .enumerate()
        .flat_map(|(j, job)| (0..job.src.height.div_ceil(4)).map(move |r| (j, r)))
        .collect();

    let failed = AtomicBool::new(false);
    pool(config.threads).install(|| {
        items.par_iter().for_each_init(
            || (Vec::<u8>::new(), Vec::<XmVector>::new()),
            |(band, scratch), &(j, block_row)| {
                if failed.load(Ordering::Relaxed) {
                    return;
                }
                let job = &jobs[j];
                let s = job.src;
                let blocks_wide = s.width.div_ceil(4);
                let padded_w = blocks_wide * 4;
                band.resize(padded_w * 4 * 4, 0);
                // Four source rows; partial blocks repeat the last row and column.
                for ry in 0..4 {
                    let y = (block_row * 4 + ry).min(s.height - 1);
                    let row = &mut band[ry * padded_w * 4..(ry + 1) * padded_w * 4];
                    if !convert_row(s, y, row, scratch, game) {
                        failed.store(true, Ordering::Relaxed);
                        return;
                    }
                    for x in s.width..padded_w {
                        row.copy_within((s.width - 1) * 4..s.width * 4, x * 4);
                    }
                }
                let surface = RgbaSurface {
                    data: band,
                    width: padded_w as u32,
                    height: 4,
                    stride: (padded_w * 4) as u32,
                };
                // SAFETY: this block row of the destination belongs to this work item only.
                let blocks = unsafe {
                    std::slice::from_raw_parts_mut(
                        job.dst.add(block_row * job.dst_pitch),
                        blocks_wide * 16,
                    )
                };
                bc7::compress_blocks_into(job.settings, &surface, blocks);
            },
        );
    });
    if failed.into_inner() {
        return fail(out);
    }
    dx::S_OK
}
