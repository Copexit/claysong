/* The game's settings as the host reads them: the game owns every setting and keeps the latest snapshot
   (game/settings_abi.h LsSettings, game.h game_settings). A field is read per use, never kept: the snapshot behind the
   pointer is replaced at each change.

   Before the game's first snapshot (a test's host with no game) game_settings() is NULL and HOS_SETTING gives its
   `otherwise`, the setting's default. The renderer answers no setting by number (#2434: no rx_option). */
#pragma once
#include "../game/game.h"   /* (LsSettings, game/settings_abi.h, through the game's one header) */

const LsSettings *game_settings(void);       /* game/crates/longshot-game settings_now.rs: NULL until the game owns them */

const LsRendererStatus *rx_status(void);     /* host/rx_backend.c: what the renderer does now, NULL with none */

/* Whether the Insert menu or the mods' UI holds the game's input (the renderer's status; not held with none) */
static inline int hos_input_held(void) {
    const LsRendererStatus *s = rx_status();
    return s ? s->input_held : 0;
}

/* The setting `field` (its .ini key), else `otherwise` before the game's first snapshot */
#define HOS_SETTING(field, otherwise)                                                                               \
    __extension__({                                                                                                 \
        const LsSettings *hos_s_ = game_settings();                                                                 \
        hos_s_ ? hos_s_->field : (otherwise);                                                                       \
    })

/* The setting `field` as this run started with it (game.h game_settings_at_start: the settings file read at the first ask,
   so from the very start of main on), else `otherwise` with no game (a test's host): what is read once, at the start, or
   takes a restart */
#define HOS_SETTING_START(field, otherwise)                                                                         \
    __extension__({                                                                                                 \
        const LsSettings *hos_s0_ = game_settings_at_start();                                                       \
        hos_s0_ ? hos_s0_->field : (otherwise);                                                                     \
    })

/* The Controls page's Toggle column as the hold mask host/nn_hid.c reads: bit n the Switch button n (HOS_SW_*, its
   bind_names order), Plus and Minus never; none before the game's first snapshot */
static inline uint32_t hos_hold_toggles(const LsSettings *s) {
    if (!s) return 0;
    const int on[16] = {s->bind_a, s->bind_b, s->bind_x, s->bind_y, s->bind_ls, s->bind_rs, s->bind_l, s->bind_r,
                        s->bind_zl, s->bind_zr, 0, 0, s->bind_left, s->bind_up, s->bind_right, s->bind_down};
    uint32_t mask = 0;
    for (int i = 0; i < 16; i++) mask |= on[i] ? 1u << i : 0u;
    return mask;
}

/* A value held to [lo, hi], as the renderer's row answer held it (the HDR rows' brightnesses) */
static inline int hos_setting_clamp(int v, int lo, int hi) { return v < lo ? lo : v > hi ? hi : v; }
