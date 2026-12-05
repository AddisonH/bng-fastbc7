// Checks the hook's fast path against real DirectXTex: same ScratchImage layout, same image count,
// sizes and pitches for every mip level, and BC7 quality close to DirectXTex's on a real texture.
// usage: selftest <libbng_fastbc7.so> <rgba png>
#include <dlfcn.h>

#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <string>
#include <vector>

#include <DirectXTex.h>

#define STB_IMAGE_IMPLEMENTATION
#include "stb_image.h"
#define BCDEC_IMPLEMENTATION
#include "bcdec.h"

using SelftestFn = int32_t (*)(const void*, size_t, const void*, uint32_t, uint64_t, void*, void*, void*, void*,
                               const char*, int);

namespace DirectX::Internal {
// Exported by DirectXTex but not declared in its public header (BeamNG's older copy calls it
// DirectX::_LoadScanline).
bool LoadScanline(XMVECTOR* pDestination, size_t count, const void* pSource, size_t size, DXGI_FORMAT format) noexcept;
}

static int failures = 0;
#define CHECK(c, ...)                                   \
    do {                                                \
        if (!(c)) {                                     \
            ++failures;                                 \
            printf("FAIL %s:%d: ", __FILE__, __LINE__); \
            printf(__VA_ARGS__);                        \
            printf("\n");                               \
        }                                               \
    } while (0)

static double psnr(const DirectX::Image& ref, const DirectX::Image& bc7)
{
    // Decode BC7 and compare with the RGBA8 reference.
    const size_t w = ref.width, h = ref.height, bw = (w + 3) / 4, bh = (h + 3) / 4;
    std::vector<uint8_t> dec(bw * 4 * bh * 4 * 4);
    for (size_t by = 0; by < bh; ++by)
        for (size_t bx = 0; bx < bw; ++bx)
            bcdec_bc7(bc7.pixels + by * bc7.rowPitch + bx * 16, &dec[(by * 4 * bw * 4 + bx * 4) * 4], int(bw * 4 * 4));
    double se = 0;
    for (size_t y = 0; y < h; ++y)
        for (size_t x = 0; x < w; ++x)
            for (int c = 0; c < 4; ++c) {
                double d = double(ref.pixels[y * ref.rowPitch + x * 4 + c]) - dec[(y * bw * 4 + x) * 4 + c];
                se += d * d;
            }
    double mse = se / (double(w) * h * 4);
    return mse <= 0 ? 99.0 : 10.0 * std::log10(255.0 * 255.0 / mse);
}

// BeamNG's terrain cooker calls Compress with these flags (read from its call site):
// PARALLEL | SRGB_IN | SRGB_OUT | BC7_QUICK.
constexpr auto kGameFlags = static_cast<DirectX::TEX_COMPRESS_FLAGS>(0x13100000);

static void run(SelftestFn selftest, const DirectX::ScratchImage& mips, DXGI_FORMAT bc7, DirectX::TEX_COMPRESS_FLAGS flags,
                const char* label)
{
    const DirectX::TexMetadata& md = mips.GetMetadata();

    auto t0 = std::chrono::steady_clock::now();
    DirectX::ScratchImage ref;
    // Upstream DirectXTex rejects TEX_COMPRESS_PARALLEL without OpenMP; BeamNG's copy runs it on
    // std::threads. The result is the same either way, so drop the flag for the reference.
    const auto refFlags = static_cast<DirectX::TEX_COMPRESS_FLAGS>(flags & ~DirectX::TEX_COMPRESS_PARALLEL);
    HRESULT hr = DirectX::Compress(mips.GetImages(), mips.GetImageCount(), md, bc7, refFlags, 0.5f, ref);
    double refMs = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
    CHECK(SUCCEEDED(hr), "%s: DirectXTex Compress failed", label);

    DirectX::ScratchImage fast;
    t0 = std::chrono::steady_clock::now();
    int32_t fhr = selftest(mips.GetImages(), mips.GetImageCount(), &md, bc7, flags, &fast,
                           reinterpret_cast<void*>(+[](DirectX::ScratchImage* s, const DirectX::TexMetadata& m, DirectX::CP_FLAGS f) {
                               return s->Initialize(m, f);
                           }),
                           reinterpret_cast<void*>(+[](DirectX::ScratchImage* s) { s->Release(); }),
                           reinterpret_cast<void*>(&DirectX::Internal::LoadScanline), "basic", 0);
    double fastMs = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
    CHECK(fhr == 0, "%s: fast path returned 0x%x", label, unsigned(fhr));
    if (fhr != 0 || FAILED(hr)) return;

    CHECK(fast.GetImageCount() == ref.GetImageCount(), "%s: image count %zu vs %zu", label, fast.GetImageCount(), ref.GetImageCount());
    CHECK(fast.GetMetadata().format == bc7, "%s: wrong output format", label);
    CHECK(fast.GetMetadata().mipLevels == md.mipLevels, "%s: wrong mip count", label);
    printf("%s: DirectXTex %.0f ms, fast %.1f ms (%.0fx)\n", label, refMs, fastMs, refMs / fastMs);
    for (size_t i = 0; i < ref.GetImageCount(); ++i) {
        const DirectX::Image& a = ref.GetImages()[i];
        const DirectX::Image& b = fast.GetImages()[i];
        CHECK(a.width == b.width && a.height == b.height && a.rowPitch == b.rowPitch && a.slicePitch == b.slicePitch,
              "%s mip %zu: geometry differs", label, i);
        double pa = psnr(mips.GetImages()[i], a), pb = psnr(mips.GetImages()[i], b);
        printf("  mip %2zu %4zux%-4zu PSNR DirectXTex %6.2f  fast %6.2f\n", i, a.width, a.height, pa, pb);
        // Below one full block both encoders are near lossless and edge padding dominates.
        CHECK(pb > pa - 1.5 || pb > 50, "%s mip %zu: fast path quality %.2f dB well below DirectXTex %.2f dB", label, i, pb, pa);
    }
}

int main(int argc, char** argv)
{
    if (argc < 3) {
        fprintf(stderr, "usage: selftest <libbng_fastbc7.so> <png>\n");
        return 2;
    }
    void* lib = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!lib) { fprintf(stderr, "%s\n", dlerror()); return 2; }
    auto selftest = reinterpret_cast<SelftestFn>(dlsym(lib, "bng_fastbc7_selftest"));
    if (!selftest) { fprintf(stderr, "bng_fastbc7_selftest not exported\n"); return 2; }

    int w, h, n;
    uint8_t* px = stbi_load(argv[2], &w, &h, &n, 4);
    if (!px) { fprintf(stderr, "cannot load %s\n", argv[2]); return 2; }
    // Crop to 256x256 (keeps DirectXTex's reference run short) and add a varying alpha.
    const size_t cw = 256, ch = 256;
    std::vector<uint8_t> crop(cw * ch * 4);
    for (size_t y = 0; y < ch; ++y) memcpy(&crop[y * cw * 4], px + y * size_t(w) * 4, cw * 4);
    stbi_image_free(px);

    for (int pass = 0; pass < 2; ++pass) {
        const bool alpha = pass == 1;
        std::vector<uint8_t> img = crop;
        if (alpha)
            for (size_t i = 0; i < cw * ch; ++i) img[i * 4 + 3] = uint8_t((i % cw) ^ (i / cw));
        for (int srgb = 0; srgb < 2; ++srgb) {
            DirectX::Image base{cw, ch, srgb ? DXGI_FORMAT_R8G8B8A8_UNORM_SRGB : DXGI_FORMAT_R8G8B8A8_UNORM, cw * 4,
                                cw * ch * 4, img.data()};
            DirectX::ScratchImage mips;
            if (FAILED(DirectX::GenerateMipMaps(base, DirectX::TEX_FILTER_DEFAULT, 0, mips))) {
                fprintf(stderr, "GenerateMipMaps failed\n");
                return 2;
            }
            std::string label = std::string(alpha ? "rgba" : "rgb") + (srgb ? " srgb" : " unorm");
            run(selftest, mips, srgb ? DXGI_FORMAT_BC7_UNORM_SRGB : DXGI_FORMAT_BC7_UNORM, kGameFlags, (label + ", game flags").c_str());
            if (!srgb && !alpha) run(selftest, mips, DXGI_FORMAT_BC7_UNORM, DirectX::TEX_COMPRESS_DEFAULT, "rgb unorm, default flags");
        }
    }

    // A request the fast path must refuse: linear source into an sRGB target needs a conversion.
    {
        std::vector<uint8_t> img = crop;
        DirectX::Image base{cw, ch, DXGI_FORMAT_R8G8B8A8_UNORM, cw * 4, cw * ch * 4, img.data()};
        DirectX::TexMetadata md{cw, ch, 1, 1, 1, 0, 0, DXGI_FORMAT_R8G8B8A8_UNORM, DirectX::TEX_DIMENSION_TEXTURE2D};
        DirectX::ScratchImage out;
        int32_t r = selftest(&base, 1, &md, DXGI_FORMAT_BC7_UNORM_SRGB, 0, &out, nullptr, nullptr, nullptr, nullptr, 0);
        CHECK(r == 1, "linear -> sRGB BC7 should go to the original encoder (got 0x%x)", unsigned(r));
    }

    printf(failures ? "%d FAILURES\n" : "all checks passed\n", failures);
    return failures ? 1 : 0;
}
