/* (claysong) The SDL video driver order a run asks for (host/posix/display_sdl.c).

   Wayland first by default: its mailbox present keeps vblank on drivers whose X11 surface has none, and an immediate
   present there drops vblank for every output. Started by Steam on a Steam Deck in Desktop Mode, X11 first instead:
   Steam is an X11 client and does not follow the focus of a native Wayland window, so it never sees the game as the
   foreground application, keeps its desktop layout bound to the controller, and the player's presses arrive as the
   desktop's keys (a face button opening the in-game menu, the left trigger sending Escape). Given an X11 window Steam
   follows the focus and hands the controller to the game, as it does in Game Mode.

   The Deck is the only hardware this is evidenced on, and that is where the default stops: the same fault affects any
   native Wayland game started from Steam on a Wayland desktop, but switching a desktop from Wayland to X11 can also
   move V-Sync Auto off mailbox onto a surface without one, and that cost has not been measured elsewhere. Under
   gamescope (Game Mode) SDL keeps its own order.

   Pure apart from hos_sdl_is_deck's one file read: tests/test_video_order.py compiles them. */
#pragma once
#include <stdio.h>
#include <string.h>

/* The Deck's two models as /sys/devices/virtual/dmi/id/product_name gives them: the LCD's Jupiter, the OLED's Galileo. */
static inline int hos_sdl_deck_name(const char *product) {
    return product && (strstr(product, "Jupiter") || strstr(product, "Galileo"));
}

static inline int hos_sdl_is_deck(void) {
    FILE *f = fopen("/sys/devices/virtual/dmi/id/product_name", "r");
    if (!f) return 0;
    char name[64] = {0};
    const size_t n = fread(name, 1, sizeof name - 1, f);
    fclose(f);
    return n ? hos_sdl_deck_name(name) : 0;
}

/* NULL when SDL keeps its own order, else the order to hint. steam_launch: the process was started by Steam.
   gamescope: XDG_CURRENT_DESKTOP names gamescope. deck: a Steam Deck of either model. */
static inline const char *hos_sdl_video_order(int steam_launch, int gamescope, int deck) {
    if (gamescope) return 0;
    return (steam_launch && deck) ? "x11,wayland" : "wayland,x11";
}
