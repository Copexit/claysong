"""`dev.py packs`, `dev.py rt` and `dev.py builder` (scripts/devtools/packs.py, build.py): the wrappers over
`longshot-builder dev runtime`, run with a fake longshot-builder that records its command lines and makes the folders it
names. No build, no game.

python -I -B tests/test_dev_packs.py
"""
import contextlib
import importlib.util
import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


sys.path.insert(0, str(ROOT / "scripts"))
from devtools import build, common, jobqueue, packs  # noqa: E402
dev = load("dev_under_test", ROOT / "scripts" / "dev.py")   # (its devtools are the ones above: one module each)

# (the fake longshot-builder: each command line a JSON line in FAKE_LOG; FAKE_EVENTS printed; FAKE_EXIT its status. A
# `dev runtime <dir>` makes <dir> a game folder with a record and cache/; --give-back puts a cache file in --base's cache/)
FAKE = r'''
import json, os, sys
a = sys.argv[1:]
with open(os.environ["FAKE_LOG"], "a", encoding="utf-8") as f:
    f.write(json.dumps(a) + "\n")
with open(os.environ["FAKE_LOG"] + ".cache", "a", encoding="utf-8") as f:
    f.write(os.environ.get("CLAYSONG_CACHE", "") + "\n")
for line in os.environ.get("FAKE_EVENTS", "").splitlines():
    print(line, flush=True)
code = int(os.environ.get("FAKE_EXIT", "0"))
if a[:2] == ["dev", "runtime"] and code == 0:
    if "--give-back" in a:
        base = a[a.index("--base") + 1]
        open(os.path.join(base, "cache", "claysong_given.bin"), "w").write("grown")
    else:
        os.makedirs(os.path.join(a[2], "cache"), exist_ok=True)
        open(os.path.join(a[2], "claysong_build.json"), "w").write("{}")
sys.exit(code)
'''


@unittest.skipIf(os.name == "nt", "the fake longshot-builder is a shell script")
class Packs(unittest.TestCase):
    def setUp(self):
        t = tempfile.TemporaryDirectory(prefix="dev-packs-")
        self.addCleanup(t.cleanup)
        self.d = Path(t.name)
        self.log = self.d / "argv.jsonl"
        script = self.d / "fake_builder.py"
        script.write_text(FAKE, encoding="utf-8")
        self.fake = self.d / "longshot-builder"
        self.fake.write_text('#!/bin/sh\nexec "%s" -I "%s" "$@"\n' % (sys.executable, script), encoding="utf-8")
        self.fake.chmod(0o755)
        # (a tree: its gen-shaders has nothing to make, the generated shaders being no part of this)
        self.tree = self.d / "tree"
        self.tree.mkdir()
        cargo = self.d / "cargo"
        cargo.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
        cargo.chmod(0o755)
        env = {k: v for k, v in os.environ.items() if not k.startswith(("CLAYSONG_", "FAKE_"))}
        env.update(CLAYSONG_BUILD=str(self.fake), CLAYSONG_STORE=str(self.d / "store"), FAKE_LOG=str(self.log),
                   CLAYSONG_DEV_HOME=str(self.d / "home"), CLAYSONG_CARGO=str(cargo),
                   CLAYSONG_GLSLANG="glslang", SHADERC_LIB_DIR="shaderc")
        e = mock.patch.dict(os.environ, env, clear=True)
        e.start()
        self.addCleanup(e.stop)
        h = mock.patch.object(packs, "head", return_value="c" * 40)
        h.start()
        self.addCleanup(h.stop)
        self.base = self.d / "base"
        self.changed = []   # (what the tree changed since its commit: vcs.changed_files)
        c = mock.patch.object(packs.vcs, "changed_files", lambda tree, commit: list(self.changed))
        c.start()
        self.addCleanup(c.stop)

    def packs(self, *argv):
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(io.StringIO()):
            dev.main(["packs"] + [str(x) for x in argv])
        return out.getvalue()

    def refused(self, argv, text):
        with self.assertRaises(SystemExit) as e:
            self.packs(*argv)
        self.assertIn(text, str(e.exception))

    def argv(self):
        with open(self.log, encoding="utf-8") as f:
            return [json.loads(line) for line in f]

    def flag(self, argv, name):
        return argv[argv.index(name) + 1]

    def make_base(self, **env):
        with mock.patch.dict(os.environ, env):
            self.packs("base", self.base, "--game", self.d / "g.nup", "--tree", self.tree)
        return json.loads((self.base / "base.json").read_text())

    # ---- packs base ----

    def test_base(self):
        """`packs base`: one `dev runtime` build of the tree into DIR/game in DIR/work, with the store, the language and no
        upscaler; base.json the keys the Test Farm reads (a 40-hex commit, the game's full path, the upscalers)"""
        warn = json.dumps({"v": 1, "type": "warning", "code": "shaders_not_prepared", "text": "The shaders were not "
                           "prepared now (the GPU driver stopped responding): the game prepares them at its first start."})
        b = self.make_base(FAKE_EVENTS=warn)
        a, = self.argv()
        self.assertEqual(a[:3], ["dev", "runtime", str(self.base / "game")])
        self.assertNotIn("--base", a)
        for k, v in (("--game", str(self.d / "g.nup")), ("--work", str(self.base / "work")), ("--root", str(self.tree)),
                     ("--store", str(self.d / "store")), ("--language", "en-US"), ("--upscaler", "none"), ("--output", "json")):
            self.assertEqual(self.flag(a, k), v, k)
        self.assertNotIn("--no-prepare-shaders", a)
        self.assertEqual(set(b), {"commit", "game", "work", "game_source", "upscalers", "licenses", "build_s", "not_prepared"})
        self.assertEqual((b["commit"], b["game"], b["work"], b["game_source"], b["upscalers"]),
                         ("c" * 40, str(self.base / "game"), str(self.base / "work"), str(self.d / "g.nup"), []))
        self.assertEqual(b["not_prepared"], "the GPU driver stopped responding")
        self.assertFalse((self.base / packs.BUSY).exists())

    def test_base_is_a_commit(self):
        """A tree with uncommitted or untracked sources is no base (base.json would name a commit it is not); a
        document changed is no source"""
        self.changed = ["docs/a.md", "host/x.c"]
        self.refused(["base", self.base, "--game", self.d / "g.nup", "--tree", self.tree], "uncommitted or untracked sources (host/x.c)")
        self.assertFalse(self.log.exists())
        self.changed = ["docs/a.md"]
        self.make_base()

    def test_base_prepared(self):
        self.assertNotIn("not_prepared", self.make_base())

    def test_the_dev_folders_cache(self):
        """A hand-run `dev.py packs` gives longshot-builder the development folder's builder-cache/ (where its shared
        shader cache is), never the player's; the Test Farm's own CLAYSONG_CACHE wins"""
        self.make_base()
        with mock.patch.dict(os.environ, CLAYSONG_CACHE="/farm/cache"):
            self.packs("rt", self.base, self.d / "rt")
        with open(str(self.log) + ".cache", encoding="utf-8") as f:
            self.assertEqual(f.read().splitlines(), [os.path.join(str(self.d / "home"), "builder-cache"), "/farm/cache"])

    def test_base_upscalers(self):
        """(the Test Farm's upscaler builds) with no --upscaler, a base builds with the upscalers the environment names and
        the licenses that stand for; --upscaler wins; a name longshot-builder does not take is refused"""
        b = self.make_base(CLAYSONG_FSR="1", CLAYSONG_XESS_SDK="/sdk/xess")
        a = self.argv()[-1]
        self.assertEqual((b["upscalers"], b["licenses"]), (["fsr4", "xess"], ["intel"]))
        self.assertEqual((self.flag(a, "--upscaler"), self.flag(a, "--accept-licenses")), ("fsr4,xess", "intel"))
        with mock.patch.dict(os.environ, {"CLAYSONG_FSR": "1"}):
            self.packs("base", self.d / "b2", "--game", "g.nup", "--tree", self.tree, "--upscaler", "dlss")
        self.assertEqual(json.loads((self.d / "b2" / "base.json").read_text())["upscalers"], ["dlss"])
        self.assertNotIn("--accept-licenses", self.argv()[-1])
        self.refused(["base", self.d / "b3", "--game", "g", "--tree", self.tree, "--upscaler", "nis"], "not one of")

    def test_env_upscalers(self):
        e = packs.env_upscalers
        self.assertEqual(e({}), ([], []))
        self.assertEqual(e({"CLAYSONG_FSR": "0"}), ([], []))
        self.assertEqual(e({"CLAYSONG_FSR": "1", "CLAYSONG_FFX_SDK": "/f"}), (["fsr4"], ["amd"]))
        self.assertEqual(e({"CLAYSONG_FFX_SDK": "/f"}), ([], []))
        self.assertEqual(e({"CLAYSONG_XESS_SDK": "/x"}), (["xess"], ["intel"]))
        self.assertEqual(e({"CLAYSONG_NGX_SDK": "/n"}), (["dlss"], []))
        main_rs = (ROOT / "builder" / "crates" / "longshot-builder" / "src" / "main.rs").read_text(encoding="utf-8")
        self.assertIn("dlss,fsr4,xess", main_rs)
        self.assertIn("nvidia,amd,intel", main_rs)
        # (the Test Farm looks for it by this text in main's packs.py)
        self.assertIn("def env_upscalers", (ROOT / "scripts" / "devtools" / "packs.py").read_text(encoding="utf-8"))

    def test_ngx_sdk(self):
        self.make_base(CLAYSONG_NGX_SDK="/sdk/ngx")
        self.assertEqual(self.flag(self.argv()[-1], "--ngx-sdk"), "/sdk/ngx")

    def test_seed(self):
        """--seed: the files of an earlier game folder's cache/ (never its game files beside it, nor a folder in it), or
        of a folder of caches, its loose ones too; never a file already there (which are caches: the builder's to say)"""
        game = self.d / "old"
        (game / "cache" / "prompts").mkdir(parents=True)
        for name in ("longshot_programs.bin", "claysong_vk_pipelines_play_3.bin", "prompts/a.png"):
            (game / "cache" / name).write_text("old")
        (game / "longshot-game").write_text("program")
        (game / "longshot_shaders.bin").write_text("list")
        (self.base / "game" / "cache").mkdir(parents=True)
        (self.base / "game" / "cache" / "longshot_programs.bin").write_text("mine")
        self.packs("base", self.base, "--game", "g", "--tree", self.tree, "--seed", game)
        got = sorted(os.listdir(self.base / "game" / "cache"))
        self.assertEqual(got, ["longshot_programs.bin", "claysong_vk_pipelines_play_3.bin"])
        self.assertEqual((self.base / "game" / "cache" / "longshot_programs.bin").read_text(), "mine")
        caches = self.d / "caches"
        (caches / "cache").mkdir(parents=True)
        (caches / "cache" / "longshot_programs.bin").write_text("a")
        (caches / "longshot_vk_pipelines.bin").write_text("b")
        self.assertEqual(packs.seed_caches(str(caches), str(self.d / "g2")), 2)
        self.assertEqual(sorted(os.listdir(self.d / "g2" / "cache")), ["longshot_programs.bin", "longshot_vk_pipelines.bin"])

    # ---- packs pack ----

    def test_pack(self):
        """`packs pack`: `dev runtime DIR/packs/NAME/game --base DIR/game` in DIR/pack-work (the Test Farm reads its
        build_times.json) with the base's game and upscalers, the shaders left to the runtime; pack.json's generated and
        deleted empty (a build never changes the base's romfs); an older dev.py's pack folder made anew"""
        self.make_base(CLAYSONG_FSR="1")
        old = self.base / "packs" / "pr"
        (old / "files").mkdir(parents=True)
        (old / "longshot-game").write_text("an older dev.py's module")
        self.packs("pack", self.base, "pr", "--tree", self.tree)
        a = self.argv()[-1]
        self.assertEqual(a[:3], ["dev", "runtime", str(old / "game")])
        for k, v in (("--base", str(self.base / "game")), ("--work", str(self.base / "pack-work")),
                     ("--game", str(self.d / "g.nup")), ("--upscaler", "fsr4"), ("--root", str(self.tree))):
            self.assertEqual(self.flag(a, k), v, k)
        self.assertIn("--no-prepare-shaders", a)
        meta = json.loads((old / "pack.json").read_text())
        self.assertEqual((meta["generated"], meta["deleted"], meta["base"], meta["game"]), ([], [], "c" * 40, str(old / "game")))
        self.assertFalse((old / "files").exists() or (old / "longshot-game").exists())
        self.packs("pack", self.base, "pr", "--tree", self.tree)   # (again: its game folder kept, for the builder to refresh)
        self.assertTrue((old / "game" / "claysong_build.json").is_file())
        self.refused(["pack", self.base, "../x", "--tree", self.tree], "a pack's name")

    def test_pack_own_work(self):
        """--own-work: the pack's own work folder, seeded once from the shared one without rust-target/"""
        self.make_base()
        shared = self.base / "pack-work"
        (shared / "rust-target").mkdir(parents=True)
        (shared / "build").mkdir()
        (shared / "build" / "a.o").write_text("object")
        self.packs("pack", self.base, "pr", "--tree", self.tree, "--own-work")
        own = self.base / "pack-work.d" / "pr" / "work"
        self.assertEqual(self.flag(self.argv()[-1], "--work"), str(own))
        self.assertEqual((own / "build" / "a.o").read_text(), "object")
        self.assertFalse((own / "rust-target").exists())
        (own / "build" / "a.o").write_text("mine")
        self.packs("pack", self.base, "pr", "--tree", self.tree, "--own-work")
        self.assertEqual((own / "build" / "a.o").read_text(), "mine", "seeded once")

    # ---- packs rt ----

    def test_rt(self):
        """`packs rt`: copy mode (`dev runtime RUNTIME --base`, no --game, no --work) of the base's game folder, or of the
        pack's; dev_packs.json the base, the pack and the builder that starts it; one pack at most"""
        self.make_base()
        rt = self.d / "rt"
        self.packs("rt", self.base, rt)
        a = self.argv()[-1]
        self.assertEqual(a, ["dev", "runtime", str(rt), "--base", str(self.base / "game"), "--output", "json"])
        made = json.loads((rt / "dev_packs.json").read_text())
        self.assertEqual(made, {"base": "c" * 40, "packs": [], "builder": str(self.fake)})
        self.packs("pack", self.base, "pr", "--tree", self.tree)
        self.packs("rt", self.base, rt, "pr")
        self.assertEqual(self.flag(self.argv()[-1], "--base"), str(self.base / "packs" / "pr" / "game"))
        self.assertEqual(json.loads((rt / "dev_packs.json").read_text())["packs"], ["pr"])
        self.refused(["rt", self.base, rt, "pr", "pr2"], "one pack at most")
        self.refused(["rt", self.base, self.d / "rt2", "none"], "no game folder")
        self.refused(["rt", self.base, self.base / "game" / "x"], "overlaps")
        self.refused(["rt", self.base, self.base / "pack-work"], "overlaps")

    def test_rt_refused_by_the_builder(self):
        """A runtime the builder will not refresh (an older dev.py's it can't take) is never deleted: the refusal says
        what to do; an older longshot-builder (exit status 2: no `dev runtime`) is named"""
        self.make_base()
        rt = self.d / "rt"
        rt.mkdir()
        (rt / "saves").write_text("mine")
        err = json.dumps({"v": 1, "type": "error", "code": "out_not_game_folder", "text": "not a game folder"})
        with mock.patch.dict(os.environ, FAKE_EXIT="1", FAKE_EVENTS=err):
            self.refused(["rt", self.base, rt], "delete it")
        self.assertEqual((rt / "saves").read_text(), "mine")
        with mock.patch.dict(os.environ, FAKE_EXIT="2"):
            self.refused(["rt", self.base, self.d / "rt2"], "older than this dev.py")

    def test_rt_builder(self):
        """Without CLAYSONG_BUILD, a runtime of a pack is copied and started by the pack's own builder, one of the base by
        this checkout's (a base's own may be older than `dev runtime`)"""
        (self.base / "packs" / "a").mkdir(parents=True)
        (self.base / "packs" / "a" / packs.BUILDER_NAME).write_text("")
        del os.environ["CLAYSONG_BUILD"]
        self.assertEqual(packs.runtime_builder(str(self.base), ["a"]), str(self.base / "packs" / "a" / packs.BUILDER_NAME))
        with mock.patch.object(packs, "builder", lambda tree, keep: keep):
            self.assertEqual(packs.runtime_builder(str(self.base), []),
                             os.path.join(str(ROOT), "build-linux", packs.BUILDER_NAME))

    # ---- packs warm ----

    def test_warm(self):
        """`packs warm`: a runtime of the base, each --run with {runtime}, then `dev runtime --give-back` to the base, the
        runtime deleted and base.json saying so; a warm-runtime that is not the base's is refused"""
        self.make_base()
        seen = self.d / "ran.txt"
        cmd = '"%s" -c "import sys; open(%r, \'w\').write(sys.argv[1])" {runtime}' % (sys.executable, str(seen))
        self.packs("warm", self.base, "--run", cmd)
        rt = self.base / "warm-runtime"
        self.assertEqual(seen.read_text(), str(rt))
        a = self.argv()[-1]
        self.assertEqual(a, ["dev", "runtime", str(rt), "--base", str(self.base / "game"), "--give-back", "--output", "json"])
        self.assertEqual((self.base / "game" / "cache" / "claysong_given.bin").read_text(), "grown")
        self.assertFalse(rt.exists())
        self.assertEqual(json.loads((self.base / "base.json").read_text())["warmed"]["runs"], [cmd])
        rt.mkdir()
        (rt / "dev_packs.json").write_text(json.dumps({"base": "c" * 40, "packs": ["pr"]}))
        self.refused(["warm", self.base, "--run", "true"], "not this base's runtime")

    # ---- the busy lock, JSON ----

    def test_busy(self):
        """A second job on a busy base is refused, and the other job's marker is left alone"""
        self.make_base()
        (self.base / packs.BUSY).write_text("1234 pack 2026-11-12T12:00:00Z")
        self.refused(["rt", self.base, self.d / "rt-x"], "busy")
        self.refused(["warm", self.base, "--run", "x"], "busy")
        self.assertFalse((self.d / "rt-x").exists() or (self.base / "warm-runtime").exists())
        self.assertEqual((self.base / packs.BUSY).read_text(), "1234 pack 2026-11-12T12:00:00Z")

    def test_busy_folders_above_hidden(self):
        """The Beanstalk agent's Windows sandbox may open the base's folder but not see the folders above it (they look
        missing, and making one is refused): taking and leaving the busy marker, and making a folder inside, still work"""
        base = (self.d / "granted" / "base").resolve()
        base.mkdir(parents=True)
        real_exists, real_isdir, real_mkdir = os.path.exists, os.path.isdir, os.mkdir

        def inside(p):
            p = os.path.abspath(p)
            return p == str(base) or p.startswith(str(base) + os.sep)

        def mkdir(p, *args, **kwargs):
            if not inside(p):
                raise PermissionError(13, "Access is denied", p)
            return real_mkdir(p, *args, **kwargs)

        with mock.patch.object(os.path, "exists", lambda p: real_exists(p) and inside(p)), \
                mock.patch.object(os.path, "isdir", lambda p: real_isdir(p) and inside(p)), \
                mock.patch.object(os, "mkdir", mkdir):
            with packs.Busy(str(base), "pack"):
                self.assertTrue(real_exists(base / packs.BUSY))
            common.ensure_dir(str(base))
            common.ensure_dir(str(base / "new"))
        self.assertFalse((base / packs.BUSY).exists())
        self.assertTrue((base / "new").is_dir())

    def test_json(self):
        """--json (or CLAYSONG_BUILD_JSON=1): longshot-builder's events on stdout as it wrote them, this script's own lines
        on stderr; without it, the events' texts said"""
        self.make_base()
        event = json.dumps({"v": 1, "type": "log", "text": "12 files linked from the base, 3 copied"})
        env = dict(os.environ, FAKE_EVENTS=event)
        cmd = [sys.executable, "-I", str(ROOT / "scripts" / "dev.py"), "packs"]
        on = subprocess.run(cmd + ["--json", "rt", str(self.base), str(self.d / "rt")], env=env, capture_output=True, text=True)
        self.assertEqual(on.returncode, 0, on.stderr)
        self.assertEqual(on.stdout.splitlines(), [event])
        self.assertIn("+ ", on.stderr)
        farm = subprocess.run(cmd + ["rt", str(self.base), str(self.d / "rt")], env=dict(env, CLAYSONG_BUILD_JSON="1"),
                              capture_output=True, text=True)
        self.assertEqual(farm.stdout.splitlines(), [event])
        off = subprocess.run(cmd + ["rt", str(self.base), str(self.d / "rt")], env=env, capture_output=True, text=True)
        self.assertIn("12 files linked from the base, 3 copied", off.stdout)
        self.assertNotIn('"type"', off.stdout)


class WindowsCargo(unittest.TestCase):
    """On Windows a cargo of the checkout builds for tools.lock's llvm-mingw (a rustup Rust there builds for MSVC, which
    cannot compile the cloth's kernels): its compilers, archiver and linker, and libc++ linked in"""

    def test_the_variables(self):
        env = packs.windows_cargo_env("R")
        t = "x86_64_pc_windows_gnullvm"
        bin_ = os.path.join("R", "tools", "llvm-mingw", "bin")
        self.assertEqual(env["CARGO_BUILD_TARGET"], "x86_64-pc-windows-gnullvm")
        self.assertEqual((env["CC_" + t], env["CXX_" + t], env["AR_" + t]),
                         tuple(os.path.join(bin_, n) for n in ("clang.exe", "clang++.exe", "llvm-ar.exe")))
        self.assertEqual(env["CXXSTDLIB_" + t], "")
        flags = env["CARGO_TARGET_%s_RUSTFLAGS" % t.upper()]
        for flag in ("link-arg=-l:libc++.a", "link-arg=-l:libc++abi.a", "target-feature=+crt-static"):
            self.assertIn("-C " + flag, flags)
        self.assertEqual(packs.release_dir("T", env), os.path.join("T", "x86_64-pc-windows-gnullvm", "release"))
        self.assertEqual(packs.release_dir("T", {}), os.path.join("T", "release"))

    def test_only_on_windows(self):
        with mock.patch.dict(os.environ), mock.patch.object(packs, "install_tools", lambda tree: "R"):
            for name in ("CLAYSONG_GLSLANG", "SHADERC_LIB_DIR"):
                os.environ.pop(name, None)
            for windows in (False, True):
                with self.subTest(windows=windows), mock.patch.object(packs.common, "WINDOWS", windows):
                    env = packs.toolchain_env("tree")
                    self.assertEqual("CARGO_BUILD_TARGET" in env, windows)
                    self.assertEqual(env["SHADERC_LIB_DIR"], os.path.join("R", "toolchain", "shaderc", "lib"))
                    # (set already: they win, are still given, and Windows' llvm-mingw with them)
                    with mock.patch.dict(os.environ, CLAYSONG_GLSLANG="g", SHADERC_LIB_DIR="s", RUSTFLAGS="-C x"):
                        env = packs.toolchain_env("tree")
                        self.assertEqual((env["CLAYSONG_GLSLANG"], env["SHADERC_LIB_DIR"]), ("g", "s"))
                        self.assertEqual("CARGO_BUILD_TARGET" in env, windows)
                        self.assertEqual("RUSTFLAGS" in packs.cargo_env("tree"), not windows)


@unittest.skipIf(os.name == "nt", "the fake longshot-builder is a shell script")
class Builder(unittest.TestCase):
    """`dev.py builder [--tree T] -- ARGS` and the compile of a checkout's longshot-builder"""

    def setUp(self):
        t = tempfile.TemporaryDirectory(prefix="dev-builder-")
        self.addCleanup(t.cleanup)
        self.d = Path(t.name)
        env = {k: v for k, v in os.environ.items() if not k.startswith("CLAYSONG_")}
        env["CLAYSONG_DEV_HOME"] = str(self.d / "home")
        env.update(CLAYSONG_GLSLANG="glslang", SHADERC_LIB_DIR="shaderc")
        e = mock.patch.dict(os.environ, env, clear=True)
        e.start()
        self.addCleanup(e.stop)

    def run_builder(self, *args):
        """dev.py builder --tree d -- args, the queue and the build environment stood in for: (exit status, the command,
        how it ran, its environment)"""
        ran = []
        program = self.d / "longshot-builder"
        program.write_text('#!/bin/sh\nexit 0\n')
        program.chmod(0o755)
        os.environ["CLAYSONG_BUILD"] = str(program)

        def job(name, cmd, environ, cwd, desc):
            ran.append((cmd, "job", environ))
            return 0

        def call(cmd, cwd=None, env=None):
            ran.append((cmd, "here", env))
            return subprocess.CompletedProcess(cmd, 0)
        with mock.patch.object(packs, "build_job", job), mock.patch.object(packs, "gen_shaders", lambda tree: None), \
                mock.patch.object(build.subprocess, "run", call), \
                mock.patch.object(build, "environment", lambda quiet=False, tree=None: dict(os.environ, BUILD_ENV="1")), \
                contextlib.redirect_stdout(io.StringIO()):
            rc = dev.main(["builder", "--tree", str(self.d), "--"] + list(args))
        return (rc,) + ran[-1]

    def test_a_build_gets_the_tree_the_store_and_its_work_folder(self):
        rc, cmd, how, env = self.run_builder("build", "--game", "g.nup", "--out", "o")
        self.assertEqual((rc, how), (0, "job"))
        self.assertEqual(cmd[1:3], ["dev", "build"])
        self.assertEqual(cmd[cmd.index("--root") + 1], str(self.d))
        self.assertEqual(cmd[cmd.index("--store") + 1], packs.store())
        self.assertEqual(cmd[cmd.index("--work") + 1], common.work_dir(str(self.d)))
        self.assertEqual(cmd[cmd.index("--output") + 1], "text")
        self.assertEqual(env.get("BUILD_ENV"), "1")
        _, cmd, _, _ = self.run_builder("compile", "--work", "mine")
        self.assertEqual(cmd[cmd.index("--work") + 1], "mine")
        self.assertEqual(cmd.count("--work"), 1)

    def test_a_runtime_that_builds_is_a_build(self):
        _, cmd, how, _ = self.run_builder("runtime", "rt", "--base", "b", "--game", "g", "--work", "w")
        self.assertEqual((how, cmd[1:4]), ("job", ["dev", "runtime", "rt"]))
        self.assertIn("--root", cmd)
        _, cmd, how, _ = self.run_builder("runtime", "rt", "--base", "b")   # (a copy: no tree, no work folder)
        self.assertEqual(how, "here")
        self.assertNotIn("--root", cmd)
        self.assertNotIn("--work", cmd)

    def test_other_commands_get_the_dev_cache(self):
        """A command that is no build (stamps, check, prepare...) runs here with the development folder's builder-cache/,
        never the player's cache"""
        rc, cmd, how, env = self.run_builder("stamps")
        self.assertEqual((rc, how, cmd[1:3]), (0, "here", ["dev", "stamps"]))
        self.assertEqual(env["CLAYSONG_CACHE"], common.dev_path("builder-cache"))
        self.assertNotIn("BUILD_ENV", env)
        _, cmd, _, _ = self.run_builder("check", "--game", "g")
        self.assertEqual(cmd[1:3], ["check", "--game"])
        self.assertEqual(build.builder_args(["build", "--profile", "p"]), ["build", "--profile", "p"])

    def test_no_arguments(self):
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            dev.main(["builder"])

    def test_lock_not_held_across_the_queue(self):
        """packs.builder never holds the cargo target's lock while it waits for a queue slot: a running job that builds
        longshot-builder itself (inside the job: directly, under that lock) would wait for the lock while this waited for
        that job's slot. Queued, the job it asks for takes the lock itself (`dev.py packs builder`); run directly, the
        compile holds it"""
        tree, keep = self.d, self.d / "keep" / "longshot-builder"
        lock = packs.builder_target(str(tree)) + ".lock"
        (tree / "builder").mkdir()
        asked = []

        def fake_run(name, mode, cmd, environ=None, cwd=None, desc=None, **kw):
            try:
                with common.Lock(lock, wait=False):
                    held = False
            except BlockingIOError:
                held = True
            asked.append((name, mode, cmd, held))
            return 0

        cargo = self.d / "cargo.py"
        cargo.write_text(
            "import fcntl, os, sys\n"
            "f = open(%r, 'a+')\n"
            "try:\n    fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB); held = 'free'\n"
            "except OSError:\n    held = 'held'\n"
            "out = os.path.join(os.environ['CARGO_TARGET_DIR'], 'release')\n"
            "os.makedirs(out, exist_ok=True)\n"
            "open(os.path.join(out, 'longshot-builder'), 'w').write(held)\n" % lock, encoding="utf-8")
        sh = self.d / "cargo"
        sh.write_text("#!/bin/sh\nexec %s %s \"$@\"\n" % (sys.executable, cargo), encoding="utf-8")
        sh.chmod(0o755)
        os.environ["CLAYSONG_CARGO"] = str(sh)
        g = mock.patch.object(packs, "gen_shaders", lambda tree: None)
        g.start()
        self.addCleanup(g.stop)
        with mock.patch.object(packs, "why_direct", lambda environ: None), mock.patch.object(jobqueue, "run", fake_run):
            self.assertEqual(packs.builder(str(tree), str(keep)), str(keep))
        self.assertEqual(len(asked), 1)
        self.assertEqual(asked[0][1], "build")
        self.assertFalse(asked[0][3], "the lock is not held while the job waits for its slot")
        self.assertEqual(asked[0][2][3:], ["packs", "builder", "--tree", str(tree), "--keep", str(keep)])
        with mock.patch.object(packs, "why_direct", lambda environ: "inside a job"), \
                contextlib.redirect_stderr(io.StringIO()), contextlib.redirect_stdout(io.StringIO()):
            packs.builder(str(tree), str(keep))
        self.assertEqual(keep.read_text(), "held", "run directly, the compile holds the lock")
        self.assertFalse(os.path.exists(str(keep) + ".new"))
        with common.Lock(lock, wait=False):
            pass

    def test_target_per_checkout(self):
        """Each checkout compiles longshot-builder in a target folder of its own (a shared one gives stale greens: cargo
        keys a path crate by its place in its workspace), and the same checkout always in the same one"""
        a, b = packs.builder_target(str(self.d / "a" / "Claysong")), packs.builder_target(str(self.d / "b" / "Claysong"))
        self.assertNotEqual(a, b)
        self.assertEqual(a, packs.builder_target(str(self.d / "a" / "Claysong") + os.sep))
        self.assertEqual(os.path.dirname(a), common.dev_path("cargo"))
        self.assertEqual(packs.rust_cache_env({"CLAYSONG_SCCACHE": "0"}), {})
        self.assertEqual(packs.rust_cache_env({"RUSTC_WRAPPER": "x"}), {})
        env = packs.rust_cache_env({"CLAYSONG_SCCACHE": "/opt/sccache"})
        self.assertEqual((env["RUSTC_WRAPPER"], env["CARGO_INCREMENTAL"]), ("/opt/sccache", "0"))
        self.assertNotIn("CARGO_TARGET_DIR", env)


STAMP = build.runtime_stamp   # (the real one: Rt's setUp stands one in)


class Rt(unittest.TestCase):
    """`dev.py rt`: this checkout built over the nearest base, in its own work folder, through the queue"""

    def setUp(self):
        t = tempfile.TemporaryDirectory(prefix="dev-rt-")
        self.addCleanup(t.cleanup)
        self.d = Path(t.name)
        self.base = self.d / "bases" / "c0ffee"
        (self.base / "work" / "rust-target").mkdir(parents=True)
        (self.base / "work" / "lift.bin").write_text("lift")
        self.b = {"commit": "c" * 40, "game": str(self.base / "game"), "work": str(self.base / "work"),
                  "game_source": "/g/G.nup", "upscalers": ["dlss"], "licenses": []}
        self.work = self.d / "work" / "me"
        self.rc = 0
        e = mock.patch.dict(os.environ, {k: v for k, v in os.environ.items() if k != "CLAYSONG_BUILD"}, clear=True)
        e.start()   # (the builder this PC names, as a job's CLAYSONG_BUILD: not this test's)
        self.addCleanup(e.stop)
        for name, value in (("base_for", str(self.base)), ("distance", 3), ("own_dir", str(self.d / "build-linux")),
                            ("pack_name", "me"), ("environment", {})):
            p = mock.patch.object(build, name, (lambda v: lambda *a, **k: v)(value))
            p.start()
            self.addCleanup(p.stop)
        for p in (mock.patch.object(packs, "read_base", lambda d: self.b), mock.patch.object(build, "not_on_ram"),
                  mock.patch.object(build, "runtime_stamp", lambda empty, d, b: "stamp-%s" % empty),
                  mock.patch.object(common, "work_dir", lambda tree: str(self.work))):
            p.start()
            self.addCleanup(p.stop)

    def rt(self, empty=False):
        """build.cmd_rt with the queue stood in for: its jobs, each (name, mode, command, environment, base lock held)"""
        ran, held = [], []

        @contextlib.contextmanager
        def lock(d):
            held.append(d)
            yield
            held.remove(d)

        def run(name, mode, cmd, environ=None, cwd=None):
            ran.append((name, mode, cmd, environ, list(held)))
            os.makedirs(os.path.join(build.own_dir(), "rt-" + ("base" if empty else "me")), exist_ok=True)
            return self.rc
        with mock.patch.object(build.jobqueue, "run", run), mock.patch.object(packs, "builder", lambda tree, keep: keep), \
                mock.patch.object(build, "base_lock", lock), contextlib.redirect_stdout(io.StringIO()):
            build.cmd_rt(mock.Mock(empty=empty, re=False))   # (a Mock's own attribute is truthy: --re named, not given)
        return ran

    def test_rt_builds_over_the_base(self):
        (name, mode, cmd, _, held), (pname, pmode, pcmd, _, pheld) = self.rt()
        rt = self.d / "build-linux" / "rt-me"
        self.assertEqual((name, mode), ("rt-me", "build"))
        i = cmd.index("--")
        self.assertEqual(cmd[i - 1:i + 4], ["builder", "--", "dev", "runtime", str(rt)])
        for k, v in (("--base", self.b["game"]), ("--work", str(self.work)), ("--game", "/g/G.nup"), ("--upscaler", "dlss"),
                     ("--language", "en-US")):
            self.assertEqual(cmd[cmd.index(k) + 1], v, k)
        self.assertIn("--no-prepare-shaders", cmd)
        # (the preparation, a job of its own in shared mode: the GPU's)
        self.assertEqual((pname, pmode), ("rt-prepare-me", "shared"))
        self.assertEqual(pcmd[pcmd.index("--") + 1:], ["dev", "runtime", str(rt), "--prepare-only", "--base", self.b["game"]])
        self.assertEqual((held, pheld), ([str(self.base)], [str(self.base)]), "both under the base's lock")
        self.assertEqual((self.work / "lift.bin").read_text(), "lift", "the work folder seeded from the base's")
        self.assertFalse((self.work / "rust-target").exists())
        made = json.loads((rt / "dev_packs.json").read_text())
        self.assertEqual(made, {"base": "c" * 40, "packs": ["me"], "head": "stamp-False",
                                "builder": str(self.d / "build-linux" / packs.BUILDER_NAME)})

    def test_rt_empty_is_a_copy(self):
        (name, mode, cmd, env, held), = self.rt(empty=True)
        self.assertEqual((name, mode, held), ("rt-base", "shared", [str(self.base)]))
        self.assertEqual(cmd[-4:], ["packs", "rt", str(self.base), str(self.d / "build-linux" / "rt-base")])
        # (copied and started by this checkout's builder, compiled before the job: never in its shared GPU slot)
        self.assertEqual(env["CLAYSONG_BUILD"], str(self.d / "build-linux" / packs.BUILDER_NAME))
        made = json.loads((self.d / "build-linux" / "rt-base" / "dev_packs.json").read_text())
        self.assertEqual((made["head"], made["packs"]), ("stamp-True", []))

    def test_current(self):
        """A runtime is current when its dev_packs.json names the nearest base and the stamp of what it would be made from"""
        self.rt()
        self.assertTrue(build.runtime_current(False))
        self.b["commit"] = "d" * 40
        self.assertFalse(build.runtime_current(False), "another base")
        self.assertFalse(build.runtime_current(True), "never made")

    def test_stamp(self):
        """runtime_stamp: another commit, another byte of a changed file a build reads or another build switch is another
        stamp; a changed document is not; rt-base's follows its base.json (a warm-up writes it)"""
        tree = self.d / "tree"
        (tree / "host").mkdir(parents=True)
        (tree / "host" / "a.c").write_text("one")
        (tree / "docs").mkdir()
        (tree / "docs" / "x.md").write_text("doc")
        commit = ["c1"]
        with mock.patch.object(build, "runtime_stamp", STAMP), mock.patch.object(build, "ROOT", str(tree)), \
                mock.patch.object(build.vcs, "commit", lambda t: (commit[0], "@")), \
                mock.patch.object(build.vcs, "changed_files", lambda t, c: {"host/a.c", "docs/x.md"}), \
                mock.patch.object(build, "config", return_value={}), mock.patch.dict(os.environ, {}, clear=False):
            os.environ.pop("RX_VK_PGO", None)
            first = build.runtime_stamp(False, str(self.base), self.b)
            self.assertEqual(build.runtime_stamp(False, str(self.base), self.b), first)
            (tree / "docs" / "x.md").write_text("another doc")
            self.assertEqual(build.runtime_stamp(False, str(self.base), self.b), first)
            (tree / "host" / "a.c").write_text("two")
            second = build.runtime_stamp(False, str(self.base), self.b)
            self.assertNotEqual(second, first)
            os.environ["RX_VK_PGO"] = "count"
            self.assertNotEqual(build.runtime_stamp(False, str(self.base), self.b), second)
            del os.environ["RX_VK_PGO"]
            commit[0] = "c2"
            self.assertNotEqual(build.runtime_stamp(False, str(self.base), self.b), second)
            (self.base / "base.json").write_text("{}")
            base = build.runtime_stamp(True, str(self.base), self.b)
            (self.base / "base.json").write_text('{"warmed": 1}')
            self.assertNotEqual(build.runtime_stamp(True, str(self.base), self.b), base)

    def test_rt_refused_says_what_to_do(self):
        """A runtime there before that the builder refuses (an older dev.py's) is never deleted: the failure says so"""
        self.rt()
        self.rc = 1
        with self.assertRaises(SystemExit) as e:
            self.rt()
        self.assertIn("delete it", str(e.exception))
        self.assertTrue((self.d / "build-linux" / "rt-me" / "dev_packs.json").is_file())

    def test_default_runtime(self):
        own = self.d / "build-linux"
        self.assertEqual(build.default_runtime(), str(own / "rt-me"))
        (own / "rt-base").mkdir(parents=True)
        self.assertEqual(build.default_runtime(), str(own / "rt-base"))
        (own / "rt-me").mkdir()
        self.assertEqual(build.default_runtime(), str(own / "rt-me"))


class Files(unittest.TestCase):
    def test_clone_and_copy_tree(self):
        """common.clone: the same bytes, times and mode, and a write to the copy leaves the original; copy_tree: links kept
        as links, the top-level names skipped left out"""
        with tempfile.TemporaryDirectory(prefix="dev-clone-") as d:
            src = Path(d, "src")
            (src / "rust-target").mkdir(parents=True)
            (src / "build" / "rust-target").mkdir(parents=True)
            (src / "build" / "a.o").write_text("object")
            os.utime(src / "build" / "a.o", (1000, 1000))
            if os.name != "nt":
                os.symlink("a.o", src / "build" / "linking.o")
            out = Path(d, "out")
            common.copy_tree(str(src), str(out), skip=common.RUST_TARGET)
            self.assertFalse((out / "rust-target").exists())
            self.assertTrue((out / "build" / "rust-target").is_dir())
            self.assertEqual(os.path.getmtime(out / "build" / "a.o"), 1000)
            if os.name != "nt":
                self.assertEqual(os.readlink(out / "build" / "linking.o"), "a.o")
            (out / "build" / "a.o").write_text("changed")
            self.assertEqual((src / "build" / "a.o").read_text(), "object")

    def test_runtime_program(self):
        """A runtime's program by the name its record lists (an older one's, before longshot-game, too), else the one there"""
        import claysong_bridge as b
        with tempfile.TemporaryDirectory(prefix="dev-program-") as d:
            g = Path(d, "old")
            g.mkdir()
            (g / "claysong_build.json").write_text(json.dumps({"files": {b.OLD_GAME_EXE: {}, "longshot_vk.so": {}}}))
            (g / b.GAME_EXE).write_text("")
            (g / b.OLD_GAME_EXE).write_text("")
            self.assertEqual(b.game_exe(str(g)), os.path.join(str(g), b.OLD_GAME_EXE))
            g = Path(d, "bare")
            g.mkdir()
            (g / b.OLD_GAME_EXE).write_text("")
            self.assertEqual(b.game_exe(str(g)), os.path.join(str(g), b.OLD_GAME_EXE))
            (g / b.GAME_EXE).write_text("")
            self.assertEqual(b.game_exe(str(g)), os.path.join(str(g), b.GAME_EXE))


if __name__ == "__main__":
    unittest.main()
