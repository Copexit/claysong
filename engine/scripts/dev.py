"""Development builds and game runs on a PC that several agents and people share. Python's standard library only; Linux and
Windows. docs/dev/developing.md, *Test a change against a base* and *Share a PC: the job queue*.

This checkout on the PC's shared bases, every step through the queue (scripts/devtools/build.py):
    dev.py base [REV]                       the shared base where this checkout left main (or of REV), built once
    dev.py rt [--empty | --re]              build-linux/rt-<checkout>/ to play: this checkout built over the base, what
                                            it shares with it hard-linked (--empty: build-linux/rt-base/, the base alone)
    dev.py game [--quick | --timing] [--fsr]   a whole game folder, build-linux/game/
    dev.py vk                               the renderer alone, its exports checked
    dev.py env                              the build environment, as shell lines
    dev.py bases                            the shared bases and their packs
    dev.py builder [--tree T] -- ARGS...    this checkout's longshot-builder, built from its builder/, with the tree,
                                            the PC's stores and its own work folder (`mise run build`)
    dev.py cargo -- ARGS...                 cargo in the checkout, given tools.lock's glslang, shaderc and, on Windows,
                                            llvm-mingw (there the crates are never built for MSVC: docs/dev/setup.md)
Measure in the game, through the queue (scripts/devtools/ab.py):
    dev.py ab [--env NAME=VALUE | --a ... --b ...] [--scene NAME] [--runs 3] [--seconds 60] [--dry-run]
                                            a switch (set against unset), or this checkout's change against its base:
                                            the scene loaded, warmed up, interleaved timing runs, the Measurements written
    dev.py ab --route ROUTE ...             the same over a route (assets/routes/): the input recorded once, given back
A mod's own tests in the real game, through the queue (scripts/devtools/gametests.py):
    dev.py game-tests MOD_OR_FOLDER [--save NAME] [--runtime DIR] [--window] [--json] [--dry-run]
                                            run as it is (nothing built: the game compiles its TypeScript) in the
                                            game's test mode from a repository save, headless unless --window, the
                                            results printed and kept (a mod's tests in the real game)
Does a runtime still start and play? One headless run through the queue (scripts/devtools/smoke.py):
    dev.py smoke [--runtime DIR] [--save NAME] [--frames N] [--window] [--dry-run]
                                            in play from the save, the frames presented, the Insert menu opened, a
                                            screenshot, the log free of FATAL lines: PASS or FAIL, kept in runs/smoke/
Your own in-game check groups, built only as far as the change needs (scripts/devtools/checks.py):
    dev.py check --checks DIR|FILE [GROUP...] [--only-failed] [--build auto|none|ts|pack|full] [--dry-run | --status]
                                            what changed since the last good build decides: nothing, TypeScript system
                                            mods only (no build: HOS_SYSTEM_MODS_DIR), a pack on the shared base or a
                                            whole build; the groups merged into launches, each a shared-mode job
Only the tests a change reaches, as one build job (scripts/devtools/testchanged.py):
    dev.py test-changed [--base REV] [--dry-run]   cargo test -p of the changed crates and their dependents, and the
                                            Python tests run_all.py --changed picks (also `mise run test-changed`)
Routes, input recordings for tests and dev.py ab (scripts/devtools/routes.py):
    dev.py route record --save NAME --name ROUTE    play it once from a repository save: to assets/routes/
    dev.py route check | list               a route holds only what a route may; the routes
The PC's job queue (scripts/devtools/jobqueue.py):
    dev.py queue run NAME [--mode MODE] -- CMD...   CMD when the queue lets it
    dev.py queue status | history | cancel JOB
A base folder you name, without the queue: what base and rt --empty run, and what the Test Farm runs, each step one
`longshot-builder dev runtime` (scripts/devtools/packs.py):
    dev.py packs base DIR --game G [--tree T] [--seed GAME] [--upscaler LIST]
    dev.py packs pack DIR NAME [--tree T] [--own-work]
    dev.py packs rt DIR RUNTIME [PACK]
    dev.py packs warm DIR --run "CMD with {runtime}" [--run ...]
A game folder you play, kept on the newest commit of main (scripts/devtools/update.py):
    dev.py update [--game DIR] [--check | --rollback | --gui] [--force]
                                            built from main's newest commit as soon as it lands, backed up first
This PC's development folder (scripts/devtools/home.py):
    dev.py paths [NAME]                     where it is and what it holds (~/.local/share/claysong-dev,
                                            %LOCALAPPDATA%\\claysong-dev, or CLAYSONG_DEV_HOME)
    dev.py migrate [--dry-run]              move what older tools kept in ~/.cache and ~/.config/claysong into it
What the development tools keep on disk (scripts/devtools/disk.py):
    dev.py disk [--btrfs] [--prune [--older-than DAYS] [--yes]]
                                            each folder's size and last use, the total and the free space; --prune:
                                            what is safe to remove and why, --yes removes it

`dev.py <command> --help` says more.
"""
import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))   # (python -I leaves the script's folder off the path)
from devtools import ab, build, checks, disk, gametests, home, jobqueue, packs, routes, smoke, testchanged, update  # noqa: E402


def parser():
    p = argparse.ArgumentParser(prog="dev.py", description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="group", required=True, metavar="COMMAND")
    for m in (build, ab, gametests, smoke, checks, testchanged, routes, jobqueue, packs, home, disk, update):
        m.add_commands(sub)
    return p


def main(argv):
    command = []
    if "--" in argv:   # (`queue run`'s, `builder`'s and `cargo`'s command is everything after --, its own options too)
        i = argv.index("--")
        argv, command = argv[:i], argv[i + 1:]
    p = parser()
    a = p.parse_args(argv)
    if command and not getattr(a, "takes_command", False):
        p.error("only `queue run`, `builder` and `cargo` take a command after --")
    a.command = command
    return a.func(a) or 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
