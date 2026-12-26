"""The cargo of a build job and of `dev.py test-changed`: a warm target folder kept in the development folder for each
checkout, and the PC's one compiler cache (sccache) when it is installed. Python's standard library only.

    defaults(tree, environ)     {variable: value} for a cargo run in the checkout tree: only what environ does not set

Why one target folder per checkout, not one for every checkout: cargo keys a workspace's own crates by their place in
the workspace, not by the checkout's folder, and judges them fresh by the files' times. Two checkouts in one target
folder then share units: a checkout whose files are older than the other's last build passes with the other's build
(a stale green). cargo's lock on the target folder (`Blocking waiting for file lock on build directory`) makes two
cargos at once safe, never that. What checkouts do share is the compiler cache: every crates.io crate compiled once for
the PC (their paths are the same in every checkout); the workspace's own crates are compiled per checkout. Each target
folder holds every profile cargo builds (dev, release, test) side by side, as cargo keeps them.

The variables: CARGO_TARGET_DIR (CLAYSONG_CARGO_TARGET_ROOT/<checkout>-<hash>, the root by default the development
folder's target-shared/), and with sccache RUSTC_WRAPPER, SCCACHE_DIR (the development folder's sccache/) and
CARGO_INCREMENTAL=0 (sccache caches no incremental build). CLAYSONG_SCCACHE=0 turns the cache off.
"""
import hashlib
import os
import re
import shutil

from . import common

ROOT_VAR = "CLAYSONG_CARGO_TARGET_ROOT"


def target_root(environ=None):
    env = os.environ if environ is None else environ
    return env.get(ROOT_VAR) or common.dev_path("target-shared")


def target_dir(tree, environ=None):
    """The checkout's own target folder under the shared root: its folder's name and a hash of its real path"""
    real = os.path.realpath(tree)
    key = hashlib.sha1(real.encode("utf-8", "surrogateescape")).hexdigest()[:12]
    name = re.sub(r"[^A-Za-z0-9._-]", "_", os.path.basename(real))[:40] or "tree"
    return os.path.join(target_root(environ), "%s-%s" % (name, key))


def sccache(environ=None):
    """The sccache program, or None (not installed, or CLAYSONG_SCCACHE=0); CLAYSONG_SCCACHE=<program> names it"""
    env = os.environ if environ is None else environ
    named = env.get("CLAYSONG_SCCACHE", "")
    if named == "0":
        return None
    if named:
        return named
    found = shutil.which("sccache", path=env.get("PATH"))
    if found:
        return found
    own = os.path.join(os.path.expanduser("~"), ".cargo", "bin", "sccache" + (".exe" if os.name == "nt" else ""))
    return own if os.path.isfile(own) else None


def checkout(cwd):
    """The checkout cwd is in (the nearest folder above it with a Cargo.toml and a .jj or .git), or None"""
    d = os.path.abspath(cwd or os.getcwd())
    while True:
        if os.path.isfile(os.path.join(d, "Cargo.toml")) and (
                os.path.exists(os.path.join(d, ".jj")) or os.path.exists(os.path.join(d, ".git"))):
            return d
        up = os.path.dirname(d)
        if up == d:
            return None
        d = up


def defaults(tree, environ=None):
    """What a cargo in tree is given, but what environ sets already: its target folder, and the compiler cache"""
    env = os.environ if environ is None else environ
    out = {}
    if tree and not env.get("CARGO_TARGET_DIR"):
        out["CARGO_TARGET_DIR"] = target_dir(tree, env)
    program = sccache(env)
    if program and not env.get("RUSTC_WRAPPER"):
        out["RUSTC_WRAPPER"] = program
        out["SCCACHE_DIR"] = env.get("SCCACHE_DIR") or common.dev_path("sccache")
        out["CARGO_INCREMENTAL"] = "0"
    return out
