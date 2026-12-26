// The renderer and the game's settings (game/settings_abi.h): the game owns every setting and every rule, and the renderer
// reads its snapshot where it uses a value (settings_now(); settings_start() for a value that takes a restart or is read
// once for the run). A module registers an applier with MENU_SETTINGS(name, "key", ...) only for what the renderer does
// when a value moves (an effect: the samplers made again, the host told, a value handed to another thread) or for a value
// it holds itself (a preview in trial, a module's lock, the environment): the keys are the fields it takes.
#pragma once

#include "../../../game/game.h"   // (LsSettings, game/settings_abi.h)

#include <initializer_list>
#include <vector>

namespace mkwvk::menu {

/// A module's applier: now the game's snapshot, at_start the start's (a field that takes a restart is read from it).
/// Called on the menu's lock at every snapshot after menu_init, and once in menu_init's start pass (starting()).
using SettingsApply = void (*)(const LsSettings& now, const LsSettings& at_start);
struct SettingsApplier {
    const char* name;
    std::vector<const char*> keys;
    SettingsApply apply;
};
/// Registers an applier (MENU_SETTINGS does)
int add_settings_applier(const char* name, std::initializer_list<const char*> keys, SettingsApply apply);
/// Every registered applier, in registration order
const std::vector<SettingsApplier>& settings_appliers();
/// The start pass is under way (menu_init's, over the snapshot the game handed over before it: settings_now() and
/// settings_start()): every applier takes its held values and runs no effect; menu_init's own steps follow
bool starting();

/// A button of the renderer's, pressed by its key (#2434: LS_ACTION_PRESS, the game's typed press), apart from the
/// rows: what it does, and whether it asks first (Restart, Quit: the options and the pipeline cache saved before it)
struct Press {
    const char* key;
    void (*press)();
    bool confirm;
};
/// Registers a button (MENU_PRESS does)
int add_press(const char* key, void (*press)(), bool confirm);
/// The button of that key, nullptr none
const Press* find_press(const char* key);

/// A setting the renderer may lock: its key, and why it cannot change now (a text key), nullptr when it can
struct Lock {
    const char* key;
    const char* (*why)();
};
/// Registers a lock (MENU_LOCK does)
int add_lock(const char* key, const char* (*why)());
/// Every lock, in registration order
const std::vector<Lock>& locks();

} // namespace mkwvk::menu

namespace mkwvk {
/// The game's settings now: the latest snapshot the game handed over (MkwVkRenderer.settings_apply; the game keeps each
/// one it hands out for the run), read per use and never kept. Before the first (a renderer with no game: a test) every
/// field is 0. Any thread
const LsSettings& settings_now();
/// The settings as this run started with them: a setting that applies at the next start is read from here. As
/// settings_now before the first snapshot. Any thread
const LsSettings& settings_start();
/// The renderer holds a value now (an output preview in trial, a module's lock, the environment): a snapshot leaves it,
/// and the next one tries again
bool menu_value_held(const int* value);
/// The renderer's own held value set to the game's v (in its range already: the game clamps, options_store held) when it
/// differs and the renderer does not hold it (menu_value_held, and the module's own lock when it has one: MENU_LOCK's
/// function): true when it moved (run the effect)
inline bool take_setting(int& held, int v, const char* (*lock)() = nullptr) {
    if (menu::starting()) return held = v, false;   // (the start pass: taken, no effect)
    if (held == v || menu_value_held(&held) || (lock && lock())) return false;
    held = v;
    return true;
}
} // namespace mkwvk

/// MENU_SETTINGS(name, "key", ...) { ... now.field ... }: a module's applier
#define MENU_SETTINGS(name, ...)                                                                                             \
    static void menu_settings_##name(const LsSettings&, const LsSettings&);                                                  \
    [[maybe_unused]] static const int menu_settings_registered_##name =                                                     \
        ::mkwvk::menu::add_settings_applier(#name, {__VA_ARGS__}, menu_settings_##name);                                     \
    static void menu_settings_##name([[maybe_unused]] const LsSettings& now, [[maybe_unused]] const LsSettings& at_start)

/// MENU_PRESS(name, "key", confirm) { ... }: a module's button, pressed by its key
#define MENU_PRESS(name, key, confirm)                                                                                       \
    static void menu_press_##name();                                                                                         \
    [[maybe_unused]] static const int menu_press_registered_##name =                                                        \
        ::mkwvk::menu::add_press(key, menu_press_##name, confirm);                                                           \
    static void menu_press_##name()

/// MENU_LOCK(fn, "key"): a module's lock function, by its setting's key, for the capabilities' locked list
#define MENU_LOCK(fn, key)                                                                                                   \
    [[maybe_unused]] static const int menu_lock_registered_##fn = ::mkwvk::menu::add_lock(key, fn);
