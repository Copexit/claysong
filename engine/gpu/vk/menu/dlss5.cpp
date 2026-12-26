// DLSS 5: NVIDIA's neural rendering model over the upscaler's picture, before the HUD (vk_dlss.cpp dlss_nr_chain). Its
// settings are the graphics system mod's (game/mods/graphics/mod.toml, "dlss5" and "dlss5_*", on the Graphics tab under
// Sharpness, and the DLSS 5 settings page it opens: the menu mod's layout.ts), offered only where it can run (LS_CAP_DLSS5: NVIDIA's nvngx_dlssnr.dll found in one of the folders NGX
// searches, the game's ngx folder, LOCALAPPDATA's Claysong/ngx or RX_VK_DLSS_DIR; on Windows the community FP16
// conversion of that file counts too, in such a folder's fp16 folder, dlss_nr_model.h; an NVIDIA GPU and a build with
// DLSS). It runs behind a temporal Upscaler (DLSS, DLAA or FSR). On an RTX 50 with both files the DLSS 5 model setting
// chooses which one runs, after a restart (LS_CAP_DLSS5_MODEL). The defaults are the Default preset's (menu/dlss5.h);
// the preset row and the player's Custom set are the game's (game/crates/api/src/settings/dlss5.rs).
// The renderer hands the game's settings to vk_dlss.cpp here (dlss5_publish) at each snapshot (MENU_SETTINGS).
#include "menu_module.h"

#include "menu/dlss5.h"

#include "dlss_nr_settings.h"
#include "menu/settings_apply.h"
#include "vk_dlss.h"   // (dlss_nr_publish)

#include <algorithm>
#include <cstdlib>

namespace mkwvk {

void dlss5_publish() {
    // (RX_VK_DLSS_NR_DEBUG: a view of the model's inputs or output for this run, never saved)
    static const int debug = [] {
        const char* e = getenv("RX_VK_DLSS_NR_DEBUG");
        return e && *e ? std::clamp(atoi(e), 0, 5) : 0;
    }();
    const LsSettings& s = settings_now();
    DlssNrControls c;
    c.requested = s.dlss5 != 0;
    c.model.intensity = s.dlss5_intensity, c.model.structure = s.dlss5_local_structure;
    c.model.tone = s.dlss5_local_tone, c.model.skin = s.dlss5_skin;   // (below 0: Follows local structure)
    c.model.style = s.dlss5_style, c.model.mask = s.dlss5_auto_mask;
    c.model.preset = 2;   // (the model's fastest, as the Bloodborne port always asks for it)
    c.model.ui = 1;
    c.model.strengths = s.dlss5_strengths == 2;   // (Applied; As in OptiScaler is the model's own, as Model defaults)
    c.detail = s.dlss5_detail, c.color = s.dlss5_colour, c.highlight = s.dlss5_highlight;
    c.debug = debug;
    c.scale = s.dlss5_resolution;
    // (the DLSS 5 model as the run started: the setting applies after a restart)
    c.model_file = settings_start().dlss5_model;
    dlss_nr_publish(c);
}

// (the game's snapshot: DLSS 5's controls handed to the renderer, NGX asked again when it is turned on)
MENU_SETTINGS(dlss5, "dlss5", "dlss5_resolution", "dlss5_detail", "dlss5_colour", "dlss5_style", "dlss5_strengths",
              "dlss5_intensity", "dlss5_local_structure", "dlss5_local_tone", "dlss5_skin", "dlss5_auto_mask",
              "dlss5_highlight", "dlss5_model") {
    static int on = 0;   // (DLSS 5 on at the snapshot before)
    if (take_setting(on, now.dlss5)) {
        if (on) dlss_nr_retry();   // (On: NGX is asked again, a failure before forgotten)
    }
    dlss5_publish();
}

} // namespace mkwvk
