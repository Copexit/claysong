/* (claysong) The process sandbox (docs/dev/reference/sandbox.md): Linux's in host/sandbox_linux.c (Landlock and seccomp, in this
   process), Windows' in host/sandbox_windows.c (the builder starts the game in an AppContainer and serves it what the container
   keeps from it). Every run of the game confines itself by default, where the platform allows it. HOS_SANDBOX: unset or 1 confine,
   0 never, strict always and refusing to start unconfined */
#pragma once

/* (main(), before SDL, the sound or Vulkan start a thread) the process confined (Linux: what the builder did not apply
   before the exec; Windows: inside the AppContainer the builder started it in, its pipes connected): 0 go on (confined or
   not, the log says), -1 it could not be confined (HOS_SANDBOX=strict; on Windows a game the builder did not start in its
   container): main() ends the start */
int hos_sandbox_start(int argc, char **argv);
/* (game_main, once the log is open) what hos_sandbox_start did, into the log */
void hos_sandbox_log(void);
/* whether files and folders are confined (Linux: Landlock; Windows: the AppContainer). A player's script mod starts only
   with that and the network closed (Linux: seccomp; Windows: a container with no capability): hos_sandbox_lets_scripts,
   which host/hos_main.c tells the game side (game/game.h game_set_confined) */
int hos_sandbox_confined(void);
/* whether a player's script mod may start: the files confined, the network closed and, on Linux, the session bus and the user's other local
   services out of reach: Landlock ABI 9 or later, or below it the private folders (a user and mount namespace of the
   game's own: host/sandbox_plan.h sbx_lets_scripts, host/sandbox_private.h). host/hos_main.c tells the game side (game/game.h
   game_set_confined) */
int hos_sandbox_lets_scripts(void);
/* (once hos_sandbox_start has run) why a player's script mod is held, for the Mods tab: what was not confined and what lets
   it (a sysctl, an AppArmor profile, a newer kernel); "" when one may start. host/hos_main.c hands it to the game side
   (game/game.h game_set_held_why), whose Mods tab and log say it */
const char *hos_sandbox_held_why(void);
/* (once hos_sandbox_start has run) the sandbox off or partial, in words, for the Mods tab's first line (game/game.h
   game_set_sandbox_note) and the log: turned off (HOS_SANDBOX=0), not confined and why, or (Windows) files on a drive with
   no permissions left unprotected from mods; "" when the game is confined whole */
const char *hos_sandbox_note(void);
#ifdef _WIN32
/* (Windows, any time: before hos_sandbox_start too) whether this process runs inside an AppContainer: the confined game the
   builder started, or one a host such as the Test Farm's put there */
int hos_sandbox_in_container(void);
#endif
