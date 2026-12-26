# Testing your mod: the fake game and the real game

A mod's tests are one file format, run in two places:

| | The fake game | The real game |
|---|---|---|
| Command | `Longshot.exe mod test` | `Longshot.exe mod test --game` (or `--live`), the game started in its test mode (`--mod-tests <folder>`), or `dev.py game-tests` in a Claysong checkout |
| What runs it | the builder: the game's own script engine and API services, the game under them faked in Rust | Claysong itself, in its test mode |
| Needs | nothing more: no game, no dump, no Node | the game, a save, a few minutes |
| `game` is | a `FakeGame`: you set up any state (actors, hits, texts) | the game, through the API: you reach a state by playing |
| Good for | every change, in seconds | confirming the mod does what it should in the game |

**The fake game runs the mod's code and its tests on your PC, as `npm test` does**: outside the game's sandbox. Run
`Longshot.exe mod test` only on mods you trust ([what the tools run](tools.md#what-the-tools-run-on-your-pc)).

The fake game is not a stand-in written in another language: `mod test` runs your mod on the game's own engine
(QuickJS-ng), compiled by the game's own compiler (oxc), through the API's own services, the same code that runs it in
the game. What is faked, in Rust, is the game under the services: its world, Hero, actors, the pad, the camera, the
UI's renderer, the disk, the network. So an API call checks its arguments, its permission and its feature exactly as in
the game, and fails the same way.

Write each test once. Most tests can run in both places; the setup API below is how a test gets to the state it
needs in either. A test that needs something only the fake game can make (a made-up actor, a hit of exactly 4) says so,
and runs only there.

## A test file

Tests live in `test/**/*.test.ts` (or `.tsx`, `.mts`, `.js`, `.mjs`). `mod test` also reads `tests/` and a `*.test.ts`
beside the sources in `src/`, which the game's test mode does not, so keep to `test/` for both. None of them ships in
the mod's package. `Longshot.exe mod init --test` starts a mod with one, `test/main.test.ts`. The default export maps
each test's name to a function, or to an object with options:

```ts
import type { Tests } from "claysong/testing";

export default {
  // in both places: the save loaded, then a teleport and a look at what the mod logged
  "logs the map it enters": async (game, assert) => {
    await game.loadSave("forestfolk-start");
    await game.teleport("OverworldField_Child");
    await game.waitFor(() => game.logs.some((l) => l.text === "entered OverworldField_Child"), 300);
  },

  // the fake game only: it makes up an actor and hits it
  "counts a hit": { fake: true, run: async (game, assert) => {
    game.enterMap("test-field").setActor("greattree", { type: "Enemy_DekuBaba", life: 8, maxLife: 8 });
    await game.frames(1);
    game.damage({ target: "greattree", hit: 4 });
    await game.frames(1);
    assert.equal(game.logs.at(-1)?.text, "greattree: 4 left");
  } },

  // the real game only, and a minute at most (in game frames)
  "lights a bomb": { game: true, timeout: 3600, run: async (game, assert) => { /* ... */ } },

  // not run, with the reason in the results
  "casts a ray": { skip: "world.ray is not in this build", run: async () => {} },
} satisfies Tests;
```

| Option | Meaning |
|---|---|
| `fake: true` | runs only in the fake game (the real game reports it skipped: "fake game only") |
| `game: true` | runs only in the real game (the fake game reports it skipped: "real game only") |
| `timeout` | the frames the test may take in the real game (default 3600, a minute at 60 fps) |
| `skip` | never runs; the reason is reported |

Inside a test, `game.isReal` tells the two apart, and `game.skip("why")` ends a test as skipped (a feature the build
lacks: `if (!game.hasFeature("world.ray")) game.skip("world.ray is not in this build")`).

Import only types from `claysong/testing` in a test (`import type`): it is a module of declarations, which
`Longshot.exe mod types` writes into `types/claysong-testing.d.ts` for your editor and tsgo; nothing of it runs. A test may import your
mod's own modules by their real name (`../src/format.ts`), as your mod's own imports do.

## The setup API

The same calls in both places. In the fake game they set its state; in the real game they act through the API and the
controller, and wait for the game to answer.

| Call | The fake game | The real game |
|---|---|---|
| `await game.loadSave(name)` | Hero where the repository save puts him (`forestfolk-start`: Forest Village, child, 3 hearts) | goes on once in play when the run started from that save (`--save name`); skipped otherwise. The game cannot load a save on request |
| `await game.teleport(map, position?)` | `enterMap(map)`, then Hero placed | the Debug tab's teleport to the destination with that map, the load waited for, then `player.setPosition` |
| `await game.setPosition(pos)` | Hero placed | `player.setPosition`, two frames waited |
| `await game.switchAge(age)` | the map entered at that age | the Debug tab's Switch age, the reload waited for |
| `await game.press(button, frames = 6)` (`button` a `PadButton`, `"a"` or `"dpadLeft"`, or a replay's name, `"A"` or `"LEFT"`, any case; another throws `TypeError` at the call) | the button held on the fake pad | held through a filter on what the game reads (`input.pad.intercept`) |
| `game.hold(button, frames)`, `game.release()` | held from the next frame, not waited for | the same |
| `await game.replay(script)` | a replay played on the fake pad | the same replay, frame for frame |
| `await game.record(frames)` | what the game read, as a replay | what the player holds (before any filter, so not the setup API's own presses): play a route once by hand, replay it in a test |
| `await game.waitFor(event \| predicate, frames = 600, filter?)` | an event's next payload (`"actors.damaged"`, `"game.mapLoaded"`, `"game.textShown"`), or a predicate's first truthy value | the same, subscribed through the API |
| `game.state()`, `game.player()`, `game.actors(query?)` | the fake game's state | `game.state()`, `player.state()`, `actors.list()` |
| `game.give(item, count?)` | as `items.grant` would (your mod must hold `items.grant` there) | `items.grant` (the runner holds it) |
| `game.setFlag(name, value)`, `game.flag(name)` | the fake game's flags (a name set is made) | `game.flags.set` / `get`: only a flag the game's list has (another name is `UnknownNameError`). A flag of your mod's own for a test to set is a [content flag](content.md#flags), named `":Seen"` by its id in both |
| `game.setPlayer({ life, rupees, position })` | Hero's fields | `player.set`, `player.setPosition` |
| `game.logs`, `game.faults` | your mod's log and faults | your mod's log and faults from its start (the test mode keeps the last 4000 lines) |
| `await game.frames(n)`, `await game.start()` | steps the fake game | waits `n` frames; `start()` waits for play |

The fake game alone also gives `game.scriptTime`: your mod's script time in each frame since it started, `{ frames: [ms,
...], maxMs }`, as the runtime counts it for the [budgets](scripting.md) (its callbacks', its UI flushes' and its
collector's), on the OS's CPU clock for the script's thread (the fake game's own clocks are the test's, and never run
out a budget): CPU time, not the wall's, so a busy PC's wait for a core is not in it. A ceiling on it is multiplied by
`game.cpuScale`, how much slower this PC runs a fixed piece of work now than the project's dev PC quiet (at least 1), so
a busy PC moves the ceiling with the mod's time and a real 2x slowdown still fails. It is this PC's time, so a ceiling on it is a cost check with room to spare, not an exact budget: system/menu's test holds a frame
of its open page under 1 ms and a tab or page switched to under 3 ms. `game.optimized` is false in a debug build of the fake game, whose script engine runs several times slower than the release's (cpuScale does not see that): hold a ceiling only when it is true, and log the numbers either way. `mod test --echo` prints what a test file logs
too, as `[test info]` lines: a cost test's numbers.

### The fake game is strict: a fault fails `frames()`

When your mod throws in the fake game (in a listener, a timer, its entry, a callback the API calls), the
`await game.frames(n)` that stepped through that frame **rejects** with the fault: `the mod threw in <where> at frame
<n>: <name>: <message>`. Each fault rejects once, the first in the frame that met it, so a test fails at the frame
something went wrong, not later at an assertion about its consequences. `game.faults` lists every one.

A test about a fault expects the rejection (`await assert.rejects(game.frames(1), /TypeError/)`), or asks for a
lenient game: `game.fresh({ strict: false })` starts the game again for the mod (a new world, its disk kept), and from
then on no fault rejects `frames()`: the game's own rules act on them, and you read them from `game.faults`. [misbehaving](examples/misbehaving) shows both.

A replay is `HOS_INPUT_SCRIPT`'s names timed in game frames: `"<at>:<input>[+<input>...][/<frames>],..."` (frames 6
when left out). Inputs: `A B X Y L R ZL ZR PLUS MINUS LS RS LEFT UP RIGHT DOWN`, the sticks at their edge `LUP LDOWN LLEFT
LRIGHT RUP RDOWN RLEFT RRIGHT`, an axis `LX=0.5` (`LY= RX= RY=`, -1 to 1). `"0:LUP/90,100:A"` walks forward for a second
and a half, then presses A. Or give the steps: `[{ at: 0, frames: 90, left: { x: 0, y: 1 } }, { at: 100, buttons: ["a"] }]`.

What the real game refuses: the fake game's own helpers (`setActor`, `damage`, `enterMap`, `setState`, `showText`,
`setHeld`, `game.ui`, `game.input`, `game.camera`, the storage and slot helpers, `addMod`, ...). They throw
`FakeOnlyError: game.setActor: fake game only`, so a test that uses them by mistake fails at once and says why.

## In the game

The real game runs a mod's tests in its test mode. `Longshot.exe mod test --game [--save NAME] [--window]` plays your
profile in it and prints the results the way `mod test` does; `Longshot.exe mod test --live` runs them now in the game
`mod run` started ([the tools](tools.md#test)). Or start it yourself with the mod's folder:

```sh
./Claysong -- --mod-tests ~/mods/my-mod    # or HOS_MOD_TESTS=~/mods/my-mod ./Claysong
```

(`Claysong` is Claysong's own program, `Longshot.exe` on Windows: it starts the game with the arguments after `--`.) Nothing is built first: the game
compiles your `src/` and your tests as it loads them. `HOS_HEADLESS=1` runs it with no window. In a Claysong checkout,
`python -I scripts/dev.py game-tests <mod folder> [--save NAME] [--window]` does it for you, from a copy of a repository
save, as one job of the PC's queue, and prints the results the way `mod test` does ([run the game for a
test](../dev/developing.md#run-the-game-for-a-test)).

In its test mode the game:

- loads that mod alone (or every mod of a folder of mods), from where it is, in [dev mode](dev.md) (`dev.enabled()`
  true), granted what its manifest lists, as development mods (`CLAYSONG_DEV_MODS`): your profile's own mods are not loaded, and its
  `profile.json` is neither read nor written;
- loads your newest save, as Skip title screen does, and waits until Hero is in play;
- runs each test file of `test/` (`*.test.ts`, `.mts`, `.tsx`, `.js` or `.mjs`), as it is, in a script runtime of the
  runner's own, beside your mod's, with a mod's budgets: a test that runs too long faults, fails, and the next one runs.
  Your tests' own code holds your mod's permissions, as the mod holds them, and no more
  ([what a test run grants](#what-a-test-run-grants));
- writes `logs/mod-tests/results.json` and `logs/mod-tests/junit.xml` in the game folder, and quits: exit code 0 when
  every test passed, 1 when one failed, 2 when the run did not finish (`HOS_MOD_TESTS_TIMEOUT`, 3600 s), its report
  could not be written whole, or a folder's path is too long for it (the game then starts nothing).

The tests share one playthrough, in file and name order: each test reaches its own state with the setup API rather
than counting on the one before. They play the game for real: use a save you can lose, and keep a test's changes small
(a test that gives items or sets flags changes that save only if the game saves it).

`game.loadSave(name)` goes on only when the run says it started from that save (`HOS_MOD_TESTS_SAVE=<name>`, which
`dev.py game-tests --save` sets); load that save yourself, so it is the newest, and set it.

### What a test run grants

A test run grants each mod it tests the permissions its manifest lists, with no prompt, but of the unsafe tier
(`native`, `memory.read`, `memory.write`, `hooks.unsafe`, `exefs`) only those the player's trust file grants that mod: running
someone else's tests never gives their mod your PC. The trust file is the `trust.json` of the profile the game was started
with (`LONGSHOT_PROFILE`); a test run reads it and never writes it. Without a profile there is none, and no unsafe
permission is granted.

Your tests' code holds what your mod holds, as it changes: an API your mod may not call throws `PermissionError` in a
test too. The setup API (`game.press`, `game.teleport`, `game.give`, `game.waitFor` and the others) holds the runner's
own permissions beside yours for its calls alone (`state.read`, `state.write`, `actors.read`, `actors.write`,
`items.read`, `items.grant`, `input.read`, `input.write`, `camera.write`, `content.read`, `mods.inspect`), so it works
whatever your manifest lists; what it subscribes to (its pad filter, the events `waitFor` waits for) keeps reaching it.
This keeps a test from passing on a permission its mod lacks; it is no sandbox against a test's own code, which can
reach those permissions through the setup API.

## What a result says

`results.json` holds every mod's tests: `{ "passed", "failed", "skipped", "exit", "mods": [{ "mod", "tests": [{ "file",
"name", "status", "message", "stack", "frames", "ms" }] }] }`, with `status` one of `passed`, `failed` (an assertion),
`error` (a throw, a timeout, a fault) and `skipped`. A mod that did not start has an `error` and no tests. `junit.xml`
is the same as JUnit XML, one testsuite a mod, for CI tools.
