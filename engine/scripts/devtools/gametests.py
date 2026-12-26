"""`dev.py game-tests`: a mod's own tests (its test/ folder), or those of every mod of a folder of mods, run in the real
game through the PC's job queue, with one command. It is the way to run a mod's tests in the game for a mod inside
this checkout (or with CLAYSONG_CHECKOUT naming one): the developer's, from a repository save. Outside a checkout the
game's test mode is started by hand (--mod-tests: docs/modding/testing.md). Python's standard library alone: nothing
is built, the game compiles each mod's TypeScript itself.

    dev.py game-tests MOD_OR_FOLDER [--runtime DIR] [--save NAME] [--window] [--timeout S] [--json] [--dry-run]

What it does:
  - looks for each mod's test files (test/**/*.test.ts, or .js): the game runs the mod's src/ and those files as they
    are, as the fake game does (no build, no dist/);
  - starts the runtime (default rt-<checkout>, else rt-base, as `dev.py ab`) once, headless unless --window, as one job
    of the queue in shared mode (`dev.py queue run game-tests --mode shared`), through the control bridge's supervisor,
    with none of this shell's game switches (HOS_, RX_, A64_, GAME_, CLAYSONG_ but the queue's and CLAYSONG_DEV_*: said,
    and left out), from the repository save NAME (assets/saves/; default forestfolk-start) copied into a user folder of the
    run's own, with HOS_MOD_TESTS naming the target (the game's test mode, game/crates/longshot-game/src/mod_tests.rs:
    the mods load alone, in dev mode, their tests run once the save is loaded, then the game quits) and
    HOS_MOD_TESTS_SAVE the save;
  - has the game write its results.json and junit.xml into the run's own folder, the development folder's
    runs/game-tests/<time>-<target>/mod-tests/ (a new folder each run; HOS_MOD_TESTS_OUT: never the runtime's
    logs/mod-tests/, which other runs share), waits for the game to quit (--timeout, 1800 s, HOS_MOD_TESTS_TIMEOUT),
    keeps the game's log beside them, and prints each test's line as `Longshot.exe mod test` does. --json prints the
    results' JSON instead (for a tool that reads it). The results are taken only whole (both files there
    and read) and when the game exited with the code they say.
Exit status: 0 every test passed, 1 one failed, 2 the run did not finish (or its reports are not whole, or not the game's
exit code), 3 nothing to run.
"""
import argparse
import contextlib
import json
import os
import re
import shutil
import sys
import time
import xml.etree.ElementTree as ET

from . import build, common, mod_manifest

WHO = "dev.py game-tests"
DEFAULT_SAVE = "forestfolk-start"
SAVES = os.path.join(common.ROOT, "assets", "saves")
# (what every run sets: no sound, the window behind the one in front)
COMMON_ENV = {"HOS_AUDIO_MUTE": "1", "HOS_WINDOW_NOACTIVATE": "1"}
# (the game's switches, which a run takes only as it declares them (plan_of's env, the bridge's headless): a shell's
# HOS_NO_MODS would leave every mod tested out, HOS_HEADLESS defeat --window, an RX_ one change the renderer
# unsaid. The development folder's and the queue's own (its settings, a job's marks) stay: the queue and this folder
# need them)
SWITCHES = ("HOS_", "RX_", "A64_", "GAME_", "CLAYSONG_")
KEPT = ("CLAYSONG_DEV_", "CLAYSONG_QUEUE_", "CLAYSONG_JOB")
# (the switches HOS_MOD_TESTS_OUT and the run folder's paths must fit: game/crates/longshot-game/src/mod_tests.rs OUT_MAX)
OUT_MAX = 999


def say(text, err=False):
    common.say(WHO, text, err)


def die(text, code=2):
    say(text, err=True)
    sys.exit(code)


def mods_of(target):
    """The mod folders a target holds: itself when it has a manifest (mod.toml), else each folder of it
    that has one (not the names the game's mods folder leaves off: a leading '.', '_' or '-')"""
    target = os.path.abspath(target)
    if mod_manifest.has(target):
        return [target]
    if not os.path.isdir(target):
        return []
    return sorted(os.path.join(target, n) for n in os.listdir(target)
                  if not n.startswith((".", "_", "-")) and mod_manifest.has(os.path.join(target, n)))


TEST_FILE = re.compile(r".+\.test\.(?:m?ts|tsx|m?js)$")


def test_files(mod):
    """A mod's test files as the game's test mode finds them (game/crates/script/src/testing.rs, the mod tools'
    find_tests): test/**/*.test.ts (.mts, .tsx, .js, .mjs), no dot names, no links, no node_modules, four folders deep
    at most; '/' between, sorted"""
    out = []
    top = os.path.join(mod, "test")
    for d, dirs, files in os.walk(top):
        depth = os.path.relpath(d, top).count(os.sep) + (d != top)
        dirs[:] = sorted(n for n in dirs if not n.startswith(".") and n != "node_modules" and depth < 4)
        out += [os.path.relpath(os.path.join(d, n), mod).replace(os.sep, "/") for n in files
                if not n.startswith(".") and TEST_FILE.fullmatch(n) and not os.path.islink(os.path.join(d, n))]
    return sorted(out)


def claysong_exe(runtime):
    """The game in a runtime: its longshot-game (common.GAME_EXE, claysong_bridge.game_exe)"""
    return os.path.join(runtime, common.GAME_EXE)


def plan_of(a):
    target = os.path.abspath(a.target)
    mods = mods_of(target)
    runtime = os.path.abspath(a.runtime or build.default_runtime())
    # (a folder of the run's own, its name the time and the target: run_game makes it new, so two runs never share one)
    folder = os.path.join(common.dev_path("runs"), "game-tests", time.strftime("%Y%m%d-%H%M%S-")
                          + os.path.basename(target.rstrip(os.sep)))
    env = dict(COMMON_ENV, HOS_MOD_TESTS=target, HOS_MOD_TESTS_SAVE=a.save,
               HOS_MOD_TESTS_TIMEOUT=str(a.timeout), HOS_MOD_TESTS_OUT=os.path.join(folder, "mod-tests"))
    shown = os.path.relpath(target, common.ROOT) if target.startswith(common.ROOT + os.sep) else target
    desc = "mod tests: %s (%d mod%s, save %s)" % (shown, len(mods), "" if len(mods) == 1 else "s", a.save)
    return {"target": target, "mods": mods, "runtime": runtime, "folder": folder, "save": a.save, "env": env,
            "desc": desc, "headless": not a.window, "timeout": a.timeout}


def plan_text(plan):
    lines = ["target: %s" % plan["target"], "mods: %s" % (", ".join(os.path.basename(m) for m in plan["mods"]) or "none"),
             "runtime: %s" % plan["runtime"], "save: %s (assets/saves/)" % plan["save"],
             "run folder: %s" % plan["folder"], "queue: shared, \"%s\"" % plan["desc"],
             "window: %s" % ("none (HOS_HEADLESS=1)" if plan["headless"] else "shown (--window)"),
             "switches: %s" % " ".join("%s=%s" % kv for kv in sorted(plan["env"].items()))]
    for m in plan["mods"]:
        lines.append("tests: %s: %s" % (os.path.basename(m), ", ".join(test_files(m)) or "none"))
    return "\n".join(lines)


def print_results(results, out=print):
    """Each test's line, as `Longshot.exe mod test` prints a fake-game run"""
    for m in results.get("mods") or []:
        if m.get("error"):
            out("not ok - %s: %s" % (m.get("mod"), m["error"]))
        for t in m.get("tests") or []:
            if t["status"] == "passed":
                out("ok - %s: %s" % (t["file"], t["name"]))
            elif t["status"] == "skipped":
                out("ok - %s: %s # skip %s" % (t["file"], t["name"], t.get("message", "")))
            else:
                out("not ok - %s: %s" % (t["file"], t["name"]))
                out("\n".join("    " + line for line in str(t.get("stack") or t.get("message", "")).splitlines()))
    out("%d passed, %d failed%s (in the game)" % (results.get("passed", 0), results.get("failed", 0),
                                                 ", %d skipped" % results["skipped"] if results.get("skipped") else ""))


# (what results.json holds, the test mode's (game/crates/script/src/testing.rs): a report without one of them is not whole)
RESULT_KEYS = (("passed", int), ("failed", int), ("skipped", int), ("exit", int), ("mods", list))


def read_reports(out, exit_code):
    """The game's reports in out, the run's own folder: (results, None) when results.json and junit.xml are there and
    whole, and the game exited with the code they say; else (None, why)"""
    p = os.path.join(out, "results.json")
    if not os.path.isfile(p):
        return None, "no results (the game exited %s)" % exit_code
    try:
        with open(p, encoding="utf-8") as f:
            results = json.load(f)
    except (OSError, ValueError) as e:
        return None, "results.json is not whole (%s)" % e
    lacks = [k for k, kind in RESULT_KEYS if not isinstance(results, dict) or not isinstance(results.get(k), kind)
             or isinstance(results.get(k), bool)]
    if lacks:
        return None, "results.json is not whole: no %s in it" % ", ".join(lacks)
    try:
        ET.parse(os.path.join(out, "junit.xml"))
    except (OSError, ET.ParseError) as e:
        return None, "junit.xml is not whole (%s)" % e
    if exit_code != results["exit"]:
        return None, "the game exited %s, and its results say %s: not taken" % (exit_code, results["exit"])
    return results, None


@contextlib.contextmanager
def without_switches():
    """The block run with this process's environment less the game's switches (SWITCHES, but KEPT): what the bridge's
    supervisor, the queue and the game inherit. The names left out are yielded; the environment is given back after"""
    out = {k: v for k, v in os.environ.items() if k.startswith(SWITCHES) and not k.startswith(KEPT)}
    for k in out:
        del os.environ[k]
    try:
        yield sorted(out)
    finally:
        os.environ.update(out)


def queue_wrapper(desc, name="game-tests"):
    """The game's start as one job of the PC's queue named name, shared mode (docs/dev/developing.md, *Share a PC: the job
    queue*)"""
    return [sys.executable, "-I", os.path.join(common.SCRIPTS, "dev.py"), "queue", "run", name,
            "--mode", "shared", "--desc", desc, "--"]


# (a run that has failed or decided, read from its log: a mod that did not start (game/crates/api/src/loader), a fault
# (host's FATAL lines, an unhandled exception), the test mode's last line (mod_tests.rs: its reports are whole then))
FAILED_LINE = re.compile(r"script runtime: (?:the built-in mod )?(\S+) did not start|\bFATAL:|unhandled exception")
DECIDED_LINE = re.compile(r"mod tests: \d+ passed, \d+ failed, \d+ skipped")
# (how long a decided run may take to quit by itself before it is stopped: its reports are written by then)
DECIDED_GRACE = 20


def log_verdict(text, mods=()):
    """What a run's log so far says: ("failed", line), ("decided", line) or (None, None). A mod that did not start
    counts only when it is one of mods (the ones under test), or mods is empty"""
    for line in text.splitlines():
        m = FAILED_LINE.search(line)
        if m and (not m.group(1) or not mods or m.group(1) in mods):
            return "failed", line.strip()
    for line in text.splitlines():
        if DECIDED_LINE.search(line):
            return "decided", line.strip()
    return None, None


def mod_id(mod):
    """A mod folder's id (its manifest's), else its folder's name"""
    try:
        return mod_manifest.read(mod).get("id") or os.path.basename(mod)
    except (OSError, ValueError, AttributeError):
        return os.path.basename(mod)


def run_game(plan, quiet):
    """The one game run: queued (shared), started from the save, waited for until it quits. Its results (its own
    folder's reports, whole, with the game's exit code: read_reports) or None, and the bridge's info"""
    import claysong_bridge
    base, k = plan["folder"], 1
    while True:   # (a new folder: another run that began in the same second has its own, -2, -3...)
        try:
            os.makedirs(plan["folder"])
            break
        except FileExistsError:
            k += 1
            plan["folder"] = "%s-%d" % (base, k)
    out = plan["env"]["HOS_MOD_TESTS_OUT"] = os.path.join(plan["folder"], "mod-tests")
    os.makedirs(out)   # (the game's reports, and only this run's: new and empty)
    opts, no_env = os.path.join(plan["folder"], "options.ini"), os.path.join(plan["folder"], "empty-env.txt")
    with open(opts, "w", encoding="utf-8") as f:
        f.write("skip_title_screen=1\n")   # (the test mode skips the title by itself; the row says so to a reader too)
    open(no_env, "w").close()
    env = dict(plan["env"], HOS_ENV_FILE=no_env)
    if not quiet:
        say("queued (shared); %s" % plan["desc"])
    with without_switches() as left_out:
        if left_out:
            say("left out of the run (set in this shell): %s" % ", ".join(left_out), err=True)
        try:
            session = claysong_bridge.start_session(
                plan["runtime"], run=os.path.join(plan["folder"], "game"), user=os.path.join(plan["folder"], "user"),
                repo_save=plan["save"], options=opts, env=env, ready="present", headless=plan["headless"], timeout=1800,
                wrapper=queue_wrapper(plan["desc"]))
        except claysong_bridge.Failed as e:
            say("the game did not start: %s" % e, err=True)
            return None, {"exit_code": None}
    end = time.monotonic() + plan["timeout"] + 600   # (the queue's wait, the start, the run: the game's own timeout first)
    info = session.info()
    decided = None
    ids = [mod_id(m) for m in plan["mods"]]
    while info["state"] not in ("finished", "failed"):
        # (fail fast: a mod under test that did not start or a fault ends the run now; a decided run gets a moment to quit)
        if info.get("log"):
            try:
                with open(info["log"], encoding="utf-8", errors="replace") as f:
                    text = f.read()
            except OSError:
                text = ""
            verdict, line = log_verdict(text, ids)
            if verdict == "failed":
                say("the run failed early (%s): stopped" % line, err=True)
                try:
                    info = session.stop(timeout=30, terminate=True)
                except claysong_bridge.Failed as e:
                    say("could not stop it: %s" % e, err=True)
                break
            if verdict == "decided" and decided is None:
                decided = time.monotonic()
        if decided is not None and time.monotonic() - decided > DECIDED_GRACE:
            say("the tests decided but the game did not quit: stopped", err=True)
            try:
                info = session.stop(timeout=30, terminate=True)
            except claysong_bridge.Failed as e:
                say("could not stop it: %s" % e, err=True)
            break
        if time.monotonic() > end:
            say("the game did not quit in time: stopped", err=True)
            try:
                info = session.stop(timeout=30, terminate=True)
            except claysong_bridge.Failed as e:
                say("could not stop it: %s" % e, err=True)
            break
        time.sleep(2)
        info = session.info()
    if info.get("log") and os.path.isfile(info["log"]):
        shutil.copyfile(info["log"], os.path.join(plan["folder"], "claysong_log.txt"))
    results, why = read_reports(out, info.get("exit_code"))
    if why:
        say("%s: its log is %s" % (why, info.get("log")), err=True)
        return None, info
    return results, info


def cmd_game_tests(a):
    if not re.fullmatch(r"[a-z0-9-]+", a.save or ""):
        die("--save: a repository save's name (a-z, 0-9 and -: %s)" % DEFAULT_SAVE)
    if not os.path.isdir(os.path.join(SAVES, a.save)):
        die("--save %s: no such repository save (assets/saves/: %s)"
            % (a.save, ", ".join(sorted(n for n in os.listdir(SAVES) if os.path.isdir(os.path.join(SAVES, n))))))
    if a.timeout < 30:
        die("--timeout: 30 seconds or more")
    plan = plan_of(a)
    if not plan["mods"]:
        die("no mod in %s (a folder with mod.toml, or a folder of them)" % plan["target"], 3)
    if len(os.path.join(plan["folder"], "mod-tests")) + len("-99") > OUT_MAX:
        die("the run's folder %s is too long for HOS_MOD_TESTS_OUT (%d bytes at most): set CLAYSONG_DEV_HOME shorter"
            % (plan["folder"], OUT_MAX))
    if a.dry_run:
        print(plan_text(plan))
        return 0
    if not os.path.isfile(claysong_exe(plan["runtime"])):
        die("no runtime at %s: make one with `dev.py rt`, or name one with --runtime" % plan["runtime"])
    for m in plan["mods"]:
        if not test_files(m):
            say("%s: no test files (test/*.test.ts, or .js): the game reports it as not run" % os.path.basename(m),
                err=a.json)   # (--json: stdout is the results' JSON alone)
    results, _ = run_game(plan, a.json)
    if results is None:
        return 2
    if a.json:
        print(json.dumps(results))
    else:
        print_results(results)
        say("results in %s" % plan["env"]["HOS_MOD_TESTS_OUT"])
    return results["exit"]


def add_commands(sub):
    """`dev.py game-tests`"""
    p = sub.add_parser("game-tests", help="a mod's own tests (or a folder of mods') in the real game, through the queue",
                       description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter, allow_abbrev=False)
    p.add_argument("target", help="a mod folder (with mod.toml), or a folder of mods")
    p.add_argument("--runtime", metavar="DIR", help="the runtime to run (default rt-<checkout>, else rt-base)")
    p.add_argument("--save", default=DEFAULT_SAVE, help="the repository save the run starts from (default %(default)s)")
    p.add_argument("--window", action="store_true", help="a window to watch the run in (default: none, HOS_HEADLESS=1)")
    p.add_argument("--timeout", type=int, default=1800, help="seconds the run may take (HOS_MOD_TESTS_TIMEOUT; "
                                                             "default %(default)s)")
    p.add_argument("--json", action="store_true", help="print the results' JSON (for a tool)")
    p.add_argument("--dry-run", action="store_true", help="print the plan, build and run nothing")
    p.set_defaults(func=cmd_game_tests)
