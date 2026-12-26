"""Game-free, Windows: the confined game's file layer (host/hos_file_windows.c) hands the builder a file whose path has
Windows' extended-length prefix, as it does a drive's or a share's. Rust's std gives a path past MAX_PATH that prefix
(\\\\?\\C:\\... and \\\\?\\UNC\\server\\share\\...) when it opens, lists or reads one; the layer took only "C:\\..." and
"\\\\server\\..." for the builder's, so in a profile past 260 characters the game's Rust read nothing of the profile:
"the settings file ... settings.toml could not be read (Access is denied. (os error 5))", "profile.json is not a list of
mods (Access is denied ...)", a development mod's folder "with no mod in it".

whole_utf8 is cut from host/hos_file_windows.c and compiled with the PC's C compiler, then given each form: a drive's
and a share's path under the prefix are whole and handed on in their plain form (the builder's rules take that), as
are the plain ones; a device's path (\\\\.\\...), a pipe and a console's name are still never the builder's.

    python -I -B tests/test_file_layer_long_paths.py [--cc clang]
"""
import argparse
import os
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from srccut import block  # noqa: E402

RUN_ALL_ARGS = ["--cc", "{cc}"]
RUN_ALL_SKIP = {"linux": "Windows' GetFullPathNameW and its path forms: the cut runs on Windows alone"}

ROOT = Path(__file__).resolve().parents[1]

HARNESS = r"""
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdio.h>
#include <string.h>
#define SBXW_PATH_MAX 1024
/* WHOLE_UTF8 */
static void one(const wchar_t *w) {
    char out[SBXW_PATH_MAX * 4];
    out[0] = 0;
    const int ok = whole_utf8(w, out, sizeof out);
    printf("%d|%s\n", ok, ok ? out : "");
}
int main(void) {
    one(L"\\\\?\\C:\\Long\\profile\\settings\\settings.toml");
    one(L"\\\\?\\UNC\\nas\\games\\profile\\profile.json");
    one(L"C:\\Long\\profile\\profile.json");
    one(L"\\\\nas\\games\\profile\\profile.json");
    one(L"\\\\.\\pipe\\claysong");
    one(L"\\\\?\\Volume{1234}\\x");
    one(L"CONOUT$");
    return 0;
}
"""

WANT = [
    "1|C:\\Long\\profile\\settings\\settings.toml",
    "1|\\\\nas\\games\\profile\\profile.json",
    "1|C:\\Long\\profile\\profile.json",
    "1|\\\\nas\\games\\profile\\profile.json",
    "0|",
    "0|",
    "0|",
]
WHAT = [
    "a drive's path under \\\\?\\ (Rust's form past MAX_PATH)",
    "a share's path under \\\\?\\UNC\\",
    "a drive's path",
    "a share's path",
    "a pipe (\\\\.\\)",
    "a volume's GUID path",
    "the console",
]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cc", default="clang")
    a = p.parse_args()
    if os.name != "nt":
        print("SKIP: Windows' GetFullPathNameW: the cut runs on Windows alone")
        return
    src = (ROOT / "host/hos_file_windows.c").read_text(encoding="utf-8")
    whole = block(src, "static int whole_utf8(LPCWSTR w, char *out, size_t cap) {", where="host/hos_file_windows.c")
    with tempfile.TemporaryDirectory(prefix="file-layer-") as tmp:
        c, exe = Path(tmp) / "whole.c", Path(tmp) / "whole.exe"
        c.write_text(HARNESS.replace("/* WHOLE_UTF8 */", "static " + whole.split("static ", 1)[1]), encoding="utf-8")
        subprocess.run([a.cc, "-std=c11", "-O1", "-Wall", "-Wextra", "-Werror", str(c), "-o", str(exe)], check=True,
                       timeout=120)
        got = subprocess.run([str(exe)], capture_output=True, text=True, check=True, timeout=60).stdout.splitlines()
    failed = [f"{what}: got {g!r}, want {w!r}" for what, g, w in zip(WHAT, got, WANT) if g != w]
    if len(got) != len(WANT) or failed:
        sys.exit("FAIL: whole_utf8:\n  " + "\n  ".join(failed or [f"{len(got)} answers, not {len(WANT)}"]))
    print("ok: a path under \\\\?\\ (a drive's or a share's) is the builder's, in its plain form; devices are not")


if __name__ == "__main__":
    main()
