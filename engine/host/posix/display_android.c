/* Claysong Android display & input shim: replaces host/posix/display_sdl.c for the validation APK.
   Uses ANativeWindow + VK_KHR_android_surface directly (no SDL2 dependency) and polls a ctl.txt
   file for automated ADB key presses (e.g. "A", "ENTER", "DOWN", "UP", "B"). */
#include "../cs_sym.h"
#include "../hos.h"
#include "../display_pointer.h"
#include "../background_pause.h"
#include "../../gpu/vk/vk_api.h"
#include <windows.h>
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <android/native_window.h>
#include <android/log.h>

#define CLOG(...) __android_log_print(ANDROID_LOG_INFO, "Claysong", __VA_ARGS__)

int rx_start(void *hwnd);
void rx_resize(int width, int height);
void rx_close_asked(void);
int rx_start_failure_claim(void);
void hos_window_closed_exit(void);
void hos_restart_ask(void);
void hos_vk_note_key_press(unsigned key);
int game_teleport_ask(int index);
void game_live_cheat(int action);
int game_setting_get(const char *key);
void game_setting_set(const char *key, int value);
void hos_android_set_ctl_rstick(int32_t rx, int32_t ry);

__attribute__((visibility("default"))) volatile LONG64 hos_present_count;
__attribute__((visibility("default"))) volatile uint8_t hos_posix_keys[256];
__attribute__((visibility("default"))) volatile int hos_posix_window[4] = {1, 1280, 720, 1};
__attribute__((visibility("default"))) volatile int hos_posix_bridge_held;

static ANativeWindow *g_window;
static ANativeWindow *g_surface_window;   /* (the window the renderer's VkSurface was made for: android_create_surface) */
static volatile int g_width = 1280, g_height = 720;
static volatile int g_close_asked, g_restart_asked;
static HANDLE g_renderer_up;
static char g_ctl_path[512];
static volatile LONG g_key_until[256];

void hos_android_set_window(void *native_window, int width, int height) {
    ANativeWindow *prev_window = g_window;
    int prev_w = g_width, prev_h = g_height;
    g_window = (ANativeWindow *)native_window;
    if (width > 0) g_width = width, hos_posix_window[1] = width;
    if (height > 0) g_height = height, hos_posix_window[2] = height;
    __atomic_store_n(&hos_posix_window[0], native_window != NULL, __ATOMIC_RELEASE);
    if (native_window && g_renderer_up && WaitForSingleObject(g_renderer_up, 0) == WAIT_OBJECT_0) {
        /* (claysong) a new window: the renderer's VkSurface is still the old window's, dead. The next present drops it and
           makes surface and swapchain for this one in that same present (gpu/vk/vk_replay.cpp rx_vk_window_replaced),
           not a lost present first. An older renderer without it: the lost-surface path, a frame or two later */
        static void (*replaced)(void);
        if (!replaced) replaced = (void (*)(void))cs_sym("rx_vk_window_replaced");
        if (native_window != g_surface_window && replaced) replaced();
        if (native_window != prev_window || g_width != prev_w || g_height != prev_h) rx_resize(g_width, g_height);
    }
    hos_background_focus_changed();   /* (HOS_PAUSE_NO_SURFACE: a held game looks again now, host/background_pause.c) */
}

/* ctl.txt (test harness control: teleports, PAN, input) only with CLAYSONG_ADB_CTL=1 (launcher's
   Advanced > ADB control); off: the file is never opened. Called once per run, after env.txt is loaded. */
void hos_android_set_ctl_path(const char *path) {
    const char *e = getenv("CLAYSONG_ADB_CTL");
    const int on = e && !strcmp(e, "1");
    hos_log(on ? "adb control: on" : "adb control: off (CLAYSONG_ADB_CTL unset)");   /* (claysong.log: stderr is already redirected) */
    g_ctl_path[0] = 0;
    if (on && path) snprintf(g_ctl_path, sizeof g_ctl_path, "%s", path);
}

/* Vulkan Android surface creation via loaded Vulkan handle (Turnip via libadrenotools) */
typedef uint32_t VkFlags;
typedef int32_t VkResult;
typedef void *VkInstance;
typedef uint64_t VkSurfaceKHR;
typedef struct {
    int32_t sType; /* VK_STRUCTURE_TYPE_ANDROID_SURFACE_CREATE_INFO_KHR = 1000008000 */
    const void *pNext;
    VkFlags flags;
    ANativeWindow *window;
} VkAndroidSurfaceCreateInfoKHR_t;
typedef void (*PFN_vkVoidFunction_t)(void);
typedef PFN_vkVoidFunction_t (*PFN_vkGetInstanceProcAddr_t)(VkInstance, const char *);
typedef VkResult (*PFN_vkCreateAndroidSurfaceKHR_t)(VkInstance, const VkAndroidSurfaceCreateInfoKHR_t *, const void *, VkSurfaceKHR *);

static int android_create_surface(void *w, void *instance, void *surface_out) {
    (void)w;
    if (!g_window || !instance || !surface_out) return 0;
    HMODULE vk = LoadLibraryA("vulkan-1.dll");
    if (!vk) { CLOG("android_create_surface: LoadLibraryA(vulkan-1.dll) failed"); return 0; }
    PFN_vkGetInstanceProcAddr_t gipa = (PFN_vkGetInstanceProcAddr_t)GetProcAddress(vk, "vkGetInstanceProcAddr");
    if (!gipa) { CLOG("android_create_surface: no vkGetInstanceProcAddr"); return 0; }
    PFN_vkCreateAndroidSurfaceKHR_t fn = (PFN_vkCreateAndroidSurfaceKHR_t)gipa((VkInstance)instance, "vkCreateAndroidSurfaceKHR");
    if (!fn) { CLOG("android_create_surface: no vkCreateAndroidSurfaceKHR"); return 0; }
    VkAndroidSurfaceCreateInfoKHR_t ci = { 1000008000, NULL, 0, g_window };
    VkResult r = fn((VkInstance)instance, &ci, NULL, (VkSurfaceKHR *)surface_out);
    if (r == 0) g_surface_window = g_window;
    CLOG("vkCreateAndroidSurfaceKHR -> %d (win=%p %dx%d)", r, (void *)g_window, g_width, g_height);
    return r == 0;
}

static void android_drawable_size(void *w, int *width, int *height) {
    (void)w;
    if (g_window) {
        int aw = ANativeWindow_getWidth(g_window);
        int ah = ANativeWindow_getHeight(g_window);
        if (aw > 0 && ah > 0) g_width = aw, g_height = ah;
    }
    *width = g_width;
    *height = g_height;
}

static int android_refresh_mhz(void *w) { (void)w; return 120000; }

static void android_desktop_size(void *w, int *width, int *height) {
    android_drawable_size(w, width, height);
}

static MkwVkWindow vk_window = {
    MKWVK_WINDOW_VERSION, android_create_surface, android_drawable_size, NULL, android_refresh_mhz, android_desktop_size
};

static DWORD WINAPI renderer_main(void *p) {
    (void)p;
    CLOG("renderer_main: starting rx_start (%s)", g_window ? "window" : "offscreen");
    const int ok = rx_start(g_window ? &vk_window : NULL);
    CLOG("renderer_main: rx_start -> %d", ok);
    if (!ok) {
        if (!rx_start_failure_claim()) return 0;
        hos_log("display: renderer failed to start");
        hos_log_flush();
        ExitProcess(1);
    }
    SetEvent(g_renderer_up);
    return 0;
}

static void poll_ctl_file(void) {
    const LONG now = (LONG)GetTickCount();
    int any = 0;
    for (int i = 0; i < 256; i++) {
        const LONG u = __atomic_load_n(&g_key_until[i], __ATOMIC_ACQUIRE);
        if (u && (LONG)(u - now) > 0) {
            hos_posix_keys[i] = 1;
            any = 1;
        } else if (u) {
            __atomic_store_n(&g_key_until[i], 0, __ATOMIC_RELEASE);
            hos_posix_keys[i] = 0;
        }
    }
    hos_posix_bridge_held = any;
    if (!g_ctl_path[0]) return;
    FILE *f = fopen(g_ctl_path, "r");
    if (!f) return;
    char buf[128] = {0};
    if (fgets(buf, sizeof buf, f)) {
        fclose(f);
        unlink(g_ctl_path);
        int sgsr_mode = -1;
        if (!strncasecmp(buf, "SGSR0", 5) || !strncasecmp(buf, "OFF", 3)) sgsr_mode = 0;
        else if (!strncasecmp(buf, "SGSR1", 5)) sgsr_mode = 1;
        else if (!strncasecmp(buf, "SGSR2", 5)) sgsr_mode = 2;
        else if (!strncasecmp(buf, "UPSCALER:", 9)) sgsr_mode = atoi(buf + 9);
        if (sgsr_mode >= 0 && sgsr_mode <= 2) {
            typedef void (*set_sgsr_fn)(int);
            static set_sgsr_fn fn = NULL;
            if (!fn) fn = (set_sgsr_fn)cs_sym("mkwvk_set_sgsr_mode");
            if (fn) {
                fn(sgsr_mode);
                CLOG("ctl.txt upscaler mode=%d", sgsr_mode);
            } else {
                CLOG("ctl.txt upscaler mode=%d (mkwvk_set_sgsr_mode not found)", sgsr_mode);
            }
            return;
        }
        if (!strncasecmp(buf, "TELEPORT:", 9)) {
            char *end = NULL;
            long dest = strtol(buf + 9, &end, 10);
            if (end != buf + 9 && dest >= 0 && dest <= 255) {
                int ticket = game_teleport_ask((int)dest);
                CLOG("ctl.txt teleport dest=%ld ticket=%d", dest, ticket);
            } else {
                CLOG("ctl.txt invalid teleport: '%s'", buf);
            }
            return;
        }
        if (!strncasecmp(buf, "HOUR:", 5)) {
            char *end = NULL;
            long hour = strtol(buf + 5, &end, 10);
            if (end != buf + 5 && (*end == '\0' || *end == '\n' || *end == '\r' || *end == ' ' || *end == '\t') &&
                hour >= 0 && hour <= 23) {
                if (game_setting_get("debug_tools")) {
                    game_live_cheat(100 + (int)hour);
                    CLOG("ctl.txt hour=%ld (game_live_cheat %d)", hour, 100 + (int)hour);
                } else {
                    game_setting_set("debug_tools", 1);
                    game_setting_set("clock_hour", (int)hour);
                    game_setting_set("set_time", 1);
                    CLOG("ctl.txt hour=%ld (enabled debug_tools + set_time)", hour);
                }
            } else {
                CLOG("ctl.txt invalid hour: '%s'", buf);
            }
            return;
        }
        if (!strncasecmp(buf, "RSTICK:", 7)) {
            char *end = NULL;
            long rx = strtol(buf + 7, &end, 10);
            if (end != buf + 7 && (*end == ',' || *end == ' ' || *end == '\t')) {
                char *end2 = NULL;
                long ry = strtol(end + 1, &end2, 10);
                if (end2 != end + 1) {
                    hos_android_set_ctl_rstick((int32_t)rx, (int32_t)ry);
                    CLOG("ctl.txt rstick rx=%ld ry=%ld", rx, ry);
                    return;
                }
            }
            CLOG("ctl.txt invalid rstick: '%s'", buf);
            return;
        }
        if (!strncasecmp(buf, "PAN:", 4)) {
            int on = atoi(buf + 4) != 0;
            hos_android_set_ctl_rstick(on ? 32767 : 0, 0);
            CLOG("ctl.txt pan=%d (rstick %d,0)", on, on ? 32767 : 0);
            return;
        }
        int vk = 0;
        if (!strncasecmp(buf, "A", 1) || !strncasecmp(buf, "ENTER", 5) || !strncasecmp(buf, "SPACE", 5)) vk = 'E';
        else if (!strncasecmp(buf, "B", 1) || !strncasecmp(buf, "ESC", 3)) vk = VK_ESCAPE;
        else if (!strncasecmp(buf, "UP", 2)) vk = VK_UP;
        else if (!strncasecmp(buf, "DOWN", 4)) vk = VK_DOWN;
        else if (!strncasecmp(buf, "LEFT", 4)) vk = VK_LEFT;
        else if (!strncasecmp(buf, "RIGHT", 5)) vk = VK_RIGHT;
        else if (!strncasecmp(buf, "VK:", 3)) vk = atoi(buf + 3);
        if (vk > 0 && vk < 256) {
            LONG until = (LONG)(GetTickCount() + 180);
            __atomic_store_n(&g_key_until[vk], until ? until : 1, __ATOMIC_RELEASE);
            hos_posix_keys[vk] = 1;
            hos_vk_note_key_press((unsigned)vk);
            CLOG("ctl.txt key vk=%d", vk);
        }
    } else {
        fclose(f);
    }
}

int hos_display_init(void) {
    g_renderer_up = CreateEventA(NULL, TRUE, FALSE, NULL);
    return 1;
}
void hos_display_start(void) {
    if (!g_renderer_up) g_renderer_up = CreateEventA(NULL, TRUE, FALSE, NULL);
    CreateThread(NULL, 0, renderer_main, NULL, 0, NULL);
}
void hos_renderer_wait(void) {
    if (g_renderer_up) WaitForSingleObject(g_renderer_up, INFINITE);
}
void hos_display_loop(void) {
    while (!__atomic_load_n(&g_close_asked, __ATOMIC_ACQUIRE)) {
        poll_ctl_file();
        usleep(16000);
    }
    rx_close_asked();
    hos_window_closed_exit();
}
void hos_display_wait_windowless(HANDLE game) {
    if (game) WaitForSingleObject(game, INFINITE);
}
int hos_display_owns_sdl(void) { return 0; }
void hos_display_first_frame(void) {
    static unsigned n = 0;
    n++;
    if (n == 1 || (n % 120) == 0) CLOG("display: frame %u presented", n);
}
void hos_display_cursor(uint32_t shape) { (void)shape; }
void hos_display_paste(void) {}
void hos_display_text_area(void) {}
void hos_display_clipboard(void) {}
int hos_display_push_key(int scancode) { (void)scancode; return 0; }
int hos_display_pointer(int action, int x, int y, uint32_t button) { (void)action; (void)x; (void)y; (void)button; return 0; }
void hos_display_fullscreen(int on) { (void)on; }
void hos_display_menu_mouse(int open) { (void)open; }
void hos_display_close(void) { __atomic_store_n(&g_close_asked, 1, __ATOMIC_RELEASE); }
void hos_display_restart(void) { __atomic_store_n(&g_restart_asked, 1, __ATOMIC_RELEASE); }
int hos_window_minimized(void) { return 0; }
int hos_mouse_take(int32_t *dx, int32_t *dy) { *dx = 0; *dy = 0; return 0; }
int hos_mouse_in_game_menu(void) { return 0; }
void hos_mouse_give_back(int32_t dx, int32_t dy) { (void)dx; (void)dy; }
int hos_mouse_pointer(MkwVkPointer *out) { if (out) memset(out, 0, sizeof *out); return 0; }
void hos_monitor_prepare(void) {}
int backtrace(void **buf, int size) { (void)buf; (void)size; return 0; }
