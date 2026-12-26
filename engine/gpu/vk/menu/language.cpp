// The languages (#1633, #2434): the game's (the settings' game_language=<code>, the player's own, which the host reads at the
// next start: host/nn_applet.c, #2794) and the Insert menu's, both the game's settings (game/mods/interface: game_language,
// menu_language). The menu's is read where it is drawn (vk_menu_i18n.cpp lang_now); the game's is taken here.
#include "menu_module.h"

#include "vk_menu_i18n.h"
#include <string>

#include "menu/settings_apply.h"   // (#2434: MENU_SETTINGS)
#include "vk_internal.h"   // (logf)

namespace mkwvk {

// The game's language: its setting's 0 is none chosen (the build's language: a language.txt a build from before left, else
// the one the game runs in), k the k-th of the game's languages (i18n's k - 1). The game keeps the choice as the settings'
// game_language=<code> (game/crates/longshot-game/src/options_store.rs, Codec::Language), so an update or a rebuild keeps
// it; the host reads it at the next start. The row shows the language the next start runs in
MENU_SETTINGS(game_language, "game_language") {
    static int was = -1;   // (the next start's language as the snapshot before left it: i18n's index)
    // (past the game's: a game language a mod adds, api::game_languages; the game's settings keep its id, and the menu's
    // Auto follows the language the game started in)
    if (now.game_language > i18n::game_lang_count()) return;
    const int v = std::clamp(now.game_language, 0, i18n::game_lang_count());
    if (v > 0 && i18n::set_game_language(v - 1)) {
        if (!menu::starting() && was != v - 1)
            logf("menu: the game language at the next start is %s (game_language in the settings)", i18n::game_lang_code(v - 1));
    }
    was = i18n::game_lang_index();
}

} // namespace mkwvk
