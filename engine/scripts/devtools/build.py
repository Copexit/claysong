"""This checkout's development builds on a PC that several agents share: one shared base per commit of main, a runtime of
this checkout built over it, every step through the job queue (jobqueue.py) in the build environment a player's build
has: longshot-builder (docs/dev/reference/builder.md) and tools.lock's build tools. Linux and Windows; Python's standard
library only.
docs/dev/developing.md, *Test a change against a base*.

    dev.py base [REV]           the shared base of REV (default: where this checkout left main), built once by whoever
                                asks first (`dev.py packs base`, run by a checkout of that commit)
    dev.py rt [--empty | --re]  build-linux/rt-<checkout>/, a game folder to run: this checkout built over the nearest base
                                in its history (`longshot-builder dev runtime --base`: what it shares with the base's
                                game folder hard-linked, its shader caches seeded from it), in this checkout's own work
                                folder; --empty: build-linux/rt-base/, a copy of the base, the other half of an A/B
    dev.py game [--quick | --timing] [--fsr]
                                a whole game folder, build-linux/game/ (--quick: -O1 hot units, never measured;
                                --timing: a measured build)
    dev.py vk                   the renderer alone, its exports checked
    dev.py env                  the build environment as shell lines, for builds of your own
    dev.py bases                the shared bases, their packs and when each was last used
    dev.py builder [--tree T] -- ARGS
                                this checkout's longshot-builder (or T's) with ARGS: its build, compile or runtime with
                                the tree as its --root, the PC's stores as its --store and the tree's own work folder in
                                the development folder's work/, unless ARGS name others, the development folder's
                                builder-cache/ as its cache, a build as a job of the PC's queue (`mise run build`)

(build-windows\\ instead of build-linux/ on Windows; both git-ignored.) Nothing goes on a RAM file system (tmpfs): a build
there fills the memory, so this refuses one.

The environment:
  - longshot-builder: the checkout's own, compiled with cargo (mise.toml pins Rust) into the development folder's cargo/
    target folder (`dev.py builder`); CLAYSONG_BUILD names a program to use instead
  - the build tools a player's build uses: tools.lock's lines for this system, installed once per tools.lock into the
    development folder's tools-store/ (the build-tools program), shared by every checkout, and named to longshot-builder
    by their variables (TOOL_ENV) with CLAYSONG_OWN_TOOLS=1 (a checkout carries no tools/ of its own: build-driver's
    tools.rs). A variable you set yourself wins (CLAYSONG_HEADERS=<folder> ...)
  - DLSS: when CLAYSONG_NGX_SDK is unset, the development folder's sdk/ngx-<linux|windows> (scripts/fetch.py dlss); with
    an SDK, the builds have DLSS (--upscaler dlss)
  - the development folder's config/dev_build.json: "env" (variables for every build), "game", "fsr" (always FSR 4). The
    game: CLAYSONG_DEV_GAME, else "game", else the newest .nup in ~/Games (Windows also ~/Games/Claysong), a folder or
    two down; a .nup or a dump folder with romfs/ and exefs/
  - the stores every build shares: the development folder's store/ (CLAYSONG_STORE moves it)
"""
import hashlib
import os
import re
import shlex
import shutil
import subprocess
import sys
import time

from . import common, jobqueue, packs, vcs

ROOT = common.ROOT
WHO = "dev.py"
system = packs.system
HOT_QUICK = {"RX_HOT_OPT": "O1"}   # (docs/dev/developing.md, Build quickly: the hot units' level, in their objects' keys)
# (each tool's variable, build-driver's tools/mod.rs TOOLS: the folder longshot-builder takes it from, with CLAYSONG_OWN_TOOLS=1)
TOOL_ENV = {"windows-x64": {"llvm-mingw": "CLAYSONG_MINGW", "headers": "CLAYSONG_HEADERS", "ffmpeg": "CLAYSONG_FFMPEG",
                            "sdl": "CLAYSONG_SDL_DIR"},
            "linux-x64": {"llvm": "CLAYSONG_LLVM", "sysroot": "CLAYSONG_SYSROOT", "headers": "CLAYSONG_HEADERS",
                          "ffmpeg": "CLAYSONG_FFMPEG", "sdl": "CLAYSONG_SDL2"}}
# (what host/rx_backend.c asks the renderer's DLL for: without mkwvk_init the game draws nothing)
RENDERER_EXPORTS = ("mkwvk_init",)
CONFIG = "dev_build.json"   # (in the development folder's config/, beside the job queue's job_queue.json)


def die(text):
    common.die(WHO, text)


def say(text):
    common.say(WHO, text)


def own_dir():
    """This checkout's own build files (git-ignored)"""
    return os.path.join(ROOT, "build-windows" if common.WINDOWS else "build-linux")


def cross():
    """Whether the build is Windows' cross-built on Linux (RX_TARGET=windows)"""
    return not common.WINDOWS and os.environ.get("RX_TARGET", "").strip().lower() == "windows"


def renderer_name():
    """The renderer's file for the target built (a Windows one cross-built on Linux too: RX_TARGET=windows)"""
    return "longshot_vk.dll" if common.WINDOWS or cross() else "longshot_vk.so"


def config():
    return common.read_config(CONFIG)


def not_on_ram(path, what):
    if common.on_ram(path if os.path.exists(path) else os.path.dirname(os.path.abspath(path))):
        die("%s %s is on a RAM file system (tmpfs): a build or a game folder there fills the memory. Put it on a disk" % (what, path))


def touch(d):
    try:
        os.utime(d)   # (`dev.py bases` shows a base's time as its last use)
    except OSError:
        pass


# ---- the checkout ----

def jj_repo():
    return vcs.is_jj(ROOT)


def out(cmd, cwd=ROOT):
    return common.output(WHO, cmd, cwd)


def resolve(rev):
    """A revision (jj or git) as its full commit id"""
    try:
        return vcs.resolve(ROOT, rev)
    except subprocess.CalledProcessError as e:
        die("no commit %s: %s" % (rev, (e.stderr or e.stdout or "").strip()[-400:]))


def fork_point():
    """Where this checkout left main: the newest commit of main in its history"""
    if jj_repo():
        return resolve("heads(::@ & ::trunk())")
    for main in ("forge/main", "origin/main", "upstream/main", "main"):
        r = subprocess.run(["git", "merge-base", "HEAD", main], cwd=ROOT, capture_output=True, text=True)
        if r.returncode == 0 and r.stdout.strip():
            return r.stdout.strip()
    die("no main to start from (fetch it, or name a revision)")


def is_ancestor(commit):
    return vcs.is_ancestor(ROOT, commit)


def distance(commit):
    return vcs.distance(ROOT, commit)


# ---- the environment ----

def tool_dirs(tree=ROOT):
    """{tool: its folder}: this system's tools of a game build at their dest under the tools-store's folder, tools/<name>
    (every line's, a rule build-tools' lock.rs keeps)"""
    b = packs.tools_dir(tree)
    return {name: os.path.join(b, "tools", name) for name in TOOL_ENV[system()]}


def toolchain(tree=ROOT):
    """tree's tools.lock's tools for this system (this checkout's, or the tree `dev.py builder --tree` builds with),
    installed once (packs.install_tools), as {variable: path}"""
    b = packs.install_tools(tree)
    dirs, env = tool_dirs(tree), {"CLAYSONG_OWN_TOOLS": "1", "CLAYSONG_SHADERC": os.path.join(b, "toolchain", "shaderc"),
                                  "CLAYSONG_GLSLANG": packs.toolchain_env(tree)["CLAYSONG_GLSLANG"]}
    for name, var in TOOL_ENV[system()].items():
        if not os.path.isdir(dirs.get(name, "")):
            die("tools.lock has no %s for %s: its tool folder %s is not there" % (name, system(), dirs.get(name)))
        env[var] = dirs[name]
    return env


def game_roots():
    """The folders whose game folders may hold the game: ~/Games; on Windows also ~/Games/Claysong, the Claysong Launcher's
    builds folder (LauncherSettings.DefaultBuildsFolder)"""
    games = os.path.expanduser(os.path.join("~", "Games"))
    return [games, os.path.join(games, "Claysong")] if common.WINDOWS else [games]


def game_source(c):
    """The game, on this PC: a .nup, or a dump folder with romfs/ and exefs/ (longshot-builder's --game)"""
    named = os.environ.get("CLAYSONG_DEV_GAME") or c.get("game")
    if named:
        g = os.path.expanduser(named)
        if not (os.path.isfile(g) or (os.path.isdir(os.path.join(g, "romfs")) and os.path.isdir(os.path.join(g, "exefs")))):
            die("the game %s is neither a .nup nor a folder with romfs/ and exefs/" % g)
        return g
    found = []
    for games in game_roots():
        for top, dirs, files in os.walk(games) if os.path.isdir(games) else ():
            if top.count(os.sep) - games.count(os.sep) >= 2:   # (~/Games/<name>/<file>, ~/Games/<a>/<b>/<file> at most)
                dirs[:] = []
            found += [(os.path.getmtime(os.path.join(top, f)), os.path.join(top, f))
                      for f in files if f.lower().endswith(".nup")]
    if not found:
        die("no .nup here: set CLAYSONG_DEV_GAME (a .nup, or a dump folder with romfs/ and exefs/), or \"game\" in %s" %
            common.config_file(CONFIG))
    return max(found)[1]


def ngx_sdk():
    """(folder, the library a build links) of the development folder's NGX SDK, where scripts/fetch.py dlss puts it"""
    if common.WINDOWS:
        return common.dev_path("sdk/ngx-windows"), "nvsdk_ngx_s.lib"
    return common.dev_path("sdk/ngx-linux"), "libnvsdk_ngx.a"


def environment(quiet=False, tree=ROOT):
    """The build's environment: this one less the queue's variables, with the build tools' of tree's tools.lock (yours
    win), the NGX SDK, dev_build.json's "env" and the stores"""
    c = config()
    env = jobqueue.without_queue_vars(os.environ)
    for k, v in toolchain(tree).items():
        env.setdefault(k, v)
    ngx, ngx_lib = ngx_sdk()
    if "CLAYSONG_NGX_SDK" not in env and os.path.isfile(os.path.join(ngx, "lib", ngx_lib)):
        env["CLAYSONG_NGX_SDK"] = ngx
    elif "CLAYSONG_NGX_SDK" not in env and not quiet:
        common.say(WHO, "no NVIDIA DLSS in this build: python -I scripts/fetch.py dlss puts its SDK in %s" % ngx, err=True)
    for k, v in (c.get("env") or {}).items():
        if k not in os.environ:
            env[k] = str(v)
    env.setdefault("CLAYSONG_STORE", packs.store())
    not_on_ram(env["CLAYSONG_STORE"], "the store")
    # (longshot-builder's per-user cache, its runtimes: the development folder's, never the player's
    # ~/.cache/longshot-builder or %LOCALAPPDATA%\Claysong\Builder, that the launcher's builds use)
    env.setdefault("CLAYSONG_CACHE", common.dev_path("builder-cache"))
    return env


def upscalers(env, fsr=False):
    """longshot-builder's --upscaler for a build in env: DLSS with an NGX SDK, FSR 4 when asked (--fsr, "fsr" in
    dev_build.json)"""
    names = (["dlss"] if env.get("CLAYSONG_NGX_SDK") else []) + (["fsr4"] if fsr or config().get("fsr") else [])
    return ",".join(names) or "none"


def shell_line(k, v):
    """An assignment for this system's shell: POSIX sh's export, PowerShell's $env: on Windows"""
    if common.WINDOWS:
        return "$env:%s = '%s'" % (k, v.replace("'", "''"))
    return "export %s=%s" % (k, shlex.quote(v))


# ---- the shared bases ----

def short(commit):
    return commit[:12]


def bases():
    """[(folder, its base.json)] of the shared bases"""
    d = common.dev_path("bases")
    found = []
    for n in sorted(os.listdir(d)) if os.path.isdir(d) else ():
        try:
            found.append((os.path.join(d, n), packs.read_base(os.path.join(d, n))))
        except (OSError, ValueError):
            continue
    return found


def base_dir(commit):
    return os.path.join(common.dev_path("bases"), short(commit))


def base_for():
    """The nearest base in this checkout's history (made by longshot-builder: an older dev.py's base has no game_source)"""
    mine = [(distance(b["commit"]), p) for p, b in bases() if "game_source" in b and is_ancestor(b["commit"])]
    if not mine:
        die("no base in this checkout's history: dev.py base (it builds the one where this checkout left main)")
    return min(mine)[1]


def base_lock(d):
    """One job at a time on a shared base: <base>.lock, waited for (`dev.py packs` refuses a second job on a base, by its
    dev_packs.busy; this waits for the first instead)"""
    d = d.rstrip("/" + os.sep)
    return common.Lock(d + ".lock", waiting="%s: another job uses the base %s: waiting for it" % (WHO, os.path.basename(d)))


def packs_cmd(tree, *args):
    """`dev.py packs` of a checkout"""
    return [sys.executable, "-I", os.path.join(tree, "scripts", "dev.py"), "packs"] + list(args)


def builder_cmd(tree, *args):
    """`dev.py builder -- ARGS` of this checkout, for the tree"""
    return [sys.executable, "-I", os.path.join(ROOT, "scripts", "dev.py"), "builder"] + \
        (["--tree", tree] if tree != ROOT else []) + ["--"] + list(args)


def queued(name, mode, cmd, env, cwd=ROOT):
    """cmd through the job queue (directly when this runs inside a job already); a failure stops"""
    rc = jobqueue.run(name, mode, cmd, environ=env, cwd=cwd)
    if rc:
        die("%s failed (exit status %d)" % (name, rc))


def pack_name():
    """This checkout's pack: its folder's name"""
    return re.sub(r"[^A-Za-z0-9._-]+", "-", os.path.basename(ROOT))


# ---- commands ----

def cmd_base(a):
    commit = resolve(a.rev) if a.rev else fork_point()
    d = base_dir(commit)
    not_on_ram(d, "the base")
    if os.path.isfile(os.path.join(d, "base.json")):
        say("the base of %s is there: %s" % (short(commit), d))
        touch(d)
        return 0
    env = environment()
    game = game_source(config())
    with base_lock(d):
        if os.path.isfile(os.path.join(d, "base.json")):   # (built by whoever held the lock before)
            say("the base of %s is there: %s" % (short(commit), d))
            return 0
        # (a checkout of the commit alone, built by its own `dev.py packs base`: a base has nothing uncommitted)
        src, ws = d + ".src", "base-" + short(commit)
        shutil.rmtree(src, ignore_errors=True)
        if jj_repo():
            subprocess.run(["jj", "workspace", "forget", ws], cwd=ROOT, capture_output=True)
            out(["jj", "workspace", "add", "--name", ws, "-r", commit, src])
        else:
            out(["git", "worktree", "add", "--detach", src, commit])
        try:
            # (its shader caches: the PC's shared shader cache's for its translator, which longshot-builder seeds)
            say("building the base of %s in %s" % (short(commit), d))
            queued("base-" + short(commit)[:8], "build",
                   packs_cmd(src, "base", d, "--game", game, "--tree", src, "--upscaler", upscalers(env)), env, cwd=src)
        finally:
            if jj_repo():
                subprocess.run(["jj", "workspace", "forget", ws], cwd=ROOT, capture_output=True)
                shutil.rmtree(src, ignore_errors=True)
                subprocess.run(["git", "worktree", "prune"], cwd=ROOT, capture_output=True)
            else:
                subprocess.run(["git", "worktree", "remove", "--force", src], cwd=ROOT, capture_output=True)
    say("base of %s: %s" % (short(commit), d))
    return 0


FAR = 200   # (commits past the base after which a runtime is said to rebuild much: `dev.py base` of a newer main helps)


def runtime_dir(empty=False, re_tools=False):
    """This checkout's runtime, build-linux/rt-<checkout>, the base's copy, build-linux/rt-base (--empty), or the
    reverse-engineering build, build-linux/rt-<checkout>-re (--re)"""
    return os.path.join(own_dir(), "rt-" + ("base" if empty else pack_name() + ("-re" if re_tools else "")))


def default_runtime():
    """The runtime a game run takes when none is named: rt-<checkout>, else rt-base (`dev.py rt` makes them)"""
    for rt in (runtime_dir(), runtime_dir(empty=True)):
        if os.path.isdir(rt):
            return rt
    return runtime_dir()


def builder_program():
    """Where `dev.py builder` keeps this checkout's longshot-builder: build-linux/longshot-builder"""
    return os.path.join(own_dir(), packs.BUILDER_NAME)


def build_switches():
    """The build switches a runtime is built with: the RX_ variables and CLAYSONG_TRACY of this environment and of
    dev_build.json's "env" (a switch set for a build builds it again even when no file changed: RX_VK_PGO, Tracy)"""
    env = dict({k: str(v) for k, v in (config().get("env") or {}).items()}, **os.environ)
    return {k: v for k, v in env.items() if k.startswith("RX_") or k == "CLAYSONG_TRACY"}


def runtime_stamp(empty, d, b):
    """What a runtime was made from, as a short key: rt-base, the base's base.json (a warm-up changes it); this checkout's,
    its commit, the bytes of the files it changed since that a build reads, the build switches and the base's upscalers.
    The runtime's dev_packs.json "head" holds it once a `dev.py rt` made it"""
    h = hashlib.sha256()
    if empty:
        with open(os.path.join(d, "base.json"), "rb") as f:
            h.update(f.read())
        return h.hexdigest()[:16]
    commit, _ = vcs.commit(ROOT)
    h.update(commit.encode())
    for rel in vcs.built_paths(sorted(vcs.changed_files(ROOT, commit))):
        h.update(b"\0" + rel.encode("utf-8", "surrogateescape") + b"\0")
        try:
            with open(os.path.join(ROOT, rel), "rb") as f:
                h.update(hashlib.sha256(f.read()).digest())
        except OSError:
            h.update(b"gone")
    h.update(repr((sorted(build_switches().items()), b.get("upscalers"))).encode())
    return h.hexdigest()[:16]


def runtime_current(empty):
    """Whether the runtime is what `dev.py rt [--empty]` would make now: its dev_packs.json names the nearest base and the
    runtime_stamp it was made from"""
    d = base_for()
    made = packs.read_json(os.path.join(runtime_dir(empty), "dev_packs.json")) or {}
    try:
        b = packs.read_base(d)
        return made.get("base") == b["commit"] and made.get("head") == runtime_stamp(empty, d, b)
    except (OSError, ValueError, subprocess.CalledProcessError):
        return False


def cmd_rt(a):
    d = base_for()
    b = packs.read_base(d)
    re_tools = getattr(a, "re", False)
    if re_tools and a.empty:
        die("rt: --re or --empty, not both")
    rt = runtime_dir(a.empty, re_tools)
    not_on_ram(rt, "the runtime")
    existed = os.path.isdir(rt)
    stamp = runtime_stamp(a.empty, d, b)   # (before the build: what it was made from, an edit during it is not)
    if a.empty:
        # (this checkout's longshot-builder copies and starts it, compiled first as a build job of its own: a base's own
        # may be older than `dev runtime`. One shared job: the copy is light, and it prepares the shaders only when
        # neither the base nor the runtime has any, which takes the GPU)
        env = dict(environment(quiet=True), CLAYSONG_BUILD=packs.builder(ROOT, builder_program()))
        with base_lock(d):
            touch(d)
            made(jobqueue.run("rt-base", "shared", packs_cmd(ROOT, "rt", d, rt), environ=env, cwd=ROOT), rt, existed)
        made_from(rt, b, [], stamp, merge=True)
        return 0
    ahead = distance(b["commit"])
    if ahead > FAR:
        say("this checkout is %d commits past the base %s: the runtime builds most of what those commits touched (a base "
            "nearer, `dev.py base` of a newer main, shares more; agree with the PC's other users first)" %
            (ahead, os.path.basename(d)))
    work = common.work_dir(ROOT)
    extra = []
    env = environment()
    if re_tools:
        # (docs/dev/reference/reverse-engineering.md: every unit counts its blocks (the trace) and tests its stores (the
        # write-watch). Its own work folder, so that the ordinary runtime's lift and objects stay as they are)
        work += "-re"
        extra = ["--guest-profile", "generate"]
        env = dict(env, CLAYSONG_WATCH_STORES="1")
    not_on_ram(work, "the work folder")
    # (a first build in this checkout's work folder starts from the base's: it lifts and compiles only what changed)
    seeded = packs.seed_work(work, [b["work"]])
    if seeded:
        say("the work folder %s seeded from %s (without rust-target/)" % (work, seeded))
    with base_lock(d):
        touch(d)
        # (the build in build mode, its shaders left; then their preparation in shared mode, which takes the GPU: kept as
        # they are when the base's or the PC's shared caches hold them)
        made(jobqueue.run("rt-" + pack_name(), "build", builder_cmd(
            ROOT, "dev", "runtime", rt, "--base", b["game"], "--work", work, *packs.build_args(b), *extra,
            "--no-prepare-shaders"),
            environ=env, cwd=ROOT), rt, existed)
        made(jobqueue.run("rt-prepare-" + pack_name(), "shared", builder_cmd(
            ROOT, "dev", "runtime", rt, "--prepare-only", "--base", b["game"]), environ=env, cwd=ROOT), rt, existed)
    # (the builder that starts it: never the one an older dev.py's runtime named)
    made_from(rt, b, [pack_name()], stamp, builder=os.environ.get("CLAYSONG_BUILD") or builder_program())
    return 0


def made(rc, rt, existed):
    """A runtime's job done, or its failure said: a runtime there before may be one longshot-builder will not refresh (an
    older dev.py's), which is never deleted for you"""
    if rc:
        die("the runtime %s was not made (exit status %d)%s" % (rt, rc, (
            "; if longshot-builder refused it as a folder it can't refresh (an older dev.py made it), delete it (its "
            "caches, saves and settings go with it) and run again") if existed else ""))


def made_from(rt, b, names, stamp, builder=None, merge=False):
    """The runtime's dev_packs.json: its base, its pack, the builder that starts it (merge: the one `packs rt` wrote) and
    what it was made from (runtime_stamp: `dev.py ab` keeps a runtime that is current)"""
    path = os.path.join(rt, "dev_packs.json")
    made = (packs.read_json(path) or {}) if merge else {}
    made.update({"base": b["commit"], "packs": names, "head": stamp})
    if builder:
        made["builder"] = builder
    packs.write_json(path, made)
    say("runtime: %s" % rt)


def cmd_game(a):
    out_dir, work = os.path.join(own_dir(), "game"), os.path.join(own_dir(), "dev-work")
    not_on_ram(out_dir, "the game folder")
    not_on_ram(work, "the work folder")
    env = environment()
    if a.quick:
        env.update(HOT_QUICK)
    # (its first start prepares the shaders; CLAYSONG_NO_PREPARE=0 prepares them now)
    now = env.get("CLAYSONG_NO_PREPARE", "1") == "0"
    cmd = builder_cmd(ROOT, "dev", "build", "--game", game_source(config()), "--out", out_dir, "--work", work,
                      "--language", packs.LANGUAGE, "--upscaler", upscalers(env, a.fsr))
    queued("build-" + pack_name(), "timing-cpu" if a.timing else "build", cmd + ([] if now else ["--no-prepare-shaders"]), env)
    say("game folder: %s" % out_dir)
    return 0


def cmd_vk(a):
    work = os.path.join(own_dir(), "vk-work")
    not_on_ram(work, "the work folder")
    env = environment()
    env["RX_RELEASE"] = "1"
    so = os.path.join(work, "build", renderer_name())
    if os.path.exists(so):
        os.remove(so)
    cmd = builder_cmd(ROOT, "dev", "compile", "--only", "renderer", "--work", work, "--upscaler", upscalers(env))
    queued("vk-" + pack_name(), "light", cmd, env)
    if not os.path.isfile(so):
        die("no %s after the build" % so)
    if common.WINDOWS or cross():
        check_dll_exports(so, env)
    else:
        # (a renderer function left in an anonymous namespace is an undefined symbol: the game finds no renderer, opens no window)
        nm = subprocess.run("nm -D --undefined-only '%s' | c++filt | grep mkwvk" % so, shell=True, capture_output=True, text=True)
        bad = [l for l in nm.stdout.splitlines() if not l.lstrip().startswith("w ")]
        if bad:
            die("longshot_vk.so has undefined mkwvk symbols:\n" + "\n".join(bad))
    say("renderer: %s (symbols checked)" % so)
    return 0


def dll_exports(text):
    """The names in llvm-objdump -p's export table (its lines "  <ordinal> 0x<RVA> <name>" after "Export Table:")"""
    names, inside = set(), False
    for line in text.splitlines():
        if line.startswith("Export Table:"):
            inside = True
        elif inside and line.strip() and not line.startswith((" ", "\t")):
            inside = False
        elif inside:
            w = line.split()
            if len(w) >= 3 and w[0].isdigit() and w[1].lower().startswith("0x"):
                names.add(w[-1])
    return names


def check_dll_exports(dll, env):
    """(Windows) the DLL exports the renderer's entry points. An undefined symbol fails the symlink there, so nm's check has
    nothing to find; an entry point without __declspec(dllexport) is a DLL the game finds no renderer in"""
    mingw = env.get("CLAYSONG_MINGW", "")
    # (CLAYSONG_MINGW's own: llvm-objdump.exe on Windows, llvm-objdump in a Linux build of it)
    found = [os.path.join(mingw, "bin", n) for n in ("llvm-objdump.exe", "llvm-objdump")] if mingw else []
    objdump = next((p for p in found if os.path.isfile(p)), None) or shutil.which("llvm-objdump")
    if not objdump:
        die("no llvm-objdump to check %s's exports with (CLAYSONG_MINGW's bin)" % dll)
    r = subprocess.run([objdump, "-p", dll], capture_output=True, text=True, encoding="utf-8", errors="replace")
    missing = [n for n in RENDERER_EXPORTS if n not in dll_exports(r.stdout)]
    if r.returncode or missing:
        die("%s does not export %s: the game would find no renderer%s" % (
            os.path.basename(dll), ", ".join(missing or RENDERER_EXPORTS),
            " (%s)" % r.stderr.strip()[-300:] if r.returncode else ""))


def hardlink_dir(symlink, target):
    """symlink made to name the folder target: a symlink (Windows: a junction, which needs no administrator), an
    earlier symlink replaced. False, with nothing changed, when symlink is a real folder or file (one of its own)"""
    if os.path.lexists(symlink) and not (os.path.islink(symlink) or is_junction(symlink)):
        return False
    if os.path.lexists(symlink):
        os.rmdir(symlink) if is_junction(symlink) else os.remove(symlink)
    if common.WINDOWS:
        r = subprocess.run(["cmd", "/c", "mklink", "/J", symlink, target], capture_output=True, text=True)
        if r.returncode:
            die("%s could not be linked to %s: %s" % (symlink, target, (r.stdout + r.stderr).strip()))
    else:
        os.symlink(target, symlink, target_is_directory=True)
    return True


def is_junction(p):
    return bool(getattr(os.path, "isjunction", lambda _: False)(p))


# (where a checkout's longshot-builder takes tools.lock's tools with --root: <root>/tools/<name>, their stamps in
# <root>/.tools/, build-driver's tools/mod.rs)
TOOL_LINKS = ("tools", "toolchain", ".tools")


def cmd_tools(a):
    """tools.lock's build tools for this system installed once into the PC's shared tools-store (toolchain), and this
    checkout's tools/ and .tools/ made links to them: `longshot-builder --root .` compiles with them as a player's build
    does, and no checkout downloads or unpacks its own copy"""
    toolchain(ROOT)
    store = packs.tools_dir(ROOT)
    for name in TOOL_LINKS:
        symlink, target = os.path.join(ROOT, name), os.path.join(store, name)
        if not os.path.isdir(target):
            die("the tools-store has no %s after the install" % target)
        if hardlink_dir(symlink, target):
            say("%s -> %s" % (symlink, target))
        else:
            say("%s is a folder of this checkout's own (an older `mise run tools`): delete it to share the PC's tools-store "
                "(%s)" % (symlink, target))
    return 0


def cmd_env(a):
    env = environment()
    for k in sorted(env):
        if os.environ.get(k) != env[k]:
            print(shell_line(k, env[k]))
    return 0


def cmd_bases(a):
    now = time.time()
    found = bases()
    if not found:
        print("no bases in %s" % common.dev_path("bases"))
    nearest = None
    try:
        nearest = base_for()
    except SystemExit:   # (none in this checkout's history)
        pass
    for p, b in found:
        notes = (["this checkout's base (dev.py rt builds over it)"] if p == nearest else
                 ["in this checkout's history"] if is_ancestor(b["commit"]) else [])
        if b.get("not_prepared"):
            notes.append("shaders not prepared: %s" % b["not_prepared"])
        if "game_source" not in b:
            notes.append("an older dev.py's, never used now")
        print("%s  %s  used %s ago%s" % (short(b["commit"]), p, common.ago(now - os.path.getmtime(p)),
                                        "".join("  (%s)" % n for n in notes)))
        kept = os.path.join(p, "packs")
        old = sorted(os.listdir(kept)) if os.path.isdir(kept) else []
        if old:   # (the packs an older `dev.py pack` made there: a main checkout's dev.py still makes and reads them)
            print("    packs of an older dev.py: %s" % ", ".join(old))
    return 0


# (longshot-builder's `dev` commands that take --root, --store and --work: a runtime's only when it builds, with --game)
RUNS_IN_TREE = ("build", "compile", "runtime")
# (longshot-builder's developer commands, which it takes after `dev`: `build` among them when it names no --profile)
DEV_COMMANDS = ("build", "image", "index", "compile", "prepare", "runtime", "share", "sources", "stamps", "storage")


def builder_args(args):
    """args as longshot-builder takes them: a developer's command (DEV_COMMANDS; a build of no --profile) after `dev`,
    so `dev.py builder -- build --game ... --out ...` and `-- compile ...` keep working"""
    profile = any(x == "--profile" or x.startswith("--profile=") for x in args)
    if args and args[0] in DEV_COMMANDS and not (args[0] == "build" and profile):
        return ["dev"] + list(args)
    return list(args)


def named(args, flag):
    return any(x == flag or x.startswith(flag + "=") for x in args)


def cmd_builder(a):
    """`dev.py builder [--tree T] -- ARGS`: longshot-builder of the checkout T with ARGS (its --root the checkout, its
    --store the PC's stores, its --work T's own work folder, unless ARGS name them), its exit status; the program kept in
    T's build-<system>/"""
    tree = os.path.abspath(a.tree)
    args = builder_args(a.command)
    if not args:
        die("longshot-builder's arguments after --")
    packs.JSON = packs.json_wanted(a)
    program = packs.builder(tree, os.path.join(tree, os.path.basename(own_dir()), packs.BUILDER_NAME))
    dev = args[0] == "dev"
    word = args[1] if dev and len(args) > 1 else args[0]
    # (a build or a compile, a profile's build among them, a runtime that builds: the build's environment, a job)
    heavy = word in RUNS_IN_TREE and (word != "runtime" or named(args, "--game"))
    if dev and heavy:
        args += (["--root", tree] if not named(args, "--root") else []) + \
            (["--store", packs.store()] if not named(args, "--store") else [])
        # (the tree's own work folder in the development folder (common.work_dir: one per checkout), not a player's
        # work folder in the per-user cache, unless --work names one)
        if not named(args, "--work"):
            args += ["--work", common.work_dir(tree)]
    # (every command, a check, stamps, prepare or index too: the development folder's builder-cache/, never the player's)
    env = dict(os.environ)
    env.setdefault("CLAYSONG_CACHE", common.dev_path("builder-cache"))
    if heavy:
        # (the tools of the tree's own tools.lock, which its builder reads with --root tree: not this checkout's when
        # --tree names another; the NGX SDK, dev_build.json's "env" and the store)
        env = environment(quiet=True, tree=tree)
        if dev:
            args += packs.setting_flags(env, args)
        else:
            # (a profile's build takes its places from the environment alone: the tree, the PC's stores)
            env.setdefault("CLAYSONG_ROOT", tree)
            env.setdefault("CLAYSONG_STORE", packs.store())
    if word in packs.OUTPUT_COMMANDS and not named(args, "--output"):
        args += packs.output_args()
    packs.say("+ " + " ".join([program] + args), flush=True)
    if heavy:
        # (a build through the PC's job queue, `mise run build` and `build-dev` too; directly inside a job already)
        return packs.build_job("longshot-builder-" + word, [program] + args, dict(env, **packs.rust_cache_env(env)), tree,
                               "longshot-builder %s of %s" % (word, os.path.basename(tree)))
    return subprocess.run([program] + args, cwd=tree, env=env).returncode


def add_commands(sub):
    """dev.py's build commands: base, rt, game, vk, env, bases, builder"""
    def add(name, func, text):
        p = sub.add_parser(name, help=text, description=text)
        p.set_defaults(func=func)
        return p
    s = add("base", cmd_base, "the shared base of REV, built when no one has")
    s.add_argument("rev", nargs="?", help="a revision of main (default: where this checkout left main)")
    s = add("rt", cmd_rt, "a game folder to run: this checkout built over the nearest base in its history")
    s.add_argument("--empty", action="store_true", help="a copy of the base alone, the other half of an A/B")
    s.add_argument("--re", action="store_true", help="the reverse-engineering build, rt-<checkout>-re: the trace's "
                   "counters and the write-watch (docs/dev/reference/reverse-engineering.md); never measure it")
    s = add("game", cmd_game, "a whole game folder from this checkout (longshot-builder)")
    speed = s.add_mutually_exclusive_group()
    speed.add_argument("--quick", action="store_true", help="-O1 hot units: faster to build, slower to run; never measure it")
    speed.add_argument("--timing", action="store_true", help="a measured build (the queue's timing-cpu mode)")
    s.add_argument("--fsr", action="store_true", help="with AMD FSR 4 (\"fsr\": true in dev_build.json: always)")
    add("vk", cmd_vk, "the renderer alone, its exports checked")
    add("env", cmd_env, "the build environment, as shell lines")
    add("tools", cmd_tools, "tools.lock's build tools into the PC's shared tools-store, linked from this checkout's tools/")
    add("bases", cmd_bases, "the shared bases, their packs and when each was last used (`dev.py disk --prune` removes "
        "the unused ones)")
    s = add("builder", cmd_builder, "this checkout's longshot-builder with the arguments after -- (`mise run build`)")
    s.add_argument("--tree", default=ROOT, help="the checkout whose longshot-builder, tools and sources (default this one)")
    s.set_defaults(takes_command=True)
