"""The control bridge's run harness and its command line (docs/dev/reference/control-bridge.md): start the game with the
bridge on in a run folder, and steer it from a shell, a test or a coding agent. The bridge's commands are the builder's
(`longshot-builder mod <command>`, game/crates/modtool's cmd/live.rs, their one list): this hands each one to it as it
is, with the socket, and keeps the runs. The client library tools import is scripts/claysong_bridge.py. Standard
library only.

    python -I scripts/longshot_ctl.py [--sock S | --run DIR] [--json] COMMAND ...

    launch GAME_DIR [--data DIR] [--headless]   start the game with the bridge on; prints the socket's path
           [--save FOLDER [--slot NN]]          a copy of a save folder (one slot of it) as the run's saves
           [--repo-save NAME [--repo DIR]]      its slot_00 from the repository (assets/saves/NAME) instead
    runs [ROOT] / --run DIR show / finish       list runs, show one, mark an orphaned dead run finished
    --run DIR stop [--timeout 10] [--terminate] quit, wait for its owner to reap it; force only when requested
    --run DIR log [--lines 100|--since CURSOR] [--expect TEXT [--regex]]  the run's log, bounded (a mod's log is the
                                                builder's: longshot-builder mod log)
    saves --repo [DIR]                          the saves in the repository (no game): names, README first lines

    status, press, stick, sequence, release, shot, wait, teleport, age, option, saves, slots, watch, mem, quit,
    relaunch, raw, and the mods' (reload, restart, eval)   the builder's: `longshot-builder mod help` lists them

The socket defaults to $HOS_CONTROL. The builder is the run's (--run: the one that started its game), else CLAYSONG_BUILD's,
else longshot-builder on PATH. Plain lines by default, --json for the reply (the builder's result) as one
line. Exit status: 0 done, 1 an error reply, 2 no game or bad usage, 3 a timeout.
"""
import argparse
import json
import os
import shutil
import subprocess
import sys
import uuid

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from claysong_bridge import (BUILDER_NAMES, Failed, Session, list_runs, repo_save_names, repo_saves_dir,  # noqa: E402
                             start_session, starts_itself)

# (the run harness's own commands; every other one is the builder's)
HARNESS = ("launch", "runs", "show", "finish", "stop", "log")


def plain_text(text):
    """Text from the game for a terminal: its control characters (an escape sequence in a log line) shown as '?'"""
    return "".join("?" if ord(ch) < 0x20 or 0x7f <= ord(ch) < 0xa0 else ch for ch in str(text))


def repo_saves_list(repo=None):
    """[{name, title (its README's first line), path}] of the repo saves"""
    out = []
    for n in repo_save_names(repo):
        path = os.path.join(repo_saves_dir(repo), n)
        title = ""
        try:
            with open(os.path.join(path, "README.md"), encoding="utf-8", errors="replace") as f:
                title = f.readline(512).strip()
        except OSError:
            pass
        out.append({"name": n, "title": title, "path": path})
    return out


def show(a, reply, plain):
    if a.json:
        print(json.dumps(reply))
    else:
        print(plain(reply))


def endpoint(a):
    """The socket a bridge command goes to, and the run it belongs to (None without --run)"""
    if a.run:
        if a.sock:
            raise Failed("--run and --sock are alternatives", 2)
        session = Session.attach(a.run)
        return session.require_live()["socket"], session
    path = a.sock or os.environ.get("HOS_CONTROL")
    if not path:
        raise Failed("no socket: give --sock PATH or set HOS_CONTROL (longshot_ctl.py launch GAME_DIR starts a game "
                     "with the bridge on and prints its socket)", 2)
    return path, None


def listener_program(sock):
    """(Linux) the program that listens at the Unix socket `sock` (/proc/net/unix's listening entry, then the process of
    this user holding it: its /proc/<pid>/exe), None when none is found. The bridge's socket is the builder's own"""
    try:
        want, inode = os.path.abspath(sock), None
        with open("/proc/net/unix", encoding="utf-8", errors="replace") as f:
            next(f, None)
            for line in f:
                parts = line.split()
                if len(parts) >= 8 and parts[7] == want and int(parts[3], 16) & 0x10000:   # (__SO_ACCEPTCON: listening)
                    inode = parts[6]
                    break
        if inode is None:
            return None
        target = "socket:[%s]" % inode
        for pid in filter(str.isdigit, os.listdir("/proc")):
            try:
                fds = os.listdir("/proc/%s/fd" % pid)
                if any(os.readlink("/proc/%s/fd/%s" % (pid, fd)) == target for fd in fds):
                    return os.readlink("/proc/%s/exe" % pid)
            except OSError:
                continue
    except (OSError, ValueError):
        return None
    return None


def builder_of(session, sock=None):
    """The builder whose `mod` commands talk to the bridge: the run's (the one that started its game, its manifest's
    `builder`), else (Linux) the one listening at the socket (a program of a builder's name alone), else CLAYSONG_BUILD's,
    else longshot-builder on PATH. Nothing else a run or a folder names is run"""
    listening = listener_program(sock) if sock and not sys.platform.startswith("win") else None
    if listening and os.path.basename(listening) not in BUILDER_NAMES:
        listening = None
    named = (session.info().get("builder") if session is not None else None) or listening or \
        os.environ.get("CLAYSONG_BUILD") or shutil.which("longshot-builder")
    if named and os.path.isfile(named):
        return named
    raise Failed("no longshot-builder for the bridge's commands: give --run DIR, or set CLAYSONG_BUILD to one", 2)


# (the builder's error codes this tool exits with as it always has: 3 a timeout, 2 no game, usage)
EXIT = {"timeout": 3, "no_game": 2, "closed": 2, "usage": 2, "bad_args": 2}


def forward(a, command, rest):
    """A bridge command handed to the builder as it is (`mod <command> <rest> --socket S`): its reply printed (with
    --json, the builder's result alone), its error said. In a run, a shot without a path goes to the run's shots/ and is
    recorded, and a test run's inputs default to exclusive"""
    sock, session = endpoint(a)
    rest = list(rest)
    if command == "relaunch" and session is not None and starts_itself(session.info().get("command") or []):
        raise Failed("relaunch: this run's game starts itself, with no builder (an older build): it would come back as a "
                     "process the run does not watch; stop it and launch it again", 2)
    if session is not None:
        given = [r for i, r in enumerate(rest) if not r.startswith("-") and (i == 0 or rest[i - 1] not in ("--after", "--timeout"))]
        if command == "shot" and not given:
            shots = os.path.join(session.folder, "shots")
            os.makedirs(shots, exist_ok=True)
            rest.insert(0, os.path.join(shots, "shot-" + uuid.uuid4().hex + ".png"))
        if command in ("press", "stick", "sequence") and session.info().get("profile") == "test" and \
                "--exclusive" not in rest and "--no-exclusive" not in rest:
            rest.append("--exclusive")
    argv = [builder_of(session, sock), "mod", "--output", "json", command] + rest + ["--socket", sock]
    if command == "watch":   # (its events as they come, the builder's own lines; with --json, a failure's document last)
        if not a.json:
            argv.remove("--output"), argv.remove("json")
            return subprocess.run(argv).returncode
        with subprocess.Popen(argv, stdout=subprocess.PIPE, text=True, encoding="utf-8", errors="replace") as p:
            for line in p.stdout:
                try:
                    doc = json.loads(line)
                except ValueError:
                    doc = None
                if not isinstance(doc, dict) or "event" in doc or "ok" not in doc:
                    print(line, end="", flush=True)
                elif not doc.get("ok"):
                    err = doc.get("error") or {}
                    print("longshot_ctl: %s: %s" % (err.get("code", "failed"), err.get("text", "")), file=sys.stderr)
                    p.wait()
                    return EXIT.get(err.get("code"), 1)
        return p.returncode
    p = subprocess.run(argv, stdout=subprocess.PIPE, text=True, encoding="utf-8", errors="replace")
    try:
        doc = json.loads(p.stdout)
    except ValueError:
        raise Failed("the builder said no document (exit %d): %s" % (p.returncode, p.stdout.strip()[-400:]), 2)
    if doc.get("ok"):
        if session is not None and command == "shot":
            session.record("shot", doc.get("result") or {})
        if a.json:
            print(json.dumps(doc.get("result")))
        elif command == "shot":   # (the path alone, as a shell takes it)
            print((doc.get("result") or {}).get("path", ""))
        else:
            for line in doc.get("notes") or []:
                print(plain_text(line))
        return 0
    err = doc.get("error") or {}
    print("longshot_ctl: %s: %s" % (err.get("code", "failed"), err.get("text", "")), file=sys.stderr)
    return EXIT.get(err.get("code"), 1)


def run(a, command, rest):
    if command not in HARNESS and not (command == "saves" and "--repo" in rest):
        return forward(a, command, rest)
    p = argparse.ArgumentParser(prog="longshot_ctl.py" + (" saves" if command == "saves" else ""))
    if command == "saves":
        p.add_argument("--repo", nargs="?", const="", metavar="DIR", help="the saves in the repository (assets/saves, "
                       "no game needed): each with its README's first line; DIR another checkout")
    else:
        sub = p.add_subparsers(dest="command", required=True)
        q = sub.add_parser("launch", help="start a game folder with the bridge on")
        q.add_argument("game_dir")
        q.add_argument("--exe", help="the game executable, instead of finding it in GAME_DIR")
        q.add_argument("--image", help="an explicit image.bin (the game's positional image argument)")
        q.add_argument("--romfs", help="the game's --romfs folder")
        q.add_argument("--user", help="the game's --user folder (its recordings, the mouse's sensitivity; not its saves or "
                       "settings, which are its profile's)")
        q.add_argument("--data", help="XDG_DATA_HOME for the run (its user folder on Linux)")
        q.add_argument("--options", metavar="FILE", help="the run's settings (longshot_options.ini's lines), copied as its "
                       "profile's settings.ini")
        which = q.add_mutually_exclusive_group()
        which.add_argument("--save", help="a save folder (<profile>/saves/save/<user id>, or <data>/claysong/save/<user id>) "
                                      "copied into the run's profile first; the source is only read")
        which.add_argument("--repo-save", metavar="NAME", help="a save in the repository (assets/saves/NAME): its slot_00 "
                           "alone copied in first, as --save (the game makes account.sav and option.sav)")
        q.add_argument("--repo", metavar="DIR", help="with --repo-save: the checkout whose assets/saves it is in (default this "
                       "script's)")
        q.add_argument("--slot", help="with --save: that slot alone (03 or slot_03), so Continue loads it")
        q.add_argument("--run", default=argparse.SUPPRESS, help="a new or empty run folder")
        q.add_argument("--root", help="parent for unique run folders (default runs/control in the development folder)")
        q.add_argument("--profile", choices=["default", "test"], default="default")
        q.add_argument("--ready", choices=["bridge", "present", "play"], default="bridge")
        q.add_argument("--cwd", help="working/cache folder; needs --image")
        q.add_argument("--wrapper", help="JSON argv prefix around the lifetime supervisor, for admission")
        q.add_argument("--headless", action="store_true")
        q.add_argument("--env", action="append", default=[], metavar="NAME=VALUE")
        q.add_argument("--timeout", type=float, default=600, help="seconds to wait for the bridge (shaders may be prepared first)")
        q = sub.add_parser("runs", help="list run manifests under a root")
        q.add_argument("root", nargs="?")
        sub.add_parser("show", help="show --run's manifest")
        sub.add_parser("finish", help="mark an orphaned dead run finished (exit code unknown)")
        q = sub.add_parser("stop", help="ask --run's owner to quit and wait; never kill an externally attached process")
        q.add_argument("--timeout", type=float, default=10)
        q.add_argument("--terminate", action="store_true", help="allow the original owner to terminate, then kill, its child")
        q = sub.add_parser("log", help="read --run's log without a bridge command")
        q.add_argument("--lines", type=int, default=100)
        q.add_argument("--since", type=int, help="byte cursor returned by the previous read")
        q.add_argument("--bytes", type=int, default=65536, help="read/output bound, at most 1048576")
        q.add_argument("--expect", help="wait for text after --since")
        q.add_argument("--regex", action="store_true")
        q.add_argument("--timeout", type=float, default=10)
        rest = [command] + rest
    h = p.parse_args(rest)
    if command == "launch":
        h.json, h.sock, h.run = a.json, a.sock, getattr(h, "run", None) or a.run
        return launch(h)
    if command == "runs":
        show(a, list_runs(h.root), lambda rows: "\n".join("%s  %s" % (r["state"], r["run"]) for r in rows))
        return 0
    if command == "saves":
        rows = repo_saves_list(h.repo or None)
        show(a, rows, lambda rows: "\n".join("%-28s %s" % (r["name"], plain_text(r["title"])) for r in rows) or
             "no saves in %s" % repo_saves_dir(h.repo or None))
        return 0
    if not a.run:
        raise Failed("%s needs --run DIR" % command, 2)
    session = Session(a.run)
    if command == "show":
        result = session.info()
    elif command == "finish":
        result = session.finish()
    elif command == "stop":
        result = session.stop(h.timeout, terminate=h.terminate)
    elif h.expect is not None:
        if h.since is None:
            raise Failed("log --expect needs --since CURSOR", 2)
        result = session.expect_log(h.expect, h.since, h.timeout, regex=h.regex, limit=h.bytes)
    else:
        result = session.log(lines=h.lines, since=h.since, limit=h.bytes)
    show(a, result, lambda r: "\n".join(plain_text(s) for s in r["text"].split("\n")) if "text" in r
         else json.dumps(r, indent=2))
    return 3 if command == "stop" and not result.get("process_exited") else 0


def launch(a):
    changes = {}
    for kv in a.env:
        if "=" not in kv:
            raise Failed("--env NAME=VALUE", 2)
        k, v = kv.split("=", 1)
        changes[k] = v
    session = start_session(a.game_dir, run=a.run, root=a.root, exe=a.exe, image=a.image, romfs=a.romfs, user=a.user,
                            cwd=a.cwd, data=a.data, save=a.save, slot=a.slot, profile=a.profile, headless=a.headless,
                            sock=a.sock, env=changes, ready=a.ready, timeout=a.timeout,
                            wrapper=json.loads(a.wrapper) if a.wrapper else None, repo_save=a.repo_save, repo=a.repo,
                            options=a.options)
    info = session.info()
    print(json.dumps(info) if a.json else info["socket"])
    return 0


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--sock", help="the bridge's socket (default $HOS_CONTROL; with launch, the one to start it on)")
    p.add_argument("--run", help="an existing run folder to re-attach to")
    p.add_argument("--json", action="store_true", help="the reply as JSON")
    p.add_argument("command")
    p.add_argument("rest", nargs=argparse.REMAINDER)
    a = p.parse_args(argv)
    try:
        return run(a, a.command, a.rest)
    except Failed as e:
        print("longshot_ctl: %s" % e, file=sys.stderr)
        return e.code
    except OSError as e:
        print("longshot_ctl: %s" % e, file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
