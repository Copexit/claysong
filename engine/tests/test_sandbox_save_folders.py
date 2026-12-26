"""Game-free: the sandbox lets the confined game write every folder the host writes in the user folder. #607's staged saves
work in <user>/save-work/ (the work copy, <uid>.lock, <uid>.journal and its .tmp) beside the committed <user>/save/; with
save-work/ missing from the sandbox's user folders, a confined game (every game is, by default) could not take its save's
lock ("fs: save: work copy unavailable"), every save:/ file was an unknown mount and the game never reached play. The
input recordings (host/input_movie.c) are kept in <user>/recordings/ the same way.

The folders are read from host/nn_fs.c's and host/input_movie.c's sources, so a folder either starts writing later fails
here until the sandbox has it: each "%s\\<folder>..." or "%s/<folder>..." path made from hos_user_dir, and each folder
user_mount mounts by name. Then:

- both systems (the builder's roots): build_core::files_rules USER_SUBDIRS names each of them, and both sandboxes serve
  each written (Linux: sandbox_linux.rs served_roots, gather() makes them first; Windows: sandbox_windows/plan.rs plan(),
  made first);
- docs/dev/reference/sandbox.md's roots' table (one for both systems, "Files") names each of them.

    python -I -B tests/test_sandbox_save_folders.py
"""
import argparse
import re
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
USER = "/home/p/.local/share/claysong"
RULES = "builder/crates/build-core/src/files_rules.rs"   # (the roots' one list, both systems')
LINUX_RULES = "builder/crates/build-core/src/sandbox_linux.rs"   # (the builder's Linux roots; its Rust tests run them)
WIN_PLAN = "builder/crates/build-core/src/sandbox_windows/plan.rs"   # (the builder's Windows plan)

def check(cond, why):
    if not cond:
        raise SystemExit("FAIL: " + why)


SAVES = set()   # (the folders host/nn_fs.c writes in the saves' folder, hos_saves_root(): a launcher profile's saves/ when it has one)


def save_dir_rules():
    """A launcher profile's saves/ (host/save_dir.h): the sandbox grants it every folder host/nn_fs.c writes there, on both
    systems, and nothing else"""
    check(SAVES == {"save", "save-work"}, "host/nn_fs.c's folders in the saves' folder are not save/ and save-work/: %s" % sorted(SAVES))
    # (and modstore/: the mods' per-save data, which the game side keeps there with the saves, longshot-game's runtime.rs
    # save_storage_root)
    runtime = (ROOT / "game/crates/longshot-game/src/runtime.rs").read_text(encoding="utf-8")
    check('saves.join("modstore")' in runtime, "longshot-game's runtime no longer keeps the mods' per-save data in the profile's saves/modstore/")
    want = SAVES | {"modstore"}
    linux = (ROOT / LINUX_RULES).read_text(encoding="utf-8")
    granted = set(re.findall(r'root\(Some\(&s\.join\("([^"]+)"\)\), Access::Write,', linux))
    check(granted == want, "Linux: the profile saves' roots (%s) are %s, the game writes %s" % (LINUX_RULES, sorted(granted), sorted(want)))
    win = (ROOT / WIN_PLAN).read_text(encoding="utf-8")
    # (a call rustfmt wraps over several lines counts too)
    granted = set(re.findall(r'p\.add_in\(\s*i,\s*saves\.as_deref\(\),\s*"([^"]+)",\s*Access::Write,\s*true,', win))
    check(granted == want, "Windows: the profile saves' grants (%s) are %s, the game writes %s" % (WIN_PLAN, sorted(granted), sorted(want)))


def nn_fs_folders():
    """The top folders host/nn_fs.c writes in the user folder (hos_user_dir), from its source"""
    src = (ROOT / "host/nn_fs.c").read_text(encoding="utf-8")
    found = set()
    for call in re.finditer(r'snprintf\(\s*\w+\s*,[^;]*?"%s\\\\([A-Za-z0-9_.-]+)[^"]*"\s*,\s*(hos_user_dir\b|hos_saves_root\(\))', src, re.S):
        found.add(call.group(1))
        if call.group(2) != "hos_user_dir":
            SAVES.add(call.group(1))
    for call in re.finditer(r'\buser_mount\(\s*[^,;]+,\s*"([A-Za-z0-9_.-]+)"\s*\)', src):
        found.add(call.group(1))
    check({"save", "save-work", "cache", "temp"} <= found,
          "host/nn_fs.c's user folders were not all found (the patterns no longer fit its source): %s" % sorted(found))
    movies = (ROOT / "host/input_movie.c").read_text(encoding="utf-8")
    recorded = set(re.findall(r'"%s/([A-Za-z0-9_.-]+)"\s*,\s*hos_user_dir\b', movies))
    check("recordings" in recorded,
          "host/input_movie.c's recordings folder was not found (the pattern no longer fits its source): %s" % sorted(recorded))
    return sorted(found | recorded)


def roots(folders):
    """One list of the user folder's written roots for both systems (build_core::files_rules USER_SUBDIRS), each served
    written by both sandboxes"""
    src = (ROOT / RULES).read_text(encoding="utf-8")
    m = re.search(r'pub const USER_SUBDIRS: \[&str; \d+\] =\s*\[([^\]]*)\]', src)
    check(m, "%s has no USER_SUBDIRS" % RULES)
    listed = set(re.findall(r'"([^"]+)"', m.group(1)))
    missing = [f for f in folders if f not in listed]
    check(not missing, "USER_SUBDIRS (%s) lacks %s, which host/nn_fs.c writes in the user folder" %
          (RULES, ", ".join(f + "/" for f in missing)))
    linux = (ROOT / LINUX_RULES).read_text(encoding="utf-8")
    check("pub use crate::files_rules::{GAME_SUBDIRS, USER_SUBDIRS};" in linux and
          re.search(r'for sub in USER_SUBDIRS \{\s*root\(Some\(&u\.join\(sub\)\), Access::Write,', linux),
          "%s: served_roots() no longer serves each of USER_SUBDIRS written" % LINUX_RULES)
    win = (ROOT / WIN_PLAN).read_text(encoding="utf-8")
    check("pub use crate::files_rules::{GAME_SUBDIRS, USER_SUBDIRS};" in win and
          re.search(r'for sub in USER_SUBDIRS \{\s*p\.add_in\(i, user\.as_deref\(\), sub, Access::Write, true,', win),
          "%s: plan() no longer serves each of USER_SUBDIRS written, made first" % WIN_PLAN)


def docs(folders):
    text = (ROOT / "docs/dev/reference/sandbox.md").read_text(encoding="utf-8")
    m = re.search(r"\n### Files\n(.*?)\n#", text, re.S)
    check(m, "docs/dev/reference/sandbox.md has no Files section (the roots' one table for both systems)")
    row = next((line for line in m.group(1).splitlines() if "USER_SUBDIRS" in line and line.startswith("|")), "")
    missing = [f for f in folders if "`%s/`" % f not in row]
    check(not missing, "docs/dev/reference/sandbox.md's roots' table does not list the user folder's %s" %
          ", ".join(f + "/" for f in missing))


def shared_lists():
    """The diagnostic switches' folders, the builder's shader caches and the user folder's single files: one list in
    files_rules for both systems, each read by both (Linux's gather, Windows' gather and plan)"""
    linux = (ROOT / LINUX_RULES).read_text(encoding="utf-8")
    win = (ROOT / WIN_PLAN).read_text(encoding="utf-8") + (ROOT / WIN_PLAN).with_name("gather.rs").read_text(encoding="utf-8")
    rules = (ROOT / RULES).read_text(encoding="utf-8")
    for name in ("SWITCH_DIRS", "SWITCH_FILES", "SHADER_CACHE", "USER_FILES"):
        check(re.search(r"pub const %s\b" % name, rules), "%s has no %s" % (RULES, name))
        for system, src in (("Linux", linux), ("Windows", win)):
            check("files_rules::%s" % name in src, "%s does not take files_rules::%s: the systems' lists drift" % (system, name))
    check('"language.txt"' not in rules.split("pub const USER_FILES")[1].split(";")[0],
          "USER_FILES names language.txt: the game writes none")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.parse_args()
    folders = nn_fs_folders()
    save_dir_rules()
    roots(folders)
    docs(folders)
    shared_lists()
    print("PASS: the sandbox grants the user folder's %s, every folder host/nn_fs.c and host/input_movie.c write there, on "
          "Linux and Windows (one list of roots), and the docs list them" % ", ".join(f + "/" for f in folders))


if __name__ == "__main__":
    sys.exit(main())
