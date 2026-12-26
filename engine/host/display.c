/* The game's window (Windows): the renderer's surface (the Vulkan back end, gpu/vk). The native NVN layer (nvn_native.c)
   presents the game's window textures into it (rx_nvn_present). The title bar carries live numbers.
   TOTKPort's hos/display.c, without its emulated-GPU fallback (the window buffer read from guest memory): MKW has
   no emulated GPU, so the renderer is the only way to a picture.
   HOS_HEADLESS=1: no window (scripted runs; the renderer draws offscreen). Closing the window ends the run.
   HOS_WINDOW_NOACTIVATE=1: the window opens behind the one in front (test runs do not take the keyboard).
   HOS_WINDOW_SIZE=<w>x<h>: the client area (default 1280x720 at 96 dpi). F11 or Alt+Enter: fullscreen.
   Mouse: a click in the window captures the mouse (hidden, kept in the window), Esc or leaving the window releases
   it (nn_hid.c reads its motion). While the Insert menu is open the mouse is free (the cursor shown, for the menu's
   clicks: hos_mouse_pointer) and the game gets none of it; the capture it had comes back when the menu closes. The same
   while one of the game's own menus is open (game-core's menus.rs: hos_mouse_game_menu each frame it runs), its clicks and
   wheel for that menu (hos_mouse_game_pointer). */
#include "hos.h"
void hos_input_clear_toggles(void);
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <imm.h>   /* (claysong: UI's text fields, the input method's composition; imm32.dll loaded when first needed) */
#include "hos_paths.h"   /* (hos_game_title: the game's own name, from its folder) */
#include "../gpu/render/rx.h"
void rx_close_asked(void);   /* host/rx_backend.c */
#include "../gpu/vk/vk_api.h"
#include "display_pointer.h"
#include "launcher_startup.h"
#include "fullscreen_monitor.h"
#include "fullscreen_style.h"
#ifndef CLAYSONG_ENV_H   /* (env_on: the switches' one rule) */
#include "../gpu/vk/compat/claysong_env.h"
#endif
#include "game_settings.h"   /* the game's settings snapshot */

void hos_restart_ask(void);        /* (host/hos_close.c) */
void hos_window_closed_exit(void);
int hos_text_focus(void);          /* (host/rx_backend.c: the Insert menu's text fields, MkwVkHost.take_text) */
void hos_text_put(uint32_t c);
#ifndef WM_DPICHANGED
#define WM_DPICHANGED 0x02E0
#endif

volatile LONG64 hos_present_count;   /* (nvn_native.c: the game's presents) */
static HWND hwnd;
static int renderer;   /* the renderer presents into the window */

/* (claysong) Pause in background (host/background_pause.c): the window minimised holds the game, and its focus changes
   wake a held game to look again */
#include "background_pause.h"
int hos_window_minimized(void) {
    HWND w = __atomic_load_n(&hwnd, __ATOMIC_RELAXED);
    return w && IsIconic(w);
}

/* mouse capture: raw motion accumulated here, taken by nn_hid.c */
static volatile LONG mouse_dx, mouse_dy;
static volatile LONG mouse_captured;
static int cursor_hidden;

int hos_mouse_take(int32_t *dx, int32_t *dy) {
    *dx = InterlockedExchange(&mouse_dx, 0);
    *dy = InterlockedExchange(&mouse_dy, 0);
    return mouse_captured;
}

/* (mouse_native.c) motion taken and not used, put back for the next taker (the player camera's) */
void hos_mouse_give_back(int32_t dx, int32_t dy) {
    InterlockedExchangeAdd(&mouse_dx, dx);
    InterlockedExchangeAdd(&mouse_dy, dy);
}

/* the free mouse, for the Insert menu (gpu/vk/vk_api.h MkwVkPointer): set on the window's thread, read on the renderer's */
static HosPointer pointer = HOS_POINTER_INIT;
static int menu_open, captured_before_menu;
static int pointer_tracking;
/* Esc let the captured mouse go just before it opened the Insert menu (WM_KEYDOWN; Menu shortcut "Insert,
   F1 or Esc", gpu/vk/vk_menu.cpp): the capture that comes back when the menu closes. Spent by the next capture or menu */
static int esc_had_capture;
/* the game's own menus: open while one of their screens runs with the mouse (stamped each frame on the
   game's thread), their clicks */
static int game_menu_open;
/* (one of them has the mouse, the Insert menu closed: read on the game's thread, where the mouse's side buttons, which no
   menu takes, stay their controls'. host/nn_hid.c mouse_buttons_arm) */
static volatile LONG game_menu_mouse;
int hos_mouse_in_game_menu(void) { return (int)game_menu_mouse; }
static volatile LONG64 game_menu_seen_ns;
static HosPointer game_pointer = HOS_POINTER_INIT;
/* The cursor over the game's window, in play and in the game's menus (not the Insert menu), is shown until the pads or
   the keys are used (nn_hid.c: hos_player_input_ns) and again once the mouse is (moved or a button pressed): a player on
   a controller sees it only until the first input, and a mouse at rest takes no part in the menus (no pointing or clicks
   while hidden). The wheel works hidden too, and does not show it: a button held (R, for the item choice) counts as the
   pad in use, and hid the cursor again at each notch. gm_mx, gm_my: the last point a move counted at, in screen
   coordinates */
int64_t hos_player_input_ns(void);
static volatile LONG gm_shown = 1, gm_mx = -1, gm_my = -1;
static volatile LONG64 gm_mouse_ns;
static void gm_mouse_used(void) { InterlockedExchange64(&gm_mouse_ns, (LONG64)hos_now_ns()); InterlockedExchange(&gm_shown, 1); }
static int gm_cursor_shown(void) {
    if (gm_shown && hos_player_input_ns() > InterlockedCompareExchange64(&gm_mouse_ns, 0, 0)) InterlockedExchange(&gm_shown, 0);
    return (int)gm_shown;
}
/* Whether a move to (x, y) is the mouse used, from the last point one counted at (ax, ay). While the cursor is shown any
   other point is. While it is hidden only one more than slack pixels away: a bumped desk or a sensor's noise does not
   bring it back in a cutscene. In screen coordinates, so the WM_MOUSEMOVE Windows sends when the window moves or
   resizes under a cursor at rest (F11, a DPI change: its client point changes, its screen point does not) is no move */
static int gm_move_counts(int shown, LONG x, LONG y, LONG ax, LONG ay, LONG slack) {
    const LONG dx = x > ax ? x - ax : ax - x, dy = y > ay ? y - ay : ay - y;
    return shown ? dx || dy : dx > slack || dy > slack;
}

int hos_mouse_pointer(MkwVkPointer *out) { return hos_pointer_take(&pointer, out); }

/* Publish client coordinates on the DPI-aware window thread, including the exact button event point. */
static void pointer_publish_at(HWND w, POINT at, uint32_t pressed, int wheel) {
    if (mouse_captured) return;
    RECT rc = {0};
    POINT screen = at;
    const int valid = GetClientRect(w, &rc) && ClientToScreen(w, &screen);
    const int over = valid && WindowFromPoint(screen) == w;
    MkwVkPointer sample = {0};
    sample.x = at.x, sample.y = at.y, sample.width = rc.right, sample.height = rc.bottom;
    sample.held = ((GetAsyncKeyState(VK_LBUTTON) & 0x8000) ? HOS_MOUSE_LEFT : 0) |
                  ((GetAsyncKeyState(VK_RBUTTON) & 0x8000) ? HOS_MOUSE_RIGHT : 0) |
                  ((GetAsyncKeyState(VK_MBUTTON) & 0x8000) ? HOS_MOUSE_MIDDLE : 0);
    const int inside = at.x >= 0 && at.y >= 0 && at.x < rc.right && at.y < rc.bottom;
    const int active = valid && !IsIconic(w) && GetForegroundWindow() == w &&
                       ((inside && over) || GetCapture() == w);
    sample.pressed = menu_open ? pressed : 0, sample.wheel = menu_open ? wheel : 0;
    hos_pointer_publish(&pointer, sample, active);
    sample.pressed = pressed, sample.wheel = wheel;
    hos_pointer_publish(&game_pointer, sample, active && game_menu_open && !menu_open);
}

/* Moving/resizing with a stationary cursor also changes its client point. */
static void pointer_update(HWND w, uint32_t pressed, int wheel) {
    if (mouse_captured) return;   /* mouse_capture cleared both mailboxes on entry */
    POINT at = {0};
    if (!GetCursorPos(&at) || !ScreenToClient(w, &at)) {
        hos_pointer_reset(&pointer);
        hos_pointer_reset(&game_pointer);
        return;
    }
    pointer_publish_at(w, at, pressed, wheel);
}

static HANDLE renderer_up;
static int fullscreen;
static WINDOWPLACEMENT windowed_place;
static MkwVkMonitor window_monitors[HOS_MONITOR_MAX];
static HMONITOR window_monitor_handles[HOS_MONITOR_MAX];
static int window_monitor_count;
static void
mouse_capture(HWND w,int on);

/* The monitor driver's DeviceString can be "Generic PnP Monitor" even when EDID supplies a model.
   Match the target's interface path, never its model name or current enumeration ordinal. */
static int monitor_friendly_name(const WCHAR *id,char *out,int size) {
    for (int attempt=0;attempt<3;attempt++) {
        UINT32 paths=0,modes=0;
        if (GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS,&paths,&modes)!=ERROR_SUCCESS || !paths) return 0;
        DISPLAYCONFIG_PATH_INFO *p=calloc(paths,sizeof *p);
        DISPLAYCONFIG_MODE_INFO *m=calloc(modes?modes:1,sizeof *m);
        if (!p || !m) { free(p); free(m); return 0; }
        LONG status=QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS,&paths,p,&modes,m,NULL);
        if (status==ERROR_INSUFFICIENT_BUFFER) { free(p); free(m); continue; }
        int found=0;
        if (status==ERROR_SUCCESS) for (UINT32 i=0;i<paths;i++) {
            DISPLAYCONFIG_TARGET_DEVICE_NAME target={0};
            target.header.type=DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
            target.header.size=sizeof target;
            target.header.adapterId=p[i].targetInfo.adapterId;
            target.header.id=p[i].targetInfo.id;
            if (DisplayConfigGetDeviceInfo(&target.header)==ERROR_SUCCESS &&
                !lstrcmpiW(id,target.monitorDevicePath) && target.monitorFriendlyDeviceName[0]) {
                found=WideCharToMultiByte(CP_UTF8,0,target.monitorFriendlyDeviceName,-1,out,size,NULL,NULL)!=0;
                break;
            }
        }
        free(p); free(m);
        return found;
    }
    return 0; /* Display hotplug kept changing the required buffers. */
}

static BOOL CALLBACK collect_monitor(HMONITOR mon,HDC dc,LPRECT rect,LPARAM data) {
    (void)dc; (void)rect; (void)data;
    if (window_monitor_count==HOS_MONITOR_MAX) return FALSE;
    MONITORINFOEXW mi={0}; DISPLAY_DEVICEW device={0};
    mi.cbSize=sizeof mi; device.cb=sizeof device;
    if (!GetMonitorInfoW(mon,(MONITORINFO *)&mi)) return TRUE;
    /* EDD_GET_DEVICE_INTERFACE_NAME returns a monitor interface path, not DISPLAY1's current ordinal. */
    if (!EnumDisplayDevicesW(mi.szDevice,0,&device,1) || !device.DeviceID[0]) return TRUE;
    MkwVkMonitor item={0};
    if (!WideCharToMultiByte(CP_UTF8,0,device.DeviceID,-1,item.id,sizeof item.id,NULL,NULL)) return TRUE;
    if (!monitor_friendly_name(device.DeviceID,item.name,sizeof item.name) &&
        !WideCharToMultiByte(CP_UTF8,0,device.DeviceString,-1,item.name,sizeof item.name,NULL,NULL)) return TRUE;
    item.width=mi.rcMonitor.right-mi.rcMonitor.left; item.height=mi.rcMonitor.bottom-mi.rcMonitor.top;
    item.flags=(mi.dwFlags&MONITORINFOF_PRIMARY)?HOS_MONITOR_PRIMARY:0;
    if (hwnd && mon==MonitorFromWindow(hwnd,MONITOR_DEFAULTTONEAREST)) item.flags|=HOS_MONITOR_CURRENT;
    window_monitor_handles[window_monitor_count]=mon;
    window_monitors[window_monitor_count++]=item;
    return TRUE;
}
static void refresh_monitors(void) {
    window_monitor_count=0;
    EnumDisplayMonitors(NULL,NULL,collect_monitor,0);
    hos_monitor_publish(window_monitors,window_monitor_count,hwnd!=NULL);
}
void hos_monitor_prepare(void) { refresh_monitors(); }
static HMONITOR fullscreen_target(HWND w) {
    char wanted[512]; hos_monitor_wanted(wanted);
    int pick=hos_monitor_find(window_monitors,window_monitor_count,wanted);
    return pick>=0?window_monitor_handles[pick]:MonitorFromWindow(w,MONITOR_DEFAULTTONEAREST);
}

/* Whether the fullscreen window is the framed one now (HOS_FULLSCREEN_FRAMED, and its mark was taken): what the window
   procedure goes by, not the switch, which the plain fallback window also runs under. The window thread's alone. */
static int framed_fullscreen;
/* HOS_FULLSCREEN_FRAMED (fullscreen_style.h): read once, said once when it asks for anything */
static int fullscreen_framed(void) {
    static int mode = -1;
    if (mode < 0) {
        mode = env_on_or("HOS_FULLSCREEN_FRAMED", 1) ? 1 : 0;   /* (on unless set off: 0, off, false, no) */
        hos_log(mode ? "display: framed fullscreen: the fullscreen window keeps its caption's style, with no frame area (HOS_FULLSCREEN_FRAMED=0: plain)"
                     : "display: HOS_FULLSCREEN_FRAMED=0: the fullscreen window is the plain borderless one");
    }
    return mode;
}
/* The framed fullscreen window drawn by the desktop (another window over it, Alt+Tab): square corners and no border line,
   as the plain one; back to Windows' own when it is a window again. Where dwmapi has no such attribute nothing happens. */
static void fullscreen_frame_plain(HWND w, int on) {
    static HRESULT (WINAPI *set_attribute)(HWND, DWORD, LPCVOID, DWORD);
    static int looked;
    if (!looked) {
        looked = 1;
        const HMODULE dwm = LoadLibraryExA("dwmapi.dll", NULL, 0x00000800);   /* (LOAD_LIBRARY_SEARCH_SYSTEM32: Windows' own only) */
        if (dwm) set_attribute = (HRESULT (WINAPI *)(HWND, DWORD, LPCVOID, DWORD))(void *)GetProcAddress(dwm, "DwmSetWindowAttribute");
    }
    if (!set_attribute) return;
    const DWORD corner = on ? 1 : 0;                       /* DWMWCP_DONOTROUND : DWMWCP_DEFAULT */
    const DWORD border = on ? 0xFFFFFFFEu : 0xFFFFFFFFu;   /* DWMWA_COLOR_NONE : DWMWA_COLOR_DEFAULT */
    set_attribute(w, 33, &corner, sizeof corner);          /* DWMWA_WINDOW_CORNER_PREFERENCE */
    set_attribute(w, 34, &border, sizeof border);          /* DWMWA_BORDER_COLOR */
}

static void set_fullscreen(HWND w, int on) {
    if (!on && !fullscreen) return;
    const LONG style = GetWindowLongA(w, GWL_STYLE);
    if (on) {
        MONITORINFO mi;
        mi.cbSize = sizeof mi;
        if (!GetMonitorInfoA(fullscreen_target(w), &mi)) return;
        RECT current;
        if (fullscreen && GetWindowRect(w,&current) && EqualRect(&current,&mi.rcMonitor)) return;
        if (!fullscreen) {
            windowed_place.length = sizeof windowed_place;
            if (!GetWindowPlacement(w,&windowed_place)) return;
        }
        const int framed=fullscreen_framed();
        const LONG fullscreen_style=(LONG)hos_fullscreen_style(style,WS_OVERLAPPEDWINDOW,framed);
        SetWindowLongA(w,GWL_STYLE,fullscreen_style);
        if (GetWindowLongA(w,GWL_STYLE)!=fullscreen_style) {
            hos_log("display: fullscreen style request failed");
            return;
        }
        const int was_fullscreen=fullscreen, was_framed=framed_fullscreen;
        framed_fullscreen=framed;   /* (before the move: its WM_NCCALCSIZE is the framed window's already) */
        fullscreen=1; /* re-entrant WM_DPICHANGED must not apply a windowed suggested rectangle */
        if (!SetWindowPos(w,HWND_TOP,mi.rcMonitor.left,mi.rcMonitor.top,mi.rcMonitor.right-mi.rcMonitor.left,
                          mi.rcMonitor.bottom-mi.rcMonitor.top,SWP_NOOWNERZORDER|SWP_FRAMECHANGED)) {
            SetWindowLongA(w,GWL_STYLE,style);
            fullscreen=was_fullscreen;
            framed_fullscreen=was_framed;
            hos_log("display: fullscreen monitor request failed (%lu)",(unsigned long)GetLastError());
            return;
        }
        fullscreen=1;
        if (framed && !SetPropA(w,HOS_FS_FRAMED_PROP,(HANDLE)1)) {
            /* (unmarked, the Insert menu's row would read its caption as a window: the plain fullscreen window instead) */
            hos_log("display: the framed fullscreen window could not be marked (%lu): the plain one",(unsigned long)GetLastError());
            framed_fullscreen=0;
            SetWindowLongA(w,GWL_STYLE,style&~WS_OVERLAPPEDWINDOW);
            SetWindowPos(w,NULL,0,0,0,0,SWP_NOMOVE|SWP_NOSIZE|SWP_NOZORDER|SWP_NOOWNERZORDER|SWP_FRAMECHANGED);
        } else if (framed) fullscreen_frame_plain(w,1);
    } else {
        SetWindowLongA(w, GWL_STYLE, style | WS_OVERLAPPEDWINDOW);
        fullscreen=0;
        if (GetWindowLongA(w,GWL_STYLE)!=(style|WS_OVERLAPPEDWINDOW) || !SetWindowPlacement(w,&windowed_place)) {
            SetWindowLongA(w,GWL_STYLE,style);
            fullscreen=1;
            hos_log("display: restoring window placement failed (%lu)",(unsigned long)GetLastError());
            return;
        }
        fullscreen=0;
        if (!SetWindowPos(w, NULL, 0, 0, 0, 0,
                         SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED))
            hos_log("display: refreshing restored window frame failed (%lu)",(unsigned long)GetLastError());
        /* (the mark goes last: until here the Insert menu's row still reads fullscreen, as on a failed restore above) */
        RemovePropA(w,HOS_FS_FRAMED_PROP);
        if (framed_fullscreen) fullscreen_frame_plain(w,0);
        framed_fullscreen=0;
    }
    if (mouse_captured) { mouse_capture(w,0); mouse_capture(w,1); }
    refresh_monitors();
    hos_log("display: %s", on ? "fullscreen (F11 for a window)" : "windowed");
}

static void dpi_aware_thread(void) {
    if (env_on("HOS_DPI_UNAWARE")) return;
    typedef void *(WINAPI * SetCtx)(void *);
    SetCtx set = (SetCtx)(void *)GetProcAddress(GetModuleHandleA("user32.dll"), "SetThreadDpiAwarenessContext");
    if (set) set((void *)(intptr_t)-4);
}

static UINT window_dpi(HWND w) {
    typedef UINT(WINAPI * GetDpi)(HWND);
    GetDpi get = (GetDpi)(void *)GetProcAddress(GetModuleHandleA("user32.dll"), "GetDpiForWindow");
    const UINT dpi = get ? get(w) : 96;
    return dpi ? dpi : 96;
}

/* WM_MOUSEMOVE, also under the Insert menu: a click that closes it leaves the cursor shown. 4 pixels of slack at 96 dpi */
static void gm_mouse_moved(HWND w) {
    const DWORD at = GetMessagePos();
    const LONG x = (short)LOWORD(at), y = (short)HIWORD(at);
    if (!gm_move_counts(gm_cursor_shown(), x, y, gm_mx, gm_my, MulDiv(4, (int)window_dpi(w), 96))) return;
    gm_mx = x, gm_my = y;
    gm_mouse_used();
}

/* game/game.h: the builder's clip_cursor (1 held, 0 not, -1 no builder that serves it) */
int game_builder_clip_cursor(int on);
/* whether the game asked the builder for the cursor's clip (its own ClipCursor refused): let go with the capture, answered
   or not (an answer that came late may have clipped it; the builder lets go only its own clip) */
static int builder_clip;

static void mouse_capture(HWND w, int on) {
    if (on && HOS_SETTING(mouse_camera, 0) == 2) return;   /* (Mouse camera Off: the mouse plays no part) */
    if (on == (int)mouse_captured) return;
    mouse_captured = on;
    InterlockedExchange(&mouse_dx, 0);
    InterlockedExchange(&mouse_dy, 0);
    if (on) esc_had_capture = 0;   /* (captured again: Esc's note is spent) */
    if (on) {
        hos_pointer_reset(&pointer);
        hos_pointer_reset(&game_pointer);
        if (pointer_tracking) {
            TRACKMOUSEEVENT t = {sizeof t, TME_LEAVE | TME_CANCEL, w, 0};
            TrackMouseEvent(&t);
            pointer_tracking = 0;
        }
        RECT rc;
        GetClientRect(w, &rc);
        MapWindowPoints(w, NULL, (POINT *)&rc, 2);
        if (!ClipCursor(&rc)) {
            /* (refused: the sandbox's AppContainer has no WINSTA_WRITEATTRIBUTES, error 5, and the cursor would run onto the
               other monitors; the builder holds it in this window for the game, its window in front alone) */
            const DWORD err = GetLastError();
            const int held = game_builder_clip_cursor(1);
            builder_clip = held != -1;
            static int told;
            if (!told) {
                told = 1;
                hos_log("display: the cursor's clip refused (error %lu): %s", (unsigned long)err,
                        held == 1 ? "held by the builder" : "not held: it can leave the window");
            }
        }
        if (!cursor_hidden) { ShowCursor(FALSE); cursor_hidden = 1; }
    } else {
        ClipCursor(NULL);
        if (builder_clip) { game_builder_clip_cursor(0); builder_clip = 0; }
        if (cursor_hidden) { ShowCursor(TRUE); cursor_hidden = 0; }
    }
    pointer_update(w, 0, 0);
}

/* the cursor hidden now while it is over the window (not at the next move's WM_SETCURSOR) */
static void gm_cursor_off(HWND w) {
    POINT p;
    RECT rc;
    if (GetCursorPos(&p) && ScreenToClient(w, &p) && GetClientRect(w, &rc) && PtInRect(&rc, p)) SetCursor(NULL);
}

/* (claysong, MkwVkHost.cursor, version 88) the cursor's shape UI asks for over what is under the pointer (gpu/vk/ui_draw.h's
   MKW_UI_CURSOR_*: the arrow, a hand over what a click works, an I-beam over a text field...): kept here, set by
   WM_SETCURSOR over the client area while the cursor shows; a change is set at once by WM_APP + 16. The system's cursors,
   each loaded once. The presenting thread asks, only when the shape changed; the window's thread sets it */
static volatile LONG cursor_shape;
void hos_display_cursor(uint32_t shape) {
    if (InterlockedExchange(&cursor_shape, (LONG)shape) != (LONG)shape && hwnd) PostMessageA(hwnd, WM_APP + 16, 0, 0);
}
static HCURSOR cursor_of(LONG shape) {
    static const LPCTSTR ids[] = {IDC_ARROW, IDC_HAND, IDC_IBEAM, IDC_NO, IDC_SIZEWE, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEALL,
                                  IDC_CROSS};   /* (in MKW_UI_CURSOR_*'s order) */
    static HCURSOR loaded[sizeof ids / sizeof ids[0]];
    if (shape < 0 || shape >= (LONG)(sizeof ids / sizeof ids[0])) shape = 0;
    if (!loaded[shape]) loaded[shape] = LoadCursor(NULL, ids[shape]);
    return loaded[shape];
}
/* the shape set now while the cursor shows over the client area (not at the next move's WM_SETCURSOR) */
static void cursor_shape_now(HWND w) {
    POINT p;
    RECT rc;
    if (mouse_captured || (!menu_open && !gm_cursor_shown()) || GetForegroundWindow() != w) return;
    if (GetCursorPos(&p) && ScreenToClient(w, &p) && GetClientRect(w, &rc) && PtInRect(&rc, p))
        SetCursor(cursor_of(cursor_shape));
}
/* a menu opened (the Insert menu or the game's): the mouse let go (its capture kept for later); both closed: the capture
   back, if the window still has the focus */
static void menus_mouse(HWND w, int insert_open, int game_open) {
    const int was = menu_open || game_menu_open, now = insert_open || game_open, game_was = game_menu_open;
    if ((insert_open && !menu_open) || (game_open && !game_was)) hos_input_clear_toggles();
    menu_open = insert_open, game_menu_open = game_open;
    InterlockedExchange(&game_menu_mouse, game_open && !insert_open);
    /* (hidden till used; a menu back within a second, a moment between its screens, keeps the cursor as it was) */
    static int64_t game_closed_ns;
    if (!game_open && game_was) game_closed_ns = hos_now_ns();
    if (game_open && !game_was && (!game_closed_ns || hos_now_ns() - game_closed_ns > 1000000000LL)) {
        POINT at = {0};
        GetCursorPos(&at);
        InterlockedExchange(&gm_shown, 0), gm_mx = at.x, gm_my = at.y;
    }
    if (now && !was) {
        captured_before_menu = (int)mouse_captured || (insert_open && esc_had_capture);   /* (opened by Esc, which let it go) */
        esc_had_capture = 0;
        mouse_capture(w, 0);
    } else if (!now && was) {
        if (captured_before_menu && GetForegroundWindow() == w) mouse_capture(w, 1);
        captured_before_menu = 0;
    }
    /* (a game menu opened: its cursor hidden till the mouse is used, at once; the release above showed it) */
    if (game_open && !game_was && !insert_open) gm_cursor_off(w);
    hos_pointer_reset(&pointer);
    hos_pointer_reset(&game_pointer);
    pointer_update(w, 0, 0);
}
static void menu_mouse(HWND w, int open, int opened_by_escape) {
    if (open == menu_open) return;
    if (!opened_by_escape) esc_had_capture = 0;
    menus_mouse(w, open, game_menu_open);
}

/* (game-core's menus.rs, the game's thread) one of the game's menus ran this frame */
void hos_mouse_game_menu(void) {
    const LONG64 before = InterlockedExchange64(&game_menu_seen_ns, (LONG64)hos_now_ns());
    if (!before && hwnd) PostMessageA(hwnd, WM_APP + 10, 1, 0);
}
/* (game-core's menus.rs, the game's thread) frames go on with none of the game's menus holding the mouse: closed now */
void hos_mouse_game_menu_gone(void) {
    const LONG64 seen = InterlockedCompareExchange64(&game_menu_seen_ns, 0, 0);
    if (seen && hwnd && InterlockedCompareExchange64(&game_menu_seen_ns, 0, seen) == seen) PostMessageA(hwnd, WM_APP + 11, 0, 0);
}
/* (game-core's menus.rs, the game's thread) the wheel's notches since the last call, for a screen that takes only the wheel
   and leaves the mouse as it is (the R button's item choice, in play: the mouse the camera's). Notches count only while
   such a screen reads them (a call in the last 200 ms): a wheel turned in play does not wait for the next one */
static volatile LONG play_wheel;
static volatile LONG64 play_wheel_ns;
int hos_mouse_wheel_take(void) {
    InterlockedExchange64(&play_wheel_ns, (LONG64)hos_now_ns());
    const LONG wl = InterlockedExchange(&play_wheel, 0);
    if (!hwnd || menu_open || GetForegroundWindow() != hwnd) return 0;
    if (wl % WHEEL_DELTA) InterlockedExchangeAdd(&play_wheel, wl % WHEEL_DELTA);
    return wl / WHEEL_DELTA;
}
/* (the game side's mouse::left_held) the left mouse button held now */
int hos_mouse_left_held(void) { return (GetAsyncKeyState(VK_LBUTTON) & 0x8000) != 0; }
/* the free mouse over the game's menus: its position (client pixels) and the window's size, the buttons pressed
   (HOS_MOUSE_*) and the wheel's notches since the last call. 0 when the Insert menu has it or it is outside the window;
   2 while the cursor is hidden: the wheel only (no presses; the position is not one to point with) */
int hos_mouse_game_pointer(int *x, int *y, int *w, int *h, uint32_t *pressed, int *wheel) {
    *pressed = 0, *wheel = 0;
    MkwVkPointer sample = {0};
    const int active = hos_pointer_take(&game_pointer, &sample);
    *x = sample.x, *y = sample.y, *w = sample.width, *h = sample.height;
    if (!active) return 0;
    const int shown = gm_cursor_shown();
    if (shown) *pressed = sample.pressed;
    *wheel = sample.wheel;
    return shown ? 1 : 2;
}
static void game_menu_press(LPARAM lp, LONG bit) {
    const POINT at = {(short)LOWORD(lp), (short)HIWORD(lp)};
    gm_mouse_used();
    pointer_publish_at(hwnd, at, (uint32_t)bit, 0);
}
static void menu_press(HWND w, LPARAM lp, LONG bit) {   /* (a click while the menu is open: the menu's) */
    const POINT at = {(short)LOWORD(lp), (short)HIWORD(lp)};
    SetCapture(w);   /* a drag past the window edge still reaches it */
    pointer_publish_at(w, at, (uint32_t)bit, 0);
}
/* (claysong) the clipboard's first line into the Insert menu's text field that has the keyboard (Ctrl+V, Shift+Insert, or the
   menu's own Paste: WM_APP + 12), as typed: its characters as code points, a pair of UTF-16 halves as one */
void hos_text_paste(uint32_t c);   /* rx_backend.c: clipboard provenance survives Keyboard Auto/Off */
static void paste_clipboard(HWND w) {
    if (!hos_text_focus() || !OpenClipboard(w)) return;
    HANDLE data = GetClipboardData(CF_UNICODETEXT);
    const WCHAR *t = data ? (const WCHAR *)GlobalLock(data) : NULL;
    for (size_t i = 0; t && t[i] && t[i] != '\r' && t[i] != '\n'; i++) {
        uint32_t c = t[i];
        if (c >= 0xD800 && c < 0xDC00 && t[i + 1] >= 0xDC00 && t[i + 1] < 0xE000) c = 0x10000 + ((c - 0xD800) << 10) + (t[++i] - 0xDC00);
        hos_text_paste(c);
    }
    if (t) GlobalUnlock(data);
    CloseClipboard();
}
void hos_display_paste(void) {
    if (hwnd) PostMessageA(hwnd, WM_APP + 12, 0, 0);
}
/* (claysong, UI's text fields: rx_backend.c's version 66) the input method's composition read as the player types it
   (shown in the field, not in the input method's own window), what it gives typed (as code points: the window is an ANSI
   one, whose WM_CHAR drops a double-byte character), its windows placed by the field's caret, and the clipboard written */
void hos_text_compose(const char *utf8, int caret_chars);
int hos_text_area(float out[4]);
char *hos_clipboard_take(void);
void hos_display_text_area(void) {
    if (hwnd) PostMessageA(hwnd, WM_APP + 14, 0, 0);
}
void hos_display_clipboard(void) {
    if (hwnd) PostMessageA(hwnd, WM_APP + 15, 0, 0);
}
static struct {
    int tried;
    HIMC(WINAPI *get)(HWND);
    BOOL(WINAPI *release)(HWND, HIMC);
    LONG(WINAPI *string)(HIMC, DWORD, LPVOID, DWORD);
    BOOL(WINAPI *window)(HIMC, LPCOMPOSITIONFORM);
    BOOL(WINAPI *candidate)(HIMC, LPCANDIDATEFORM);
} imm;
static int imm_ready(void) {
    if (!imm.tried) {
        imm.tried = 1;
        HMODULE m = LoadLibraryExA("imm32.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
        if (m) {
            *(FARPROC *)&imm.get = GetProcAddress(m, "ImmGetContext");
            *(FARPROC *)&imm.release = GetProcAddress(m, "ImmReleaseContext");
            *(FARPROC *)&imm.string = GetProcAddress(m, "ImmGetCompositionStringW");
            *(FARPROC *)&imm.window = GetProcAddress(m, "ImmSetCompositionWindow");
            *(FARPROC *)&imm.candidate = GetProcAddress(m, "ImmSetCandidateWindow");
        }
    }
    return imm.get && imm.release && imm.string;
}
/* one of the composition's strings (GCS_COMPSTR, GCS_RESULTSTR) as UTF-8 into out (cut at a character), its length in
   UTF-16 units into *units */
static void imm_text(HIMC c, DWORD which, char *out, int max, int *units) {
    WCHAR w[128];
    const LONG bytes = imm.string(c, which, w, sizeof w);
    const int n = bytes > 0 ? (int)(bytes / 2) : 0;
    *units = n;
    const int got = n ? WideCharToMultiByte(CP_UTF8, 0, w, n, out, max - 1, NULL, NULL) : 0;
    out[got > 0 ? got : 0] = 0;
}
/* WM_IME_COMPOSITION while a field has the keyboard: 1 when it was taken (the composition the field's; the result typed) */
static int ime_composition(HWND w, LPARAM lp) {
    if (!hos_text_focus() || !imm_ready()) return 0;
    HIMC c = imm.get(w);
    if (!c) return 0;
    char text[256];
    int units = 0;
    if (lp & GCS_RESULTSTR) {
        WCHAR r[128];
        const LONG bytes = imm.string(c, GCS_RESULTSTR, r, sizeof r);
        for (int i = 0, n = bytes > 0 ? (int)(bytes / 2) : 0; i < n; i++) {
            uint32_t ch = r[i];
            if (ch >= 0xD800 && ch < 0xDC00 && i + 1 < n && r[i + 1] >= 0xDC00 && r[i + 1] < 0xE000)
                ch = 0x10000 + ((ch - 0xD800) << 10) + (r[++i] - 0xDC00);
            hos_text_put(ch);
        }
        hos_text_compose(NULL, -1);
    }
    if (lp & GCS_COMPSTR) {
        imm_text(c, GCS_COMPSTR, text, sizeof text, &units);
        const LONG at = (lp & GCS_CURSORPOS) ? imm.string(c, GCS_CURSORPOS, NULL, 0) : -1;
        hos_text_compose(text, at >= 0 && at <= units ? (int)at : -1);   /* (UTF-16 units: a character each, but for a pair) */
    }
    imm.release(w, c);
    return 1;
}
/* WM_APP + 14: the input method's composition and candidate windows by the field's caret */
static void ime_place(HWND w) {
    float f[4];
    if (!hos_text_area(f) || !imm_ready() || !imm.window) return;
    RECT r;
    GetClientRect(w, &r);
    const LONG cw = r.right - r.left, ch = r.bottom - r.top;
    HIMC c = imm.get(w);
    if (!c) return;
    COMPOSITIONFORM cf = {CFS_POINT, {(LONG)(f[0] * cw), (LONG)(f[3] * ch)}, {0, 0, 0, 0}};
    imm.window(c, &cf);
    if (imm.candidate) {
        CANDIDATEFORM cand = {0, CFS_EXCLUDE, {(LONG)(f[0] * cw), (LONG)(f[3] * ch)},
                              {(LONG)(f[0] * cw), (LONG)(f[1] * ch), (LONG)(f[2] * cw) + 1, (LONG)(f[3] * ch)}};
        imm.candidate(c, &cand);
    }
    imm.release(w, c);
}
/* WM_APP + 15: the text UI copied on the clipboard, as UTF-16 */
static void clipboard_write(HWND w) {
    char *t = hos_clipboard_take();
    const int n = t ? MultiByteToWideChar(CP_UTF8, 0, t, -1, NULL, 0) : 0;
    HGLOBAL g = n > 0 ? GlobalAlloc(GMEM_MOVEABLE, (SIZE_T)n * sizeof(WCHAR)) : NULL;
    WCHAR *wt = g ? (WCHAR *)GlobalLock(g) : NULL;
    if (wt) {
        MultiByteToWideChar(CP_UTF8, 0, t, -1, wt, n);
        GlobalUnlock(g);
        if (OpenClipboard(w)) {
            EmptyClipboard();
            if (SetClipboardData(CF_UNICODETEXT, g)) g = NULL;   /* (the system's now) */
            CloseClipboard();
        }
    }
    if (g) GlobalFree(g);
    free(t);
}

/* The first game frame asks the window thread to reveal the window. */
static LONG launcher_window_hidden;
void hos_display_first_frame(void) {
    if (__atomic_load_n(&launcher_window_hidden, __ATOMIC_RELAXED) &&
        __atomic_exchange_n(&launcher_window_hidden, 0, __ATOMIC_RELAXED))
        PostMessageA(hwnd, WM_APP + 13, 0, 0);
}

static void show_game_window(HWND window) {
    if (env_on("HOS_WINDOW_NOACTIVATE"))
        SetWindowPos(window, HWND_BOTTOM, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
    else
        ShowWindow(window, SW_SHOW);
}

/* Group 1 is the shell icon. Use group 2 for each window icon size, reloading on a DPI change. */
static void set_window_icons(HWND w, UINT dpi) {
    static HICON owned[2];
    static const WPARAM kind[] = {ICON_SMALL, ICON_BIG};
    static const int pixels[] = {16, 32};
    HMODULE exe = GetModuleHandleA(NULL);
    for (unsigned i = 0; i < 2; ++i) {
        HICON next = NULL;
        if (dpi) {
            const int size = MulDiv(pixels[i], (int)dpi, 96);
            next = (HICON)LoadImageA(exe, MAKEINTRESOURCEA(2), IMAGE_ICON, size, size, 0);
            if (!next) continue;   /* a build with the old, shared class icon only */
        } else if (!owned[i]) continue;
        SendMessageA(w, WM_SETICON, kind[i], (LPARAM)next);
        if (owned[i]) DestroyIcon(owned[i]);
        owned[i] = next;
    }
}

static LRESULT CALLBACK wndproc(HWND w, UINT msg, WPARAM wp, LPARAM lp) {
    switch (msg) {
    case WM_MOUSEMOVE: {
        if (mouse_captured) return 0;
        gm_mouse_moved(w);
        if (!pointer_tracking) {
            TRACKMOUSEEVENT t = {sizeof t, TME_LEAVE, w, 0};
            pointer_tracking = TrackMouseEvent(&t) != 0;
        }
        pointer_update(w, 0, 0);
        return 0;
    }
    case WM_MOUSELEAVE:
        pointer_tracking = 0;
        pointer_update(w, 0, 0);
        return 0;
    case WM_MOUSEWHEEL:
        if (menu_open || game_menu_open) pointer_update(w, 0, GET_WHEEL_DELTA_WPARAM(wp));   /* (hidden or not) */
        else if ((LONG64)hos_now_ns() - InterlockedCompareExchange64(&play_wheel_ns, 0, 0) < 200000000LL)
            InterlockedExchangeAdd(&play_wheel, GET_WHEEL_DELTA_WPARAM(wp));   /* (a screen that takes the wheel only) */
        return 0;
    case WM_RBUTTONDOWN:
        if (menu_open) menu_press(w, lp, HOS_MOUSE_RIGHT);
        else if (game_menu_open) game_menu_press(lp, HOS_MOUSE_RIGHT);
        return 0;
    case WM_MBUTTONDOWN:
        if (menu_open) menu_press(w, lp, HOS_MOUSE_MIDDLE);
        else if (game_menu_open) game_menu_press(lp, HOS_MOUSE_MIDDLE);
        return 0;
    case WM_LBUTTONUP:
    case WM_RBUTTONUP:
    case WM_MBUTTONUP:
        if (GetCapture() == w && !(wp & (MK_LBUTTON | MK_RBUTTON | MK_MBUTTON))) ReleaseCapture();
        pointer_update(w, 0, 0);
        return 0;
    case WM_APP + 8:   /* (the Insert menu opened or closed: gpu/vk/vk_menu.cpp) */
        menu_mouse(w, (int)wp, wp && lp);
        return 0;
    case WM_APP + 10:   /* (a game menu opened: hos_mouse_game_menu) */
        if (!game_menu_open) menus_mouse(w, menu_open, 1);
        return 0;
    case WM_APP + 11:   /* (the game's menus closed: hos_mouse_game_menu_gone) */
        if (game_menu_open) menus_mouse(w, menu_open, 0);
        return 0;
    case WM_TIMER: {
        static DWORD monitor_poll;
        static char previous_monitor[512];
        char wanted_monitor[512]; hos_monitor_wanted(wanted_monitor);
        DWORD monitor_now=GetTickCount();
        if (monitor_now-monitor_poll>=1000 || strcmp(previous_monitor,wanted_monitor)) {
            monitor_poll=monitor_now; strcpy(previous_monitor,wanted_monitor);
            refresh_monitors();
            if (fullscreen) set_fullscreen(w,1); /* selection/hotplug changes, on the window thread */
        }
        pointer_update(w, 0, 0);
        /* (claysong) a controller is not input to Windows: playing with one, the display would go off at the power
           plan's timeout. While the game's window is in front and not minimized, the display's idle timer is reset every
           30 s (ES_DISPLAY_REQUIRED without ES_CONTINUOUS: nothing is held when the game is left or closed).
           HOS_KEEP_DISPLAY=0: Windows' timeout as before */
        static ULONGLONG last_awake;
        static int keep = -1;
        if (keep < 0) keep = env_on_or("HOS_KEEP_DISPLAY", 1);
        const ULONGLONG now = GetTickCount64();
        if (keep && renderer && now - last_awake >= 30000 && GetForegroundWindow() == w && !IsIconic(w)) {
            last_awake = now;
            SetThreadExecutionState(ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
        }
        /* (the game's menus closed: no frame of one for 300 ms) */
        const LONG64 seen = InterlockedCompareExchange64(&game_menu_seen_ns, 0, 0);
        if (game_menu_open && seen && (LONG64)hos_now_ns() - seen > 300000000LL &&
            InterlockedCompareExchange64(&game_menu_seen_ns, 0, seen) == seen)
            menus_mouse(w, menu_open, 0);
        /* (hidden by the pads or keys: at once, not at the next move's WM_SETCURSOR) */
        if (!menu_open && !gm_cursor_shown() && GetForegroundWindow() == w) gm_cursor_off(w);
        return 0;
    }
    case WM_SYSCOMMAND:
        /* (asked only of the framed fullscreen window: the plain one makes no call here) */
        if (fullscreen && framed_fullscreen && hos_fullscreen_refuses_command(1, 1, IsIconic(w), (unsigned long)wp)) return 0;
        if ((wp & 0xFFF0) == SC_SCREENSAVE && !(wp & SCF_ISSECURE) &&
            renderer && GetForegroundWindow() == w && !IsIconic(w)) {
            BOOL secure = TRUE;   /* unknown or protected policy keeps Windows' normal handling */
            if (SystemParametersInfoA(SPI_GETSCREENSAVESECURE, 0, &secure, 0) && !secure) return 0;
        }
        break;
    case WM_INPUT: {
        RAWINPUT ri;
        UINT size = sizeof ri;
        if (mouse_captured && GetRawInputData((HRAWINPUT)lp, RID_INPUT, &ri, &size, sizeof(RAWINPUTHEADER)) != (UINT)-1 &&
            ri.header.dwType == RIM_TYPEMOUSE && !(ri.data.mouse.usFlags & MOUSE_MOVE_ABSOLUTE)) {
            InterlockedExchangeAdd(&mouse_dx, ri.data.mouse.lLastX);
            InterlockedExchangeAdd(&mouse_dy, ri.data.mouse.lLastY);
        }
        return DefWindowProcA(w, msg, wp, lp);
    }
    case WM_LBUTTONDOWN:
        if (menu_open) menu_press(w, lp, HOS_MOUSE_LEFT);
        else if (game_menu_open) game_menu_press(lp, HOS_MOUSE_LEFT);
        else if (renderer && !mouse_captured) mouse_capture(w, 1);
        return 0;
    case WM_KEYDOWN: {
        extern void hos_vk_note_key_press(unsigned key);
        extern int hos_keyboard_counts(int key);
        extern void hos_keyboard_note_dropped(void);
        const int first = !(lp & (1 << 30));
        const int counts = hos_keyboard_counts((int)wp);
        /* (F1 and the enabled Insert shortcut stay ways out: a press they carry was not dropped) */
        const int way_out = wp == VK_F1 || wp == VK_INSERT;
        /* (the press is judged here, at the window event, and recorded only if it counts now: the Insert menu takes
           queued presses whenever it next runs, and the policy can flip in between (a pad hot-plugged or unplugged).
           Deciding at the drain lost keys the player was allowed (typed text dropped when a pad arrived mid-frame, an
           Escape that let the mouse capture go but never opened the menu) and replayed keys it had dropped (an Escape
           recorded while suppressed, delivered after unplugging). One decision, at the event: F1 and Insert recorded
           either way, the menu still honours its Insert-shortcut row when it takes them) */
        if (first && (counts || way_out)) hos_vk_note_key_press((unsigned)wp);
        if (first && !counts && !way_out) hos_keyboard_note_dropped();
        if (wp == VK_ESCAPE && counts) {   /* (it may open the Insert menu too: a capture let go here comes back. Suppressed, it must not let the capture go: nothing would open the menu to give it back) */
            if (!menu_open && !game_menu_open && mouse_captured) esc_had_capture = 1;
            mouse_capture(w, 0);
        }
        if (wp == VK_F11 && !(lp & (1 << 30))) {
            const int mod = (GetKeyState(VK_SHIFT) | GetKeyState(VK_CONTROL) | GetKeyState(VK_MENU)) & 0x8000;
            if (!mod) set_fullscreen(w, !fullscreen);
        }
        if (hos_text_focus()) {   /* (a text field of the Insert menu has the keyboard: its editing keys, repeats too, and paste) */
            int hos_keyboard_counts(int key);
            if ((wp == 'V' && GetKeyState(VK_CONTROL) < 0) || (wp == VK_INSERT && GetKeyState(VK_SHIFT) < 0)) {
                if (!(lp & (1 << 30)) && hos_keyboard_counts((int)wp)) paste_clipboard(w);
            }
            else if (wp == VK_LEFT || wp == VK_RIGHT || wp == VK_HOME || wp == VK_END || wp == VK_BACK || wp == VK_DELETE ||
                     wp == VK_RETURN || wp == VK_ESCAPE ||
                     ((wp == 'A' || wp == 'C' || wp == 'X') && GetKeyState(VK_CONTROL) < 0))   /* (UI's select all, copy, cut) */
                hos_text_put(HOS_TEXT_KEY | (uint32_t)wp);
        }
        return 0;
    }
    case WM_CHAR: {   /* (claysong) a character typed, for the Insert menu's text fields (TranslateMessage, by the keyboard's
                         layout). The window is an ANSI one: a byte of the code page, ASCII as itself, which is what a field
                         takes; a double-byte character's two (a lead byte, then its trail) are left out together */
        static int trail;
        const BYTE c = (BYTE)wp;
        if (trail) trail = 0;
        else if (IsDBCSLeadByte(c)) trail = 1;
        else if (c >= 0x20 && c != 0x7F) hos_text_put(c);   /* (Backspace, Enter, Esc and Ctrl+letters: WM_KEYDOWN above) */
        return 0;
    }
    case WM_SYSKEYDOWN:   /* Alt+Enter, as on Linux (display_sdl.c); other Alt keys (Alt+F4) go on to Windows */
        if (wp == VK_F10 && !(lp & (1 << 29))) {
            extern void hos_vk_note_key_press(unsigned key);
            if (!(lp & (1 << 30))) hos_vk_note_key_press(VK_F10);
            return 0;
        }
        if (wp == VK_RETURN && (lp & (1 << 29))) {
            if (!(lp & (1 << 30))) set_fullscreen(w, !fullscreen);
            return 0;
        }
        break;
    case WM_SYSCHAR:   /* (its character: without this Windows beeps, as for an Alt key with no menu) */
        if (wp == '\r') return 0;
        break;
    case WM_APP + 7:   /* (the Insert menu's row) */
        refresh_monitors();
        set_fullscreen(w, (int)wp);
        return 0;
    case WM_APP + 12:   /* (claysong: the Insert menu's Paste, MkwVkHost.take_text) */
        paste_clipboard(w);
        return 0;
    case WM_APP + 14:   /* (claysong: UI's field's caret moved, MkwVkHost.text_area) */
        ime_place(w);
        return 0;
    case WM_APP + 15:   /* (claysong: UI's copy, MkwVkHost.clipboard_put) */
        clipboard_write(w);
        return 0;
    case WM_APP + 16:   /* (claysong: UI's cursor's shape changed, MkwVkHost.cursor) */
        cursor_shape_now(w);
        return 0;
    case WM_IME_SETCONTEXT:   /* (claysong: a field shows the composition itself, so the input method's own window is not drawn) */
        if (hos_text_focus()) lp &= ~(LPARAM)ISC_SHOWUICOMPOSITIONWINDOW;
        break;
    case WM_IME_COMPOSITION:
        if (ime_composition(w, lp)) return 0;
        break;
    case WM_IME_ENDCOMPOSITION:
        hos_text_compose(NULL, -1);
        break;
    case WM_NCDESTROY:
        set_window_icons(w, 0);
        break;
    case WM_DPICHANGED:
        set_window_icons(w, LOWORD(wp));
        if (!fullscreen) {
            const RECT *s = (const RECT *)lp;
            SetWindowPos(w, NULL, s->left, s->top, s->right - s->left, s->bottom - s->top,
                         SWP_NOZORDER | SWP_NOACTIVATE);
        }
        pointer_update(w, 0, 0);
        return 0;
    case WM_ACTIVATEAPP:   /* (Pause in background, host/background_pause.c: a held game looks again at once) */
        hos_background_focus_changed();
        break;
    case WM_SETFOCUS:
        hos_background_focus_changed();
        pointer_update(w, 0, 0);
        break;
    case WM_KILLFOCUS:
    case WM_CANCELMODE:
        hos_input_clear_toggles();
        esc_had_capture = 0;
        mouse_capture(w, 0);
        hos_pointer_reset(&pointer);
        hos_pointer_reset(&game_pointer);
        break;
    case WM_SETCURSOR:
        if ((mouse_captured || (!menu_open && !gm_cursor_shown())) && LOWORD(lp) == HTCLIENT) {
            SetCursor(NULL);
            return TRUE;
        }
        if (LOWORD(lp) == HTCLIENT) {   /* (UI's shape: the class's arrow when it asks for none) */
            SetCursor(cursor_of(cursor_shape));
            return TRUE;
        }
        break;
    case WM_MOVE:
        if (mouse_captured) { mouse_capture(w, 0); mouse_capture(w, 1); }   /* (the clip follows the window) */
        pointer_update(w, 0, 0);
        break;
    case WM_SIZE:
        if (wp == SIZE_MINIMIZED || wp == SIZE_RESTORED || wp == SIZE_MAXIMIZED) hos_background_focus_changed();
        pointer_update(w, 0, 0);
        if (mouse_captured) { mouse_capture(w, 0); mouse_capture(w, 1); }
        if (renderer) rx_resize(LOWORD(lp), HIWORD(lp));
        return 0;
    case WM_PAINT:
        if (renderer) {   /* the renderer's surface: nothing to paint */
            ValidateRect(w, NULL);
            return 0;
        }
        break;
    case WM_NCCALCSIZE:   /* (HOS_FULLSCREEN_FRAMED: the framed fullscreen window's client area is the whole window) */
        if (fullscreen && framed_fullscreen && hos_fullscreen_no_frame_area(1, 1, IsIconic(w))) return 0;
        break;
    case WM_ERASEBKGND:
        return renderer ? 1 : DefWindowProcA(w, msg, wp, lp);
    case WM_APP + 13:
        show_game_window(w);
        if (hos_monitor_start_fullscreen()) set_fullscreen(w, 1);
        launcher_game_ready();
        return 0;
    case WM_APP + 9:   /* (the Insert menu's Restart now: closed as by the player, then started again by the builder: host/hos_close.c) */
        hos_restart_ask();
        /* fall through */
    case WM_CLOSE:
        rx_close_asked();   /* (a start still preparing the shaders keeps what it made) */
        hos_window_closed_exit();
        return 0;
    }
    return DefWindowProcA(w, msg, wp, lp);
}

static void display_start_failed(const char *operation) {
    const DWORD error = GetLastError();
    hos_log("display: %s failed (error %lu)", operation, (unsigned long)error);
    hos_log_flush();
    void hos_crash_clean_end(void);
    hos_crash_clean_end();
    ExitProcess(1);
}

static DWORD WINAPI display_main(void *p) {
    (void)p;
    {   /* (nothing is typed here. Windows' text services, set up under DefWindowProc as the window was sized, ended the process: a
           fail-fast in CoreMessaging, called from textinputframework) */
        HMODULE imm = LoadLibraryExA("imm32.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);   /* (claysong: System32's only) */
        BOOL (WINAPI *ime_off)(DWORD) = imm ? (BOOL (WINAPI *)(DWORD))GetProcAddress(imm, "ImmDisableIME") : NULL;
        if (ime_off) ime_off((DWORD)-1);
    }
    WNDCLASSA wc;
    memset(&wc, 0, sizeof wc);
    wc.lpfnWndProc = wndproc;
    wc.hInstance = GetModuleHandleA(NULL);
    wc.hCursor = LoadCursor(NULL, IDC_ARROW);
    wc.hIcon = LoadIconA(wc.hInstance, MAKEINTRESOURCEA(1));   /* (builder/crates/build-compile/src/generated/res.rs; none in a build without the picture) */
    wc.hbrBackground = (HBRUSH)GetStockObject(BLACK_BRUSH);
    wc.lpszClassName = "Claysong";
    RegisterClassA(&wc);
    dpi_aware_thread();
    extern float hos_aspect_ratio;
    /* (the picture's shape when Monitor's shape set one, wider or narrower than 16:9: 960 x 720 for 4:3, 1720 x 720 for 21:9) */
    int win_w = hos_aspect_ratio > 0.0f ? (int)(720 * hos_aspect_ratio + 0.5f) : 1280, win_h = 720;
    if (getenv("HOS_WINDOW_SIZE")) {
        int w = 0, h = 0;
        if (sscanf(getenv("HOS_WINDOW_SIZE"), "%dx%d", &w, &h) == 2 && w >= 64 && h >= 64) win_w = w, win_h = h;
    }
    RECT r = {0, 0, win_w, win_h};
    AdjustWindowRect(&r, WS_OVERLAPPEDWINDOW, FALSE);
    hwnd = CreateWindowA("Claysong", HOS_GAME_TITLE, WS_OVERLAPPEDWINDOW, CW_USEDEFAULT,
                         CW_USEDEFAULT, r.right - r.left, r.bottom - r.top, NULL, NULL, wc.hInstance, NULL);
    if (!hwnd) display_start_failed("CreateWindowA");
    set_window_icons(hwnd, window_dpi(hwnd));
    if (window_dpi(hwnd) != 96) {
        const UINT dpi = window_dpi(hwnd);
        RECT s = {0, 0, (LONG)(win_w * dpi / 96), (LONG)(win_h * dpi / 96)};
        AdjustWindowRect(&s, WS_OVERLAPPEDWINDOW, FALSE);
        SetWindowPos(hwnd, NULL, 0, 0, s.right - s.left, s.bottom - s.top, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
    {   /* the game's own name for the window (host/hos_paths.h hos_game_title), as Unicode: the class is an ANSI one */
        wchar_t title[256];
        if (MultiByteToWideChar(CP_UTF8, 0, hos_game_title(HOS_GAME_TITLE), -1, title, 256))
            DefWindowProcW(hwnd, WM_SETTEXT, 0, (LPARAM)title);
    }
    const int managed = launcher_startup();
    __atomic_store_n(&launcher_window_hidden, managed, __ATOMIC_RELAXED);
    if (!managed) show_game_window(hwnd);
    hos_monitor_load();
    refresh_monitors();
    if (!managed && hos_monitor_start_fullscreen()) set_fullscreen(hwnd, 1);
    RAWINPUTDEVICE rid = {1, 2, 0, hwnd};   /* generic desktop mouse: WM_INPUT while the window is in front */
    RegisterRawInputDevices(&rid, 1, sizeof rid);
    pointer_update(hwnd, 0, 0);
    renderer = rx_start(hwnd);
    if (!renderer) {   /* (claysong) the game ends at once, as on Linux (host/posix/display_sdl.c renderer_main): behind a black
                          window it played on until the player closed it. The window after it reads this line */
        hos_log("display: the renderer did not start: the game ends, and the window after it says why");
        hos_log_flush();
        void hos_crash_clean_end(void);
        hos_crash_clean_end();
        ExitProcess(1);
    }
    SetEvent(renderer_up);
    SetTimer(hwnd, 1, 250, NULL);
    MSG m;
    while (GetMessageA(&m, NULL, 0, 0) > 0) {
        TranslateMessage(&m);
        DispatchMessageA(&m);
    }
    return 0;
}

/* (claysong) The game's first work for the GPU waits for the renderer. It ran beside the renderer's start, and what it submitted while the
   shaders were being prepared (80 s on a first start) was lost: that run had no ambient light, black foliage and dark characters. The
   game itself goes on starting as it did: held at the start instead, it left holes in the ground */
void hos_renderer_wait(void) {
    if (env_on("HOS_NO_RENDERER_WAIT")) return;   /* (=0: the wait, as without it) */   /* (a test: the game's first GPU work no longer waits for the renderer, as before lighting-fix) */
    if (renderer_up) WaitForSingleObject(renderer_up, INFINITE);
}

void hos_display_start(void) {
    if (env_on("HOS_HEADLESS")) {   /* no window: the renderer still draws, offscreen (screenshots, frame dumps) */
        rx_start(NULL);
        /* The renderer's startup may attach/free a console, which resets Windows' console handlers.
           Install the stop route afterwards; it needs neither a rendered frame nor the game's input loop. */
        int hos_windows_stop_start(void);
        if (!hos_windows_stop_start()) hos_log("stop: windowless stop route unavailable; use the control bridge");
        return;
    }
    renderer_up = CreateEventA(NULL, TRUE, FALSE, NULL);
    if (!renderer_up) display_start_failed("CreateEventA");
    HANDLE thread = CreateThread(NULL, 0, display_main, NULL, 0, NULL);
    if (!thread) display_start_failed("CreateThread");
    CloseHandle(thread);
}
