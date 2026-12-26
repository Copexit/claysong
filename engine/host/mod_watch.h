/* (claysong) The walks hot reload makes of the mods' folders (Modding API spec 7.6; the game side's api::watch,
   game/crates/api/src/watch.rs, is what reacts). What changed under the profile's mods/ and in its profile.json is the
   builder's to tell (build_driver::mods_watch: the game's mods_changed events); the game walks only what no notice
   comes for (a script mod's or a served folder's files once its folder has been told of, the development mods' folders,
   and everything with HOS_MODS_WATCH=poll). Game-free, nothing of the game's. game_host.h re-exports it;
   game/crates/host-sys binds it as host_sys::watch. UTF-8 paths throughout (the W functions on Windows). */
#pragma once
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* A folder's files as one number: each file's path under it, size and time of writing, in any order (an entry's own hash
   is added). Not '.' names or node_modules; with entry_top non-NULL, not src or test at the top either unless it is
   entry_top (a script mod's: the game loads what is built). At most limit files, 12 folders deep, never through a symlink */
uint64_t mod_watch_hash(const char *dir, const char *entry_top, int limit);
/* A file's size and time of writing as one number, 0 when it is not there */
uint64_t mod_watch_file_sig(const char *path);

#ifdef __cplusplus
}
#endif
