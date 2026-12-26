// mkwvk::settings_now() / settings_start() (gpu/vk/menu/settings_apply.h, defined in vk_menu.cpp) as a check's cut of
// renderer code reads them: one snapshot, all zero (every setting its Auto, as before the game's first) unless the
// fixture sets a field of mkwvk::test_settings() first. Unqualified calls from outside namespace mkwvk find them too.
// Include it at file scope, before the cut code (tests/area_settings.py SETTINGS_CXX does).
#pragma once
#include "../game/settings_abi.h"
namespace mkwvk {
inline LsSettings& test_settings() { static LsSettings s{}; return s; }
inline const LsSettings& settings_now() { return test_settings(); }
inline const LsSettings& settings_start() { return test_settings(); }
}  // namespace mkwvk
using mkwvk::settings_now;
using mkwvk::settings_start;
