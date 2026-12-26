// (claysong) UI's renderer (game/DESIGN.md "The mods' UI in Rust"): each present the input
// handed to the game side's UI thread (MkwVkHost.ui_present, version 63) and the newest frame it finished drawn over the
// game, under the Insert menu, on the renderer's painter (vk_paint.h): its changed atlas pages and new images uploaded as
// the painter's textures, its batches drawn as anti-aliased rounded rects, images and triangles. The draw list is a contract
// (gpu/vk/ui_draw.h; docs/dev/reference/ui-draw-list.md). With the switch off nothing here runs past one load of a flag a
// present.
#pragma once
#include <atomic>

#include <cstdint>
#include <string>

#include "vk_internal.h"

namespace mkwvk::paint {
class List;
}

namespace mkwvk {

/// Once a present, on the thread that presents, before the menu reads its own input (menu_tick): this present's input gathered and handed over, and the newest frame taken (the host's until the next
/// call)
void ui_tick();
/// Whether the frame taken has anything to draw (menu_record begins a painter's frame for it)
bool ui_shown();
/// The frame taken drawn into dl (the painter's frame list, menu_record: over the game, under the menu), its textures' changes taken first. Call it every present the frame was taken, so no change is missed
void ui_draw(paint::List* dl);
/// Headless: the size the shots are drawn at (menu_record_image), which the UI is laid out for from the next tick
void ui_shot_size(uint32_t w, uint32_t h);
/// The Insert menu's draw: the page it hosts, mod's settings page (surface 1) or debug page (2) laid into rect (pixels:
/// left, top, right, bottom), handed to the UI at the next tick with the menu's input once it shows; bar (or nullptr) the
/// menu's banner, where the page's top Tabs' titles go (ui_draw_hosted_bar). Asked each draw
void ui_host(const float rect[4], const float bar[4], const char* mod, uint32_t surface);
/// Actions (MKW_UI_NAV_*) for the hosted page at the next tick, beside what the UI takes itself: the menu's script's
void ui_host_nav(uint32_t nav);
/// What the hosted page asked since the last call (MKW_UI_OUT_BACK, MKW_UI_OUT_CLOSE): the menu goes back or closes
uint32_t ui_take_host_asks();
/// The focused control's name and help (the hosted page's: the menu's help box), as of the last present
const std::string& ui_help_label();
const std::string& ui_help_text();
/// The frame taken has the page the renderer hosts (the Insert menu's body: ui_host)
bool ui_hosted();
/// That page's batches drawn into dl (the menu's frame, where it asked for it)
void ui_draw_hosted(paint::List* dl);
/// The engine screens the host draws over its hosted page (MKW_UI_ROOT_OVER_HOSTED: the Insert menu's prompts), unclipped.
void ui_draw_over_hosted(paint::List* dl);
/// A mod's debug page in play, the menu closed (its key): opened, or closed when it is the one open. UI hosts it in the
/// middle of the picture with the input; Back or its "@close" control closes it
void ui_debug_toggle(const char* mod);
/// The virtual keys of the mods' debug pages (vk_menu.cpp mods_debug_keys): with the menu closed the UI leaves them in the
/// window's queue, so a debug page's key closes the page it opened (else the hosted page took it as its own key). Any thread
extern std::atomic<bool> ui_debug_vk[256];
/// Likewise, opened (the Mods tab's Open debug page line, as the menu closes)
void ui_debug_open(const char* mod);
/// The page's top Tabs' titles drawn into dl, in the banner ui_host gave (after the page, unclipped); false: none
bool ui_draw_hosted_bar(paint::List* dl);
/// A UI window has the focus and leaves the game no input: the game gets none. Any thread
bool ui_captures_input();
/// A UI window has the focus: the mouse stays let go. The thread that presents
bool ui_window_focused();
/// For the control bridge's status, as of the last tick: the mod whose page is hosted and shown (system/menu's in the
/// Insert menu, a debug page's mod in play; "" none), the focused control's label, and whether a UI window (or the hosted
/// page) has the focus. Any thread
void ui_control_state(std::string* hosted, std::string* focus, bool* window);
/// A UI text field is typed into: the menu leaves MkwVkHost.take_text to it
bool ui_owns_text();

}  // namespace mkwvk
