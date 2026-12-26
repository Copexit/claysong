/* (linux) The game's window on SDL (host/hos_sdl.c: SDL3, Wayland when there is one, else X11; or SDL2): what
   host/display.c is on Windows. The window lives on the process's main thread, as SDL wants it (hos_main.c runs the
   game on a thread of its own on Linux); the Vulkan back end makes its surface through SDL (gpu/vk/vk_api.h
   MkwVkWindow), on a thread of its own so the window keeps answering while the shaders are prepared.

   The keyboard's state goes to hos_posix_keys (GetAsyncKeyState, for nn_hid.c and the Insert menu), each key pressed to
   the renderer's single presses (hos_vk_note_key_press, as host/display.c's WM_KEYDOWN), the window's focus and the
   screen's size to hos_posix_window (GetForegroundWindow, GetSystemMetrics).
   HOS_HEADLESS=1: no window. HOS_WINDOW_SIZE=<w>x<h>: its size (default 1280x720). F11: fullscreen (HOS_FULLSCREEN=1 to
   start so). Mouse: a click in the window captures it (relative motion, for nn_hid.c), Esc or leaving releases it.
   While the Insert menu is open the mouse is free (the cursor shown, for the menu's clicks: hos_mouse_pointer) and
   the game gets none of it; the capture it had comes back when the menu closes. */
#include "../hos.h"
void hos_input_clear_toggles(void);
#include "../hos_sdl.h"

/* (the window's app id: an applications menu entry for the game names it as its StartupWMClass) */
#define HOS_APP_ID "io.github.claysong.Claysong"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <windows.h>
#include "../hos_paths.h"   /* (the game folder: its title and icon) */
#include "../../gpu/vk/vk_api.h"
#include "../display_pointer.h"
#include "../hos_video_order.h"   /* (the driver order a run asks for) */
#include "../launcher_startup.h"
#include "../fullscreen_monitor.h"
#include <math.h>
#include <limits.h>
#ifndef CLAYSONG_ENV_H   /* (env_on: the switches' one rule) */
#include "../../gpu/vk/compat/claysong_env.h"
#endif
#include "../game_settings.h"   /* the game's settings snapshot */

int rx_start(void *hwnd);
void rx_resize(int width, int height);
void rx_close_asked(void);
void hos_sdl_pads_pump(void);   /* host/pad_sdl.c: controllers, on this thread, as SDL's queue wants */
void hos_restart_ask(void);        /* (host/hos_close.c: the Insert menu's Restart now) */
void hos_window_closed_exit(void);
int hos_text_focus(void);           /* (host/rx_backend.c: the Insert menu's text fields, MkwVkHost.take_text) */
void hos_text_put(uint32_t c);
void hos_text_put_utf8(const char *s, int first_line);
void hos_vk_note_key_press(unsigned key);   /* (host/rx_backend.c: the renderer's single key presses) */
void hos_vk_note_bridge_key_press(unsigned key);   /* (the same, a press the control bridge sent: hos_display_push_key) */

volatile LONG64 hos_present_count;   /* (nvn_native.c: the game's presents) */
__attribute__((visibility("default"))) volatile uint8_t hos_posix_keys[256];
__attribute__((visibility("default"))) volatile int hos_posix_window[4];   /* focused, screen width, screen height, fullscreen */
/* (claysong) 1 while a key the control bridge pushed is held (keys_update, kBridgeHoldMs): a scripted run's key counts as
   the game's though its window has no focus (game_host.c hos_input_taken, through win32_posix.c hos_bridge_key_held) */
__attribute__((visibility("default"))) volatile int hos_posix_bridge_held;
/* (claysong) Pause in background (host/background_pause.c): SDL's focus events wake a held game; a minimised window is
   not asked for here (the window loses the keyboard's focus when it is minimised, on X11 and Wayland alike) */
#include "../background_pause.h"
int hos_window_minimized(void) { return 0; }

static volatile LONG mouse_dx, mouse_dy, mouse_captured;
int hos_mouse_take(int32_t *dx, int32_t *dy) {
    *dx = InterlockedExchange(&mouse_dx, 0);
    *dy = InterlockedExchange(&mouse_dy, 0);
    return mouse_captured;
}

/* (nn_hid.c) the game's menus do not take the mouse here: its capture, and with it its buttons, stay the game's */
int hos_mouse_in_game_menu(void) { return 0; }

/* (mouse_native.c) motion taken and not used, put back for the next taker (the player camera's) */
void hos_mouse_give_back(int32_t dx, int32_t dy) {
    InterlockedExchangeAdd(&mouse_dx, dx);
    InterlockedExchangeAdd(&mouse_dy, dy);
}

/* ---- the free mouse, for the Insert menu (gpu/vk/vk_api.h MkwVkPointer): set on the main thread, read on the renderer's ---- */
static HosPointer pointer = HOS_POINTER_INIT;
static int ptr_in;
static uint32_t ptr_held;
static int menu_open;   /* window-thread only */
static void *window;
/* SDL window operations run on the main thread. One game frame requests the reveal. */
static int launcher_window;
void hos_display_first_frame(void) {
    int hidden = 1;
    if (__atomic_load_n(&launcher_window, __ATOMIC_RELAXED) == hidden)
        __atomic_compare_exchange_n(&launcher_window, &hidden, 2, 0, __ATOMIC_RELEASE, __ATOMIC_RELAXED);
}
int hos_mouse_pointer(MkwVkPointer *out) { return hos_pointer_take(&pointer, out); }

/* (claysong, tests) the control bridge's pointer (hos_display_pointer): while on, its point and buttons stand for the real
   mouse's in every sample, so a click lands where the test put it whatever the real cursor does; off again with its leave */
static volatile int bridge_ptr_on;
static volatile int32_t bridge_ptr_x, bridge_ptr_y;
static volatile uint32_t bridge_ptr_held;

/* (a variable with a value: a wrapper that exports a name and sets it to nothing is a placeholder, not evidence) */
static int hos_env_set(const char *name) {
    const char *v = getenv(name);
    return v && *v;
}

/* SDL's window/mouse queries belong on the main thread, never on the renderer's pointer callback. */
static void pointer_publish_at(float x, float y, uint32_t pressed, int wheel) {
    int ww = 0, wh = 0, pw = 0, ph = 0;
    hos_sdl_window_size(window, &ww, &wh);
    hos_sdl_pixel_size(window, &pw, &ph);
    MkwVkPointer sample = {0};
    sample.width = pw, sample.height = ph;
    const double px = ww > 0 ? floor((double)x * pw / ww) : 0;
    const double py = wh > 0 ? floor((double)y * ph / wh) : 0;
    const int valid = ww > 0 && wh > 0 && isfinite(px) && isfinite(py) &&
                      px >= INT32_MIN && px <= INT32_MAX && py >= INT32_MIN && py <= INT32_MAX;
    if (valid) sample.x = (int32_t)px, sample.y = (int32_t)py;
    sample.held = ptr_held, sample.pressed = pressed, sample.wheel = wheel;
    if (__atomic_load_n(&bridge_ptr_on, __ATOMIC_ACQUIRE)) {   /* (the bridge's point and buttons; the window's size still) */
        sample.x = __atomic_load_n(&bridge_ptr_x, __ATOMIC_RELAXED), sample.y = __atomic_load_n(&bridge_ptr_y, __ATOMIC_RELAXED);
        sample.held = __atomic_load_n(&bridge_ptr_held, __ATOMIC_RELAXED), sample.pressed = 0;
        hos_pointer_publish(&pointer, sample, pw > 0 && ph > 0 && !mouse_captured);
        return;
    }
    hos_pointer_publish(&pointer, sample, valid && ptr_in && !mouse_captured && hos_posix_window[0]);
}
static void pointer_update(uint32_t pressed, int wheel) {
    float x = 0, y = 0;
    hos_sdl_mouse_position(&x, &y);
    pointer_publish_at(x, y, pressed, wheel);
}
static uint32_t sdl_button_bit(int b) { return b == 1 ? HOS_MOUSE_LEFT : b == 3 ? HOS_MOUSE_RIGHT : b == 2 ? HOS_MOUSE_MIDDLE : 0; }

/* ---- (claysong) the cursor over the window, as host/display.c's on Windows (gm_cursor_shown): shown until the pads or the keys
   are used (nn_hid.c: hos_player_input_ns), and again once the mouse is (moved, or a button pressed). Before, it was hidden
   only while the mouse was captured, so a player on a controller had it in the middle of the picture. While it is hidden a
   move of up to 4 units (SDL's window units) does not bring it back, nor does the first move after
   the window changed size (SDL can report the cursor at rest at its new point in the window: F11). The Insert menu shows it, for
   its clicks; a move under it counts as the mouse used. Without the focus it is shown. The capture's relative mode hides it on
   its own. Window thread only ---- */
int64_t hos_player_input_ns(void);
static int gm_shown = 1, gm_rebase = 1, cursor_hidden;
static float gm_mx, gm_my;
static int64_t gm_mouse_ns;
static void gm_mouse_init(void) { hos_sdl_mouse_position(&gm_mx, &gm_my); gm_rebase = 0; }
static void gm_mouse_used(void) { gm_mouse_ns = hos_now_ns(), gm_shown = 1; }
static int gm_cursor_shown(void) {
    if (gm_shown && hos_player_input_ns() > gm_mouse_ns) gm_shown = 0;
    return gm_shown;
}
/* a move to (x, y): from the last point a move counted at, any other point while shown, more than 4 units away while hidden */
static void gm_mouse_moved(float x, float y) {
    if (gm_rebase) {
        gm_rebase = 0, gm_mx = x, gm_my = y;
        return;
    }
    const float slack = gm_cursor_shown() ? 0.0f : 4.0f;
    if (fabsf(x - gm_mx) <= slack && fabsf(y - gm_my) <= slack) return;
    gm_mx = x, gm_my = y;
    gm_mouse_used();
}
/* (claysong, MkwVkHost.cursor, version 88) the cursor's shape UI asks for over what is under the pointer (gpu/vk/ui_draw.h's
   MKW_UI_CURSOR_*): the presenting thread keeps it here when it changes, this thread sets it at its next turn; the arrow while
   the cursor is hidden or the mouse captured, the shape back with the cursor */
static volatile int cursor_wanted;
static int cursor_shape_set;
void hos_display_cursor(uint32_t shape) { __atomic_store_n(&cursor_wanted, (int)shape, __ATOMIC_RELEASE); }
static void cursor_apply(void) {
    const int hide = !menu_open && hos_posix_window[0] && !gm_cursor_shown();
    if (hide != cursor_hidden) cursor_hidden = hide, hos_sdl_cursor(!hide);
    const int shape = hide || mouse_captured ? 0 : __atomic_load_n(&cursor_wanted, __ATOMIC_ACQUIRE);
    if (shape != cursor_shape_set) cursor_shape_set = shape, hos_sdl_cursor_shape(shape);
}

/* ---- keys: SDL's scancodes (USB HID usages) as Windows' virtual keys ---- */
static int scancode_vk(int sc) {   /* 0: none */
    if (sc >= 4 && sc <= 29) return 'A' + sc - 4;
    if (sc >= 30 && sc <= 38) return '1' + sc - 30;
    if (sc >= 58 && sc <= 69) return VK_F1 + sc - 58;
    if (sc >= 89 && sc <= 97) return VK_NUMPAD0 + 1 + sc - 89;
    switch (sc) {
    case 39: return '0';
    case 40: case 88: return VK_RETURN;   /* (and the keypad's Enter) */
    case 41: return VK_ESCAPE;
    case 42: return VK_BACK;
    case 43: return VK_TAB;
    case 44: return VK_SPACE;
    case 45: return VK_OEM_MINUS;
    case 46: return VK_OEM_PLUS;
    case 47: return VK_OEM_4;   /* ([, then ] \ ; ' ` , . / below, by the US layout's places) */
    case 48: return VK_OEM_6;
    case 49: return VK_OEM_5;
    case 51: return VK_OEM_1;
    case 52: return VK_OEM_7;
    case 53: return VK_OEM_3;
    case 54: return VK_OEM_COMMA;
    case 55: return VK_OEM_PERIOD;
    case 56: return VK_OEM_2;
    case 57: return VK_CAPITAL;
    case 72: return VK_PAUSE;
    case 73: return VK_INSERT;
    case 74: return VK_HOME;
    case 75: return VK_PRIOR;
    case 76: return VK_DELETE;
    case 77: return VK_END;
    case 78: return VK_NEXT;
    case 79: return VK_RIGHT;
    case 80: return VK_LEFT;
    case 81: return VK_DOWN;
    case 82: return VK_UP;
    case 84: return VK_DIVIDE;
    case 85: return VK_MULTIPLY;
    case 86: return VK_SUBTRACT;
    case 87: return VK_ADD;
    case 98: return VK_NUMPAD0;
    case 99: return VK_DECIMAL;
    case 224: return VK_LCONTROL;
    case 225: return VK_LSHIFT;
    case 226: return VK_LMENU;
    case 228: return VK_RCONTROL;
    case 229: return VK_RSHIFT;
    case 230: return VK_RMENU;
    default: return 0;
    }
}
/* The UI's keys (Esc, Enter, Tab, Backspace, Delete, the arrows) by the key the layout and the system's remaps make of the
   press (SDL's keycode: Caps Lock remapped to Esc, XKB's caps:escape, is Esc), every other key by its place (its
   scancode, as the game's controls and the saved bindings are) */
static int ui_key_vk(int keycode, int scancode) {
    switch (keycode) {
    case 0x1B: return VK_ESCAPE;
    case 0x0D: case 0x40000058: return VK_RETURN;   /* (SDLK_RETURN, SDLK_KP_ENTER) */
    case 0x09: return VK_TAB;
    case 0x08: return VK_BACK;
    case 0x7F: return VK_DELETE;
    case 0x4000004F: return VK_RIGHT;
    case 0x40000050: return VK_LEFT;
    case 0x40000051: return VK_DOWN;
    case 0x40000052: return VK_UP;
    default: break;
    }
    const int vk = scancode_vk(scancode);
    /* (a key whose place is a UI key but which the layout made something else: not that UI key) */
    switch (vk) {
    case VK_ESCAPE: case VK_RETURN: case VK_TAB: case VK_BACK: case VK_DELETE:
    case VK_RIGHT: case VK_LEFT: case VK_DOWN: case VK_UP:
        return keycode ? 0 : vk;
    default: return vk;
    }
}
/* (claysong) a key the control bridge pushed is held for kBridgeHoldMs from its press (hos_display_push_key): its down
   and up arrive in one batch, so SDL's state never shows it, and what reads held keys (a mod's action key, claysong/input,
   game_host.c hos_key_down) would never see it. Its press still goes to the renderer's queue as the bridge's (key_press).
   Held whether or not the window has the focus, as the bridge's presses count (a test's windowed run) */
enum { kBridgeHoldMs = 150 };
static volatile LONG bridge_until[256];   /* (GetTickCount() at the hold's end, 0 none; written on the bridge's thread) */
static void keys_update(void) {
    int n = 0;
    const uint8_t *k = hos_sdl_keys(&n);
    uint8_t v[256];
    memset(v, 0, sizeof v);
    if (k && hos_posix_window[0]) {
        for (int sc = 0; sc < n; sc++) {
            const int vk = k[sc] ? scancode_vk(sc) : 0;
            if (vk) v[vk] = 1;
        }
        v[VK_CONTROL] = v[VK_LCONTROL] || v[VK_RCONTROL];
        v[VK_SHIFT] = v[VK_LSHIFT] || v[VK_RSHIFT];
        v[VK_MENU] = v[VK_LMENU] || v[VK_RMENU];
        const uint32_t b = hos_sdl_mouse_buttons();
        v[VK_LBUTTON] = (b & 1) != 0, v[VK_MBUTTON] = (b & 2) != 0, v[VK_RBUTTON] = (b & 4) != 0;
    }
    const DWORD now = GetTickCount();
    int bridge = 0;
    for (int i = 1; i < 256; i++) {
        LONG until = __atomic_load_n(&bridge_until[i], __ATOMIC_ACQUIRE);
        if (!until) continue;
        if ((LONG)(until - (LONG)now) > 0) v[i] = 1, bridge = 1;
        else __atomic_compare_exchange_n(&bridge_until[i], &until, 0, 0, __ATOMIC_ACQ_REL, __ATOMIC_RELAXED);   /* (unless pushed again) */
    }
    v[VK_CONTROL] |= v[VK_LCONTROL] || v[VK_RCONTROL];
    v[VK_SHIFT] |= v[VK_LSHIFT] || v[VK_RSHIFT];
    for (int i = 0; i < 256; i++) hos_posix_keys[i] = v[i];
    __atomic_store_n(&hos_posix_bridge_held, bridge, __ATOMIC_RELEASE);
}
/* a key pressed, for the renderer's single presses (host/rx_backend.c hos_vk_note_key_press, MkwVkHost.take_key_press),
   as Windows' WM_KEYDOWN notes them (host/display.c): not a held key's repeats; Shift and Ctrl as VK_SHIFT and
   VK_CONTROL; nothing with Alt (Windows sends those as WM_SYSKEYDOWN: Alt+Enter is fullscreen, not Enter). A key the
   control bridge pushed (e->bridge, hos_display_push_key) is noted as the bridge's: the menu takes it unfocused too */
static void key_press(const HosSdlEvent *e) {
    int vk = ui_key_vk(e->key, e->scancode);
    if (e->repeat || (e->mod & 0x300) || vk == VK_LMENU || vk == VK_RMENU) return;
    if (vk == VK_LSHIFT || vk == VK_RSHIFT) vk = VK_SHIFT;
    if (vk == VK_LCONTROL || vk == VK_RCONTROL) vk = VK_CONTROL;
    if (vk && e->bridge) hos_log("input: the control bridge pressed key 0x%02x", vk);   /* (tests only: why a press went) */
    if (vk && e->bridge) hos_vk_note_bridge_key_press((unsigned)vk);
    else if (vk) hos_vk_note_key_press((unsigned)vk);
}

/* ---- (claysong) typed text, for the Insert menu's text field that has the keyboard (MkwVkHost.take_text): SDL's text input on
   only while one has it (hos_text_focus), so no input method opens over the game; its editing keys, repeats too; paste ---- */
static volatile int paste_asked;
void hos_display_paste(void) { __atomic_store_n(&paste_asked, 1, __ATOMIC_RELEASE); }   /* (the menu's Paste: on this thread) */
/* (claysong, UI's text fields: rx_backend.c's version 66) the input method's windows by the caret, and the clipboard written,
   both done on this thread at its next turn */
static volatile int text_area_asked, clipboard_asked;
void hos_display_text_area(void) { __atomic_store_n(&text_area_asked, 1, __ATOMIC_RELEASE); }
void hos_display_clipboard(void) { __atomic_store_n(&clipboard_asked, 1, __ATOMIC_RELEASE); }
int hos_text_area(float out[4]);
char *hos_clipboard_take(void);
void hos_text_compose(const char *utf8, int caret_chars);
static void paste_clipboard(void) {   /* (the clipboard's first line, as typed) */
    char *t = hos_sdl_clipboard();
    hos_text_put_utf8(t, 1);
    hos_sdl_free(t);
}
static void text_key(const HosSdlEvent *e) {
    int hos_keyboard_counts(int key);
    static const struct { int scancode, vk; } keys[] = {{80, VK_LEFT}, {79, VK_RIGHT}, {74, VK_HOME}, {77, VK_END}, {42, VK_BACK},
                                                       {76, VK_DELETE}, {40, VK_RETURN}, {88, VK_RETURN}, {41, VK_ESCAPE}};
    if ((e->key == 'v' && (e->mod & 0xC0)) || (e->scancode == 73 && (e->mod & 3))) {   /* (Ctrl+V, Shift+Insert) */
        if (!e->repeat && hos_keyboard_counts(0)) paste_clipboard();
        return;
    }
    if ((e->key == 'a' || e->key == 'c' || e->key == 'x') && (e->mod & 0xC0) && !(e->mod & 0x300)) {   /* (UI's select all, copy, cut) */
        if (!e->repeat) hos_text_put(HOS_TEXT_KEY | (uint32_t)(e->key - 'a' + 'A'));
        return;
    }
    const int vk = ui_key_vk(e->key, e->scancode);   /* (by the layout's key: a remapped Esc is Esc) */
    for (size_t i = 0; i < sizeof keys / sizeof keys[0] && !(e->mod & 0x300); i++)   /* (not with Alt: Alt+Enter is fullscreen) */
        if (vk == keys[i].vk) {
            hos_text_put(HOS_TEXT_KEY | (uint32_t)keys[i].vk);
            break;
        }
}

/* ---- the window ---- */
static volatile int renderer;   /* the renderer presents into the window */
int rx_start_failure_claim(void);   /* rx_backend.c: coordinate with every close path */
static HANDLE renderer_up;   /* (set once rx_start has returned, ready or not: hos_renderer_wait) */
static int fullscreen;
/* (claysong) the control bridge's key command (host/control.c, a test's keyboard): the key pressed then let go, on SDL's
   event queue as the keyboard's own, so it comes through the window's loop below; 0 with no window (HOS_HEADLESS) */
int hos_display_push_key(int scancode) {
    if (!__atomic_load_n(&window, __ATOMIC_ACQUIRE) || scancode <= 0 || scancode > 255) return 0;
    const int vk = scancode_vk(scancode);
    if (vk) {   /* (held a moment, for what reads held keys: keys_update) */
        LONG until = (LONG)(GetTickCount() + kBridgeHoldMs);
        __atomic_store_n(&bridge_until[vk], until ? until : 1, __ATOMIC_RELEASE);
    }
    return hos_sdl_push_key(scancode, 1) && hos_sdl_push_key(scancode, 0);
}
/* (claysong) the control bridge's pointer command (host/control.c, a test's mouse): action 0 moves it to x, y (the window's
   pixels, the swapchain's as a rule: MkwVkPointer), 1 presses button there (HOS_MOUSE_* bits), 2 lets it go, 3 gives the
   mouse back to the real one. Published at once, as the window's own samples are, whether or not the window has the focus
   (as the bridge's keys count); not while the game has the mouse captured. 0 with no window (HOS_HEADLESS) or no size yet */
int hos_display_pointer(int action, int x, int y, uint32_t button) {
    if (!__atomic_load_n(&window, __ATOMIC_ACQUIRE) || action < 0 || action > 3) return 0;
    if (action == 3) {
        __atomic_store_n(&bridge_ptr_on, 0, __ATOMIC_RELEASE);
        __atomic_store_n(&bridge_ptr_held, 0, __ATOMIC_RELAXED);
        hos_pointer_reset(&pointer);   /* (the real mouse's next sample sets it again) */
        return 1;
    }
    MkwVkPointer sample = {0};
    hos_pointer_size(&pointer, &sample.width, &sample.height);
    if (sample.width <= 0 || sample.height <= 0) return 0;
    uint32_t held = __atomic_load_n(&bridge_ptr_held, __ATOMIC_RELAXED);
    button &= HOS_MOUSE_LEFT | HOS_MOUSE_RIGHT | HOS_MOUSE_MIDDLE;
    if (action == 1) held |= button, sample.pressed = button;
    if (action == 2) held &= ~button;
    __atomic_store_n(&bridge_ptr_held, held, __ATOMIC_RELAXED);
    __atomic_store_n(&bridge_ptr_x, x, __ATOMIC_RELAXED);
    __atomic_store_n(&bridge_ptr_y, y, __ATOMIC_RELAXED);
    __atomic_store_n(&bridge_ptr_on, 1, __ATOMIC_RELEASE);
    sample.x = x, sample.y = y, sample.held = held;
    hos_pointer_publish(&pointer, sample, !mouse_captured);
    return 1;
}
static MkwVkMonitor window_monitors[HOS_MONITOR_MAX];
static uint32_t window_monitor_tokens[HOS_MONITOR_MAX];
static int window_monitor_count;
static void refresh_monitors(void) {
    window_monitor_count=hos_sdl_monitor_list(window,window_monitors,window_monitor_tokens,HOS_MONITOR_MAX);
    hos_monitor_publish(window_monitors,window_monitor_count,window!=NULL);
}
/* On Linux the SDL/main thread publishes the snapshot before starting the game's thread. */
void hos_monitor_prepare(void) {}

static int create_surface(void *w, void *instance, void *surface) { return hos_sdl_vulkan_surface(w, instance, surface); }
static void drawable_size(void *w, int *width, int *height) {
    (void)w;
    hos_pointer_size(&pointer, width, height);
}
/* (SDL's display calls belong on this thread: the loop asks every second, the renderer reads what it found) */
static volatile int refresh_now;
static int refresh_mhz(void *w) { (void)w; return __atomic_load_n(&refresh_now, __ATOMIC_RELAXED); }
/* (the desktop's size in pixels, read on this thread once the window is made: the Quality preset Auto (this PC)) */
static volatile int desktop_w, desktop_h;
static void desktop_size(void *w, int *width, int *height) {
    (void)w;
    *width = __atomic_load_n(&desktop_w, __ATOMIC_RELAXED), *height = __atomic_load_n(&desktop_h, __ATOMIC_RELAXED);
}
static MkwVkWindow vk_window = {MKWVK_WINDOW_VERSION, create_surface, drawable_size, NULL, refresh_mhz, desktop_size};

/* Esc let the captured mouse go just before it opened the Insert menu (Menu shortcut "Insert, F1 or Esc"):
   the capture that comes back when the menu closes. Spent by the next capture or menu */
static int esc_had_capture;
static void mouse_capture(int on) {
    if (on && HOS_SETTING(mouse_camera, 0) == 2) return;   /* (Mouse camera Off: the mouse plays no part) */
    if (on == (int)mouse_captured) return;
    mouse_captured = on;
    InterlockedExchange(&mouse_dx, 0);
    InterlockedExchange(&mouse_dy, 0);
    if (on) esc_had_capture = 0;
    hos_sdl_relative_mouse(window, on);
}
static void set_fullscreen(int on) {
    static int failed_logged;
    char wanted[512]; hos_monitor_wanted(wanted);
    int pick=hos_monitor_find(window_monitors,window_monitor_count,wanted);
    uint32_t token=pick>=0?window_monitor_tokens[pick]:UINT32_MAX;
    if (on==fullscreen && (!on || token==UINT32_MAX || token==hos_sdl_window_display(window))) return;
    if (!hos_sdl_fullscreen_target(window,on,token)) {
        if (!failed_logged) hos_log("display: fullscreen monitor request failed: %s",hos_sdl_error());
        failed_logged=1;
        return;
    }
    failed_logged=0;
    fullscreen=hos_sdl_is_fullscreen(window); hos_posix_window[3]=fullscreen;
    refresh_monitors();
    hos_log("display: %s", fullscreen ? "fullscreen (F11 for a window)" : "windowed");
}

static DWORD WINAPI renderer_main(void *p) {
    (void)p;
    const int ok = rx_start(&vk_window);
    if (!ok) {   /* (claysong) the game ends at once: behind a black window it played on with its sound until the player closed
                    it, and only then did the window after it say why. That window (the builder's: builder/crates/crash/src/facts.rs)
                    reads this line */
        if (!rx_start_failure_claim()) return 0;
        hos_log("display: the renderer did not start: the game ends, and the window after it says why");
        hos_log_flush();
        void hos_crash_clean_end(void);
        hos_crash_clean_end();
        ExitProcess(1);
    }
    renderer = ok;
    if (ok) {   /* (a size change while it started) */
        int w = 0, h = 0;
        hos_pointer_size(&pointer, &w, &h);
        if (w > 0 && h > 0) rx_resize(w, h);
    }
    SetEvent(renderer_up);
    return 0;
}

/* (claysong) host/display.c's: the game's first work for the GPU waits for the renderer (nvn_native.c), so nothing it submits while
   the shaders are prepared is lost. Without a window the renderer starts on the game's own thread, before this is asked */
void hos_renderer_wait(void) {
    if (env_on("HOS_NO_RENDERER_WAIT")) return;
    if (renderer_up) WaitForSingleObject(renderer_up, INFINITE);
}

static volatile int start_asked;
static volatile int fullscreen_asked = -1;   /* (the Insert menu's row, from the renderer's thread: applied on this one) */
static volatile int menu_asked = -1;         /* (the Insert menu opened or closed, likewise) */
static volatile int restart_asked;           /* (the Insert menu's Restart now: the window closes as by the player) */
static volatile int close_asked;             /* (the Insert menu's Quit: likewise, without the relaunch) */

/* PostMessageA to the window (host/posix/win32_posix.c): WM_APP + 7, the Insert menu's Fullscreen row, WM_APP + 8 the
   menu opened or closed, WM_APP + 9 its Restart now, WM_CLOSE its Quit
   (host/display.c's) */
__attribute__((visibility("default"))) void hos_posix_post_message(uint32_t msg, uintptr_t wp, intptr_t lp) {
    if (msg == WM_APP + 7) __atomic_store_n(&fullscreen_asked, wp ? 1 : 0, __ATOMIC_RELEASE);
    if (msg == WM_APP + 8) {
        /* Keep the opening reason in the same atomic as the requested state. */
        __atomic_store_n(&menu_asked, !wp ? 0 : 1 + (lp != 0), __ATOMIC_RELEASE);
    }
    if (msg == WM_APP + 9) __atomic_store_n(&restart_asked, 1, __ATOMIC_RELEASE);
    if (msg == WM_CLOSE) __atomic_store_n(&close_asked, 1, __ATOMIC_RELEASE);
}
/* the menu opened: the mouse let go (its capture kept for later); closed: the capture back, if the window still has the focus */
static int captured_before_menu;
static void menu_mouse(int request) {
    const int open = request != 0;
    if (open == menu_open) return;
    menu_open = open;
    if (open) {
        hos_input_clear_toggles();
        captured_before_menu = (int)mouse_captured || (request == 2 && esc_had_capture);   /* (opened by Esc, which let it go) */
        esc_had_capture = 0;
        mouse_capture(0);
        hos_pointer_reset(&pointer);
        pointer_update(0, 0);
    } else {
        if (captured_before_menu && hos_posix_window[0]) mouse_capture(1);
        captured_before_menu = 0;
    }
}
static int sdl_ready;
int hos_display_owns_sdl(void) { return sdl_ready; }   /* (controllers stay on this thread while it runs SDL) */

/* main(), before the game: SDL's video on this, the main, thread; the screen's size for GetSystemMetrics.
   Returns 1 when ready, 0 for explicit headless, -1 for startup failure. */
static const char *window_title(const char *fallback) {
    const char *e = getenv("HOS_WINDOW_TITLE");
    return (e && e[0]) ? e : fallback;
}

int hos_display_init(void) {
    if (env_on("HOS_HEADLESS")) return 0;
    if (!hos_sdl_load()) {
        hos_log("display: no SDL: no window");
        fprintf(stderr, "display: no SDL: no window\n");
        return -1;
    }
    const char *env_class = getenv("HOS_WM_CLASS");
    const char *app_id = (env_class && env_class[0]) ? env_class : HOS_APP_ID;
    hos_sdl_identity(window_title("Claysong"), app_id);
    hos_sdl_hint("SDL_VIDEO_X11_NET_WM_BYPASS_COMPOSITOR", "0");
    hos_sdl_hint("SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS", "1");
    /* (bundled SDL tries x11 before wayland. NVIDIA's X11 surface has no mailbox, and an immediate
       present then drops vblank for every output. Wayland has mailbox. SDL_VIDEODRIVER (SDL3: SDL_VIDEO_DRIVER) still wins.
       Under gamescope (XDG_CURRENT_DESKTOP names it: Steam Deck game mode) SDL keeps its own order.) */
    const char* desktop = getenv("XDG_CURRENT_DESKTOP");
    const int gamescope = desktop && strstr(desktop, "gamescope");
    /* (started by Steam on a Steam Deck's desktop session, ask for an X11 window first. Steam is an X11 client and
       does not follow the focus of a native Wayland window, so it keeps the desktop layout bound to the controller and
       the player's presses arrive as the desktop's keys (a controller button opening the in-game menu, L2 sending
       Escape). Given an X11 window it follows the focus and hands the controller to the game, as it does in Game
       Mode. Only the Deck: elsewhere the cost of leaving Wayland's mailbox present is unmeasured, so those desktops
       keep Wayland, and a session without XWayland falls back to it, keeping Steam's desktop layout, its own bug) */
    /* (a variable Steam sets is evidence; one set to nothing is a wrapper's placeholder, not a launch: see hos_env_set) */
    const int steam_launch = hos_env_set("SteamGameId") || hos_env_set("SteamAppId") ||
                             hos_env_set("STEAM_COMPAT_CLIENT_INSTALL_PATH");
    const char* order = hos_sdl_video_order(steam_launch, gamescope, hos_sdl_is_deck());
    if (!hos_env_set("SDL_VIDEODRIVER") && !hos_env_set("SDL_VIDEO_DRIVER") && order)
        hos_sdl_hint(hos_sdl_load() == 3 ? "SDL_VIDEO_DRIVER" : "SDL_VIDEODRIVER", order);
    /* (SDL2 on Wayland: libdecor from the start. SDL2 2.32 asks for the compositor's decorations before the window's first
       configure, and a compositor that answers "the client draws them" (COSMIC) has it unmap and map the window again
       with libdecor inside that wait, which then waits forever on a field the switch cleared: no window, no renderer.
       libdecor takes the compositor's decorations itself where they are offered; with no libdecor SDL keeps
       its own. SDL3 waits on the window's state and is left alone; SDL_VIDEO_WAYLAND_PREFER_LIBDECOR still wins) */
    if (hos_sdl_load() == 2) hos_sdl_hint("SDL_VIDEO_WAYLAND_PREFER_LIBDECOR", "1");
    if (!hos_sdl_init(HOS_SDL_VIDEO | HOS_SDL_EVENTS)) {
        hos_log("display: SDL_Init: %s: no window", hos_sdl_error());
        fprintf(stderr, "display: SDL_Init: %s: no window\n", hos_sdl_error());
        return -1;
    }
    int w = 0, h = 0;
    if (hos_sdl_desktop_size(&w, &h)) hos_posix_window[1] = w, hos_posix_window[2] = h;
    refresh_monitors();
    /* (the screen's shape before the game's settings are first read, here on the main thread before the game's: an older
       file's Aspect ratio migrates to it, longshot-game options_store.rs migrate's version 6. The current or main
       monitor's, since the saved fullscreen monitor is itself a setting; hos_main.c sets it the same way on Windows) */
    {
        extern float hos_screen_ratio;
        int mw = w, mh = h;
        (void)hos_monitor_main_size(&mw, &mh);
        if (mh > 0) hos_screen_ratio = (float)mw / (float)mh;
    }
    hos_monitor_load();
    if (hos_monitor_screen_size(&w,&h)) hos_posix_window[1]=w,hos_posix_window[2]=h;
    sdl_ready = 1;
    return 1;
}

/* the game's thread, when NVN is up (hos_main.c): the window is made on the main thread, which waits for this */
void hos_display_start(void) {
    if (env_on("HOS_HEADLESS") || !sdl_ready) {   /* no window: the renderer still draws, offscreen (screenshots) */
        rx_start(NULL);
        return;
    }
    renderer_up = CreateEventA(NULL, TRUE, FALSE, NULL);
    __atomic_store_n(&start_asked, 1, __ATOMIC_RELEASE);
}

/* the main thread with no window (HOS_HEADLESS), until the game's thread ends: the Insert menu's Restart now and Quit
   (WM_APP + 9, WM_CLOSE) still end the run as a window's do, so a scripted run can press them */
void hos_display_wait_windowless(HANDLE game) {
    while (WaitForSingleObject(game, 50) != WAIT_OBJECT_0) {
        if (__atomic_load_n(&restart_asked, __ATOMIC_ACQUIRE)) hos_restart_ask();
        if (__atomic_load_n(&restart_asked, __ATOMIC_ACQUIRE) || __atomic_load_n(&close_asked, __ATOMIC_ACQUIRE)) {
            rx_close_asked();
            hos_window_closed_exit();
        }
    }
}

/* the main thread's loop, until the process ends: the window once asked for, then its events */
void hos_display_loop(void) {
    if (!sdl_ready) {
        for (;;) Sleep(1000);
    }
    HosSdlEvent e;
    while (!__atomic_load_n(&start_asked, __ATOMIC_ACQUIRE)) hos_sdl_wait_event(&e, 10);   /* (nothing to show yet) */
    extern float hos_aspect_ratio;
    /* (the picture's shape when Monitor's shape set one, wider or narrower than 16:9: 960 x 720 for 4:3, 1720 x 720 for 21:9) */
    int win_w = hos_aspect_ratio > 0.0f ? (int)(720 * hos_aspect_ratio + 0.5f) : 1280, win_h = 720;
    if (getenv("HOS_WINDOW_SIZE")) {
        int w = 0, h = 0;
        if (sscanf(getenv("HOS_WINDOW_SIZE"), "%dx%d", &w, &h) == 2 && w >= 64 && h >= 64) win_w = w, win_h = h;
    }
    const int managed = launcher_startup();
    window = hos_sdl_window(window_title(hos_game_title(HOS_GAME_TITLE)), win_w, win_h, managed);   /* (the game's own name: host/hos_paths.h) */
    if (!window) {
        hos_log("display: SDL_CreateWindow: %s: no window", hos_sdl_error());
        fprintf(stderr, "display: SDL_CreateWindow: %s: no window\n", hos_sdl_error());
        hos_log_flush();
        void hos_crash_clean_end(void);
        hos_crash_clean_end();
        ExitProcess(1);
    }
    vk_window.window = window;
    __atomic_store_n(&hos_posix_window[0], 1, __ATOMIC_RELEASE);
    {   /* the window's icon: claysong.png in the game folder (longshot-builder puts the compact mark there),
           for X11 and the compositors that take one from the window; the others find it through the menu entry. (The folder, not
           the exe's: the game was bin/claysong in an older packaged builder's folder, and the icon was looked for in bin/) */
        char png[MAX_PATH];
        DWORD n = hos_game_path_a(png, MAX_PATH);
        while (n && png[n - 1] != '/') n--;
        snprintf(png + n, sizeof png - n, "%s", hos_organized_build() ? "data/claysong.png" : "claysong.png");
        hos_sdl_icon(window, png);
    }
    refresh_monitors();
    if (!managed && hos_monitor_start_fullscreen()) set_fullscreen(1);
    __atomic_store_n(&refresh_now, hos_sdl_refresh_mhz(window), __ATOMIC_RELAXED);
    {   /* (the desktop's size, before the renderer starts: the Quality preset Auto (this PC) reads it once, desktop_size) */
        int dw, dh;
        if (hos_monitor_screen_size(&dw, &dh))
            __atomic_store_n(&desktop_w, dw, __ATOMIC_RELAXED), __atomic_store_n(&desktop_h, dh, __ATOMIC_RELAXED);
    }
    gm_mouse_init();   /* establish the point before the first motion, even if the pads are used first */
    pointer_update(0, 0);
    __atomic_store_n(&launcher_window, managed, __ATOMIC_RELAXED);
    CloseHandle(CreateThread(NULL, 0, renderer_main, NULL, 0, NULL));
    DWORD refresh_asked = GetTickCount();
    int text_on = 0;
    hos_sdl_text_input(window, 0);   /* (SDL2 starts with it on: off until a text field of the menu has the keyboard) */
    for (;;) {
        if (__atomic_load_n(&launcher_window, __ATOMIC_ACQUIRE) == 2) {
            __atomic_store_n(&launcher_window, 0, __ATOMIC_RELAXED);
            if (!hos_sdl_show_window(window)) {
                hos_log("display: SDL_ShowWindow: %s", hos_sdl_error());
                hos_log_flush();
                void hos_crash_clean_end(void);
                hos_crash_clean_end();
                ExitProcess(1);
            }
            if (hos_monitor_start_fullscreen()) set_fullscreen(1);
            launcher_game_ready();
        }
        hos_sdl_pads_pump();
        if (GetTickCount() - refresh_asked >= 1000) {   /* (the window may have moved to another display) */
            refresh_asked = GetTickCount();
            fullscreen=hos_sdl_is_fullscreen(window); hos_posix_window[3]=fullscreen;
            refresh_monitors();
            if (fullscreen) set_fullscreen(1);
            int dw,dh;
            if (hos_monitor_screen_size(&dw,&dh)) {
                __atomic_store_n(&desktop_w,dw,__ATOMIC_RELAXED);
                __atomic_store_n(&desktop_h,dh,__ATOMIC_RELAXED);
                hos_posix_window[1]=dw; hos_posix_window[2]=dh;
            }
            __atomic_store_n(&refresh_now, hos_sdl_refresh_mhz(window), __ATOMIC_RELAXED);
        }
        { /* Renderer requests are resolved/applied here, never on the renderer's thread. */
            static char last_wanted[512];
            char wanted[512]; hos_monitor_wanted(wanted);
            if (strcmp(wanted,last_wanted)) {
                strcpy(last_wanted,wanted); refresh_monitors();
                if (fullscreen) set_fullscreen(1);
            }
        }
        if (hos_sdl_wait_event(&e, 4)) {
            do {
                switch (e.type) {
                case HOS_SDL_EV_QUIT:
                case HOS_SDL_EV_CLOSE:
                    rx_close_asked();
                    hos_window_closed_exit();
                case HOS_SDL_EV_RESIZED:
                    gm_rebase = 1;
                    pointer_update(0, 0);   /* publish pixels before waking the renderer's size consumer */
                    if (renderer) {
                        int w = 0, h = 0;
                        hos_pointer_size(&pointer, &w, &h);
                        rx_resize(w, h);
                    }
                    break;
                case HOS_SDL_EV_FOCUS_GAINED:
                    __atomic_store_n(&hos_posix_window[0], 1, __ATOMIC_RELEASE);   /* (read on the game's thread) */
                    hos_background_focus_changed();   /* (Pause in background: a held game goes on at once) */
                    break;
                case HOS_SDL_EV_FOCUS_LOST:
                    hos_input_clear_toggles();
                    __atomic_store_n(&hos_posix_window[0], 0, __ATOMIC_RELEASE);
                    hos_background_focus_changed();
                    esc_had_capture = 0;
                    mouse_capture(0);
                    ptr_in = 0, ptr_held = 0;
                    break;
                case HOS_SDL_EV_MOUSE_LEAVE:
                    /* (Wayland: turning the relative mode on sends a leave in the same millisecond (Mutter), and
                       releasing here dropped the capture before the first motion: the mouse turned nothing and its
                       buttons did nothing. The capture goes with the window's focus, not with the pointer: Windows
                       releases on WM_KILLFOCUS alone, host/display.c.) */
                    ptr_in = 0;
                    break;
                case HOS_SDL_EV_MOUSE_ENTER:
                    ptr_in = 1;
                    break;
                case HOS_SDL_EV_KEY_DOWN: {
                    const int scancode = e.scancode, mod = e.mod;
                    {
                        /* (the shared keyboard policy: a press it drops is noted once, and Esc's capture release
                           waits for it: suppressed, nothing would open the menu to give the capture back) */
                        int hos_keyboard_counts(int key);
                        void hos_keyboard_note_dropped(void);
                        const int counts = hos_keyboard_counts(0);
                        if (!e.repeat && !counts) hos_keyboard_note_dropped();
                        if (ui_key_vk(e.key, scancode) == VK_ESCAPE && counts) {   /* Esc, a remapped one too (it may open the Insert menu: the capture comes back) */
                            if (!menu_open && mouse_captured) esc_had_capture = 1;
                            mouse_capture(0);
                        }
                    }
                    if (!e.repeat && ((scancode == 68 && !(mod & 0x0FC3)) || (scancode == 40 && (mod & 0x300)))) set_fullscreen(!fullscreen);   /* F11, Alt+Enter */
                    key_press(&e);
                    if (hos_text_focus()) text_key(&e);   /* (a text field of the Insert menu has the keyboard) */
                    break;
                }
                case HOS_SDL_EV_MOUSE_DOWN:
                    ptr_in = 1;
                    ptr_held |= sdl_button_bit(e.button);
                    gm_mouse_used();
                    if (menu_open) pointer_publish_at(e.x, e.y, sdl_button_bit(e.button), 0);   /* (the menu's click) */
                    else if (renderer && !mouse_captured) mouse_capture(1);
                    break;
                case HOS_SDL_EV_MOUSE_UP:
                    ptr_held &= ~sdl_button_bit(e.button);
                    break;
                case HOS_SDL_EV_MOUSE_WHEEL:
                    if (menu_open) pointer_update(0, (int)(e.wheel * 120));
                    break;
                case HOS_SDL_EV_MOUSE_MOTION:
                    if (!mouse_captured) ptr_in = 1, gm_mouse_moved(e.x, e.y);
                    if (mouse_captured) {   /* (SDL3's motion comes in fractions of a pixel: the remainders kept for the next) */
                        static float rx, ry;
                        rx += e.dx, ry += e.dy;
                        const LONG dx = (LONG)rx, dy = (LONG)ry;
                        rx -= (float)dx, ry -= (float)dy;
                        InterlockedExchangeAdd(&mouse_dx, dx);
                        InterlockedExchangeAdd(&mouse_dy, dy);
                    }
                    break;
                case HOS_SDL_EV_TEXT:
                    hos_text_put_utf8(e.text, 0);
                    hos_text_compose(NULL, -1);   /* (what was composed is typed: no composition left) */
                    break;
                case HOS_SDL_EV_EDIT:
                    hos_text_compose(e.text, e.edit_start);
                    break;
                }
                pointer_update(0, 0);
            } while (hos_sdl_poll_event(&e));
        }
        if (hos_text_focus() != text_on) hos_sdl_text_input(window, text_on = hos_text_focus());
        if (__atomic_exchange_n(&paste_asked, 0, __ATOMIC_ACQ_REL)) paste_clipboard();
        if (__atomic_exchange_n(&text_area_asked, 0, __ATOMIC_ACQ_REL)) {
            float r[4];
            if (hos_text_area(r)) hos_sdl_text_area(window, r);
        }
        if (__atomic_exchange_n(&clipboard_asked, 0, __ATOMIC_ACQ_REL)) {
            char *c = hos_clipboard_take();
            hos_sdl_set_clipboard(c);
            free(c);
        }
        const int asked = __atomic_exchange_n(&fullscreen_asked, -1, __ATOMIC_ACQ_REL);
        if (asked >= 0) set_fullscreen(asked);
        const int menu = __atomic_exchange_n(&menu_asked, -1, __ATOMIC_ACQ_REL);
        if (menu >= 0) menu_mouse(menu);
        if (__atomic_load_n(&restart_asked, __ATOMIC_ACQUIRE)) {
            hos_restart_ask();
            rx_close_asked();
            hos_window_closed_exit();
        }
        if (__atomic_load_n(&close_asked, __ATOMIC_ACQUIRE)) {
            rx_close_asked();
            hos_window_closed_exit();
        }
        pointer_update(0, 0);
        keys_update();
        cursor_apply();
    }
}
