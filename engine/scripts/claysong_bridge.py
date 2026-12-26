"""The control bridge's client library (host/control.c, docs/dev/reference/control-bridge.md). Standard library only.

    Bridge(socket)            one connection: request(cmd, **args) -> the reply; Failed for no game or a timeout
    start_session(game_dir)   a game started with the bridge on, in a run folder a supervisor owns (Session), playing a
                              throwaway profile of the run's own (make_profile: settings, saves, profile.json)
    Session(folder)           a run: info(), connect(), request(), log(), stop(), finish(); list_runs(root)
    copy_save, copy_repo_save a save copied in as a profile's saves; game_exe(game_dir) the executable a folder starts

Bridge is the protocol's raw client: requests go by the bridge's own command names and fields
(docs/dev/reference/control-bridge.md#commands), and the one thing it does for a command is take a shot the game staged
(a confined game writes nothing where the socket is). The commands' command line is the builder's (`Longshot.exe mod
<command>`, game/crates/modtool's cmd/live.rs); scripts/longshot_ctl.py hands them to it and keeps the runs. The tours
(scripts/pipeline_tour.py, scripts/memtour.py), dev.py's tools and the tests import this. Run as a script, it is a run's
supervisor (start_session starts it: python -I -B claysong_bridge.py supervise RUN).
"""
import codecs
import contextlib
import functools
import importlib.util
import json
import math
import os
import re
import shutil
import socket
import stat
import subprocess
import sys
import tempfile
import time
import uuid
from pathlib import Path

WINDOWS = os.name == "nt"
# (the game's program in a game folder, build_core::game_layout::program_name; scripts/devtools/common.py GAME_EXE)
GAME_EXE = "longshot-game.exe" if WINDOWS else "longshot-game"
CLIENT_VERSION = "1"
MANIFEST_VERSION = 1
LOG_LIMIT = 1024 * 1024


class Failed(Exception):
    def __init__(self, message, code=1):
        super().__init__(message)
        self.code = code


def session_call(function):
    """The callable session API has the same expected-error contract as the command line"""
    @functools.wraps(function)
    def call(*args, **kwargs):
        try:
            return function(*args, **kwargs)
        except (OSError, ValueError, TypeError, KeyError) as e:
            raise Failed(str(e), 2) from e
    return call


def open_windows_pipe(name, timeout):
    """Open a local pipe, retrying only the Windows busy error until the deadline."""
    import ctypes
    import msvcrt
    from ctypes import wintypes

    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    create = kernel.CreateFileW
    create.argtypes = (wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD, wintypes.LPVOID,
                       wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE)
    create.restype = wintypes.HANDLE
    kernel.CloseHandle.argtypes = (wintypes.HANDLE,)
    deadline = time.monotonic() + timeout
    while True:
        handle = create(name, 0xC0000000, 0, None, 3, 0, None)  # read/write, OPEN_EXISTING
        if handle != ctypes.c_void_p(-1).value:
            try:
                fd = msvcrt.open_osfhandle(handle, os.O_RDWR | os.O_BINARY)
            except BaseException:
                kernel.CloseHandle(handle)
                raise
            try:
                return os.fdopen(fd, "r+b", buffering=0)
            except BaseException:
                with contextlib.suppress(OSError):
                    os.close(fd)
                raise
        error = ctypes.get_last_error()
        if error != 231 or time.monotonic() >= deadline:  # ERROR_PIPE_BUSY only
            raise ctypes.WinError(error)
        time.sleep(min(0.02, max(0, deadline - time.monotonic())))


SHOT_MAX = 256 << 20   # (a staged shot's bytes, at most: a 8K PNG is far under it)


def shot_name():
    """A name of the client's own for a staged shot: shot-<32 hex>.png"""
    return "shot-" + uuid.uuid4().hex + ".png"


def shot_stage(sock):
    """The name the game stages a shot under (shot_name): the game writes it in its user folder's temp/ (a confined game
    writes nothing where the socket is, docs/dev/reference/sandbox.md) and answers with its whole path, which the client
    then moves. None on Windows (a named pipe, no folder) or for a socket with no folder: a shot with no path asked goes
    where the game puts it (on Windows one to a path is staged all the same: Bridge.request)"""
    folder = os.path.dirname(os.path.abspath(sock)) if sock and not WINDOWS else ""
    return shot_name() if folder else None


def shots_folder(sock):
    """Where a shot with no path asked goes: shots/ beside the socket, as the game's own default"""
    return os.path.join(os.path.dirname(os.path.abspath(sock)), "shots")


def staged_at(path, name):
    """Whether the game's answer `path` is the shot staged under `name` in a user folder's temp/: a whole path, no '.' or
    '..' in it, its file `name` and its folder temp/. The client takes (and removes) nothing else the game names"""
    if not isinstance(path, str) or not os.path.isabs(path) or "\0" in path:
        return False
    parts = path.replace("\\", "/").split("/")
    if any(p in (".", "..") for p in parts):
        return False
    return parts[-1] == name and len(parts) >= 3 and parts[-2] == "temp"


def take_shot(stage, want):
    """The staged shot moved to `want`, the path the caller asked for: read through no symlink (the game can write the
    folder, so it could put one there), a plain file of at most SHOT_MAX bytes, written whole at `want` (.part, then a
    rename), the staged file removed either way. False when there was nothing to take. The builder's `mod shot`
    (game/crates/modtool's cmd/live.rs take_shot) is the same: a change here goes there too"""
    try:
        seen = os.lstat(stage)
        fd = os.open(stage, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_BINARY", 0))
    except OSError:
        with contextlib.suppress(OSError):
            os.unlink(stage)
        return False
    try:
        st = os.fstat(fd)
        # (Windows has no O_NOFOLLOW: the name was no symlink, nor any other reparse point (0x400,
        # FILE_ATTRIBUTE_REPARSE_POINT), when looked at, and the file opened is the one looked at)
        symlink = stat.S_ISLNK(seen.st_mode) or getattr(seen, "st_file_attributes", 0) & 0x400
        if symlink or (st.st_dev, st.st_ino) != (seen.st_dev, seen.st_ino):
            return False
        if not stat.S_ISREG(st.st_mode) or st.st_size > SHOT_MAX:
            return False
        with os.fdopen(fd, "rb") as f:
            fd = None
            data = f.read(SHOT_MAX + 1)
        if len(data) > SHOT_MAX:
            return False
        folder = os.path.dirname(os.path.abspath(want))
        if folder:
            os.makedirs(folder, exist_ok=True)
        part = want + ".part"
        with contextlib.suppress(FileNotFoundError):
            os.unlink(part)   # (one a cut write left; a symlink there is taken away, never followed)
        flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_BINARY", 0)
        with os.fdopen(os.open(part, flags, 0o644), "wb") as out:
            out.write(data)
        os.replace(part, want)
        return True
    finally:
        if fd is not None:
            os.close(fd)
        with contextlib.suppress(OSError):
            os.unlink(stage)


class Bridge:
    """One connection: requests with ids, replies matched to them, events kept for watch"""

    def __init__(self, path, timeout=10.0, session=None):
        self.path, self.next_id, self.pending = path, 0, b""
        self.shots = 0   # (shots with no path asked, moved to shots/ beside the socket)
        self.session = session
        try:
            if WINDOWS:
                name = path if path.startswith("\\\\.\\pipe\\") else "\\\\.\\pipe\\" + path
                self.sock = None
                self.pipe = open_windows_pipe(name, timeout)
            else:
                self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                self.sock.settimeout(timeout)
                self.sock.connect(path)
        except OSError as e:
            raise Failed("no game listens on %s (%s)" % (path, e.strerror or e), 2)

    def close(self):
        (self.sock or self.pipe).close()

    def send(self, obj):
        data = (json.dumps(obj, separators=(",", ":")) + "\n").encode()
        if self.sock:
            self.sock.sendall(data)
        else:
            self.pipe.write(data)

    def line(self, timeout):
        """The next line as an object; None when the game went away"""
        deadline = time.monotonic() + timeout
        while b"\n" not in self.pending:
            left = deadline - time.monotonic()
            if left <= 0:
                raise Failed("no answer from the game in %.0f s" % timeout, 3)
            try:
                if self.sock:
                    self.sock.settimeout(left)
                    chunk = self.sock.recv(65536)
                else:
                    chunk = self._pipe_read(left)
                    if chunk is None:
                        continue
            except socket.timeout:
                raise Failed("no answer from the game in %.0f s" % timeout, 3)
            except OSError:
                chunk = b""
            if not chunk:
                return None
            self.pending += chunk
        text, self.pending = self.pending.split(b"\n", 1)
        return json.loads(text.decode("utf-8", "replace"))

    def _pipe_read(self, left):
        """(Windows) what the pipe holds, after waiting up to `left` seconds for some: None for nothing yet, b"" when the
        bridge's end closed. PeekNamedPipe and then a read of only what is there: a read that blocks would hold the
        handle's writes too (one synchronous handle)"""
        import ctypes
        import msvcrt
        handle = msvcrt.get_osfhandle(self.pipe.fileno())
        avail = ctypes.c_ulong(0)
        end = time.monotonic() + min(left, 0.05)
        while True:
            if not ctypes.windll.kernel32.PeekNamedPipe(ctypes.c_void_p(handle), None, 0, None, ctypes.byref(avail), None):
                return b""
            if avail.value:
                return self.pipe.read(avail.value)
            if time.monotonic() >= end:
                return None
            time.sleep(0.002)

    def request(self, cmd, timeout=None, reply_timeout=None, **args):
        """The reply to one request (events that come meanwhile are dropped). Without a timeout the bridge's own default
        holds (for an input: 30 s plus its frames at 10 fps, so a long one can take hours): the client then waits as
        long as the bridge can (an hour at most), unless the connection ends"""
        session = getattr(self, "session", None)
        if session:
            args = session.prepare(cmd, args)
        # (a shot: staged by the game in its user folder's temp/, which a confined game writes, under the client's name,
        # and moved here to the path asked, or shots/ beside the socket, by the client, which may write it; on Windows,
        # a pipe with no folder, a shot to a path)
        stage = want = None
        if cmd == "shot":
            stage = shot_stage(self.path) or (shot_name() if WINDOWS and args.get("path") else None)
            if stage:
                want = os.path.abspath(args["path"]) if args.get("path") else None
                args = {k: v for k, v in args.items() if k != "path"}
                args["stage"] = stage
        self.next_id += 1
        rid = self.next_id
        req = {"id": rid, "cmd": cmd}
        req.update({k: v for k, v in args.items() if v is not None})
        if timeout is not None:
            req["timeout"] = timeout
        self.send(req)
        wait = (timeout if timeout is not None else 3600 if cmd in ("press", "stick", "sequence") else 60) + 10
        limit = wait if reply_timeout is None else reply_timeout
        deadline = time.monotonic() + limit
        while True:   # (one deadline: an event line that comes meanwhile does not start the wait again)
            left = deadline - time.monotonic()
            if left <= 0 and b"\n" not in self.pending:
                raise Failed("no answer from the game in %.0f s" % limit, 3)
            msg = self.line(max(0, left))
            if msg is None:
                if cmd == "quit":
                    return {"id": rid, "ok": True, "quitting": True}
                raise Failed("the game closed the connection", 2)
            if msg.get("id") == rid and "ok" in msg:
                if stage:
                    staged = msg.get("path")
                    if msg.get("ok") and not staged_at(staged, stage):
                        msg = {"id": rid, "ok": False, "frame": msg.get("frame"), "error": "shot_refused",
                               "message": "the game named %r, not its temp/ folder's %s: not taken" % (staged, stage)}
                    elif msg.get("ok"):
                        if want is None:
                            self.shots += 1
                            want = os.path.join(shots_folder(self.path), "shot_%04d_f%06d.png" %
                                                (self.shots, int(msg.get("present") or 0)))
                        if not take_shot(staged, want):
                            msg = {"id": rid, "ok": False, "frame": msg.get("frame"), "error": "shot_missing",
                                   "message": "the game said the shot was written, but %s held no picture" % staged}
                        else:
                            msg = dict(msg, path=want, game_path=staged)
                if session and msg.get("ok"):
                    session.record(cmd, msg)
                return msg


def check(reply):
    if not reply.get("ok"):
        code = 3 if reply.get("error") == "timeout" else 1
        raise Failed("%s: %s" % (reply.get("error", "error"), reply.get("message", "")), code)
    return reply


# What every run a tool starts (start_session, tours/drive.py start_game) has unless its caller's env says otherwise:
# the Discord status system mod off (HOS_SYSTEM_MODS_OFF=discord), so no test run sets a live status on the PC's
# Discord. A player's game is untouched: only these starts set it
TEST_RUN_ENV = {"HOS_SYSTEM_MODS_OFF": "discord"}


def test_run_env(env):
    """env (the caller's changes, or a whole environment) with TEST_RUN_ENV's names it does not set"""
    out = dict(env or {})
    for k, v in TEST_RUN_ENV.items():
        out.setdefault(k, v)
    return out


# (the game's program by an older build's name, before it was longshot-game: runtimes built before the mod API (#2822),
# which dev PCs still keep warm; drop it once none is in use)
OLD_GAME_EXE = "claysong.exe" if WINDOWS else "claysong"
GAME_NAMES = (GAME_EXE, OLD_GAME_EXE)


def program_name(game):
    """The name of game folder game's own program, GAME_EXE or an older build's OLD_GAME_EXE: the one its claysong_build.json
    lists among its files (the builder's record, a dev.py runtime's too), else the one there (GAME_EXE first); GAME_EXE when
    none says"""
    try:
        with open(os.path.join(game, "claysong_build.json"), encoding="utf-8") as f:
            listed = json.load(f).get("files")
    except (OSError, ValueError, AttributeError):
        listed = None
    if isinstance(listed, dict):
        for name in GAME_NAMES:
            if name in listed:
                return name
    for name in GAME_NAMES:
        if os.path.isfile(os.path.join(game, name)):
            return name
    return GAME_EXE


def game_exe(game, exe=None):
    """The game folder's own program, where the builder puts it (build-driver's game_program): `longshot-game` (`.exe`
    on Windows), or an older build's `claysong` (program_name)"""
    if exe:
        return os.path.abspath(exe)
    return os.path.join(game, program_name(game))


def utc_now():
    return time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())


def process_start(pid):
    """A live process's birth identity, not just its reusable pid; None for a dead process (including a Linux zombie)"""
    if not pid:
        return None
    if WINDOWS:
        import ctypes
        from ctypes import wintypes
        k = ctypes.WinDLL("kernel32", use_last_error=True)
        k.OpenProcess.restype = wintypes.HANDLE
        k.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
        k.GetProcessTimes.argtypes = [wintypes.HANDLE] + [ctypes.POINTER(wintypes.FILETIME)] * 4
        k.WaitForSingleObject.argtypes = [wintypes.HANDLE, wintypes.DWORD]
        k.CloseHandle.argtypes = [wintypes.HANDLE]
        h = k.OpenProcess(0x100000 | 0x1000, False, pid)   # (SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION)
        if not h:
            return None
        try:
            times = [wintypes.FILETIME() for _ in range(4)]
            if k.WaitForSingleObject(h, 0) != 258 or not k.GetProcessTimes(h, *[ctypes.byref(t) for t in times]):
                return None
            return {"clock": "windows-filetime", "ticks": (times[0].dwHighDateTime << 32) | times[0].dwLowDateTime}
        finally:
            k.CloseHandle(h)
    try:
        fields = Path("/proc/%d/stat" % pid).read_text().rsplit(")", 1)[1].split()
        if fields[0] in ("Z", "X"):
            return None
        return {"clock": "linux-start-ticks", "ticks": int(fields[19]),
                "boot": Path("/proc/sys/kernel/random/boot_id").read_text().strip()}
    except (OSError, ValueError, IndexError):
        return None


def same_process(pid, birth):
    return birth is not None and process_start(pid) == birth


def owners_alive(info):
    return any(same_process(**info[name]) for name in ("owner", "launcher") if info.get(name))


def wait_owners(session, timeout=15):
    deadline = time.monotonic() + timeout
    while owners_alive(session.info()):
        if time.monotonic() >= deadline:
            raise Failed("game exited, but its owner or wrapper has not exited: %s" % session.folder, 3)
        time.sleep(0.02)


def write_json(path, value):
    tmp = Path(str(path) + "." + uuid.uuid4().hex + ".tmp")
    try:
        with tmp.open("x", encoding="utf-8") as f:
            json.dump(value, f, indent=2)
            f.write("\n")
        os.replace(tmp, path)
    finally:
        tmp.unlink(missing_ok=True)


@contextlib.contextmanager
def run_lock(folder):
    """Only a manifest update holds this lock; never a bridge request or a process wait"""
    with (Path(folder) / "manifest.lock").open("r+b") as f:
        if WINDOWS:
            import msvcrt
            msvcrt.locking(f.fileno(), msvcrt.LK_LOCK, 1)
        else:
            import fcntl
            fcntl.flock(f, fcntl.LOCK_EX)
        try:
            yield
        finally:
            f.seek(0)
            if WINDOWS:
                msvcrt.locking(f.fileno(), msvcrt.LK_UNLCK, 1)
            else:
                fcntl.flock(f, fcntl.LOCK_UN)


def dev_home():
    """This PC's development folder (scripts/devtools/common.py dev_home, `dev.py paths`), loaded by its path: this client
    imports nothing of the checkout's"""
    spec = importlib.util.spec_from_file_location(
        "devtools_common", os.path.join(os.path.dirname(os.path.abspath(__file__)), "devtools", "common.py"))
    common = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(common)
    return Path(common.dev_home())


def runs_root():
    """Where start_session makes a run folder when it is given neither run nor root: runs/control in the development
    folder (the one place that says so)"""
    return dev_home() / "runs" / "control"


@session_call
def list_runs(root=None):
    root = Path(root) if root else runs_root()
    return [Session(p.parent).info() for p in sorted(root.glob("*/manifest.json"))]


class Session:
    """A durable run created by this client; a surviving supervisor, not an attaching caller, owns its process"""

    @session_call
    def __init__(self, folder):
        self.folder = Path(folder).resolve()
        self.manifest = self.folder / "manifest.json"

    @session_call
    def info(self):
        with run_lock(self.folder):
            return self._read()

    def _read(self):
        with self.manifest.open(encoding="utf-8") as f:
            value = json.load(f)
        if value.get("schema_version") != MANIFEST_VERSION:
            raise Failed("unsupported run manifest version", 2)
        return value

    @session_call
    def update(self, **fields):
        with run_lock(self.folder):
            value = self._read()
            value.update(fields)
            write_json(self.manifest, value)
        return value

    @classmethod
    @session_call
    def attach(cls, folder):
        session = cls(folder)
        session.require_live()
        return session

    @session_call
    def require_live(self):
        info = self.info()
        if not same_process(info["pid"], info["process_start"]):
            raise Failed("run's game is gone or its pid was reused: %s" % self.folder, 2)
        return info

    @session_call
    def connect(self, timeout=10):
        return Bridge(self.require_live()["socket"], timeout, session=self)

    def prepare(self, cmd, args):
        args = dict(args)
        if cmd in ("press", "stick", "sequence") and args.get("exclusive") is None:
            if self.info()["profile"] == "test":
                args["exclusive"] = True
        if cmd == "shot" and not args.get("path"):
            args["path"] = str(self.folder / "shots" / ("shot-" + uuid.uuid4().hex + ".png"))
        return args

    def record(self, cmd, reply):
        if cmd != "shot":
            return
        # (Only metadata from the reply: an untrusted game must not make the client open an arbitrary file)
        artifact = {k: reply.get(k) for k in ("path", "frame", "present", "width", "height")}
        artifact["kind"] = "shot"
        with run_lock(self.folder):
            value = self._read()
            value["artifacts"].append(artifact)
            write_json(self.manifest, value)

    @session_call
    def request(self, cmd, timeout=None, **args):
        b = self.connect()
        try:
            return check(b.request(cmd, timeout=timeout, **args))
        finally:
            b.close()

    @session_call
    def finish(self):
        """Mark an orphaned, dead run; only its supervisor can know an exit code"""
        with run_lock(self.folder):
            info = self._read()
            if same_process(info["pid"], info["process_start"]) or owners_alive(info):
                raise Failed("run still has a live game or owner; use stop", 2)
            if info["state"] not in ("finished", "failed"):
                info.update(state="finished", ended_at=utc_now(), stop_method="observed-exit", save_drain="unknown",
                            process_exited=True)
                write_json(self.manifest, info)
        remove_socket_dir(info)
        return info

    @session_call
    def stop(self, timeout=10, terminate=False):
        """Ask the original supervisor to quit and reap its child; never signal a pid read from a manifest"""
        if not math.isfinite(timeout) or timeout <= 0:
            raise Failed("stop timeout must be positive seconds", 2)
        request = None
        with run_lock(self.folder):
            info = self._read()
            if info["state"] not in ("finished", "failed"):
                if not same_process(**info["owner"]):
                    raise Failed("the run's owner is gone; an attached client will not kill its game", 2)
                if not same_process(info["pid"], info["process_start"]):
                    raise Failed("run's game is gone or its pid was reused", 2)
                if info.get("stop_request"):
                    raise Failed("a stop is already being waited for", 2)
                request = {"id": uuid.uuid4().hex, "timeout": timeout, "terminate": terminate,
                           "pid": info["pid"], "process_start": info["process_start"]}
                info["stop_request"] = request
                write_json(self.manifest, info)
        deadline = time.monotonic() + timeout + 15
        while True:
            info = self.info()
            if info["state"] in ("finished", "failed"):
                wait_owners(self, max(0, deadline - time.monotonic()))
                return info
            result = info.get("stop_result", {})
            if request and result.get("id") == request["id"] and not result.get("process_exited"):
                return info
            if not same_process(**info["owner"]):
                raise Failed("run owner ended without an exit receipt; inspect the run and use finish", 2)
            if time.monotonic() >= deadline:
                raise Failed("no stop receipt yet: %s (the run remains owned)" % self.folder, 3)
            time.sleep(0.05)

    @session_call
    def log(self, lines=100, since=None, limit=65536):
        """A byte cursor into this run's append-only UTF-8 log; every read and returned text is bounded"""
        if not 1 <= limit <= LOG_LIMIT or not 0 <= lines <= 10000 or (since is not None and since < 0):
            raise Failed("log: bytes 1..1048576, lines 0..10000, cursor >= 0", 2)
        info = self.info()
        with open(info["log"], "rb") as f:
            size = os.fstat(f.fileno()).st_size
            if since is not None and since > size:
                raise Failed("log cursor is past the end (the file was truncated?)", 2)
            start = max(0, size - limit) if since is None else since
            f.seek(start)
            data = f.read(min(limit, size - start))
        cursor = start + len(data)
        decoder = codecs.getincrementaldecoder("utf-8")(errors="replace")
        text = decoder.decode(data, final=cursor == size and info["state"] in ("finished", "failed"))
        cursor -= len(decoder.getstate()[0])   # (at most three trailing bytes: the next read starts before them)
        if since is None:
            if start:
                text = text.partition("\n")[2]   # (a clipped first line, possibly starting inside a character)
            text = "".join(text.splitlines(keepends=True)[-lines:]) if lines else ""
        return {"text": text, "cursor": cursor, "start": start,
                "more": cursor < size, "truncated": start > 0 if since is None else False}

    @session_call
    def expect_log(self, text, since, timeout=10, regex=False, limit=65536):
        if not text or len(text) > 4096 or not math.isfinite(timeout) or timeout <= 0:
            raise Failed("log expect: a pattern of 1..4096 characters and a positive timeout", 2)
        try:
            pattern = re.compile(text) if regex else None
        except re.error as e:
            raise Failed("log regex: %s" % e, 2)
        deadline, cursor, pending = time.monotonic() + timeout, since, ""
        while True:
            part = self.log(since=cursor, limit=limit)
            pending += part["text"]
            if (pattern.search(pending) if pattern else text in pending):
                return dict(part, text=pending[-limit:], matched=True)
            pending = pending[-limit:]
            advanced = part["cursor"] != cursor
            cursor = part["cursor"]
            if time.monotonic() >= deadline:
                raise Failed("log expect timed out after cursor %d: %s" % (since, text), 3)
            if not part["more"] or not advanced:
                time.sleep(0.05)


# (a line that says the run is lost: a host FATAL, an unhandled exception; the start's wait ends on it at once instead of
# at its timeout. A mod that did not start is not one here: the game plays on; game-tests and scenarios watch for theirs)
FAULT_LINE = re.compile(rb"\bFATAL:|unhandled exception")


def log_fault(path, start=0):
    """The first fault line of the log at path from byte start on (FAULT_LINE), and the offset of the end of its last whole
    line read: (line or None, offset)"""
    if not path:
        return None, start
    try:
        with open(path, "rb") as f:
            f.seek(start)
            data = f.read(1 << 22)
    except OSError:
        return None, start
    whole = data[:data.rfind(b"\n") + 1]
    for line in whole.splitlines():
        if FAULT_LINE.search(line):
            return line.decode("utf-8", "replace").strip(), start + len(whole)
    return None, start + len(whole)


def ready_status(reply, level):
    if not reply.get("ok"):
        return False
    if level == "bridge":
        return True
    if reply.get("frame", 0) < 1:
        return False
    if level == "present":
        return True
    game = reply.get("game") or {}
    return reply.get("state") == "play" and not reply.get("stalled", True) and game.get("event") is False \
        and game.get("loading") is False


class DisplayFailed(Failed):
    """gamescope exited, or showed no present within its wait, before the game's first frame: the run starts again bare"""


def wait_ready(session, level, timeout, process, present_timeout=None, log_start=0):
    """The first status reply that meets level. With present_timeout (a run under gamescope), an exit before the first
    present, or no present within present_timeout seconds, raises DisplayFailed instead"""
    presented = False

    def check_exit():
        code = process.poll()
        if code is not None:
            if present_timeout is not None and not presented:
                raise DisplayFailed("gamescope exited %d before the game's first present" % code, 2)
            raise Failed("game exited %d before ready=%s" % (code, level), 2)

    start = time.monotonic()
    deadline, last = start + timeout, "no status reply"
    log, seen = session.info().get("log"), log_start
    while True:
        check_exit()
        if present_timeout is not None and not presented and time.monotonic() - start >= present_timeout:
            raise DisplayFailed("no present under gamescope within %g s" % present_timeout, 3)   # (also before testing the deadline: an already-exited child is not a readiness timeout)
        fault, seen = log_fault(log, seen)
        if fault:
            raise Failed("the game failed before ready=%s: %s" % (level, fault), 2)
        if (session.folder / "cancel").exists():
            raise Failed("launch cancelled while waiting for readiness", 3)
        left = deadline - time.monotonic()
        if left <= 0:
            check_exit()   # (the child may have exited between the poll and the deadline check)
            raise Failed("ready=%s timed out: %s; see %s" % (level, last, session.info()["log"]), 3)
        b, reply = None, None
        try:
            b = Bridge(session.info()["socket"], min(1, left))
            reply = b.request("status", reply_timeout=max(0, min(1, deadline - time.monotonic())))
            last = "state=%s frame=%s game=%s" % (reply.get("state"), reply.get("frame"), reply.get("game"))
        except Failed as e:
            last = str(e)
        finally:
            if b:
                b.close()
        check_exit()   # (a connection failure or reply can arrive after the child exited)
        if reply is not None and reply.get("ok") and reply.get("frame", 0) >= 1:
            presented = True
        if reply is not None and ready_status(reply, level):
            return reply
        time.sleep(min(0.05, max(0, deadline - time.monotonic())))


def stop_child(process, info, timeout, terminate):
    deadline, method, error = time.monotonic() + timeout, "quit", None
    b = None
    try:
        b = Bridge(info["socket"], min(timeout, 1))
        check(b.request("quit", reply_timeout=max(0.001, deadline - time.monotonic())))
    except (Failed, OSError) as e:
        error = str(e)
    finally:
        if b:
            b.close()
    try:
        process.wait(timeout=max(0, deadline - time.monotonic()))
    except subprocess.TimeoutExpired:
        if process.poll() is None:   # (wait can lose the race to an exit at its deadline)
            if not terminate:
                return {"method": "quit-timeout", "process_exited": False, "forced": False,
                        "save_drain": "unsupported", "error": error}
            method = terminate_child(process)
    return {"method": method, "process_exited": True, "forced": method in ("terminate", "kill"), "exit_code": process.returncode,
            "save_drain": "unsupported", "error": error}


def terminate_child(process):
    # (Only a Popen child held by its original owner, never os.kill(manifest["pid"]))
    if process.poll() is not None:
        return "already-exited"
    process.terminate()
    try:
        process.wait(timeout=5)
        return "terminate"
    except subprocess.TimeoutExpired:
        if process.poll() is None:
            process.kill()
            process.wait()
            return "kill"
        return "terminate"


def supervise(folder):
    session, process = Session(folder), None
    info = session.update(owner={"pid": os.getpid(), "birth": process_start(os.getpid())}, state="starting")
    method, error, code = "exit", None, 0
    try:
        if (session.folder / "cancel").exists():
            raise Failed("launch cancelled before admission", 3)
        env = dict(os.environ, **info["environment"])
        # (decided here, inside the queue's job, whose mode the run's environment now says)
        headless = env.get("HOS_HEADLESS", "0") not in ("", "0")
        prefix, note = gamescope_plan(headless, info["command"], env)

        def launch(prefix, note):
            # (under gamescope, its own environment; bare, the caller's as it came: the fallback never keeps what
            #  gamescope_env changed)
            with open(info["log"], "ab", buffering=0) as out:
                if note:
                    out.write(("claysong_bridge: %s\n" % note).encode())
                at = out.tell()
                child = subprocess.Popen(prefix + info["command"], cwd=info["cwd"],
                                         env=gamescope_env(env) if prefix else env, stdin=subprocess.DEVNULL,
                                         stdout=out, stderr=subprocess.STDOUT, close_fds=True)
            return child, at

        session.update(display="gamescope-headless" if prefix else "headless" if headless else "windowed",
                       display_command=prefix or None)
        process, at = launch(prefix, note)
        birth = process_start(process.pid)
        info = session.update(pid=process.pid, process_start=birth, started_at=utc_now())
        try:
            reply = wait_ready(session, info["ready"], info["ready_timeout"], process,
                               gamescope_present_timeout(env, info["ready_timeout"]) if prefix else None, at)
        except DisplayFailed as e:
            terminate_child(process)
            process.wait()
            session.update(display="windowed", display_command=None, display_fallback=str(e))
            process, at = launch([], "gamescope failed (%s): running windowed" % e)
            birth = process_start(process.pid)
            info = session.update(pid=process.pid, process_start=birth, started_at=utc_now())
            reply = wait_ready(session, info["ready"], info["ready_timeout"], process, None, at)
        session.update(state="running", ready_reply=reply)
        while process.poll() is None:
            info = session.info()
            request = info.get("stop_request")
            if request:
                if request["pid"] != process.pid or request["process_start"] != birth:
                    result = {"method": "refused", "process_exited": False, "error": "process identity changed"}
                else:
                    session.update(state="stopping")
                    result = stop_child(process, info, request["timeout"], request["terminate"])
                method = result["method"]
                session.update(stop_result=dict(result, id=request["id"]), stop_request=None,
                               state="stopping" if result["process_exited"] else "running")
            if (session.folder / "cancel").exists():
                method = "cancel-" + terminate_child(process)
            time.sleep(0.05)
    except BaseException as e:
        error, code = str(e), e.code if isinstance(e, Failed) else 2
        if process is not None:
            method = "startup-" + terminate_child(process)
    finally:
        remove_socket_dir(session.update(state="failed" if error else "finished", error=error, error_code=code,
                                         ended_at=utc_now(), exit_code=process.wait() if process is not None else None,
                                         stop_method=method, process_exited=True, save_drain="unsupported"))
    return code


# (the one account the runtime has, host/nn_applet.c user_uid: its saves are <data>/claysong/save/<this>)
SAVE_USER = "5a3c9e1f0b7d24680000000000000001"


def slot_name(text):
    """03, 3 or slot_03 -> slot_03"""
    t = text[5:] if text.lower().startswith("slot_") else text
    if not t.isdigit() or len(t) > 2:
        raise Failed("--slot: a slot number, 03 or slot_03", 2)
    return "slot_%02d" % int(t)


def plain_tree(path, flag="--save"):
    """Refused (Failed) when path or anything under it is a symlink or not a plain file or folder: a save from elsewhere could
    hold a symlink to one of this user's files, which the copy would read and the game then write through"""
    for top, dirs, files in os.walk(path):
        for n in [top] + [os.path.join(top, d) for d in dirs] + [os.path.join(top, f) for f in files]:
            st = os.lstat(n)
            if not (stat.S_ISDIR(st.st_mode) or stat.S_ISREG(st.st_mode)) or \
                    getattr(st, "st_file_attributes", 0) & getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0):
                raise Failed("%s: %s is a symlink or not a plain file: refused" % (flag, n), 2)


def plain_save_dirs(root, flag="--save"):
    """The two entries the copier creates must be directories, not links; /home or a data root may itself be a symlink"""
    for path in (Path(root) / "save", Path(root) / "save" / SAVE_USER):
        try:
            st = path.lstat()
        except FileNotFoundError:
            continue
        if not stat.S_ISDIR(st.st_mode) or getattr(st, "st_file_attributes", 0) & getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0):
            raise Failed("%s: %s is a symlink or not a plain folder: refused" % (flag, path), 2)


@session_call
def copy_save(src, saves, slot=None):
    """A save folder (account.sav, option.sav, slot_NN/) copied to where the game reads it in a profile's saves folder
    (<profile>/saves: host/save_dir.h); with slot, that slot alone (so Continue loads it). The source is only read, and
    holds plain files and folders only (no links). Returns the destination"""
    src = os.path.abspath(src)
    if os.path.islink(src) or not os.path.isdir(src):
        raise Failed("--save: %s is not a folder" % src, 2)
    plain_tree(src)
    names = os.listdir(src)
    slots = sorted(n for n in names if n.startswith("slot_") and os.path.isdir(os.path.join(src, n)))
    if not slots or not ({"account.sav", "option.sav"} & set(names)):
        raise Failed("--save: %s does not look like a save folder (account.sav or option.sav, and slot_NN folders): "
                     "it is <data>/claysong/save/<user id>" % src, 2)
    if slot is not None:
        slot = slot_name(slot)
        if slot not in slots:
            raise Failed("--save: %s has no %s (it has %s)" % (src, slot, ", ".join(slots)), 2)
    entries = [(os.path.join(src, n), n) for n in names
               if (n.startswith("slot_") and os.path.isdir(os.path.join(src, n)) and (slot is None or n == slot)) or
               os.path.isfile(os.path.join(src, n))]
    return place_save(entries, [src], saves, "--save")


def place_save(entries, sources, saves, flag):
    """entries ([(file or folder, its name in the save)]) copied into the save folder of a profile's saves folder (saves:
    <profile>/saves, where the game keeps them, host/save_dir.h), which must be empty; none of sources (the folders they
    come from) may hold it or be in it. Returns the destination"""
    import shutil
    root = os.path.abspath(saves)
    dest = os.path.join(root, "save", SAVE_USER)
    plain_save_dirs(root, flag)
    dest_real = os.path.normcase(os.path.realpath(dest))
    for src in sources:
        source_real = os.path.normcase(os.path.realpath(src))
        try:
            overlap = os.path.commonpath([source_real, dest_real]) in (source_real, dest_real)
        except ValueError:   # (different Windows drives cannot overlap)
            overlap = False
        if overlap:
            raise Failed("%s: source and destination must be separate plain folders" % flag, 2)
    if os.path.exists(dest) and os.listdir(dest):
        raise Failed("%s: %s already holds saves: give an empty profile (or none: the run folder's own)" % (flag, dest), 2)
    os.makedirs(dest, exist_ok=True)
    for p, n in entries:
        if os.path.isdir(p):
            shutil.copytree(p, os.path.join(dest, n), symlinks=True)   # (none: plain_tree; never followed)
        else:
            shutil.copy2(p, os.path.join(dest, n), follow_symlinks=False)
    return dest


# Saves in the repository (assets/saves, CONTRIBUTING.md; scripts/claysong_saves.py scrub and check-repo-saves):
# <name>/{README.md, slot_00/{progress.sav, caption.sav}} only: account.sav and option.sav are never shipped (the game
# makes them when it loads a slot on its own)
CHECKOUT = Path(__file__).resolve().parents[1]
REPO_SAVE_NAME = re.compile(r"[a-z0-9][a-z0-9-]{0,47}")
REPO_SAVE_FILES = {"README.md": "file", "slot_00": "dir"}
REPO_SLOT_FILES = {"progress.sav": "file", "caption.sav": "file"}


def repo_saves_dir(repo=None):
    return os.path.join(os.path.abspath(repo) if repo else str(CHECKOUT), "assets", "saves")


def repo_save_names(repo=None):
    root = repo_saves_dir(repo)
    try:
        names = os.listdir(root)
    except OSError:
        return []
    return sorted(n for n in names if REPO_SAVE_NAME.fullmatch(n) and not os.path.islink(os.path.join(root, n)) and
                  os.path.isdir(os.path.join(root, n)))


def only_files(folder, wanted, label):
    """folder holds exactly wanted ({name: 'file' or 'dir'}), as plain files and folders (plain_tree ran first)"""
    have = set(os.listdir(folder))
    extra, missing = sorted(have - set(wanted)), sorted(set(wanted) - have)
    wrong = sorted(n for n in have & set(wanted) if os.path.isdir(os.path.join(folder, n)) != (wanted[n] == "dir"))
    if extra or missing or wrong:
        raise Failed("--repo-save: %s is not a repo save's layout (%s): refused" % (label, "; ".join(
            x for x in ("not expected: " + ", ".join(extra) if extra else "", "missing: " + ", ".join(missing) if missing
                        else "", "not the right kind: " + ", ".join(wrong) if wrong else "") if x)), 2)


@session_call
def copy_repo_save(name, saves, repo=None):
    """The repo save `name` (in the checkout's assets/saves, or repo's) copied into a profile's saves folder, as copy_save
    does: the save's slot_00 alone (the game makes account.sav and option.sav itself). Only the expected files, no links;
    a _profile folder beside the saves (an old layout, with someone's account.sav and option.sav) is refused. Returns the
    destination"""
    root = repo_saves_dir(repo)
    known = repo_save_names(repo)
    if not REPO_SAVE_NAME.fullmatch(name or "") or name not in known:
        raise Failed("--repo-save: no repo save %r in %s (%s)" % (name, root, "it has: " + ", ".join(known) if known else
                                                                   "it has none"), 2)
    save, profile = os.path.join(root, name), os.path.join(root, "_profile")
    if os.path.islink(root) or not os.path.isdir(root):
        raise Failed("--repo-save: %s is not a folder" % root, 2)
    if os.path.lexists(profile):
        raise Failed("--repo-save: %s is not shipped any more (account.sav and option.sav are made by the game): "
                     "refused" % profile, 2)
    plain_tree(save, "--repo-save")
    only_files(save, REPO_SAVE_FILES, save)
    only_files(os.path.join(save, "slot_00"), REPO_SLOT_FILES, os.path.join(save, "slot_00"))
    return place_save([(os.path.join(save, "slot_00"), "slot_00")], [save], saves, "--repo-save")


# (a profile the way the game plays it: docs/dev/reference/profiles.md, host/claysong_profile.h)
PROFILE_FILE, PROFILE_SAVES = "profile.json", "saves"
PROFILE_SETTINGS = os.path.join("settings", "settings.toml")
# (an older Claysong's longshot_options.ini lines: the game reads them once into settings.toml)
PROFILE_SETTINGS_OLD = os.path.join("settings", "settings.ini")
# (where those lines go: the profile's top settings.ini, from before the settings/ folder, which main's game reads and this
# one's builder moves into settings/settings.ini once (build_core::settings_folder), so dev.py ab's main side runs the
# same settings)
PROFILE_SETTINGS_TOP = "settings.ini"


@session_call
def make_profile(folder, name="run", options=None):
    """A profile for one run at folder, the only place the game takes its settings, saves and start slot from
    (LONGSHOT_PROFILE): profile.json ({"v": 1, "name": name}) when it has none, the run's settings copied from options
    when given (a settings.toml as the profile's settings/settings.toml; a longshot_options.ini's lines as its top
    settings.ini, which the game moves to settings/settings.ini and reads once into settings.toml), and saves/. A folder of the caller's own keeps
    what it holds, but its settings are never written over. Returns the folder, whole"""
    import shutil
    folder = os.path.abspath(folder)
    os.makedirs(os.path.join(folder, PROFILE_SAVES), exist_ok=True)
    if not os.path.exists(os.path.join(folder, PROFILE_FILE)):
        write_json(Path(folder) / PROFILE_FILE, {"v": 1, "name": name})
    if options:
        for have in (PROFILE_SETTINGS, PROFILE_SETTINGS_OLD, PROFILE_SETTINGS_TOP):
            if os.path.lexists(os.path.join(folder, have)):
                raise Failed("options: %s has its settings already (%s): not written over"
                             % (folder, os.path.join(folder, have)), 2)
        if not os.path.isfile(options):
            raise Failed("options: %s is not a file" % options, 2)
        settings = os.path.join(folder, PROFILE_SETTINGS if options.endswith(".toml") else PROFILE_SETTINGS_TOP)
        os.makedirs(os.path.dirname(settings), exist_ok=True)
        shutil.copyfile(options, settings)
    return folder


# (the queue's modes whose runs are numbers: never under gamescope, which adds its own compositing and frame pacing)
MEASURED_MODES = ("timing", "timing-cpu", "profile")


BUILDER_NAMES = (("longshot-builder.exe", "Longshot.exe") if WINDOWS else
                 ("longshot-builder", "Claysong", "Claysong.x86_64"))   # (Claysong.x86_64: an older install's name)


def builder_for(game, environ=None):
    """The longshot-builder that starts game folder game's GAME_EXE (`longshot-builder game <program> [args]`: the game
    refuses any other start): CLAYSONG_BUILD's program; else the one a runtime's dev_packs.json names (dev.py rt's);
    else one beside the folder or up to two folders above it (a base's or pack's longshot-builder beside game/, a version
    folder's Claysong above builds/<build>/); else longshot-builder on PATH. Failed when there is none"""
    env = os.environ if environ is None else environ
    named = env.get("CLAYSONG_BUILD")
    if named:
        if not os.path.isfile(named):
            raise Failed("CLAYSONG_BUILD names %s, which is not there" % named, 2)
        return os.path.abspath(named)
    found = own_builder(game) or shutil.which("longshot-builder")
    if found:
        return found
    raise Failed("no longshot-builder to start the game in %s with (only the builder starts it): set CLAYSONG_BUILD to "
                 "one" % game, 2)


def own_builder(game):
    """The longshot-builder game folder game carries itself: the one its dev_packs.json names (dev.py rt's), else
    one beside it or up to two folders above it. None when it has none"""
    try:
        with open(os.path.join(game, "dev_packs.json"), encoding="utf-8") as f:
            made = json.load(f).get("builder")
        if isinstance(made, str) and os.path.isfile(made):
            return made
    except (OSError, ValueError, AttributeError):
        pass
    folder = os.path.abspath(game)
    for _ in range(3):
        for name in BUILDER_NAMES:
            if os.path.isfile(os.path.join(folder, name)):
                return os.path.join(folder, name)
        folder = os.path.dirname(folder)
    return None


def game_command(game, program, args=(), environ=None):
    """The command that starts program with args: a game folder's GAME_EXE through builder_for(game)'s `game` (it refuses
    any other start); an older build's OLD_GAME_EXE (main's, before the mod API: it started itself, with no builder)
    through the builder its own folder carries, else as it is, never through CLAYSONG_BUILD's (another tree's builder,
    for this tree's runtimes); any other program (a test's stand-in, a wrapper that plays through a builder itself) as
    it is"""
    name = os.path.basename(program)
    if name not in GAME_NAMES:
        return [program] + list(args)
    if name == OLD_GAME_EXE and name != GAME_EXE:
        builder = own_builder(game)
        # (Windows' Longshot.exe is a builder's name, and the old program's on a file system that ignores case)
        if builder and os.path.normcase(os.path.abspath(builder)) == os.path.normcase(os.path.abspath(program)):
            builder = None
        return ([builder, "game"] if builder else []) + [program] + list(args)
    return [builder_for(game, environ), "game", program] + list(args)


def starts_itself(command):
    """Whether command starts an older build's OLD_GAME_EXE as it is, with no builder's `game` (game_command): a game that
    starts itself again on a restart, outside the builder"""
    program = game_program(command)
    return bool(command) and program == command[0] and os.path.basename(program or "") == OLD_GAME_EXE != GAME_EXE


def builder_program(command):
    """The builder command starts the game with (`<builder> game <program> ...`), None when it starts the game itself
    (a test's stand-in executable)"""
    if len(command) >= 3 and command[1] == "game" and os.path.basename(command[0]) in BUILDER_NAMES:
        return command[0]
    return None


def game_program(command):
    """The game's program in command: what follows a builder's `game` (and its --wait-for-debugger), else command[0]"""
    if len(command) >= 3 and command[1] == "game" and os.path.basename(command[0]) in BUILDER_NAMES:
        rest = command[2:]
        if rest and rest[0] == "--wait-for-debugger":
            rest = rest[1:]
        return rest[0] if rest else None
    return command[0] if command else None


def real_game(command):
    """True when command starts a built game: its program is named GAME_EXE (longshot-game) and is a native executable
    (ELF), not a script or an interpreter. A test's fake game never is, whatever its environment"""
    program = game_program(command or [])
    if not program:
        return False
    if os.path.basename(program) not in GAME_NAMES or not os.path.isfile(program):
        return False
    try:
        with open(program, "rb") as f:
            return f.read(4) == b"\x7fELF"
    except OSError:
        return False


def gamescope_plan(headless, command, environ=None, which=shutil.which):
    """The argv a windowed run of the real game (real_game) is started under so it shows on no desktop and several can
    run side by side: `gamescope --backend headless` (a nested compositor with no output), inside a shared job of the
    PC's queue (CLAYSONG_JOB_MODE=shared) on Linux. CLAYSONG_GAMESCOPE=0 never, =1 for any windowed run of the game but a
    measured one; CLAYSONG_GAMESCOPE_SIZE=WxH (1920x1080). Returns (prefix, note): prefix [] for a headless run, a
    measured mode, a fake game or none of that; note the one log line saying why a wanted gamescope is not used, or None"""
    env = os.environ if environ is None else environ
    want = env.get("CLAYSONG_GAMESCOPE", "")
    mode = env.get("CLAYSONG_JOB_MODE", "")
    if headless or WINDOWS or want == "0" or mode in MEASURED_MODES or (want != "1" and mode != "shared") \
            or not real_game(command):
        return [], None
    program = which("gamescope")
    if not program:
        return [], "gamescope is not installed: running windowed"
    m = re.fullmatch(r"(\d{3,5})x(\d{3,5})", env.get("CLAYSONG_GAMESCOPE_SIZE", "1920x1080"))
    w, h = m.groups() if m else ("1920", "1080")
    return [program, "--backend", "headless", "-W", w, "-H", h, "-w", w, "-h", h, "--"], None


def gamescope_env(environ):
    """The environment a game under gamescope is started with: environ (left as it is) without the desktop's Wayland
    socket, and SDL on X11, so the game's SDL takes gamescope's Xwayland and nothing reaches the desktop. Only the run
    under gamescope has it: the windowed fallback is started with environ itself"""
    out = {k: v for k, v in environ.items() if k != "WAYLAND_DISPLAY"}
    out.update(SDL_VIDEO_DRIVER="x11", SDL_VIDEODRIVER="x11")
    return out


def gamescope_present_timeout(environ, ready_timeout):
    """How long a run under gamescope waits for the game's first present before it starts again bare:
    CLAYSONG_GAMESCOPE_TIMEOUT seconds (60), at most the run's readiness timeout"""
    try:
        t = float(environ.get("CLAYSONG_GAMESCOPE_TIMEOUT", "60"))
    except ValueError:
        t = 60.0
    return min(t, float(ready_timeout))


SOCKET_PREFIX = "hctl-"
SOCKET_NAME = "control.sock"
SOCKET_DIR_STALE = 24 * 3600


def remove_socket_dir(info):
    """The control socket's folder a session made (its manifest's socket_dir, hctl-*) taken away with its socket, once
    the run is over: left, each run's stayed in the runtime folder (thousands, and the game's sandbox looks at a bounded
    number of its entries)"""
    folder = (info or {}).get("socket_dir")
    if not folder or not os.path.basename(folder).startswith(SOCKET_PREFIX):
        return
    with contextlib.suppress(OSError):
        os.unlink(os.path.join(folder, SOCKET_NAME))
    with contextlib.suppress(OSError):
        os.rmdir(folder)


def sweep_socket_dirs(runtime, now=None):
    """Stale hctl-* folders an older run left in runtime: older than a day and empty, or holding only a control socket
    nobody listens on, removed; anything else left alone. The number removed"""
    now = time.time() if now is None else now
    removed = 0
    try:
        entries = list(os.scandir(runtime))
    except OSError:
        return 0
    for e in entries:
        if not e.name.startswith(SOCKET_PREFIX):
            continue
        try:
            if not e.is_dir(follow_symlinks=False) or now - e.stat(follow_symlinks=False).st_mtime < SOCKET_DIR_STALE:
                continue
            inside = os.listdir(e.path)
        except OSError:
            continue
        if inside and (inside != [SOCKET_NAME] or socket_listens(os.path.join(e.path, SOCKET_NAME))):
            continue
        remove_socket_dir({"socket_dir": e.path})
        removed += not os.path.lexists(e.path)
    return removed


def socket_listens(path):
    """True when a process accepts connections on the Unix socket at path"""
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    try:
        s.settimeout(0.2)
        s.connect(path)
        return True
    except OSError:
        return False
    finally:
        s.close()


@session_call
def start_session(game_dir, *, run=None, root=None, exe=None, image=None, romfs=None, user=None, cwd=None, data=None,
                  save=None, slot=None, profile="default", headless=False, sock=None, env=None, ready="bridge",
                  timeout=600, wrapper=None, repo_save=None, repo=None, options=None):
    """Start a durable supervisor, optionally through an admission wrapper (argv, never a shell command). The game plays a
    profile, the one place it takes its settings, saves and start slot from (LONGSHOT_PROFILE): the run folder's own
    (<run>/profile, made by make_profile: options its settings.ini, a save copied into its saves/), or the one env's
    LONGSHOT_PROFILE names (a save copied in must find its saves empty)"""
    game = os.path.abspath(game_dir)
    executable = game_exe(game, exe)
    if not os.path.isfile(executable):
        raise Failed("no game at %s" % executable, 2)
    if slot and not save:
        raise Failed("--slot goes with --save", 2)
    if save and repo_save:
        raise Failed("--save or --repo-save, not both", 2)
    if repo and not repo_save:
        raise Failed("--repo goes with --repo-save", 2)
    if profile not in ("default", "test") or ready not in ("bridge", "present", "play"):
        raise Failed("unknown profile or ready level", 2)
    if not math.isfinite(timeout) or timeout <= 0:
        raise Failed("launch timeout must be positive seconds", 2)
    if profile == "test" and (user or data):
        raise Failed("test profile owns its user folder; use --save or --repo-save for a copy, not --user or --data", 2)
    if cwd and not image:
        raise Failed("--cwd needs --image (otherwise the game changes back to its image folder)", 2)
    changes = test_run_env(env)
    if any(not k or "=" in k or "\0" in k + v for k, v in changes.items()):
        raise Failed("--env NAME=VALUE", 2)
    if wrapper is not None and (not isinstance(wrapper, list) or not all(isinstance(s, str) and s for s in wrapper)):
        raise Failed("wrapper must be a JSON array of command arguments", 2)
    if run:
        folder = Path(run).absolute()
        if folder.is_symlink() or (folder.exists() and (not folder.is_dir() or any(folder.iterdir()))):
            raise Failed("run folder must be new or empty: %s" % folder, 2)
        folder.mkdir(mode=0o700, parents=True, exist_ok=True)
        folder = folder.resolve()
    else:
        parent = Path(root) if root else runs_root()
        parent.mkdir(parents=True, exist_ok=True)
        folder = Path(tempfile.mkdtemp(prefix="run-", dir=parent)).resolve()
    if not WINDOWS:
        folder.chmod(0o700)
    with (folder / "manifest.lock").open("xb") as lock:
        lock.write(b"\0")
    (folder / "shots").mkdir()
    log = folder / "log.txt"
    log.touch()
    user = os.path.abspath(user) if user else str(folder / "user") if profile == "test" else None
    # (the user folder of a run with a save: the run's own, so its recordings and the mouse's sensitivity are not the
    # player's either)
    data = os.path.abspath(data) if data else str(folder / "data") if (save or repo_save) and not user else None
    # (the profile the game plays: the run's own, or the caller's, which must be a whole path, as the game takes it)
    game_profile = changes.get("LONGSHOT_PROFILE") or str(folder / "profile")
    if not os.path.isabs(game_profile):
        raise Failed("LONGSHOT_PROFILE must be a whole path (the game refuses another)", 2)
    changes["LONGSHOT_PROFILE"] = make_profile(game_profile, folder.name, options)
    saves = os.path.join(changes["LONGSHOT_PROFILE"], PROFILE_SAVES)
    if save:
        copy_save(save, saves, slot)
    elif repo_save:
        copy_repo_save(repo_save, saves, repo=repo)
    if user:
        Path(user).mkdir(parents=True, exist_ok=True)
    if data:
        changes.setdefault("XDG_DATA_HOME", data)
    if headless:
        changes.setdefault("HOS_HEADLESS", "1")
    socket_dir = None
    if not sock:
        if WINDOWS:
            sock = "claysong-control-" + uuid.uuid4().hex
        else:
            runtime = os.environ.get("XDG_RUNTIME_DIR") or tempfile.gettempdir()
            if len(os.fsencode(runtime)) > 48:
                runtime = "/tmp"
            sweep_socket_dirs(runtime)
            socket_dir = tempfile.mkdtemp(prefix=SOCKET_PREFIX, dir=runtime)
            sock = os.path.join(socket_dir, "control.sock")
    if not WINDOWS:
        sock = os.path.abspath(sock)
    # (Keep the default profile's explicit --env precedence; record the effective endpoint too)
    changes.setdefault("HOS_CONTROL", sock)
    sock = changes["HOS_CONTROL"]
    if profile == "test":
        empty = folder / "empty-env.txt"
        empty.touch()
        changes.update(HOS_HEADLESS="1", HOS_AUDIO="0", HOS_ENV_FILE=str(empty))
    command = game_command(game, executable, environ=dict(os.environ, **changes))
    if image:
        command.append(os.path.abspath(image))
    for flag, value in (("romfs", romfs), ("user", user)):
        if value:
            command.extend(["--" + flag, os.path.abspath(value)])
    working = os.path.abspath(cwd) if cwd else game
    user_path = user or (os.path.join(working, "user") if WINDOWS or image else
                        os.path.join(changes.get("XDG_DATA_HOME", os.environ.get("XDG_DATA_HOME") or
                                                os.path.expanduser("~/.local/share")), "claysong"))
    session = Session(folder)
    info = {"schema_version": MANIFEST_VERSION, "client_version": CLIENT_VERSION, "run": str(folder),
            "game": game, "executable": executable, "command": command, "cwd": working, "environment": changes,
            "profile": profile, "game_profile": changes["LONGSHOT_PROFILE"], "user": user_path, "save_source": os.path.abspath(save) if save else
            os.path.join(repo_saves_dir(repo), repo_save) if repo_save else None, "repo_save": repo_save, "slot": slot,
            "socket": sock, "socket_dir": socket_dir, "builder": builder_program(command), "log": str(log), "pid": None, "process_start": None,
            "owner": {"pid": None, "birth": None}, "created_at": utc_now(), "started_at": None, "ended_at": None,
            "state": "queued", "exit_code": None, "stop_method": None, "save_drain": "unsupported",
            "process_exited": False, "artifacts": [], "ready": ready, "ready_timeout": timeout, "wrapper": wrapper or []}
    write_json(session.manifest, info)
    command = (wrapper or []) + [sys.executable, "-I", "-B", str(Path(__file__).resolve()), "supervise", str(folder)]
    # (Windows: the owner gets a console of its own with no window, apart from the caller's, and the game inherits it. With
    # no console at all (DETACHED_PROCESS) Windows opened a new console window for the game, one each launch)
    flags = {"creationflags": subprocess.CREATE_NEW_PROCESS_GROUP | subprocess.CREATE_NO_WINDOW} if WINDOWS \
        else {"start_new_session": True}
    try:
        with (folder / "owner.log").open("ab") as out:
            owner = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=out, stderr=subprocess.STDOUT,
                                     close_fds=True, **flags)
    except OSError as e:
        remove_socket_dir(session.update(state="failed", error=str(e), error_code=2, ended_at=utc_now(),
                                         process_exited=True))
        raise
    session.update(launcher={"pid": owner.pid, "birth": process_start(owner.pid)})
    import threading
    threading.Thread(target=owner.wait, daemon=True).start()   # (reap it if this caller outlives the supervisor)
    try:
        while True:
            info = session.info()
            if info["state"] == "running":
                return session
            if info["state"] == "failed":
                wait_owners(session)
                raise Failed(info["error"], info["error_code"])
            if owner.poll() is not None:
                error = "launch owner exited %s; see %s" % (owner.returncode, folder / "owner.log")
                session.update(state="failed", error=error, error_code=2, process_exited=info["pid"] is None,
                               ended_at=utc_now())
                raise Failed(error, 2)
            time.sleep(0.05)
    except BaseException:
        (folder / "cancel").touch()   # (also checked after a queued admission: no game may start later)
        raise


if __name__ == "__main__":
    if len(sys.argv) != 3 or sys.argv[1] != "supervise":
        sys.exit("usage: claysong_bridge.py supervise RUN_FOLDER (started by start_session)")
    sys.exit(supervise(sys.argv[2]))
