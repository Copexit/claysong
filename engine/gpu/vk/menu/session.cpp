// The Insert menu's Restart and Quit (#1633): the Gameplay tab's last rows, after Bug report. Each asks before it acts
// (Setting.confirm, its question: the old renderer menu's "Press again to confirm", the Settings mod's dialog; Esc or B cancels),
// then the menu saves its options and the pipeline cache, as the window's own close does not force the cache, and the game
// starts again or closes (menu_restart_game, menu_quit_game: vk_menu.cpp's, menu_module.h).
#include "menu_module.h"

#include "menu/settings_apply.h"   // (#2434: MENU_PRESS)

namespace mkwvk {


// (#2434: its buttons by their keys, apart from the rows: the game's typed press)
MENU_PRESS(restart, "restart", true) { menu_restart_game(); }
MENU_PRESS(quit, "quit", true) { menu_quit_game(); }

} // namespace mkwvk
