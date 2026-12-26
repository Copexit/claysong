/* The mods' controller, the host's own side (host/pad_mods.c): what the game's reads of the controller (host/nn_hid.c
   npad_states) and the mouse look (nn_hid.c mouse_stick, host/mouse_native.c) ask of it. What the game side sets is
   host/game_host.h's hos_pad_* and hos_pointer_*. Not for the game: game/ reaches the host through game_host.h alone. */
#ifndef CLAYSONG_PAD_MODS_H
#define CLAYSONG_PAD_MODS_H
#include <stdint.h>

/* (any thread that reads the controller) The player's read (buttons and sticks after the player's own settings, before
   the stick directions are added), recorded when watched, and changed as the mods set it: their replacement, the
   buttons they keep, the buttons they press. With nothing watched, set or pressed, one load */
void hos_pad_hook(int connected, uint64_t *buttons, int32_t stick[4]);
/* (any thread) 1 while a mod's pointer capture holds the mouse: the mouse look leaves its movement */
int hos_pointer_held(void);

#endif
