/* (claysong) The button prompts' faces (host/prompts.c): their names and the Switch's default pad inputs, as the build draws
   them (prompts_faces.h, generated from builder/crates/build-assets/src/prompts/faces.rs), and the face Auto picks for a
   controller by its name and the type SDL gives it. tests/test_prompt_auto_face.py compiles this file. */
#include "prompts_parts.h"
#include "prompts_faces.h"
#include "hd_rumble.h"   /* (hd_rumble_kind: SDL's types of the Switch's controllers) */
#include <ctype.h>

const char *const hos_prompt_faces[HOS_PROMPT_N] = HOS_PROMPT_FACE_NAMES;
/* (builder/crates/build-assets/src/prompts DEFAULT: host/nn_hid.c's default controls) */
const unsigned char hos_prompt_switch_pad[HOS_SW_N] = HOS_PROMPT_SWITCH_PADS;

static int contains(const char *text, const char *word) {   /* (any case) */
    for (; *text; text++) {
        size_t i = 0;
        while (word[i] && tolower((unsigned char)text[i]) == word[i]) i++;
        if (!word[i]) return 1;
    }
    return 0;
}

/* the face of a controller by the type SDL gives it (sdl: the SDL it came from, 3 or 2; type: SDL_GetGamepadType's or
   SDL_GameControllerGetType's number), HOS_PROMPT_*; -1 a type that names no face (unknown, standard, virtual, the others):
   its name says then. SDL knows the type from the pad's USB ids, where names vary ("Wireless Controller" is a DualShock 4 or a
   DualSense on some systems), and through Steam Input from the pad behind the stand-in */
int hos_prompts_face_of_type(int sdl, int type) {
    if (hd_rumble_kind(sdl, type) != HD_RUMBLE_NONE) return HOS_PROMPT_SWITCH;   /* (a Pro Controller, Joy-Cons) */
    if (sdl == 3) {   /* (SDL_GAMEPAD_TYPE_XBOX360 2, XBOXONE 3, PS3 4, PS4 5, PS5 6) */
        if (type == 2 || type == 3) return HOS_PROMPT_XBOX;
        if (type == 4 || type == 5) return HOS_PROMPT_PS4;
        if (type == 6) return HOS_PROMPT_PS5;
    } else if (sdl == 2) {   /* (SDL_CONTROLLER_TYPE_XBOX360 1, XBOXONE 2, PS3 3, PS4 4, PS5 7) */
        if (type == 1 || type == 2) return HOS_PROMPT_XBOX;
        if (type == 3 || type == 4) return HOS_PROMPT_PS4;
        if (type == 7) return HOS_PROMPT_PS5;
    }
    return -1;
}

/* the USB vendor of the Switch's own controllers (and its maker's other pads: the GameCube adapter's, the online classics') */
#define SWITCH_MAKER_VENDOR 0x057e

/* the face of a controller by its name (SDL's), type (hos_prompts_face_of_type) and USB vendor (SDL's, 0 not known),
   HOS_PROMPT_*: "" no controller, the Switch's (the keyboard, the game's own icons; or XInput without SDL). A name that says
   the maker's buttons wins (the Switch's maker by its vendor), then the type (a name that says none of them: "Wireless
   Controller", Steam Input's "Steam Virtual Gamepad"), else the Xbox's */
int hos_prompts_face_of_pad(const char *name, int sdl, int type, int vendor) {
    if (!name[0]) return HOS_PROMPT_SWITCH;
    /* (a Steam Controller names its buttons as the Deck does: L1/R1, View, Menu, Steam. SDL3 calls it "Steam Controller";
       SDL has no type for either, and Steam Input's stand-in for one says Xbox) */
    if (contains(name, "steam deck") || contains(name, "steam controller")) return HOS_PROMPT_STEAMDECK;
    if (contains(name, "dualsense") || contains(name, "ps5")) return HOS_PROMPT_PS5;
    if (contains(name, "dualshock") || contains(name, "ps4") || contains(name, "playstation")) return HOS_PROMPT_PS4;
    if (vendor == SWITCH_MAKER_VENDOR || contains(name, "switch") || contains(name, "joy-con")) return HOS_PROMPT_SWITCH;
    const int by_type = hos_prompts_face_of_type(sdl, type);
    return by_type >= 0 ? by_type : HOS_PROMPT_XBOX;   /* (Xbox pads, and the many that copy their layout) */
}

/* Auto's face: the first controller's (by SDL's name, type and vendor: sdl, the SDL it came from); with none, and none through XInput
   either, the keyboard's (keyboard_built: the build made the keyboard face, prompts/keyboard/) */
int hos_prompts_auto_face(const char *name, int sdl, int type, int vendor, int keyboard_built) {
    return !name[0] && keyboard_built && !hos_xinput_pads() ? HOS_PROMPT_KEYBOARD
                                                           : hos_prompts_face_of_pad(name, sdl, type, vendor);
}
