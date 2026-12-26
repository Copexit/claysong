// auto_settings (gpu/vk/auto_settings.h): the Quality preset "Auto (this PC)"'s rules. tests/test_auto_settings.py
#include "../gpu/vk/auto_settings.h"
#include "../gpu/vk/upscaler_rows.h"
namespace ur = mkwvk::upscaler_rows;

#include <cstdio>
#include <cstdlib>
#include <cstring>

static int failures = 0;
static void expect(bool ok, const char* what) {
    if (!ok) {
        std::printf("FAIL: %s\n", what);
        failures++;
    }
}

int main() {
    using namespace auto_settings;
    // (the copies of the menu's indices agree with upscaler_rows.h)
    expect((int)GAME == (int)ur::GAME && (int)DLSS == (int)ur::DLSS && (int)FSR4 == (int)ur::FSR4, "upscaler indices as upscaler_rows.h's");
    expect(ur::percent(RES_QUALITY) == 67 && ur::percent(RES_BALANCED) == 58 && ur::percent(RES_PERFORMANCE) == 50 &&
               ur::percent(RES_ULTRA_PERFORMANCE) == 33,
           "render resolution indices: Quality 67, Balanced 58, Performance 50, Ultra Performance 33");

    Hardware h;
    h.vendor = NVIDIA, h.rtx = true, h.dlss_built = true, h.vram_mb = 12282, h.ram_mb = 32000, h.screen_w = 2560, h.screen_h = 1440;
    Choice c = choose(h);
    expect(c.tier == 4 && c.upscaler == DLSS && c.resolution == RES_QUALITY,
           "RTX, 12 GB, 1440p: High, DLSS Quality");
    // (the Output resolution is not Auto's: the game's own or the player's, read at boot before the card is known)
    expect(std::strstr(c.why, "DLSS Quality") && !std::strstr(c.why, "output"), c.why);

    h.dlss_built = false;
    c = choose(h);
    expect(c.upscaler == GAME && c.resolution == 0 && std::strstr(c.why, "no DLSS"), "a build without DLSS: the game's own");

    Hardware amd;
    amd.vendor = AMD, amd.rdna4 = true, amd.fsr4_built = true, amd.vram_mb = 16368, amd.screen_w = 3840, amd.screen_h = 2160;
    c = choose(amd);
    expect(c.tier == 5 && c.upscaler == FSR4 && c.resolution == RES_QUALITY, "RX 9070 XT, 4K: Ultra, FSR 4");

    Hardware r6600;
    r6600.vendor = AMD, r6600.vram_mb = 8176, r6600.screen_w = 3840, r6600.screen_h = 2160;
    c = choose(r6600);
    expect(c.tier == 3 && c.upscaler == GAME, "8 GB on a 4K screen: Balanced, the game's upscaler");

    Hardware six;
    six.vendor = NVIDIA, six.rtx = true, six.dlss_built = true, six.vram_mb = 6144, six.screen_w = 1920, six.screen_h = 1080;
    c = choose(six);
    expect(c.tier == 2 && c.upscaler == DLSS && c.resolution == RES_PERFORMANCE,
           "RTX 6 GB, 1080p: Low, DLSS Performance");

    Hardware igpu;
    igpu.vendor = INTEL, igpu.integrated = true, igpu.vram_mb = 16000;
    c = choose(igpu);
    expect(c.tier == 1 && c.upscaler == GAME, "an integrated GPU: Minimum whatever memory it reports");
    expect(c.resolution == 0, "an integrated GPU, threads not known: Minimum's own Render resolution");
    igpu.threads = 8;
    c = choose(igpu);
    expect(c.resolution == 0, "an integrated GPU beside 8 threads: Minimum's own Render resolution");
    igpu.threads = 4, igpu.ram_mb = 16122;
    c = choose(igpu);
    expect(c.tier == 1 && c.upscaler == GAME && c.resolution == RES_ULTRA_PERFORMANCE && std::strstr(c.why, "33%"),
           "an integrated GPU beside 4 threads (i3-1115G4's UHD Graphics): the game's own at 33%");

    Hardware deck;
    deck.vendor = AMD, deck.handheld = true, deck.vram_mb = 1024, deck.screen_w = 1280, deck.screen_h = 800;
    c = choose(deck);
    expect(c.tier == 1 && std::strstr(c.why, "handheld"), "a Steam Deck: Minimum");

    Hardware gtx;
    gtx.vendor = NVIDIA, gtx.mesh_native = false, gtx.vram_mb = 8192;
    c = choose(gtx);
    expect(c.tier == 1 && std::strstr(c.why, "fallback"), "no mesh shaders: Minimum");

    // (a card that has mesh shaders, run as compute: Linux AMD's Automatic (#2245) or the Mesh shaders row's Compute. Its
    // tier is its memory's, and the run's mode is not in the fingerprint: changing the row does not make Auto choose again)
    Hardware radv;
    radv.vendor = AMD, radv.vram_mb = 16368, radv.screen_w = 2560, radv.screen_h = 1440, radv.mesh_as_compute = true;
    c = choose(radv);
    expect(c.tier == 5, "RX 6800 on RADV, mesh shaders run as compute: Ultra, not Minimum");
    expect(std::strstr(c.why, "run as compute") && !std::strstr(c.why, "fallback"), c.why);
    Hardware radv_native = radv;
    radv_native.mesh_as_compute = false;
    expect(choose(radv_native).tier == c.tier, "the same card with mesh shaders native: the same tier");
    expect(fingerprint(radv, 0x1002, 0x73bf) == fingerprint(radv_native, 0x1002, 0x73bf),
           "the run's mesh mode: the same fingerprint");
    Hardware rx5700 = radv;
    rx5700.mesh_native = false, rx5700.mesh_as_compute = false;
    expect(choose(rx5700).tier == 1, "an RX 5700 (no mesh shaders, the same memory): Minimum");
    expect(fingerprint(rx5700, 0x1002, 0x73bf) != fingerprint(radv, 0x1002, 0x73bf), "mesh shaders or not: another fingerprint");

    // (High from 11.5 GB: 10 and 11 GB cards on Balanced, 12 GB cards (12,000-12,288 MB) on High)
    Hardware ten;
    ten.vendor = NVIDIA, ten.vram_mb = 10240;
    expect(choose(ten).tier == 3, "RTX 3080 10 GB: Balanced");
    ten.vram_mb = 11264;
    expect(choose(ten).tier == 3, "RTX 2080 Ti 11 GB: Balanced");
    ten.vram_mb = 11776;
    expect(choose(ten).tier == 3, "11.5 GB: Balanced");
    ten.vram_mb = 12000;
    expect(choose(ten).tier == 4, "a 12 GB card reporting 12,000 MB: High");
    ten.vram_mb = 9216;
    expect(choose(ten).tier == 3, "9 GB: Balanced");

    Hardware lowram;
    lowram.vendor = NVIDIA, lowram.vram_mb = 12282, lowram.ram_mb = 8192;
    c = choose(lowram);
    expect(c.tier == 2 && std::strstr(c.why, "12 GB of RAM"), "8 GB of RAM: held at Low");

    Hardware unknown;
    unknown.vram_mb = 24564;
    c = choose(unknown);
    expect(c.tier == 5, "no screen known: tier by memory");

    expect(fingerprint(h, 0x10de, 0x2782) != fingerprint(h, 0x10de, 0x2783), "another GPU: another fingerprint");
    Hardware moved = h;
    moved.screen_w = 3840, moved.screen_h = 2160;
    expect(fingerprint(h, 0x10de, 0x2782) != fingerprint(moved, 0x10de, 0x2782), "another screen: another fingerprint");
    moved = h;
    moved.vram_mb += 3;   // (the heap's size wobbles by a few MB between drivers)
    expect(fingerprint(h, 0x10de, 0x2782) == fingerprint(moved, 0x10de, 0x2782), "a few MB more memory: the same fingerprint");

    expect(kTierResolution[1] == 4 && kTierResolution[2] == 2 && kTierResolution[3] == 1 && ur::percent(kTierResolution[2]) == 75,
           "the tiers' own Render resolution: 50%, 75%, then 100%");

    // (measured in play: facts for the game's tuning, longshot-game engine_rules auto_tune, whose tests hold the steps, the
    // ceiling and the no-seesaw rule)
    const auto windows = [](Tuning& t, float gpu, float draws, float fps) {
        Load l = LOAD_NONE;
        for (int i = 0; i < kWindows; i++) l = measure(t, gpu, draws, fps, 60);
        return l;
    };
    {
        Tuning t;
        for (int i = 0; i < kWindows - 1; i++) expect(measure(t, 17.5f, 900, 52, 60) == LOAD_NONE, "gathering");
        expect(measure(t, 17.5f, 900, 52, 60) == LOAD_OVER, "frames missed, the GPU over 90% of 16.7 ms: over");
        expect(t.gpu_mid == 17.5f && t.fps_mid == 52 && t.n == 0, "the middle values said on, for the log; gathered again");
    }
    {
        Tuning t;
        expect(windows(t, 15.8f, 900, 60) == LOAD_HELD, "the cap held with the GPU at 95%: held (no step down without missed frames)");
        expect(windows(t, 5.0f, 900, 60) == LOAD_ROOM, "the cap held, the GPU at 30%: room");
        expect(windows(t, 7.0f, 900, 45) == LOAD_CPU, "45 fps with the GPU at 7 ms: the CPU holds it");
        expect(windows(t, 5.0f, 900, 50) == LOAD_CPU, "frames missed with the GPU idle: the CPU, never room");
        expect(windows(t, 17.0f, 900, 40) == LOAD_OVER,
               "40 fps, the GPU at 17 ms of 16.7: over, the GPU's limit though under 75% of the 25 ms frame shown");
        expect(windows(t, 14.0f, 900, 50) == LOAD_CPU, "50 fps, the GPU at 14 ms (under 0.9 of 16.7 and 0.75 of 20): the CPU");
    }
    {
        Tuning t;
        for (int i = 0; i < kWindows; i++) expect(measure(t, 20, 100, 30, 60) == LOAD_NONE, "a menu: under 150 draws");
        expect(t.n == 0, "menus and loading screens do not count");
    }

    if (failures) return EXIT_FAILURE;
    std::printf("auto settings: all checks passed\n");
    return EXIT_SUCCESS;
}
