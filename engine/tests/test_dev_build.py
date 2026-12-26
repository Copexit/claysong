"""dev.py's build commands (scripts/devtools/build.py: base, rt, game, vk, env, bases, builder) on both systems, with no build, no network and no game: where its shared and
per-checkout folders go (the development folder, common.dev_home: $XDG_DATA_HOME/claysong-dev, %LOCALAPPDATA%\\claysong-dev,
read from the old places while they are there and the new ones are not; build-linux/ and build-windows/, which git
ignores), the build tools of tools.lock's lines for the system (the variables the builders set), the game dev.py
builds from, the renderer's name and the Windows check of its exports, the development folder's NGX SDK, the shell lines `env` prints, the
prebuilt third_party files a Windows tree gets, and the commands' options.

    python -I -B tests/test_dev_build.py
"""
import contextlib
import hashlib
import importlib.util
import io
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SCRIPT = os.path.join(ROOT, "scripts", "devtools", "build.py")
sys.path.insert(0, os.path.join(ROOT, "scripts"))
from devtools import build as db, common, jobqueue, packs, procs  # noqa: E402


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


TOOLS_RS = os.path.join(ROOT, "builder", "crates", "build-driver", "src", "tools", "mod.rs")


def installed(test, tree=None):
    """db.toolchain() with the build-tools program stood in for: (its env, the install's command line)"""
    ran = []

    def run(cmd, **kw):
        ran.append(cmd)
        return subprocess.CompletedProcess(cmd, 0, "", "")
    with mock.patch.object(packs, "cargo", return_value="cargo"), mock.patch.object(packs.subprocess, "run", run), \
            mock.patch.dict(os.environ):
        for name in ("CLAYSONG_GLSLANG", "SHADERC_LIB_DIR"):
            os.environ.pop(name, None)
        env = db.toolchain() if tree is None else db.toolchain(tree)
    test.assertEqual(ran[0][:7], ["cargo", "run", "-q", "--release", "--locked", "-p", "build-tools"])
    return env, ran[0][8:]


def lock_key(system):
    with open(os.path.join(ROOT, "tools.lock"), encoding="utf-8") as f:
        lines = [l for l in f if l.startswith("tool ") and " %s " % system in l]
    return hashlib.sha1("".join(lines).encode()).hexdigest()[:12]


class OnSystem(unittest.TestCase):
    windows = False

    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="dev_build_test_")
        self.addCleanup(shutil.rmtree, self.tmp, True)
        p = mock.patch.object(common, "WINDOWS", self.windows)
        p.start()
        self.addCleanup(p.stop)
        env = {k: v for k, v in os.environ.items() if not k.startswith(("CLAYSONG_", "XDG_"))}
        env.update(XDG_CACHE_HOME=os.path.join(self.tmp, "xdg"), XDG_CONFIG_HOME=os.path.join(self.tmp, "config"),
                   XDG_DATA_HOME=os.path.join(self.tmp, "data"), LOCALAPPDATA=os.path.join(self.tmp, "local"),
                   APPDATA=os.path.join(self.tmp, "roaming"))
        e = mock.patch.dict(os.environ, env, clear=True)
        e.start()
        self.addCleanup(e.stop)


class Linux(OnSystem):
    windows = False

    def test_folders(self):
        home, x = os.path.join(self.tmp, "data", "claysong-dev"), os.path.join(self.tmp, "xdg")
        self.assertEqual(common.dev_home(), home)
        self.assertEqual(db.base_dir("0123456789abcdef"), os.path.join(home, "bases", "0123456789ab"))
        self.assertEqual(packs.store(), os.path.join(home, "store"))
        self.assertEqual(jobqueue.state_dir(dict(jobqueue.DEFAULTS)), os.path.join(home, "queue"))
        self.assertEqual(common.config_file(db.CONFIG), os.path.join(home, "config", "dev_build.json"))
        # (not migrated yet: each old place read while it is there and its new one is not)
        old = {"bases": os.path.join(x, "claysong-dev", "bases"), "queue": os.path.join(x, "claysong-queue")}
        for p in old.values():
            os.makedirs(p)
        os.makedirs(os.path.join(self.tmp, "config", "claysong"))
        with open(os.path.join(self.tmp, "config", "claysong", db.CONFIG), "w") as f:
            f.write('{"fsr": true}')
        self.assertEqual(db.base_dir("0123456789abcdef"), os.path.join(old["bases"], "0123456789ab"))
        self.assertEqual(jobqueue.state_dir(dict(jobqueue.DEFAULTS)), old["queue"])
        self.assertEqual(db.config(), {"fsr": True})
        self.assertEqual(common.dev_path("work"), os.path.join(home, "work"))   # (no old place)
        os.environ["CLAYSONG_STORE"] = "/elsewhere"
        self.assertEqual(packs.store(), "/elsewhere")
        os.environ["CLAYSONG_DEV_HOME"] = "rel/home"   # (taken as it is: the folder of bases/ and builder/, as before)
        self.assertEqual(common.dev_home(), "rel/home")
        self.assertEqual(db.base_dir("0123456789abcdef"), os.path.join("rel/home", "bases", "0123456789ab"))
        self.assertEqual(db.own_dir(), os.path.join(db.ROOT, "build-linux"))
        self.assertEqual(db.renderer_name(), "longshot_vk.so")
        self.assertEqual(db.game_roots(), [os.path.expanduser(os.path.join("~", "Games"))])

    def test_tools_lock_linux_lines(self):
        self.assertEqual(db.system(), "linux-x64")
        self.assertEqual(packs.tools_lock_key(db.ROOT), lock_key("linux-x64"))
        self.assertEqual(packs.tools_dir(db.ROOT), os.path.join(common.dev_home(), "tools-store", lock_key("linux-x64")))

    def test_another_tree_s_tools_lock(self):
        """`dev.py builder --tree OTHER`: the tools of OTHER's tools.lock, in their own folder, not this checkout's"""
        other = os.path.join(self.tmp, "other")
        os.makedirs(other)
        with open(os.path.join(db.ROOT, "tools.lock"), encoding="utf-8") as f:
            lines = [l for l in f if l.startswith("tool ") and " linux-x64 " in l]
        lines[0] = lines[0].replace(lines[0].split()[2], lines[0].split()[2] + "-other", 1)
        with open(os.path.join(other, "tools.lock"), "w", encoding="utf-8") as f:
            f.write("".join(lines))
        self.assertNotEqual(packs.tools_lock_key(other), packs.tools_lock_key(db.ROOT))
        for d in db.tool_dirs(other).values():
            os.makedirs(d)
        env, cmd = installed(self, other)
        self.assertEqual((cmd[1], cmd[3]), (packs.tools_dir(other), os.path.join(other, "tools.lock")))
        self.assertEqual(env["CLAYSONG_LLVM"], db.tool_dirs(other)["llvm"])
        with open(SCRIPT, encoding="utf-8") as f:
            self.assertIn("env = environment(quiet=True, tree=tree)", f.read())

    def test_toolchain_env(self):
        """tools.lock's linux-x64 tools as the variables longshot-builder reads with CLAYSONG_OWN_TOOLS=1 (build-driver's
        tools/mod.rs TOOLS)"""
        dirs = db.tool_dirs()
        for d in dirs.values():
            os.makedirs(d)
        env, cmd = installed(self)
        self.assertEqual(cmd[:6], ["install", packs.tools_dir(db.ROOT), "--lock", os.path.join(db.ROOT, "tools.lock"), "--system",
                                   "linux-x64"])
        # (but Rust, which is mise's here)
        self.assertEqual(cmd[cmd.index("--only") + 1:], ["ffmpeg", "glslang", "headers", "llvm", "llvm-ar", "sdl", "shaderc",
                                                         "sysroot"])
        chain = os.path.join(packs.tools_dir(db.ROOT), "toolchain")
        self.assertEqual(env, {"CLAYSONG_OWN_TOOLS": "1", "CLAYSONG_LLVM": dirs["llvm"], "CLAYSONG_SYSROOT": dirs["sysroot"],
                               "CLAYSONG_FFMPEG": dirs["ffmpeg"], "CLAYSONG_SDL2": dirs["sdl"],
                               "CLAYSONG_HEADERS": dirs["headers"], "CLAYSONG_SHADERC": os.path.join(chain, "shaderc"),
                               "CLAYSONG_GLSLANG": os.path.join(chain, "glslang", "bin", "glslangValidator" + packs.EXE)})
        with open(TOOLS_RS, encoding="utf-8") as f:
            rs = f.read()
        for name, var in db.TOOL_ENV["linux-x64"].items():
            self.assertIn('("linux-x64", "%s", "%s")' % (name, var), rs)

    def test_the_game(self):
        """The game: CLAYSONG_DEV_GAME, else dev_build.json's "game", else the newest .nup in ~/Games, two folders down"""
        games = os.path.join(self.tmp, "Games")
        os.makedirs(os.path.join(games, "the game [NUP]"))
        nup = os.path.join(games, "the game [NUP]", "game.nup")
        open(nup, "wb").close()
        with mock.patch.object(db, "game_roots", return_value=[games]):
            self.assertEqual(db.game_source({}), nup)
            dump = os.path.join(self.tmp, "dump")
            for d in ("romfs", "exefs"):
                os.makedirs(os.path.join(dump, d))
            self.assertEqual(db.game_source({"game": dump}), dump)
            os.environ["CLAYSONG_DEV_GAME"] = nup
            self.assertEqual(db.game_source({"game": dump}), nup)
            os.environ["CLAYSONG_DEV_GAME"] = self.tmp
            with self.assertRaises(SystemExit):
                db.game_source({})
            del os.environ["CLAYSONG_DEV_GAME"]
            os.remove(nup)
            with self.assertRaises(SystemExit):
                db.game_source({})

    def test_upscalers(self):
        with mock.patch.object(db, "config", return_value={}):
            self.assertEqual(db.upscalers({}), "none")
            self.assertEqual(db.upscalers({"CLAYSONG_NGX_SDK": "/sdk"}, fsr=True), "dlss,fsr4")
        with mock.patch.object(db, "config", return_value={"fsr": True}):
            self.assertEqual(db.upscalers({}), "fsr4")

    def test_ngx_and_shell(self):
        ngx, lib = db.ngx_sdk()
        self.assertEqual(ngx, os.path.join(common.dev_home(), "sdk", "ngx-linux"))   # (scripts/fetch.py dlss's default)
        self.assertEqual(lib, "libnvsdk_ngx.a")
        self.assertEqual(db.shell_line("A", "b c'd"), "export A='b c'\"'\"'d'")

    def test_vk_keeps_the_exported_jobs(self):
        """An exported CLAYSONG_JOBS goes through environment() to the build's environment (longshot-builder reads it there),
        while the queue's own CLAYSONG_JOB and CLAYSONG_JOB_* are dropped: a job that kept an outer job's CLAYSONG_JOB would
        take itself for that job"""
        ran = []

        class Queued(Exception):
            pass

        def queued(name, mode, cmd, env, cwd=None):
            ran.append((cmd, env))
            raise Queued

        os.environ.update(CLAYSONG_JOB="4242", CLAYSONG_JOB_NAME="outer", CLAYSONG_JOB_MODE="build", CLAYSONG_JOBS="14")
        with mock.patch.object(db, "own_dir", return_value=self.tmp), mock.patch.object(db, "not_on_ram"), \
                mock.patch.object(db, "config", return_value={}), mock.patch.object(db, "toolchain", return_value={}), \
                mock.patch.object(db, "queued", queued), self.assertRaises(Queued):
            db.cmd_vk(mock.Mock())
        cmd, env = ran[-1]
        self.assertEqual(env.get("CLAYSONG_JOBS"), "14")
        for name in ("CLAYSONG_JOB", "CLAYSONG_JOB_NAME", "CLAYSONG_JOB_MODE"):
            self.assertNotIn(name, env)
        # (longshot-builder's per-user cache: the development folder's, never the player's ~/.cache/longshot-builder)
        self.assertEqual(env.get("CLAYSONG_CACHE"), common.dev_path("builder-cache"))
        # (no data folder: the licences are a profile's, never the PC's)
        self.assertNotIn("CLAYSONG_DATA", env)

    def test_the_queue_only_when_usable_and_wanted(self):
        """dev.py's builds (longshot-builder's compile, dev.py builder's) are queue jobs only outside a job, unasked otherwise,
        and where the queue can be written: the Test Farm's (Beanstalk: CLAYSONG_BUILD, CLAYSONG_STORE, CLAYSONG_CACHE,
        CLAYSONG_BUILD_JSON=1, in a sandbox with no queue) always runs directly"""
        os.environ["CLAYSONG_QUEUE_DIR"] = os.path.join(self.tmp, "queue-tickets")
        self.assertIsNone(packs.why_direct(dict(os.environ)))
        farm = dict(os.environ, CLAYSONG_BUILD="/farm/longshot-builder", CLAYSONG_STORE="/farm/store",
                    CLAYSONG_CACHE="/farm/cache", CLAYSONG_BUILD_JSON="1")
        self.assertIn("Test Farm", packs.why_direct(farm))
        self.assertEqual(packs.why_direct(dict(os.environ, CLAYSONG_QUEUE="0")), "CLAYSONG_QUEUE=0")
        self.assertEqual(packs.why_direct(dict(os.environ, CLAYSONG_JOB="7")), "inside a job")
        with mock.patch.object(packs, "NO_QUEUE", True):
            self.assertEqual(packs.why_direct(dict(os.environ)), "--no-queue")
        with mock.patch.object(jobqueue, "writable", return_value=False):
            self.assertIn("can't be written", packs.why_direct(dict(os.environ)))
        # (the farm's build: directly, never a ticket; a developer's: a job)
        for environ, queued in ((farm, False), (dict(os.environ), True)):
            with mock.patch.object(jobqueue, "run", return_value=0) as run, \
                    mock.patch.object(packs.subprocess, "call", return_value=0) as call, \
                    contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(packs.build_job("lb", ["x"], environ, self.tmp, "d"), 0)
            self.assertEqual((run.called, call.called), (queued, not queued))
        # (a queue folder this process can't write: no exit, only False)
        os.environ["CLAYSONG_QUEUE_DIR"] = os.path.join(self.tmp, "a-file", "tickets")
        with open(os.path.join(self.tmp, "a-file"), "w"):
            pass
        self.assertFalse(jobqueue.writable())

    def test_vk_inside_a_job_never_queues_its_builder(self):
        """`dev.py vk` inside a job (grsp-v1, 2026-11-24): its build environment drops the job's markers, yet the `dev.py
        builder` it runs directly gets them back, so its longshot-builder compile and build run directly too. Before,
        that compile queued a ticket of its own behind a timed run waiting for the job around it: a deadlock"""
        os.environ.update(CLAYSONG_JOB="4242", CLAYSONG_JOB_NAME="grsp-v1", CLAYSONG_JOB_MODE="build",
                          CLAYSONG_QUEUE_DIR=os.path.join(self.tmp, "queue-tickets"))
        ran = []

        class Ran(Exception):
            pass

        def call(cmd, cwd=None, env=None, **k):
            ran.append(env)
            raise Ran

        with mock.patch.object(db, "own_dir", return_value=self.tmp), mock.patch.object(db, "not_on_ram"), \
                mock.patch.object(db, "config", return_value={}), mock.patch.object(db, "toolchain", return_value={}), \
                mock.patch.object(jobqueue, "write_ticket", side_effect=AssertionError("a ticket inside a job")), \
                mock.patch.object(jobqueue.subprocess, "call", call), contextlib.redirect_stderr(io.StringIO()), \
                self.assertRaises(Ran):
            db.cmd_vk(mock.Mock())
        self.assertEqual((ran[-1].get("CLAYSONG_JOB"), ran[-1].get("CLAYSONG_JOB_NAME")), ("4242", "grsp-v1"))
        # (that dev.py builder, in the environment it got: its own build environment drops them once more, its builds still
        # run directly, with them)
        with mock.patch.dict(os.environ, ran[-1], clear=True), mock.patch.object(db, "config", return_value={}), \
                mock.patch.object(db, "toolchain", return_value={}), mock.patch.object(db, "not_on_ram"):
            env = db.environment(quiet=True)
            for k in jobqueue.JOB_MARKERS:
                self.assertNotIn(k, env)
            self.assertEqual(packs.why_direct(env), "inside a job")
            self.assertEqual(env.get("CLAYSONG_JOB_NAME"), "grsp-v1")

    def test_a_job_above_with_no_marker_left(self):
        """dev.py's builds inside a job whose markers are gone (`env -i`, a caller's own environment) still run directly: a
        running job's ticket, any version's (as main's runner writes it), whose runner is above this process says so"""
        # (the processes above this one are this PC's: read as its own system reads them, the class's Linux aside)
        host = mock.patch.object(common, "WINDOWS", os.name == "nt")
        host.start()
        self.addCleanup(host.stop)
        qdir = os.path.join(self.tmp, "queue-tickets")
        os.environ["CLAYSONG_QUEUE_DIR"] = qdir
        self.assertIsNone(packs.why_direct(dict(os.environ)))
        parent = os.getppid()
        jobqueue.write_ticket(qdir, {"name": "grsp-v1", "pid": parent, "start": procs.proc_start(parent), "ns": procs.pidns(),
                                     "mode": "build", "gpu": None, "cpu": "heavy", "prio": "normal", "t": 0,
                                     "state": "active", "ready": True, "idle": False, "group": "", "cmd": "sh v.sh", "cwd": "/"})
        env = dict(os.environ)
        self.assertEqual(packs.why_direct(env), "inside a job")
        self.assertEqual((env["CLAYSONG_JOB"], env["CLAYSONG_JOB_NAME"]), (str(parent), "grsp-v1"))
        with mock.patch.object(jobqueue, "run", side_effect=AssertionError("queued inside a job")), \
                mock.patch.object(packs.subprocess, "call", return_value=0) as call, \
                contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(packs.build_job("lb", ["x"], dict(os.environ), self.tmp, "d"), 0)
        self.assertEqual(call.call_args.kwargs["env"]["CLAYSONG_JOB_NAME"], "grsp-v1")

    def test_a_work_folder_per_checkout(self):
        a, b = os.path.join(self.tmp, "one", "Claysong"), os.path.join(self.tmp, "two", "Claysong")
        self.assertNotEqual(common.work_dir(a), common.work_dir(b))
        self.assertEqual(os.path.dirname(common.work_dir(a)), os.path.join(common.dev_home(), "work"))
        self.assertTrue(os.path.basename(common.work_dir(a)).startswith("Claysong-"))
        self.assertEqual(os.path.dirname(common.work_dir(a, windows=True)), os.path.join(common.dev_home(), "work-windows"))


class Windows(OnSystem):
    windows = True

    def test_folders(self):
        local = os.path.join(self.tmp, "local")
        home = os.path.normpath(os.path.join(local, "claysong-dev"))
        self.assertEqual(common.dev_home(), home)
        self.assertEqual(packs.store(), os.path.join(home, "store"))
        self.assertEqual(jobqueue.state_dir(dict(jobqueue.DEFAULTS)), os.path.join(home, "queue"))
        self.assertEqual(common.config_file(db.CONFIG), os.path.join(home, "config", "dev_build.json"))
        # (the old places, in %LOCALAPPDATA%\Claysong beside the player's and %APPDATA%\Claysong, until migrated)
        os.makedirs(os.path.join(local, "Claysong", "dev", "bases"))
        os.makedirs(os.path.join(self.tmp, "roaming", "Claysong"))
        open(os.path.join(self.tmp, "roaming", "Claysong", db.CONFIG), "w").close()
        self.assertEqual(db.base_dir("0123456789abcdef"), os.path.join(local, "Claysong", "dev", "bases", "0123456789ab"))
        self.assertEqual(common.config_file(db.CONFIG), os.path.join(self.tmp, "roaming", "Claysong", "dev_build.json"))
        self.assertEqual(db.own_dir(), os.path.join(db.ROOT, "build-windows"))
        self.assertEqual(db.renderer_name(), "longshot_vk.dll")
        self.assertIn(os.path.expanduser(os.path.join("~", "Games", "Claysong")), db.game_roots())

    def test_cross_built_renderer_is_the_dll(self):
        # (RX_TARGET=windows on Linux: the renderer built is Windows', whatever the host)
        from unittest import mock
        with mock.patch.object(db.common, "WINDOWS", False), mock.patch.dict(os.environ, {"RX_TARGET": "windows"}):
            self.assertEqual(db.renderer_name(), "longshot_vk.dll")

    def test_build_windows_ignored(self):
        with open(os.path.join(ROOT, ".gitignore"), encoding="utf-8") as f:
            self.assertIn("build-windows/", f.read().split())

    def test_tools_lock_windows_lines(self):
        self.assertEqual(db.system(), "windows-x64")
        self.assertEqual(packs.tools_lock_key(db.ROOT), lock_key("windows-x64"))
        self.assertNotEqual(packs.tools_lock_key(db.ROOT), lock_key("linux-x64"))
        dirs = db.tool_dirs()
        with open(os.path.join(ROOT, "tools.lock"), encoding="utf-8") as f:
            names = [l.split()[1] for l in f if l.startswith("tool ") and l.split()[3] == "windows-x64"
                     and l.split()[6].startswith("tools/")]
        for name in names:   # (each line's dest is tools/<name> or toolchain/<name>: build-tools' lock.rs)
            self.assertEqual(dirs[name], os.path.join(packs.tools_dir(db.ROOT), "tools", name))
        # (every tool the Windows builder carries has its variable, as build-driver's tools/mod.rs names it)
        self.assertEqual(sorted(db.TOOL_ENV["windows-x64"]), sorted(names))
        with open(TOOLS_RS, encoding="utf-8") as f:
            rs = f.read()
        for name, var in db.TOOL_ENV["windows-x64"].items():
            self.assertIn('("windows-x64", "%s", "%s")' % (name, var), rs)

    def test_windows_toolchain_env(self):
        dirs = db.tool_dirs()
        for d in dirs.values():
            os.makedirs(d)
        env, cmd = installed(self)
        self.assertIn("windows-x64", cmd)
        self.assertEqual({k: env[k] for k in ("CLAYSONG_OWN_TOOLS", *db.TOOL_ENV["windows-x64"].values())},
                         {"CLAYSONG_OWN_TOOLS": "1", "CLAYSONG_MINGW": dirs["llvm-mingw"], "CLAYSONG_HEADERS": dirs["headers"],
                          "CLAYSONG_FFMPEG": dirs["ffmpeg"], "CLAYSONG_SDL_DIR": dirs["sdl"]})

    def test_ngx_and_shell(self):
        ngx, lib = db.ngx_sdk()
        self.assertEqual(ngx, os.path.join(common.dev_home(), "sdk", "ngx-windows"))
        with open(os.path.join(ROOT, "builder", "crates", "build-compile", "src", "packages.rs"), encoding="utf-8") as f:
            self.assertIn('"%s"' % lib, f.read())
        self.assertEqual(db.shell_line("A", r"C:\x y\it's"), r"$env:A = 'C:\x y\it''s'")

    def test_dll_exports(self):
        text = ("\nThe Data Directory\n\nExport Table:\n DLL name: longshot_vk.dll\n Ordinal base: 1\n"
                " Ordinal      RVA  Name\n       1 0x27cf70  mkwvk_close_asked\n       2 0x27cff0  mkwvk_init\n\n"
                "The Import Tables:\n  lookup 0x1 time 0x0 fwd 0x0 name 0x2 addr 0x3\n")
        self.assertEqual(db.dll_exports(text), {"mkwvk_close_asked", "mkwvk_init"})
        self.assertEqual(db.dll_exports(text.replace("mkwvk_init", "other")), {"mkwvk_close_asked", "other"})
        with open(os.path.join(ROOT, "host", "rx_backend.c"), encoding="utf-8") as f:
            host = f.read()
        for name in db.RENDERER_EXPORTS:
            self.assertIn('GetProcAddress(m, "%s")' % name, host)


class Both(unittest.TestCase):
    def test_packs_of_a_checkout(self):
        """A base's checkout runs its own `dev.py packs`"""
        d = os.path.join("some", "checkout")
        self.assertEqual(db.packs_cmd(d, "rt", "b", "r"),
                         [sys.executable, "-I", os.path.join(d, "scripts", "dev.py"), "packs", "rt", "b", "r"])

    def test_commands(self):
        """dev.py's build commands and the few options each takes, `dev.py builder [--tree T] -- ARGS`, and the `dev.py
        packs` command lines the Test Farm runs (Beanstalk: `packs base <dir> --game G --tree T [--seed S] [--upscaler U]`,
        `packs pack <dir> pr --tree T`, `packs rt <dir> <game> [pr]`)"""
        dev = load("dev_for_build_test", os.path.join(ROOT, "scripts", "dev.py"))
        p = dev.parser()
        for argv, func in ((["base"], db.cmd_base), (["base", "main"], db.cmd_base), (["rt"], db.cmd_rt),
                           (["rt", "--empty"], db.cmd_rt), (["builder"], db.cmd_builder), (["game", "--quick", "--fsr"], db.cmd_game),
                           (["vk"], db.cmd_vk), (["env"], db.cmd_env), (["bases"], db.cmd_bases)):
            self.assertIs(p.parse_args(argv).func, func, argv)
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            p.parse_args(["game", "--quick", "--timing"])   # (a -O1 build is never measured)
        a = p.parse_args(["packs", "base", "b", "--game", "g.nup", "--tree", "t", "--seed", "s", "--upscaler", "fsr4"])
        self.assertEqual((a.what, a.dir, a.game, a.tree, a.seed, a.upscaler), ("base", "b", "g.nup", "t", "s", "fsr4"))
        a = p.parse_args(["builder", "--tree", "t"])
        self.assertEqual((a.tree, a.takes_command), ("t", True))
        self.assertTrue(p.parse_args(["packs", "--no-queue", "rt", "b", "g"]).no_queue)
        self.assertFalse(p.parse_args(["packs", "rt", "b", "g"]).no_queue)
        for gone in (["pack"], ["packs", "run"], ["packs", "head", "--game", "g"]):
            with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                p.parse_args(gone)
        a = p.parse_args(["packs", "pack", "b", "pr", "--tree", "t"])
        self.assertEqual((a.what, a.dir, a.name, a.tree), ("pack", "b", "pr", "t"))
        for packs_given in ([], ["pr"]):
            a = p.parse_args(["packs", "rt", "b", "g"] + packs_given)
            self.assertEqual((a.what, a.dir, a.runtime, a.packs), ("rt", "b", "g", packs_given))
        self.assertEqual(p.parse_args(["packs", "warm", "b", "--run", "x {runtime}"]).run, ["x {runtime}"])
        for argv in (["base", "b", "--game", "g"], ["pack", "b", "pr"], ["rt", "b", "g"], ["warm", "b", "--run", "x"]):
            self.assertIs(p.parse_args(["packs"] + argv).func, packs.command, argv)

    def test_no_refusal(self):
        with open(SCRIPT, encoding="utf-8") as f:
            self.assertNotIn("Linux only", f.read())

    def test_base_lock(self):
        d = tempfile.mkdtemp(prefix="dev_build_lock_")
        self.addCleanup(shutil.rmtree, d, True)
        with db.base_lock(os.path.join(d, "bases", "abc")) as l:
            self.assertTrue(l.path.endswith(os.path.join("bases", "abc.lock")))
        with db.base_lock(os.path.join(d, "bases", "abc") + os.sep):   # (again, after it was let go)
            pass

    def test_vk_is_the_renderer_alone(self):
        """`dev.py vk`: longshot-builder's compile of the renderer alone (--only renderer), through `dev.py builder`, in the
        queue's light mode"""
        ran = []

        class Queued(Exception):
            pass

        def queued(name, mode, cmd, env, cwd=None):
            ran.append((mode, cmd, env))
            raise Queued

        d = tempfile.mkdtemp(prefix="dev_build_vk_")
        self.addCleanup(shutil.rmtree, d, True)
        with mock.patch.object(db, "own_dir", return_value=d), mock.patch.object(db, "not_on_ram"), \
                mock.patch.object(db, "queued", queued), mock.patch.object(db, "config", return_value={}), \
                mock.patch.object(db, "environment", return_value={}), self.assertRaises(Queued):
            db.cmd_vk(mock.Mock())
        mode, cmd, env = ran[-1]
        self.assertEqual(mode, "light")
        self.assertEqual(cmd[:6], [sys.executable, "-I", os.path.join(db.ROOT, "scripts", "dev.py"), "builder", "--", "dev"])
        self.assertEqual(cmd[6], "compile")
        self.assertEqual(cmd[cmd.index("--only") + 1], "renderer")
        self.assertEqual(env.get("RX_RELEASE"), "1")


class Tools(unittest.TestCase):
    """`dev.py tools` (`mise run tools`): the checkout's tools/ and .tools/ made links to the PC's shared tools-store, an
    earlier symlink replaced, a folder of the checkout's own left as it is"""

    @unittest.skipIf(os.name == "nt", "symbolic links: a junction on Windows")
    def test_links(self):
        with tempfile.TemporaryDirectory() as d:
            root, store = os.path.join(d, "tree"), os.path.join(d, "store", "key")
            for n in db.TOOL_LINKS:
                os.makedirs(os.path.join(store, n))
            os.makedirs(os.path.join(root, "tools"))   # (an older `mise run tools`'s own folder)
            os.symlink(d, os.path.join(root, ".tools"))   # (an earlier symlink, elsewhere)
            out = io.StringIO()
            with mock.patch.object(db, "ROOT", root), mock.patch.object(db, "toolchain", lambda tree: {}), \
                    mock.patch.object(db.packs, "tools_dir", lambda tree: store), contextlib.redirect_stderr(out), \
                    contextlib.redirect_stdout(out):
                self.assertEqual(db.cmd_tools(None), 0)
            self.assertTrue(os.path.isdir(os.path.join(root, "tools")) and not os.path.islink(os.path.join(root, "tools")))
            self.assertIn("delete it to share", out.getvalue())
            self.assertEqual(os.readlink(os.path.join(root, ".tools")), os.path.join(store, ".tools"))
            shutil.rmtree(os.path.join(root, "tools"))
            with mock.patch.object(db, "ROOT", root), mock.patch.object(db, "toolchain", lambda tree: {}), \
                    mock.patch.object(db.packs, "tools_dir", lambda tree: store), contextlib.redirect_stderr(io.StringIO()), \
                    contextlib.redirect_stdout(io.StringIO()):
                db.cmd_tools(None)
            self.assertEqual(os.readlink(os.path.join(root, "tools")), os.path.join(store, "tools"))


if __name__ == "__main__":
    unittest.main()
