// The Insert menu's display rows (#1633), the Graphics tab's Screen section: fullscreen or a window, the monitor fullscreen
// uses (the host's monitors listed, the choice kept by its ID and name and told to the host; vk_menu.cpp keeps its lines in
// the options file and follows the window's screen: menu/display.h), V-Sync, and the filter the picture is scaled to the
// window with. V-Sync's text is also Threaded rendering's (tx_vsync, menu_module.h).
#include "menu_module.h"

#include "menu/display.h"

#include "menu/audio.h"     // (output_name_key: a monitor's name on one line, as a device's)
#include "vk_internal.h"    // (host: the host's monitors)
#include "menu/settings_apply.h"

#include <algorithm>
#include <string>

namespace mkwvk {

int monitor_pick = 0;   // (the Fullscreen monitor row: 0 Auto, then fullscreen_monitors from 1; past them, the saved one unplugged)

std::vector<monitor_choice::Choice> fullscreen_monitors;
std::string monitor_want, monitor_saved_name;
bool monitor_missing = false;
bool can_monitors() { return host && host->monitor_count && host->monitor_info && host->monitor_select; }
/// (claysong) The host's monitors listed again, the row on the chosen one (by its ID, monitor_choice.h pick; past the list,
/// the saved one unplugged), its name kept while it is there; the menu drawn again when any of that changed
void refresh_monitors() {
    const int old_count = (int)fullscreen_monitors.size(), old_pick = monitor_pick;
    const bool old_missing = monitor_missing;
    const std::string old_name = monitor_saved_name;
    fullscreen_monitors.clear();
    if (can_monitors()) {
        const int count = std::min(64, std::max(0, host->monitor_count()));
        for (int i = 0; i < count; i++) {
            MkwVkMonitor monitor{};
            if (!host->monitor_info(i, &monitor)) continue;
            monitor.id[sizeof monitor.id - 1] = monitor.name[sizeof monitor.name - 1] = 0;
            const std::string id = monitor_choice::id_key(monitor.id);
            if (!id.empty()) fullscreen_monitors.push_back({id, output_name_key(monitor.name), monitor.width, monitor.height, monitor.flags});
        }
    }
    monitor_pick = monitor_choice::pick(fullscreen_monitors, monitor_want);
    monitor_missing = monitor_pick > (int)fullscreen_monitors.size();
    if (monitor_pick > 0 && !monitor_missing) monitor_saved_name = fullscreen_monitors[monitor_pick - 1].name;
    if (old_count != (int)fullscreen_monitors.size() || old_pick != monitor_pick ||
        old_missing != monitor_missing || old_name != monitor_saved_name) menu_redraw();
}


namespace {
} // namespace


// (#2434: the Fullscreen monitor from the game's snapshot, by its id, as menu_init chose it from the lines: the row's
// place follows the id (refresh_monitors), never the other way round. Fullscreen and the window's rows as they are)
MENU_SETTINGS(display, "fullscreen", "fullscreen_monitor", "vsync", "upscaling") {
    take_setting(opts.fullscreen, now.fullscreen);   // (the window's too: fullscreen_tick takes F11's from it)
    take_setting(opts.vsync, now.vsync);   // (held while an Output resolution preview is under way: held_now)
    take_setting(opts.upscale, now.upscaling);   // (held where nothing is scaled: lock_upscaling)
    if (menu::starting()) return;   // (the start pass: the monitor is menu_init's, from the same line)
    const std::string id = monitor_choice::id_key(now.fullscreen_monitor_id);
    if (id != monitor_want && can_monitors()) {
        monitor_want = id;
        if (id.empty()) monitor_saved_name.clear();
        host->monitor_select(monitor_want.c_str());
        refresh_monitors();
    }
}

} // namespace mkwvk
