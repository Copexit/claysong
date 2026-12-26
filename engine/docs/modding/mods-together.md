# Mods working together

A mod can call another mod's functions, hear its events, add to lists several mods share, and see which mod holds a
claim. Everything between two mods goes through Claysong, which copies the values and knows who is calling. This page is
for mod authors; [For contributors](#for-contributors) at the end says how the host does it. The design is the
[Modding API Spec](https://git.upstream.invalid/ClaysongDev/Claysong/wiki/Modding-API-Spec), section 9.8.

The module is `claysong/mods`. It needs no permission. Its types are in the API's `claysong.d.ts`
(`game/modapi/together/claysong-together.d.ts`).

## A library and a mod that uses it

The library lists the functions other mods may call in its manifest's `exports`, and exports them from its entry
module:

```toml
id = "mooki/item-names"
version = "2.0.0"
runtime = "js"
entry = "src/main.ts"
exports = ["displayName"]
```

```ts
// mooki/item-names, src/main.ts
export function displayName(item: string): string {
  return item.replace(/^Item_/, "").replace(/_/g, " ");
}
```

A mod that names the library in its `dependencies` imports it with the `mod:` prefix:

```toml
id = "mooki/heart-tracker"
dependencies = ["mooki/item-names >= 2.0.0"]
```

```ts
import { displayName } from "mod:mooki/item-names";

const name = await displayName("Item_Bomb");   // "Bomb"
```

- **Calls are asynchronous.** The function is the library's own, written as an ordinary function, but a call from another
  mod returns a Promise. The call is made at the next serial phase of the frame (after `update`), in the library's own
  runtime, and its answer settles the caller's promise in the same step. A library function that is itself `async` works
  the same way: the caller's promise settles when the library's does.
- **Values cross, nothing else.** The arguments and the answer are copied as the API's structured values (JSON's data,
  at most 256 KB, the same values `claysong/storage` keeps). A function, a class instance, a `Map` or `undefined` inside
  a value is refused with `ModCallError` (reason `value`). A trailing `undefined` argument is left out, so optional
  parameters work; an answer of `undefined` arrives as `null`.
- **Time is the caller's.** The library's time in the call counts against the calling mod's frame budget (spec 7.5),
  and so does the time its answer takes to convert (a getter or a `then` of the library's runs then). The call has the
  5 ms a callback has, or what is left of the caller's 8 ms of the frame if that is less; once the caller's 8 ms are
  spent, its calls and their answers wait for its next frame. A call that runs over its time, or out of memory, is a
  fault of the caller's, not the library's (the caller made the call), and the caller's promise rejects (`threw`).
- **Memory is the sender's.** What waits in the host for another mod (a call's arguments, an answer, an event's data)
  counts against the 64 MB heap of the mod it belongs to (the caller, or the emitter) until it is delivered.
- **Only declared dependencies are imported.** `import ... from "mod:x/y"` resolves only when `x/y` is in the importer's
  `dependencies` as a required dependency (`"x/y >= 1.0.0"`) or an unordered one (`"~ x/y"`). An optional one is refused
  at the import: it may not be there, so use `load()` (below); but an optional dependency on a
  [system mod](#system-mods-as-libraries) is imported, as it is always there. Only the names in the library's `exports` can be
  imported; a name it lists but its entry module does not export answers `ModCallError` (reason `no-export`).
- **The published types.** The library's `mod.d.ts` beside its `mod.toml` declares the module `"mod:<id>"` with each
  export's return type wrapped in `Promise`, as dependents see it. `Longshot.exe mod types --lib`
  ([tools](tools.md#types)) writes it from the exports' types; write each export's parameter and return types (what
  a declaration cannot say from the code alone is named, and nothing is written). Commit it: `Longshot.exe mod pack` packs it. The portal publishes it with the
  release (spec 9.8).

What a call can be refused with: `ModCallError`, whose `mod` is the mod called and whose `reason` says why:

| `reason` | When |
|---|---|
| `not-running` | The library is not running: it failed to start, it stopped, or it stopped before it answered |
| `no-export` | The library does not export a function of that name |
| `value` | An argument or the answer is not a value that can cross |
| `threw` | The library's function threw, or its promise rejected; the message says what it threw |
| `refused` | A value would cross from a mod holding raw game data to one holding the network (spec 12.5) |

When the library throws one of the API's own errors (`PermissionError`, `ArgumentError`...), the caller gets that error,
with its fields, rather than a `ModCallError`.

### Optional dependencies: `load()`

```ts
import { load } from "claysong/mods";

const minimap = await load("ana/minimap");   // its exports, or null when it is not running
if (minimap) await minimap.addPin({ x: 1, y: 2 });
```

`load(id)` takes a mod named in `dependencies` (optional, above all: `"? ana/minimap >= 1.1.0"`) and resolves at the next
serial phase with an object of its exports, each an async function, or `null` when that mod is not running. A mod that is
not a dependency is refused with `ArgumentError`. `running(id)` says whether a mod is running now.

### System mods as libraries

Claysong's own [system mods](system-mods.md) are libraries like any other: a system mod lists `exports`, and any mod names
it in its `dependencies`. The first is the [Discord status](system-mods.md#other-mods-and-the-discord-status):

```toml
id = "mooki/fishing"
dependencies = ["? system/discord >= 0.3.0"]
```

```ts
import { setActivity } from "mod:system/discord";
import log from "claysong/log";

const r = await setActivity({ details: "Fishing: 12 caught", state: "GreatLake", priority: 60 });
if (!r.shown) log.info(`not in the status: ${r.reason}`);
```

- **Always installed.** A system mod ships with every Claysong build (embedded in the program, the build's table):
  there is nothing to download, and a `system/` dependency never makes the launcher fetch anything. One this build does not
  ship is `dependency-missing`, as any mod that is not there.
- **Its version is its own.** `"system/discord >= 0.3.0"` is against the system mod's `version` in its `mod.toml`, which
  goes up with its exports; a mod that needs a Claysong release names `"claysong >= ..."` beside it.
- **Switched off.** The player can switch a system mod off (unless it is required). A **required** dependency on it then
  follows the rules for any mod: the dependent does not load, and the Mods tab says why (`dependency-disabled`). An
  **optional** one (`"? system/discord"`) lets the mod run either way, and, unlike another mod's optional dependency, it is
  imported: the system mod's exports are always known, so `import { setActivity } from "mod:system/discord"` links, and
  while the system mod is off each call is refused with `ModCallError` (reason `not-running`). `running("system/discord")`
  and `load()` say the same before a call.
- **Its permissions are its own.** An export runs with the permissions of the mod that defines it, as for any library: a
  system mod's export can do what the system mod holds (Discord's local socket, `ipc`), and the calling mod gets none of
  it. `caller()` is the player's mod; a system mod that guards an export (`guard`) checks the caller's own permissions.
- **Its types are in the API's.** Each library system mod's published declarations (its committed `mod.d.ts`) are
  part of the API's `claysong.d.ts` (made from the schema when Claysong is built: `api`'s build.rs), which
  `Longshot.exe mod types` writes into a mod's `types/`, so a dependent needs nothing more, with no portal and no path
  to a checkout or a game folder. Add the `mod.toml` entry (`"dependencies"`) by hand: the old tools' `add` is not in the builder's.
- **Testing it.** The fake game runs this checkout's system mod (`game/mods/<name>`) beside a mod that depends on it,
  as the game runs the one its build ships: `game.systemMod("discord")` is its game (its log, its settings), and
  `game.systemMod("discord", { off: true })` the player having switched it off. See the
  [discord-status example](examples/discord-status).

### Who is calling, and guarded exports

A function runs with the permissions of the mod that defined it, not the caller's. While an export runs, `caller()` is the
id of the mod that called it (`null` outside a call). It is set for the function's synchronous part: read it before the
first `await`.

An export that does something with a permission can require the caller to hold it too:

```ts
import { guard } from "claysong/mods";
import items from "claysong/items";

export const grant = guard("items.grant", (item: string) => items.grant(item));
```

Called by another mod that does not hold `items.grant`, it throws `PermissionError` to that mod, naming the permission.
Called from the library itself, it runs as it is. The portal flags a mod that holds a medium or higher permission and
exports functions without a guard.

## Events between mods

```ts
// mooki/heart-tracker: its own event
import { event } from "claysong/mods";
const changed = event<{ hearts: number }>("changed");
changed.emit({ hearts: 3 });

// any other mod
import { event } from "claysong/mods";
event<{ hearts: number }>("mooki/heart-tracker:changed").on((e) => log.info(`${e.hearts} hearts`));
```

- A short name (`"changed"`: a lower-case letter, then letters and digits) is the mod's own event; other mods hear it as
  `"<its id>:changed"`. Only the mod itself emits it, so a mod cannot speak as another: `emit()` on another mod's event
  throws `ContextError`. `emit("changed", data)` is the same as `event("changed").emit(data)`.
- Any mod can listen, with no dependency: events are the way to couple mods that may or may not both be installed.
- The data is copied when it is emitted (256 KB at most). Listeners are called at the next serial phase, in the mods'
  load order, each with its own copy. An event emitted while another mod's call or event is being handled is heard in the
  same step, in the next of its rounds ([below](#for-contributors)).
- A mod emits at most 256 events a frame (`LimitError` past that) and listens to at most 256 names.
- `on()` returns a `Subscription` (`off()`, or `using`), as the game's events do.

## Registries: lists several mods add to

```ts
import { registry } from "claysong/mods";

const markers = registry<{ x: number; z: number; label: string }>("markers");
using entry = markers.add({ x: 10, z: -4, label: "Chest" });
for (const { mod, entry } of markers.list()) draw(mod, entry);
markers.changed.on(() => redraw());
```

- `list()` gives every entry, in the mods' load order, then the order each mod added them, each with the `mod` that added
  it. Entries are copied values (64 KB each); `remove()` takes one out, and a stopped mod's entries go with it.
- Claysong's own registries are `keybinds`, `hud`, `markers`, `commands`, `items`, `locations` and `actors` (spec 9.8):
  lists mods share, which the game also reads ([below](#claysongs-own-registries)).
- A short name (`"targets"`) is the mod's own registry, which others name `"<its id>:targets"`; a full name is another
  mod's. A mod's registry exists once that mod adds to it or watches it: adding to another mod's registry before then is
  `ArgumentError` ("no such registry"). Any mod can add to a registry that exists, and to Claysong's own.
- `changed` is heard at the next serial phase after an entry was added or removed.
- Limits: a mod makes at most 16 registries of its own; it has at most 256 entries in one registry and 1 MB of entries in
  all registries together (`LimitError` past each).

### Claysong's own registries

The game reads four of them itself and shows them to the player on the Mods tab of the Insert menu, under the mods
("Across mods"). An entry the game cannot read (a field it does not know, a value of the wrong kind) stays in the
registry, which other mods still list, and is left out of what the game shows; the log does not name it, so check
your entries' shapes against these.

| Registry | An entry | What the game does with it |
|---|---|---|
| `keybinds` | `{ id, label, key?, pad? }`: a key (a keybind setting's names: `F6`, `K`, `Num1`) or a chord (`"l+rs"`) the mod binds another way than a keybind setting | **Keybinds**: every running mod's keybind settings (and its debug page's key, and a built-in mod's keybind settings) are listed without an entry, with these, then Claysong's own keys (the menu's, and the game's keyboard controls of the Controls page); two that share a key, or a chord (its buttons as a set, in any case), are marked, and the help names the other. A mod's setting is rebound there as on its mod's page; an entry the mod binds itself, a built-in mod's setting (the game's settings menu sets it) and Claysong's own keys are shown only |
| `commands` | `{ id, label, help?, args? }`, through `command()` below | **Commands**: the command palette (in play too, over the game, by the Controls tab's Command palette key, none by default). Each command with its arguments under it (Left and Right change a toggle, a choice or a number; Enter types a text, printable ASCII up to 63 characters in the menu's field, from the keyboard or the controller); Enter on the command runs it |
| `hud` | `{ id, label }`: what the HUD page calls the HUD root of that `<Hud id>` | **HUD layout**: each running mod's HUD roots (any it mounts, with or without an entry), which the player moves to another of the nine regions or hides. Their place is kept with the mod and applied as the UI is drawn: the mod's tree is not told and changes nothing |
| `markers` | `{ x, y?, z, map?, label?, color? }`: a point of the world in metres, on the map `map` (every map when left out), `color` `"#rrggbb"` | **The marker layer**: drawn by the world layer as a ring on the ground, a line up and its label, faded behind the scene and not past 150 m; any minimap or compass mod reads the same list |

`items`, `locations` and `actors` are tables mods read and write between themselves; the game draws nothing of them.

A command of the palette is added with `command()` of `claysong/mods`, which adds its entry to `commands` and runs its
function when the player chooses it:

```ts
import { command } from "claysong/mods";

using spawn = command(
  { id: "spawn", label: "Spawn enemies", help: "Around Hero.", args: [
    { name: "kind", type: "choice", options: ["Octorok", "Keese"] },
    { name: "count", type: "number", min: 1, max: 8, default: 2 },
    { name: "angry", type: "toggle" },
  ] },
  (args) => spawnSome(args.kind as string, args.count as number, args.angry as boolean),
);
```

- An argument is a `toggle` (a boolean), a `choice` of up to 16 `options` (its value the option's text), a `number`
  (`min` 0, `max` 100, `step` 1 when left out; `step` 0 any) or `text` (up to 256 bytes); `default` is its value until the
  player picks another (false, the first option, `min`, `""`). Up to 8 arguments; a `text` one is always its default in
  the palette, which types none.
- The game checks the player's values against the command as the mod gave it at that moment, and calls the function at
  the next serial phase with every argument by name. An `id` is a letter, then letters and digits, once per mod.
- `remove()` (or `using`'s end) takes it out of the palette, as a stopped mod's commands go.

## Claims

A mod lists what it takes for itself alone in its manifest's `claims` (the reward table, the controller, a save
profile). Two enabled mods with the same claim are a conflict shown before the game starts
([manifest.md](manifest.md#how-the-resolver-decides)). While the game runs, a declared claim is kept for its mod: a call
of the API that needs a claim (the camera's override, an exclusive input filter) takes it for the mod that makes it, and
another mod's call is refused with `ClaimError` (`claim`, `holder`) while one holds it or declares it. A mod may take a
claim it did not declare only while no running mod holds or declares it; it is given back when its handle is released or
the mod stops, and the Mods tab says what each mod holds or was refused. `claimant(claim)` says which running mod holds a
claim, or else declares it (or `null`), and `claims()` lists the claims this mod's manifest declares.

## Game data stays on the PC

Raw game data (`romfs.read`, `memory.read`) and a way off the PC (any `net` permission, `net.lan`, `ipc`,
`discord.status`) are never held by one mod: such a manifest is refused. `ipc` counts because the program at the other
end (Discord) can send on what it is given, `discord.status` because what it sets shows on the player's Discord
profile. And a mod holding raw game data (in either permission list) never sends anything to a mod granted a way off
the PC (spec 12.5): its answers and its errors alike are refused (`ModCallError`, reason
`refused`, with no text or field of the callee's), a call from it to such a mod is refused, its events are not delivered
to such a mod, and its registry entries are not listed to one. The raw permissions are the
[unsafe tier](unsafe.md)'s.

What the rule does not cover, stated plainly: a value can be passed on by a third mod that holds neither (the raw mod
calls a mod without the network, which then calls one with it), and a mod can signal a bit at a time through what every
mod can see (whether it holds a claim, whether a registry changed, its timing). The guard against both is review: the
portal flags a mod with raw-data permissions that exports functions or emits events.

## For system mods: inspect() and the switches

`claysong/mods` also has `inspect()`, `logs()`, `restart()`, `setEnabled()` and `reload()`: every mod's state and
costs, and the switches of other mods. They need `mods.inspect` and `mods.control`, which only Claysong's own
[system mods](system-mods.md) hold. A mod you write cannot: the game does not start a mod that asks for either.

## Testing it

The fake game runs several mods together: see the [lib-and-dependent example](examples/lib-and-dependent)
and its tests (`game.addMod(folder)`, and `game.fakeMod(id, { exports })` to stand in for a mod a test does not have).

## For contributors

The module is JavaScript Claysong ships, `game/modapi/together/runtime.js` (one source for `claysong/mods`,
`claysong/net`, `claysong/ipc` and `claysong/worker`), embedded in the game by the API's generated bindings and
evaluated in a mod's runtime at its first import of one of them (`script::modules`). It is a thin layer: every check
is the game's, in Rust.

| File | What it holds |
|---|---|
| `game/crates/api/src/services/together.rs` (`api::services::together`) | Exports and their calls, `load()`, events, registries, their limits; the together step |
| `game/crates/script/src/natives.rs`, `natives/together.rs` | The native object's members, over the services |
| `game/crates/script/src/export.rs` | One mod's call of another's export, in the callee's runtime |
| `game/crates/api/src/claims.rs` (`api::claims`) | The claims at run time: `take`, `release`, `holder`, `declarer`, `gone`, `note` |
| `game/crates/script/src/worker.rs` (`script::worker`) | Workers ([workers.md](workers.md)) |
| `game/crates/api/src/services/net.rs` (`api::services::net`) | The network, the game's side ([net.md](net.md); the engine is `host/net_engine.c`, [net-engine.md](../dev/reference/net-engine.md)) |
| `game/crates/api/src/manifest/` (`api::manifest`) | `exports` and `net` in mod.toml ([manifest.md](manifest.md)) |

The services' tests are beside them (`services/together/tests.rs`, `services/net/tests.rs`).

The native object's members, which the fake game has too (it runs the same engine):

| Member | Does |
|---|---|
| `context`, `self` | `"mod"` or `"worker"`; the mod's id |
| `onDeliver(fn)` | What arrives is `fn(kind, ...)` at a serial phase: `event` (name, data, from), `registry` (name), `net-message` (socket, text, bytes), `net-close` (socket, code, reason, error), `ipc-open` (connection), `ipc-data`
(connection, bytes), `ipc-closed` (connection, reason, error), `worker-message` (worker, value), `worker-error` (worker, message, stopped), `worker-exit` (worker), and in a worker `parent-message` (value) |
| `running(id)`, `caller()`, `callerHas(p)`, `checkPermission(p)` | As above; `checkPermission` throws `ArgumentError` for a name that is not a permission |
| `load(id)`, `call(id, name, args)` | Promises: the export names (or null), a call's answer |
| `listen(name, on)`, `emit(local, data)` | The event names this mod hears; an event of its own, queued |
| `regAdd`, `regRemove`, `regList`, `regWatch` | A registry's entries, and whether this mod hears its changes |
| `claimant(c)`, `claims()` | `api::claims`' holder, else its declarer; the manifest's `claims` |
| `netConnect`, `netFetch`, `netSend`, `netClose`, `netLimits` | `api::services::net` |
| `ipcConnect`, `ipcSend`, `ipcClose`, `ipcConnected`, `ipcLimits`, `ipcPid` | `api::services::net` ([ipc.md](ipc.md)) |
| `workerStart`, `workerPost`, `workerStop`, `parentPost`, `workerLimits` | `script::worker` |

**The together step** (`Services::together_step`, in the services' frame after `update` and the game's events of that
phase (items, actors, settings, permissions, input, the game's moments), before the writes): the network's
and the IPC's events and the workers' messages, then up to 8 rounds while
anything waits. Each round hears the mods' events in the order emitted, tells the watchers of the registries that changed,
then makes the calls between mods and settles their answers. What a round's callbacks emit, change or call is the next
round's; what is left after 8 waits for the next frame. The fake game steps the same way.

**A call**: the caller's `call()` converts the arguments to JSON text in the caller's runtime and queues them with the
caller's promise. At the step the callee's export is read from its entry module's namespace (`script::export`),
the arguments are parsed in the callee's runtime, and the function runs under 5 ms with `caller`
set, under the caller's budget (`ScriptHost::caller_left_ns`: 5 ms, or what is left of its frame's 8 ms; a call or answer of a caller
with none left waits for the next frame's step). A throw is the caller's rejection and nobody's fault; an interrupt or
running out of memory is a fault of the caller's. The
answer's conversion runs the library's code too, under what is left of the call's budget (at least 1 ms), charged to the
caller's frame, and an overrun there is a fault the same way. An answer
that is a promise still waiting gets reactions (`then`) that queue the answer when it settles. The answer is JSON again,
parsed in the caller's runtime. A mod that stops answers what it owed with `not-running` (`together_gone`, from
`Services::mod_stopped`).

**Decided here, where the spec was silent**:

- Exports are functions only (a constant is a function returning it). The manifest lists their names, so an import links
  before the library runs, and the published types come from one list.
- A call's values are the API's structured values, not a structured clone (no `Map`, `Date` or typed array), so they are
  the same in every language later.
- `caller()` is a function, not a property, because module objects are frozen.
- (2026-11-20) A system mod is a library like any other; an optional dependency on one is imported (its
  manifest, trusted by the build's table, gives the exports whether it loads or not: `api::services::together`'s `set_resolved`), its calls
  refused `not-running` while it is off. No new `ModCallError` reason: `not-running` already says "not installed, off,
  failed or stopped". A dependency's range on a system mod is against its own version, not Claysong's.
- Mods' events are named `<owner>/<name>:<event>`, and a mod's registries `<owner>/<name>:<registry>`.
