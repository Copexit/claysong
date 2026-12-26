"""Only the tests a change can break, as one build job of the PC's queue: `dev.py test-changed` (also `mise run
test-changed`). docs/dev/developing.md, *Run the checks*.

    dev.py test-changed [--base REV] [--dry-run] [--no-rust] [--no-python]

The files changed since REV (default: where this checkout left main), its working copy included, pick:
  - Rust: `cargo test -p` of every workspace crate a changed file lies in, and of every workspace crate that depends on
    one of those, directly or not (`cargo metadata --no-deps`'s path dependencies). A change to what every crate is
    built with (WHOLE: the workspace's Cargo.toml or Cargo.lock, rust-toolchain, .cargo/) tests the whole workspace.
    modtool runs in a cargo of its own, as `mise run rust` runs it (its features would unify into the game's crates).
  - Python: the tests/test_*.py run_all.py --changed would pick for those files (a test whose text names a changed file,
    or every one when the runner or a shared test helper changed), run by run_all.py --strict --exact.
The job's cargo has the checkout's warm target folder and the PC's sccache (cargoenv.py).
"""
import argparse
import importlib.util
import json
import os
import subprocess
import sys

from . import common, jobqueue, vcs

ROOT = common.ROOT
WHO = "dev.py test-changed"
WHOLE = ("Cargo.toml", "Cargo.lock", "rust-toolchain", "rust-toolchain.toml", ".cargo/")
APART = ("modtool",)   # (crates tested in a cargo of their own)


def say(text):
    common.say(WHO, text)


def workspace(meta, root):
    """{crate: (its folder relative to root, with /; the workspace crates it depends on by path)} from cargo metadata"""
    members = set(meta.get("workspace_members") or ())
    pkgs = [p for p in meta.get("packages", ()) if not members or p.get("id") in members]
    dirs = {}
    for p in pkgs:
        d = os.path.relpath(os.path.dirname(p["manifest_path"]), root).replace(os.sep, "/")
        dirs[p["name"]] = "" if d == "." else d
    out = {}
    for p in pkgs:
        deps = {d["name"] for d in p.get("dependencies", ()) if d.get("path") and d["name"] in dirs}
        out[p["name"]] = (dirs[p["name"]], deps)
    return out


def owners(changed, ws):
    """The crates the changed files lie in: each file's nearest crate folder (none for a file outside every crate)"""
    hit = set()
    for f in changed:
        best = None
        for name, (d, _) in ws.items():
            if (d == "" or f == d or f.startswith(d + "/")) and (best is None or len(d) > len(ws[best][0])):
                best = name
        if best is not None and ws[best][0] != "":
            hit.add(best)
    return hit


def dependents(crates, ws):
    """crates and every workspace crate that depends on one of them, directly or not"""
    out, more = set(crates), True
    while more:
        more = False
        for name, (_, deps) in ws.items():
            if name not in out and deps & out:
                out.add(name)
                more = True
    return out


def rust_plan(changed, ws):
    """(the crates to test, sorted; whether it is the whole workspace)"""
    if any(f in WHOLE or f.startswith(tuple(w for w in WHOLE if w.endswith("/"))) for f in changed):
        return sorted(ws), True
    return sorted(dependents(owners(changed, ws), ws)), False


def rust_commands(crates, whole):
    """The cargo test commands for the crates: one for all but APART, one for each of APART"""
    if not crates:
        return []
    if whole:
        main = ["cargo", "test", "--workspace", "--locked"] + sum((["--exclude", c] for c in APART if c in crates), [])
    else:
        rest = [c for c in crates if c not in APART]
        main = ["cargo", "test", "--locked"] + sum((["-p", c] for c in rest), []) if rest else None
    return ([main] if main else []) + [["cargo", "test", "--locked", "-p", c] for c in APART if c in crates]


def run_all_module():
    spec = importlib.util.spec_from_file_location("run_all", os.path.join(ROOT, "tests", "run_all.py"))
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


def python_plan(changed, tests=None, reads=None):
    """(the tests/test_*.py to run, whether every one is): run_all.py's --changed choice"""
    if tests is None:
        tests = sorted("tests/" + f for f in os.listdir(os.path.join(ROOT, "tests"))
                       if f.startswith("test_") and f.endswith(".py"))
    if reads is None:
        reads = run_all_module().reads_changed
    picked, everything = reads(tests, set(changed))
    return sorted(picked), everything


def python_command(picked, everything):
    base = [sys.executable, "-I", "-B", os.path.join("tests", "run_all.py"), "--strict"]
    if everything:
        return base
    return base + ["--exact"] + picked if picked else None


def metadata():
    r = subprocess.run(["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"], cwd=ROOT,
                       capture_output=True, text=True)
    if r.returncode:
        common.die(WHO, "cargo metadata failed: %s" % r.stderr.strip()[-400:])
    return json.loads(r.stdout)


def plan(a):
    from . import build
    base = vcs.resolve(ROOT, a.base) if a.base else build.fork_point()
    changed = sorted(vcs.changed_files(ROOT, base))
    cmds = []
    if not a.no_rust:
        crates, whole = rust_plan(changed, workspace(metadata(), ROOT))
        say("Rust: %s" % ("the whole workspace" if whole else ", ".join(crates) or "no crate changed"))
        cmds += rust_commands(crates, whole)
    if not a.no_python:
        picked, everything = python_plan(changed)
        say("Python: %s" % ("every check" if everything else ", ".join(picked) or "no test reads what changed"))
        c = python_command(picked, everything)
        cmds += [c] if c else []
    say("%d files changed since %s" % (len(changed), base[:12]))
    return cmds


def cmd_test_changed(a):
    cmds = plan(a)
    if common.WINDOWS:   # (the crates are built for tools.lock's llvm-mingw there, never for MSVC)
        dev = [sys.executable, "-I", os.path.join("scripts", "dev.py"), "cargo", "--"]
        cmds = [dev + c[1:] if c[0] == "cargo" else c for c in cmds]
    for c in cmds:
        print("  " + " ".join(c))
    if a.dry_run or not cmds:
        return 0
    script = [sys.executable, "-I", "-c",
              "import subprocess, sys, json; cmds = json.loads(sys.argv[1]); "
              "rc = [subprocess.call(c) for c in cmds]; sys.exit(1 if any(rc) else 0)",
              json.dumps(cmds)]
    return jobqueue.run("test-changed-" + os.path.basename(ROOT), "build", script, cwd=ROOT,
                        desc="the tests %s's change reaches" % os.path.basename(ROOT))


def add_commands(sub):
    p = sub.add_parser("test-changed", help="only the Rust crates and Python tests a change reaches, as one build job",
                       description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--base", help="the revision to compare with (default: where this checkout left main)")
    p.add_argument("--dry-run", action="store_true", help="say what it would run, and stop")
    p.add_argument("--no-rust", action="store_true")
    p.add_argument("--no-python", action="store_true")
    p.set_defaults(func=cmd_test_changed)
