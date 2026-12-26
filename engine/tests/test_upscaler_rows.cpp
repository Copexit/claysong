#include "../gpu/vk/upscaler_rows.h"

#include <cmath>
#include <cstdio>
#include <cstring>
#include <initializer_list>

#define CHECK(name, condition) do { if (!(condition)) { std::fprintf(stderr, "FAIL %s at line %d\n", name, __LINE__); return 1; } } while (0)

int main() {
    namespace ur = mkwvk::upscaler_rows;
    using ur::DLAA;
    using ur::DLSS;
    using ur::GAME;
    CHECK("NR engines", ur::supports_nr(ur::DLSS) && ur::supports_nr(ur::DLAA) && ur::supports_nr(ur::FSR3) &&
                        ur::supports_nr(ur::FSR4) && ur::supports_nr(ur::FSR4_AA));
    CHECK("unvalidated NR routes excluded", !ur::supports_nr(ur::GAME) && !ur::supports_nr(ur::OFF) &&
                        !ur::supports_nr(ur::XESS) && !ur::supports_nr(ur::XESS_AA));
    // (the values saved before keep their shares; the new ones are DLSS's ratios, each a twelfth of the output)
    CHECK("saved values keep their shares", ur::percent(0) == 0 && ur::percent(1) == 100 && ur::percent(2) == 75 &&
                                                ur::percent(3) == 67 && ur::percent(4) == 50);
    CHECK("Balanced and Ultra Performance", ur::percent(5) == 58 && ur::percent(6) == 33);
    CHECK("a value past the row is Auto", ur::percent(10) == 0 && ur::percent(-1) == 0);   // (7 to 9: the slider)
    for (int v = 1; v < ur::kValues; v++) {
        const int k = (int)(ur::percent(v) * 12 / 100.0 + 0.5);
        CHECK("each share is a twelfth", k * 100 / 12 == ur::percent(v) || (k * 100 + 11) / 12 == ur::percent(v));
    }
    CHECK("DLSS's mode names", !std::strcmp(ur::dlss_mode_name(3), "Quality") && !std::strcmp(ur::dlss_mode_name(5), "Balanced") &&
                                   !std::strcmp(ur::dlss_mode_name(4), "Performance") &&
                                   !std::strcmp(ur::dlss_mode_name(6), "Ultra Performance"));
    CHECK("no mode name for Auto, 100% or 75%", !ur::dlss_mode_name(0) && !ur::dlss_mode_name(1) && !ur::dlss_mode_name(2));

    // the game's own: Auto, 100, 75, 67, 50, as before
    CHECK("game: Right", ur::step(GAME, 0, 1) == 1 && ur::step(GAME, 1, 1) == 2 && ur::step(GAME, 3, 1) == 4 && ur::step(GAME, 4, 1) == 0);
    CHECK("game: Left", ur::step(GAME, 0, -1) == 4 && ur::step(GAME, 1, -1) == 0 && ur::step(GAME, 4, -1) == 3);
    // DLSS: Auto, Quality 67, Balanced 58, Performance 50, Ultra Performance 33
    CHECK("dlss: Right", ur::step(DLSS, 0, 1) == 3 && ur::step(DLSS, 3, 1) == 5 && ur::step(DLSS, 5, 1) == 4 &&
                             ur::step(DLSS, 4, 1) == 6 && ur::step(DLSS, 6, 1) == 0);
    CHECK("dlss: Left", ur::step(DLSS, 0, -1) == 6 && ur::step(DLSS, 3, -1) == 0 && ur::step(DLSS, 6, -1) == 4);
    // a value that is not a step (saved with the other upscaler): its neighbours by size
    CHECK("dlss from 75%", ur::step(DLSS, 2, 1) == 3 && ur::step(DLSS, 2, -1) == 0);
    CHECK("dlss from 100%", ur::step(DLSS, 1, 1) == 3 && ur::step(DLSS, 1, -1) == 0);
    CHECK("game from 58%", ur::step(GAME, 5, 1) == 4 && ur::step(GAME, 5, -1) == 3);
    CHECK("game from 33%", ur::step(GAME, 6, 1) == 0 && ur::step(GAME, 6, -1) == 4);
    CHECK("DLAA does not step", ur::step(DLAA, 3, 1) == 3 && ur::step(DLAA, 0, -1) == 0);

    // another upscaler: the nearest step (the larger on a tie), Auto stays Auto
    CHECK("snap to DLSS", ur::snap(DLSS, 0) == 0 && ur::snap(DLSS, 1) == 3 && ur::snap(DLSS, 2) == 3 && ur::snap(DLSS, 3) == 3 &&
                              ur::snap(DLSS, 4) == 4);
    CHECK("snap to the game's", ur::snap(GAME, 5) == 4 && ur::snap(GAME, 6) == 4 && ur::snap(GAME, 3) == 3 && ur::snap(GAME, 1) == 1);
    CHECK("DLAA keeps the value", ur::snap(DLAA, 5) == 5 && ur::snap(DLAA, 1) == 1);
    CHECK("a value past the row snaps to Auto", ur::snap(GAME, 10) == 0 && ur::snap(DLSS, -3) == 0);

    // AMD FSR 3.1 on the same row, after DLAA; the row fixed only with nothing but the game's own to choose
    {
        const unsigned all = ur::bit(GAME) | ur::dlss_bits(true) | ur::bit(ur::FSR3);
        const unsigned fsr3 = ur::bit(GAME) | ur::bit(ur::FSR3);
        CHECK("FSR 3.1 after DLAA", ur::FSR3 == 3);
        CHECK("upscaler fixed only with nothing but the game's own",
              ur::upscaler_fixed(ur::bit(GAME)) && !ur::upscaler_fixed(fsr3) && !ur::upscaler_fixed(all));
        CHECK("FSR 3.1's modes are DLSS's shares", ur::scales_by_mode(ur::FSR3) && ur::scales_by_mode(DLSS) &&
                                                     !ur::scales_by_mode(DLAA) && !ur::scales_by_mode(GAME));
        // (FSR 3.1: Auto, 100 % (its native AA), 92 % to 75 %, then AMD's modes)
        CHECK("FSR 3.1 steps: above Quality too", ur::step(ur::FSR3, 0, 1) == 1 && ur::step(ur::FSR3, 1, 1) == 9 &&
                                                    ur::step(ur::FSR3, 9, 1) == 8 && ur::step(ur::FSR3, 8, 1) == 2 &&
                                                    ur::step(ur::FSR3, 2, 1) == 3 && ur::step(ur::FSR3, 3, 1) == 5 &&
                                                    ur::step(ur::FSR3, 6, 1) == 0 && ur::step(ur::FSR3, 0, -1) == 6 &&
                                                    ur::snap(ur::FSR3, 2) == 2 && ur::snap(ur::FSR3, 7) == 4);
        CHECK("the model row waits with FSR 3.1", ur::model_fixed(ur::FSR3, false) && !ur::model_fixed(DLSS, false) &&
                                                    !ur::model_fixed(DLAA, false));
    }
    // AMD FSR 4 and its native AA after FSR 3.1 (saved values keep their meaning), on the same row and mask
    {
        using ur::FSR3;
        using ur::FSR4;
        using ur::FSR4_AA;
        const unsigned fsr4 = ur::bit(GAME) | ur::fsr4_bits(true);
        CHECK("FSR 4 after FSR 3.1", FSR4 == 4 && FSR4_AA == 5);
        CHECK("upscaler not fixed with FSR 4 alone", !ur::upscaler_fixed(fsr4));
        CHECK("engines", ur::is_dlss(DLSS) && ur::is_dlss(DLAA) && !ur::is_dlss(FSR3) && !ur::is_dlss(FSR4) &&
                             ur::is_fsr4(FSR4) && ur::is_fsr4(FSR4_AA) && !ur::is_fsr4(FSR3) && !ur::is_fsr4(DLAA) &&
                             !ur::is_fsr4(GAME));
        CHECK("full scale", ur::full_scale(DLAA) && ur::full_scale(FSR4_AA) && !ur::full_scale(FSR3) && !ur::full_scale(FSR4) &&
                                !ur::full_scale(DLSS) && !ur::full_scale(GAME));
        CHECK("FSR 4's modes are DLSS's shares", ur::scales_by_mode(FSR4) && !ur::scales_by_mode(FSR4_AA));
        for (int v = 0; v < ur::kValues; v++)
            for (int dir : {1, -1})
                CHECK("FSR 4 steps as DLSS", ur::step(FSR4, v, dir) == ur::step(DLSS, v, dir) && ur::snap(FSR4, v) == ur::snap(DLSS, v));
        CHECK("FSR 4's native AA does not step", ur::step(FSR4_AA, 3, 1) == 3 && ur::snap(FSR4_AA, 5) == 5);
        CHECK("the model row waits with FSR 4", ur::model_fixed(FSR4, false) && ur::model_fixed(FSR4_AA, false));
    }
    // Off (no upscaler, the game's network left out too): after FSR 4's native AA (saved values keep their meaning), on every
    // PC (the menu's mask always has it), with its own Render resolution steps
    {
        using ur::OFF;
        const unsigned menu_min = ur::bit(GAME) | ur::bit(OFF);   // (the menu's mask on a PC with nothing else)
        CHECK("Off keeps its saved value, Intel XeSS after it", OFF == 6 && ur::XESS == 7 && ur::XESS_AA == 8 &&
                                                                   ur::kUpscalers == 9);
        CHECK("the row is not fixed where Off is", !ur::upscaler_fixed(menu_min));
        CHECK("Off is not an engine", !ur::is_dlss(OFF) && !ur::is_fsr4(OFF) && !ur::full_scale(OFF) && !ur::scales_by_mode(OFF));
        CHECK("the model row waits with Off", ur::model_fixed(OFF, false));
        // its steps: Auto, 100, 75, 67, 50, 33
        CHECK("off: Right", ur::step(OFF, 0, 1) == 1 && ur::step(OFF, 1, 1) == 2 && ur::step(OFF, 2, 1) == 3 &&
                                ur::step(OFF, 3, 1) == 4 && ur::step(OFF, 4, 1) == 6 && ur::step(OFF, 6, 1) == 0);
        CHECK("off: Left", ur::step(OFF, 0, -1) == 6 && ur::step(OFF, 6, -1) == 4 && ur::step(OFF, 1, -1) == 0);
        CHECK("off from 58%", ur::step(OFF, 5, 1) == 4 && ur::step(OFF, 5, -1) == 3);
        CHECK("snap to Off", ur::snap(OFF, 0) == 0 && ur::snap(OFF, 1) == 1 && ur::snap(OFF, 2) == 2 && ur::snap(OFF, 6) == 6 &&
                                 ur::snap(OFF, 5) == 4 && ur::snap(OFF, 9) == 1 && ur::snap(OFF, 12) == 0);
        CHECK("DLSS's Ultra Performance kept by Off, the game's own takes 50%", ur::snap(OFF, 6) == 6 && ur::snap(GAME, 6) == 4);
        CHECK("Off's 33% to DLSS stays Ultra Performance", ur::snap(DLSS, ur::step(OFF, 4, 1)) == 6);
        CHECK("Off is its own engine, without a Native", ur::engine(OFF) == OFF && ur::native_of(OFF) < 0 && !ur::render_fixed(OFF));
        CHECK("Off's Render resolution snaps its own way", ur::snap_render(OFF, 6) == 6 && ur::snap_render(OFF, 8) == 2);
    }
    // Intel XeSS and its Native AA (7, 8: after Off, so saved values keep their meaning), where Intel's library loaded
    {
        using ur::OFF;
        using ur::XESS;
        using ur::XESS_AA;
        CHECK("xess bits", ur::xess_bits(true) == (ur::bit(XESS) | ur::bit(XESS_AA)) && ur::xess_bits(false) == 0);
        CHECK("is_xess", ur::is_xess(XESS) && ur::is_xess(XESS_AA) && !ur::is_xess(OFF) && !ur::is_xess(ur::FSR4) &&
                             !ur::is_fsr4(XESS) && !ur::is_dlss(XESS_AA));
        CHECK("xess scales", ur::full_scale(XESS_AA) && !ur::full_scale(XESS) && ur::scales_by_mode(XESS) &&
                                 !ur::scales_by_mode(XESS_AA) && ur::takes_rgba16f_scene(XESS) && ur::takes_rgba16f_scene(XESS_AA));
        CHECK("xess engine", ur::engine(XESS_AA) == XESS && ur::engine(XESS) == XESS && ur::native_of(XESS) == XESS_AA &&
                                 !ur::render_fixed(XESS_AA));
        for (int v = 0; v < 10; v++)
            CHECK("xess steps as FSR 4", ur::step(XESS, v, 1) == ur::step(ur::FSR4, v, 1) &&
                                             ur::step(XESS, v, -1) == ur::step(ur::FSR4, v, -1) &&
                                             ur::snap_render(XESS, v) == ur::snap_render(ur::FSR4, v));
        CHECK("xess mode names", !ur::xess_mode_name(0) && !ur::xess_mode_name(1) &&
                                     !std::strcmp(ur::xess_mode_name(9), "Ultra Quality Plus") &&
                                     !std::strcmp(ur::xess_mode_name(3), "Ultra Quality") &&
                                     !std::strcmp(ur::xess_mode_name(5), "Balanced") &&
                                     !std::strcmp(ur::xess_mode_name(4), "Balanced") &&
                                     !std::strcmp(ur::xess_mode_name(6), "Ultra Performance"));
    }
    // the Window scaling filter: needed only when the window is not the picture's size (unknown: needed)
    CHECK("filter not needed at the output's size", !ur::filter_needed(2560, 1440, 2560, 1440));
    CHECK("filter needed otherwise", ur::filter_needed(2048, 1152, 2560, 1440) && ur::filter_needed(2560, 1440, 2560, 1080) &&
                                         ur::filter_needed(0, 0, 0, 0) && ur::filter_needed(2560, 1440, 0, 0));
    // the DLSS model row: its presets (NVIDIA's numbers, K = 11), RX_VK_DLSS_PRESET over it, and when it applies
    CHECK("model presets", ur::model_preset(ur::MODEL_K) == 11 && ur::model_preset(ur::MODEL_M) == 13 &&
                               ur::model_preset(ur::MODEL_L) == 12 && ur::model_preset(ur::MODEL_DEFAULT) == 0);
    CHECK("model: a value past the row is K", ur::model_preset(-1) == 11 && ur::model_preset(ur::kModels) == 11);
    CHECK("model without the switch", ur::dlss_preset(ur::MODEL_M, nullptr) == 13 && ur::dlss_preset(ur::MODEL_DEFAULT, nullptr) == 0);
    CHECK("RX_VK_DLSS_PRESET wins", ur::dlss_preset(ur::MODEL_M, "K") == 11 && ur::dlss_preset(ur::MODEL_K, "m") == 13 &&
                                        ur::dlss_preset(ur::MODEL_K, "J") == 10 && ur::dlss_preset(ur::MODEL_M, "0") == 0);
    CHECK("RX_VK_DLSS_PRESET not a preset", !ur::preset_env(nullptr) && !ur::preset_env("") && !ur::preset_env("1") &&
                                                !ur::preset_env("05") && ur::dlss_preset(ur::MODEL_M, "7") == 13 &&
                                                ur::dlss_preset(ur::MODEL_L, "") == 12);
    CHECK("preset letters", ur::preset_letter(11) == 'K' && ur::preset_letter(13) == 'M' && ur::preset_letter(0) == '0');
    // (the K row on a card with less than 7 GB of video memory: NVIDIA's CNN, preset E; the row's text and DLSS both ask
    // cnn_for_vram. 0: the card's memory not known, K)
    {
        const uint64_t gb6 = 6ull << 30, gb7 = 7ull << 30, gb8 = 8ull << 30;
        CHECK("preset E is 5", ur::kPresetE == 5 && ur::preset_letter(ur::kPresetE) == 'E');
        CHECK("6 GB: the K row draws E", ur::dlss_preset(ur::MODEL_K, nullptr, gb6) == 5 && ur::model_preset(ur::MODEL_K, gb6) == 5 &&
                                             ur::cnn_for_vram(ur::MODEL_K, gb6) && ur::cnn_for_vram(ur::MODEL_K, gb7 - 1));
        CHECK("7 GB and more, or not known: K", ur::dlss_preset(ur::MODEL_K, nullptr, gb8) == 11 &&
                                                    ur::dlss_preset(ur::MODEL_K, nullptr, gb7) == 11 &&
                                                    ur::dlss_preset(ur::MODEL_K, nullptr, 0) == 11 && !ur::cnn_for_vram(ur::MODEL_K, 0));
        CHECK("6 GB: M, L and NVIDIA's default as chosen", ur::dlss_preset(ur::MODEL_M, nullptr, gb6) == 13 &&
                                                               ur::dlss_preset(ur::MODEL_L, nullptr, gb6) == 12 &&
                                                               ur::dlss_preset(ur::MODEL_DEFAULT, nullptr, gb6) == 0 &&
                                                               !ur::cnn_for_vram(ur::MODEL_M, gb6) && !ur::cnn_for_vram(ur::MODEL_DEFAULT, gb6));
        CHECK("6 GB: RX_VK_DLSS_PRESET wins", ur::dlss_preset(ur::MODEL_K, "K", gb6) == 11 && ur::dlss_preset(ur::MODEL_K, "m", gb6) == 13 &&
                                                  ur::dlss_preset(ur::MODEL_K, "0", gb6) == 0);
        CHECK("6 GB: a switch that is no preset leaves E", ur::dlss_preset(ur::MODEL_K, "1", gb6) == 5 &&
                                                               ur::dlss_preset(ur::MODEL_K, "", gb6) == 5 &&
                                                               ur::dlss_preset(ur::MODEL_K, "05", gb6) == 5);
    }
    CHECK("model row fixed with the game's own or the switch", ur::model_fixed(GAME, false) && !ur::model_fixed(DLSS, false) &&
                                                               !ur::model_fixed(DLAA, false) && ur::model_fixed(DLSS, true));
    // the FSR 4 model row: Auto or Lite, shown only where FSR 4 and its Lite provider run, fixed with another upscaler or
    // the switch
    CHECK("FSR 4 model values", ur::FSR4_MODEL_AUTO == 0 && ur::FSR4_MODEL_LITE == 1 && ur::kFsr4Models == 2);
    CHECK("FSR 4 model row fixed with another upscaler", !ur::fsr4_model_fixed(ur::FSR4) && !ur::fsr4_model_fixed(ur::FSR4_AA) &&
                                                             ur::fsr4_model_fixed(ur::DLSS));

    // Native under its engine: DLAA / FSR 4's native AA as the Render resolution row's Native
    {
        using ur::FSR3;
        using ur::FSR4;
        using ur::FSR4_AA;
        CHECK("engines", ur::engine(DLAA) == DLSS && ur::engine(FSR4_AA) == FSR4 && ur::engine(DLSS) == DLSS &&
                             ur::engine(FSR3) == FSR3 && ur::engine(GAME) == GAME);
        // (the vendor's upscaler, what the About page's trademark line goes by: LsRendererStatus.upscaler)
        CHECK("families", ur::family(DLSS) == ur::FAMILY_DLSS && ur::family(DLAA) == ur::FAMILY_DLSS &&
                              ur::family(FSR3) == ur::FAMILY_FSR && ur::family(FSR4) == ur::FAMILY_FSR &&
                              ur::family(FSR4_AA) == ur::FAMILY_FSR && ur::family(ur::XESS) == ur::FAMILY_XESS &&
                              ur::family(ur::XESS_AA) == ur::FAMILY_XESS && ur::family(GAME) == ur::FAMILY_NONE &&
                              ur::family(ur::OFF) == ur::FAMILY_NONE && ur::family(-1) == ur::FAMILY_NONE &&
                              ur::family(ur::kUpscalers) == ur::FAMILY_NONE);
        CHECK("natives", ur::native_of(DLSS) == DLAA && ur::native_of(FSR4) == FSR4_AA && ur::native_of(GAME) < 0 &&
                             ur::native_of(FSR3) < 0);
        // (the slider: Auto, Native, then the twelfths DLSS takes: 92 83 75 67 58 50 33 % (not 42: no DLSS mode takes it))
        CHECK("slider values", ur::percent(7) == 42 && ur::percent(8) == 83 && ur::percent(9) == 92);
        CHECK("snap_render keeps a stop", ur::snap_render(DLSS, 8) == 8 && ur::snap_render(DLAA, 5) == 5 &&
                                              ur::snap_render(FSR4, 2) == 2 && ur::snap_render(DLSS, 0) == 0);
        CHECK("snap_render: 100% to 92%, a saved 42% to 50%", ur::snap_render(DLSS, 1) == 9 && ur::snap_render(DLSS, 7) == 4);
        CHECK("snap_render: engines without a Native as snap", ur::snap_render(GAME, 5) == ur::snap(GAME, 5) &&
                                                                   ur::snap_render(ur::FSR3, 2) == ur::snap(ur::FSR3, 2));
        CHECK("render row never fixed", !ur::render_fixed(DLAA) && !ur::render_fixed(FSR4_AA) && !ur::render_fixed(DLSS) &&
                                            !ur::render_fixed(GAME) && !ur::render_fixed(FSR3));
    }
    {   // the texture LOD bias added to the game's -0.5 (its materials' bias for its own 3/4): NVIDIA's guide for DLSS
        // (native bias + log2(render / output) - 1), the output's mips for FSR, nothing for the rest
        const auto near = [](float a, float b) { return std::fabs(a - b) < 1e-3f; };
        const auto total = [&](int up, int share) { return -0.5f + ur::upscale_lod_bias_for(up, share, -1.0f); };
        const auto nvidia = [](float r) { return -0.5f - std::log2(0.75f) + std::log2(r) - 1.0f; };   // (native bias ~ -0.085)
        for (int share : {3333, 5000, 5833, 6667, 7500, 9167})
            CHECK("DLSS: NVIDIA's mip bias at each fixed share", near(total(DLSS, share), nvidia(share / 10000.0f)));
        CHECK("DLSS Quality: 1.17 more", near(ur::upscale_lod_bias_for(DLSS, 6667, -1.0f), -1.1699f));
        CHECK("DLSS Performance: 1.58 more", near(ur::upscale_lod_bias_for(DLSS, 5000, -1.0f), -1.585f));
        CHECK("DLAA: the output's own size, -1 in all", near(total(DLAA, 0), nvidia(1.0f)) && near(total(DLAA, 6667), nvidia(1.0f)));
        CHECK("DLSS at Auto: the game's 3/4", near(total(DLSS, 0), nvidia(0.75f)));
        CHECK("every DLSS bias is negative and lower at smaller shares",
              ur::upscale_lod_bias_for(DLSS, 3333, -1.0f) < ur::upscale_lod_bias_for(DLSS, 5000, -1.0f) &&
                  ur::upscale_lod_bias_for(DLSS, 5000, -1.0f) < ur::upscale_lod_bias_for(DLSS, 6667, -1.0f) &&
                  ur::upscale_lod_bias_for(DLAA, 0, -1.0f) < 0.0f);
        CHECK("offset 0: the render size's own detail (as before)", near(ur::upscale_lod_bias_for(DLSS, 6667, 0.0f), std::log2(6667 / 7500.0f)) &&
                                                                      ur::upscale_lod_bias_for(DLSS, 0, 0.0f) == 0.0f &&
                                                                      ur::upscale_lod_bias_for(DLAA, 0, 0.0f) == 0.0f);
        CHECK("FSR 3.1 / FSR 4: same -1.0 offset as DLSS",
              near(ur::upscale_lod_bias_for(ur::FSR3, 5000, -1.0f), -1.585f) &&
                  near(ur::upscale_lod_bias_for(ur::FSR4, 0, -1.0f), -1.0f) &&
                  near(ur::upscale_lod_bias_for(ur::FSR3, 10000, -1.0f), -0.585f) &&
                  near(ur::upscale_lod_bias_for(ur::FSR4_AA, 0, -1.0f), -0.585f));
        CHECK("XeSS: the output's mips below 3/4 only",
              near(ur::upscale_lod_bias_for(ur::XESS, 5000, -1.0f), std::log2(5000 / 7500.0f)) &&
                  ur::upscale_lod_bias_for(ur::XESS, 0, -1.0f) == 0.0f &&
                  ur::upscale_lod_bias_for(ur::XESS_AA, 0, -1.0f) == 0.0f);
        CHECK("no bias for the game's own and Off",
              ur::upscale_lod_bias_for(GAME, 6667, -1.0f) == 0.0f && ur::upscale_lod_bias_for(ur::OFF, 5000, -1.0f) == 0.0f);
    }
    {   // the 3D's size the Render resolution row shows beside each share (render_size: the renderer's own rounding)
        uint32_t w = 0, h = 0;
        CHECK("4K 16:9 at 50% is 1920x1080", ur::render_size(ur::OFF, 4, 3840, 2160, w, h) && w == 1920 && h == 1080);
        CHECK("4K at 67% is 8/12, 2560x1440", ur::render_size(GAME, 3, 3840, 2160, w, h) && w == 2560 && h == 1440);
        CHECK("2048x1152 at 58% is 1195x672", ur::render_size(DLSS, 5, 2048, 1152, w, h) && w == 1195 && h == 672);
        CHECK("21:9 at 50%", ur::render_size(GAME, 4, 5120, 2160, w, h) && w == 2560 && h == 1080);
        CHECK("Auto has no size", !ur::render_size(GAME, 0, 3840, 2160, w, h) && w == 0 && h == 0);
        CHECK("DLAA draws full size", ur::render_size(DLAA, 4, 3840, 2160, w, h) && w == 3840 && h == 2160);
    }
    std::puts("upscaler rows: all checks passed");
}
