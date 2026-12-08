# bng-tune

Performance fixes for the native Linux build of BeamNG.drive. No game files are changed.

- **Faster first-time level loads.** The first time BeamNG loads a level it builds a terrain
  texture cache, compressing every terrain texture with a slow encoder. On a Steam Machine that
  is one to two minutes with the loading bar standing still, for every level, and again after
  game updates (they clear the cache). bng-tune swaps in a much faster encoder.
- **Smoother menus.** The game updates its UI only on every other frame it sends, so menus run
  at 15 fps when idle and 20 to 30 fps while navigating. bng-tune lets the UI update itself at
  60 fps, and a small UI mod removes work some menu pages repeat on every input.

| Hirochi Raceway, empty cache, Steam Machine | Without | With bng-tune |
|---|---|---|
| Terrain loading step | 80.4 s | 7.5 s |
| Whole level load | | 11.0 s |
| Texture quality (PSNR, higher is better) | 37.0 dB | 40.9 dB |

Once a level's cache exists, loads are fast with or without this (3.8 s here).

| Main menu UI, desktop | Without | With bng-tune |
|---|---|---|
| Idle | 15 fps | 60 fps |
| Navigating with a controller | 20–30 fps | 50–60 fps |

## Status

Provided as is. Tested with **BeamNG.drive 0.40.6** (native Linux build) on a Steam Machine running
SteamOS and on an Arch desktop. Each part checks that the game is the build it was made for; after
a game update that changes the relevant code it disables itself and the game behaves as usual.
Issues and pull requests are welcome, but there is no promise of support.

Only the **native Linux build** (`BinLinux/BeamNG.drive.x64`) is supported, not the Windows
version running through Proton.

## Install

In a terminal (on a Steam Deck or Steam Machine: Desktop Mode, then Konsole), paste:

```
curl -fsSL https://raw.githubusercontent.com/AddisonH/bng-tune/master/install.sh | bash
```

It downloads the latest release (checking its checksum), installs the library to
`~/.local/share/bng-tune/` and the UI mod to the game's `mods` folder, and adds the library to
BeamNG.drive's launch options, keeping any you already have. Steam has to close for a few seconds while its settings change; the script asks
first, then starts it again. A backup of the settings file is kept next to it
(`localconfig.vdf.bak-bng-tune-*`).

To uninstall:

```
curl -fsSL https://raw.githubusercontent.com/AddisonH/bng-tune/master/install.sh | bash -s -- --uninstall
```

To check it worked, start the game and look at `~/.cache/bng-tune/events.log`: it should say
`installed` and `the UI paces its own frames`, and list one `fast` line per texture once you
load a level.

Levels you have already loaded keep their existing cache. To rebuild it with the better-quality
encoder, delete `~/.local/share/BeamNG/BeamNG.drive/current/temp/art/terrainMaterialCache/` while
the game is closed.

### Manual install

1. Download `bng-tune-<version>-x86_64-linux.tar.gz` from the
   [releases page](https://github.com/AddisonH/bng-tune/releases), extract
   `libbng_tune.so` to `~/.local/share/bng-tune/`, and copy `bng_tune.zip` to
   `~/.local/share/BeamNG/BeamNG.drive/current/mods/`.
2. In Steam: BeamNG.drive → Properties → Launch Options, paste:

   ```
   LD_PRELOAD=$HOME/.local/share/bng-tune/libbng_tune.so:$LD_PRELOAD %command%
   ```

   If you already have launch options, put this before them, e.g.
   `LD_PRELOAD=... BNG_FSR4=1 %command%`.

To uninstall, remove the launch option, the `~/.local/share/bng-tune` folder and `bng_tune.zip`.

### Options

Add these before `%command%` like the `LD_PRELOAD` part.

| Variable | Effect |
|---|---|
| `BNG_TUNE_BC7_PROFILE` | `ultrafast`, `veryfast`, `fast`, `basic` (default), `slow`: speed vs quality |
| `BNG_TUNE_BC7_THREADS` | worker threads (default: all) |
| `BNG_TUNE_BC7_MODE=log` | use the game's own encoder but log how long each texture takes |
| `BNG_TUNE_BC7_FORCE=1` | run even on a game build it was not tested with (risky) |
| `BNG_TUNE_BC7_DISABLE=1` | leave terrain texture compression alone |
| `BNG_TUNE_UI_DISABLE=1` | leave UI frame pacing alone |
| `BNG_TUNE_DISABLE=1` | do nothing |

The UI mod can be turned off in the game's mod manager like any other mod.

## How it works

### Terrain textures

The game compresses terrain textures to BC7 with Microsoft's DirectXTex library, compiled into the
executable, using its quick BC7 mode (`TEX_COMPRESS_PARALLEL | TEX_COMPRESS_BC7_QUICK`, plus
`SRGB_IN | SRGB_OUT` at one call site). BeamNG's copy already spreads each texture across threads;
the gain comes from Intel's ISPC encoder being far faster than DirectXTex's, at higher quality than
its quick mode.

- The executable exports DirectXTex's symbols. At startup the library looks up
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
- If the symbols are missing or the prologue differs, the library does nothing.
- CEF helper processes (same binary, `--type=...`) are left alone.

The library needs glibc 2.34 or newer and `libgcc_s.so.1`, both of which the game itself needs.

### UI

BeamNG draws its UI with an embedded Chromium (CEF) rendering offscreen. The game drives it with
external begin frames: 30 a second while idle, up to 60 while something changes. A UI frame needs
two of them, one to produce it and one to display it, so the UI runs at half that rate.

- The library replaces `cef_browser_host_create_browser_sync`, which the game imports from
  `libcef.so`. For the offscreen UI browser it turns external begin frames off and sets a 60 fps
  frame rate, so Chromium schedules its own frames; the game's message loop still collects them.
  The game's begin frames are dropped. It only does this if the running CEF is the version its
  struct definitions come from (`scripts/cef-bindings.sh`).
- The UI mod (`mod/`) is a UI mod entry point. When the UI starts it replaces a few functions of
  the running UI, and puts them back on unload:
  - The navigation watchdog checked the visibility of every item on a page, about 5 ms each
    time, only to learn whether any was visible. It now stops at the first.
  - The game resends the menu's unchanged global streams every frame; they are no longer
    rebroadcast to the page unless they change.
  - The Controls › Bindings page rebuilt the bindings of every action from all devices on
    most inputs. Each lookup is now cached until the bindings it read change.

## Building

```
cargo build --release          # target/release/libbng_tune.so
scripts/release.sh             # release tarball with licenses in dist/
```

### Tools (C++)

`tools/` holds two C++ programs that compare against real DirectXTex:

- `bench`: DirectXTex BC7 (default and quick modes) vs Intel ISPC profiles on BeamNG terrain
  source textures, single- and multi-threaded, with PSNR.
- `selftest`: loads the hook library and runs its fast path (`bng_tune_bc7_selftest`) against
  DirectXTex's `Compress` on full mip chains, with the game's flags and formats. Checks image
  count, sizes, pitches and quality, and that a linear-to-sRGB request is refused.

They need DirectXTex, DirectXMath and DirectX-Headers installed in `CMAKE_PREFIX_PATH` (build
DirectXTex with `-DBC_USE_OPENMP=OFF -DBUILD_TOOLS=OFF -DBUILD_SAMPLE=OFF -DBUILD_DX11=OFF -DBUILD_DX12=OFF`),
`sal.h` from dotnet/runtime (`src/coreclr/pal/inc/rt/sal.h`) on the include path, and the
[ISPC](https://github.com/ispc/ispc) compiler for `bench`.

```
cmake -S tools -B tools/build -G Ninja -DCMAKE_PREFIX_PATH=<prefix> -DCMAKE_CXX_FLAGS=-I<prefix>/include -DCMAKE_ISPC_COMPILER=<ispc>
cmake --build tools/build
./tools/build/selftest target/release/libbng_tune.so tools/bench/samples/t_dirt_grass_b.png
./tools/build/bench tools/bench/samples t_dirt_grass t_forest_ground_02
```

The samples are terrain PNGs from the game's `content/levels/hirochi_raceway.zip`
(`levels/hirochi_raceway/art/terrains/`); they are not included.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT)
at your option.

Third-party code: the release library includes Rust crates and Intel's ISPC Texture Compressor
kernels, all under permissive licenses; see `THIRD-PARTY-LICENSES.md` in the release archive
(generated by `scripts/third-party-licenses.py`). `tools/third_party` holds Intel's ISPC Texture
Compressor (MIT), `bcdec.h` and `stb_image.h` (MIT or public domain).

BeamNG.drive is developed by BeamNG GmbH. This project is not affiliated with or endorsed by
BeamNG GmbH.
