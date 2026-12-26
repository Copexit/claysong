/* (claysong) Native mouse look (the Insert menu's "Mouse camera", off by default):
   the captured mouse turns the player camera's own yaw and pitch, in degrees, with no dead zone, no response curve, no
   smoothing and no top speed, in place of the mouse as the right stick (nn_hid.c's mouse_stick).

   Where the angles are: the player camera's update, f_80644c80 (a virtual method, the camera in x0), calls the game side's
   mouse look first (the hook site camera.update, game/sites/sites.toml; game/crates/game-core's camera::mouse turns the angles),
   on the game's thread, once a frame while that camera runs. This file keeps what the host must own: the switches and
   the menu's rows, the mouse's motion, the handshake with the controller's reads (nn_hid.c) and the clock the camera
   last ran by (hos_mouse_cam_*, through host-sys's mouse). The camera holds its pitch limits at +0x178 ({-85, 89} in the field), its pitch at +0x18c and its yaw at +0x1a4.
   The game turns them by the right stick in f_80649c10 (yaw, wrapped at 180) and f_8064b770 (pitch, within the limits),
   which f_80644c80 calls only while the stick is out of its dead zone (found with hardware write watchpoints on the two
   angles in Forest Village). Yaw falls as the view turns right and pitch rises as it tilts down.

   The camera's state at +0x204 is 3 while it follows Hero by itself, and then it eases the pitch back toward its rest and,
   as Hero walks, turns the yaw back behind him; the right stick makes it 4 (the player's), where the angles stay. The
   mouse does not move the stick, so the game's follow kept easing the view back toward Hero's: after a while of playing,
   the camera drifted to where Hero faced. So the angles the mouse chose are the mouse look's own (game_core::camera::mouse's target
   angles), put back into the camera every frame: the camera's update still runs inside the frame -- its easing, its
   follow, its collision -- but what it does to the angles never adds up over the frames. The game's own right stick is
   let through: while the camera's keys or a pad turn it (nn_hid.c, hos_mouse_native_stick), its angles become the mouse's
   new start.

   The motion is added before the camera reads its input, so the game's own collision, lock-on and scripted cameras still
   follow. The camera is the mouse's only while the game gives it free control: the hook ran within the last 150 ms, the
   camera's state at +0x204 is 3 or 4, and the game holds none of the buttons that take the right stick for its own use
   (ZR, the bow's aim; L, the item wheel; R -- nn_hid.c says which with hos_mouse_native_free). Otherwise (a menu, an item
   wheel, a lock-on, the bow's aim, the pause menu, cutscenes with another camera, a build the patch did not find its
   place in) the motion is the right stick as before, so the game's own menus, selections and aiming still take it.

   The sensitivity is the mouse's (the menu's Mouse sensitivity, - and =): 0.1 degrees a count at 1. The
   menu's Invert mouse vertical flips up and down, its Invert mouse horizontal left and right. The game's own camera inversion turns the right stick around, which the mouse is not here, and so do the
   menu's Invert camera X and Y (a pad's stick): these two rows are the mouse's. */
#include "hos.h"
#include <stdint.h>
#include <stdlib.h>
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#ifndef CLAYSONG_ENV_H   /* (env_on: the switches' one rule) */
#include "../gpu/vk/compat/claysong_env.h"
#endif
#include "game_settings.h"   /* the game's settings snapshot */

int hos_mouse_take(int32_t *dx, int32_t *dy);                                   /* display.c */
int hos_script_mouse_take(int32_t *dx, int32_t *dy);                            /* nn_hid.c: the script's MX=, MY= */
void hos_mouse_give_back(int32_t dx, int32_t dy);                               /* display.c */
int hos_pointer_held(void);   /* (pad_mods.h: a mod's pointer capture has the mouse) */

#define LIVE_NS 150000000LL   /* (the camera ran this recently: it takes the mouse) */
/* (the camera's state at +0x204: 3 while it follows Hero by itself, where the right stick takes it over, 4 the player's) */
#define STATE_FOLLOWS 3
#define STATE_PLAYER 4

static volatile LONG64 last_hook_ns;
static volatile LONG last_state = -1;   /* (the last camera's state at +0x204) */
static volatile LONG camera_left_free = 1;     /* (nn_hid.c: the game leaves the camera to the player this frame) */
static volatile LONG stick_held;        /* (nn_hid.c: the camera's keys or a pad turn the camera this frame) */

/* the menu's Mouse camera */
static int native_on(void) { return HOS_SETTING(mouse_camera, 0) == 1; }   /* (2: Off) */

static int invert_y(void) { return HOS_SETTING(invert_mouse_vertical, 0); }   /* (Controls' Invert mouse vertical) */
static int invert_x(void) { return HOS_SETTING(invert_mouse_horizontal, 0); }   /* (Controls' Invert mouse horizontal) */

/* Whether the game gives the camera to the player now: its update ran within the last 150 ms, its state is one the
   right stick turns (3 or 4), and none of the buttons the game takes the stick for is held. Otherwise the mouse is the
   right stick, as in As the stick: in a menu, an item wheel, a lock-on, a scripted camera or the bow's aim. */
static int free_look(void) {
    if (hos_now_ns() - InterlockedCompareExchange64(&last_hook_ns, 0, 0) >= LIVE_NS) return 0;
    const int state = last_state;
    return (state == STATE_FOLLOWS || state == STATE_PLAYER) && camera_left_free != 0;
}

/* nn_hid.c, with each read of the controller: 1 while the game leaves the camera to the player, 0 while it takes the
   right stick for its own use (ZR, the bow's aim; L, the item wheel; R) */
void hos_mouse_native_free(int free) { InterlockedExchange(&camera_left_free, free ? 1 : 0); }

/* nn_hid.c, with each read of the controller: 1 while the player's own right stick (the camera's keys, a pad) turns the
   camera this frame. The game has then moved the angles itself, so they are the mouse's new start: the stick and the
   mouse both turn the camera instead of undoing each other. */
void hos_mouse_native_stick(int held) { InterlockedExchange(&stick_held, held ? 1 : 0); }

/* ---- the game side's mouse look (game/crates/game-core's camera::mouse, through host-sys's mouse), at each camera update ---- */

/* 1 while the native mouse camera is on (the menu's Mouse camera) */
int hos_mouse_cam_on(void) { return native_on(); }

/* the menu's Invert mouse horizontal (axis 0) or vertical (1), or their switches */
int hos_mouse_cam_invert(int axis) { return axis ? invert_y() : invert_x(); }

/* The camera is not the view now (a state other than 3 or 4): the stick takes the next motion at once, not one burst
   once the 150 ms run out */
void hos_mouse_cam_away(void) { InterlockedExchange64(&last_hook_ns, 0); }

/* The camera is the view and ran now, in its state: 1 when it had not for 150 ms (the mouse starts again from the camera's
   angles), else 0 */
int hos_mouse_cam_ran(int32_t state) {
    const int stale = hos_now_ns() - InterlockedCompareExchange64(&last_hook_ns, 0, 0) >= LIVE_NS;
    InterlockedExchange64(&last_hook_ns, hos_now_ns());
    InterlockedExchange(&last_state, state);
    return stale;
}

/* Whether the game gives the camera free control now (free_look), and whether the player's own stick turns it */
int hos_mouse_cam_free(void) { return free_look(); }
int hos_mouse_cam_held(void) { return stick_held != 0; }

/* The mouse's motion since the last take, with a test script's (MX=, MY=): 1 when the mouse is captured; 0 and nothing
   taken while a mod's pointer capture holds it (the motion is the mod's) */
int hos_mouse_cam_take(int32_t *dx, int32_t *dy) {
    *dx = *dy = 0;
    if (hos_pointer_held()) return 0;
    int32_t sx, sy;
    int captured = hos_mouse_take(dx, dy);
    if (hos_script_mouse_take(&sx, &sy)) captured = 1, *dx += sx, *dy += sy;   /* (a test's motion: MX=, MY=) */
    return captured;
}

/* With each read of the controller (nn_hid.c, the game's threads): 0 if the mouse is not captured, 1 if the camera takes
   its motion (the game side's mouse look), -1 if the game does not give the camera free control now (a menu, an item
   wheel, a lock-on, the bow, the wheels, no player camera: the right stick takes it) */
int hos_mouse_native(void) {
    static int said;
    if (!said) said = 1, hos_log("mouse native: on (the menu's Mouse camera)");
    if (!free_look()) return -1;
    int32_t dx, dy;
    const int captured = hos_mouse_take(&dx, &dy);   /* (only to know the capture: the motion is the camera's) */
    if (dx || dy) hos_mouse_give_back(dx, dy);
    return captured ? 1 : 0;
}
