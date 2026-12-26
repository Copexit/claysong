# Your first mod

This guide makes a small mod that shows Hero's hearts on the screen and turns them red when they run low, at a number
the player picks. It takes about half an hour, and you need nothing but Claysong: no Node, no Claysong source code.

On the way you meet every part of a mod: its manifest, its script, live reloading, tests, a HUD, a setting, and the
file you share with players. The finished mod is in Claysong's repository as
[`docs/modding/examples/first-mod`](examples/first-mod), tests included, if you'd rather start from the end.

> **The mod API is a preview (0.x).** Script mods work in the game, but the API may still change between versions.
> Mods that only replace files (textures, models, texts) don't need any of this: see [using mods](../user/using-mods.md)
> and [the file mod contract](../dev/reference/mods.md).

## Two ways to make a mod

**By hand.** Follow the steps below. Each one says what to change, what to run and what you should see.

**With a coding agent.** A coding agent (any agent that can run commands on your PC) can do the
steps for you. You describe the mod; it writes the code and the tests, checks them, runs the mod in the game and gets
it ready to share. See [Make it with a coding agent](#make-it-with-a-coding-agent) below.

**Steps:** [1. What you need](#1-what-you-need) · [2. Make the mod](#2-make-the-mod) ·
[3. The manifest](#3-the-manifest-modtoml) · [4. A first script](#4-a-first-script) ·
[5. In the game](#5-run-it-in-the-game) · [6. Tests](#6-test-it) · [7. A HUD](#7-add-a-hud) ·
[8. A setting](#8-add-a-setting) · [9. Check and share](#9-check-and-share-it) · [Next](#where-to-go-next)

## 1. What you need

- **Claysong, with your game built by it.** The program you start Claysong with is also every mod tool:
  `Longshot.exe` on Windows, `Claysong` on Linux. `Longshot.exe mod <command>` makes, checks, tests, plays and
  publishes a mod. If the Claysong Launcher installed Claysong for you, [finding `Longshot.exe`](#finding-claysongexe) says
  where it is.
- **A text editor.** Any will do. One that knows TypeScript (VS Code, Zed, a JetBrains IDE) shows the whole API as you
  type.
- **Optional: TypeScript 7** (`tsgo`), for full type checks with `Longshot.exe mod check --types`. Install it with
  `npm install -g @typescript/native-preview` (this one step needs Node). Nothing else needs it: the game compiles your
  TypeScript itself and doesn't check types.

Below, `Longshot.exe mod` means that program with `mod`, wherever it is on your PC. On Windows, either add its folder
to your PATH or type its full path; on Linux, run it as `./Claysong` from its folder or by its full path.

## 2. Make the mod

Open a terminal in the folder where you keep your mods (any folder works) and run:

```sh
Longshot.exe mod init first-mod
```

This makes a `first-mod` folder with everything a mod needs:

```text
first-mod/
  mod.toml                      the manifest: what the mod is and may do (step 3)
  src/
    main.ts                     the script the game runs (step 4)
  tsconfig.json                 TypeScript settings for the game and your editor
  types/                        the API's types, for your editor
  .gitignore
  README.md
```

- There is **nothing to build**: no `dist/` folder, no npm. The game compiles `src/main.ts` itself when it loads the
  mod ([how TypeScript runs](scripting.md#how-typescript-runs)).
- `types/` is written by the tools. Run `Longshot.exe mod types` again after you update Claysong, or after you change
  `requires` or `settings` in `mod.toml`.
- The mod's id is `local/first-mod`, from the folder's name (`--id owner/name` picks another).

Keep the folder under version control (`git init` in it); the `.gitignore` already leaves out what the tools write.
`Longshot.exe mod help` lists every command ([the tools](tools.md)).

## 3. The manifest: `mod.toml`

Every mod has a `mod.toml`. Here is the one `init` wrote, with a `license` added (a published mod needs one):

```toml
#:schema https://claysong.upstream.invalid/schemas/mod.schema.json
id = "local/first-mod"
name = "First Mod"
version = "0.1.0"
license = "GPL-3.0-or-later"
api = "0.1"
runtime = "js"
entry = "src/main.ts"
permissions = ["state.read"]
requires = ["player.state.life", "player.state.maxLife"]

[game]
builds = ["*"]
```

| Field | What it means |
|---|---|
| `#:schema` | Lets your editor complete and check the fields. The game ignores it |
| `id` | `owner/name`. The owner is `local` until you publish the mod under your own name |
| `name`, `version`, `license` | What the Mods tab shows. A version has three numbers |
| `api` | The API version the mod is written for. While the API is 0.x, a mod for another minor version stays off and says why |
| `runtime`, `entry` | `"js"`, and the file the game runs first |
| `game.builds` | The game builds the mod works with: `*` for any |
| `permissions` | What the mod may do. `state.read` lets it read the game ("Can see what happens in your game"); the player is asked when they turn the mod on |
| `requires` | Parts of the API the mod can't run without, here Hero's life and its maximum. On a game build without them, the mod stays off and says why |

Every field is in [the manifest guide](manifest.md), and every permission in [the permission table](permissions.md).

## 4. A first script

This is `src/main.ts` as `init` wrote it (its comments left out). It writes Hero's hearts to the log whenever they
change:

```ts
import { update } from "claysong/game";
import player from "claysong/player";
import log from "claysong/log";

let last: number | null = null;

update.on(() => {
  const p = player.state();
  if (!p) {                // no Hero: the title screen, loading
    last = null;
    return;
  }
  if (p.life !== last) {
    log.info(`hearts: ${p.life / 4} / ${p.maxLife / 4}`);   // life is in quarter hearts
    last = p.life;
  }
});
```

What to notice:

- **The API is a set of modules** you import: `claysong/game`, `claysong/player`, `claysong/log` and
  [others](api-guide.md#the-modules). Your own files are imported by their file name:
  `import { format } from "./format.ts"`.
- **The top level runs once**, when the mod starts: that is where you subscribe to events. After that your code runs
  only inside event callbacks.
- **`update`** fires once per game frame. `on()` returns a subscription, and its `off()` stops it
  ([events](api-guide.md#events-are-values)).
- **`player.state()` is `null` when there is no Hero** (the title screen, a loading screen), so check it. Its numbers
  are the game's own: life is in quarter hearts.
- `p.life` is never `null` here because `mod.toml` lists it in `requires`.

Now check the mod. In its folder, run:

```sh
Longshot.exe mod check
```

You should see:

```text
hint: mod.toml: the owner "local" is for mods never published: a release goes out under your own name
check: local/first-mod: no problems
```

(The hint is only a reminder for step 9; hints and warnings don't fail the check.)

`check` reads the mod exactly as the game would, without running it: the manifest, the permissions your code uses
against those `mod.toml` declares, the imports, and a compile of every file. An import of a missing file fails here,
not in the game. With `--types` it also runs TypeScript's type check (it exits with code 77 if `tsgo` isn't
installed).

## 5. Run it in the game

In the mod's folder, run:

```sh
Longshot.exe mod run
```

This checks the mod, builds the game if it needs it, and starts your Claysong profile with the mod **linked in from its
folder**: nothing is copied, and the mod is on without being in your mods list. The game starts in
[dev mode](dev.md), which keeps your `log.debug` lines. The command ends when you close the game.
(`--profile <folder>` before `mod` plays another profile.)

1. When the game asks "First Mod 0.1.0 asks to: Can see what happens in your game", choose **Allow**. Questions like
   this are always yours to answer, in the game: no command can answer them for you.
2. Load a save.
3. Open the menu (<kbd>F1</kbd>) and go to the **Mods** tab: **First Mod** is there, with its log lines, showing
   `hearts: 3 / 3`. The same lines are in the game's log, `claysong_log.txt` (`Longshot.exe mod where`
   prints its path).

**Change it while it runs.** Edit the script (say, `hearts left: ...`) and save. Within two seconds the game reloads
it, and the log says `script runtime: local/first-mod: reloading (its files changed)`. If the new code doesn't load,
the Mods tab says why; `Longshot.exe mod check` in another terminal gives the details. A change to `mod.toml` needs a
restart: close the game and run `Longshot.exe mod run` again.

**Watch it from a terminal.** While the game runs, the same program can read it. In another terminal:

- `Longshot.exe mod status`: the game and each mod's state and faults;
- `Longshot.exe mod log --follow`: your mod's log lines as they come;
- `Longshot.exe mod shot`: a screenshot.

The rest are in [the running game](tools.md#the-running-game). In the game, **F8** opens the
[mod inspector](system-mods.md#the-mod-inspector): each mod's time per frame, its faults and its last log lines.

## 6. Test it

Tests let you check the mod without playing. Make `test/main.test.ts` (or start the mod with `Longshot.exe mod init
--test`, which writes this file for you):

```ts
import type { FakeGame, Tests } from "claysong/testing";

const hearts = (game: FakeGame): string[] => game.logs.filter((l) => l.text.startsWith("hearts:")).map((l) => l.text);

export default {
  // in both places: Hero in play (made up in the fake game), then the mod's line of his hearts
  "logs Hero's hearts once he is in play": async (game, assert) => {
    if (!game.isReal)
      game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12 });
    await game.waitFor(() => hearts(game).length > 0, 600);
    assert.match(hearts(game)[0], /^hearts: [0-9.]+ \/ [0-9.]+$/);
  },

  // the fake game only: it sets Hero's life to what the test wants
  "logs the hearts again when they change": { fake: true, run: async (game, assert) => {
    game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12 });
    await game.frames(3);
    game.setPlayer({ life: 10 });
    await game.frames(3);
    assert.deepEqual(hearts(game), ["hearts: 3 / 3", "hearts: 2.5 / 3"]);
  } },
} satisfies Tests;
```

Run the tests in the mod's folder:

```sh
Longshot.exe mod test
```

You should see:

```text
ok - test/main.test.ts: logs Hero's hearts once he is in play
ok - test/main.test.ts: logs the hearts again when they change
2 passed, 0 failed
```

`mod test` runs your mod against a **fake game**: the real script engine and API, with the game itself faked. It needs
no game window and takes seconds. A test sets up what it needs (a map, Hero's life), steps frames, and checks what the
mod did. `--filter TEXT` runs only the tests whose name contains the text; `--echo` prints the mod's log lines.

- `claysong/testing` only holds types, so import it with `import type`.
- If the mod throws during a frame, the test fails right there, with the mod's own stack
  ([the strict rule](testing.md#the-fake-game-is-strict-a-fault-fails-frames)).
- Tests run with the permissions in `mod.toml`.
- `mod test` runs the mod's code on your PC with your rights, like any project's `npm test`: only run it on mods you
  trust ([what the tools run](tools.md#what-the-tools-run-on-your-pc)).

Every call of the fake game is in [testing](testing.md).

### In the real game (optional)

The same tests can run in the real game: it starts with your mod, loads your newest save, runs each test while Hero
plays, writes the results and quits.

```sh
Longshot.exe mod test --game
```

- It plays your **newest save** for real, so use one you don't mind losing. It runs without a window unless you add
  `--window`.
- Tests marked `{ fake: true }` need things only the fake game can do (a made-up map, Hero's life set directly), so the
  real game skips them.

Where the results go, and every option, is in [testing in the game](testing.md#in-the-game).

## 7. Add a HUD

A mod draws its own UI with `claysong/ui`: components written in TSX, shaped like React (function components, hooks),
drawn by the game.

1. TSX needs a `.tsx` file: rename `src/main.ts` to `src/main.tsx`, and in `mod.toml` set `entry = "src/main.tsx"`.
2. Drawing on the screen needs a permission. In `mod.toml`:

   ```toml
   permissions = ["state.read", "ui.hud"]
   ```

3. Add the HUD to `src/main.tsx`, after the `update` listener:

```tsx
import { Text, mount, styles, useGame } from "claysong/ui";

const s = styles({
  hearts: { color: "$ink" },
  low: { color: "$danger", fontWeight: "bold" },
});

function Hearts() {
  // read at each `update`; the component renders again only when the value changes
  const hearts = useGame(() => {
    const p = player.state();
    return p ? { life: p.life, maxLife: p.maxLife } : null;
  });
  if (!hearts)
    return null;   // (nothing shown)
  const low = hearts.life <= 4;   // one heart or less
  return (
    <Text style={low ? s.low : s.hearts}>
      {hearts.life / 4} / {hearts.maxLife / 4} hearts
    </Text>
  );
}

mount(<Hearts />, { surface: "hud", region: "top-left", margin: 24 });
```

- `mount()` puts an element on a surface; `"hud"` is drawn over the game. Only what changes is redrawn, so an idle HUD
  costs nothing.
- `useGame(selector)` reads the game each frame and re-renders only when the result changes.
- `styles()` names a look once. Colours are theme tokens (`"$ink"`, `"$danger"`, `"$accent"`...) or `"#rrggbb"`.

Since `mod.toml` changed, restart the game. It asks for the new permission ("Can draw on your screen over the game")
before the mod starts. A test can read the HUD in the fake game:

```ts
"shows the hearts on the HUD": { fake: true, run: async (game, assert) => {
  game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12 });
  await game.frames(1);   // (the HUD shows from the end of the first frame)
  assert.equal(game.ui.text(), "3 / 3 hearts");
  assert.deepEqual(game.ui.look("3 / 3 hearts").color, game.ui.color("$ink"));
} },
```

Windows, lists, buttons, pictures and labels over the world are in [Mods' UI](ui.md).

## 8. Add a setting

Let the player choose when the hearts turn red. A mod declares its settings in `mod.toml`, and the game draws them on
the mod's page in the Mods tab: you write no menu. Add to `mod.toml`:

```toml
[[settings]]
id = "warn_at"
type = "slider"
label = "Warn at"
min = 1
max = 10
step = 1
default = 1
unit = "hearts"
help = "The hearts on the HUD turn red at this many hearts or fewer."
```

Then read it in the HUD with `useSetting`, which re-renders when the player changes it:

```tsx
import { Text, mount, styles, useGame, useSetting } from "claysong/ui";

function Hearts() {
  const hearts = useGame(() => {
    const p = player.state();
    return p ? { life: p.life, maxLife: p.maxLife } : null;
  });
  const [warnAt] = useSetting("warn_at");   // in hearts
  if (!hearts)
    return null;
  const low = hearts.life <= warnAt * 4;
  // ... as before
}
```

Run `Longshot.exe mod types` so your editor knows the new setting: `warnAt` is typed as a `number`, and a misspelt id
won't compile. Outside the UI, `get("warn_at")` from `claysong/settings` reads it. Settings need no permission.

Restart the game (`mod.toml` changed) and open **First Mod** in the Mods tab: **Warn at** is there. In the fake game,
`game.setSetting` changes it as the player would:

```ts
"turns red at the hearts the player chose": { fake: true, run: async (game, assert) => {
  game.enterMap("test-field").setPlayer({ life: 8, maxLife: 12 });
  await game.frames(1);
  assert.deepEqual(game.ui.look("2 / 3 hearts").color, game.ui.color("$ink"));
  game.setSetting("warn_at", 2);
  await game.frames(2);
  assert.deepEqual(game.ui.look("2 / 3 hearts").color, game.ui.color("$danger"));
} },
```

Every kind of setting (toggles, choices, text, colours, keys) is in [Settings](settings.md).

## 9. Check and share it

Check the mod once more:

```sh
Longshot.exe mod check
```

A permission your code uses but `mod.toml` doesn't declare is an error (the call would fail in the game). One declared
but never used is a warning, since the player is still asked for it. Errors fail the check; warnings don't.

**Share it from git.** First change the `local` owner in the id to your own name (`id = "yourname/first-mod"`).
Then push the mod's folder to a git repository (any forge, or your own server) and tag each release with its version
(`git tag v0.1.0`, then push the tag). That repository is the mod's **source**: a player adds its URL in the launcher,
or with `Longshot.exe mod source add <url>`, and installs the mod from it (`Longshot.exe mod install
yourname/first-mod`); each new version tag is an update they are offered. Nothing needs packing: Claysong fetches the
tagged commit and checks its files. A mod in a sub-folder of a repository is added with `--path DIR`
([sources](publishing.md#the-kinds-of-source)).

To offer several mods together, signed, publish them into a **repo**: `Longshot.exe mod publish` makes a release and its
entry in the repo's index, pinning a pushed commit with `--git` ([the tools](tools.md#publish),
[publishing](publishing.md)).

**Or hand out one file.** `pack` makes an `.lsmod`, the mod in one file: for a player to copy into their profile's
`mods` folder (or add with `Longshot.exe mod add <file>`), or to host at an HTTPS URL, as a source of its own or as the
release file `mod publish` names by default:

```sh
Longshot.exe mod pack
```

```text
yourname/first-mod 0.1.0: packed 3 files into .../first-mod/yourname.first-mod_0.1.0.lsmod (... bytes)
  mod.toml
  README.md
  src/main.tsx
content hash: ...
```

The `.lsmod` holds `mod.toml`, `src/` and your other files (pictures, sounds, a README, a LICENSE); tests, `types/`,
`tsconfig.json`, `node_modules/` and dot files stay out: the same files Claysong takes from a git source.

## Make it with a coding agent

A coding agent can do every step above for you. You need Claysong with your game built ([step 1](#1-what-you-need));
the agent needs nothing else.

1. Open the agent in the folder where you keep your mods.
2. Tell it what you want, where Claysong's program is, and where its guide is. For example:

   > Make a Claysong mod that shows Hero's hearts on the HUD and turns them red when they are low. Claysong's program
   > is `C:\Users\me\AppData\Local\Claysong\data\versions\<version>\Longshot.exe`. Read
   > https://git.upstream.invalid/ClaysongDev/Claysong/src/branch/main/docs/modding/agents.md first and follow it.

   [Finding `Longshot.exe`](#finding-claysongexe) helps you find that path.
3. Let it work. It runs `mod init`, `check`, `test` and `run` itself, and watches the running game with `mod status`,
   `mod log` and `mod shot` ([the agent's guide](agents.md)).

Some things stay yours, whatever the agent does:

- **The game's questions.** Turning a mod on, accepting its code and granting a permission are answered by you, in the
  game (or in the builder's own window for `mod allow`). No command or agent can answer them. A good agent tells you
  before one comes.
- **New permissions.** Approve each one the agent wants to add. Refuse the unsafe ones (`native`, `memory.read`,
  `memory.write`, `hooks.unsafe`, `exefs`) unless you really need them ([permissions](permissions.md)).
- **Playing it.** The agent sees the game through its log, its status and screenshots; you see how it actually plays.
  Tell it what you saw.
- **Your saves.** Tests in the real game play your newest save: tell the agent which save it may use, or keep it to
  the fake game's tests.
- **The game stays on your PC.** Nothing of the game (its files, models, textures, sounds or texts) goes into a mod,
  its history or anything the agent posts.

## Good to know

**Plain JavaScript works too.** A mod can be a `mod.toml` and a `main.js` beside it (`entry = "main.js"`), with tests
in `test/*.test.js` ([plain JavaScript](scripting.md#plain-javascript)).

**Nothing needs Node.** Every command here is Claysong's own. Node is only for optional extras: installing `tsgo`, or npm
packages for your mod, which `Longshot.exe mod vendor` copies into the mod ([packages](packages.md#npm-packages-in-a-mod)).

### Finding `Longshot.exe`

The Claysong Launcher keeps each version of Claysong in a folder of its own. On a fresh install:

| System | The version's folder |
|---|---|
| Windows | `%LOCALAPPDATA%\Claysong\data\versions\<version>\` |
| Linux | `~/.local/share/claysong/versions/<version>/` (`$XDG_DATA_HOME/claysong/...` when that is set) |

- **Which version:** each version has its own folder, named for it. Use the one you play (Home's **Version** picker
  names it). After an update, use the new version's folder: a version's game and its mod tools go together.
- **From the launcher:** a version's card in the Versions tab has **Open folder**, which opens `builds/default/`;
  `Longshot.exe` is two folders up from there.
- **Profiles** don't change the path: every profile plays from the same version folders.

Some setups move the folder:

- **A data folder you chose** (the launcher's Settings, **Game**, **Files and folders**, **Claysong data**) holds
  `versions/` instead.
- **An upgraded launcher** that already had versions in its own folder keeps them there:
  `%LOCALAPPDATA%\ClaysongLauncher\versions\<version>\` on Windows, `~/.local/share/claysong/launcher/versions/<version>/`
  on Linux.
- **A portable launcher** keeps everything in a `Claysong` folder beside itself, marked by a `.portable` file: the
  versions are in `Claysong/data/versions/<version>/`. An older portable copy uses `ClaysongLauncher-data\` beside the
  launcher on Windows, or `<the AppImage>.home/` beside the AppImage on Linux.
- **`CLAYSONG_LAUNCHER_HOME`**, when set, holds the versions in `$CLAYSONG_LAUNCHER_HOME/versions/<version>/`.

In a version's folder, `Longshot.exe` is the program for every `mod` command. The game itself is in `builds/default/`
(`longshot-game.exe`), which only `Longshot.exe` starts; you never need it for mods. There is no macOS build.

## Where to go next

- [Using the Claysong API](api-guide.md): the modules, and the ideas they share (events, handles, permissions, the
  frame's order, budgets).
- [The example mods](examples.md): forty-eight small mods, nearly all with their tests, from a speedrun
  timer to a photo mode, a chest randomizer and a WebSocket client.
- The guides: [Mods' UI](ui.md), [Settings](settings.md), [Storage](storage.md), [Input](input.md),
  [Camera](camera.md), [Actors](actors.md), [Rules](rules.md), [Content](content.md), [Audio](audio.md),
  [World drawing](world.md), [the network](net.md) and [the tools](tools.md).
- [The reference](reference.md): every module, function, event and type.
