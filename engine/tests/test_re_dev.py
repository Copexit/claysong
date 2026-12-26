"""The development build's trace and write-watch (host/guest_profile.c's hos_re_trace, host/re_watch.c's
hos_re_watch; docs/dev/reference/reverse-engineering.md): a window started and ended, its file written, as the
control bridge's `trace` and `watch` drive them. Builds tests/re_dev_test.c (the files as they are, over host/posix's
Windows calls) and runs it; no game.

python -I -B tests/test_re_dev.py [--cc gcc]
"""
import argparse
import os
import subprocess
import sys
import tempfile
from pathlib import Path

RUN_ALL_ARGS = ["--cc", "{cc}"]
RUN_ALL_SKIP = {"windows": "built over host/posix (Linux)"}
ROOT = Path(__file__).resolve().parents[1]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cc", default=os.environ.get("CC", "gcc"))
    a = p.parse_args()
    with tempfile.TemporaryDirectory(prefix="re-dev-") as tmp:
        exe = Path(tmp) / "re_dev_test"
        subprocess.run([a.cc, "-std=gnu11", "-O1", "-Wall", "-Wextra", "-Werror", "-D_GNU_SOURCE", "-pthread", "-I",
                        str(ROOT / "host/posix"), str(ROOT / "tests/re_dev_test.c"), "-o", str(exe)], check=True)
        run = subprocess.run([str(exe), tmp], capture_output=True, text=True, timeout=120)
        sys.stdout.write(run.stdout)
        if run.returncode:
            print(run.stderr[-2000:])
            print("FAIL: the trace and the write-watch")
            return 1
    print("PASS: the trace's and the write-watch's windows, their files and their refusals")
    return 0


if __name__ == "__main__":
    sys.exit(main())
