// The renderer's part of the controller's settings (#1633, #405): Test vibration, and what plays the controller, which the
// host writes back. The settings themselves (Controller in background, the sticks' dead zone, Vibration and its strength)
// are the controls area mod's, which the host reads from the game's snapshot (HOS_SETTING).
#include "menu_module.h"
#include "menu/controller.h"

#include <atomic>
#include <string>

#include "menu/settings_apply.h"   // (#2434: MENU_PRESS)

namespace mkwvk {

// (claysong) Vibration (host/vibration.h): what plays each controller, and how strongly. Auto plays the best a controller
// can do, Basic its motors, Off nothing; the strength is one percent of what the game asks for, every backend's. The host
// writes back what plays the controller used last (HOS_OPT_VIBRATION_STATUS: its kind times 16, plus what it says), which
// Test vibration's cell and help show.
std::atomic<int> vibration_status_cache{0};   // (no controller until the host reports)
// (under Test vibration's help: what plays the controller now; every one, for the help's height)
// (end of the vibration texts: tests/test_vibration_menu.py compiles them)

// (#2434: its buttons by their keys, apart from the rows: the game's typed press)
MENU_PRESS(test_vibration, "test_vibration", false) { menu_rumble_test(); }

} // namespace mkwvk
