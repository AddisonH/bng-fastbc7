//! DirectXTex's ABI on x86-64 Linux. Layouts checked against BeamNG's disassembly
//! (`ScratchImage::Release` frees `image` at 0x48 and `memory` at 0x50) and against upstream
//! DirectXTex by `tools/selftest.cpp`.

use std::mem::{offset_of, size_of};

#[repr(C)]
#[derive(Debug)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub format: u32,
    pub row_pitch: usize,
    pub slice_pitch: usize,
    pub pixels: *mut u8,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TexMetadata {
    pub width: usize,
    pub height: usize,
    pub depth: usize,
    pub array_size: usize,
    pub mip_levels: usize,
    pub misc_flags: u32,
    pub misc_flags2: u32,
    pub format: u32,
    pub dimension: u32,
}

#[repr(C)]
pub struct ScratchImage {
    pub nimages: usize,
    pub size: usize,
    pub metadata: TexMetadata,
    pub image: *mut Image,
    pub memory: *mut u8,
}

const _: () = {
    assert!(size_of::<Image>() == 48);
    assert!(size_of::<TexMetadata>() == 56);
    assert!(offset_of!(ScratchImage, image) == 0x48);
    assert!(offset_of!(ScratchImage, memory) == 0x50);
};

// DirectXTex's flag enums are `: unsigned long`, so 64-bit on Linux.
pub type CompressFn = unsafe extern "C" fn(
    *const Image,
    usize,
    *const TexMetadata,
    u32,
    u64,
    f32,
    *mut ScratchImage,
) -> i32;
pub type InitializeFn = unsafe extern "C" fn(*mut ScratchImage, *const TexMetadata, u64) -> i32;
pub type ReleaseFn = unsafe extern "C" fn(*mut ScratchImage);
/// `bool _LoadScanline(XMVECTOR* dst, size_t count, const void* src, size_t size, DXGI_FORMAT)`;
/// `dst` must be 16-byte aligned.
pub type LoadScanlineFn = unsafe extern "C" fn(*mut [f32; 4], usize, *const u8, usize, u32) -> bool;

pub unsafe extern "C" fn unreachable_initialize(
    _: *mut ScratchImage,
    _: *const TexMetadata,
    _: u64,
) -> i32 {
    E_FAIL
}
pub unsafe extern "C" fn unreachable_release(_: *mut ScratchImage) {}

pub const S_OK: i32 = 0;
pub const E_FAIL: i32 = 0x8000_4005_u32 as i32;

pub const TEX_DIMENSION_TEXTURE2D: u32 = 3;
pub const TEX_COMPRESS_SRGB_IN: u64 = 0x0100_0000;
pub const TEX_COMPRESS_SRGB_OUT: u64 = 0x0200_0000;

// DXGI_FORMAT values we handle.
pub const R32G32B32A32_FLOAT: u32 = 2;
pub const R16G16B16A16_FLOAT: u32 = 10;
pub const R16G16B16A16_UNORM: u32 = 11;
pub const R10G10B10A2_UNORM: u32 = 24;
pub const R8G8B8A8_UNORM: u32 = 28;
pub const R8G8B8A8_UNORM_SRGB: u32 = 29;
pub const R16G16_FLOAT: u32 = 34;
pub const R16G16_UNORM: u32 = 35;
pub const R32_FLOAT: u32 = 41;
pub const R8G8_UNORM: u32 = 49;
pub const R16_FLOAT: u32 = 54;
pub const R16_UNORM: u32 = 56;
pub const R8_UNORM: u32 = 61;
pub const BC1_UNORM_SRGB: u32 = 72;
pub const BC2_UNORM_SRGB: u32 = 75;
pub const BC3_UNORM_SRGB: u32 = 78;
pub const B8G8R8A8_UNORM: u32 = 87;
pub const B8G8R8X8_UNORM: u32 = 88;
pub const B8G8R8A8_UNORM_SRGB: u32 = 91;
pub const B8G8R8X8_UNORM_SRGB: u32 = 93;
pub const BC7_UNORM: u32 = 98;
pub const BC7_UNORM_SRGB: u32 = 99;

pub fn is_srgb(f: u32) -> bool {
    matches!(
        f,
        R8G8B8A8_UNORM_SRGB
            | B8G8R8A8_UNORM_SRGB
            | B8G8R8X8_UNORM_SRGB
            | BC7_UNORM_SRGB
            | BC1_UNORM_SRGB
            | BC2_UNORM_SRGB
            | BC3_UNORM_SRGB
    )
}
