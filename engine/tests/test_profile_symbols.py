"""A profile folder (HOS_PROFILE=1) carries the renderer's symbols, so a tester's zip is named anywhere: host/profiling.c writes
`symbols` ("<hex offset> <name>" lines of longshot_vk.so's functions, read from the ELF itself, no binutils) and
scripts/profiling/symbols.py, folder.py and perf.py read it. The game module (`claysong`) is never in it: nothing made from the
game leaves the PC.

The symbols code is cut out of profiling.c and compiled with a stub beside a small longshot_vk.so (and a stand-in game module
whose symbols must stay out); its file is compared with nm's, read back through symbols.py, and a folder without the renderer
gets the note instead. Then the source checks (the thread is started, only the renderer's files are named).

python -I -B tests/test_profile_symbols.py
"""
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(ROOT / "scripts"))
from srccut import between, block  # noqa: E402
from profiling import folder, symbols  # noqa: E402

DRIVER = r'''
#include <elf.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#define MAX_PATH 4096
#define SEP_S "/"
#define DWORD unsigned
#define WINAPI
static char prof_dir[MAX_PATH + 64];
static void in_dir(char *out, size_t cap, const char *name) { snprintf(out, cap, "%%s" SEP_S "%%s", prof_dir, name); }
%s
int main(int argc, char **argv) {
    snprintf(prof_dir, sizeof prof_dir, "%%s", argv[1]);
    symbols_collect();
    return 0;
}
'''

VK = "int vk_alpha(int x) { return x + 1; }\nint vk_beta(int x) { return vk_alpha(x) * 2; }\n"
VK_CPP = "namespace mkwvk { int gamma(int x) { return x - 1; } }\n"
GAME = "int game_secret_fn(int x) { return x ^ 0x5a; }\n"


def need(ok, what):
    if not ok:
        raise SystemExit("profile symbols: " + what)


def shared(cc, src, out, tmp):
    c = tmp / ("src.cpp" if cc == "g++" else "src.c")
    c.write_text(src, encoding="utf-8")
    subprocess.run([cc, "-shared", "-fPIC", "-O0", "-o", str(out), str(c)], check=True, capture_output=True)


def writer(tmp):
    prof = (ROOT / "host/profiling.c").read_text(encoding="utf-8")
    cut = between(prof, "static void symbols_note(const char *why) {", "static DWORD WINAPI symbols_thread(void *p) {")
    (tmp / "driver.c").write_text(DRIVER % cut, encoding="utf-8")
    game = tmp / "game"
    game.mkdir()
    subprocess.run(["gcc", "-Wall", "-Werror", "-o", str(game / "driver"), str(tmp / "driver.c")], check=True, capture_output=True)
    return game


def run_driver(game, prof):
    prof.mkdir(exist_ok=True)
    subprocess.run([str(game / "driver"), str(prof)], check=True, capture_output=True)
    return (prof / "symbols").read_text(encoding="utf-8")


def written():
    if os.name == "nt":   # (profiling.c reads Windows' symbols from the linker map, not an ELF: elf.h is Linux's)
        print("profile symbols: the ELF reader is Linux's: the compiled check is left out on Windows")
        return
    if not (shutil.which("gcc") and shutil.which("g++") and shutil.which("nm")):
        print("profile symbols: no gcc, g++ or nm here: the compiled check is left out")
        return
    with tempfile.TemporaryDirectory() as t:
        tmp = Path(t)
        game = writer(tmp)
        # no renderer beside the game: the note, which the readers take as no symbols
        text = run_driver(game, tmp / "p0")
        need(text.startswith("# no symbols: ") and text.count("\n") == 1, "no renderer did not give the one-line note: " + text)
        need(not symbols.has_symbols_file(str(tmp / "p0" / "symbols")), "the note counts as symbols")
        # the renderer (C and C++ names) and a game module whose names must stay out
        shared("gcc", VK, game / "a.so", tmp)
        shared("g++", VK + VK_CPP, game / "longshot_vk.so", tmp)
        shared("gcc", GAME, game / "claysong", tmp)
        text = run_driver(game, tmp / "p1")
        need(text.startswith("# module longshot_vk.so\n"), "the file does not name the renderer's module")
        need("game_secret_fn" not in text, "the game module's symbols are in the file")
        rows = [l.split(" ", 1) for l in text.splitlines() if not l.startswith("#")]
        offs = [int(a, 16) for a, _ in rows]
        need(offs == sorted(offs) and rows, "the symbols are not sorted by offset")
        nm = subprocess.run(["nm", "--defined-only", str(game / "longshot_vk.so")], capture_output=True, text=True,
                            check=True).stdout.splitlines()
        want = sorted((int(l.split()[0], 16), l.split()[2]) for l in nm if l.split()[1] in "tTwW")
        need(sorted((int(a, 16), n) for a, n in rows) == want, "the symbols are not nm's functions: %r vs %r" % (rows, want))
        need(any(n.startswith("_ZN5mkwvk5gammaEi") for _, n in rows), "the C++ function is missing")
        # read back: the frame at an offset inside vk_beta is named, demangled, from the folder alone
        beta = next(int(a, 16) for a, n in rows if n.startswith("_Z7vk_beta"))
        names = symbols.Names(str(tmp / "p1"))
        need(names.frame("longshot_vk.so+%x" % (beta + 1)) in ("longshot_vk:vk_beta(int)", "longshot_vk:vk_beta"), "the folder's symbols do not name a frame: "
             + names.frame("longshot_vk.so+%x" % (beta + 1)))
        need(names.frame("claysong+10") == "claysong+10", "the game module's frame got a name")
        need(folder.default_maps(str(tmp / "p1")) == str(tmp / "p1"), "report does not use the folder's own symbols")
        if shutil.which("c++filt"):
            gamma = next(int(a, 16) for a, n in rows if "gamma" in n)
            need("mkwvk::gamma" in names.frame("longshot_vk.so+%x" % gamma), "a C++ name is not demangled")


def sources():
    prof = (ROOT / "host/profiling.c").read_text(encoding="utf-8")
    need("CreateThread(NULL, 0, symbols_thread, NULL, 0, NULL);" in block(prof, "void hos_profiling_start(void)"),
         "the profiling start does not write the symbols")
    cut = between(prof, "static void symbols_note(const char *why) {", "static DWORD WINAPI symbols_thread(void *p) {")
    need(not re.search(r'"claysong(\.exe|\.map|\.so)?"', cut) and "claysong.exe" not in cut and "claysong.map" not in cut,
         "the symbols code names the game module")
    need('"longshot_vk.so"' in cut and '"longshot_vk.map"' in cut, "the symbols code does not read the renderer's files")
    doc = (ROOT / "docs/dev/reference/profiling.md").read_text(encoding="utf-8")
    need("`symbols`" in doc, "docs/dev/reference/profiling.md does not name the symbols file")


if __name__ == "__main__":
    sources()
    written()
    print("profile symbols: ok")
