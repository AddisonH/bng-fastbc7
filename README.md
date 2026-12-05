# bng-fastbc7

Faster first-time level loads for the native Linux build of BeamNG.drive.

The first time BeamNG loads a level it builds a terrain material cache
(`temp/art/terrainMaterialCache/*.dds`), compressing every packed terrain texture to BC7 with
DirectXTex's quick BC7 mode. On a Steam Machine that is one to two minutes inside the single
"TerrainBlock" loading step, and it happens again whenever a game update clears `temp/`.

`libbng_fastbc7.so` is an `LD_PRELOAD` library (Rust) that replaces that encoder with Intel's ISPC
BC7 encoder on every core. No game files are changed.

| Hirochi Raceway, cold cache, Steam Machine | Before | With the hook |
|---|---|---|
| TerrainBlock loading step | 80.4 s | 7.4 s |
| Whole level load | | 11.2 s |
| BC7 quality, top mip (self-test, PSNR) | 37.0 dB | 40.9 dB |

## How it works

- The game executable exports DirectXTex's symbols. At startup the library looks up
  `DirectX::Compress(const Image*, size_t, const TexMetadata&, DXGI_FORMAT, TEX_COMPRESS_FLAGS, float, ScratchImage&)`
  with `dlsym`, checks that its prologue matches the build it was verified against, and detours
  it with [`retour`](https://crates.io/crates/retour). The original stays callable through the
  detour's trampoline.
- BC7 requests are encoded with [`intel_tex_2`](https://crates.io/crates/intel_tex_2)
  (`basic` profile by default; opaque or alpha settings chosen per mip level), split into rows of
  4x4 blocks across all mip levels on a [`rayon`](https://crates.io/crates/rayon) pool. The output
  `ScratchImage` is allocated with the game's own `ScratchImage::Initialize`, so memory ownership is
  unchanged. Sources in other formats are expanded with the game's own `_LoadScanline`.
- Everything else goes to the original encoder: other formats, conversions it does not mirror
  exactly (a linear source into an sRGB target), unexpected sizes. If the fast path fails or
  panics, the call also falls back to the original.
- If the symbols are missing or the prologue differs (a game update), the library does nothing.
- CEF helper processes (same binary, `--type=...`) are left alone.

The game calls the encoder with `TEX_COMPRESS_PARALLEL | TEX_COMPRESS_BC7_QUICK` (plus
`SRGB_IN | SRGB_OUT` on one call site). BeamNG's DirectXTex already spreads a texture across
threads; the gain comes from ISPC's encoder being far faster than DirectXTex's, at higher quality
than its quick mode.

## Use

Install:

```
cargo build --release
mkdir -p ~/.local/share/bng-fastbc7
cp target/release/libbng_fastbc7.so ~/.local/share/bng-fastbc7/
```

Steam launch options (combine with other variables such as `BNG_FSR4=1`):

```
LD_PRELOAD=/home/<user>/.local/share/bng-fastbc7/libbng_fastbc7.so:$LD_PRELOAD %command%
```

Log: `~/.cache/bng-fastbc7/events.log` (one line per texture, plus a summary on exit).

| Variable | Effect |
|---|---|
| `BNG_FASTBC7_PROFILE` | `ultrafast`, `veryfast`, `fast`, `basic` (default), `slow` |
| `BNG_FASTBC7_THREADS` | worker threads (default: all) |
| `BNG_FASTBC7_MODE=log` | detour installed but every call goes to the original encoder, timed |
| `BNG_FASTBC7_FORCE=1` | install even if the prologue differs from the verified build (risky) |
| `BNG_FASTBC7_DISABLE=1` | do nothing |

To rebuild the cache with the fast encoder, delete (or move away)
`~/.local/share/BeamNG/BeamNG.drive/current/temp/art/terrainMaterialCache/` and load a level.

The library needs glibc 2.34 or newer and `libgcc_s.so.1`, both of which the game itself needs.

## Tools (C++)

`tools/` holds two C++ programs that compare against real DirectXTex:

- `bench`: DirectXTex BC7 (default and quick modes) vs Intel ISPC profiles on BeamNG terrain
  source textures, single- and multi-threaded, with PSNR.
- `selftest`: loads the hook library and runs its fast path (`bng_fastbc7_selftest`) against
  DirectXTex's `Compress` on full mip chains, with the game's flags and formats. Checks image
  count, sizes, pitches and quality, and that a linear-to-sRGB request is refused.

They need DirectXTex, DirectXMath and DirectX-Headers installed in `CMAKE_PREFIX_PATH` (build
DirectXTex with `-DBC_USE_OPENMP=OFF -DBUILD_TOOLS=OFF -DBUILD_SAMPLE=OFF -DBUILD_DX11=OFF -DBUILD_DX12=OFF`),
`sal.h` from dotnet/runtime (`src/coreclr/pal/inc/rt/sal.h`) on the include path, and the
[ISPC](https://github.com/ispc/ispc) compiler for `bench`.

```
cmake -S tools -B tools/build -G Ninja -DCMAKE_PREFIX_PATH=<prefix> -DCMAKE_CXX_FLAGS=-I<prefix>/include -DCMAKE_ISPC_COMPILER=<ispc>
cmake --build tools/build
./tools/build/selftest target/release/libbng_fastbc7.so tools/bench/samples/t_dirt_grass_b.png
./tools/build/bench tools/bench/samples t_dirt_grass t_forest_ground_02
```

The samples are terrain PNGs from the game's `content/levels/hirochi_raceway.zip`
(`levels/hirochi_raceway/art/terrains/`); they are not included.

## Licenses

- This project: no license chosen yet.
- `intel_tex_2`: MIT or Apache-2.0. `tools/third_party/ispc_texcomp`: Intel ISPC Texture
  Compressor, MIT. `tools/third_party/bcdec.h`, `tools/third_party/stb_image.h`: MIT or public
  domain.
- BeamNG.drive is not affiliated with this project.
