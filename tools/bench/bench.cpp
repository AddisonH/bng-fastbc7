// Compares DirectXTex's CPU BC7 encoder (as BeamNG uses it: single-threaded) with
// Intel's ISPC texture compressor on real BeamNG terrain source textures.
#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <functional>
#include <string>
#include <thread>
#include <vector>

// After the standard headers: the SAL stubs DirectXMath needs on Linux define macros that clash
// with libstdc++ internals.
#include <DirectXTex.h>

#define STB_IMAGE_IMPLEMENTATION
#include "stb_image.h"
#define BCDEC_IMPLEMENTATION
#include "bcdec.h"
#include "ispc_texcomp.h"

using Clock = std::chrono::steady_clock;

struct Rgba {
    int w = 0, h = 0;
    std::vector<uint8_t> px; // RGBA8, tightly packed
};

static Rgba loadPng(const std::string& path)
{
    Rgba img;
    int n = 0;
    uint8_t* d = stbi_load(path.c_str(), &img.w, &img.h, &n, 4);
    if (!d) { fprintf(stderr, "failed to load %s\n", path.c_str()); exit(1); }
    img.px.assign(d, d + size_t(img.w) * img.h * 4);
    stbi_image_free(d);
    return img;
}

static bool opaque(const Rgba& img)
{
    for (size_t i = 3; i < img.px.size(); i += 4)
        if (img.px[i] != 255) return false;
    return true;
}

static Rgba decodeBC7(const std::vector<uint8_t>& blocks, int w, int h)
{
    Rgba out{w, h, std::vector<uint8_t>(size_t(w) * h * 4)};
    const uint8_t* b = blocks.data();
    for (int y = 0; y < h; y += 4)
        for (int x = 0; x < w; x += 4, b += 16)
            bcdec_bc7(b, &out.px[(size_t(y) * w + x) * 4], w * 4);
    return out;
}

struct Psnr { double rgb, a; };

static Psnr psnr(const Rgba& ref, const Rgba& test)
{
    double se[4] = {};
    for (size_t i = 0; i < ref.px.size(); ++i) {
        double d = double(ref.px[i]) - test.px[i];
        se[i & 3] += d * d;
    }
    double n = double(ref.w) * ref.h;
    auto toDb = [](double mse) { return mse <= 0 ? 99.0 : 10.0 * std::log10(255.0 * 255.0 / mse); };
    return {toDb((se[0] + se[1] + se[2]) / (3 * n)), toDb(se[3] / n)};
}

static std::vector<uint8_t> encodeDirectXTex(const Rgba& img, DirectX::TEX_COMPRESS_FLAGS flags)
{
    DirectX::Image src{};
    src.width = img.w;
    src.height = img.h;
    src.format = DXGI_FORMAT_R8G8B8A8_UNORM;
    src.rowPitch = size_t(img.w) * 4;
    src.slicePitch = src.rowPitch * img.h;
    src.pixels = const_cast<uint8_t*>(img.px.data());
    DirectX::ScratchImage out;
    HRESULT hr = DirectX::Compress(src, DXGI_FORMAT_BC7_UNORM, flags, 0.5f, out);
    if (FAILED(hr)) { fprintf(stderr, "DirectXTex Compress failed 0x%x\n", unsigned(hr)); exit(1); }
    const DirectX::Image* r = out.GetImage(0, 0, 0);
    return std::vector<uint8_t>(r->pixels, r->pixels + r->slicePitch);
}

// Splits the image into bands of block rows and encodes them on `threads` threads.
static std::vector<uint8_t> encodeIspc(const Rgba& img, void (*profile)(bc7_enc_settings*), int threads)
{
    bc7_enc_settings settings;
    profile(&settings);
    const int bw = img.w / 4, bh = img.h / 4;
    std::vector<uint8_t> out(size_t(bw) * bh * 16);
    std::atomic<int> next{0};
    auto work = [&] {
        for (int row; (row = next.fetch_add(1)) < bh;) {
            rgba_surface s{const_cast<uint8_t*>(&img.px[size_t(row) * 4 * img.w * 4]), img.w, 4, img.w * 4};
            CompressBlocksBC7(&s, &out[size_t(row) * bw * 16], &settings);
        }
    };
    std::vector<std::thread> pool;
    for (int i = 1; i < threads; ++i) pool.emplace_back(work);
    work();
    for (auto& t : pool) t.join();
    return out;
}

static double timeIt(const std::function<void()>& f)
{
    auto t0 = Clock::now();
    f();
    return std::chrono::duration<double, std::milli>(Clock::now() - t0).count();
}

int main(int argc, char** argv)
{
    if (argc < 3) {
        fprintf(stderr, "usage: bench <samples dir> <material>...  (e.g. t_dirt_grass)\n");
        return 2;
    }
    const std::string dir = argv[1];
    const int hw = int(std::thread::hardware_concurrency());
    const bool skipSlowRef = getenv("BENCH_SKIP_DXTEX") != nullptr;

    struct Case { std::string name; Rgba img; };
    std::vector<Case> cases;
    for (int i = 2; i < argc; ++i) {
        const std::string m = dir + "/" + argv[i];
        Rgba b = loadPng(m + "_b.png"), nm = loadPng(m + "_nm.png");
        Rgba r = loadPng(m + "_r.png"), ao = loadPng(m + "_ao.png"), h = loadPng(m + "_h.png");
        // A packed data texture (roughness, AO, height) and a color+height-in-alpha texture,
        // standing in for the cooker's packed layouts.
        Rgba data = b, colorH = b;
        for (size_t p = 0; p < b.px.size(); p += 4) {
            data.px[p] = r.px[p]; data.px[p + 1] = ao.px[p]; data.px[p + 2] = h.px[p]; data.px[p + 3] = 255;
            colorH.px[p + 3] = h.px[p];
        }
        cases.push_back({std::string(argv[i]) + " color", b});
        cases.push_back({std::string(argv[i]) + " normal", nm});
        cases.push_back({std::string(argv[i]) + " data(r,ao,h)", data});
        cases.push_back({std::string(argv[i]) + " color+alpha", colorH});
    }

    struct Prof { const char* name; void (*opaque)(bc7_enc_settings*); void (*alpha)(bc7_enc_settings*); };
    const Prof profs[] = {
        {"ispc ultrafast", GetProfile_ultrafast, GetProfile_alpha_ultrafast},
        {"ispc veryfast", GetProfile_veryfast, GetProfile_alpha_veryfast},
        {"ispc fast", GetProfile_fast, GetProfile_alpha_fast},
        {"ispc basic", GetProfile_basic, GetProfile_alpha_basic},
        {"ispc slow", GetProfile_slow, GetProfile_alpha_slow},
    };

    printf("threads for MT runs: %d\n", hw);
    printf("%-34s %-18s %10s %10s %8s %8s\n", "texture", "encoder", "1T ms", "MT ms", "PSNR rgb", "PSNR a");
    for (auto& c : cases) {
        const bool op = opaque(c.img);
        std::vector<uint8_t> enc;
        if (!skipSlowRef) {
            double ms = timeIt([&] { enc = encodeDirectXTex(c.img, DirectX::TEX_COMPRESS_DEFAULT); });
            Psnr p = psnr(c.img, decodeBC7(enc, c.img.w, c.img.h));
            printf("%-34s %-18s %10.0f %10s %8.2f %8.2f\n", c.name.c_str(), "DirectXTex", ms, "-", p.rgb, p.a);
        }
        double msq = timeIt([&] { enc = encodeDirectXTex(c.img, DirectX::TEX_COMPRESS_BC7_QUICK); });
        Psnr pq = psnr(c.img, decodeBC7(enc, c.img.w, c.img.h));
        printf("%-34s %-18s %10.0f %10s %8.2f %8.2f\n", c.name.c_str(), "DirectXTex quick", msq, "-", pq.rgb, pq.a);
        for (auto& pr : profs) {
            auto fn = op ? pr.opaque : pr.alpha;
            double ms1 = timeIt([&] { enc = encodeIspc(c.img, fn, 1); });
            double msN = timeIt([&] { enc = encodeIspc(c.img, fn, hw); });
            Psnr p = psnr(c.img, decodeBC7(enc, c.img.w, c.img.h));
            printf("%-34s %-18s %10.1f %10.1f %8.2f %8.2f\n", c.name.c_str(), pr.name, ms1, msN, p.rgb, p.a);
        }
    }
}
