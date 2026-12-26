"""scripts/longshot_ctl.py, the control bridge's command line, and scripts/claysong_bridge.py, its client library, against a tiny fake game: a Python stand-in for the executable
that serves the bridge's protocol on $HOS_CONTROL (docs/dev/reference/control-bridge.md) and writes down each request. The commands' requests
and plain output, --json, exit codes (an error reply, a timeout, no game), watch, launch (which starts the stand-in as a
game folder's claysong and waits for its socket), the mem commands, and complete the game status/watch snapshots.
Linux uses a Unix socket; Windows uses the named pipe.

python -I -B tests/test_claysong_ctl.py [--source-root OTHER_CHECKOUT]
"""
import argparse
import importlib.util
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CTL = Path(os.environ.get("CLAYSONG_CTL_SOURCE", ROOT / "scripts" / "longshot_ctl.py"))


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


def client_module():
    """The client library beside the command line under test"""
    return load("claysong_bridge", CTL.with_name("claysong_bridge.py"))


def cli_module():
    return load("longshot_ctl", CTL)

# (the stand-in builder: `game <program> ...` runs the program, as a base's; `mod <command> ... --socket S`, the bridge's
# commands, records its argv in FAKE_BUILDER_LOG's folder and answers as the builder's --output json does: the request
# given back, or with raw '{"cmd": "fail", "code": C}' an error of code C)
FAKE_BUILDER = r'''
import json, os, sys
if sys.argv[1] == "game":
    os.execv(sys.argv[2], sys.argv[2:])
assert sys.argv[1:4] == ["mod", "--output", "json"], sys.argv
with open(os.path.join(os.path.dirname(os.environ["FAKE_LOG"]), "builder-argv.json"), "w") as f:
    json.dump(sys.argv[1:], f)
cmd = sys.argv[4]
if cmd == "raw" and json.loads(sys.argv[5]).get("cmd") == "fail":
    code = json.loads(sys.argv[5])["code"]
    print(json.dumps({"ok": False, "command": cmd, "error": {"code": code, "text": "it failed"}, "notes": []}))
    sys.exit(1)
print(json.dumps({"ok": True, "command": cmd, "result": {"argv": sys.argv[4:]}, "notes": ["said " + cmd]}))
'''

FAKE = r'''
import json, os, socket, struct, sys, threading, time, zlib
path = os.environ["HOS_CONTROL"]
log = open(os.environ["FAKE_LOG"], "a", buffering=1)
console = None
if os.name == "nt":   # (whether this stand-in has a console, and whether that console is a window on the desktop)
    import ctypes
    window = ctypes.windll.kernel32.GetConsoleWindow()
    console = [bool(ctypes.windll.kernel32.GetConsoleCP()), bool(window and ctypes.windll.user32.IsWindowVisible(window))]
log.write(json.dumps({"cmd": "_start", "control": path, "xdg": os.environ.get("XDG_DATA_HOME"),
                      "argv": sys.argv[1:], "cwd": os.getcwd(), "headless": os.environ.get("HOS_HEADLESS"),
                      "audio": os.environ.get("HOS_AUDIO"), "env_file": os.environ.get("HOS_ENV_FILE"),
                      "console": console}) + "\n")
print("fake: started", flush=True)
started = time.monotonic()
options = {"text_speed": 3, "fps_counter": 0}


def png(path):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xffffffff)
    data = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 2, 1, 8, 2, 0, 0, 0))
    data += chunk(b"IDAT", zlib.compress(b"\0\xff\0\0\0\xff\0")) + chunk(b"IEND", b"")
    os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
    with open(path, "wb") as out:
        out.write(data)

if os.environ.get("FAKE_EXIT"):
    sys.exit(int(os.environ["FAKE_EXIT"]))
if os.environ.get("FAKE_NO_BRIDGE"):
    time.sleep(120)
    sys.exit(0)
frame = [100]
game_state = [{"t": 6.567, "frame": 94, "map": "ForestFolkForest_Child", "pos": [-20.1, 0.0, 6.8],
               "facing": 108.6, "camera": 45.0, "event": False, "loading": False, "age": "child",
               "life": 12, "max_life": 16, "rupees": 7, "prompt": "Open", "music": "Test_\u001b[2J\"\\\u0080"}]
if os.name == "nt":   # a named pipe, through ctypes: one synchronous handle a connection, read then write, never both at once
    import ctypes
    from ctypes import wintypes
    k = ctypes.WinDLL("kernel32", use_last_error=True)
    k.CreateNamedPipeW.restype = wintypes.HANDLE
    k.CreateNamedPipeW.argtypes = [wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD, wintypes.DWORD, wintypes.DWORD,
                                   wintypes.DWORD, wintypes.DWORD, wintypes.LPVOID]
    for f in (k.ConnectNamedPipe, k.ReadFile, k.WriteFile, k.FlushFileBuffers, k.CloseHandle):
        f.restype = wintypes.BOOL
    name = path if path.startswith("\\\\.\\pipe\\") else "\\\\.\\pipe\\" + path
    class Conn:
        def __init__(self, h):
            self.h, self.buf = h, b""
        def __iter__(self):
            while True:
                while b"\n" not in self.buf:
                    chunk, n = ctypes.create_string_buffer(65536), wintypes.DWORD(0)
                    if not k.ReadFile(self.h, chunk, 65536, ctypes.byref(n), None) or not n.value:
                        return
                    self.buf += chunk.raw[:n.value]
                line, self.buf = self.buf.split(b"\n", 1)
                yield line
        def write(self, data):
            n = wintypes.DWORD(0)
            k.WriteFile(self.h, data, len(data), ctypes.byref(n), None)
        def flush_and_exit(self):
            k.FlushFileBuffers(self.h)   # (the reply read before the process and its pipe go)
            os._exit(0)
        def flush_and_relaunch(self):   # (as the builder: the game again behind the same process, its pipe made again)
            k.FlushFileBuffers(self.h)
            k.CloseHandle(self.h)
            global started
            started = time.monotonic()
            log.write(json.dumps({"cmd": "_start", "control": path, "argv": sys.argv[1:]}) + "\n")
    def accept():
        h = k.CreateNamedPipeW(name, 3, 0, 255, 65536, 65536, 0, None)   # (duplex, byte mode, waiting)
        if not k.ConnectNamedPipe(h, None) and ctypes.get_last_error() != 535:   # ERROR_PIPE_CONNECTED
            k.CloseHandle(h)
            return None
        return Conn(h)
else:
    srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    srv.bind(path)
    srv.listen(4)
    class Conn:
        def __init__(self, c):
            self.f = c.makefile("rwb", buffering=0)
        def __iter__(self):
            return iter(self.f)
        def write(self, data):
            self.f.write(data)
        def flush_and_exit(self):
            os.unlink(path)
            os._exit(0)
        def flush_and_relaunch(self):   # (as the builder: the socket let go of, then the game again, the same pid)
            srv.close()
            os.unlink(path)
            os.execv(sys.executable, [sys.executable, "-I"] + sys.argv)
    def accept():
        return Conn(srv.accept()[0])
def ticker():
    while True:
        time.sleep(0.01)
        frame[0] += 1
threading.Thread(target=ticker, daemon=True).start()
def serve(f):
    for raw in f:
        req = json.loads(raw)
        log.write(json.dumps(req) + "\n")
        rid, cmd = req.get("id"), req.get("cmd")
        r = {"id": rid, "ok": True, "frame": frame[0]}
        if cmd == "status":
            r.update(protocol=1, fps=59.9, state="play", draws=2400.0, window={"width": 1280, "height": 720}, version="fake",
                     map="ForestFolkForest_Child", game=game_state[0], uptime=round(time.monotonic() - started, 3),
                     mods_off=os.environ.get("HOS_SYSTEM_MODS_OFF"))   # (test-only: the switch the session started it with)
            if os.environ.get("FAKE_SESSION"):
                age = time.monotonic() - started
                present = age >= float(os.environ.get("FAKE_PRESENT_AFTER", "0"))
                quiet = age >= float(os.environ.get("FAKE_PLAY_AFTER", "0"))
                r.update(frame=frame[0] if present else 0, stalled=False, state="play" if present else "boot",
                         game=dict(game_state[0], event=not quiet, loading=not quiet) if game_state[0] is not None else None)
        elif cmd == "fixture_game":   # test-only: change what the fake bridge reports, without restarting launch
            game_state[0] = req["game"]
        elif cmd == "teleport":
            if req.get("to") is None:
                r.update(destinations=[{"index": 0, "child": "ForestFolkForest_Child", "adult": "ForestFolkForest_Adult"},
                                       {"index": 1, "child": None, "adult": "DesertClanFortress_Adult"}])
            elif req.get("to") == "refuse":
                r = {"id": rid, "ok": False, "frame": frame[0], "error": "refused",
                     "message": "the game refused the teleport: a map is loading"}
            else:
                r.update(teleport=1, child=None, adult="DesertClanFortress_Adult")
                r.update(sent=None if req.get("wait") is False else True)
                if r["sent"]:
                    r.update(map="DesertClanFortress_Adult", accepted=req.get("to") != "desertclanfortress_adult")
        elif cmd == "age":   # (Hero is the child here: to the child is nothing to do)
            if req.get("to") == "child":
                r.update(age="child", sent=False)
            else:
                r.update(age="adult", sent=None if req.get("wait") is False else True)
                if r["sent"]:
                    r.update(map="ForestFolkForest_Adult", accepted=True)
        elif cmd in ("press", "stick", "sequence"):
            steps = req.get("steps") or [{"at": req.get("at", 0), "frames": req.get("frames", 8)}]
            r.update(start=frame[0] + min(s.get("at", 0) for s in steps),
                     end=frame[0] + max(s.get("at", 0) + s.get("frames", 8) for s in steps))
            print("fake: input %s completed" % cmd, flush=True)
        elif cmd == "shot":
            # (as the confined game: a staged shot goes to its user folder's temp/, the one place of these it writes
            # (host/control.c cmd_shot); a path the client names elsewhere cannot be opened. FAKE_SHOT_SYMLINK: a symlink
            # left there instead; FAKE_SHOT_ELSEWHERE: an answer naming another file, as a taken-over game might)
            temp = os.path.join(os.path.dirname(os.environ["FAKE_LOG"]), "user", "temp")
            stage = req.get("stage")
            dest = os.path.join(temp, stage) if stage else req.get("path") or os.path.join(temp, "shot.png")
            if stage and os.environ.get("FAKE_SHOT_ELSEWHERE"):
                r.update(present=frame[0] + 1, path=os.environ["FAKE_SHOT_ELSEWHERE"], width=2, height=1)
                f.write((json.dumps(r) + "\n").encode())
                continue
            os.makedirs(temp, exist_ok=True)
            if os.path.dirname(os.path.abspath(dest)) != temp:
                r = {"id": rid, "ok": False, "frame": frame[0], "error": "write_failed",
                     "message": "the PNG could not be written to %s" % dest}
                f.write((json.dumps(r) + "\n").encode())
                continue
            if os.environ.get("FAKE_SHOT_SYMLINK"):
                os.symlink(os.environ["FAKE_SHOT_SYMLINK"], dest)
                r.update(present=frame[0] + 1, path=dest, width=2, height=1)
                f.write((json.dumps(r) + "\n").encode())
                continue
            png(dest)
            r.update(present=frame[0] + 1, path=dest, width=2, height=1)
            # (gpu/vk/vk_replay.cpp, shot publication: exact success-line format)
            print("vk: present %d written to %s (the control bridge)" % (r["present"], dest), flush=True)
        elif cmd == "wait":
            if req.get("event") == "loading_end" and req.get("timeout", 60) <= 1:
                r = {"id": rid, "ok": False, "frame": frame[0], "error": "timeout", "message": "not met in time"}
            else:
                r.update(state="play", waited=3)
                if req.get("event") == "map":
                    r.update(map=req.get("map") or "OverworldField_Child")
        elif cmd == "option_set":
            if req["name"] == "nope":
                r = {"id": rid, "ok": False, "frame": frame[0], "error": "not_found", "message": "no setting nope"}
            else:
                before = options.get(req["name"], 0)
                options[req["name"]] = req["value"]
                r.update(was=before, option={"key": req["name"], "value": req["value"], "text": "On"})
        elif cmd == "option_get":
            rows = [{"key": k, "value": v, "text": "Instant" if k == "text_speed" else "On" if v else "Off"}
                    for k, v in options.items()]
            r.update(option=next(o for o in rows if o["key"] == req["name"])) if req.get("name") else r.update(options=rows)
        elif cmd == "mem_read":
            data = bytes(range(req["size"]))
            r.update(format=req.get("format", "hex"), addr=req["addr"], size=req["size"], data=data.hex())
        elif cmd == "mem_write":
            r.update(wrote=len(bytes.fromhex(req["hex"])), addr=req["addr"])
        elif cmd == "subscribe":
            if ("flags" in req or "changes" in req) and "game" not in req.get("events", []):
                f.write((json.dumps(dict(r, ok=False, error="bad_request", message="flags and changes need events:[game]")) + "\n").encode())
                continue
            f.write((json.dumps({"id": rid, "ok": True, "frame": frame[0], "events": req.get("events")}) + "\n").encode())
            for i in range(5):
                if "game" in req.get("events", []):
                    g = dict(game_state[0])
                    g["frame"] = 94 + i * req.get("every", 60)
                    if "flags" in req:
                        g["flags"] = {name: {"Test.Flag": 1, "0x00000110": 1}.get(name) for name in req["flags"]}
                    if req.get("changes"):
                        g["changed"] = {} if not i else {"0x12345678": i}
                    event = {"event": "game", "sub": rid, "frame": frame[0] + i * req.get("every", 60), "game": g}
                else:
                    event = {"event": "present", "sub": rid, "frame": frame[0] + i, "fps": 60.0, "state": "play"}
                f.write((json.dumps(event) + "\n").encode())
            continue
        elif cmd == "quit":
            print("control: quit asked by a client", flush=True)   # (host/control.c, cmd_quit)
            f.write((json.dumps(dict(r, quitting=True)) + "\n").encode())
            if not os.environ.get("FAKE_REFUSE_QUIT"):
                f.flush_and_exit()
            continue
        elif cmd == "relaunch":
            f.write((json.dumps(dict(r, relaunching=True)) + "\n").encode())
            time.sleep(0.2)   # (the client has the reply before the stand-in goes, as the game's flush sees to)
            if os.environ.get("FAKE_RELAUNCH_EXIT"):   # (a restart not taken: the game only exits, as hos_close.c logs)
                f.flush_and_exit()
            f.flush_and_relaunch()
            return
        elif cmd == "release":
            r.update(released=2)
        elif cmd == "saves":
            root = os.environ.get("FAKE_SAVES", "")
            r.update(path=root, account=True, option=True, slots=[
                {"slot": "03", "mtime": 1700000100, "newest": True,
                 "files": [{"name": "progress.sav", "size": 120724, "mtime": 1700000100},
                           {"name": "caption.sav", "size": 1500, "mtime": 1700000100}],
                 "caption": {"scene": "ForestFolkForest", "map": "ForestFolkForest/ForestFolkForest_Child",
                             "thumbnail": {"format": "jpeg", "offset": 1396, "size": 4}}},
                {"slot": "00", "mtime": 1700000000, "newest": False,
                 "files": [{"name": "progress.sav", "size": 120572, "mtime": 1700000000}]}])
        else:
            r = {"id": rid, "ok": False, "frame": frame[0], "error": "unknown_cmd", "message": "no command"}
        # (an event first: the client has to skip it)
        f.write(b'{"event":"present","sub":0,"frame":1,"fps":60,"state":"play"}\n')
        f.write((json.dumps(r) + "\n").encode())
while True:
    c = accept()
    if c:
        threading.Thread(target=serve, args=(c,), daemon=True).start()
'''


def ctl(*args, env=None, check=None):
    r = subprocess.run([sys.executable, "-I", str(CTL)] + list(args), capture_output=True, text=True, env=env, timeout=60)
    if check is not None and r.returncode != check:
        raise AssertionError("exit %d (wanted %d): %s %s" % (r.returncode, check, r.stdout, r.stderr))
    return r


WINDOWS = os.name == "nt"


@unittest.skipIf(WINDOWS, "a named pipe has no folder: the game writes the asked path itself")
class GamescopeAndFaults(unittest.TestCase):
    """A windowed run of the real game in a shared job goes under gamescope's headless backend; a fake game or a measured
    run never; no gamescope, or one that shows nothing, runs windowed; a fault in the log ends the start's wait"""

    def real_game(self, d):
        """A stand-in for a built game folder's executable: named longshot-game, an ELF header (never run)"""
        exe = Path(d) / "game" / "longshot-game"
        exe.parent.mkdir()
        exe.write_bytes(b"\x7fELF" + bytes(60))
        return [str(exe), "--romfs", "romfs"]

    def test_a_real_game_is_wrapped_in_a_shared_job(self):
        b = client_module()
        if b.WINDOWS:
            self.skipTest("no gamescope on Windows")
        have = lambda name: "/usr/bin/" + name  # noqa: E731
        shared = {"CLAYSONG_JOB_MODE": "shared"}
        with tempfile.TemporaryDirectory() as d:
            game = self.real_game(d)
            p, note = b.gamescope_plan(False, game, shared, have)
            self.assertEqual(p[:3], ["/usr/bin/gamescope", "--backend", "headless"])
            self.assertEqual((p[-1], note), ("--", None))
            self.assertEqual(b.gamescope_plan(True, game, shared, have), ([], None), "headless needs none")
            for mode in ("timing", "timing-cpu", "profile"):
                self.assertEqual(b.gamescope_plan(False, game, {"CLAYSONG_JOB_MODE": mode, "CLAYSONG_GAMESCOPE": "1"},
                                                  have), ([], None), "never for a measured run")
            self.assertEqual(b.gamescope_plan(False, game, {}, have), ([], None), "outside a shared job only when asked")
            self.assertTrue(b.gamescope_plan(False, game, {"CLAYSONG_GAMESCOPE": "1"}, have)[0])
            self.assertEqual(b.gamescope_plan(False, game, dict(shared, CLAYSONG_GAMESCOPE="0"), have), ([], None))
            p, _ = b.gamescope_plan(False, game, dict(shared, CLAYSONG_GAMESCOPE_SIZE="1280x720"), have)
            self.assertIn("1280", p)

    def test_a_fake_game_is_never_wrapped(self):
        b = client_module()
        have = lambda name: "/usr/bin/" + name  # noqa: E731
        asked = {"CLAYSONG_JOB_MODE": "shared", "CLAYSONG_GAMESCOPE": "1"}
        with tempfile.TemporaryDirectory() as d:
            script = Path(d) / "longshot-game"   # (named as the game, but a script)
            script.write_text("#!/bin/sh\n")
            for command in ([sys.executable, "-I", "fake.py"], [str(script)], [str(Path(d) / "none" / "longshot-game")], []):
                self.assertEqual(b.gamescope_plan(False, command, asked, have), ([], None), command)

    def test_no_gamescope_runs_windowed_with_one_note(self):
        b = client_module()
        if b.WINDOWS:
            self.skipTest("no gamescope on Windows")
        with tempfile.TemporaryDirectory() as d:
            p, note = b.gamescope_plan(False, self.real_game(d), {"CLAYSONG_JOB_MODE": "shared"}, lambda name: None)
        self.assertEqual(p, [])
        self.assertIn("not installed", note)

    def test_gamescope_that_shows_nothing_falls_back(self):
        from unittest import mock
        b = client_module()
        session = mock.Mock(folder=Path("/nonexistent"))
        session.info.return_value = {"socket": "unused", "log": None}
        process = mock.Mock()
        process.poll.return_value = 1   # (gamescope exited before any present)
        with self.assertRaisesRegex(b.DisplayFailed, "gamescope exited 1"):
            b.wait_ready(session, "play", 5, process, present_timeout=5)
        process.poll.return_value = None   # (alive, no present: its own wait ends first)
        with mock.patch.object(b.time, "monotonic", side_effect=[0, 2]), mock.patch.object(b, "Bridge") as bridge:
            with self.assertRaisesRegex(b.DisplayFailed, "no present"):
                b.wait_ready(session, "play", 5, process, present_timeout=1)
        bridge.assert_not_called()
        process.poll.return_value = 1   # (bare, the same exit is the game's)
        with self.assertRaisesRegex(b.Failed, "game exited 1") as caught:
            b.wait_ready(session, "play", 5, process)
        self.assertNotIsInstance(caught.exception, b.DisplayFailed)
        self.assertEqual(b.gamescope_present_timeout({}, 30), 30)
        self.assertEqual(b.gamescope_present_timeout({"CLAYSONG_GAMESCOPE_TIMEOUT": "10"}, 30), 10)

    def test_the_windowed_fallback_runs_in_the_callers_environment(self):
        # (gamescope_env's SDL on X11 and no desktop Wayland are gamescope's only: a run relaunched windowed kept them
        #  and SDL failed "x11 not available")
        from unittest import mock
        b = client_module()
        caller = {"WAYLAND_DISPLAY": "wayland-1", "SDL_VIDEO_DRIVER": "wayland", "KEEP": "1"}
        under = b.gamescope_env(caller)
        self.assertNotIn("WAYLAND_DISPLAY", under)
        self.assertEqual((under["SDL_VIDEO_DRIVER"], under["SDL_VIDEODRIVER"], under["KEEP"]), ("x11", "x11", "1"))
        self.assertEqual(caller["SDL_VIDEO_DRIVER"], "wayland", "the caller's is left as it is")
        with tempfile.TemporaryDirectory() as d:
            run = Path(d)
            (run / "manifest.lock").write_bytes(b"\0")
            b.write_json(b.Session(run).manifest, {"schema_version": 1, "command": ["claysong"], "cwd": d,
                                                   "environment": {"HOS_X": "1"}, "log": str(run / "log.txt"),
                                                   "socket": "unused", "ready": "play", "ready_timeout": 5})
            envs = []

            def popen(argv, **kw):
                envs.append((argv[0], kw["env"]))
                return mock.Mock(pid=os.getpid(), **{"poll.return_value": 0, "wait.return_value": 0})

            ready = mock.Mock(side_effect=[b.DisplayFailed("no present under gamescope within 1 s", 3), {"ok": True}])
            with mock.patch.dict(b.os.environ, caller, clear=True), \
                    mock.patch.object(b, "gamescope_plan", return_value=(["/usr/bin/gamescope", "--"], None)), \
                    mock.patch.object(b.subprocess, "Popen", side_effect=popen), \
                    mock.patch.object(b, "wait_ready", ready), mock.patch.object(b, "terminate_child"):
                self.assertEqual(b.supervise(run), 0)
        self.assertEqual([a for a, _ in envs], ["/usr/bin/gamescope", "claysong"])
        self.assertEqual(envs[0][1]["SDL_VIDEO_DRIVER"], "x11")
        self.assertEqual(envs[1][1], dict(caller, HOS_X="1"), "the fallback: the caller's environment, as it came")

    def test_log_fault(self):
        b = client_module()
        with tempfile.TemporaryDirectory() as d:
            log = os.path.join(d, "log.txt")
            Path(log).write_bytes(b"boot\nvk: up\n")
            self.assertEqual(b.log_fault(log), (None, 12))
            Path(log).write_bytes(b"boot\nvk: up\n[hos 3] FATAL: guest fault at 0x10\n[hos 3] FATAL: half")
            line, at = b.log_fault(log, 12)
            self.assertIn("FATAL: guest fault", line)
            self.assertEqual(b.log_fault(log + ".none"), (None, 0))


class ShotStaging(unittest.TestCase):
    """A confined game writes only its own folders (never the control socket's): a shot is staged in the game's user
    folder's temp/ under the client's name and moved by the client, through no symlink the game could leave, and a path
    the game names elsewhere is neither read nor removed"""

    def test_a_staged_shot_is_moved_and_a_symlink_is_not_followed(self):
        m = client_module()
        # (Windows: a pipe, no folder; a request with a path stages under such a name)
        stage_name = lambda sock: m.shot_stage(sock) or "shot-%s.png" % ("5a" * 16)  # noqa: E731
        with tempfile.TemporaryDirectory(prefix="shot-stage-") as tmp:
            control, run, temp = os.path.join(tmp, "control"), os.path.join(tmp, "run"), os.path.join(tmp, "user", "temp")
            os.mkdir(control)
            os.makedirs(temp)
            name = stage_name(os.path.join(control, "control.sock"))
            self.assertRegex(name, r"^shot-[0-9a-f]{32}\.png$")
            stage = os.path.join(temp, name)
            self.assertTrue(m.staged_at(stage, name))
            for bad in (os.path.join(control, name), os.path.join(temp, "other.png"), os.path.join(temp, "..", "temp", name),
                        "temp/" + name, os.path.join(tmp, "secret")):
                self.assertFalse(m.staged_at(bad, name), bad)
            with open(stage, "wb") as f:
                f.write(b"\x89PNG picture")
            want = os.path.join(run, "shots", "a.png")
            self.assertTrue(m.take_shot(stage, want))
            self.assertEqual(Path(want).read_bytes(), b"\x89PNG picture")
            self.assertFalse(os.path.exists(stage))
            secret = os.path.join(tmp, "secret")
            Path(secret).write_bytes(b"not the game's")
            stage = os.path.join(temp, stage_name(os.path.join(control, "control.sock")))
            try:
                os.symlink(secret, stage)
            except OSError as e:   # (Windows without the right to make links: then no game can leave one either)
                self.skipTest("no symlink can be made here: %s" % e)
            other = os.path.join(run, "shots", "b.png")
            self.assertFalse(m.take_shot(stage, other), "a symlink the game left is not read through")
            self.assertFalse(os.path.exists(other))
            self.assertFalse(os.path.lexists(stage))
            self.assertFalse(m.take_shot(os.path.join(control, "none.png"), other), "nothing written: nothing taken")

    def test_a_confined_game_writes_the_shot_a_session_asks_for(self):
        # (the fake game writes a shot only in its user folder's temp/, as the sandbox lets it: without the staging the
        # session's run/shots/ shot fails, as it would in a confined run)
        m = client_module()
        # (/tmp: a socket's path is at most 108 bytes, and a queue's TMPDIR can be longer)
        with tempfile.TemporaryDirectory(prefix="shc-", dir="/tmp" if os.path.isdir("/tmp") else None) as tmp:
            fake = os.path.join(tmp, "fake.py")
            Path(fake).write_text(FAKE, encoding="utf-8")
            control = os.path.join(tmp, "control")
            os.mkdir(control)
            sock = os.path.join(control, "control.sock")
            env = dict(os.environ, HOS_CONTROL=sock, FAKE_LOG=os.path.join(tmp, "requests.jsonl"))
            proc = subprocess.Popen([sys.executable, "-I", fake], env=env)
            try:
                for _ in range(200):
                    if os.path.exists(sock):
                        break
                    time.sleep(0.05)
                b = m.Bridge(sock, 10)
                want = os.path.join(tmp, "run", "shots", "s.png")
                r = b.request("shot", path=want)
                self.assertTrue(r["ok"], r)
                self.assertEqual(r["path"], want)
                self.assertEqual(Path(want).read_bytes()[:8], b"\x89PNG\r\n\x1a\n")
                self.assertEqual(os.listdir(control), [] if WINDOWS else ["control.sock"], "nothing written beside the socket")
                self.assertEqual(os.listdir(os.path.join(tmp, "user", "temp")), [], "nothing staged is left")
                b.close()
            finally:
                proc.kill()
                proc.wait()


    def test_a_shot_the_game_names_outside_its_temp_is_refused(self):
        m = client_module()
        with tempfile.TemporaryDirectory(prefix="shx-", dir="/tmp" if os.path.isdir("/tmp") else None) as tmp:
            fake = os.path.join(tmp, "fake.py")
            Path(fake).write_text(FAKE, encoding="utf-8")
            sock = os.path.join(tmp, "control.sock")
            victim = os.path.join(tmp, "victim.txt")
            Path(victim).write_bytes(b"the user's own")
            env = dict(os.environ, HOS_CONTROL=sock, FAKE_LOG=os.path.join(tmp, "requests.jsonl"), FAKE_SHOT_ELSEWHERE=victim)
            proc = subprocess.Popen([sys.executable, "-I", fake], env=env)
            try:
                for _ in range(200):
                    if os.path.exists(sock):
                        break
                    time.sleep(0.05)
                b = m.Bridge(sock, 10)
                want = os.path.join(tmp, "s.png")
                r = b.request("shot", path=want)
                self.assertFalse(r["ok"], r)
                self.assertEqual(r["error"], "shot_refused")
                self.assertFalse(os.path.exists(want))
                self.assertEqual(Path(victim).read_bytes(), b"the user's own", "neither read into the shot nor removed")
                b.close()
            finally:
                proc.kill()
                proc.wait()

class GamePaths(unittest.TestCase):
    def test_builder_and_development_layouts(self):
        m = client_module()
        with tempfile.TemporaryDirectory() as tmp:
            game = Path(tmp)
            name = "longshot-game.exe" if WINDOWS else "longshot-game"
            self.assertEqual(m.GAME_EXE, name)
            (game / name).touch()
            self.assertEqual(m.game_exe(tmp), str(game / name))
            (game / "bin").mkdir()
            (game / "bin" / name).touch()
            (game / name).unlink()
            self.assertEqual(m.game_exe(tmp), str(game / name), "never an old builder's bin/")
            self.assertEqual(m.game_exe(tmp, str(game / "custom")), str(game / "custom"))

    def test_the_game_starts_through_its_builder(self):
        m = client_module()
        with tempfile.TemporaryDirectory() as tmp:
            version = Path(tmp) / "v1"
            game = version / "builds" / "default"
            game.mkdir(parents=True)
            exe = str(game / m.GAME_EXE)
            env = {"PATH": ""}
            with self.assertRaises(m.Failed):
                m.builder_for(str(game), env)
            old = version / ("Longshot.exe" if WINDOWS else "Claysong.x86_64")
            old.touch()
            self.assertEqual(m.builder_for(str(game), env), str(old), "an older install's name, two folders up")
            new = version / ("Longshot.exe" if WINDOWS else "Claysong")
            new.touch()
            self.assertEqual(m.builder_for(str(game), env), str(new))
            beside = game / ("longshot-builder.exe" if WINDOWS else "longshot-builder")
            beside.touch()
            self.assertEqual(m.game_command(str(game), exe, ["--x"], env), [str(beside), "game", exe, "--x"])
            (game / "dev_packs.json").write_text(json.dumps({"builder": str(new)}))
            self.assertEqual(m.builder_for(str(game), env), str(new), "a runtime's base's builder")
            self.assertEqual(m.builder_for(str(game), dict(env, CLAYSONG_BUILD=str(old))), str(old))
            self.assertEqual(m.game_command(str(game), "/x/fake.py", ["--x"], env), ["/x/fake.py", "--x"], "a stand-in as it is")
            self.assertEqual(m.game_program([str(new), "game", "--wait-for-debugger", exe, "--x"]), exe)
            self.assertEqual(m.game_program([exe]), exe)


class SourceSelection(unittest.TestCase):
    def test_environment_source_and_explicit_root(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            selected = root / "longshot_ctl.py"
            (root / "claysong_bridge.py").write_text("raise RuntimeError('selected environment client')\n", encoding="utf-8")
            (root / "scripts").mkdir()
            (root / "scripts" / "claysong_bridge.py").write_text(
                "raise RuntimeError('selected checkout client')\n", encoding="utf-8")
            for args, marker in (([], "selected environment client"),
                                 (["--source-root", str(root)], "selected checkout client")):
                with self.subTest(args=args):
                    result = subprocess.run([sys.executable, "-I", "-B", str(Path(__file__).resolve()),
                                             *args, "GamePaths"], capture_output=True, text=True, timeout=20,
                                            env=dict(os.environ, CLAYSONG_CTL_SOURCE=str(selected)))
                    self.assertEqual(result.returncode, 1)
                    self.assertIn("RuntimeError: " + marker, result.stderr)


class Sessions(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="ctl-session-")
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.fake = self.root / "fake.py"
        self.fake.write_text(FAKE, encoding="utf-8")
        self.m = client_module()
        self.sessions = []
        self.addCleanup(self.stop_sessions)

    def stop_sessions(self):
        for session in self.sessions:
            if session.info()["state"] not in ("finished", "failed"):
                session.stop(timeout=0.2, terminate=True)
            deadline = time.monotonic() + 5
            while self.m.same_process(**session.info()["owner"]) and time.monotonic() < deadline:
                time.sleep(0.02)

    def start(self, **kwargs):
        env = dict(FAKE_LOG=str(self.root / "requests.jsonl"), FAKE_SESSION="1")
        env.update(kwargs.pop("env", {}))
        session = self.m.start_session(str(self.root), root=str(self.root / "runs"), exe=sys.executable,
                                       image=str(self.fake), timeout=5, env=env, **kwargs)
        self.sessions.append(session)
        return session

    def requests(self, command):
        return [r for r in map(json.loads, (self.root / "requests.jsonl").read_text().splitlines()) if r["cmd"] == command]

    @unittest.skipIf(WINDOWS, "a named pipe has no folder")
    def test_the_control_folder_goes_with_the_run_and_stale_ones_are_swept(self):
        rt = self.root / "rt"
        if len(os.fsencode(str(rt))) > 48:
            # (a runtime folder too long for a socket's path is passed over for /tmp by start_session: a short one
            # here, as XDG_RUNTIME_DIR is, when this run's temporary folder is long, as a queued run's is)
            rt = Path(tempfile.mkdtemp(prefix="lsctl-", dir="/tmp"))
            self.addCleanup(shutil.rmtree, rt, True)
        else:
            rt.mkdir()
        old = time.time() - 2 * 24 * 3600
        stale_empty, stale_dead, fresh, busy = (rt / ("hctl-" + n) for n in ("old1", "old2", "new", "kept"))
        for f in (stale_empty, stale_dead, fresh, busy):
            f.mkdir()
        (stale_dead / "control.sock").write_text("")   # (a socket nobody listens on: as good as none)
        (busy / "notes.txt").write_text("someone's")
        for f in (stale_empty, stale_dead, busy):
            os.utime(f, (old, old))
        saved = os.environ.get("XDG_RUNTIME_DIR")
        os.environ["XDG_RUNTIME_DIR"] = str(rt)
        try:
            session = self.start(ready="bridge")
        finally:
            if saved is None:
                os.environ.pop("XDG_RUNTIME_DIR")
            else:
                os.environ["XDG_RUNTIME_DIR"] = saved
        mine = session.info()["socket_dir"]
        self.assertTrue(mine.startswith(str(rt)) and os.path.isdir(mine))
        self.assertFalse(stale_empty.exists() or stale_dead.exists(), "the stale ones swept at the start")
        self.assertTrue(fresh.exists() and busy.exists(), "a recent one and one holding more left alone")
        session.stop()
        deadline = time.monotonic() + 5
        while os.path.exists(mine) and time.monotonic() < deadline:
            time.sleep(0.02)
        self.assertFalse(os.path.exists(mine), "the run's own control folder taken away when it ended")
        self.m.remove_socket_dir({"socket_dir": str(busy)})
        self.assertTrue(busy.exists(), "a folder holding more than its socket is never removed")

    def test_a_fake_game_in_a_shared_job_runs_bare(self):
        session = self.start(env={"CLAYSONG_JOB_MODE": "shared", "CLAYSONG_GAMESCOPE": "1"}, ready="bridge")
        info = session.info()
        self.assertNotEqual(info["display"], "gamescope-headless")
        self.assertIsNone(info["display_command"])
        self.assertEqual(info["command"][0], sys.executable)

    def test_a_test_run_starts_with_discord_off_unless_asked(self):
        # (no tool's run sets a live status on the PC's Discord: the Discord status system mod left out)
        session = self.start()
        self.assertEqual(session.info()["environment"]["HOS_SYSTEM_MODS_OFF"], "discord")
        self.assertEqual(session.request("status")["mods_off"], "discord", "the game itself was started with it")
        asked = self.start(env={"HOS_SYSTEM_MODS_OFF": ""})
        self.assertEqual(asked.request("status")["mods_off"], "", "the caller's own choice stands")
        import importlib.util as iu
        spec = iu.spec_from_file_location("drive_for_test", ROOT / "scripts" / "tours" / "drive.py")
        sys.path.insert(0, str(ROOT / "scripts"))
        try:
            drive = iu.module_from_spec(spec)
            spec.loader.exec_module(drive)
        finally:
            sys.path.remove(str(ROOT / "scripts"))
        # (tours/drive.py's own start: the shell's HOS_ switches dropped, then the test run's)
        full = self.m.test_run_env(drive.run_environ({"HOS_SYSTEM_MODS_OFF": "", "PATH": "/bin"}, {}))
        self.assertEqual(full["HOS_SYSTEM_MODS_OFF"], "discord", "a shell's switch is not a run's choice")
        self.assertEqual(self.m.test_run_env(drive.run_environ({}, {"HOS_SYSTEM_MODS_OFF": ""}))["HOS_SYSTEM_MODS_OFF"], "")

    def test_profile_manifest_and_second_client(self):
        os.environ["CTL_INHERITED_SECRET"] = "not recorded"
        self.addCleanup(os.environ.pop, "CTL_INHERITED_SECRET", None)
        session = self.start(profile="test", ready="play",
                             env={"HOS_HEADLESS": "0", "HOS_AUDIO": "1", "HOS_ENV_FILE": "ambient.txt"})
        info = session.info()
        self.assertEqual((info["schema_version"], info["client_version"], info["state"]), (1, "1", "running"))
        self.assertEqual((info["game"], info["executable"]), (str(self.root), sys.executable))
        self.assertTrue(self.m.same_process(info["pid"], info["process_start"]))
        self.assertEqual((info["environment"]["HOS_HEADLESS"], info["environment"]["HOS_AUDIO"]), ("1", "0"))
        self.assertNotIn("CTL_INHERITED_SECRET", info["environment"])
        self.assertEqual(Path(info["environment"]["HOS_ENV_FILE"]).read_bytes(), b"")
        self.assertEqual(info["user"], str(session.folder / "user"))
        self.assertEqual(self.requests("_start")[-1]["argv"], ["--user", info["user"]])
        if WINDOWS:   # (the owner's own hidden console, inherited: an owner with none left the game to open a window of its own)
            self.assertEqual(self.requests("_start")[-1]["console"], [True, False], "the game opened a console window")
        attached = self.m.Session.attach(session.folder)
        self.assertEqual(attached.request("status")["state"], "play")
        attached.request("press", buttons="A", frames=3)
        self.assertIs(self.requests("press")[-1]["exclusive"], True)
        attached.request("stick", stick="L", x=0, y=1, frames=60, exclusive=False)
        self.assertIs(self.requests("stick")[-1]["exclusive"], False)
        listed = json.loads(ctl("--json", "runs", str(self.root / "runs"), check=0).stdout)
        self.assertEqual([r["run"] for r in listed], [str(session.folder)])
        shown = json.loads(ctl("--json", "--run", str(session.folder), "show", check=0).stdout)
        self.assertEqual(shown["pid"], info["pid"])
        with self.assertRaisesRegex(self.m.Failed, "still has a live"):
            attached.finish()
        stopped = attached.stop()
        self.assertEqual((stopped["state"], stopped["exit_code"], stopped["stop_method"]), ("finished", 0, "quit"))
        self.assertEqual(stopped["save_drain"], "unsupported")
        self.assertTrue(stopped["process_exited"])
        self.assertFalse(self.m.same_process(info["pid"], info["process_start"]))

    def test_sampled_state_after_reattach(self):
        session = self.start(profile="test", ready="play")
        attached = self.m.Session.attach(session.folder)
        status = attached.request("status")
        game = status["game"]
        self.assertEqual((game["frame"], game["pos"], game["life"], game["rupees"]),
                         (94, [-20.1, 0.0, 6.8], 12, 7))
        self.assertFalse(game["event"])
        self.assertFalse(game["loading"])
        self.assertGreater(status["frame"], game["frame"])
        b = attached.connect()
        self.addCleanup(b.close)
        self.m.check(b.request("subscribe", events=["game"], every=6, flags=["Test.Flag", "0x00000110"], changes=True))
        events = [b.line(10) for _ in range(3)]
        self.assertEqual([e["game"]["frame"] for e in events], [94, 100, 106])
        self.assertEqual([e["game"]["changed"] for e in events], [{}, {"0x12345678": 1}, {"0x12345678": 2}])
        for event in events:
            self.assertEqual(event["game"]["flags"], {"Test.Flag": 1, "0x00000110": 1})
            self.assertEqual(event["game"]["pos"], game["pos"])
        nb = attached.connect()   # (a null, which request() leaves out, sent as it is)
        self.addCleanup(nb.close)
        nb.send({"id": 1, "cmd": "fixture_game", "game": None})
        reply = nb.line(10)
        while reply.get("id") != 1:   # (the fixture's events pass by)
            reply = nb.line(10)
        self.assertTrue(reply["ok"])
        self.assertIsNone(attached.request("status")["game"])

    def relaunched(self, session, timeout):
        """The bridge's relaunch asked in a run, then the status of the game started again (its uptime under the wait:
        the builder's `mod relaunch` waits so), None when none answers in timeout"""
        session.request("relaunch")
        t0 = time.monotonic()
        while time.monotonic() - t0 < timeout:
            try:
                st = session.request("status", timeout=2)
                if st.get("uptime", float("inf")) <= time.monotonic() - t0 + 0.05:
                    return st
            except self.m.Failed:
                pass
            time.sleep(0.2)
        return None

    def test_a_run_that_starts_its_game_itself_names_no_builder(self):
        """a run whose game is started as it is (a stand-in executable): its command's program is the game, never run as
        a builder for the bridge's commands"""
        session = self.start()
        self.assertIsNone(session.info()["builder"])
        env = {k: v for k, v in os.environ.items() if k != "CLAYSONG_BUILD"}
        env["PATH"] = ""
        r = ctl("--run", str(session.folder), "status", env=env, check=2)
        self.assertIn("CLAYSONG_BUILD", r.stderr)
        session.stop()

    def test_the_session_goes_on_through_a_relaunch(self):
        """relaunch in a run: the builder starts the game again behind the process the run watches (the stand-in: the same
        pid), so the supervisor, show and stop go on with it as they were"""
        session = self.start(profile="test")
        time.sleep(0.5)   # (the client takes a status for the new game's when its uptime is no longer than the wait: an old one
        #                   asked within 50 ms of its start would pass for it)
        before = session.info()
        self.assertTrue(self.relaunched(session, 30)["ok"])
        after = session.info()
        self.assertEqual((after["pid"], after["process_start"]), (before["pid"], before["process_start"]))
        self.assertNotIn("relaunch", after, "nothing to follow: the run's process is the same")
        time.sleep(0.5)
        self.assertEqual(session.info()["state"], "running")
        self.assertEqual(json.loads(ctl("--json", "--run", str(session.folder), "show", check=0).stdout)["pid"], after["pid"])
        self.assertEqual(session.request("status")["state"], "play")
        stopped = session.stop()
        self.assertEqual((stopped["state"], stopped["stop_method"]), ("finished", "quit"))
        self.assertTrue(stopped["process_exited"])
        self.assertFalse(self.m.same_process(after["pid"], after["process_start"]))

    def test_a_relaunch_that_does_not_come_back_ends_the_run(self):
        """the game exits instead (the builder did not take the restart): the client says it did not answer again, and
        the run ends as for any exit"""
        session = self.start(profile="test", env={"FAKE_RELAUNCH_EXIT": "1"})
        time.sleep(0.5)   # (as above: older than the client's wait)
        self.assertIsNone(self.relaunched(session, 1), "it did not answer again")
        deadline = time.monotonic() + 10
        while session.info()["state"] not in ("finished", "failed") and time.monotonic() < deadline:
            time.sleep(0.05)
        self.assertEqual(session.info()["state"], "finished")

    def test_default_profile_and_unique_folders(self):
        first, second = self.start(), self.start()
        self.assertNotEqual(first.folder, second.folder)
        info = first.info()
        self.assertEqual(info["profile"], "default")
        for name in ("HOS_HEADLESS", "HOS_AUDIO", "HOS_ENV_FILE"):
            self.assertNotIn(name, info["environment"])
        first.request("press", buttons="B", frames=8, at=12)
        req = self.requests("press")[-1]
        self.assertEqual((req["frames"], req["at"]), (8, 12))
        self.assertNotIn("exclusive", req)

    def test_copied_save_and_explicit_paths(self):
        source = self.root / "source"
        (source / "slot_03").mkdir(parents=True)
        (source / "account.sav").write_bytes(b"authored account")
        (source / "slot_03" / "progress.sav").write_bytes(b"authored progress")
        before = [(p.relative_to(source), p.read_bytes(), p.stat().st_mtime_ns) for p in source.rglob("*") if p.is_file()]
        romfs = self.root / "romfs"
        romfs.mkdir()
        session = self.start(profile="test", save=str(source), slot="03", romfs=str(romfs), cwd=str(self.root))
        info = session.info()
        copied = Path(info["game_profile"]) / "saves" / "save" / self.m.SAVE_USER
        self.assertEqual((copied / "slot_03" / "progress.sav").read_bytes(), b"authored progress")
        self.assertEqual(info["save_source"], str(source))
        self.assertEqual(info["command"], [sys.executable, str(self.fake), "--romfs", str(romfs), "--user", info["user"]])
        after = [(p.relative_to(source), p.read_bytes(), p.stat().st_mtime_ns) for p in source.rglob("*") if p.is_file()]
        self.assertEqual(before, after)
        if not WINDOWS:
            (source / "bad").symlink_to(source / "account.sav")
            with self.assertRaisesRegex(self.m.Failed, "symlink or not a plain file"):
                self.start(profile="test", save=str(source))
        with self.assertRaisesRegex(self.m.Failed, "owns its user folder"):
            self.start(profile="test", user=str(source))
        explicit = self.start(user=str(self.root / "explicit-user"))
        self.assertEqual(explicit.info()["user"], str(self.root / "explicit-user"))

    def test_a_run_plays_a_profile_of_its_own(self):
        # (the game takes its settings, saves and start slot from a profile alone, host/claysong_profile.h: a run's copied
        # save lands in its profile's saves/, its options (a longshot_options.ini's lines) in its top settings.ini, which the game moves in and reads into
        # settings.toml, never in the user folder)
        repo = self.root / "checkout"
        make_repo_save(repo, "forestfolk-start")
        options = self.root / "options.ini"
        options.write_text("dlss=1\n", encoding="utf-8")
        session = self.start(profile="test", repo_save="forestfolk-start", repo=str(repo), options=str(options))
        info = session.info()
        own = Path(info["game_profile"])
        self.assertEqual(own, session.folder / "profile")
        self.assertEqual(info["environment"]["LONGSHOT_PROFILE"], str(own))
        self.assertTrue((own / "saves" / "save" / self.m.SAVE_USER / "slot_00").is_dir(), "copied into the profile's saves")
        self.assertFalse((Path(info["user"]) / "save" / self.m.SAVE_USER).exists(), "not into the user folder's")
        self.assertEqual((own / "settings.ini").read_text(encoding="utf-8"), "dlss=1\n")
        self.assertEqual(json.loads((own / "profile.json").read_text(encoding="utf-8")), {"v": 1, "name": session.folder.name})
        # (a profile of the caller's: played as it is, a save copied in only when its saves are empty, its settings never
        # written over)
        theirs = self.root / "profiles" / "two"
        session = self.start(profile="test", repo_save="forestfolk-start", repo=str(repo), env={"LONGSHOT_PROFILE": str(theirs)})
        info = session.info()
        self.assertEqual(info["game_profile"], str(theirs))
        self.assertTrue((theirs / "saves" / "save" / self.m.SAVE_USER / "slot_00").is_dir(), "copied into its saves")
        with self.assertRaisesRegex(self.m.Failed, "LONGSHOT_PROFILE must be a whole path"):
            self.start(profile="test", repo_save="forestfolk-start", repo=str(repo), env={"LONGSHOT_PROFILE": "relative"})
        with self.assertRaisesRegex(self.m.Failed, "already holds saves"):
            self.start(profile="test", repo_save="forestfolk-start", repo=str(repo), env={"LONGSHOT_PROFILE": str(theirs)})
        (theirs / "settings").mkdir(exist_ok=True)
        (theirs / "settings" / "settings.toml").write_text("[lines]\nmine = 1\n", encoding="utf-8")
        with self.assertRaisesRegex(self.m.Failed, "not written over"):
            self.start(profile="test", options=str(options), env={"LONGSHOT_PROFILE": str(theirs)})
        self.assertEqual((theirs / "settings" / "settings.toml").read_text(encoding="utf-8"), "[lines]\nmine = 1\n")

    def test_repo_save_launch(self):
        repo = self.root / "checkout"
        make_repo_save(repo, "forestfolk-start")
        session = self.start(profile="test", repo_save="forestfolk-start", repo=str(repo))
        info = session.info()
        copied = Path(info["game_profile"]) / "saves" / "save" / self.m.SAVE_USER
        self.assertEqual(sorted(p.name for p in copied.iterdir()), ["slot_00"])
        self.assertEqual((copied / "slot_00" / "progress.sav").read_bytes(), b"progress forestfolk-start")
        self.assertEqual(info["repo_save"], "forestfolk-start")
        self.assertEqual(info["save_source"], str(repo / "assets" / "saves" / "forestfolk-start"))
        with self.assertRaisesRegex(self.m.Failed, "--save or --repo-save, not both"):
            self.start(profile="test", repo_save="forestfolk-start", repo=str(repo), save=str(copied))
        with self.assertRaisesRegex(self.m.Failed, "--slot goes with --save"):
            self.start(profile="test", repo_save="forestfolk-start", repo=str(repo), slot="00")
        with self.assertRaisesRegex(self.m.Failed, "--repo goes with --repo-save"):
            self.start(profile="test", repo=str(repo))

    def test_ready_levels_and_cleanup(self):
        for level, values in (("bridge", {"FAKE_PRESENT_AFTER": "99", "FAKE_PLAY_AFTER": "99"}),
                              ("present", {"FAKE_PRESENT_AFTER": "0.15", "FAKE_PLAY_AFTER": "99"}),
                              ("play", {"FAKE_PRESENT_AFTER": "0.1", "FAKE_PLAY_AFTER": "0.3"})):
            with self.subTest(level=level):
                session = self.start(ready=level, env=values)
                reply = session.info()["ready_reply"]
                self.assertTrue(self.m.ready_status(reply, level))
                if level != "play":
                    self.assertFalse(self.m.ready_status(reply, "play"))
                session.stop()
        for name, values, expected in (("timeout", {"FAKE_NO_BRIDGE": "1"}, "timed out"),
                                       ("play-timeout", {"FAKE_PLAY_AFTER": "99"}, "timed out")):
            with self.subTest(name=name):
                run = self.root / name
                env = dict(FAKE_LOG=str(self.root / "requests.jsonl"), FAKE_SESSION="1", **values)
                with self.assertRaisesRegex(self.m.Failed, expected):
                    self.m.start_session(str(self.root), run=str(run), exe=sys.executable, image=str(self.fake),
                                         ready="play", timeout=0.3, env=env)
                info = self.m.Session(run).info()
                self.assertEqual(info["state"], "failed")
                self.assertIsNotNone(info["exit_code"])
                self.assertFalse(self.m.same_process(info["pid"], info["process_start"]))

    def test_exit_before_first_ready_poll_is_recorded(self):
        from unittest import mock
        run = self.root / "exit"
        run.mkdir()
        (run / "manifest.lock").write_bytes(b"\0")
        env = {"FAKE_LOG": str(self.root / "exit-requests.jsonl"), "FAKE_EXIT": "7", "HOS_CONTROL": "never-listens"}
        session = self.m.Session(run)
        self.m.write_json(session.manifest, {"schema_version": 1, "command": [sys.executable, "-I", str(self.fake)],
                                           "cwd": str(self.root), "environment": env, "log": str(run / "log.txt"),
                                           "socket": "never-listens", "ready": "play", "ready_timeout": 0.3})
        popen, wait_ready = subprocess.Popen, self.m.wait_ready

        def exited_child(*args, **kwargs):
            child = popen(*args, **kwargs)
            self.assertEqual(child.wait(timeout=10), 7)   # (exit is established before the first readiness poll)
            return child

        def late_first_poll(*args):
            with mock.patch.object(self.m.time, "monotonic", side_effect=[0, 1]), \
                    mock.patch.object(self.m, "Bridge") as bridge:
                try:
                    return wait_ready(*args)
                finally:
                    bridge.assert_not_called()

        with mock.patch.object(self.m.subprocess, "Popen", side_effect=exited_child), \
                mock.patch.object(self.m, "wait_ready", side_effect=late_first_poll):
            self.assertEqual(self.m.supervise(run), 2)
        info = session.info()
        self.assertEqual((info["state"], info["exit_code"], info["error_code"]), ("failed", 7, 2))
        self.assertIn("game exited 7", info["error"])
        self.assertFalse(self.m.same_process(info["pid"], info["process_start"]))

    def test_ready_exit_at_deadline_wins_over_timeout(self):
        from unittest import mock
        session = mock.Mock(folder=self.root)
        session.info.return_value = {"socket": "unused", "log": "unused.log"}
        process = mock.Mock()
        process.poll.side_effect = [None, 7]   # (alive before checking time, exited at the deadline)
        with mock.patch.object(self.m.time, "monotonic", side_effect=[0, 1]), \
                mock.patch.object(self.m, "Bridge") as bridge:
            with self.assertRaisesRegex(self.m.Failed, "game exited 7") as caught:
                self.m.wait_ready(session, "play", 1, process)
        self.assertEqual(caught.exception.code, 2)
        self.assertEqual(process.poll.call_count, 2)
        bridge.assert_not_called()

    def test_ready_checks_exit_after_transport_poll(self):
        from unittest import mock
        session = mock.Mock(folder=self.root)
        session.info.return_value = {"socket": "unused", "log": "unused.log"}
        process = mock.Mock(returncode=7)
        process.poll.side_effect = [None, 7]
        with mock.patch.object(self.m.time, "monotonic", return_value=0), \
                mock.patch.object(self.m.time, "sleep") as sleep, \
                mock.patch.object(self.m, "Bridge", side_effect=self.m.Failed("not listening", 2)):
            with self.assertRaisesRegex(self.m.Failed, "game exited 7") as caught:
                self.m.wait_ready(session, "play", 1, process)
        self.assertEqual(caught.exception.code, 2)
        sleep.assert_not_called()

    def test_ready_live_child_at_deadline_still_times_out(self):
        from unittest import mock
        session = mock.Mock(folder=self.root)
        session.info.return_value = {"socket": "unused", "log": "unused.log"}
        process = mock.Mock()
        process.poll.return_value = None
        with mock.patch.object(self.m.time, "monotonic", side_effect=[0, 1]), \
                mock.patch.object(self.m, "Bridge") as bridge:
            with self.assertRaisesRegex(self.m.Failed, "ready=play timed out") as caught:
                self.m.wait_ready(session, "play", 1, process)
        self.assertEqual(caught.exception.code, 3)
        self.assertEqual(process.poll.call_count, 2)
        bridge.assert_not_called()

    def test_stop_rechecks_exit_at_wait_deadline(self):
        from unittest import mock
        for force in (False, True):
            with self.subTest(terminate=force):
                process = mock.Mock(returncode=7)
                process.wait.side_effect = subprocess.TimeoutExpired("fake", 1)
                process.poll.return_value = 7
                with mock.patch.object(self.m, "Bridge") as bridge:
                    bridge.return_value.request.return_value = {"ok": True}
                    result = self.m.stop_child(process, {"socket": "unused"}, 1, force)
                self.assertEqual((result["method"], result["process_exited"], result["exit_code"]), ("quit", True, 7))
                self.assertFalse(result["forced"])
                process.terminate.assert_not_called()
                process.kill.assert_not_called()
        # (an exit between that final poll and a requested fallback is not a forced stop either)
        process = mock.Mock(returncode=7)
        process.wait.side_effect = subprocess.TimeoutExpired("fake", 1)
        process.poll.side_effect = [None, 7]
        with mock.patch.object(self.m, "Bridge") as bridge:
            bridge.return_value.request.return_value = {"ok": True}
            result = self.m.stop_child(process, {"socket": "unused"}, 1, True)
        self.assertEqual(result["method"], "already-exited")
        self.assertFalse(result["forced"])
        process.terminate.assert_not_called()
        process.kill.assert_not_called()

    def test_terminate_rechecks_exit_before_escalating(self):
        from unittest import mock
        process = mock.Mock(returncode=-15)
        process.poll.side_effect = [None, -15]
        process.wait.side_effect = subprocess.TimeoutExpired("fake", 5)
        self.assertEqual(self.m.terminate_child(process), "terminate")
        process.terminate.assert_called_once()
        process.kill.assert_not_called()
        # (a genuinely live child still needs the explicit fallback)
        process = mock.Mock(returncode=-9)
        process.poll.side_effect = [None, None]
        process.wait.side_effect = [subprocess.TimeoutExpired("fake", 5), -9]
        self.assertEqual(self.m.terminate_child(process), "kill")
        process.terminate.assert_called_once()
        process.kill.assert_called_once()

    def test_stop_timeout_force_and_external_owner(self):
        session = self.start(env={"FAKE_REFUSE_QUIT": "1"})
        info = session.info()
        timed = session.stop(timeout=0.1)
        self.assertEqual(timed["state"], "running")
        self.assertEqual(timed["stop_result"]["method"], "quit-timeout")
        self.assertFalse(timed["stop_result"]["process_exited"])
        self.assertTrue(self.m.same_process(info["pid"], info["process_start"]))
        owner = timed["owner"]
        session.update(owner={"pid": os.getpid(), "birth": {"wrong": "identity"}})
        with self.assertRaisesRegex(self.m.Failed, "attached client will not kill"):
            self.m.Session.attach(session.folder).stop(timeout=0.1, terminate=True)
        self.assertTrue(self.m.same_process(info["pid"], info["process_start"]))
        session.update(owner=owner, process_start={"wrong": "identity"})
        with self.assertRaisesRegex(self.m.Failed, "pid was reused"):
            self.m.Session.attach(session.folder)
        session.update(process_start=info["process_start"])
        result = json.loads(ctl("--json", "--run", str(session.folder), "stop", "--timeout", "0.1", "--terminate", check=0).stdout)
        self.assertEqual(result["state"], "finished")
        self.assertIn(result["stop_method"], ("terminate", "kill"))
        self.assertNotEqual(result["exit_code"], 0)
        self.assertEqual(result["save_drain"], "unsupported")

    def test_log_cursor_expect_and_bounds(self):
        import threading
        session = self.start()
        cursor = session.log(lines=0)["cursor"]
        self.assertGreater(cursor, 0)
        session.request("press", buttons="A", frames=2)
        self.assertIn("input press", session.expect_log("input press", cursor, timeout=1)["text"])
        cursor = session.log(lines=0)["cursor"]
        with self.assertRaisesRegex(self.m.Failed, "timed out"):
            session.expect_log("input press", cursor, timeout=0.05)
        timer = threading.Timer(0.05, lambda: session.request("stick", stick="R", x=1, y=0, frames=4))
        timer.start()
        try:
            got = session.expect_log(r"input st.ck completed", cursor, timeout=2, regex=True)
            self.assertTrue(got["matched"])
        finally:
            timer.join()
        path = Path(session.info()["log"])
        with path.open("ab") as f:
            f.write(b"line\n" * 100)
        part = session.log(lines=2, limit=100)
        self.assertEqual(part["text"], "line\nline\n")
        self.assertTrue(part["truncated"])
        part = session.log(since=0, limit=20)
        self.assertEqual(part["cursor"], 20)
        self.assertTrue(part["more"])
        for kwargs in ({"limit": 0}, {"lines": -1}, {"since": -1}, {"since": path.stat().st_size + 1}):
            with self.assertRaises(self.m.Failed):
                session.log(**kwargs)
        text = ctl("--run", str(session.folder), "--json", "log", "--lines", "2", check=0)
        self.assertEqual(json.loads(text.stdout)["text"], "line\nline\n")
        ctl("--run", str(session.folder), "log", "--expect", "line", check=2)
        ctl("--run", str(session.folder), "log", "--since", str(cursor), "--expect", "line", check=0)

    def test_shot_is_decodable_and_recorded(self):
        import struct
        import zlib
        session = self.start()
        cursor = session.log(lines=0)["cursor"]
        reply = session.request("shot")
        # (the game wrote it in its user folder's temp/, the confined game's; the client moved it to the run's shots/)
        self.assertEqual(Path(reply["path"]).parent, session.folder / "shots")
        self.assertEqual(Path(reply["game_path"]).parent.name, "temp")
        self.assertFalse(os.path.exists(reply["game_path"]), "the staged shot is taken, not left")
        written = reply["game_path"]
        line = "vk: present %d written to %s (the control bridge)" % (reply["present"], written)
        self.assertTrue(session.expect_log(line, cursor, timeout=1)["matched"])
        data = Path(reply["path"]).read_bytes()
        self.assertEqual(data[:8], b"\x89PNG\r\n\x1a\n")
        offset, image = 8, b""
        while offset < len(data):
            size = struct.unpack_from(">I", data, offset)[0]
            kind, body = data[offset + 4:offset + 8], data[offset + 8:offset + 8 + size]
            crc = struct.unpack_from(">I", data, offset + 8 + size)[0]
            self.assertEqual(crc, zlib.crc32(kind + body) & 0xffffffff)
            if kind == b"IHDR":
                self.assertEqual(struct.unpack(">IIBBBBB", body), (2, 1, 8, 2, 0, 0, 0))
            if kind == b"IDAT":
                image += body
            offset += size + 12
        self.assertEqual(zlib.decompress(image), b"\0\xff\0\0\0\xff\0")
        artifact = session.info()["artifacts"][0]
        self.assertEqual((artifact["path"], artifact["frame"], artifact["width"], artifact["height"]),
                         (reply["path"], reply["frame"], 2, 1))
        session.request("option_set", name="text_speed", value=1)
        self.assertEqual(session.request("option_get", name="text_speed")["option"]["value"], 1)
        self.assertEqual(session.stop()["artifacts"], [artifact])

    def test_frame_units_received_by_fake(self):
        session = self.start()
        session.request("press", buttons="A", at=7, frames=3)
        session.request("stick", stick="L", x=0, y=1, at=9, frames=45)
        session.request("sequence", script="0:A/8,60:B/1", units="hos")   # (sent as it is: the bridge reads the units)
        self.assertEqual((self.requests("press")[-1]["at"], self.requests("press")[-1]["frames"]), (7, 3))
        self.assertEqual((self.requests("stick")[-1]["at"], self.requests("stick")[-1]["frames"]), (9, 45))
        self.assertEqual((self.requests("sequence")[-1]["script"], self.requests("sequence")[-1]["units"]),
                         ("0:A/8,60:B/1", "hos"))

    def test_run_collision_finish_and_wrapper(self):
        import threading
        from unittest import mock
        wrapper = self.root / "wrapper.py"
        receipt, release = self.root / "wrapper-receipt", self.root / "wrapper-release"
        self.addCleanup(release.touch)
        wrapper.write_text("import pathlib, subprocess, sys, time\n"
                           "code = subprocess.call(sys.argv[3:])\n"
                           "pathlib.Path(sys.argv[1]).write_text(str(code))\n"
                           "while not pathlib.Path(sys.argv[2]).exists(): time.sleep(0.02)\n", encoding="utf-8")
        with mock.patch.object(self.m.subprocess, "Popen", wraps=subprocess.Popen) as spawn:
            session = self.start(wrapper=[sys.executable, "-I", str(wrapper), str(receipt), str(release)])
        self.assertTrue(spawn.call_args.kwargs["close_fds"])
        self.assertTrue(spawn.call_args.kwargs["stdout"].closed)
        self.assertFalse(receipt.exists())
        with self.assertRaisesRegex(self.m.Failed, "new or empty"):
            self.start(run=str(session.folder))
        results, errors = [], []

        def stop():
            try:
                results.append(session.stop())
            except BaseException as e:
                errors.append(e)

        thread = threading.Thread(target=stop)
        thread.start()
        try:
            deadline = time.monotonic() + 5
            while not receipt.exists() and time.monotonic() < deadline:
                time.sleep(0.02)
            self.assertEqual(receipt.read_text(), "0")
            self.assertTrue(thread.is_alive(), "stop returned before the admission wrapper closed its log handle")
            with self.assertRaisesRegex(self.m.Failed, "still has a live"):
                session.finish()
        finally:
            release.touch()
            thread.join(timeout=10)
        self.assertFalse(thread.is_alive())
        self.assertEqual(errors, [])
        self.assertEqual(results[0]["exit_code"], 0)
        self.assertFalse(self.m.owners_alive(session.info()))
        # (Windows refuses either rename while a process still holds the file)
        for name in ("log.txt", "owner.log"):
            path = session.folder / name
            path.rename(path.with_suffix(".closed"))
        session.update(state="running", exit_code=None, stop_method=None)
        info = session.finish()
        self.assertEqual((info["state"], info["exit_code"], info["stop_method"]), ("finished", None, "observed-exit"))


    def test_api_errors_have_one_exception_type(self):
        def failed(call):
            with self.assertRaises(self.m.Failed) as caught:
                call()
            self.assertEqual(caught.exception.code, 2)

        failed(lambda: self.m.Session(self.root / "missing").info())
        folder = self.root / "bad-run"
        folder.mkdir()
        (folder / "manifest.lock").write_bytes(b"\0")
        manifest = folder / "manifest.json"
        manifest.write_text("{not JSON", encoding="utf-8")
        failed(lambda: self.m.Session(folder).info())
        failed(lambda: self.m.list_runs(self.root))
        manifest.write_text(json.dumps({"schema_version": 1, "log": str(folder / "missing.log")}), encoding="utf-8")
        failed(lambda: self.m.Session(folder).log())
        failed(lambda: self.m.start_session(str(self.root), exe=sys.executable, env={"BAD_VALUE": None}))


    def test_save_alias_is_not_a_symlink(self):
        from unittest import mock
        source = self.root / "source-alias"
        (source / "slot_00").mkdir(parents=True)
        (source / "account.sav").write_bytes(b"authored account")
        realpath = self.m.os.path.realpath
        # (model short-to-long Windows spelling on either OS: these /./ paths reach the same folders)
        with mock.patch.object(self.m.os.path, "realpath", side_effect=lambda p: realpath(p) + os.sep + "."):
            dest = self.m.copy_save(str(source), str(self.root / "alias-data"))
        self.assertEqual((Path(dest) / "account.sav").read_bytes(), b"authored account")

    def test_manifest_handles_and_binary_log_cursors(self):
        from unittest import mock
        session = self.start()
        session.stop()
        opened, original_open, original_replace = [], Path.open, os.replace

        def opening(path, *args, **kwargs):
            f = original_open(path, *args, **kwargs)
            if path == session.manifest:
                opened.append(f)
            return f

        def replacing(src, dest):
            self.assertTrue(all(f.closed for f in opened), "a manifest reader prevents Windows atomic replacement")
            return original_replace(src, dest)

        with mock.patch.object(Path, "open", opening), mock.patch.object(self.m.os, "replace", replacing):
            for i in range(10):
                session.info()
                session.update(test_counter=i)
            self.assertEqual(session.info()["test_counter"], 9)
        log = Path(session.info()["log"])
        payload = "first\r\ncaf\u00e9\r\nthird\n".encode("utf-8")
        log.write_bytes(payload)
        first = session.log(since=0, limit=7)
        self.assertEqual((first["text"], first["cursor"]), ("first\r\n", 7))
        second = session.log(since=first["cursor"], limit=7)
        self.assertEqual((second["text"], second["cursor"]), ("caf\u00e9\r\n", 14))
        self.assertEqual(session.log(since=14)["text"], "third\n")
        self.assertEqual(session.info()["log"], str(log))   # (native absolute path separators, not JSON-escaped text)


    @unittest.skipIf(WINDOWS, "symlinked system parents are a Linux path policy; Windows aliases are tested above")
    def test_save_destination_symlink_boundaries(self):
        source = self.root / "source-links"
        (source / "slot_00").mkdir(parents=True)
        (source / "account.sav").write_bytes(b"authored account")
        real = self.root / "real-parent"
        real.mkdir()
        parent = self.root / "linked-parent"
        parent.symlink_to(real, target_is_directory=True)
        dest = self.m.copy_save(str(source), str(parent / "data"))
        self.assertEqual((Path(dest) / "account.sav").read_bytes(), b"authored account")
        into_source = self.root / "into-source"
        into_source.symlink_to(source, target_is_directory=True)
        with self.assertRaisesRegex(self.m.Failed, "source and destination"):
            self.m.copy_save(str(source), str(into_source))
        root = self.root / "owned-root"
        root.mkdir()
        (root / "save").symlink_to(real, target_is_directory=True)
        with self.assertRaisesRegex(self.m.Failed, "symlink or not a plain folder"):
            self.m.copy_save(str(source), str(root))

    def test_utf8_cursor_keeps_incomplete_characters(self):
        session = self.start()
        log = Path(session.info()["log"])
        payload = "abcde\u20actail".encode("utf-8")
        log.write_bytes(payload)
        first = session.log(since=0, limit=7)
        self.assertEqual((first["text"], first["cursor"]), ("abcde", 5))
        second = session.log(since=first["cursor"], limit=7)
        self.assertEqual(first["text"] + second["text"], payload.decode("utf-8"))
        self.assertEqual(second["cursor"], len(payload))
        self.assertTrue(session.expect_log("\u20ac", 0, timeout=1, limit=7)["matched"])
        # (the writer has flushed only the first two bytes of the next character)
        log.write_bytes(b"abcde\xe2\x82")
        self.assertEqual(session.log(since=0)["cursor"], 5)
        self.assertEqual(session.log(lines=0)["cursor"], 5)
        with log.open("ab") as f:
            f.write(b"\xac")
        self.assertEqual(session.log(since=5)["text"], "\u20ac")
        log.write_bytes("\u20ac\nnext\n".encode("utf-8"))
        self.assertEqual(session.log(limit=8)["text"], "next\n")   # (the tail begins inside the three-byte character)
        session.stop()
        log.write_bytes(b"x\xe2")
        final = session.log(since=0)
        self.assertEqual((final["text"], final["cursor"]), ("x\ufffd", 2))   # (only a finished run's true EOF)

    def test_stop_accepts_older_result_fields(self):
        from unittest import mock
        session = self.start(env={"FAKE_REFUSE_QUIT": "1"})
        original = session.info

        def older():
            info = original()
            if info.get("stop_result"):
                info["stop_result"].pop("process_exited", None)
            return info

        with mock.patch.object(session, "info", side_effect=older):
            result = session.stop(timeout=0.1)
        self.assertEqual(result["state"], "running")
        self.assertEqual(result["stop_result"]["method"], "quit-timeout")


def make_repo_save(checkout, name, title="Forest Village, by the house, child"):
    """A made-up repo save in checkout/assets/saves: name/{README.md, slot_00/{progress.sav, caption.sav}}"""
    saves = Path(checkout) / "assets" / "saves"
    (saves / name / "slot_00").mkdir(parents=True)
    (saves / name / "README.md").write_text(title + "\n\nMade up for the tests.\n", encoding="utf-8")
    for n in ("progress.sav", "caption.sav"):
        (saves / name / "slot_00" / n).write_bytes(n.split(".")[0].encode() + b" " + name.encode())
    if not (saves / "README.md").exists():
        (saves / "README.md").write_text("# Saves in the repository\n", encoding="utf-8")
    return saves


class RepoSaves(unittest.TestCase):
    """--repo-save and saves --repo: copies and listings of made-up repo saves, no game and no socket"""
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="ctl-repo-saves-")
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.repo = self.root / "checkout"
        self.saves = make_repo_save(self.repo, "forestfolk-start")
        make_repo_save(self.repo, "greattree-tree", "Inside the Great Tree, at its door")
        self.m = client_module()

    def tree(self, folder):
        return sorted((str(p.relative_to(folder)), p.read_bytes()) for p in Path(folder).rglob("*") if p.is_file())

    def test_copy(self):
        before = self.tree(self.saves)
        dest = self.m.copy_repo_save("forestfolk-start", str(self.root / "saves"), repo=str(self.repo))
        self.assertEqual(dest, str(self.root / "saves" / "save" / self.m.SAVE_USER))
        self.assertEqual(self.tree(dest), [(os.path.join("slot_00", "caption.sav"), b"caption forestfolk-start"),
                                           (os.path.join("slot_00", "progress.sav"), b"progress forestfolk-start")])
        self.assertEqual(self.tree(self.saves), before)   # (only read)
        with self.assertRaisesRegex(self.m.Failed, "already holds saves"):
            self.m.copy_repo_save("greattree-tree", str(self.root / "saves"), repo=str(self.repo))
        dest = self.m.copy_repo_save("greattree-tree", str(self.root / "other"), repo=str(self.repo))
        self.assertEqual(dest, str(self.root / "other" / "save" / self.m.SAVE_USER))

    def test_names(self):
        for name, why in (("nothing-here", "no repo save 'nothing-here'.*it has: greattree-tree, forestfolk-start"),
                          ("_profile", "no repo save '_profile'"), ("../checkout", "no repo save"),
                          ("ForestFolk", "no repo save"), ("", "no repo save")):
            with self.subTest(name):
                with self.assertRaisesRegex(self.m.Failed, why):
                    self.m.copy_repo_save(name, str(self.root / ("data-" + name.replace("/", "_"))), repo=str(self.repo))
        self.assertFalse(any(p.name.startswith("data-") for p in self.root.iterdir()))

    def test_only_the_expected_files(self):
        import shutil
        save, profile = self.saves / "forestfolk-start", self.saves / "_profile"

        def old_profile():
            profile.mkdir()
            (profile / "account.sav").write_bytes(b"someone's account")
            (profile / "option.sav").write_bytes(b"someone's options")
        cases = [
            ("extra in slot", lambda: (save / "slot_00" / "x.bin").write_bytes(b"x"), "not expected: x.bin"),
            ("second slot", lambda: shutil.copytree(save / "slot_00", save / "slot_01"), "not expected: slot_01"),
            ("settings", lambda: (save / "longshot_options.ini").write_text("x"), "not expected: longshot_options.ini"),
            ("account in slot", lambda: (save / "slot_00" / "account.sav").write_bytes(b"x"), "not expected: account.sav"),
            ("option in save", lambda: (save / "option.sav").write_bytes(b"x"), "not expected: option.sav"),
            ("old profile", old_profile, "_profile is not shipped any more"),
            ("no caption", lambda: (save / "slot_00" / "caption.sav").unlink(), "missing: caption.sav"),
            ("no readme", lambda: (save / "README.md").unlink(), "missing: README.md"),
            ("folder for file", lambda: (save / "README.md").unlink() or (save / "README.md").mkdir(),
             "not the right kind: README.md"),
        ]
        if not WINDOWS:
            secret = self.root / "secret.txt"
            secret.write_text("not a save")
            cases.append(("symlink", lambda: (save / "slot_00" / "progress.sav").unlink() or
                          os.symlink(secret, save / "slot_00" / "progress.sav"), "is a symlink or not a plain file"))
            cases.append(("linked profile", lambda: os.symlink(save, profile), "_profile is not shipped any more"))
            cases.append(("linked save", lambda: os.symlink(save, self.saves / "linked"), "no repo save 'linked'"))
        for what, spoil, why in cases:
            with self.subTest(what):
                keep = self.root / "keep"
                shutil.copytree(self.saves, keep, symlinks=True)
                spoil()
                name = "linked" if what == "linked save" else "forestfolk-start"
                data = self.root / ("data-" + what.replace(" ", "-"))
                with self.assertRaisesRegex(self.m.Failed, why):
                    self.m.copy_repo_save(name, str(data), repo=str(self.repo))
                self.assertFalse(data.exists())
                shutil.rmtree(self.saves)
                keep.rename(self.saves)

    def test_saves_repo_listing(self):
        r = ctl("saves", "--repo", str(self.repo), check=0)
        self.assertEqual(r.stdout.splitlines(), ["%-28s %s" % ("greattree-tree", "Inside the Great Tree, at its door"),
                                                 "%-28s %s" % ("forestfolk-start", "Forest Village, by the house, child")])
        rows = json.loads(ctl("--json", "saves", "--repo", str(self.repo), check=0).stdout)
        self.assertEqual([(r["name"], r["title"]) for r in rows],
                         [("greattree-tree", "Inside the Great Tree, at its door"),
                          ("forestfolk-start", "Forest Village, by the house, child")])
        self.assertIn("no saves in", ctl("saves", "--repo", str(self.root), check=0).stdout)
        ctl("saves", "--repo", check=0)   # (this checkout's own, without a game)

    def test_launch_flags(self):
        r = ctl("launch", str(self.root), "--save", str(self.saves), "--repo-save", "forestfolk-start", check=2)
        self.assertIn("not allowed with argument", r.stderr)
        r = ctl("launch", str(self.root), "--repo-save", "nothing", check=2)   # (no game there: refused before any copy)
        self.assertIn("no game at", r.stderr)


class ClaysongCtl(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory(prefix="ctl-", dir=None if WINDOWS or not os.path.isdir("/tmp") else "/tmp")
        cls.dir = cls.tmp.name
        cls.log = os.path.join(cls.dir, "requests.jsonl")
        os.environ["FAKE_LOG"] = cls.log   # (the stand-in's environment, through launch or directly)
        cls.saves = os.path.join(cls.dir, "fake-saves")   # (what the stand-in's saves reply names: a caption.sav in slot_03)
        os.makedirs(os.path.join(cls.saves, "slot_03"))
        with open(os.path.join(cls.saves, "slot_03", "caption.sav"), "wb") as f:
            f.write(b"\x04\x03\x02\x01" + bytes(1392) + b"\xff\xd8\xff\xd9")
        os.environ["FAKE_SAVES"] = cls.saves
        if WINDOWS:
            # (launch starts a game folder's longshot-game.exe, which a script cannot stand in for: the stand-in is started
            # here, on a pipe of its own; launch is tested on Linux)
            fake = os.path.join(cls.dir, "fake.py")
            with open(fake, "w") as f:
                f.write(FAKE)
            cls.sock = "claysong-control-test-%d" % os.getpid()
            cls.proc = subprocess.Popen([sys.executable, "-I", fake], env=dict(os.environ, HOS_CONTROL=cls.sock))
            cls.info = {"pid": cls.proc.pid}
            for _ in range(200):   # (until it answers)
                if ctl("--sock", cls.sock, "status").returncode == 0:
                    break
                time.sleep(0.05)
        else:
            cls.game = os.path.join(cls.dir, "game")
            os.mkdir(cls.game)
            exe = os.path.join(cls.game, "longshot-game")
            with open(exe, "w") as f:
                f.write("#!%s -I\n%s" % (sys.executable, FAKE))
            os.chmod(exe, 0o755)
            # (a stand-in builder beside game/, as a base's: launch starts the game through its `game`, which runs it)
            builder = os.path.join(cls.dir, "longshot-builder")
            with open(builder, "w") as f:
                f.write("#!%s -I\n%s" % (sys.executable, FAKE_BUILDER))
            os.chmod(builder, 0o755)
            # (launch: the stand-in started as the game folder's executable, its socket in the run folder)
            cls.run_dir = os.path.join(cls.dir, "run")
            r = ctl("--json", "launch", cls.game, "--run", cls.run_dir, "--headless", "--timeout", "20", check=0)
            cls.info = json.loads(r.stdout)
            cls.sock = cls.info["socket"]
        cls.env = dict(os.environ, HOS_CONTROL=cls.sock)

    @classmethod
    def tearDownClass(cls):
        try:
            if WINDOWS:
                cls.proc.kill()
                cls.proc.wait()
            else:
                os.kill(cls.info["pid"], 9)
        except OSError:
            pass
        cls.tmp.cleanup()

    def last(self, cmd):
        with open(self.log) as f:
            reqs = [json.loads(line) for line in f]
        return [r for r in reqs if r["cmd"] == cmd][-1]

    @unittest.skipIf(WINDOWS, "launch starts a game folder's longshot-game.exe")
    def test_launch(self):
        self.assertLess(len(os.fsencode(self.sock)), 108)
        self.assertEqual(os.stat(os.path.dirname(self.sock)).st_mode & 0o777, 0o700)
        self.assertEqual(os.stat(self.run_dir).st_mode & 0o777, 0o700)
        self.assertTrue(os.path.isfile(self.info["log"]))

    @unittest.skipIf(WINDOWS, "a Unix socket's listener, through /proc (Linux)")
    def test_the_builder_is_the_one_listening_at_a_bare_socket(self):
        """With a bare --sock (no run), the builder is the program listening at the socket (/proc/net/unix, then its
        process's exe): this process here, whose interpreter is no builder's name, so builder_of passes over it"""
        import socket
        ctl = load("longshot_ctl", CTL)
        d = tempfile.mkdtemp(prefix="hctl-t", dir="/tmp" if len(tempfile.gettempdir()) > 60 else None)
        path = os.path.join(d, "control.sock")
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
            s.bind(path)
            self.assertIsNone(ctl.listener_program(path), "bound, not listening: not the bridge's")
            s.listen(1)
            self.assertEqual(os.path.realpath(ctl.listener_program(path)), os.path.realpath(sys.executable))
            self.assertIsNone(ctl.listener_program(os.path.join(d, "none.sock")))
            with mock.patch.dict(os.environ, {"CLAYSONG_BUILD": "", "PATH": d}), \
                    self.assertRaises(ctl.Failed, msg="a listener of no builder's name is never run"):
                ctl.builder_of(None, path)
        shutil.rmtree(d, ignore_errors=True)

    @unittest.skipIf(WINDOWS, "the stand-in builder is a script, launched beside a game folder (Linux)")
    def test_the_bridge_commands_are_the_builders(self):
        """Every command but the run harness's goes to the builder as it is (`mod <command> ... --socket S`): the run's
        builder (its manifest's, the one that started its game), else CLAYSONG_BUILD's, else PATH's; its notes printed,
        --json its result alone, a shot's path alone, and its error's code the exit status it always was"""
        def asked():
            with open(os.path.join(self.dir, "builder-argv.json")) as f:
                return json.load(f)
        env = dict(self.env)
        env.pop("CLAYSONG_BUILD", None)
        builder = os.path.join(self.dir, "longshot-builder")
        self.assertEqual(self.info["builder"], builder)
        r = ctl("--run", self.run_dir, "status", env=env, check=0)
        self.assertEqual(asked(), ["mod", "--output", "json", "status", "--socket", self.sock])
        self.assertEqual(r.stdout, "said status\n")
        r = ctl("--json", "--run", self.run_dir, "wait", "present", "--frames", "60", env=env, check=0)
        self.assertEqual(json.loads(r.stdout), {"argv": ["wait", "present", "--frames", "60", "--socket", self.sock]})
        ctl("--run", self.run_dir, "sequence", "0:A/8", "--units", "hos", env=env, check=0)
        self.assertEqual(asked()[3:], ["sequence", "0:A/8", "--units", "hos", "--socket", self.sock])
        for code, status in (("timeout", 3), ("no_game", 2), ("refused", 1)):
            r = ctl("--run", self.run_dir, "raw", '{"cmd": "fail", "code": "%s"}' % code, env=env, check=status)
            self.assertIn(code, r.stderr)
        # (a bare socket: CLAYSONG_BUILD's, else none on PATH)
        ctl("status", env=dict(env, CLAYSONG_BUILD=builder), check=0)
        self.assertEqual(asked()[3:], ["status", "--socket", self.sock])
        r = ctl("status", env=dict(env, PATH=""), check=2)
        self.assertIn("CLAYSONG_BUILD", r.stderr)

    @unittest.skipIf(WINDOWS, "the stand-in builder is a script, launched beside a game folder (Linux)")
    def test_a_shot_through_the_builder_prints_its_path(self):
        env = dict(self.env)
        env.pop("CLAYSONG_BUILD", None)
        r = ctl("--run", self.run_dir, "raw", '{"cmd": "status"}', env=env, check=0)
        self.assertEqual(r.stdout, "said raw\n")
        r = ctl("--run", self.run_dir, "shot", env=env, check=0)
        given = json.loads(open(os.path.join(self.dir, "builder-argv.json")).read())
        self.assertTrue(given[4].startswith(os.path.join(self.run_dir, "shots", "shot-")), given)   # (the run's, unique)
        self.assertEqual(r.stdout, "\n")   # (the stand-in's result has no path: the line is the path alone)

    def test_relaunch_is_refused_for_a_game_that_starts_itself(self):
        # (an older build's OLD_GAME_EXE run with no builder would come back as a process the run does not watch: the
        # relaunch is refused before the builder is asked)
        from unittest import mock
        b, cli = client_module(), cli_module()
        old = os.path.join("g", b.OLD_GAME_EXE)
        self.assertTrue(b.starts_itself([old, "--x"]))
        for command in ([os.path.join("v", b.BUILDER_NAMES[0]), "game", old], [os.path.join("g", b.GAME_EXE)],
                        [sys.executable, "fake.py"], []):
            self.assertFalse(b.starts_itself(command), command)

        class Session:
            def info(self):
                return {"command": [old]}

        with mock.patch.object(cli, "endpoint", return_value=("sock", Session())), \
                mock.patch.object(cli.subprocess, "run") as run:
            with self.assertRaisesRegex(cli.Failed, "starts itself"):
                cli.forward(argparse.Namespace(json=False), "relaunch", [])
            run.assert_not_called()

    def test_input_waits_as_long_as_the_bridge(self):
        # (without --timeout the bridge's default holds: 30 s plus the input's frames at 10 fps. The client waited 70 s
        # for any reply and gave up on long inputs the game was still pressing)
        from unittest import mock
        m = client_module()
        waits = []

        class Fake(m.Bridge):
            def __init__(self):
                self.next_id, self.pending, self.sock = 0, b"", None

            def send(self, obj):
                self.sent = obj

            def line(self, timeout):
                waits.append(timeout)
                return {"id": self.sent["id"], "ok": True}

        b = Fake()
        with mock.patch.object(m.time, "monotonic", return_value=100.0):   # (no time passes: each wait is the whole one)
            b.request("stick", stick="L", x=0, y=1, frames=36000)
            b.request("status")
            b.request("press", timeout=5, buttons="A")
        self.assertEqual(waits, [3610, 70, 15])

    def test_reply_wait_ends_at_its_deadline_while_events_arrive(self):
        # (each event line started the whole wait again: a tool subscribed to present events, whose command's reply
        # never came, waited for ever)
        from unittest import mock
        m = client_module()
        clock = [0.0]

        def bridge(lines):
            class Fake(m.Bridge):
                def __init__(self):
                    self.next_id, self.pending, self.sock, self.waits = 0, b"", None, []

                def send(self, obj):
                    self.sent = obj

                def line(self, timeout):
                    self.waits.append(timeout)
                    if not lines or lines[0][0] > clock[0] + timeout:
                        clock[0] += timeout
                        raise m.Failed("no answer from the game in %.0f s" % timeout, 3)
                    at, msg = lines.pop(0)
                    clock[0] = max(clock[0], at)
                    return msg(self.sent["id"]) if callable(msg) else msg
            return Fake()

        event = {"event": "present", "frame": 1}
        with mock.patch.object(m.time, "monotonic", side_effect=lambda: clock[0]):
            clock[0] = 0.0
            b = bridge([(t, event) for t in range(5, 200, 5)])   # (an event every 5 s, no reply)
            with self.assertRaises(m.Failed) as failed:
                b.request("status")
            self.assertEqual(failed.exception.code, 3)
            self.assertLessEqual(clock[0], 70)   # (status: 60 s and 10 more, from the request)
            self.assertIn("70 s", str(failed.exception))
            clock[0] = 0.0
            b = bridge([(t, event) for t in range(5, 65, 5)] + [(69, lambda rid: {"id": rid, "ok": True})])
            self.assertTrue(b.request("status")["ok"])   # (a reply just before the deadline is taken)
            clock[0] = 0.0
            b = bridge([(t, event) for t in range(1, 10)])
            with self.assertRaises(m.Failed) as failed:
                b.request("status", reply_timeout=3)
            self.assertEqual(failed.exception.code, 3)
            self.assertLessEqual(clock[0], 3)

    def test_copy_save(self):
        m = client_module()
        src = os.path.join(self.dir, "src-save")
        for d in ("slot_00", "slot_03"):
            os.makedirs(os.path.join(src, d))
            for n in ("progress.sav", "caption.sav"):
                with open(os.path.join(src, d, n), "w") as f:
                    f.write(d + n)
        for n in ("account.sav", "option.sav"):
            with open(os.path.join(src, n), "w") as f:
                f.write(n)
        before = sorted((dp, fn, os.stat(os.path.join(dp, fn)).st_mtime_ns) for dp, _, fns in os.walk(src) for fn in fns)
        dest = m.copy_save(src, os.path.join(self.dir, "d-all"))
        self.assertEqual(dest, os.path.join(self.dir, "d-all", "save", m.SAVE_USER))
        self.assertEqual(sorted(os.listdir(dest)), ["account.sav", "option.sav", "slot_00", "slot_03"])
        for slot in ("03", "slot_03", "3"):
            dest = m.copy_save(src, os.path.join(self.dir, "d-" + slot), slot)
            self.assertEqual(sorted(os.listdir(dest)), ["account.sav", "option.sav", "slot_03"])
            with open(os.path.join(dest, "slot_03", "progress.sav")) as f:
                self.assertEqual(f.read(), "slot_03progress.sav")
        with self.assertRaisesRegex(m.Failed, "has no slot_05"):
            m.copy_save(src, os.path.join(self.dir, "d-x"), "05")
        with self.assertRaisesRegex(m.Failed, "a slot number"):
            m.copy_save(src, os.path.join(self.dir, "d-y"), "slot_x")
        with self.assertRaisesRegex(m.Failed, "does not look like a save folder"):
            m.copy_save(os.path.join(src, "slot_00"), os.path.join(self.dir, "d-z"))
        with self.assertRaisesRegex(m.Failed, "not a folder"):
            m.copy_save(os.path.join(self.dir, "nothing-here"), os.path.join(self.dir, "d-w"))
        with self.assertRaisesRegex(m.Failed, "already holds saves"):
            m.copy_save(src, os.path.join(self.dir, "d-all"))
        after = sorted((dp, fn, os.stat(os.path.join(dp, fn)).st_mtime_ns) for dp, _, fns in os.walk(src) for fn in fns)
        self.assertEqual(before, after)   # (the source only read)
        if not WINDOWS:   # (a symlink in a save from elsewhere: refused, never followed into this user's files)
            linked = os.path.join(self.dir, "src-linked")
            import shutil
            shutil.copytree(src, linked)
            secret = os.path.join(self.dir, "secret.txt")
            with open(secret, "w") as f:
                f.write("not a save")
            os.remove(os.path.join(linked, "slot_03", "progress.sav"))
            os.symlink(secret, os.path.join(linked, "slot_03", "progress.sav"))
            with self.assertRaisesRegex(m.Failed, "is a symlink or not a plain file"):
                m.copy_save(linked, os.path.join(self.dir, "d-symlink"), "03")
            self.assertFalse(os.path.exists(os.path.join(self.dir, "d-symlink")))
        self.assertEqual(cli_module().plain_text("a\x1b[2Jb\tc"), "a?[2Jb?c")
        if not WINDOWS:   # (launch --save: the copy in the run folder's own profile, which the game is given)
            run = os.path.join(self.dir, "run-save")
            r = ctl("--json", "launch", self.game, "--run", run, "--headless", "--save", src, "--slot", "03",
                    "--timeout", "20", check=0)
            info = json.loads(r.stdout)
            got = os.path.join(run, "profile", "saves", "save", m.SAVE_USER)
            self.assertEqual(info["environment"]["LONGSHOT_PROFILE"], os.path.join(run, "profile"))
            self.assertEqual(sorted(os.listdir(got)), ["account.sav", "option.sav", "slot_03"])
            with open(self.log) as f:
                starts = [json.loads(line) for line in f if '"_start"' in line]
            self.assertEqual([s["xdg"] for s in starts if s["control"] == info["socket"]], [os.path.join(run, "data")])
            quitting = m.Bridge(info["socket"])
            quitting.request("quit")
            quitting.close()
            r = ctl("launch", self.game, "--slot", "03", check=2)
            self.assertIn("--slot goes with --save", r.stderr)
        else:
            r = ctl("launch", self.dir, "--slot", "03", check=2)



if __name__ == "__main__":
    parser = argparse.ArgumentParser(add_help=False)
    parser.add_argument("--source-root", type=Path)
    options, remaining = parser.parse_known_args()
    if options.source_root is not None:
        CTL = options.source_root.resolve() / "scripts" / "longshot_ctl.py"
    unittest.main(argv=[sys.argv[0]] + remaining)
