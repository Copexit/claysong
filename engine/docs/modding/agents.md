# Making mods with a coding agent

A coding agent (any agent that runs commands) can make a Claysong mod with you from nothing but the
launcher's builder and your game: no Claysong checkout, no Node, no Python. The builder is the tool: `Longshot.exe mod
<command>` makes a mod, checks and type-checks it, runs its tests over a fake game, plays the game with it linked in,
and publishes it ([the tools](tools.md)).

This page is for the agent. The person's side (what to tell the agent, what stays theirs) is in [Your first
mod](getting-started.md#make-it-with-a-coding-agent). Tell the agent "I want to make a mod for Claysong that ...:
Claysong's program is <path>; read
https://git.upstream.invalid/ClaysongDev/Claysong/src/branch/main/docs/modding/agents.md", and it has what it needs.

## The builder's command line

The builder is the program the launcher runs to build your game: `Longshot.exe` on Windows, the builder's binary of the
same name elsewhere. It answers `Longshot.exe mod <command>`; `Longshot.exe mod help` lists every command. A command
that takes a mod's folder takes it as its first argument (default: the folder you are in).

| Command | What it does |
|---|---|
| `Longshot.exe mod init [folder] [--id OWNER/NAME] [--test]` | A new mod: `mod.toml`, `src/main.ts` (it logs Hero's hearts), `tsconfig.json`, the API's types, a `.gitignore` and a README; `--test`: a starter test too, `test/main.test.ts`, which `mod test` runs |
| `Longshot.exe mod types [folder]` | The API's types written again: `types/claysong.d.ts`, `types/claysong-testing.d.ts`, `types/claysong-env.d.ts`, `types/mod.schema.json` |
| `Longshot.exe mod check [folder] [--types]` | The mod as the game would take it: its manifest and the lint rules, its modules compiled and linked, its assets and sites; `--types`: TypeScript 7's type check too (tsgo) |
| `Longshot.exe mod format [folder] [--check]` | Its sources formatted |
| `Longshot.exe mod schema` | `mod.toml`'s JSON Schema (`init` and `types` write it to `types/mod.schema.json`; `mod.toml`'s first line, `#:schema`, names it) |
| `Longshot.exe mod test [folder] [--filter TEXT] [--echo]` | Its tests, headless, on the game's engine over a fake game: seconds, no game run |
| `Longshot.exe mod run [folder] [-- game arguments]` | The game played with the mod's folder linked in, in dev mode, reloaded when a file changes |
| `Longshot.exe mod pack [folder] [--out FILE]` | The mod in one file, an `.lsmod`: to hand to a player or host as a release file (a mod shared from git needs none: [Your first mod](getting-started.md#9-check-and-share-it)) |
| `Longshot.exe mod vendor`, `anim`, `publish`, `data` | [The tools](tools.md) |

With `--output json` before `mod` (`Longshot.exe --output json mod check`), a command prints one JSON document and
nothing else: `{"ok", "command", "result", "notes"}`, or the failure's `error`. The exit status is 0, 1 (a problem
found, a test failed), 2 (a usage error) or 77 (`check --types` without tsgo); `run`'s is the game's ([the
tools](tools.md)).

## Where things are

- These guides, in Claysong's repository ([`docs/modding/`](https://git.upstream.invalid/ClaysongDev/Claysong/src/branch/main/docs/modding)). Start with
  [getting-started.md](getting-started.md), [scripting.md](scripting.md) and [the API guide](api-guide.md).
- The examples, forty-eight small mods, nearly all with their tests ([`docs/modding/examples/`](https://git.upstream.invalid/ClaysongDev/Claysong/src/branch/main/docs/modding/examples); [the
  list](examples.md)). The game folder carries neither.
- `claysong_log.txt`, the game's log, where a mod's log lines and faults go: `mod where` prints its path.

The API's types are the mod's own: `mod init` writes them into its `types/`, and `mod types` writes them again after a
Claysong update or a change of `mod.toml`'s `requires` or `settings`. `types/claysong.d.ts` is the whole API as this
Claysong has it, with its documentation: read it before guessing a name, and prefer it to an older guide.

## The loop

1. `Longshot.exe mod init my-mod` writes `my-mod/`: `mod.toml`, `src/main.ts`, `tsconfig.json` for TypeScript 7 and
   `types/`. Tests go in `test/` (`*.test.ts`, their types from `"claysong/testing"`: [testing](testing.md)).
2. `mod check --types` after each change: what would stop the game loading the mod, the permissions it uses against
   those it declares, and the types. `--types` needs tsgo (TypeScript 7), the mod's own in `node_modules/.bin` or one
   on the PATH; without it the command says so and exits 77, and `mod check` alone still does the rest.
3. `mod test`: the mod's tests over the fake game, in seconds. This is the agent's main way to see what the mod does.
4. `mod run` plays the game with the mod's folder linked in, in dev mode. The game asks you to turn the mod on and to
   accept its code: you answer it, in the game. While it runs, saving a file reloads the mod by itself (a change of
   `mod.toml` waits for the next start). The command ends when the game does, so run it in the background and watch
   the game with `mod status` and `mod log` ([below](#watching-the-running-game)).
5. To share it: the id's owner changed from `local` to the person's name, the folder pushed to a git repository and
   each release tagged with its version (`v0.1.0`). Players add that repository as a source and install from it; no
   package is needed. `mod publish` adds a release to a repo's index, and `mod pack` makes an `.lsmod` only for a
   file handed out or hosted ([Your first mod](getting-started.md#9-check-and-share-it)).

Keep the mod's folder under version control (`git init` in it).

## Watching the running game

While `mod run` plays the game, the same program talks to it over the game's control bridge, so an agent can see what
the mod does without asking you each time. Run these from another terminal (or with `mod run` in the background); they
find the game `run` started by themselves ([the running game](tools.md#the-running-game)):

| Command | What it gives |
|---|---|
| `Longshot.exe mod status` | The game (its state, map, frame rate) and each mod's state and faults, and any question of a mod's waiting for the player |
| `Longshot.exe mod log [id] [--lines N] [--follow]` | A mod's last log lines, or the new ones as they come |
| `Longshot.exe mod wait <STATE or EVENT>` | Waits for `play`, `in_play`, `map NAME`, `frames N` and the like |
| `Longshot.exe mod shot [PATH]` | A screenshot of the next frame |
| `Longshot.exe mod reload [id]`, `restart [id]` | The mod loaded again, or started again from its entry |
| `Longshot.exe mod eval <code>` | Code run in the mod's own runtime, its result printed. Only when the game was started with `mod run --eval` |
| `Longshot.exe mod press`, `stick`, `sequence`, `teleport` | Drive the game: buttons, sticks, input scripts, a destination |
| `Longshot.exe mod quit` | The game closed |

`mod where` says where the profile, the game, its log and the bridge are; `mod doctor` says what is missing. With
`--output json` each prints one JSON document.

Even so, the agent sees the game only through its log, its status and screenshots: ask the person to play the mod and
say what they saw. The tests in the real game run in its test mode, which the person starts
([testing](testing.md#in-the-game)), since it plays their newest save.

## What stays yours

Some things only you do, in the game, with your own keys, mouse or controller:

- turning a mod on, and accepting a mod's code when it is new or changed;
- granting a permission the mod asks for.

No command and no agent can answer those questions for you: your profile's `trust.json` gains an acceptance or a grant
only from your Accept, in the game or in the builder's own window (`mod allow`). An agent tells you before a question will come, asks before it adds a permission, and never adds an unsafe one
(`native`, `memory.read`, `memory.write`, `hooks.unsafe`, `exefs`) unless you ask for it by name
([permissions](permissions.md), [unsafe mods](unsafe.md)).

**`mod test` runs the mod's code on your PC**, outside the game's sandbox, and `check --types` runs tsgo: run them only
on mods you trust ([what the tools run](tools.md#what-the-tools-run-on-your-pc)).

**Nothing of the game leaves your PC**: no dump, model, texture, sound or text of the game in the mod, its history or
anything posted. Tests use made-up map names. `mod data` prints your game's names: they never go in a mod
([data](tools.md#data)).
