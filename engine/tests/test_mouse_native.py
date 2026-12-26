"""Native mouse look's host half (host/mouse_native.c) and its wiring.

The turn itself, the player camera's yaw and pitch from the mouse's motion, is game/crates/game-core's camera::mouse, with its
game-free tests there (cargo test -p game-core camera::mouse). The camera's update (f_80644c80, its entry: the hook site
camera.update) calls it through the core's engine callback (game/crates/game-core's engine.rs), unless a camera rig drives the
player's facing that frame. What the host keeps is checked here, compiled on its own: the switches and the menu's rows
(Mouse camera, option 6; Invert mouse vertical, 8; horizontal, 61), the mouse's motion with a
test script's (a mod's pointer capture leaves it alone), and the handshake with the controller's reads: until the camera
has run, or 150 ms after it last did, or while its state is not 3 or 4 or the game holds a button it takes the right
stick for (hos_mouse_native_free), the motion is the right stick's (hos_mouse_native gives -1).
python -I -B tests/test_mouse_native.py [--cc clang] [--cargo cargo]   (Linux: host/posix's windows.h)
"""
import argparse
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parent))   # (tests/area_settings.py: python -I leaves this folder off the path)
from area_settings import HOS_SETTING_C   # noqa: E402

# (env_on, the switches' rule, before the code cut out of the sources: gpu/vk/compat/claysong_env.h)
ENV_ON_H = str(Path(__file__).resolve().parents[1] / "gpu" / "vk" / "compat" / "claysong_env.h")

ROOT = Path(__file__).resolve().parents[1]
RUN_ALL_ARGS = ["--cc", "{clang}", "--cargo", "{cargo}"]
CC = "clang"   # (the hook's fixture's compiler, --cc: main() sets it)

HOS_H = r"""
#pragma once
#include <stdint.h>
#include <stddef.h>
extern uint8_t *fake_heap;
#define HOS_HEAP_BASE 0x1000000000ULL
#define GP(a) ((void *)(fake_heap + ((uint64_t)(a) - HOS_HEAP_BASE)))
#define G64(a) (*(uint64_t *)GP(a))
#define HOS_GUEST_SPACE (1ULL << 39)
extern uint64_t hos_heap_size;
void hos_log(const char *fmt, ...);
int64_t hos_now_ns(void);
"""

FIXTURE = r"""
#include "hos.h"
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <windows.h>
uint8_t *fake_heap;
uint64_t hos_heap_size = 64 * 4096;
static int64_t clock_ns = 1000000000LL;
void hos_log(const char *fmt, ...) { va_list a; va_start(a, fmt); vfprintf(stderr, fmt, a); va_end(a); fputc(10, stderr); }
int64_t hos_now_ns(void) { return clock_ns; }
static int32_t move_x, move_y, script_x, script_y;
static int captured = 1, scripted, pointer_held, menu_invert, menu_invert_x, menu_native = 1;
int setting_value(const char *field, int otherwise) {
    return !strcmp(field, "invert_mouse_vertical") ? menu_invert : !strcmp(field, "invert_mouse_horizontal") ? menu_invert_x
         : !strcmp(field, "mouse_camera") ? menu_native : otherwise;
}
int hos_mouse_take(int32_t *dx, int32_t *dy) { *dx = move_x, *dy = move_y; move_x = move_y = 0; return captured; }
void hos_mouse_give_back(int32_t dx, int32_t dy) { move_x += dx, move_y += dy; }
int hos_script_mouse_take(int32_t *dx, int32_t *dy) { *dx = script_x, *dy = script_y; script_x = script_y = 0; return scripted; }
int hos_pointer_held(void) { return pointer_held; }
int hos_mouse_native(void);
void hos_mouse_native_free(int free);
void hos_mouse_native_stick(int held);
int hos_mouse_cam_on(void);
int hos_mouse_cam_invert(int axis);
void hos_mouse_cam_away(void);
int hos_mouse_cam_ran(int32_t state);
int hos_mouse_cam_free(void);
int hos_mouse_cam_held(void);
int hos_mouse_cam_take(int32_t *dx, int32_t *dy);
static int fails;
#define CHECK(c) do { if (!(c)) { printf("FAIL line %d: %s\n", __LINE__, #c); fails++; } } while (0)
int main(void) {
    fake_heap = (uint8_t *)calloc(64, 4096);
    move_x = 5, move_y = 3;
    CHECK(hos_mouse_native() == -1);   /* no camera has run yet: the stick takes it */
    CHECK(move_x == 5 && move_y == 3);
    CHECK(hos_mouse_cam_on() == 1 && !hos_mouse_cam_invert(0) && !hos_mouse_cam_invert(1));
    CHECK(hos_mouse_cam_ran(4) == 1);   /* the first run: stale, the mouse starts from the camera's angles */
    CHECK(hos_mouse_cam_free() == 1 && hos_mouse_native() == 1 && move_x == 5);   /* the camera's: the motion stays for it */
    clock_ns += 16666667;
    CHECK(hos_mouse_cam_ran(3) == 0);   /* ran a frame ago */
    int32_t dx, dy;
    CHECK(hos_mouse_cam_take(&dx, &dy) == 1 && dx == 5 && dy == 3 && move_x == 0);
    script_x = 2, scripted = 1, captured = 0, move_x = 1;
    CHECK(hos_mouse_cam_take(&dx, &dy) == 1 && dx == 3 && dy == 0);   /* a test script's motion added (MX=) */
    scripted = 0, captured = 1;
    pointer_held = 1, move_x = 7;
    CHECK(hos_mouse_cam_take(&dx, &dy) == 0 && dx == 0 && move_x == 7);   /* a mod's pointer capture: left alone */
    pointer_held = 0, move_x = 0;
    hos_mouse_native_stick(1);
    CHECK(hos_mouse_cam_held() == 1);
    hos_mouse_native_stick(0);
    CHECK(hos_mouse_cam_held() == 0);
    hos_mouse_native_free(0);   /* a button the game takes the stick for */
    CHECK(hos_mouse_cam_free() == 0 && hos_mouse_native() == -1);
    hos_mouse_native_free(1);
    captured = 0;
    CHECK(hos_mouse_native() == 0);   /* not captured: nothing */
    captured = 1;
    hos_mouse_cam_ran(1);   /* (another state is never handed to ran; the free look still asks for 3 or 4) */
    CHECK(hos_mouse_cam_free() == 0);
    hos_mouse_cam_ran(3);
    hos_mouse_cam_away();   /* another camera draws: the stick at once */
    CHECK(hos_mouse_native() == -1);
    clock_ns += 16666667;
    CHECK(hos_mouse_cam_ran(3) == 1);   /* back: stale */
    clock_ns += 200000000LL;   /* no camera for 200 ms (the pause menu): the stick again */
    CHECK(hos_mouse_native() == -1 && hos_mouse_cam_ran(4) == 1);
    menu_invert = menu_invert_x = 1;
    CHECK(hos_mouse_cam_invert(0) && hos_mouse_cam_invert(1));
    menu_native = 2;   /* the menu's Mouse camera off */
    CHECK(hos_mouse_cam_on() == 0);
    if (!fails) printf("PASS\n");
    return fails != 0;
}
"""


class MouseNativeTests(unittest.TestCase):
    def test_the_camera_update_calls_it_first(self):
        """the camera's update hands the camera to the mouse look at its entry: the hook site camera.update (the text
        patch it replaced put the same call first in f_80644c80)"""
        sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves this folder off the path)
        from sitecheck import site
        x = site("camera.update", "f_80644c80")
        self.assertIn("x0:ptr:camera", x.args)
        # (the core's engine callback, game/crates/game-core's engine.rs: x0 to camera::mouse::update)
        root = Path(__file__).resolve().parents[1]
        engine = (root / "game" / "crates" / "game-core" / "src" / "engine.rs").read_text(encoding="utf-8")
        on_update = engine[engine.index("fn on_camera_update("):]
        on_update = on_update[:on_update.index("\n}\n")]
        self.assertIn('rust("camera.update", on_camera_update)', engine)
        # (x0 to the mouse look, unless a camera rig drives the player's facing that frame: one or the other, never both)
        self.assertIn("let camera = cx.guest().x(layout::MOUSE_CAMERA_REG);", on_update)
        self.assertIn("if !crate::camera::facing_hook(camera) {\n        crate::camera::mouse::update(camera);\n    }\n    0",
                      on_update)
        self.assertIn("pub const MOUSE_CAMERA_REG: usize = 0;",
                      (root / "game" / "crates" / "game-core" / "src" / "layout" / "engine.rs").read_text(encoding="utf-8"))
        self.assertFalse(x.can_return)   # (the update runs on: the hook only looks)

    def test_the_host_half(self):
        if sys.platform == "win32":
            self.skipTest("host/posix's windows.h stands in for Windows here")
        compiler = shutil.which("gcc") or shutil.which("clang")
        if not compiler:
            self.skipTest("no C compiler")
        with tempfile.TemporaryDirectory(prefix="claysong-mouse-native-") as tmp:
            tmp = Path(tmp)
            (tmp / "hos.h").write_text(HOS_H, encoding="utf-8")
            # (#2434: a stand-in host/game_settings.h: the game's snapshot by field, the fixture's settings by key)
            (tmp / "game_settings.h").write_text("#pragma once\n" + HOS_SETTING_C,
                                                 encoding="utf-8")
            # (beside the stand-in hos.h, so its #include "hos.h" finds that one)
            shutil.copy(ROOT / "host" / "mouse_native.c", tmp / "mouse_native.c")
            (tmp / "t.c").write_text(FIXTURE, encoding="utf-8")
            binary = tmp / "t"
            build = subprocess.run([compiler, "-std=gnu11", "-include", ENV_ON_H, "-Wall", "-Werror", "-O1", "-g", "-I", str(tmp), "-I", str(ROOT / "host" / "posix"),
                                    str(tmp / "t.c"), str(tmp / "mouse_native.c"), "-o", str(binary), "-lm"],
                                   text=True, capture_output=True)
            self.assertEqual(build.returncode, 0, build.stderr)
            run = subprocess.run([str(binary)], text=True, capture_output=True, timeout=30)
            self.assertEqual(run.returncode, 0, run.stdout + run.stderr)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cc", default="clang")
    parser.add_argument("--cargo")
    args, rest = parser.parse_known_args()
    sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves this folder off the path)
    import sitehooks
    sitehooks.use(args.cc, args.cargo)
    CC = args.cc
    raise SystemExit(unittest.main(argv=[sys.argv[0], *rest], verbosity=1))
