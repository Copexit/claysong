"""Game-free: on Windows the game's test mode (`--mod-tests <folder>`, `HOS_MOD_TESTS`) reads its folder inside the
sandbox only once the broker's file layer is in.

The test mode's start (game_start_args, game/crates/longshot-game/src/mod_tests.rs) looks at the folder it is given (has
it mod.toml? else the mods in it) and sets CLAYSONG_DEV_MODS from what it found. On Windows the sandboxed game is the
same program started again inside an AppContainer (host/sandbox_windows.c), and that confined process reaches the
player's folders through the broker, whose file layer hos_sandbox_start installs. A start that runs before it sees a
folder outside the game's own grants as empty, and sets CLAYSONG_DEV_MODS empty over the outer process's: the run
finds "no mod to test" in any folder but one the container could read by itself.

This compiles the Windows start of host/hos_main.c's main (from the line that begins it to the window's DPI setting),
cut out of the real source, with stand-ins that record the order, and checks each kind of run:

- outside the container, sandboxed but not started confined by the builder: the test mode's start comes before
  hos_sandbox_start, which ends the start, once;
- inside the container: it comes after hos_sandbox_start, once the file layer is in, once;
- the sandbox off (HOS_SANDBOX=0): it comes before, once;
- a start that ends the run (2: a path too long) ends it, inside the container too.

It does not check the file layer itself (tests/test_builder_files_wine.py) nor the test mode's plan
(mod_tests.rs' own tests), nor Linux, whose sandbox confines the same process after the start.

    python -I tests/test_sandbox_test_mode_start.py [--cc clang]
"""
import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from srccut import between  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]

FIXTURE = r'''
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifndef _WIN32
#define _WIN32
#endif
#define CHECK(x) do { if (!(x)) { fprintf(stderr, "FAIL (%s): %s\n", scenario, #x); exit(1); } } while (0)
static const char *scenario = "";
static int container, sandbox_on, layer, start_code;
static int args_calls, args_layer, args_order, sandbox_order, order;
void hos_sandbox_probe(void) {}
void hos_start_mark(const char *what) { (void)what; }
static int started_by_builder(void) { return 1; }
static void wait_for_debugger(void) {}
int game_mod_tool(int argc, char **argv) { (void)argc; (void)argv; return -1; }
static int game_module_first(int argc, char **argv) { (void)argc; (void)argv; return 1; }
static int narrow_paths_ok(int argc, char **argv) { (void)argc; (void)argv; return 1; }
static void hand_over(int argc, char **argv) { (void)argc; (void)argv; }
static void bc_claim(void) {}
void hos_game_layout(void) {}
void hos_relaunch_keep_env(void) {}
static void load_claysong_env(void) {}
static void profile_start_slot(void) {}
static void hos_profiling_env(void) {}
void hos_options_choose(void) {}
static void user_dir_early(void) {}
int hos_save_dir_choose(void) { return 1; }
int hos_sandbox_in_container(void) { return container; }
/* (the test mode's start: it reads its folder, which inside the container only the broker's file layer reaches) */
int game_start_args(int argc, char **argv) {
    (void)argc; (void)argv;
    args_calls++, args_layer = layer, args_order = ++order;
    return start_code;
}
/* outside: a game the builder did not confine ends the start (-1), or HOS_SANDBOX=0 (0); inside: the file layer in, 0 */
int hos_sandbox_start(int argc, char **argv) {
    (void)argc; (void)argv;
    sandbox_order = ++order;
    if (container) { layer = 1; return 0; }
    return sandbox_on ? -1 : 0;
}
int hos_sandbox_exit_code(void) { return 7; }
static int start(int argc, char **argv) {
WINDOWS_START
#endif
    return 0;
}
static int run(const char *name, int in_container, int on, int code) {
    scenario = name, container = in_container, sandbox_on = on, start_code = code;
    layer = args_calls = args_layer = args_order = sandbox_order = order = 0;
    char *argv[] = {"claysong", "--mod-tests", "C:\\mods\\nav-probe", NULL};
    return start(3, argv);
}
int main(void) {
    CHECK(run("outside, sandboxed, not confined by the builder", 0, 1, -1) == 1);
    CHECK(args_calls == 1 && args_order < sandbox_order);
    CHECK(run("inside the container", 1, 1, -1) == 0);
    CHECK(args_calls == 1);
    CHECK(args_order > sandbox_order);
    CHECK(args_layer);
    CHECK(run("the sandbox off", 0, 0, -1) == 0);
    CHECK(args_calls == 1 && args_order < sandbox_order);
    CHECK(run("a path too long, outside", 0, 1, 2) == 2);
    CHECK(sandbox_order == 0);
    CHECK(run("a path too long, inside the container", 1, 1, 2) == 2);
    CHECK(args_calls == 1);
    puts("ok: the test mode's start reads its folder before the sandbox outside it, after the file layer inside it");
    return 0;
}
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cc", default=os.environ.get("CC") or shutil.which("clang") or "cc")
    args = parser.parse_args()
    source = (ROOT / "host/hos_main.c").read_text(encoding="utf-8")
    cut = between(source, "#ifdef _WIN32   /* (the Windows start; Linux's main below does its own) */",
                  "    {   // (the whole process, not only the window's thread")
    with tempfile.TemporaryDirectory(prefix="sandbox-test-mode-start-") as tmp:
        c = Path(tmp) / "test.c"
        c.write_text(FIXTURE.replace("WINDOWS_START", cut), encoding="utf-8")
        exe = Path(tmp) / "start.exe"
        subprocess.run([args.cc, "-std=c11", "-Wall", "-Wextra", "-Werror", "-Wno-unused-function", str(c), "-o", str(exe)],
                       check=True)
        subprocess.run([str(exe)], check=True)


if __name__ == "__main__":
    main()
