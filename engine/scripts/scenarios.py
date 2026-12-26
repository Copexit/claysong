"""Several test scenarios in one game session, through the control bridge: one start per save, not one per scenario.

    python -I scripts/scenarios.py GAME_DIR SCENARIO.json... [--out DIR] [--window] [--timeout S] [--wrapper JSON]

A scenario is a JSON file:

    {"name": "forestfolk-shop-ui",          # its results' name (a-z, 0-9, -), default the file's
     "save": "forestfolk-start",            # the repository save (assets/saves/) it starts from: its scene's real state
     "teleport": "spot_04", "age": "adult",   # optional, after the save: only where a teleport gives the state a walk would
     "steps": [{"cmd": "press", "buttons": "A", "frames": 8, "wait": true}, ...],   # bridge requests, as sent
     "expect_log": ["shop: opened"],    # regexes the log must show after the scenario's start (10 s each)
     "shot": true}                      # a screenshot at the end, <out>/<name>.png

Scenarios are run in the order given, grouped by save: the scenarios of one save share one game session, started from
that save. A teleport or age switch moves the game, but it does not play what a walk there would (a cutscene's flags, the
scenes passed through, what an actor remembers): a check that reads such state starts from a save made at that spot.
Between scenarios of one save the game is not started again, so a scenario must not rely on what an earlier one did; a
scenario that needs a fresh state goes in a group of its own (its own save).

Fail fast: a scenario ends at its first failed step or expect, and a session at a fault in the log (FATAL, an unhandled
exception) or a mod that did not start, or when the game ends. The scenarios it had left are not run, and they are
reported as not run.
Results: <out>/results.json, one entry per scenario (passed, failed with why, or not run). Exit status: 0 all passed,
1 one failed or was not run, 2 bad arguments.
"""
import argparse
import json
import os
import re
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import claysong_bridge  # noqa: E402

NAME = re.compile(r"[a-z0-9][a-z0-9-]{0,63}")
# (what ends a session: the bridge's fault lines, and any mod that did not start (game/crates/api/src/loader))
LOST = re.compile(r"\bFATAL:|unhandled exception|script runtime: .* did not start")
KEYS = {"name", "save", "teleport", "age", "steps", "expect_log", "shot"}


class Bad(Exception):
    pass


def load(path):
    """A scenario file, checked"""
    try:
        with open(path, encoding="utf-8") as f:
            s = json.load(f)
    except (OSError, ValueError) as e:
        raise Bad("%s: %s" % (path, e))
    if not isinstance(s, dict):
        raise Bad("%s: a scenario is a JSON object" % path)
    extra = sorted(set(s) - KEYS)
    if extra:
        raise Bad("%s: unknown keys %s" % (path, ", ".join(extra)))
    s.setdefault("name", os.path.splitext(os.path.basename(path))[0].replace("_", "-").lower())
    if not NAME.fullmatch(s["name"]):
        raise Bad("%s: name %r: a-z, 0-9 and -" % (path, s["name"]))
    if not isinstance(s.get("save"), str) or not s["save"]:
        raise Bad("%s: save: the repository save it starts from" % path)
    steps = s.setdefault("steps", [])
    if not isinstance(steps, list) or not all(isinstance(x, dict) and isinstance(x.get("cmd"), str) for x in steps):
        raise Bad("%s: steps: a list of bridge requests, each with its cmd" % path)
    if any(x["cmd"] in ("quit", "relaunch") for x in steps):
        raise Bad("%s: a step may not quit or relaunch the shared session" % path)
    exp = s.setdefault("expect_log", [])
    if not isinstance(exp, list) or not all(isinstance(x, str) and x for x in exp):
        raise Bad("%s: expect_log: a list of regexes" % path)
    for x in exp:
        try:
            re.compile(x)
        except re.error as e:
            raise Bad("%s: expect_log %r: %s" % (path, x, e))
    if s.get("age") not in (None, "child", "adult"):
        raise Bad("%s: age: child or adult" % path)
    return s


def groups(scenarios):
    """The scenarios by save, each group in the order its first scenario was given, and in each the order given"""
    out = {}
    for s in scenarios:
        out.setdefault(s["save"], []).append(s)
    return list(out.items())


def lost(session, since):
    """A line of the log since cursor since that ends the session, and the new cursor"""
    part = session.log(since=since, limit=1 << 20)
    text = part["text"]
    whole = text[:text.rfind("\n") + 1]
    for line in whole.splitlines():
        if LOST.search(line):
            return line.strip(), since + len(whole.encode("utf-8"))
    return None, since + len(whole.encode("utf-8"))


def run_one(session, s, out):
    """One scenario in a live session: None (passed) or why it failed"""
    start = session.log(lines=0)["cursor"]
    if s.get("teleport") is not None:
        session.request("teleport", to=s["teleport"], wait=True, timeout=60)
    if s.get("age"):
        session.request("age", to=s["age"], wait=True, timeout=60)
    for i, step in enumerate(s["steps"]):
        args = {k: v for k, v in step.items() if k != "cmd"}
        try:
            session.request(step["cmd"], **args)
        except claysong_bridge.Failed as e:
            return "step %d (%s): %s" % (i + 1, step["cmd"], e)
    for pattern in s["expect_log"]:
        try:
            session.expect_log(pattern, start, timeout=10, regex=True)
        except claysong_bridge.Failed as e:
            return "expect_log %r: %s" % (pattern, e)
    if s.get("shot"):
        try:
            session.request("shot", path=os.path.join(out, s["name"] + ".png"))
        except claysong_bridge.Failed as e:
            return "shot: %s" % e
    return None


def run_group(start, save, scenarios, out, results):
    """One session from save for scenarios, each one's result added to results; start(save) gives the live session"""
    try:
        session = start(save)
    except claysong_bridge.Failed as e:
        for s in scenarios:
            results.append({"name": s["name"], "save": save, "result": "not run", "why": "the game did not start: %s" % e})
        return
    cursor, ended = 0, None
    try:
        for s in scenarios:
            if ended is None:
                why, cursor = lost(session, cursor)
                if why:
                    ended = "the session was lost: %s" % why
                elif session.info()["state"] in ("finished", "failed"):
                    ended = "the game ended"
            if ended is not None:
                results.append({"name": s["name"], "save": save, "result": "not run", "why": ended})
                continue
            t = time.monotonic()
            why = run_one(session, s, out)
            r = {"name": s["name"], "save": save, "result": "failed" if why else "passed", "s": round(time.monotonic() - t, 1)}
            if why:
                r["why"] = why
                more, cursor = lost(session, cursor)   # (a step that failed because the game faulted ends the session)
                if more:
                    ended = "the session was lost: %s" % more
            results.append(r)
    finally:
        try:
            session.stop(timeout=30)
        except claysong_bridge.Failed:
            pass


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("game_dir")
    ap.add_argument("scenarios", nargs="+")
    ap.add_argument("--out", help="the results' folder (new; default a run folder of the development folder's runs/)")
    ap.add_argument("--window", action="store_true", help="windowed (under gamescope's headless backend in a shared job)")
    ap.add_argument("--timeout", type=float, default=900, help="each start's wait for the game to play (s)")
    ap.add_argument("--wrapper", help="a JSON argv each start goes through, as longshot_ctl.py launch --wrapper")
    a = ap.parse_args(argv)
    try:
        scenarios = [load(p) for p in a.scenarios]
    except Bad as e:
        print("scenarios: %s" % e, file=sys.stderr)
        return 2
    names = [s["name"] for s in scenarios]
    if len(set(names)) != len(names):
        print("scenarios: two scenarios share a name", file=sys.stderr)
        return 2
    out = os.path.abspath(a.out or os.path.join(str(claysong_bridge.runs_root()), "scenarios-%s" % time.strftime("%Y%m%d-%H%M%S")))
    os.makedirs(out, exist_ok=True)
    wrapper = json.loads(a.wrapper) if a.wrapper else None

    def start(save):
        return claysong_bridge.start_session(a.game_dir, run=os.path.join(out, "run-" + save), repo_save=save,
                                             profile="test" if not a.window else "default", headless=not a.window,
                                             ready="play", timeout=a.timeout, wrapper=wrapper)

    results = []
    for save, group in groups(scenarios):
        run_group(start, save, group, out, results)
    with open(os.path.join(out, "results.json"), "w", encoding="utf-8") as f:
        json.dump({"results": results}, f, indent=1)
    for r in results:
        print("%-8s %s%s" % (r["result"].upper(), r["name"], ": " + r["why"] if r.get("why") else ""))
    print("results: %s" % os.path.join(out, "results.json"))
    return 0 if all(r["result"] == "passed" for r in results) else 1


if __name__ == "__main__":
    sys.exit(main())
