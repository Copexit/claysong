"""A development build as a base and packs over it, in a base folder you name, without the job queue (`dev.py packs`):
each step one `longshot-builder dev runtime` (docs/dev/reference/build.md, *A runtime for development*), which builds
incrementally in its work folder, hard-links what a pack's build shares with the base's game folder, seeds the shader
caches from the base and the PC's shared shader cache and prepares only when they hold nothing. This keeps only the
policy: which folders, the busy lock, the builder's compile and the JSON the Test Farm reads. `dev.py base` and `rt`
(build.py) run these on the PC's shared bases through the queue; the Test Farm runs them on its own.

    dev.py packs base DIR --game G [--tree T] [--seed GAME_OR_CACHES] [--upscaler LIST]
        Build the checkout T (default this one) into DIR/game, its work folder DIR/work. G is the game: a .nup (read in
        place: the game folder holds its romfs's index) or a dump folder with romfs/ and exefs/. --upscaler:
        longshot-builder's (dlss, fsr4, xess; with none given, the ones the environment names, as the Test Farm sets them:
        env_upscalers), which every pack of the base is built with too. --seed copies the shader caches of an earlier game
        folder (its cache/), or of a folder holding a cache/ and cache files beside it, into DIR/game/cache/ first: they
        are stamped by the translator, so the preparation redoes only what changed. base.json says what was built.
    dev.py packs pack DIR NAME [--tree T] [--own-work]
        Build the checkout T into DIR/packs/NAME/game over the base: longshot-builder's build in one work folder every pack
        of the base shares (DIR/pack-work), the files the base's game folder has with the same bytes hard-linked from it,
        the shaders left to the runtime. --own-work: in the pack's own work folder instead (DIR/pack-work.d/NAME/work,
        seeded once from DIR/pack-work without its rust-target/), kept warm whatever other checkouts build. pack.json says
        what was built.
    dev.py packs rt DIR RUNTIME [PACK]
        A game folder to run: a copy of the pack's game folder (else the base's), its files hard-linked or cloned, its
        caches seeded, the shaders prepared when neither cache had any. A runtime made before is refreshed in place,
        keeping what play made there: its caches, logs and saves, and its settings (config/, claysong_env.txt and the
        other files the game wrote at its top level). dev_packs.json names the base, the pack and the builder that
        starts it.
    dev.py packs warm DIR --run "CMD with {runtime}" [--run ...]
        Play a runtime of the base once per command (split as a POSIX shell would), give the caches play made or grew back
        to the base's game folder and the PC's shared shader cache (`dev runtime --give-back`) and delete the runtime:
        every later runtime starts warm for those scenes.

longshot-builder: CLAYSONG_BUILD names a program to use for every step; else each step compiles the tree's own (cargo
build --release -p longshot-builder in its builder/, a cargo target folder per checkout in the development folder) and
keeps a copy beside what it built (DIR/longshot-builder, DIR/packs/NAME/longshot-builder). Its settings go to it as flags
(--store, --root, --upscaler, --accept-licenses; CLAYSONG_NGX_SDK as --ngx-sdk). base, pack, rt and warm hold
DIR/dev_packs.busy while they run, so a second job on a base is refused. base.json, pack.json and a runtime's
dev_packs.json are read by the Test Farm too.

--json (before the subcommand: dev.py packs --json base ...), or CLAYSONG_BUILD_JSON=1: longshot-builder's event lines
(docs/dev/reference/build-events.md: an error's code among them) are this command's stdout as it wrote them; this
script's own lines and cargo's go to stderr. Without it, their texts are said as they come: never a window or a message
box (docs/dev/reference/build.md, "Output").
"""
import argparse
import hashlib
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import time

from . import common, jobqueue, vcs

ROOT = common.ROOT
EXE = ".exe" if os.name == "nt" else ""
BUILDER_NAME = "longshot-builder" + EXE   # (a base's, beside its game/; a pack's, beside its game/)
BUSY = "dev_packs.busy"   # (in a base's folder while a job builds, warms or copies from it)
UPSCALERS = ("dlss", "fsr4", "xess")
LANGUAGE = "en-US"
OWN_WORK = "pack-work.d"   # (a base's per-pack work folders, `packs pack --own-work`: <base>/pack-work.d/<name>/work)
# (the game folder's program by this tree's name and an older one's: a seed that has one is a game folder, whose loose
# files are the game's, not caches)
GAME_PROGRAMS = ("longshot-game", "longshot-game.exe", "claysong", "claysong.exe")


def store():
    """The stores every base and pack on this PC shares (longshot-builder's --store: compile/ and lifts/), unless
    CLAYSONG_STORE names another: a new base compiles and lifts only what no earlier one did. In the development folder,
    beside the bases; on another drive than the bases its objects are copied instead of linked, so set CLAYSONG_STORE to a
    folder on theirs"""
    return os.environ.get("CLAYSONG_STORE") or common.dev_path("store")


def head(tree):
    """The commit a checkout is on (vcs.commit: jj's @, or @- when @ is empty)"""
    return vcs.commit(tree)[0]


# ---- longshot-builder of a checkout ----

def cargo():
    """cargo, to build longshot-builder with: CLAYSONG_CARGO, else the PATH's (mise.toml pins Rust)"""
    c = os.environ.get("CLAYSONG_CARGO") or shutil.which("cargo")
    if not c:
        sys.exit("no cargo to build longshot-builder with: `mise install` (mise.toml pins Rust), or set CLAYSONG_CARGO, or "
                 "CLAYSONG_BUILD to a longshot-builder program")
    return c


def system():
    """tools.lock's name for this system"""
    return "windows-x64" if common.WINDOWS else "linux-x64"


def tools_lock_key(tree):
    """tree's tools.lock, its lines for this system, as a short key: the install's folder name"""
    with open(os.path.join(tree, "tools.lock"), encoding="utf-8") as f:
        lines = [l for l in f if l.startswith("tool ") and " %s " % system() in l]
    return hashlib.sha1("".join(lines).encode()).hexdigest()[:12]


def tools_dir(tree):
    # (one install per tools.lock, shared by every checkout: two on other tools.lock never unpack over each other's tools)
    return os.path.join(common.dev_path("tools-store"), tools_lock_key(tree))


# (mise.toml's, of the same version, is a developer's: tests/test_mise_build.py)
NOT_INSTALLED = ("rust",)


def install_tools(tree):
    """tree's tools.lock's tools for this system but Rust, installed once into the PC's tools-store (the build-tools
    program of the checkout, downloaded on first use, each archive checked by its size and SHA-256): the folder, whose
    tools/ a build of the game takes and toolchain/ a build of longshot-builder"""
    b = tools_dir(tree)
    with open(os.path.join(tree, "tools.lock"), encoding="utf-8") as f:
        names = sorted({l.split()[1] for l in f if l.startswith("tool ") and " %s " % system() in l} - set(NOT_INSTALLED))
    if not {"glslang", "shaderc"} <= set(names):
        sys.exit("%s is from before tools.lock named everything a build takes: build it with its own scripts/dev.py" % tree)
    env = dict(os.environ, CARGO_TARGET_DIR=builder_target(ROOT), **rust_cache_env())
    with common.Lock(b + ".lock"):   # (two checkouts at once: the second waits, then finds them there)
        r = subprocess.run([cargo(), "run", "-q", "--release", "--locked", "-p", "build-tools", "--", "install", b,
                            "--lock", os.path.join(tree, "tools.lock"), "--system", system(),
                            "--cache", os.path.join(common.dev_path("tools-store"), "downloads"), "--only"] + names,
                           cwd=ROOT, env=env, capture_output=True, text=True)
        for line in (r.stdout + r.stderr).splitlines():
            if not line.endswith("there already"):
                print("dev.py: build tools: " + line, file=sys.stderr, flush=True)
        if r.returncode:
            sys.exit("the build tools could not be installed into %s" % b)
    return b


GNULLVM = "x86_64-pc-windows-gnullvm"


def windows_cargo_env(root):
    """The variables that have cargo build for GNULLVM with the llvm-mingw of the install root, on a Windows PC, where
    rustup's Rust builds for MSVC: its compilers, archiver and linker, and libc++ linked in (its DLL is on no PC). Build
    scripts and macros are still the host's. A target's flags only, so the PC's own RUSTFLAGS stay off them"""
    mingw = os.path.join(root, "tools", "llvm-mingw", "bin")
    under, flags = GNULLVM.replace("-", "_"), ("target-feature=+crt-static", "link-arg=-l:libc++.a", "link-arg=-l:libc++abi.a")
    return {"CARGO_BUILD_TARGET": GNULLVM, "CC_" + under: os.path.join(mingw, "clang.exe"),
            "CXX_" + under: os.path.join(mingw, "clang++.exe"), "AR_" + under: os.path.join(mingw, "llvm-ar.exe"),
            "CXXSTDLIB_" + under: "",
            "CARGO_TARGET_%s_LINKER" % under.upper(): os.path.join(mingw, "x86_64-w64-mingw32-clang.exe"),
            "CARGO_TARGET_%s_RUSTFLAGS" % under.upper(): " ".join("-C " + f for f in flags)}


def toolchain_env(tree):
    """The variables a cargo of longshot-builder's takes tools.lock's glslang and shaderc by, and on Windows its llvm-mingw
    (windows_cargo_env). A variable set already wins; with both of the first two set, nothing is installed but on Windows"""
    named = {k: os.environ.get(k) for k in ("CLAYSONG_GLSLANG", "SHADERC_LIB_DIR")}
    if all(named.values()) and not common.WINDOWS:
        return named
    root = install_tools(tree)
    chain = os.path.join(root, "toolchain")
    env = {"CLAYSONG_GLSLANG": os.path.join(chain, "glslang", "bin", "glslangValidator" + EXE),
           "SHADERC_LIB_DIR": os.path.join(chain, "shaderc", "lib")}
    if common.WINDOWS:
        env.update(windows_cargo_env(root))
    return {k: os.environ.get(k) or v for k, v in env.items()}


def release_dir(target, env):
    """Where a cargo given env puts a release build's programs in the target folder"""
    return os.path.join(target, env["CARGO_BUILD_TARGET"], "release") if env.get("CARGO_BUILD_TARGET") else \
        os.path.join(target, "release")


def cmd_cargo(a):
    """`dev.py cargo -- ARGS`: the PATH's cargo in the checkout, given toolchain_env"""
    return subprocess.call([cargo()] + a.command, env=cargo_env(ROOT))


def cargo_env(tree, **more):
    """The environment of a cargo of tree's crates: this one's, with toolchain_env's and more. On Windows without the PC's
    RUSTFLAGS, which cargo would take instead of the target's own (windows_cargo_env)"""
    env = dict(os.environ, **more, **toolchain_env(tree))
    if common.WINDOWS:
        for k in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS"):
            env.pop(k, None)
    return env


def gen_shaders(tree):
    """The tree's generated shaders made current (its gen-shaders crate: nothing when their STAMP says they are; the builder
    refuses a tree without them), with tools.lock's glslang"""
    cmd = [cargo(), "run", "-q", "--locked", "-p", "gen-shaders", "--", "all", "--pinned"]
    env = cargo_env(tree, CARGO_TARGET_DIR=builder_target(tree), **rust_cache_env())
    if subprocess.run(cmd, cwd=tree, env=env, stdout=sys.stderr if JSON else None).returncode:
        sys.exit("gen-shaders failed for %s: the builder needs its gen/shaders" % tree)


def builder(tree, keep):
    """longshot-builder for the checkout tree: CLAYSONG_BUILD's program, else the tree's own, compiled (cargo build --release,
    the checkout's own target folder) and copied to keep, where it stays while it builds (another compile replaces the
    target folder's). The compile is a job of the PC's queue (mode build), which takes the target folder's lock itself once
    it runs (`dev.py packs builder`), or runs directly when why_direct says so: the lock is never held while a slot is
    waited for (a running job that wants the lock, a build inside a job, would wait for it while this waited for that job's
    slot: neither ever went on)"""
    named = os.environ.get("CLAYSONG_BUILD")
    # (a ready builder needs no Rust here: a tree whose gen/shaders is made, as a tester's is, is built as it is)
    if not named or os.environ.get("CLAYSONG_CARGO") or shutil.which("cargo"):
        gen_shaders(tree)
    if named:
        if not os.path.isfile(named):
            sys.exit("CLAYSONG_BUILD names %s, which is not there" % named)
        return named
    environ = dict(os.environ, CLAYSONG_HEAVY="cargo")   # (CLAYSONG_HEAVY marks the cargo for the job queue: a build)
    why = why_direct(environ)
    if why is None:
        cmd = [sys.executable, "-I", os.path.join(ROOT, "scripts", "dev.py"), "packs"] + (["--json"] if JSON else []) + [
            "builder", "--tree", tree, "--keep", keep]
        rc = jobqueue.run("longshot-builder", "build", cmd, environ=environ, cwd=tree,
                          desc="longshot-builder of %s" % os.path.basename(tree))
        if rc:
            sys.exit("longshot-builder's compile failed (exit status %d)" % rc)
        return keep
    print("dev.py: longshot-builder runs directly (%s)" % why, file=sys.stderr, flush=True)
    return compile_builder(tree, keep)


def builder_target(tree):
    """The cargo target folder tree's longshot-builder is compiled in: one per checkout, in the development folder's cargo/.
    Never one for every checkout: cargo keys a path crate by its place in its workspace, so two checkouts map onto the same
    units, and one's build is then called fresh while the other's edits go unseen (a stale green). What checkouts share is
    the compiler cache (rust_cache_env)"""
    real = os.path.realpath(tree)
    key = hashlib.sha1(real.encode("utf-8", "surrogateescape")).hexdigest()[:12]
    name = re.sub(r"[^A-Za-z0-9._-]", "_", os.path.basename(real))[:40] or "tree"
    return os.path.join(common.dev_path("cargo"), "%s-%s" % (name, key))


def rust_cache_env(environ=None):
    """The variables that give every cargo of dev.py's (longshot-builder's compile, the game's Rust in a build's work
    folder) the PC's one compiler cache, sccache, when it is installed: what one checkout compiled, another takes from it
    (crates.io's crates above all), while each keeps its own target folder. CLAYSONG_SCCACHE=0 turns it off;
    CLAYSONG_SCCACHE=<program> names it. A RUSTC_WRAPPER already set is kept. {} without one"""
    env = environ if environ is not None else os.environ
    named = env.get("CLAYSONG_SCCACHE", "")
    if named == "0" or env.get("RUSTC_WRAPPER"):
        return {}
    program = named or shutil.which("sccache") or next(
        (p for p in [os.path.join(os.path.expanduser("~"), ".cargo", "bin", "sccache" + EXE)] if os.path.isfile(p)), None)
    if not program:
        return {}
    return {"RUSTC_WRAPPER": program, "SCCACHE_DIR": env.get("SCCACHE_DIR") or common.dev_path("sccache"),
            "CARGO_INCREMENTAL": "0"}   # (sccache caches no incremental build)


def compile_builder(tree, keep):
    """builder()'s compile, here and now: the checkout's own target folder held (builder_target: two compiles of one
    checkout, as two jobs of it, would replace the program before it is copied), cargo run with the PC's compiler cache,
    the program copied to keep"""
    target = builder_target(tree)
    os.makedirs(os.path.dirname(target), exist_ok=True)
    with common.Lock(target + ".lock", waiting="dev.py: this checkout's longshot-builder is compiled by another job: waiting for it"):
        cmd = [cargo(), "build", "--release", "--locked", "-p", "longshot-builder"]
        say("+ " + " ".join(cmd), flush=True)
        env = cargo_env(tree, CARGO_TARGET_DIR=target, CLAYSONG_HEAVY="cargo", **rust_cache_env())
        rc = subprocess.call(cmd, cwd=os.path.join(tree, "builder"), env=env,
                             stdout=sys.stderr if JSON else None)   # (cargo's lines: never on longshot-builder's JSON stdout)
        if rc:
            sys.exit("cargo build -p longshot-builder failed (exit status %d)" % rc)
        built = os.path.join(release_dir(target, env), BUILDER_NAME)
        os.makedirs(os.path.dirname(keep), exist_ok=True)
        shutil.copy2(built, keep + ".new")
        replace_program(keep + ".new", keep)
    return keep


def replace_program(new, keep):
    """new renamed to keep. On Windows a running program can't be replaced but can be renamed: keep is moved aside first
    (keep.old-<n>, deleted at a later replace once nothing runs it)"""
    if os.name != "nt" or not os.path.exists(keep):
        os.replace(new, keep)
        return
    folder, name = os.path.split(keep)
    for f in os.listdir(folder or "."):
        if f.startswith(name + ".old-"):
            try:
                os.remove(os.path.join(folder, f))
            except OSError:
                pass   # (still running)
    try:
        os.replace(new, keep)
    except PermissionError:
        os.replace(keep, "%s.old-%d" % (keep, time.time_ns()))
        os.replace(new, keep)


# ---- the queue ----

# (`dev.py packs --no-queue`: every build of this command runs directly, as CLAYSONG_QUEUE=0 asks)
NO_QUEUE = False


def why_direct(environ):
    """Why a build here runs directly rather than as a job of the PC's queue, or None (queued): inside a job already (it
    holds what this needs), --no-queue or CLAYSONG_QUEUE=0, the Test Farm's (Beanstalk: CLAYSONG_BUILD, its own program,
    with CLAYSONG_BUILD_JSON=1, in a sandbox of its own), or a queue this process can't write. Inside a job (jobqueue.
    job_here: a marker in this process's environment or environ, or a running job's process above this one, as when the
    build's environment dropped the markers on the way here) environ gains the job's markers, for what runs directly"""
    found = jobqueue.job_here(environ)
    if found:
        environ.update(found[1])
        return "inside a job"
    if NO_QUEUE:
        return "--no-queue"
    if environ.get("CLAYSONG_QUEUE", "").strip() == "0":
        return "CLAYSONG_QUEUE=0"
    if environ.get("CLAYSONG_BUILD") and environ.get("CLAYSONG_BUILD_JSON", "").strip() == "1":
        return "the Test Farm's (CLAYSONG_BUILD with CLAYSONG_BUILD_JSON=1)"
    if not jobqueue.writable(environ):
        return "the job queue can't be written here"
    return None


def build_job(name, cmd, environ, cwd, desc):
    """cmd, a build, as a job of the PC's queue (mode build), or directly when why_direct says so; its exit status"""
    why = why_direct(environ)
    if why is None:
        return jobqueue.run(name, "build", cmd, environ=environ, cwd=cwd, desc=desc)
    print("dev.py: %s runs directly (%s)" % (name, why), file=sys.stderr, flush=True)
    return subprocess.call(cmd, cwd=cwd, env=environ)


# ---- longshot-builder's output ----

# (`dev.py packs --json`, or CLAYSONG_BUILD_JSON=1: longshot-builder's events as JSON lines on stdout, as it writes them, for
# the Test Farm to read its error codes; this script's own lines go to stderr then)
JSON = False
# (longshot-builder's commands that take --output: every one that builds, plays or says events; `dev`'s by their word
# after `dev`)
OUTPUT_COMMANDS = ("build", "check", "image", "index", "compile", "prepare", "runtime", "share", "sources", "perf-report",
                   "stamps", "play", "verify")


def output_args(json_events=None):
    """longshot-builder's --output for dev tooling: json when its events are read (JSON, or json_events), else text, so
    nothing a developer, a job or the Test Farm runs opens a window"""
    return ["--output", "json" if (JSON if json_events is None else json_events) else "text"]


def say(*args, **kw):
    """A line of this script's own: stdout, or stderr when stdout carries longshot-builder's events (JSON)"""
    print(*args, file=sys.stderr if JSON else sys.stdout, **kw)


def json_wanted(a):
    """Whether longshot-builder's events are asked for as JSON: `--json`, or CLAYSONG_BUILD_JSON=1"""
    return bool(getattr(a, "json", False)) or os.environ.get("CLAYSONG_BUILD_JSON", "").strip() == "1"


def run_events(cmd, cwd, env=None):
    """longshot-builder cmd (with --output json) run in cwd, its events said as they come: on stdout as it wrote them with JSON,
    else their text through say. Returns its exit status and the events read"""
    say("+ " + " ".join(cmd), flush=True)
    events = []
    with subprocess.Popen(cmd, cwd=cwd, stdout=subprocess.PIPE, text=True, encoding="utf-8", errors="replace",
                          env=dict(os.environ, **(env or {}))) as p:
        for line in p.stdout:
            if JSON:
                print(line, end="", flush=True)
            try:
                event = json.loads(line)
            except ValueError:
                event = {"type": "log", "text": line.rstrip("\n")}
            if not isinstance(event, dict):
                event = {"type": "log", "text": line.rstrip("\n")}
            events.append(event)
            if not JSON and event.get("type") != "progress" and event.get("text"):
                say(event["text"], flush=True)
    return p.returncode, events


NOT_PREPARED = re.compile(r"The shaders were not prepared now \((.*)\): the game prepares them at its first start")


def not_prepared(events):
    """Why a build's preparation left the shaders to the game's first start (its shaders_not_prepared warning), or None"""
    for e in events:
        if e.get("code") == "shaders_not_prepared":
            m = NOT_PREPARED.search(e.get("text", ""))
            return m.group(1) if m else e.get("text") or "not said"
    return None


# ---- the build's settings ----

def env_upscalers(environ):
    """The upscalers a base is built with when --upscaler names none, from the environment (the Test Farm builds with them
    when a tester accepted the vendor's license), and the licenses that acceptance stands for:
    - CLAYSONG_NGX_SDK: NVIDIA DLSS (dlss), with the developer's own SDK, which needs no license here;
    - CLAYSONG_FSR=1: AMD FSR 4 (fsr4); with CLAYSONG_FFX_SDK (AMD's runtime fetched under its license by scripts/fetch.py),
      AMD's license accepted, so longshot-builder puts the runtime in the game folder;
    - CLAYSONG_XESS_SDK: Intel's XeSS library (xess), Intel's license accepted the same way.
    Returns (upscalers, licenses), longshot-builder's names"""
    upscalers, licenses = [], []
    if environ.get("CLAYSONG_NGX_SDK"):
        upscalers.append("dlss")
    if environ.get("CLAYSONG_FSR", "0") not in ("", "0"):
        upscalers.append("fsr4")
        if environ.get("CLAYSONG_FFX_SDK"):
            licenses.append("amd")
    if environ.get("CLAYSONG_XESS_SDK"):
        upscalers.append("xess")
        licenses.append("intel")
    return upscalers, licenses


def setting_flags(environ, args=()):
    """longshot-builder's flags for the settings the environment names to dev.py (docs/dev/reference/build.md, Build
    switches): CLAYSONG_NGX_SDK as --ngx-sdk; none that args give already"""
    ngx = (environ.get("CLAYSONG_NGX_SDK") or "").strip()
    return ["--ngx-sdk", ngx] if ngx and "--ngx-sdk" not in args else []


def build_args(b):
    """longshot-builder's flags for a build of base b's game, language and upscalers (with their licenses): every pack and
    runtime of a base is built as the base was, so what they share is hard-linked"""
    licenses = b.get("licenses") or []
    return (["--game", b["game_source"], "--language", LANGUAGE, "--upscaler", ",".join(b.get("upscalers") or []) or "none"]
            + (["--accept-licenses", ",".join(licenses)] if licenses else []))


# ---- `longshot-builder dev runtime` ----

def runtime_cmd(program, folder, base=None, b=None, work=None, tree=None, prepare=True, give_back=False):
    """`longshot-builder dev runtime folder`: a build of tree in work with base b's settings when b is given (over the game
    folder base, when given), else a copy of base; give_back: folder's grown caches given back to base"""
    cmd = [program, "dev", "runtime", folder]
    if base:
        cmd += ["--base", base]
    if b is not None:
        cmd += build_args(b) + ["--work", work, "--root", tree, "--store", store()] + setting_flags(os.environ)
    if give_back:
        cmd.append("--give-back")
    elif not prepare:
        cmd.append("--no-prepare-shaders")
    return cmd + output_args(True)


def dev_runtime(cmd, cwd, refused=None):
    """cmd (runtime_cmd) run; its events. A failure stops with what longshot-builder said, and refused (what to do about
    it) when given; exit status 2, a command line it does not take, is an older longshot-builder"""
    code, events = run_events(cmd, cwd, env=rust_cache_env() if "--game" in cmd else None)
    if code:
        said = [e.get("text", "") for e in events if e.get("type") == "error"]
        if code == 2:
            sys.exit("%s takes no `dev runtime`: it is older than this dev.py. Build it again from a newer tree, or set "
                     "CLAYSONG_BUILD to a newer longshot-builder" % cmd[0])
        sys.exit("longshot-builder dev runtime %s stopped (exit status %d)%s%s" % (
            cmd[3], code, ": " + said[-1] if said else "", "\n" + refused if refused else ""))
    return events


# ---- folders ----

def overlaps(a, b):
    """One folder is the other or holds it, through links and junctions too (folders on two drives never do)"""
    a, b = (os.path.normcase(os.path.realpath(x)) for x in (a, b))
    try:
        return os.path.commonpath([a, b]) in (a, b)
    except ValueError:
        return False


def pack_work(d, own=None):
    """Where a base's packs are built: one work folder every pack shares (one pack builds at a time: dev_packs.busy), its
    build_times.json the Test Farm reads; own (a pack's name, `--own-work`): that pack's own under pack-work.d/<name>/"""
    return os.path.join(d, OWN_WORK, own, "work") if own else os.path.join(d, "pack-work")


def seed_work(work, sources):
    """A work folder made, the first time, as a copy of the first of sources that is there, without rust-target/ (an older
    builder's game Rust, whose freshness cargo would judge against another tree), as copy-on-write clones: its first build
    lifts and compiles only what the change touched. Returns where it was seeded from, or None (already there, or nothing
    to copy)"""
    if os.path.isdir(work):
        return None
    for src in sources:
        if os.path.isdir(src):
            tmp = work + ".new"
            shutil.rmtree(tmp, ignore_errors=True)
            common.copy_tree(src, tmp, skip=common.RUST_TARGET)
            os.replace(tmp, work)
            return src
    return None


def seed_caches(seed, game):
    """A base's game folder given the shader caches of seed before its build: the files of seed/cache/, and, when seed is
    no game folder (no game program in it), the files beside its cache/ too (the Test Farm keeps a GPU's caches so); a
    file the game folder has already is kept. Every regular file is copied: which are the game's caches is
    longshot-builder's to say (it keeps the ones it knows of a translator, the game checks each one's stamps). Returns
    how many were copied"""
    dst = os.path.join(game, "cache")
    loose = not any(os.path.isfile(os.path.join(seed, p)) for p in GAME_PROGRAMS)
    n = 0
    for src in [os.path.join(seed, "cache")] + ([seed] if loose else []):
        for name in sorted(os.listdir(src)) if os.path.isdir(src) else ():
            p = os.path.join(src, name)
            if os.path.isfile(p) and not os.path.islink(p) and not os.path.lexists(os.path.join(dst, name)):
                os.makedirs(dst, exist_ok=True)
                common.clone(p, os.path.join(dst, name))
                n += 1
    return n


def read_json(path):
    """A JSON object from path, or None (not there, unreadable, not an object)"""
    try:
        with open(path, encoding="utf-8") as f:
            v = json.load(f)
    except (OSError, ValueError):
        return None
    return v if isinstance(v, dict) else None


def write_json(path, v):
    with open(path + ".tmp", "w", encoding="utf-8") as f:
        json.dump(v, f, indent=1)
    os.replace(path + ".tmp", path)


def read_base(d):
    with open(os.path.join(d, "base.json"), encoding="utf-8") as f:
        return json.load(f)


# ---- the commands ----

def cmd_base(a):
    tree, d = os.path.abspath(a.tree), os.path.abspath(a.dir)
    work, game = os.path.join(d, "work"), os.path.join(d, "game")
    # (a base is a commit: base.json names it, and every pack over it is told what changed since that commit)
    dirty = vcs.built_paths(vcs.changed_files(tree, head(tree)))
    if dirty:
        sys.exit("%s has uncommitted or untracked sources (%s): a base is a commit" % (tree, ", ".join(sorted(dirty)[:5])))
    licenses = []
    if not (a.upscaler or "").strip():   # (none named: the environment's, the Test Farm's way)
        upscalers, licenses = env_upscalers(os.environ)
        a.upscaler = ",".join(upscalers)
    upscalers = sorted({{"fsr": "fsr4"}.get(u, u) for u in (a.upscaler or "").lower().replace(" ", "").split(",")}
                       - {"", "none"})
    bad = [u for u in upscalers if u not in UPSCALERS]
    if bad:
        sys.exit("--upscaler: %s is not one of %s" % (", ".join(bad), ", ".join(UPSCALERS)))
    if a.seed:
        say("%d shader cache files from %s" % (seed_caches(os.path.abspath(a.seed), game), a.seed), flush=True)
    b = {"commit": head(tree), "game": game, "work": work, "game_source": os.path.abspath(a.game), "upscalers": upscalers,
         "licenses": licenses}
    t = time.time()
    program = builder(tree, os.path.join(d, BUILDER_NAME))
    events = dev_runtime(runtime_cmd(program, game, b=b, work=work, tree=tree), tree)
    b["build_s"] = round(time.time() - t)
    why = not_prepared(events)
    if why:   # (the build is kept: the game prepares at its first start)
        b["not_prepared"] = why
    write_json(os.path.join(d, "base.json"), b)
    say("base %s in %s: %d min" % (b["commit"][:8], d, b["build_s"] // 60))


def cmd_pack(a):
    d, tree = os.path.abspath(a.dir), os.path.abspath(a.tree)
    b = read_base(d)
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]*", a.name):   # (a plain name: a folder of packs/)
        sys.exit("a pack's name is letters, digits, '.', '_' and '-': %r" % a.name)
    if "game_source" not in b:
        sys.exit("the base %s was built by an older dev.py (no game_source in its base.json): make a new base" % d)
    pack = os.path.join(d, "packs", a.name)
    game = os.path.join(pack, "game")
    if os.path.isdir(pack) and not os.path.isdir(game):   # (an older dev.py's pack: its modules and files, no game folder)
        shutil.rmtree(pack)
    os.makedirs(pack, exist_ok=True)
    work = pack_work(d, a.name if a.own_work else None)
    if a.own_work:
        seeded = seed_work(work, [pack_work(d), b["work"]])
        say("pack %s: its own work folder %s%s" % (a.name, work, ", seeded from %s" % seeded if seeded else ""), flush=True)
    t = time.time()
    program = builder(tree, os.path.join(pack, BUILDER_NAME))
    dev_runtime(runtime_cmd(program, game, base=b["game"], b=b, work=work, tree=tree, prepare=False), tree)
    # (generated and deleted: the files under romfs/ a pack changes, which the Test Farm reads; a build never changes the
    # base's romfs, so none)
    write_json(os.path.join(pack, "pack.json"), {"base": b["commit"], "tree": tree, "head": head(tree), "game": game,
                                                 "generated": [], "deleted": [], "build_s": round(time.time() - t)})
    say("pack %s in %s, in %d s" % (a.name, game, time.time() - t))


def runtime_builder(d, packs):
    """The longshot-builder that copies and starts a runtime of base d with packs: CLAYSONG_BUILD's, else the pack's own (the
    builder that built its game), else this checkout's (a base's own may be older than `dev runtime`)"""
    named = os.environ.get("CLAYSONG_BUILD")
    if named:
        return named
    for p in reversed(packs):
        own = os.path.join(d, "packs", p, BUILDER_NAME)
        if os.path.isfile(own):
            return own
    return builder(ROOT, os.path.join(ROOT, "build-windows" if os.name == "nt" else "build-linux", BUILDER_NAME))


def cmd_rt(a):
    d, rt = os.path.abspath(a.dir), os.path.abspath(a.runtime)
    b = read_base(d)
    if len(a.packs) > 1:
        sys.exit("one pack at most: build one pack of both branches")
    src = os.path.join(d, "packs", a.packs[0], "game") if a.packs else b["game"]
    if not os.path.isdir(src):
        sys.exit("pack %s has no game folder (an older dev.py built it): build it again" % a.packs[0])
    for f in (b["game"], b["work"], os.path.join(d, "packs"), os.path.join(d, OWN_WORK), pack_work(d)):
        if overlaps(rt, f):
            sys.exit("%s overlaps %s: a runtime goes in a folder of its own" % (rt, f))
    program = runtime_builder(d, a.packs)
    dev_runtime(runtime_cmd(program, rt, base=src), d, refused=(
        "%s is not a copy longshot-builder can refresh: if an older dev.py made it, delete it (its caches, saves and "
        "settings go with it) or name another folder" % rt) if os.path.isdir(rt) else None)
    write_json(os.path.join(rt, "dev_packs.json"), {"base": b["commit"], "packs": a.packs, "builder": os.path.abspath(program)})
    say("%s: the base %s%s" % (rt, b["commit"][:8], " with pack %s" % a.packs[0] if a.packs else ""))


def cmd_warm(a):
    """A runtime with no pack, played once by each --run command ({runtime} in it is the runtime's folder; split as a POSIX
    shell would), its grown caches given back to the base's game folder and the PC's shared shader cache, and the runtime
    deleted: every later runtime starts warm for those scenes"""
    d = os.path.abspath(a.dir)
    b = read_base(d)
    rt = os.path.join(d, "warm-runtime")
    if os.path.exists(rt):   # (made beforehand by `rt <dir> <dir>/warm-runtime`, so the copy can run under a lock of its own)
        made = read_json(os.path.join(rt, "dev_packs.json")) or {}
        if made.get("base") != b["commit"] or made.get("packs"):
            sys.exit("%s exists and is not this base's runtime with no pack (an earlier warm-up stopped?): look at it, delete "
                     "it and run again" % rt)
        say("warming the runtime already made in %s" % rt, flush=True)
    else:
        cmd_rt(argparse.Namespace(dir=d, runtime=rt, packs=[]))
    program = (read_json(os.path.join(rt, "dev_packs.json")) or {}).get("builder") or runtime_builder(d, [])
    for cmd in a.run:
        argv = [x.replace("{runtime}", rt) for x in shlex.split(cmd)]
        say("+ " + " ".join(argv), flush=True)
        subprocess.run(argv, check=True, stdout=sys.stderr if JSON else None)
    dev_runtime(runtime_cmd(program, rt, base=b["game"], give_back=True), d)
    b["warmed"] = {"at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "runs": a.run}
    write_json(os.path.join(d, "base.json"), b)
    shutil.rmtree(rt)
    say("the base's caches warmed by %d runs" % len(a.run))


class Busy:
    """dev_packs.busy in a base's folder while a job builds, warms or copies from it: a second job on the same base is refused
    (packs share one work folder; a warm-up writes the base's caches). A marker left by a stopped job is deleted by hand"""
    def __init__(self, d, what):
        self.path, self.what = os.path.join(d, BUSY), what

    def __enter__(self):
        common.ensure_dir(os.path.dirname(self.path))
        try:
            fd = os.open(self.path, os.O_CREAT | os.O_EXCL | os.O_WRONLY)
        except FileExistsError:
            try:
                with open(self.path, encoding="utf-8") as f:
                    held = f.read().strip()
            except OSError:
                held = "?"
            sys.exit("the base is busy (%s): wait for that job, or delete %s if it is no longer running" % (held, self.path))
        self.token = "%d %s %s" % (os.getpid(), self.what, time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()))
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            f.write(self.token)
        return self

    def __exit__(self, *exc):
        try:
            with open(self.path, encoding="utf-8") as f:
                mine = f.read().strip() == self.token
            if mine:
                os.remove(self.path)
        except OSError:
            pass


def add_commands(sub):
    """`dev.py cargo` and `dev.py packs`' subcommands"""
    c = sub.add_parser("cargo", help="cargo, given tools.lock's glslang, shaderc and (Windows) llvm-mingw")
    c.set_defaults(func=cmd_cargo, takes_command=True)
    ap = sub.add_parser("packs", help="a base folder you name and its packs (the Test Farm's: its builds run directly there)",
                        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--json", action="store_true",
                    help="longshot-builder's events as JSON lines on stdout (the Test Farm's), this script's own lines on "
                         "stderr; also CLAYSONG_BUILD_JSON=1")
    ap.add_argument("--no-queue", action="store_true",
                    help="longshot-builder's compile runs directly, not as a job of the PC's queue; also CLAYSONG_QUEUE=0. "
                         "Directly anyway inside a job, for the Test Farm (CLAYSONG_BUILD with CLAYSONG_BUILD_JSON=1) and "
                         "where the queue can't be written")
    ps = ap.add_subparsers(dest="what", required=True)
    s = ps.add_parser("base", help="build a checkout's commit as a base")
    s.add_argument("dir")
    s.add_argument("--game", required=True, help="the game: a .nup, or a dump folder with romfs/ and exefs/")
    s.add_argument("--tree", default=ROOT)
    s.add_argument("--seed", help="an earlier game folder (or a folder of cache files with a cache/) whose shader caches the "
                   "base starts from")
    s.add_argument("--upscaler", default="", help="longshot-builder's --upscaler for the base and its packs (dlss,fsr4,xess); "
                   "default: the environment's (CLAYSONG_NGX_SDK, CLAYSONG_FSR, CLAYSONG_XESS_SDK)")
    s = ps.add_parser("pack", help="a checkout built into a pack over the base")
    s.add_argument("dir")
    s.add_argument("name")
    s.add_argument("--tree", default=ROOT)
    s.add_argument("--own-work", action="store_true", help="build in the pack's own work folder (<dir>/pack-work.d/<name>/work, "
                   "seeded from the shared one without rust-target/), kept warm for its next build")
    s = ps.add_parser("rt", help="a game folder to run: a copy of the base, or of its pack")
    s.add_argument("dir")
    s.add_argument("runtime")
    s.add_argument("packs", nargs="*", metavar="pack", help="the pack (one at most)")
    s = ps.add_parser("builder", help=argparse.SUPPRESS)   # (builder()'s queued job: the compile under the target's lock)
    s.add_argument("--tree", required=True)
    s.add_argument("--keep", required=True)
    s = ps.add_parser("warm", help="play a runtime of the base and give the caches it grew back to the base")
    s.add_argument("dir")
    s.add_argument("--run", action="append", required=True, help="a command that plays the runtime once; {runtime} is its folder")
    ap.set_defaults(func=command)


def command(a):
    global JSON, NO_QUEUE
    JSON = json_wanted(a)
    NO_QUEUE = bool(getattr(a, "no_queue", False))
    # (longshot-builder's per-user cache, where its shared shader cache is: the development folder's, never the player's
    # ~/.cache/longshot-builder; the Test Farm sets its own)
    os.environ.setdefault("CLAYSONG_CACHE", common.dev_path("builder-cache"))
    if a.what == "builder":
        compile_builder(os.path.abspath(a.tree), os.path.abspath(a.keep))
        return 0
    with Busy(os.path.abspath(a.dir), a.what):
        {"base": cmd_base, "pack": cmd_pack, "rt": cmd_rt, "warm": cmd_warm}[a.what](a)
    return 0
