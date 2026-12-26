"""The builder's file service run for real under Wine (build_core::files_windows serving, through the build-core example
files_serve_wine), and the game's side of it: host/hos_file_windows.c over the game's own client (builder_connection's slots.rs
and files.rs, built alone as build-core's example files_client_wine, a static library); the policy alone is
build_core::files_rules' tests. The server holds the roots (a game folder read, its cache\\ written, its language.txt written in
place) and serves its file requests on a message-mode pipe it made and connected itself, as the builder does
(build_core::sandbox_windows pipe_pair: the first instance, its client end passed to the child, its value in
CLAYSONG_BUILDER_PIPES's files slot), and a second
process (not in an AppContainer: Wine has none, nor ACLs) installs the file layer in its import tables and is made to see
every native open refused, as Windows refuses a container's (hos_file_test_force). It then uses the CRT and Win32 as the
game does and checks what it gets:

- fopen of the game folder's file reads its bytes through a handle the builder duplicated into it; a write there refused;
- the cache: a file made with fopen("w"), written, renamed over another with rename/MoveFileExW, its size read back with
  GetFileAttributesExW, removed with remove(); a folder made and removed; FindFirstFile/FindNextFile list the game folder
  (the file, the cache) and a pattern ("*.bin");
- language.txt written in place, never deleted;
- refused: a path outside the roots, a ".." out of the cache, an alternate data stream, a DOS device's name, a rename out
  of the cache, a junction in the cache that points out of it (when Wine can make one);
- a malformed request: answered GAME_BUILDER_E_FRAME, and the connection dropped (no channel here to make another).

    python -I -B tests/test_builder_files_wine.py     (needs CLAYSONG_MINGW, llvm-mingw's folder, wine and cargo; it builds
                                                       the examples for x86_64-pc-windows-gnullvm)
"""
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

CHILD = r"""
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <direct.h>
#include <errno.h>
#include "../game/game.h"
#include "hos_file_windows.h"

/* (files_client_wine's: a request sent as it is) */
int files_test_raw(const uint8_t *payload, size_t n, uint8_t *out, size_t cap, size_t *out_n);

static int failed, checks;
#define CHECK(name, cond) do { checks++; if (cond) printf("ok %s\n", name); else { printf("FAIL %s (error %lu)\n", name, (unsigned long)GetLastError()); failed = 1; } } while (0)

static char root[1024];
static const char *at(const char *rel) {
    static char bufs[8][1200];
    static int k;
    char *b = bufs[k++ & 7];
    snprintf(b, 1200, "%s\\%s", root, rel);
    return b;
}
static long file_size(const char *p) {
    WIN32_FILE_ATTRIBUTE_DATA d;
    return GetFileAttributesExA(p, GetFileExInfoStandard, &d) ? (long)d.nFileSizeLow : -1;
}

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    snprintf(root, sizeof root, "%s", argv[1]);
    /* (the game's client takes the files slot of CLAYSONG_BUILDER_PIPES itself, at its first request) */
    if (!getenv("CLAYSONG_BUILDER_PIPES")) return printf("no builder's pipes\n"), 3;
    CHECK("the layer installed", hos_file_hooks_install());
    CHECK("the exe's imports patched", hos_file_patch_module(GetModuleHandleW(NULL)) == 0);   /* (once: install did them) */
    hos_file_test_force(1);

    FILE *f = fopen(at("game\\image.bin"), "rb");
    char got[32] = {0};
    CHECK("the game folder's file read through the builder", f && fread(got, 1, sizeof got - 1, f) == 11 && !strcmp(got, "image bytes"));
    if (f) fclose(f);
    CHECK("a write in the game folder refused", !fopen(at("game\\image.bin"), "r+b") && errno == EACCES);
    CHECK("a new file in the game folder refused", !fopen(at("game\\new.txt"), "wb"));
    f = fopen(at("game\\cache\\a.tmp"), "wb");
    CHECK("a file made in the cache", f && fwrite("hello cache", 1, 11, f) == 11);
    if (f) fclose(f);
    CHECK("its size", file_size(at("game\\cache\\a.tmp")) == 11);
    f = fopen(at("game\\cache\\b.bin"), "wb");
    if (f) fputs("old", f), fclose(f);
    CHECK("renamed over another (MoveFileExW)", MoveFileExA(at("game\\cache\\a.tmp"), at("game\\cache\\b.bin"), MOVEFILE_REPLACE_EXISTING) &&
                                               file_size(at("game\\cache\\b.bin")) == 11 && file_size(at("game\\cache\\a.tmp")) < 0);
    f = fopen(at("game\\cache\\c.tmp"), "wb");
    if (f) fclose(f);
    CHECK("rename() of the CRT", rename(at("game\\cache\\c.tmp"), at("game\\cache\\d.bin")) == 0 && file_size(at("game\\cache\\d.bin")) == 0);
    CHECK("a folder made", _mkdir(at("game\\cache\\sub")) == 0 && (GetFileAttributesA(at("game\\cache\\sub")) & FILE_ATTRIBUTE_DIRECTORY));
    CHECK("a folder there already", !CreateDirectoryA(at("game\\cache\\sub"), NULL) && GetLastError() == ERROR_ALREADY_EXISTS);
    CHECK("a folder removed", _rmdir(at("game\\cache\\sub")) == 0 && GetFileAttributesA(at("game\\cache\\sub")) == INVALID_FILE_ATTRIBUTES);
    CHECK("a missing file is not found", GetFileAttributesA(at("game\\cache\\none")) == INVALID_FILE_ATTRIBUTES &&
                                         GetLastError() == ERROR_FILE_NOT_FOUND);
    WIN32_FIND_DATAA fd;
    HANDLE h = FindFirstFileA(at("game\\*"), &fd);
    int image = 0, cache = 0, n = 0;
    while (h != INVALID_HANDLE_VALUE) {
        n++;
        image |= !strcmp(fd.cFileName, "image.bin") && fd.nFileSizeLow == 11;
        cache |= !strcmp(fd.cFileName, "cache") && (fd.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY);
        if (!FindNextFileA(h, &fd)) break;
    }
    CHECK("the game folder listed", h != INVALID_HANDLE_VALUE && image && cache && GetLastError() == ERROR_NO_MORE_FILES);
    if (h != INVALID_HANDLE_VALUE) FindClose(h);
    h = FindFirstFileA(at("game\\cache\\*.bin"), &fd);
    n = 0;
    while (h != INVALID_HANDLE_VALUE) {
        n += strstr(fd.cFileName, ".bin") != NULL ? 1 : 100;
        if (!FindNextFileA(h, &fd)) break;
    }
    CHECK("a pattern", n == 2);
    if (h != INVALID_HANDLE_VALUE) FindClose(h);
    CHECK("no match", FindFirstFileA(at("game\\cache\\*.none"), &fd) == INVALID_HANDLE_VALUE && GetLastError() == ERROR_FILE_NOT_FOUND);
    CHECK("removed (remove())", remove(at("game\\cache\\b.bin")) == 0 && file_size(at("game\\cache\\b.bin")) < 0);
    f = fopen(at("game\\language.txt"), "r+b");
    CHECK("language.txt written in place", f && fputs("fr", f) >= 0);
    if (f) fclose(f);
    CHECK("language.txt never deleted", !DeleteFileA(at("game\\language.txt")) && GetLastError() == ERROR_ACCESS_DENIED);
    CHECK("outside the roots", !fopen(at("outside\\secret.txt"), "rb") && GetFileAttributesA(at("outside\\secret.txt")) == INVALID_FILE_ATTRIBUTES);
    CHECK("a .. out of the cache", !fopen(at("game\\cache\\..\\..\\outside\\secret.txt"), "rb"));
    CHECK("an alternate stream", !fopen(at("game\\cache\\x.bin:hidden"), "wb"));
    CHECK("a device's name", !fopen(at("game\\cache\\nul.txt"), "wb") || GetLastError() == ERROR_ACCESS_DENIED);
    f = fopen(at("game\\cache\\e.bin"), "wb");
    if (f) fclose(f);
    CHECK("a rename out of the cache", !MoveFileExA(at("game\\cache\\e.bin"), at("game\\e.bin"), 0) &&
                                       !MoveFileExA(at("game\\cache\\e.bin"), at("outside\\e.bin"), 0));
    if (GetFileAttributesA(at("game\\cache\\esc")) != INVALID_FILE_ATTRIBUTES) {
        CHECK("a junction out of the cache", !fopen(at("game\\cache\\esc\\secret.txt"), "rb") && !fopen(at("game\\cache\\esc\\new.txt"), "wb"));
    } else {
        printf("ok (no junction: Wine made none)\n");
    }
    CHECK("the builder's answers counted", hos_file_served() > 10 && hos_file_denied() > 3);

    /* a malformed request (a reserved byte set: the game's client never puts one): the builder answers
       GAME_BUILDER_E_FRAME and drops the connection, and with no channel to a builder none is made again */
    uint8_t bad[24 + 4];
    memset(bad, 0, sizeof bad);
    bad[0] = GAME_FILE_OPEN, bad[1] = 1, bad[20] = 4;
    memcpy(bad + 24, "C:\\x", 4);
    uint8_t back[64];
    size_t bn = 0;
    CHECK("a malformed request refused", files_test_raw(bad, sizeof bad, back, sizeof back, &bn) == GAME_BUILDER_E_FRAME);
    CHECK("and the connection dropped", game_builder_file(GAME_FILE_STAT, 0, 0, 0, 0, at("game\\image.bin"), NULL, back, sizeof back, &bn) == -1);
    printf("checks %d\n", checks);
    return failed;
}
"""


def main():
    mingw = os.environ.get("CLAYSONG_MINGW")
    clang = Path(mingw, "bin", "x86_64-w64-mingw32-clang") if mingw else None
    wine = shutil.which("wine")
    if not clang or not clang.exists():
        print("SKIP: needs CLAYSONG_MINGW (llvm-mingw's folder, with bin/x86_64-w64-mingw32-clang)")
        return 0
    if not wine:
        print("SKIP: needs wine on PATH")
        return 0
    if not shutil.which("cargo"):
        print("SKIP: needs cargo on PATH (it builds the builder's file service for Windows)")
        return 0
    targets = subprocess.run(["rustup", "target", "list", "--installed"], capture_output=True, text=True, timeout=60) \
        if shutil.which("rustup") else None
    if targets is not None and "x86_64-pc-windows-gnullvm" not in targets.stdout:
        print("SKIP: the Rust target x86_64-pc-windows-gnullvm is not installed (rustup target add x86_64-pc-windows-gnullvm)")
        return 0
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        (tmp / "child.c").write_text(CHILD, encoding="utf-8")

        def cc(*args):
            subprocess.run([str(clang), "-std=gnu11", "-O1", "-Wall", "-Wextra", "-Werror", "-I", str(ROOT / "host"),
                            "-I", str(ROOT / "game"), "-I", str(ROOT / "builder/rt"), *args], cwd=tmp, check=True, timeout=120)

        # (the server: build-core's example, built for Windows with the same llvm-mingw)
        target = Path(os.environ.get("CARGO_TARGET_DIR") or ROOT / "target")
        cargo_env = dict(os.environ, PATH=str(Path(mingw, "bin")) + os.pathsep + os.environ.get("PATH", ""))
        out_dir = (target if target.is_absolute() else ROOT / target) / "x86_64-pc-windows-gnullvm" / "debug" / "examples"
        # (the server, and the game's client as a static library)
        for example in ("files_serve_wine", "files_client_wine"):
            built = subprocess.run(["cargo", "build", "--quiet", "-p", "build-core", "--example", example,
                                    "--target", "x86_64-pc-windows-gnullvm"], cwd=ROOT, env=cargo_env, capture_output=True,
                                   text=True, errors="replace", timeout=1800)
            if built.returncode:
                raise SystemExit("FAIL: %s did not build for x86_64-pc-windows-gnullvm:\n%s" % (example, built.stderr[-3000:]))
        server, client = out_dir / "files_serve_wine.exe", out_dir / "libfiles_client_wine.a"
        for f in (server, client):
            if not f.exists():
                raise SystemExit("FAIL: the built %s is not there" % f)
        # (a Rust static library's system libraries: std's on x86_64-pc-windows-gnullvm, and build_core's Switch 2 driver's)
        cc("child.c", str(ROOT / "host/hos_file_windows.c"), str(client), "-o", "child.exe", "-lws2_32", "-lntdll",
           "-luserenv", "-lbcrypt", "-ladvapi32", "-lsynchronization", "-ldbghelp",
           "-lsetupapi", "-lwinusb", "-lhid", "-lunwind")
        files = tmp / "files"
        (files / "game" / "cache").mkdir(parents=True)
        (files / "outside").mkdir()
        (files / "game" / "image.bin").write_bytes(b"image bytes")
        (files / "game" / "language.txt").write_bytes(b"en")
        (files / "outside" / "secret.txt").write_bytes(b"secret")
        # (no display: nothing of Wine's draws, so nothing of Mesa's or the window system's speaks; its own lines off)
        env = {k: v for k, v in os.environ.items() if k not in ("DISPLAY", "WAYLAND_DISPLAY")}
        env.update(WINEDEBUG="-all", WINEPREFIX=str(tmp / "prefix"), WINEDLLOVERRIDES="mscoree,mshtml=")
        win_root = "Z:" + str(files).replace("/", "\\")
        # (the server and the child beside the llvm-mingw runtime's DLLs the gnullvm build loads, libunwind.dll and
        # libc++.dll: without them Wine cannot start it, and exits 53)
        served = tmp / "files_serve_wine.exe"
        shutil.copy2(server, served)
        for dll in ("libunwind.dll", "libc++.dll", "libwinpthread-1.dll"):
            there = Path(mingw, "x86_64-w64-mingw32", "bin", dll)
            if there.exists():
                shutil.copy2(there, tmp / dll)
        try:
            r = subprocess.run([wine, str(served), win_root, "Z:" + str(tmp / "child.exe").replace("/", "\\")],
                               cwd=tmp, env=env, capture_output=True, text=True, errors="replace", timeout=300)
        finally:
            # (Wine's own processes ended and waited for, their output to nowhere: the verdict below is the last line)
            for how in ("-k", "-w"):
                subprocess.run(["wineserver", how], env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                               stderr=subprocess.DEVNULL, timeout=60)
        out = r.stdout.replace("\r", "")
        # (Wine's and the processes' error output kept in a file, never on the terminal: the verdict is the last line)
        log = Path(os.environ.get("CARGO_TARGET_DIR") or ROOT / "target") / "test_builder_files_wine.log"
        log.parent.mkdir(parents=True, exist_ok=True)
        log.write_text(r.stderr, encoding="utf-8")
        bad = [line for line in out.splitlines() if line.startswith("FAIL")]
        if bad or r.returncode or "dropped 1" not in out:
            print(out[-3000:])
            why = "; ".join(bad) or "ended with %d%s" % (r.returncode, " (Wine could not start the server: a DLL it needs is missing)"
                                                              if r.returncode == 53 else "")
            raise SystemExit("FAIL: %s (Wine's error output: %s)" % (why, log))
        if (files / "outside" / "e.bin").exists() or (files / "game" / "new.txt").exists():
            raise SystemExit("FAIL: a file was made outside the roots")
    sys.stderr.flush()
    print("PASS: the builder's file service under Wine: %d checks%s" % (
        out.count("\nok "), "" if "ok a junction out of the cache" in out else " (no symlink: this Wine made none)"), flush=True)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except subprocess.SubprocessError as e:   # (a step that failed or hung: said, never a silent end)
        print("FAIL: %s" % e)
        sys.exit(1)
    except SystemExit as e:   # (a failure's message on stdout too, its last line)
        if isinstance(e.code, str):
            print(e.code)
            sys.exit(1)
        raise
