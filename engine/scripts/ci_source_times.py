"""Let a restored cargo target folder see the checkout's unchanged files as unchanged (the release builds,
ClaysongAdmin/Release's claysong.yml).

Cargo decides that a workspace crate (the builder's own) is up to date by its files' times, and a fresh checkout
makes every file new, so every run would compile all of them again, the most of a warm build. `record` writes each
tracked file's SHA-256 into the target folder, before it is cached; `apply`, after a restore, gives each file whose
content is the same as recorded a time older than any build (2000-01-01), and leaves every other file new, so cargo
compiles again exactly the crates whose files changed. By content, never by commit dates: a commit merged with an older
date than the cached build must still be compiled.

The generated shaders (scripts/ci_shaders.sh, the gen-shaders crate) are not tracked, and each run writes them anew:
gen/shaders/ and each output its STAMP names (`out  <path>`). Build scripts watch them (game/crates/api's), so they are
recorded and dated the same way, or api and every crate above it, the builder too, would compile again on each run.

  record <target dir>    tracked and generated files' SHA-256, to <target dir>/source-hashes.json
  apply  <target dir>    unchanged files dated 2000-01-01

Python's standard library and git only.
"""
import hashlib
import json
import os
import pathlib
import subprocess
import sys

OLD = 946684800  # (2000-01-01T00:00:00Z)
NAME = "source-hashes.json"


def tracked() -> list[str]:
    out = subprocess.run(["git", "ls-files", "-z"], check=True, capture_output=True).stdout
    # (files only: a symlink's target is a tracked file itself, or is not the checkout's)
    paths = (pathlib.Path(p) for p in out.decode().split("\0") if p)
    return [str(p) for p in paths if p.is_file() and not p.is_symlink()]


GENERATED = pathlib.Path("gen/shaders")


def generated() -> list[str]:
    """gen-shaders' outputs, where it ran: gen/shaders/ and the outputs its STAMP lists"""
    paths = {p for p in GENERATED.rglob("*") if p.is_file() and not p.is_symlink()} if GENERATED.is_dir() else set()
    stamp = GENERATED / "STAMP"
    if stamp.is_file():
        for line in stamp.read_text(encoding="utf-8").splitlines():
            if line.startswith("out  "):
                p = pathlib.Path(line[5:])
                if p.is_file() and not p.is_symlink():
                    paths.add(p)
    return [str(p) for p in sorted(paths)]


def files() -> list[str]:
    return sorted(set(tracked()) | set(generated()))


def digest(path: str) -> str:
    return hashlib.sha256(pathlib.Path(path).read_bytes()).hexdigest()


def main(argv: list[str]) -> int:
    match argv:
        case ["record", target]:
            hashes = {p: digest(p) for p in files()}
            pathlib.Path(target, NAME).write_text(json.dumps(hashes, sort_keys=True), encoding="utf-8")
            print(f"{len(hashes)} files' SHA-256 recorded")
        case ["apply", target]:
            try:
                recorded = json.loads(pathlib.Path(target, NAME).read_text(encoding="utf-8"))
            except (OSError, ValueError):
                print("no recorded files in the restored target folder: every file is new")
                return 0
            same = changed = 0
            for p in files():
                if recorded.get(p) == digest(p):
                    os.utime(p, (OLD, OLD))
                    same += 1
                else:
                    changed += 1
            print(f"{same} files unchanged since the cached build (dated 2000-01-01), {changed} new or changed")
        case _:
            print(__doc__, file=sys.stderr)
            return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
