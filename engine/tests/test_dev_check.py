"""`dev.py check` (scripts/devtools/checks.py), its parts that need no game, build or queue: what a change since the last
build asks for (nothing, TypeScript system mods only, a pack, a whole build), a mod.toml's change judged by its parsed
keys (abi, api, hooks, sites, permissions: a build; a label or a setting's text: none), --only-failed's choice of groups,
the groups merged into launches, the checks file's refusals, and what a driver's progress lines say became of each group
of a launch (done, crashed, left for the launch's next start).

    python -I -B tests/test_dev_check.py
"""
import io
import json
import os
import re
import sys
import tempfile
import unittest
from unittest import mock
from contextlib import redirect_stderr

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts"))
from devtools import checks, vcs  # noqa: E402

MOD = {"id": "system/fov", "name": "Field of view", "api": "0.1", "runtime": "js", "entry": "src/main.ts",
       "permissions": ["state.read"], "settings": [{"id": "fov", "label": "Field of view"}]}


def texts(old, new):
    """old_text, new_text for classify from two {path: text} maps"""
    return (lambda p: old.get(p)), (lambda p: new.get(p))


def toml_value(v):
    if isinstance(v, str):
        return json.dumps(v)
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, int):
        return str(v)
    if isinstance(v, list):
        return "[%s]" % ", ".join(toml_value(x) for x in v)
    if isinstance(v, dict):
        return "{ %s }" % ", ".join("%s = %s" % (k, toml_value(x)) for k, x in v.items())
    raise TypeError(v)


def mod_toml(**change):
    """MOD with `change` as mod.toml text, its keys in MOD's order"""
    m = dict(MOD)
    m.update(change)
    return toml_text(m)


def toml_text(m):
    tables = {k: v for k, v in m.items() if isinstance(v, list) and v and all(isinstance(x, dict) for x in v)}
    lines = ["%s = %s" % (k, toml_value(v)) for k, v in m.items() if k not in tables]
    for k, rows in tables.items():
        for row in rows:
            lines += ["", "[[%s]]" % k] + ["%s = %s" % (a, toml_value(b)) for a, b in row.items()]
    return "\n".join(lines) + "\n"


class Classify(unittest.TestCase):
    def kind(self, changed, old=None, new=None):
        return checks.classify(set(changed), *texts(old or {}, new or {}))[0]

    def test_nothing_built(self):
        self.assertEqual(self.kind(["docs/dev/developing.md", "tests/test_dev_check.py", "scripts/dev.py"]), "none")
        self.assertEqual(self.kind([]), "none")

    def test_typescript_only(self):
        self.assertEqual(self.kind(["game/mods/fov/src/main.ts", "game/mods/menu/src/rows/graphics.tsx",
                                    "docs/modding/system-mods.md"]), "ts")

    def test_mod_toml_label_is_typescript_only(self):
        p = "game/mods/fov/mod.toml"
        old = {p: mod_toml()}
        new = {p: mod_toml(name="Field of view (wide)", settings=[{"id": "fov", "label": "FOV"}])}
        self.assertEqual(self.kind([p, "game/mods/fov/src/main.ts"], old, new), "ts")

    def test_mod_toml_spacing_and_order_do_not_count(self):
        p = "game/mods/fov/mod.toml"
        new = {p: toml_text(dict(reversed(list(MOD.items())))).replace(" = ", "   =   ")}
        self.assertEqual(self.kind([p], {p: mod_toml()}, new), "ts")

    def test_mod_toml_build_keys(self):
        p = "game/mods/fov/mod.toml"
        for key, value in (("abi", 2), ("api", "0.2"), ("hooks", ["frame"]), ("sites", ["a"]),
                           ("permissions", ["state.read", "hooks.unsafe"]), ("id", "system/fov2"), ("runtime", "wasm"),
                           ("system", {"enabled": "always"})):
            with self.subTest(key=key):
                self.assertEqual(self.kind([p], {p: mod_toml()}, {p: mod_toml(**{key: value})}), "pack")

    def test_mod_toml_added_removed_or_broken(self):
        p = "game/mods/new-one/mod.toml"
        self.assertEqual(self.kind([p], {}, {p: mod_toml()}), "pack")
        self.assertEqual(self.kind([p], {p: mod_toml()}, {}), "pack")
        self.assertEqual(self.kind([p], {p: mod_toml()}, {p: "id = ["}), "pack")

    def test_rust_system_mod_is_a_pack(self):
        self.assertEqual(self.kind(["game/mods/audio/src/lib.rs"], {}, {"game/mods/audio/Cargo.toml": "[package]"}), "pack")
        self.assertEqual(self.kind(["game/mods/audio/src/x.ts"], {"game/mods/audio/Cargo.toml": "[package]"}, {}), "pack")

    def test_a_typescript_mod_outside_src_is_a_pack(self):
        self.assertEqual(self.kind(["game/mods/menu/strings/fr.json"]), "pack")
        self.assertEqual(self.kind(["game/mods/fov/src/main.ts", "host/control.c"]), "pack")

    def test_pack(self):
        for p in ("host/control.c", "gpu/vk/vk_draw.cpp", "game/crates/api/src/system.rs", "game/crates/ui/src/lib.rs"):
            with self.subTest(p=p):
                self.assertEqual(self.kind([p]), "pack")

    def test_full(self):
        for p in ("builder/crates/lift/src/lib.rs", "builder/crates/sites/src/x.rs", "builder/crates/build-driver/src/b.rs",
                  "game/sites/sites.toml", "game/mods/skip-title/sites.toml", "game/crates/site-table/src/lib.rs",
                  "game/crates/game-sites/src/lib.rs", "Cargo.lock", "builder/Cargo.lock"):
            with self.subTest(p=p):
                self.assertEqual(self.kind([p, "game/mods/fov/src/main.ts"]), "full")

    def test_why(self):
        p = "game/mods/fov/mod.toml"
        kind, why = checks.classify({p}, *texts({p: mod_toml()}, {p: mod_toml(api="0.2")}))
        self.assertEqual(kind, "pack")
        self.assertIn("api", why)


SPEC = {"name": "t", "driver": ["drv"], "groups": {
    "boot": {"launch": "menu", "steps": ["gen", "boot"]},
    "settings": {"launch": "play", "steps": ["gen", "settings"]},
    "buttons": {"launch": "menu", "steps": ["gen", "buttons"]},
    "keys": {"run": ["keys.sh"]},
    "alone": {"steps": ["gen", "alone"]}}}


class Built(unittest.TestCase):
    def test_what_a_build_reads(self):
        b = vcs.built_paths
        self.assertEqual(b(["docs/dev/x.md", "host/README.md", ".forgejo/workflows/ci.yml", "scripts/dev.py", "mise.toml",
                            "tools.lock", "assets/routes/a.route", "assets/saves/x/save.bin"]), [])
        self.assertEqual(b(["gpu/vk/vk_draw.cpp", "host/nvn_native.c", "builder/Cargo.toml"]),
                         ["gpu/vk/vk_draw.cpp", "host/nvn_native.c", "builder/Cargo.toml"])

    def test_covers_what_the_builder_reads(self):
        """Every path of the tree that longshot-builder's sources name (builder/crates' root.join("...")) is one BUILT
        covers: a change there is a build"""
        named = set()
        for top, _, files in os.walk(os.path.join(ROOT, "builder", "crates")):
            for f in files:
                path = os.path.join(top, f)
                if not f.endswith(".rs") or "/tests/" in path.replace(os.sep, "/") or f == "tests.rs" or f.endswith("_tests.rs"):
                    continue
                with open(path, encoding="utf-8", errors="replace") as h:
                    named |= set(re.findall(r'root\.join\("([^"]+)"\)', h.read()))
        named = {n for n in named if n.split("/")[0] in ("host", "game", "gpu", "third_party", "assets")}
        self.assertTrue(named)
        self.assertEqual(sorted(n for n in named if not vcs.built_paths([n + "/x.c"])), [])


class Groups(unittest.TestCase):
    def test_all_in_order(self):
        self.assertEqual(checks.select(SPEC, {}), ["boot", "settings", "buttons", "keys", "alone"])

    def test_only_failed(self):
        state = {"groups": {"boot": {"ok": True}, "settings": {"ok": False}, "buttons": {"ok": True}, "keys": {"ok": False}}}
        self.assertEqual(checks.select(SPEC, state, only_failed=True), ["settings", "keys", "alone"])
        self.assertEqual(checks.select(SPEC, {"groups": {g: {"ok": True} for g in SPEC["groups"]}}, only_failed=True), [])

    def test_named(self):
        self.assertEqual(checks.select(SPEC, {}, ["buttons", "boot"]), ["boot", "buttons"])
        with redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            checks.select(SPEC, {}, ["nope"])

    def test_normal_run_takes_the_changed_groups(self):
        spec = {"driver": ["d"], "groups": {
            "menu": {"steps": ["s"], "paths": [r"^game/mods/menu/"]},
            "audio": {"steps": ["s"], "paths": [r"^host/audio", r"^game/mods/audio/"]},
            "any": {"steps": ["s"]},
            "failed": {"steps": ["s"], "paths": [r"^nothing/"]},
            "new": {"steps": ["s"], "paths": [r"^nothing/"]}}}
        state = {"groups": {"menu": {"ok": True, "rev": "r1"}, "audio": {"ok": True, "rev": "r1"},
                            "any": {"ok": True, "rev": "r2"}, "failed": {"ok": False, "rev": "r1"}}}
        files = {"r1": {"game/mods/menu/src/main.tsx"}, "r2": {"docs/a.md"}}
        got = checks.select(spec, state, changed_since=files.get)
        self.assertEqual(got, ["menu", "failed", "new"])
        files["r2"] = {"host/control.c"}
        self.assertIn("any", checks.select(spec, state, changed_since=files.get))
        self.assertEqual(checks.select(spec, state, changed_since=lambda r: None), list(spec["groups"]))
        self.assertEqual(checks.select(spec, state, milestone=True, changed_since=files.get), list(spec["groups"]))

    def test_known_noise(self):
        spec = {"known_noise": [r"gamescope"], "launches": {"menu": {"known_noise": [r"no PipeWire"]}},
                "groups": {"boot": {"launch": "menu", "steps": ["s"], "known_noise": [r"^FAIL mic meter"]},
                           "other": {"steps": ["s"]}}}
        text = ("PASS a\nFAIL mic meter flat\nFAIL the game crashed: gamescope fell back\nFAIL no PipeWire here\n"
                "FAIL real\n")
        got = checks.mark_noise(text, checks.noise(spec, "boot"))
        self.assertEqual(got.splitlines(), ["PASS a", "KNOWN mic meter flat", "KNOWN the game crashed: gamescope fell back",
                                            "KNOWN no PipeWire here", "FAIL real"])
        self.assertFalse(checks.verdict(0, got))
        self.assertTrue(checks.verdict(0, checks.mark_noise("PASS a\nFAIL x gamescope\n", checks.noise(spec, "other"))))
        self.assertIn("FAIL no PipeWire", checks.mark_noise("FAIL no PipeWire\n", checks.noise(spec, "other")))

    def test_merge(self):
        m = checks.merge(SPEC, checks.select(SPEC, {}))
        self.assertEqual(m, {"menu": ["boot", "buttons"], "play": ["settings"], "keys": ["keys"], "alone": ["alone"]})
        self.assertEqual(list(m), ["menu", "play", "keys", "alone"])
        self.assertEqual(checks.merge(SPEC, ["buttons"]), {"menu": ["buttons"]})

    def test_fill(self):
        self.assertEqual(checks.fill(["{checks}/gen.py", "{group}", "{steps}", "{unknown}", 3],
                                     {"checks": "/c", "group": "boot", "steps": "/o/s.jsonl"}),
                         ["/c/gen.py", "boot", "/o/s.jsonl", "{unknown}", 3])

    def test_verdict(self):
        self.assertTrue(checks.verdict(0, "PASS a\nINFO b\n"))
        self.assertFalse(checks.verdict(0, "PASS a\nFAIL b\n"))
        self.assertFalse(checks.verdict(0, "INFO only\n"))
        self.assertFalse(checks.verdict(1, "PASS a\n"))
        self.assertFalse(checks.verdict(0, "PASS a\n", crashed="the game stopped"))


class Spec(unittest.TestCase):
    def load(self, spec):
        with tempfile.TemporaryDirectory() as d:
            with open(os.path.join(d, "checks.json"), "w", encoding="utf-8") as f:
                json.dump(spec, f)
            with redirect_stderr(io.StringIO()):
                return checks.load_spec(d)

    def test_name_from_folder(self):
        folder, spec = self.load({"driver": ["d"], "groups": {"a": {"steps": ["s"]}}})
        self.assertEqual(spec["name"], os.path.basename(folder))

    def test_refused(self):
        for bad in ({"groups": {}}, {"groups": {"a": {"steps": ["s"]}}},
                    {"driver": ["d"], "groups": {"a": {"steps": ["s"], "run": ["r"]}}},
                    {"driver": ["d"], "groups": {"a": {}}},
                    {"groups": {"a": {"run": ["r"], "launch": "shared"}}}):
            with self.subTest(bad=bad), self.assertRaises(SystemExit):
                self.load(bad)


class Progress(unittest.TestCase):
    def progress(self, lines):
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "progress.jsonl")
            with open(p, "w", encoding="utf-8") as f:
                for x in lines:
                    f.write((x if isinstance(x, str) else json.dumps(x)) + "\n")
            return checks.read_progress(p)

    def test_all_done(self):
        pr = self.progress([{"check": "a", "state": "start"}, {"check": "a", "state": "done"},
                            {"check": "b", "state": "start"}, {"check": "b", "state": "done"}])
        self.assertEqual(checks.after_driver(["a", "b"], pr, 0), (["a", "b"], {}, []))

    def test_crash_recorded_and_the_rest_left(self):
        pr = self.progress([{"check": "a", "state": "start"}, {"check": "a", "state": "done"},
                            {"check": "b", "state": "start"}, {"check": "b", "state": "crashed", "why": "SIGSEGV"},
                            {"check": "c", "state": "start"}, {"check": "c", "state": "done"}])
        self.assertEqual(checks.after_driver(["a", "b", "c", "d"], pr, 0),
                         (["a", "c"], {"b": "SIGSEGV", "d": "the driver ended before it"}, []))

    def test_driver_died(self):
        pr = self.progress([{"check": "a", "state": "start"}, {"check": "a", "state": "done"},
                            {"check": "b", "state": "start"}, "not json"])
        done, crashed, left = checks.after_driver(["a", "b", "c"], pr, -11)
        self.assertEqual((done, sorted(crashed), left), (["a"], ["b"], ["c"]))

    def test_driver_ended_early(self):
        pr = self.progress([{"check": "a", "state": "start"}, {"check": "a", "state": "done"}])
        done, crashed, left = checks.after_driver(["a", "b"], pr, 0)
        self.assertEqual((done, sorted(crashed), left), (["a"], ["b"], []))

    def test_no_progress_file(self):
        self.assertEqual(checks.after_driver(["a"], checks.read_progress("/nonexistent/progress.jsonl"), 1), ([], {}, ["a"]))


class Fake:
    """A launch that runs for `ticks` polls"""
    def __init__(self, live, ticks):
        self.live, self.left = live, ticks
        live.append(self)

    def poll(self):
        if self.left > 0:
            self.left -= 1
            return None
        if self in self.live:
            self.live.remove(self)
        return 0


class Limits(unittest.TestCase):
    def run_jobs(self, jobs, n):
        live, most = [], [0]

        def start(i):
            p = Fake(live, 3)
            most[0] = max(most[0], len(live))
            return p
        started = checks.run_limited(range(n), jobs, start, sleep=lambda s: None)
        return len(started), most[0], live

    def test_jobs_limit(self):
        for jobs, n, want in ((2, 6, 2), (1, 4, 1), (3, 2, 2), (0, 3, 1)):
            with self.subTest(jobs=jobs, n=n):
                started, most, live = self.run_jobs(jobs, n)
                self.assertEqual((started, most, live), (n, want, []))

    def test_after_first(self):
        live, calls = [], []

        def start(i):
            calls.append(("start", i))
            return Fake(live, 2)
        checks.run_limited([0, 1, 2], 3, start, sleep=lambda s: None,
                           after_first=lambda item, p: calls.append(("warm", item)))
        self.assertEqual(calls, [("start", 0), ("warm", 0), ("start", 1), ("start", 2)])

    def test_warm_up(self):
        d = tempfile.mkdtemp()
        out, game = os.path.join(d, "launch"), os.path.join(d, "build")
        os.makedirs(os.path.join(game, "cache"))
        with open(os.path.join(game, "cache", "longshot_programs.bin"), "wb") as f:
            f.write(b"for another driver")
        os.utime(os.path.join(game, "cache", "longshot_programs.bin"), (1000, 1000))
        now = [5000.0]

        def tick(s):
            now[0] += s
            if now[0] > 5010 and not os.path.isdir(os.path.join(out, "game")):   # (the job's copy appears)
                os.makedirs(os.path.join(out, "game", "cache"))
            if now[0] > 5030 and not os.path.exists(os.path.join(out, "game", "cache", "longshot_programs.bin")):
                p = os.path.join(out, "game", "cache", "longshot_programs.bin")
                with open(p, "wb") as f:
                    f.write(b"made again")
                os.utime(p, (now[0], now[0]))

        class Running:
            def poll(self):
                return None
        given = []
        real = checks.time.time
        checks.time.time = lambda: now[0]
        try:
            with mock.patch.object(checks, "harvest", lambda copy, g, builder: given.append((copy, g, builder)) or True):
                n = checks.warm_up(out, game, Running(), "lb", sleep=tick, clock=lambda: now[0])
        finally:
            checks.time.time = real
        self.assertEqual(n, 1)
        self.assertEqual(given, [(os.path.join(out, "game"), game, "lb")], "the first boot's caches given back to the build")
        self.assertTrue(os.path.isfile(os.path.join(game, "cache", checks.WARM_STAMP)))

    def test_warm_up_stamp(self):
        d = tempfile.mkdtemp()
        out, game = os.path.join(d, "launch"), os.path.join(d, "build")
        os.makedirs(os.path.join(game, "cache"))
        with open(os.path.join(game, "cache", "longshot_programs.bin"), "wb") as f:
            f.write(b"warm already")
        now = [5000.0]

        def tick(s):
            now[0] += s
            os.makedirs(os.path.join(out, "game", "cache"), exist_ok=True)   # (the copy, which makes nothing new)

        class Running:
            def poll(self):
                return None
        real = checks.time.time
        checks.time.time = lambda: now[0]
        try:   # (the first run waits it out, and marks the build warm; the next doesn't wait at all)
            self.assertEqual(checks.warm_up(out, game, Running(), timeout=60, sleep=tick, clock=lambda: now[0]), 0)
            self.assertTrue(os.path.isfile(os.path.join(game, "cache", checks.WARM_STAMP)))
            waited = now[0]
            self.assertEqual(checks.warm_up(out, game, Running(), timeout=60, sleep=tick, clock=lambda: now[0]), 0)
            self.assertEqual(now[0], waited)
        finally:
            checks.time.time = real

    def test_warm_up_waits_on_the_program_cache(self):
        """The warm-up is done once the program cache was written and settled, whatever else the game wrote in cache/"""
        d = tempfile.mkdtemp()
        self.addCleanup(__import__("shutil").rmtree, d, True)
        with open(os.path.join(d, "longshot_vk_pipelines.bin"), "w") as f:
            f.write("x")
        self.assertFalse(checks.caches_written(d, 0))
        for name in ("longshot_programs.zst.bin", "longshot_programs.bin"):
            p = os.path.join(d, name)
            with open(p, "w") as f:
                f.write("x")
            os.utime(p, (1000, 1000))
            self.assertTrue(checks.caches_written(d, 500), name)
            self.assertFalse(checks.caches_written(d, 2000))
            os.remove(p)

    def test_harvest_gives_back(self):
        """A launch's grown caches go back to the check's build through longshot-builder's `dev runtime --give-back`
        (its cache files, its translator's), never copied here; nothing without a builder or a cache/"""
        d = tempfile.mkdtemp()
        self.addCleanup(__import__("shutil").rmtree, d, True)
        copy, game = os.path.join(d, "copy"), os.path.join(d, "game")
        self.assertFalse(checks.harvest(copy, game, None))
        os.makedirs(os.path.join(copy, "cache"))
        ran = []
        with mock.patch.object(checks.subprocess, "run",
                               lambda cmd, **k: ran.append((cmd, k["env"])) or __import__("subprocess").CompletedProcess(cmd, 0, "")), \
                mock.patch.object(checks.os.path, "isfile", lambda p: True):
            self.assertTrue(checks.harvest(copy, game, "lb"))
        cmd, env = ran[0]
        self.assertEqual(cmd, ["lb", "dev", "runtime", copy, "--base", game, "--give-back", "--output", "text"])
        self.assertIn("CLAYSONG_CACHE", env)

    def test_full_build_then_prepare(self):
        """A whole build: the build job (build mode, its shaders left), then their preparation (shared mode), over the
        checks file's seed_game when its game folder is new"""
        d = tempfile.mkdtemp()
        self.addCleanup(__import__("shutil").rmtree, d, True)
        seed = os.path.join(d, "seed")
        os.makedirs(seed)
        from devtools import build
        jobs = []
        with mock.patch.object(build, "queued", lambda name, mode, cmd, env, cwd=None: jobs.append((mode, cmd))), \
                mock.patch.object(build, "environment", return_value={}), mock.patch.object(build, "not_on_ram"), \
                mock.patch.object(build, "game_source", return_value="G.nup"), mock.patch.object(build, "config", return_value={}), \
                mock.patch.object(checks.common, "work_dir", return_value=os.path.join(d, "work")):
            plan = checks.do_build("full", {"seed_game": seed}, d, "r")
        (mode, cmd), (pmode, pcmd) = jobs
        game = os.path.join(d, "game")
        self.assertEqual((mode, pmode), ("build", "shared"))
        self.assertIn("--no-prepare-shaders", cmd)
        self.assertEqual(cmd[cmd.index("--base") + 1], seed)
        self.assertEqual(pcmd[pcmd.index("--") + 1:], ["dev", "runtime", game, "--prepare-only", "--base", seed])
        self.assertEqual(plan["game"], game)

    def test_memory(self):
        reads = iter([1.0, 3.0, 6.5])
        slept = []
        checks.wait_memory("settings", 6.0, read=lambda: next(reads), sleep=slept.append)
        self.assertEqual(len(slept), 2)
        checks.wait_memory("x", 99.0, read=lambda: None, sleep=slept.append)   # (unreadable: no wait)
        self.assertEqual(len(slept), 2)
        self.assertEqual(checks.mem_need_gb({"launches": {"settings": {"mem_gb": 4}}}, "settings"), 6.0)
        self.assertEqual(checks.mem_need_gb({}, "menu"), checks.MEM_GB + checks.MEM_SPARE_GB)


if __name__ == "__main__":
    unittest.main()
