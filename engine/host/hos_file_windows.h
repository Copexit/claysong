/* (claysong, Windows) The confined game's file-open layer (host/hos_file_windows.c): Windows' file functions in the game's
   import tables, a refused open asked of the builder (game/game.h game_builder_file) */
#pragma once
/* (host/sandbox_windows.c, inside the AppContainer, once the builder's pipes are reached) every module's import table patched, and
   each module loaded after: 1, or 0 when this Windows lacks one of the functions (nothing patched) */
int hos_file_hooks_install(void);
/* one module's import table patched: how many entries (the tests') */
int hos_file_patch_module(void *module);
/* an open asked of the builder straight away (path UTF-8, whole): a handle in this process, or INVALID_HANDLE_VALUE with
   the last error set (ERROR_ACCESS_DENIED: not under a root, or no builder) */
void *hos_file_open_via_builder(const char *path, unsigned long access, unsigned long share, unsigned long disp, unsigned long flags);
/* how many requests the builder answered, and how many it refused (the log's line at the end) */
long hos_file_served(void);
long hos_file_denied(void);
void hos_file_test_force(int on);
