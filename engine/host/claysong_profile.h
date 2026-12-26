/* (claysong) The game's side of a player's profile (docs/dev/reference/profiles.md): the folder LONGSHOT_PROFILE names,
   which longshot-builder's play gives the game it starts (builder/crates/build-driver/src/play.rs; its reader and
   writer of profile.json is builder/crates/launcher-profile):
     <profile>/profile.json   which profile it is; the game reads none of it (its start slot is handed over by the
                              builder as HOS_START_SLOT, build_core::game_env)
     <profile>/settings/      the game's settings, a folder of its own the confined game reads alone (the builder
                              writes its file whole for it, settings_write): settings.toml, one table per mod
                              (game/crates/longshot-game/src/settings_file.rs). An older Claysong's settings.ini (at the
                              profile's top) is moved into settings/ by the builder, and read once into it by the game
                              (build_core::settings_folder, which chooses the file and says it: host/options_path.c)
     <profile>/saves/         the saves alone, save/<uid>/ and save-work/ (host/save_dir.h, host/nn_fs.c)
   These three come from the profile alone: no switch and no command line names another place (a developer's or a
   test's run plays a profile of its own, scripts/claysong_bridge.py). Everything else of the game's stays where it is
   without a profile: the user folder (the recordings, the mouse's sensitivity, the game's cache storage; --user names
   another), the game folder's logs/ and cache/ (longshot-game's layout.rs).
   Plain C, no system call: tests/test_game_start.py builds it alone. The Mod API's sandbox takes the same paths from
   here. */
#pragma once

#include <stddef.h>
#include <string.h>

/* The variable the builder gives the game its profile in (absolute): launcher_profile::SWITCH */
#define LONGSHOT_PROFILE "LONGSHOT_PROFILE"
/* The variable a dev run (longshot-builder mod run) gives the game extra mod folders in: the OS's path-separator-joined
   list (build_driver::play::DEV_MODS_VAR). The Mod API's game side links each folder's mod in beside the profile's. */
#define CLAYSONG_DEV_MODS "CLAYSONG_DEV_MODS"
#define CLAYSONG_PROFILE_SAVES "saves"

/* <profile><sep><name> into out (the profile's trailing separators left out): 0 when there is no profile, or it does
   not fit */
static inline int claysong_profile_path(const char *profile, char sep, const char *name, char *out, size_t cap) {
    if (!profile || !profile[0]) return 0;
    size_t n = strlen(profile);
    while (n > 1 && (profile[n - 1] == '/' || profile[n - 1] == '\\')) n--;
    const size_t k = strlen(name);
    if (n + 1 + k + 1 > cap) return 0;
    memcpy(out, profile, n);
    out[n] = sep;
    memcpy(out + n + 1, name, k + 1);
    return 1;
}
/* The profile's saves/ (getenv(LONGSHOT_PROFILE) as profile) */
static inline int claysong_profile_saves(const char *profile, char sep, char *out, size_t cap) {
    return claysong_profile_path(profile, sep, CLAYSONG_PROFILE_SAVES, out, cap);
}
