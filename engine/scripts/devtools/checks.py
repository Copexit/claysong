"""In-game check groups of your own, run on this checkout's newest build with as little building and as few game launches
as the change allows: `dev.py check`. The groups themselves (what to play, what to look for) stay outside the repository,
in a folder or a file you name with --checks; this runs them. docs/dev/developing.md, *Run your own in-game checks*.

    dev.py check --checks DIR|FILE [GROUP...] [--only-failed | --milestone] [--build auto|none|pack|full] [--dry-run]
                 [--set MOD:KEY=VALUE]...
    dev.py check --checks DIR|FILE --status

What it does, each time:
  1. What changed since the last build that passed (`jj diff --name-only` from it, the working copy included): nothing a
     build reads (none); only TypeScript system mods' sources (ts: game/mods/<m>/src/** and mod.toml of a mod with no
     Cargo.toml, and no mod.toml key in RESTART_KEYS changed, compared parsed); the lift's inputs, the hook sites
     or the builder (full: FULL_PATHS); anything else (pack). The first run, with no build yet, compares with the base.
  2. none and ts build nothing: the groups run on the last build, ts with HOS_SYSTEM_MODS_DIR set to a copy of the
     checkout's game/mods. pack is `dev.py rt`, this checkout built over the PC's shared base (never moved); full is a whole
     build of the checkout into the check's own game folder (`longshot-builder dev runtime`: its shader caches seeded from
     the PC's shared cache). The build runs through the queue in build mode, the shaders' preparation after it in
     shared mode (none when the caches seeded hold it).
  3. The groups, merged into launches (the groups that name the same "launch" share one game launch, one queue job),
     each launch a job of the queue in shared mode, side by side as the queue's shared slots allow. A crash in one group
     is recorded as that group's failure; the launch starts again with the groups after it.
  4. Each group's judge says PASS, FAIL or INFO lines; a group passes with a PASS and no FAIL. The state (the last build,
     each group's last result and the revision it ran at) is kept in the development folder's checks/, never in the
     checkout: --only-failed runs the groups that did not pass last time.

The checks file (DIR/checks.json, or the FILE named), JSON:
  {
    "name": "mine",                 the state's name (default: the folder's or file's name)
    "env": {"K": "V"},              for every command of every launch
    "settings": FILE.toml,          the game's settings for every launch (settings.toml's form: ["<mod id>"] tables),
                                    passed as LONGSHOT_SET entries; a launch's and a group's "settings" go over it, and
                                    dev.py check --set MOD:KEY=VALUE over them all
    "gate": [CMD],                  run before each job is queued, until it exits 0 (60 s apart): a memory gate, say
    "driver": [CMD],                runs a launch's merged bridge steps ({batch}/cmd.txt); default none (only "run" groups)
    "timeout": 3600,                a launch's driver, in seconds
    "restarts": 3,                  how many times a launch starts again after a crash
    "seed_work": DIR,               a warm work folder the first whole build starts from (copied, without rust-target/)
    "seed_game": DIR,               a game folder whose shader caches the first whole build starts from
    "warm_up": true,                the first launch starts alone until its game wrote its caches (WARM_S at most),
                                    which the others then start from
    "launches": {"NAME": {"env": {}, "settings": FILE.toml, "setup": [CMD], "teardown": [CMD], "mem_gb": 2}},
                                    mem_gb: the launch's expected memory; it is queued once MemAvailable holds it and
                                    2 GB more (and the gate passes), at most --jobs (3) launches at once
    "groups": {
      "NAME": {
        "launch": "NAME",           the launch it shares (default: its own)
        "prepare": [CMD],           before its steps are made
        "steps": [CMD],             writes its bridge steps, one JSON object a line, to {steps}
        "run": [CMD],               instead of steps: a command that plays the game itself (a launch of its own)
        "judge": [CMD],             prints its PASS/FAIL/INFO lines (default: the run's own output)
        "paths": [REGEX],           the repository paths it reads: a normal run runs it, once it passed, only when a
                                    file changed since matches one (default: any file a build reads)
        "known_noise": [REGEX],     a FAIL line one matches is said as KNOWN and fails nothing (also the checks
                                    file's and a launch's "known_noise": a launch-level failure such as a fallback)
        "env": {"K": "V"},
        "settings": FILE.toml       its own settings, over the launch's: for a "run" group's game (groups that share a
                                    launch share its game and its settings)
      }
    }
  }
A launch's setup prints NAME=VALUE lines that join its environment; its teardown runs at its end, whatever happened.
In every command and value: {checks} (the checks folder), {tree} (this checkout), {game} (the launch's own copy of the
build), {builder} (longshot-builder of the build), {out} (the launch's folder), {batch} (where its driver runs),
{group}, {group_out} (the group's folder), {steps} (the file its steps go to), {run} (this run's folder).

The driver: started with CHECK_BATCH={batch} and CHECK_PROGRESS={batch}/progress.jsonl, it plays {batch}/cmd.txt, where
each group's steps follow an {"op": "check", "name": GROUP} line and the last line is {"op": "exit"}, and appends a line
{"check": GROUP, "state": "start" | "done" | "crashed", "why": ...} to CHECK_PROGRESS as each group starts, ends or
crashes. A group that started and neither ended nor crashed when the driver stopped crashed.
"""
import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import time

from . import common, mod_manifest, packs, runset, vcs

ROOT = common.ROOT
WHO = "dev.py check"
CHECKS_FILE = "checks.json"
# (what a whole build is for: the lift's inputs (the lifter's crates, the hook sites, the site table), the builder's
# crates that drive it, the generated sources and the lock or toolchain they are built with)
FULL_PATHS = re.compile(r"^(builder/crates/(a64|lift|llvm|mir|passes|sem|sites|edits|build-compile|build-driver|build-core|"
                        r"synthetic-game|longshot-builder)/|builder/Cargo\.(toml|lock)$|game/sites/|"
                        r"game/crates/(site-table|game-sites|guest)/|(.*/)?sites\.toml$|gen/|toolchain/|(.*/)?Cargo\.lock$|"
                        r"rust-toolchain)")
TS_SOURCE = re.compile(r"^game/mods/([^/]+)/(src/.+|mod\.json|mod\.toml)$")
# (a manifest key whose change the game takes only from a build or at a start of its table: the API it is written for, its
# hooks and sites, what it may do, its id, its runtime and how a system mod is switched on)
RESTART_KEYS = ("abi", "api", "hooks", "sites", "permissions", "id", "runtime", "system")
KINDS = ("none", "ts", "pack", "full")
PLACEHOLDER = re.compile(r"\{(checks|tree|game|builder|out|batch|group|group_out|steps|run)\}")


def say(text):
    common.say(WHO, text)


def die(text):
    common.die(WHO, text)


# ---- what changed, and what to build ----


def manifest_text(text_of, folder):
    """The text of the mod `folder`'s mod.toml through text_of, None when it has none"""
    return text_of("%s/%s" % (folder, mod_manifest.NAME))


def manifest_change(old, new):
    """Why a manifest's change needs a build (its text at the two revisions, None where it is not there), or None: only
    keys outside RESTART_KEYS changed. Compared parsed, so spacing and key order never count"""
    if old is None or new is None:
        return "a manifest %s" % ("added" if old is None else "removed")
    try:
        a, b = mod_manifest.loads(old), mod_manifest.loads(new)
    except ValueError as e:
        return "a manifest that does not parse (%s)" % e
    if not isinstance(a, dict) or not isinstance(b, dict):
        return "a manifest that is not an object"
    keys = [k for k in RESTART_KEYS if a.get(k) != b.get(k)]
    return "its %s changed" % ", ".join(keys) if keys else None


def classify(changed, old_text, new_text):
    """(kind, why) for the files changed since the last build: KINDS' none, ts, pack or full. old_text(path) and
    new_text(path) give a file's text at the last build and now (None: not there)"""
    built = vcs.built_paths(sorted(changed))
    if not built:
        return "none", "no file a build reads changed"
    full = [p for p in built if FULL_PATHS.match(p)]
    if full:
        return "full", "the lift, the hook sites or the builder changed: %s" % ", ".join(full[:3])
    why = None
    for p in built:
        m = TS_SOURCE.match(p)
        if not m:
            why = why or "%s is not a TypeScript system mod's source" % p
            continue
        cargo = "game/mods/%s/Cargo.toml" % m.group(1)
        if new_text(cargo) is not None or old_text(cargo) is not None:
            why = why or "%s is a Rust system mod's (compiled into the game)" % p
        elif m.group(2) == mod_manifest.NAME:
            folder = "game/mods/%s" % m.group(1)
            r = manifest_change(manifest_text(old_text, folder), manifest_text(new_text, folder))
            if r:
                why = why or "%s: %s" % (p, r)
    if why:
        return "pack", why
    return "ts", "only TypeScript system mods changed (%d files): no build, their sources run as they are" % len(built)


def tree_text(tree, rev):
    """old_text/new_text for classify: a file's text at rev (None: the working copy's)"""
    def read(path):
        if rev is None:
            try:
                with open(os.path.join(tree, *path.split("/")), encoding="utf-8", errors="replace") as f:
                    return f.read()
            except OSError:
                return None
        try:
            return vcs.show(tree, rev, path)
        except (subprocess.CalledProcessError, OSError):
            return None
    return read


def current_rev(tree):
    """The commit the checkout is at now, its working copy included (jj: @, snapshotted first)"""
    if vcs.is_jj(tree):
        return vcs.run(tree, ["jj", "log", "-r", "@", "--no-graph", "-T", "commit_id"])
    return vcs.resolve(tree, "HEAD")


# ---- the groups ----

def load_spec(path):
    """The checks file (a folder's checks.json, or the file) as (folder, spec), its groups checked"""
    path = os.path.abspath(os.path.expanduser(path))
    f = os.path.join(path, CHECKS_FILE) if os.path.isdir(path) else path
    try:
        with open(f, encoding="utf-8") as h:
            spec = json.load(h)
    except (OSError, ValueError) as e:
        die("the checks file %s: %s" % (f, e))
    spec.setdefault("name", os.path.basename(path if os.path.isdir(path) else os.path.splitext(path)[0]))
    groups = spec.get("groups")
    if not isinstance(groups, dict) or not groups:
        die("%s has no \"groups\"" % f)
    for g, s in groups.items():
        if bool(s.get("steps")) == bool(s.get("run")):
            die("group %s: give it \"steps\" (bridge steps the launch's driver plays) or \"run\" (a command), one of them" % g)
        if s.get("steps") and not spec.get("driver"):
            die("group %s has steps, but the checks file names no \"driver\" to play them" % g)
        if s.get("run") and s.get("launch") not in (None, g):
            die("group %s runs a command of its own: it is a launch of its own (no \"launch\")" % g)
    return os.path.dirname(f), spec


def select(spec, state, named=(), only_failed=False, milestone=False, changed_since=None):
    """The groups to run, in the checks file's order: those named; with only_failed those whose last result was no pass
    (or that never ran); with milestone all; else (a normal run) the changed groups: each that did not pass last time,
    and each that did pass whose inputs changed since the revision it passed at (changed_since(rev): the files changed
    since, None when that can't be said). A group's inputs are its "paths" (regexes of repository paths), else anything
    a build reads"""
    groups = list(spec["groups"])
    unknown = [g for g in named if g not in groups]
    if unknown:
        die("no group %s (the groups: %s)" % (", ".join(unknown), ", ".join(groups)))
    if named:
        return [g for g in groups if g in named]
    last = state.get("groups", {})
    if only_failed:
        return [g for g in groups if not last.get(g, {}).get("ok")]
    if milestone or changed_since is None:
        return groups
    out = []
    for g in groups:
        r = last.get(g) or {}
        changed = changed_since(r["rev"]) if r.get("ok") and r.get("rev") else None
        if changed is None or reads(spec["groups"][g], changed):
            out.append(g)
    return out


def reads(group, changed):
    """Whether a change (its files) reaches a group: a file its "paths" match, else a file a build reads"""
    pats = group.get("paths")
    if pats:
        return any(re.search(p, f) for p in pats for f in changed)
    return bool(vcs.built_paths(sorted(changed)))


def noise(spec, g):
    """The known-noise regexes for a group: the checks file's, its launch's and its own known_noise"""
    launch = launch_of(spec, g)
    pats = list(spec.get("known_noise") or ()) + list(((spec.get("launches") or {}).get(launch) or {}).get(
        "known_noise") or ()) + list(spec["groups"][g].get("known_noise") or ())
    return [re.compile(p) for p in pats]


def mark_noise(text, pats):
    """text with each FAIL line a known-noise regex matches said as KNOWN instead (it fails nothing)"""
    out = []
    for line in text.splitlines():
        if line.startswith("FAIL") and any(p.search(line) for p in pats):
            line = "KNOWN" + line[4:]
        out.append(line)
    return "\n".join(out) + ("\n" if text.endswith("\n") else "")


def launch_of(spec, g):
    return g if spec["groups"][g].get("run") else spec["groups"][g].get("launch") or g


def merge(spec, groups):
    """{launch: [its groups]} in the order the groups come: the groups that name one launch share it"""
    out = {}
    for g in groups:
        out.setdefault(launch_of(spec, g), []).append(g)
    return out


def fill(value, ph):
    """value (a command's word, a list or a dict of them) with its {placeholders} put in"""
    if isinstance(value, list):
        return [fill(v, ph) for v in value]
    if isinstance(value, dict):
        return {k: fill(v, ph) for k, v in value.items()}
    if isinstance(value, str):
        return PLACEHOLDER.sub(lambda m: str(ph.get(m.group(1), m.group(0))), value)
    return value


def judge_lines(text):
    """(passes, fails) of a judge's output: its lines that start PASS and FAIL"""
    lines = text.splitlines()
    return [x for x in lines if x.startswith("PASS")], [x for x in lines if x.startswith("FAIL")]


def verdict(rc, text, crashed=None):
    """Whether a group passed: its judge exited 0, said a PASS and no FAIL, and the game never crashed in it"""
    passes, fails = judge_lines(text)
    return rc == 0 and bool(passes) and not fails and not crashed


def read_progress(path):
    """{group: its last state} from a driver's progress lines, and the last group started"""
    seen, last = {}, None
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            for line in f:
                try:
                    p = json.loads(line)
                except ValueError:
                    continue
                if isinstance(p, dict) and p.get("check"):
                    seen[p["check"]] = p
                    if p.get("state") == "start":
                        last = p["check"]
    except OSError:
        pass
    return seen, last


def after_driver(groups, progress, rc):
    """What became of a driver's groups: (done, crashed {group: why}, left): a group that started and neither ended nor
    crashed when it stopped crashed (rc names how it stopped); the groups after a crash, never started, are left for the
    launch's next start. A driver that ended on its own leaves no group unstarted that it was given: those are crashed too"""
    seen, last = progress
    done, crashed, left = [], {}, []
    for g in groups:
        p = seen.get(g)
        if p is None:
            left.append(g)
        elif p.get("state") == "done":
            done.append(g)
        elif p.get("state") == "crashed":
            crashed[g] = p.get("why") or "the game stopped"
        else:
            crashed[g] = "the driver stopped (exit status %s) while it ran" % rc
    if rc == 0 and left:   # (a driver that went on after a crash and ended: nothing to start it again for)
        crashed.update({g: "the driver ended before it" for g in left})
        left = []
    return done, crashed, left


# ---- state ----

def state_dir(spec):
    name = re.sub(r"[^A-Za-z0-9._-]+", "-", "%s--%s" % (spec["name"], os.path.basename(ROOT)))
    return os.path.join(common.dev_path("checks"), name)


def read_state(d):
    try:
        with open(os.path.join(d, "state.json"), encoding="utf-8") as f:
            s = json.load(f)
        return s if isinstance(s, dict) else {}
    except (OSError, ValueError):
        return {}


def write_state(d, s):
    os.makedirs(d, exist_ok=True)
    tmp = os.path.join(d, "state.json.new")
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(s, f, indent=1)
    os.replace(tmp, os.path.join(d, "state.json"))


# ---- the build ----

def plan_build(state, forced):
    """(kind, why, since): what to build, from the files changed since the last build that passed (or the base, before
    the first). forced: --build's choice when not auto"""
    last = state.get("build") or {}
    have = last.get("game") and os.path.isdir(last["game"])
    if forced not in (None, "auto"):
        if forced in ("none", "ts") and not have:
            die("--build %s: no build to run on yet" % forced)
        return forced, "--build %s" % forced, last.get("rev")
    if not have:
        from . import build
        try:
            since = packs.read_base(build.base_for())["commit"]
        except SystemExit:
            return "full", "no build yet, and no base in this checkout's history", None
        kind, why = classify(vcs.changed_files(ROOT, since), tree_text(ROOT, since), tree_text(ROOT, None))
        kind = "full" if kind == "full" else "pack"
        return kind, "no build yet: since the base, %s" % why, since
    since = last["rev"]
    try:
        changed = vcs.changed_files(ROOT, since)
    except subprocess.CalledProcessError:
        return "full", "no diff from the last build's %s" % since[:12], since
    kind, why = classify(changed, tree_text(ROOT, since), tree_text(ROOT, None))
    return kind, why, since


def gate(spec):
    cmd = spec.get("gate")
    while cmd and subprocess.call(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL):
        time.sleep(60)


JOBS = 3   # (game launches at once, --jobs; each also waits for its memory, wait_memory)
MEM_GB = 2.0   # (a launch's expected memory when its "mem_gb" says none)
MEM_SPARE_GB = 2.0   # (what stays free beside it)


def mem_available_gb(meminfo="/proc/meminfo"):
    """MemAvailable in GB, or None where the system has no /proc/meminfo"""
    try:
        with open(meminfo, encoding="ascii", errors="replace") as f:
            for line in f:
                if line.startswith("MemAvailable:"):
                    return int(line.split()[1]) / (1 << 20)
    except (OSError, ValueError, IndexError):
        pass
    return None


def mem_need_gb(spec, launch):
    """What a launch needs free before it is queued: its "mem_gb" (else MEM_GB) and MEM_SPARE_GB"""
    return float((spec.get("launches") or {}).get(launch, {}).get("mem_gb", MEM_GB)) + MEM_SPARE_GB


def wait_memory(launch, need, read=mem_available_gb, sleep=time.sleep, every=30):
    """Until MemAvailable is at least need GB (said once a minute while it waits); at once where it can't be read"""
    said = 0.0
    while True:
        have = read()
        if have is None or have >= need:
            return
        if time.time() - said >= 60:
            say("%s waits for memory: %.1f GB free, %.1f GB wanted" % (launch, have, need))
            said = time.time()
        sleep(every)


def run_limited(items, jobs, start, sleep=time.sleep, every=2.0, after_first=None):
    """start(item) for each item in order, at most jobs of them running at once (start returns something with
    poll(), None while it runs); waits for all. after_first(item, started): called once the first is started, before
    the second (the warm-up: the others start from the caches the first made). Returns the started ones, in order"""
    started, running = [], []
    for item in items:
        if len(started) == 1 and after_first:
            after_first(items[0], started[0])
        while len(running) >= max(1, jobs):
            running = [p for p in running if p.poll() is None]
            if len(running) >= max(1, jobs):
                sleep(every)
        p = start(item)
        started.append(p)
        running.append(p)
    while any(p.poll() is None for p in running):
        sleep(every)
    return started


CACHE_DIR = "cache"   # (the game's caches in its game folder, gpu/vk/vk_paths.h cache_path)
WARM_STAMP = ".check-warm"   # (in the build's cache/: its first launch's caches were taken in once)
WARM_S = 600   # (the longest a warm-up waits for the first launch's caches: l8-3's first boots took 180 to 430 s)


# (the renderer's program cache, plain or compressed (gpu/vk/vk_progcache.cpp): the one cache every first boot writes,
# so the warm-up waits on it)
PROGRAM_CACHES = ("longshot_programs.bin", "longshot_programs.zst.bin")


def program_cache_times(cache):
    times = []
    for name in PROGRAM_CACHES:
        try:
            times.append(os.path.getmtime(os.path.join(cache, name)))
        except OSError:
            pass
    return times


def caches_written(cache, since):
    """Whether the program cache in cache/ was written after since and has not changed for 10 s"""
    newest = max(program_cache_times(cache), default=0)
    return newest > since and time.time() - newest >= 10


def warm_up(out, game, proc, builder=None, timeout=WARM_S, sleep=time.sleep, clock=time.time):
    """The first launch's first caches (the driver's pipelines, made again at its first boot when the build's were made
    for other settings) taken into the build as soon as its game wrote them, before the other launches start: each of
    them would otherwise make them again (minutes a launch). Gives up after timeout, or when the launch ends"""
    stamp = os.path.join(game, CACHE_DIR, WARM_STAMP)
    if os.path.isfile(stamp):   # (an earlier run's first boot already gave this build its caches: nothing to wait for)
        say("warm-up: the build is warm from an earlier run: the others start at once")
        return 0
    t0, cache = clock(), os.path.join(out, "game", CACHE_DIR)
    copied = False   # (the clock runs from the launch's copy of the build: its job may wait in the queue first)
    while clock() - t0 < timeout and proc.poll() is None:
        if not copied:
            copied = os.path.isdir(os.path.join(out, "game"))
            t0 = clock()
        elif caches_written(cache, t0):
            if harvest(os.path.join(out, "game"), game, builder):
                say("warm-up: the first launch's first boot gave its caches to the build, for the others")
            with open(stamp, "w", encoding="ascii") as f:
                f.write("warm\n")
            return 1
        sleep(5)
    say("warm-up: no caches from the first launch within %d s: the others start without them" % (clock() - t0))
    own = os.path.join(game, CACHE_DIR)
    if proc.poll() is None and program_cache_times(own):
        with open(stamp, "w", encoding="ascii") as f:   # (it had its caches already: the next run doesn't wait)
            f.write("warm\n")
    return 0


def do_build(kind, spec, d, rev):
    """The build for kind (pack or full) through the queue: {"game", "builder", "kind", "rev"}; a failure stops"""
    from . import build
    from types import SimpleNamespace
    gate(spec)
    if kind == "pack":
        build.cmd_rt(SimpleNamespace(empty=False))
        return {"kind": kind, "rev": rev, "game": build.runtime_dir(), "builder": build.builder_program()}
    game, work = os.path.join(d, "game"), common.work_dir(ROOT)
    build.not_on_ram(game, "the check's game folder")
    seed = spec.get("seed_work")
    if seed and os.path.isdir(seed) and packs.seed_work(work, [seed]):   # (a warm first build: never its cargo target)
        say("the work folder %s seeded from %s (without rust-target/)" % (work, seed))
    # (a first build over seed_game, an earlier game folder: its shader caches taken when its translator is this one's,
    # its files of the same bytes hard-linked; then the PC's shared shader cache's)
    seed = spec.get("seed_game")
    over = ["--base", seed] if seed and os.path.isdir(seed) and not os.path.isdir(game) else []
    env = build.environment()
    build.queued("check-build-" + build.pack_name(), "build", build.builder_cmd(
        ROOT, "dev", "runtime", game, *over, "--game", build.game_source(build.config()), "--work", work, "--language",
        packs.LANGUAGE, "--upscaler", build.upscalers(env), "--no-prepare-shaders"), env)
    gate(spec)
    # (the preparation in shared mode, which takes the GPU: none when the caches seeded hold it)
    build.queued("check-prepare-" + build.pack_name(), "shared", build.builder_cmd(
        ROOT, "dev", "runtime", game, "--prepare-only", *over), env)
    return {"kind": kind, "rev": rev, "game": game, "builder": build.builder_program()}


# ---- a launch (inside its queue job) ----

def run_cmd(cmd, env, log, cwd=None, timeout=None):
    """cmd, its output (stdout and stderr) into log; its exit status (124 on the timeout), and its output"""
    os.makedirs(os.path.dirname(log), exist_ok=True)
    with open(log, "w", encoding="utf-8") as f:
        try:
            rc = subprocess.call(cmd, env=env, stdout=f, stderr=subprocess.STDOUT, cwd=cwd, timeout=timeout)
        except subprocess.TimeoutExpired:
            rc = 124
        except OSError as e:
            f.write("%s: %s\n" % (WHO, e))
            rc = 127
    with open(log, encoding="utf-8", errors="replace") as f:
        return rc, f.read()


def harvest(copy, game, builder):
    """The caches a launch's copy of the build grew or made again given back to the build, under its lock (`longshot-builder
    dev runtime <copy> --base <build> --give-back`: only the game's cache files, the ones of another translator never):
    the next launch starts warm. Never the shared base: game is the check's own build. Whether they were"""
    if not builder or not os.path.isfile(builder) or not os.path.isdir(os.path.join(copy, CACHE_DIR)):
        return False
    with common.Lock(game.rstrip("/" + os.sep) + ".caches.lock"):
        env = dict(os.environ)
        env.setdefault("CLAYSONG_CACHE", common.dev_path("builder-cache"))
        r = subprocess.run([builder, "dev", "runtime", copy, "--base", game, "--give-back", "--output", "text"], env=env,
                           stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace")
    if r.returncode:
        say("the caches of %s were not given back to %s: %s" % (copy, game, r.stdout.strip()[-300:]))
    return r.returncode == 0


def launch_env(plan, spec, launch, ph):
    """A launch's environment: this one, the checks file's "env", the run's (HOS_SYSTEM_MODS_DIR for a TypeScript-only
    change), the launch's own; placeholders put in"""
    env = dict(os.environ)
    # (the builder that built the check's game starts it: the game refuses any other start, claysong_bridge.builder_for)
    if plan.get("builder") and os.path.isfile(plan["builder"]):
        env.setdefault("CLAYSONG_BUILD", plan["builder"])
    env.update({k: str(v) for k, v in fill(spec.get("env") or {}, ph).items()})
    env.update(plan.get("env") or {})
    env.update({k: str(v) for k, v in fill((spec.get("launches") or {}).get(launch, {}).get("env") or {}, ph).items()})
    # (the game's settings for the run: the checks file's "settings", the launch's, then dev.py check --set over them)
    files = [spec.get("settings"), (spec.get("launches") or {}).get(launch, {}).get("settings")]
    return with_settings(env, [fill(f, ph) for f in files if f], plan.get("set") or [])


def with_settings(env, files, sets):
    """env with LONGSHOT_SET's entries after its own: each settings file's (settings.toml's form, runset.py), then sets
    (dev.py check --set), the last a setting's winning"""
    if not files and not sets:
        return env
    try:
        entries = [e for f in files for e in runset.from_file(f)] + list(sets)
    except ValueError as e:
        raise SystemExit("%s: %s" % (WHO, e)) from e
    return dict(env, **{runset.SWITCH: runset.joined(env.get(runset.SWITCH), entries)})


def group_env(spec, s, env, gph):
    """A group's commands' environment: the launch's, the group's "env", its "settings" file over the launch's (a "run"
    group's game takes them; groups that share a launch share its game, whose settings are the launch's), --set over all"""
    genv = dict(env, **{k: str(v) for k, v in fill(s.get("env") or {}, gph).items()})
    return with_settings(genv, [fill(s["settings"], gph)] if s.get("settings") else [], spec.get("_set") or [])


def run_launch(run_dir, launch):
    """One launch, inside its queue job: its own copy of the build, its setup, its groups (a command's, or the bridge
    steps of every group in it played by one driver, started again after a crash with the groups left), the judges,
    its teardown; each group's result.json"""
    with open(os.path.join(run_dir, "plan.json"), encoding="utf-8") as f:
        plan = json.load(f)
    _, spec = load_spec(plan["checks"])
    groups = plan["launches"][launch]
    out = os.path.join(run_dir, launch)
    shutil.rmtree(out, ignore_errors=True)
    copy = os.path.join(out, "game")
    common.copy_tree(plan["game"], copy)
    ph = {"checks": plan["checks"], "tree": ROOT, "game": copy, "builder": plan["builder"], "out": out, "run": run_dir}
    spec["_set"] = plan.get("set") or []   # (dev.py check --set: over a group's settings too, group_env)
    env = launch_env(plan, spec, launch, ph)
    ls = (spec.get("launches") or {}).get(launch, {})
    results = {}
    try:
        if ls.get("setup"):
            rc, text = run_cmd(fill(ls["setup"], ph), env, os.path.join(out, "setup.log"))
            for line in text.splitlines() if rc == 0 else ():
                k, eq, v = line.strip().partition("=")
                if eq and re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", k):
                    env[k] = v
            say("%s: setup exit status %d" % (launch, rc))
        bridge = [g for g in groups if spec["groups"][g].get("steps")]
        for g in groups:
            if spec["groups"][g].get("run"):
                results[g] = run_group(spec, g, ph, env, out)
        if bridge:
            results.update(run_bridge(spec, bridge, ph, env, out))
    finally:
        if ls.get("teardown"):
            run_cmd(fill(ls["teardown"], ph), env, os.path.join(out, "teardown.log"))
        if harvest(copy, plan["game"], plan.get("builder")):
            say("%s: its grown caches given back to %s" % (launch, plan["game"]))
        shutil.rmtree(copy, ignore_errors=True)
    for g, r in results.items():
        with open(os.path.join(out, g, "result.json"), "w", encoding="utf-8") as f:
            json.dump(r, f, indent=1)
    return 0 if all(r["ok"] for r in results.values()) else 1


def group_ph(ph, g, out, batch=None):
    go = os.path.join(out, g)
    os.makedirs(go, exist_ok=True)
    return dict(ph, group=g, group_out=go, steps=os.path.join(go, "steps.jsonl"), batch=batch or os.path.join(out, "batch"))


def judge(spec, g, gph, env, text, crashed=None):
    """A group's result: its judge's lines (or text, a command's own output, when it has no judge)"""
    s = spec["groups"][g]
    genv = group_env(spec, s, env, gph)
    rc = 0
    if s.get("judge"):
        rc, text = run_cmd(fill(s["judge"], gph), genv, os.path.join(gph["group_out"], "judge.log"))
    if crashed:
        text += "\nFAIL %s: the game crashed or stopped in this group: %s\n" % (g, crashed)
    text = mark_noise(text, noise(spec, g))   # (a crash the noise names, a gamescope fallback, is KNOWN too)
    with open(os.path.join(gph["group_out"], "chk.txt"), "w", encoding="utf-8") as f:
        f.write(text)
    passes, fails = judge_lines(text)
    known = [x for x in text.splitlines() if x.startswith("KNOWN")]
    return {"group": g, "ok": verdict(rc, text), "judge_rc": rc, "passes": len(passes), "fails": fails[:40],
            "known": known[:40], "crashed": crashed, "batch": gph["batch"]}


def run_group(spec, g, ph, env, out):
    """A group that plays the game itself (its "run"), then its judge"""
    s = spec["groups"][g]
    gph = group_ph(ph, g, out, os.path.join(out, g))
    genv = group_env(spec, s, env, gph)
    if s.get("prepare"):
        run_cmd(fill(s["prepare"], gph), genv, os.path.join(gph["group_out"], "prepare.log"))
    rc, text = run_cmd(fill(s["run"], gph), genv, os.path.join(gph["group_out"], "run.log"),
                       timeout=spec.get("timeout", 3600))
    r = judge(spec, g, gph, env, text)
    if not s.get("judge") and rc:
        r["ok"] = False
        r["fails"].append("FAIL %s: exit status %d" % (g, rc))
    return r


def make_steps(spec, groups, ph, env, out, batch):
    """Every group's steps made into one cmd.txt for the driver: each group's behind its check line, an exit at the end.
    Returns (the groups whose steps were made, {group: why not} for the others)"""
    lines, made, bad = [], [], {}
    for g in groups:
        s = spec["groups"][g]
        gph = group_ph(ph, g, out, batch)
        genv = group_env(spec, s, env, gph)
        if s.get("prepare"):
            rc, text = run_cmd(fill(s["prepare"], gph), genv, os.path.join(gph["group_out"], "prepare.log"))
            if rc:
                bad[g] = "its prepare failed (exit status %d): %s" % (rc, text.strip()[-300:])
                continue
        if os.path.exists(gph["steps"]):
            os.remove(gph["steps"])
        rc, text = run_cmd(fill(s["steps"], gph), genv, os.path.join(gph["group_out"], "steps.log"))
        try:
            with open(gph["steps"], encoding="utf-8") as f:
                ops = [json.loads(x) for x in f if x.strip()]
        except (OSError, ValueError) as e:
            ops, rc = [], rc or ("no steps (%s)" % e)
        if rc:
            bad[g] = "its steps were not made (%s): %s" % (rc, text.strip()[-300:])
            continue
        lines.append({"op": "check", "name": g})
        lines += [o for o in ops if o.get("op") != "exit"]
        made.append(g)
    lines.append({"op": "exit"})
    os.makedirs(batch, exist_ok=True)
    with open(os.path.join(batch, "cmd.txt"), "w", encoding="utf-8") as f:
        for o in lines:
            f.write(json.dumps(o) + "\n")
    return made, bad


def run_bridge(spec, groups, ph, env, out):
    """The bridge groups of a launch, played by one driver; after a crash, a new start of it with the groups left"""
    results, left, k = {}, list(groups), 0
    while left:
        batch = os.path.join(out, "batch" if k == 0 else "batch-%d" % k)
        shutil.rmtree(batch, ignore_errors=True)
        made, bad = make_steps(spec, left, ph, env, out, batch)
        for g, why in bad.items():
            results[g] = judge(spec, g, group_ph(ph, g, out, batch), env, "", crashed=why)
        if not made:
            break
        progress = os.path.join(batch, "progress.jsonl")
        denv = dict(env, CHECK_BATCH=batch, CHECK_PROGRESS=progress)
        rc, _ = run_cmd(fill(spec["driver"], dict(ph, batch=batch)), denv, os.path.join(batch, "driver.log"),
                        timeout=spec.get("timeout", 3600))
        done, crashed, left = after_driver(made, read_progress(progress), rc)
        for g in done:
            results[g] = judge(spec, g, group_ph(ph, g, out, batch), env, "")
        for g, why in crashed.items():
            results[g] = judge(spec, g, group_ph(ph, g, out, batch), env, "", crashed=why)
            say("%s: crashed (%s)%s" % (g, why, ": the launch starts again for %s" % ", ".join(left) if left else ""))
        k += 1
        if left and k > spec.get("restarts", 3):
            for g in left:
                results[g] = judge(spec, g, group_ph(ph, g, out, batch), env, "", crashed="not run: too many restarts")
            break
    return results


# ---- dev.py check ----

def summary(spec, state, groups):
    lines = []
    for g in groups:
        r = state.get("groups", {}).get(g)
        lines.append("%s %s%s" % ("PASS" if r and r.get("ok") else "FAIL", g,
                                  "" if r is None else "  (run %s at %s%s)" % (r.get("run"), (r.get("rev") or "?")[:12],
                                                                               "; " + "; ".join(r.get("fails", [])[:3])
                                                                               if not r.get("ok") else "")
                                                                               + ("; %d known noise" % len(r["known"])
                                                                                  if r.get("known") else "")))
    return lines


def cmd_check(a):
    _, spec = load_spec(a.checks)
    d = state_dir(spec)
    state = read_state(d)
    if a.status:
        b = state.get("build") or {}
        print("build: %s at %s, %s" % (b.get("kind", "none yet"), (b.get("rev") or "-")[:12], b.get("game", "-")))
        print("\n".join(summary(spec, state, list(spec["groups"]))))
        return 0
    try:
        sets = [runset.check(e) for e in a.set]
    except ValueError as e:
        raise SystemExit("%s: %s" % (WHO, e)) from e
    rev = current_rev(ROOT)
    kind, why, since = plan_build(state, a.build)
    seen = {}

    def changed_since(r):
        if r not in seen:
            try:
                seen[r] = vcs.changed_files(ROOT, r)
            except (subprocess.CalledProcessError, OSError):
                seen[r] = None
        return seen[r]
    groups = select(spec, state, a.groups, a.only_failed, a.milestone, changed_since)
    launches = merge(spec, groups)
    say("%s since %s: %s" % ({"none": "nothing to build", "ts": "no build (TypeScript only)", "pack": "a pack on the base",
                             "full": "a whole build"}[kind], (since or "the start")[:12], why))
    say("%d groups in %d launches: %s" % (len(groups), len(launches),
                                          "; ".join("%s (%s)" % (n, ", ".join(g)) for n, g in launches.items())))
    if a.dry_run:
        return 0
    if not groups:
        say("nothing to run: no group's inputs changed since it passed (--milestone runs them all)")
        return 0
    n = state.get("n", 0) + 1
    state["n"] = n
    run_dir = os.path.join(d, "runs", str(n))
    shutil.rmtree(run_dir, ignore_errors=True)
    os.makedirs(run_dir)
    write_state(d, state)
    if kind in ("pack", "full"):
        try:
            state["build"] = do_build(kind, spec, d, rev)
        except SystemExit as e:
            say("the build failed: %s" % e)
            return 1
        write_state(d, state)
    b = state["build"]
    env = {}
    if kind == "ts":
        mods = os.path.join(run_dir, "mods")   # (a copy: an edit made while the launches run is not half taken)
        common.copy_tree(os.path.join(ROOT, "game", "mods"), mods)
        env["HOS_SYSTEM_MODS_DIR"] = mods
    with open(os.path.join(run_dir, "plan.json"), "w", encoding="utf-8") as f:
        json.dump({"checks": os.path.abspath(os.path.expanduser(a.checks)), "rev": rev,
                   "game": b["game"], "builder": b.get("builder"), "kind": kind, "env": env, "launches": launches,
                   "set": sets}, f,
                  indent=1)
    logs = []

    def start(launch):
        gate(spec)
        wait_memory(launch, mem_need_gb(spec, launch))
        gs = launches[launch]
        cmd = [sys.executable, "-I", os.path.join(ROOT, "scripts", "dev.py"), "queue", "run",
               "check-%s-%s" % (spec["name"], launch), "--mode", "shared",
               "--desc", "%s %s: %s" % (spec["name"], launch, ", ".join(gs)), "--",
               sys.executable, "-I", os.path.join(ROOT, "scripts", "dev.py"), "check-launch", run_dir, launch]
        log = open(os.path.join(run_dir, launch + ".log"), "w", encoding="utf-8")
        logs.append(log)
        say("%s: queued (%s)" % (launch, os.path.join(run_dir, launch + ".log")))
        p = subprocess.Popen(cmd, stdout=log, stderr=subprocess.STDOUT, cwd=ROOT)
        time.sleep(2)   # (the tickets in a steady order)
        return p

    def first(launch, proc):
        if spec.get("warm_up", True) and len(launches) > 1:
            warm_up(os.path.join(run_dir, launch), b["game"], proc, b.get("builder"))

    run_limited(list(launches), a.jobs, start, after_first=first)
    for log in logs:
        log.close()
    for launch, gs in launches.items():
        for g in gs:
            try:
                with open(os.path.join(run_dir, launch, g, "result.json"), encoding="utf-8") as f:
                    r = json.load(f)
            except (OSError, ValueError):
                r = {"ok": False, "fails": ["FAIL %s: no result (see %s)" % (g, os.path.join(run_dir, launch + ".log"))]}
            state.setdefault("groups", {})[g] = {"ok": bool(r.get("ok")), "rev": rev, "run": n,
                                                 "fails": r.get("fails", [])[:10], "known": r.get("known", [])[:10],
                                                 "crashed": r.get("crashed")}
    write_state(d, state)
    lines = summary(spec, state, groups)
    with open(os.path.join(run_dir, "summary.txt"), "w", encoding="utf-8") as f:
        f.write("\n".join(lines) + "\n")
    print("\n".join(lines))
    say("run %d: %s" % (n, run_dir))
    return 0 if all(state["groups"][g]["ok"] for g in groups) else 1


def cmd_launch(a):
    return run_launch(os.path.abspath(a.run_dir), a.launch)


def add_commands(sub):
    """dev.py check, and check-launch (a launch's queue job)"""
    p = sub.add_parser("check", help="your own in-game check groups on this checkout's newest build, built only as "
                       "far as the change needs", description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--checks", required=True, help="the checks folder (its checks.json) or file")
    p.add_argument("groups", nargs="*", help="only these groups")
    p.add_argument("--only-failed", action="store_true", help="only the groups that did not pass last time")
    p.add_argument("--milestone", action="store_true", help="every group (a normal run: only those that failed, never "
                   "ran, or whose inputs changed since they passed)")
    p.add_argument("--build", choices=("auto",) + KINDS, default="auto",
                   help="what to build: auto (what changed decides), none, ts (none, the mods' sources run as they are), "
                   "pack or full")
    p.add_argument("--jobs", type=int, default=JOBS, help="game launches at once (default %d); each also waits for "
                   "its memory: its \"mem_gb\" (default %g) and %g GB spare free" % (JOBS, MEM_GB, MEM_SPARE_GB))
    p.add_argument("--dry-run", action="store_true", help="say what it would build and run, and stop")
    p.add_argument("--status", action="store_true", help="the last build and each group's last result")
    p.add_argument("--set", action="append", default=[], metavar="MOD:KEY=VALUE",
                   help="a game setting for every launch (LONGSHOT_SET, over the checks' settings files), repeatable")
    p.set_defaults(func=cmd_check)
    p = sub.add_parser("check-launch", help=argparse.SUPPRESS)
    p.add_argument("run_dir")
    p.add_argument("launch")
    p.set_defaults(func=cmd_launch)
