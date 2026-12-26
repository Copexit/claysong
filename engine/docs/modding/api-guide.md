# Using the Claysong API

The API a script mod uses is a set of modules, all shaped by a few shared ideas: events are values, handles end, the
game's objects answer `null` once they are gone, parts of the API may be missing from a game build, and everything runs
at fixed points of the frame, within a budget, with the player's permission. This page is a tour of the modules and of
those ideas, each with a short example and a connection to where it is explained in full. Start with
[your first mod](getting-started.md) if you have not made one yet; every function, event and type is in
[the reference](reference.md).

A mod needs no build: the game compiles its TypeScript itself as it loads it
([how TypeScript runs](scripting.md#how-typescript-runs)). Its tools are the builder's: `Longshot.exe mod check`,
`test`, `run` and `pack`, with no Node ([the tools](tools.md)). TypeScript 7, the type checker, is optional: `check
--types` runs its tsgo when it is installed ([your first mod](getting-started.md#1-what-you-need)).

**Contents:** [The modules](#the-modules) · [Events are values](#events-are-values) ·
[Handles](#handles-release-and-stalehandleerror) · [Game objects](#game-objects-answer-null-once-gone) ·
[Features](#features-has-and-notavailableerror) · [Filters and drafts](#filters-and-drafts) ·
[Data rules](#data-rules) · [Claims](#claims) · [The frame's order](#the-frames-order) ·
[Budgets and faults](#budgets-and-faults) · [Permissions](#permissions-and-optional-permissions) ·
[Multiplayer](#multiplayer-modes) · [Errors](#errors)

## The modules

Every module has named exports and a default export, its namespace object: `import log from "claysong/log"; log.info(...)`
and `import { info } from "claysong/log"; info(...)` are the same function. There is no global: what a module does not
import, it cannot reach.

| Module | What it is | Guide |
|---|---|---|
| `claysong` | The API itself: `version`, `has()`, the error classes, the shared types, and `stopping`, before the player's switch stops the mod | [Features](#features-has-and-notavailableerror), [Errors](#errors), [When the player turns your mod off](scripting.md#when-the-player-turns-your-mod-off) |
| `claysong/game` | The game: `state()`, its flags, the frame's events (`frame`, `update`), its moments (`mapLoaded`, `saveWriting`, `flagChanged`, `paused`), `pause()` and game-time `after()` | [Scripting](scripting.md#the-api), [The game's moments](game-events.md), [Writes](writes.md) |
| `claysong/player` | URL: `state()` (position, velocity, life, rupees), `set()`, `setPosition()`, `setAge()` | [Scripting](scripting.md#reading-the-games-state), [Writes](writes.md) |
| `claysong/log` | The mod's log: `debug`, `info`, `warn`, `error` | [Scripting](scripting.md#logging) |
| `claysong/storage` | The mod's own data, in three scopes: `global`, `profile`, `save` | [Storage](storage.md) |
| `claysong/items` | The places Hero checks, the items that reach him, and items a mod gives | [Items](items.md) |
| `claysong/actors` | The game's live actors: a frozen list each frame, handles, their events, writes, actors a mod spawns or attaches to another's bone, and answers to their behaviour's questions | [Actors](actors.md) |
| `claysong/rules` | Data rules: damage taken and dealt, an actor's life at spawn, what a chest gives, cutscenes skipped | [Rules](rules.md) |
| `claysong/input` | The controller: the mod's actions, the pad as the game reads it, a filter on it, presses, rumble, the mouse | [Input](input.md) |
| `claysong/camera` | The camera: its view each frame, and an override | [Camera](camera.md) |
| `claysong/ui` | The mod's UI in TSX: the HUD, windows, a settings page, labels over the world, slots | [Mods' UI](ui.md) |
| `claysong/settings` | The settings `mod.toml` declares: `get`, `set`, `changed` | [Settings](settings.md) |
| `claysong/permissions` | What the player granted, and asking for an optional permission | [Permissions](#permissions-and-optional-permissions) |
| `claysong/time` | Real-time timers: `after`, `every`, and when the game started (`gameStarted`) | [Dev mode](dev.md#timers) |
| `claysong/dev` | Values kept across a hot reload, and `reloading` | [Dev mode](dev.md) |
| `claysong/mods` | Other mods: their exports, events between mods, registries, claims | [Mods together](mods-together.md) |
| `claysong/net` | WebSockets and HTTPS to the servers `mod.toml` declares and the player grants | [The network](net.md) |
| `claysong/worker` | Heavy work on a thread of its own, by messages | [Workers](workers.md) |
| `claysong/gfx` | Screen effects (GLSL shaders) and shapes drawn inside the 3D scene | [Screen effects](gfx.md), [World drawing](world.md) |
| `claysong/content` | What a mod adds to the game (items, actors, models, placements, texts, flags, behaviour trees), declared once at the start, and the game's data read back (`read`) | [Content](content.md) |
| `claysong/behaviour` | Scripted components: a behaviour of your own for each actor of a type, with its own state | [Behaviour](behaviour.md) |
| `claysong/audio` | The mod's own sounds, played as they are or placed in the world | [Audio](audio.md) |
| `claysong/files` | The mod's own files, read-only: text, bytes, JSON, and the list of them; a JSON file is a module too (`with { type: "json" }`) | [A mod's own files](data-files.md) |
| `claysong/world` | The maps Hero can be taken to (`destinations()`, `travel()`), the world's state by name (`states()`, `state()`, `setState()`), and rays against the game's own collision (`ray()`, `rayAll()`: what each hits by kind, and which actor), answered a frame later | [Writes](writes.md#the-worlds-state), [Reference](reference.md#claysongworld) |
| `claysong/nav` | The game's navmesh, where its characters can walk: the closest point on it (`closest()`), answered a frame later | [The navmesh](nav.md) |
| `claysong/memory`, `claysong/romfs`, `claysong/hooks` | The unsafe tier: the game's memory by address, its files, and a mod's own hook sites | [Unsafe mods](unsafe.md) |
| `claysong/ipc` | Another program's local socket or named pipe, ones `mod.toml` declares (system mods only for now: the Discord status) | [Local IPC](ipc.md) |

The table generated from the API's schema, with every module's exports and permissions, is in
[the author's guide](scripting.md#the-api).

## Events are values

An event is an object you subscribe to with `on()`. It returns a **subscription**: `off()` ends it, and so does the end
of a `using` block. A mod's subscriptions all end when it stops.

```ts
import { update, mapLoaded } from "claysong/game";
import log from "claysong/log";

const sub = update.on(({ frame, dt }) => {
  if (frame > 600) sub.off();        // ten seconds at 60 frames, then no more calls
});

{
  using watch = mapLoaded.on((e) => log.info("map loaded", e));
  // ...
}                                    // off() here, however the block is left
```

Some events take a filter as their second argument, and call the listener only for what it names:
`spawned.on(fn, { type: "Enemy_Octorok" })` of `claysong/actors`. A few tell a listener only what its filter asks for,
and nothing without one, so the game watches only what someone listens to:
`flagChanged.on(fn, { flag: "PlayerStatus.Life" })`. More: [scripting](scripting.md#stopping-a-subscription),
[the game's moments](game-events.md).

## Handles: release and StaleHandleError

A **handle** is something the mod holds by reference: an object with methods and no data of its own. Handles of the
mod's own resources (an input action, a camera override, a pause, a pointer capture, a world shape) have `release()`,
which ends them, as does the end of a `using` block or the mod's stop. Releasing twice does nothing; anything else asked
of a released handle throws `StaleHandleError`, because touching it then is a bug in the mod.

```ts
import camera from "claysong/camera";
import { StaleHandleError } from "claysong";

const view = camera.override();      // the claim "camera", and the view is the mod's
view.setFov(40);
view.release();                      // the game's camera is back the next frame

try {
  view.setFov(50);
} catch (e) {
  if (!(e instanceof StaleHandleError)) throw e;
}
```

A data rule (`rules.damageTaken.add(...)`) is ended by `remove()`, and by `using` too. More:
[the schema's handles](api-schema.md#handles).

## Game objects answer null once gone

A handle to one of the **game's** objects, an `Actor`, has no `release()`: the game removes it when it wants, between
two frames. Asking about one that is gone is normal, so it never throws: `info()` answers `null` and `alive()` answers
`false`. The same holds for state: `player.state()` is `null` when there is no Hero, and a field the game build lacks
reads `null`. Nothing is a made-up 0.

```ts
import type { Actor } from "claysong";
import { spawned } from "claysong/actors";
import { update } from "claysong/game";

const watched = new Map<string, Actor>();
spawned.on(({ actor, key }) => watched.set(key, actor), { type: "Enemy_Octorok" });

update.on(() => {
  for (const [key, actor] of watched) {
    const info = actor.info();       // this frame's snapshot, or null once it is gone
    if (!info) watched.delete(key);
  }
});
```

Snapshots are frozen copies: within one frame `state()` gives the same object, the next frame a new one. Handles are not
compared with `===`: compare their `key`. More: [actors](actors.md#handles).

## Features: has() and NotAvailableError

Parts of the API that depend on a hook into the game's code can be missing from a game build. Each such part is a
**feature**, named by its path (`player.state.rupees`, `game.flags.get`, `world.ray`). The modules are the same on every
build: a function whose feature is missing is still there, and throws `NotAvailableError` when called, and a record field
whose feature is missing reads `null`.

```ts
import { has, NotAvailableError } from "claysong";
import world from "claysong/world";
import log from "claysong/log";

const from = { x: 0, y: 2, z: 0 }, to = { x: 0, y: -10, z: 0 };
if (has("world.ray")) {
  const hit = await world.ray(from, to);   // (a Promise: the game casts it after its next physics step)
}

try {
  world.ray(from, to);
} catch (e) {
  if (e instanceof NotAvailableError) log.warn(`no ${e.feature} in this game build`);
  else throw e;
}
```

A feature the mod cannot do without goes in `mod.toml`'s `requires`: on a build without it the mod stays off and says
why, and `Longshot.exe mod types` tells TypeScript that its fields are never `null`. `has()` takes any text and answers
`false` for a name this API does not have, so a mod written for a newer API asks rather than throws. More:
[supporting several game builds](scripting.md#supporting-several-game-builds).

## Filters and drafts

A **filter** changes what the game reads or shows, at a fixed point of the frame. It is handed a **draft** of a record:
change its fields and the game uses what is left. Filters of several mods chain in the mods' load order; fixed fields
cannot be written, no field can be added, and `cancel()` gives the game nothing this time.

```ts
import { pad } from "claysong/input";

pad.intercept((draft) => {
  if (draft.buttons.l && draft.buttons.r) {     // L+R is ZL
    draft.buttons.l = draft.buttons.r = false;
    draft.buttons.zl = true;
  }
});
```

A filter returns a subscription. With `{ exclusive: true }` it takes a [claim](#claims) and runs last. More:
[input](input.md#changing-what-the-game-reads-a-filter), [the schema's filters](api-schema.md#filters).

## Data rules

The game updates its world on threads where no script may run. To change what happens there (the damage of a hit, what
a chest gives, an actor's life at spawn), a mod sets a **data rule** ahead of time: a value the game applies itself, in
C, at every match. No code of the mod runs then.

```ts
import { damageTaken, damageDealt } from "claysong/rules";

damageTaken.add({ scale: 0.5 });                                        // Hero takes half
const cap = damageDealt.add({ max: 8, where: { target: "Enemy_Octorok" } });
cap.remove();                                                           // until it is removed
```

The rules of every mod combine the same way every time (the scales, then the additions, then the limits). They need
`state.write`. More: [rules](rules.md).

## Claims

Some things only one mod can have at a time: the camera, the controller taken whole, the reward table. A mod **claims**
them. An API call that needs a claim takes it (`camera.override()`, an exclusive `pad.intercept`), and another mod's call
then throws `ClaimError`, naming the `claim` and its `holder`. It is given back when the handle is released or the mod
stops. A mod that always takes one says so in `mod.toml`, so that two such mods are found to conflict before the game
starts:

```toml
claims = ["camera"]
```

`claimant(claim)` of `claysong/mods` says which mod holds or declares a claim. More:
[mods together](mods-together.md#claims).

## The frame's order

A script never runs on the game's own threads. It runs only at the frame's **serial point**, on the main thread, one
callback at a time, in the same order every frame: no locks, and no mod can race another or the game. In each game
frame (in play, menus, pauses, loading and movies; frames the renderer generates do not count):

1. `frame`, then the save slot's `loaded`, then the timers that are due;
2. `update`, then the items', the actors' and the settings' and permissions' events, then input (actions and filters);
3. calls and events between mods, the network and workers;
4. the UI's changes, then the frame's writes to the game (`player.set`, `flags.set`, the actors'), attachments, the
   sounds and the data rules;
5. reloads and the Mods tab's switches (`stopping`), then the game's moments (`mapLoaded`, `saveWriting`,
   `flagChanged`, `paused`).

Within an event, mods are called in load order and each mod's listeners in the order it subscribed. A write is made
after every mod's `update`, so reads within a frame see that frame's state. Promises settle at the same serial point.
More: [phases and threads](scripting.md#when-your-code-runs-phases-and-threads),
[the frame's order](api-schema.md#the-frames-order).

## Budgets and faults

Every mod has its own interpreter and its own budget, counted in the CPU time its thread ran in user mode (never the wall clock, nor the kernel's time for its page
faults, except on Windows, which counts the thread's whole CPU time); the
API's work for its calls on that thread is its time too, a service's work on another thread is not:

| Limit | Past it |
|---|---|
| 5 ms a callback | Interrupted: a fault |
| 2 ms of one mod in a frame | A warning in the log |
| 8 ms of one mod in a frame | A fault |
| 64 MB of heap | Out of memory: the callback faults |
| 1,024 subscriptions | `LimitError` |
| 100 log lines a second | The rest are dropped and counted |

A **fault** is a callback that threw, ran out of time or memory, or left a rejected promise unhandled. One fault does
not stop the mod; **three in a minute** stop it for the session, and the Mods tab and the log say why. A fault's line
says where the time went (the API's calls, the garbage collector, the mod's own JavaScript), so a slow script can be told
from a busy PC:

```text
script runtime: local/enemy-names: fault in claysong/game update listener: it ran 6.1 ms of CPU, over the 5 ms a callback may (...)
```

Ask the API for less rather than filtering in script: `actors.list({ typePrefix: "Enemy_", limit: 8 })` makes 8 objects,
not 500. The [mod inspector](system-mods.md#the-mod-inspector) (F8) shows each mod's time against its budget. More:
[the limits](scripting.md#the-limits).

## Permissions and optional permissions

A call without its permission throws `PermissionError`, whose `permission` names it. `mod.toml` lists what the mod needs
(`permissions`: the player is asked for these when turning it on) and what it may ask for while it runs
(`optionalPermissions`: asked only when a feature of the mod needs it).

```toml
permissions = ["state.read"]
optionalPermissions = ["ui.hud"]
```

```tsx
import permissions from "claysong/permissions";
import { mount, Hud, Text } from "claysong/ui";

async function showBadge() {
  if (!permissions.has("ui.hud") && !(await permissions.request("ui.hud"))) return;   // the player said no
  mount(<Hud region="top-right"><Text>Hello</Text></Hud>);
}
showBadge();
permissions.changed.on(({ permission, granted }) => { /* taken back in the Mods tab, or granted */ });
```

`request()` shows the game's prompt and settles at a later frame with the player's answer; the player can take an
optional permission back at any time on the mod's Permissions page. Logging, `has`, `version`, the `frame` event,
settings, `claysong/permissions`, `claysong/dev`, `claysong/time` and `claysong`'s `stopping` need no permission. Ask for as little as you can:
`Longshot.exe mod check` warns about a permission declared and never used. More: [scripting](scripting.md#permissions),
[the permission table](permissions.md).

## Multiplayer modes

`mod.toml`'s `multiplayer` says who in a co-op room needs the mod:

| `multiplayer` | Means | For |
|---|---|---|
| `"local"` (the default) | Each player's own choice | A HUD, a timer, a tracker |
| `"all"` | Every player, at the same version | A mod that changes the game or adds to it |
| `"host"` | Only the host | |

A mod with `state.write`, `items.grant`, `content.add` or `actors.spawn` changes the world everyone shares, so it cannot be `"local"`:
the game refuses such a manifest, and `Longshot.exe mod check` says so first. Co-op itself is not in Claysong yet
([#68](https://git.upstream.invalid/ClaysongDev/Claysong/pulls/68)), and how a room compares its players' mods comes with
it. More: [the manifest](manifest.md#every-field).

## Errors

The API's errors are classes of `claysong`, each extending `ClaysongError`, so a mod tells them apart with `instanceof`:
`ArgumentError` (a wrong argument, never clamped), `PermissionError`, `NotAvailableError`, `UnknownNameError` (a flag or
a map the build's list does not have), `ClaimError`, `StaleHandleError`, `LimitError`, `QuotaError` and the others in
[the error table](scripting.md#errors). A refusal that only means "not now" is not an error: `player.set()` outside play
returns `false`. `HostError` is a bug in Claysong, not in your mod: report it.

## A usable item in Quick Select Items

To try the selector on a build with `items.registerUsable`, create a folder mod with
`Longshot.exe mod init signal-stone`. In its `mod.toml`, keep the generated script entry, add
`content = "src/content.ts"`, set `multiplayer = "all"` and include `content.add`, `state.read`,
`items.grant`, `items.read` and `input.write` in `permissions`. See [Getting started](getting-started.md).

In `src/content.ts`, give the item its own actor. Clearing the donor's assignable action lets the real
Upstream keep its native behavior. Require `content.item.independentSlot` in the manifest to use a dedicated slot.

```ts
import { item } from "claysong/content";
import log from "claysong/log";

const pouch = {
  AssignableItem: "None", MaxNumGameData: "DekuNut", PouchGetType: "Small",
  PouchStockable: true, IsAutoSaveAfterGet: false,
};
const actor = item({
  id: "SignalStone", from: "Item_Hookshot", name: { en: "Signal Stone" }, slot: { id: "SignalStone" },
  pouch, params: { PouchContent: pouch },
});
log.info(actor);
```

The slot declaration adds the Quick Select Items row. Prepare independent ownership and icon textures for your game build
using the actor name returned above. For mod ID `local/signal-stone` it is `Item_M9f6ca3e9_SignalStone`.
Use that generated name in game data and `:SignalStone` in script calls. [How game names are formed](content.md#names-ids-and-game-names).

1. In your build's `GameData/GameDataList.Product.<version>.byml.zs`, find the `Data/Struct` records whose
   `DefaultValue` contains the donor actor's key (MurmurHash3 x86 32-bit of the actor name, seed zero).
   For each match, add a member keyed by the generated actor's hash. Give it its own copy of the record
   referenced by the donor member's `Value`. Recursively copy any values referenced by that record's struct
   members, keeping their field keys. Append the copies to their original type tables with unique,
   mod-namespaced hashes and point the new references at those copies. Preserve unsigned BYML types for
   hashes and references. For this session-only test use `ResetTypeValue = 0` and `SaveFileIndex = -1` on
   the copies. Generate these patch operations against your own dump so both ownership and quantity resolve.
2. Supply your own icon textures at `romfs/UI/Tex/Icon/<actor>.bntx.zs` and
   `romfs/UI/Tex/IconSh/<actor>_Sh.bntx.zs`. A distinct silhouette makes a stale donor icon easy to spot.

In `src/main.ts`, register the item, give Hero one when his inventory is available, and display seven charges.
Inventory ownership controls whether the row appears. The displayed charge count is chosen by the script.

```ts
import { state, update } from "claysong/game";
import { grant, held, isSelected, registerUsable, setUsableCount } from "claysong/items";
import log from "claysong/log";

const ref = ":SignalStone";
registerUsable(ref);
setUsableCount(ref, 7);
let checkedInventory = false;
let selected = false;
update.on(() => {
  if (state().mode !== "play") return;
  if (!checkedInventory) {
    const owned = held(ref);
    if (owned === null) return;
    if (owned === 0) grant(ref);
    checkedInventory = true;
  }
  const equipped = isSelected(ref);
  if (equipped !== selected) {
    selected = equipped;
    log.info(selected ? "Signal Stone equipped" : "Signal Stone put away");
  }
});
```

Run `Longshot.exe mod check` from the mod's folder, then `Longshot.exe mod run`. Enable the mod in **F1 → Mods**,
allow its requested permissions, and restart with the mod enabled so the content and patches load. On an adult
save with the Upstream, open **Quick Select Items** with **L** or **R** (the default controls) and sort by type. Select Signal Stone with A.
Its icon and **7** should appear on the equipped HUD. Reopen Quick Select Items and press A without moving the stick.
The same item should stay equipped.
Preview the Upstream and press B to keep the stone. Confirm the Upstream with A, release the triggers and use
it normally. If the new row is missing, check the patch log and verify `held(":SignalStone")` becomes positive
in play before diagnosing the selector.

To implement a tool's action, check `isSelected(ref)` in play before handling ZL or ZR. The game reserves both
while the custom tool is equipped. Selection is session-local. Counts from 0 to 99 display on the tile and HUD;
pass -1 to hide the number for a reusable tool.
