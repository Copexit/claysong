# Storage: keeping a mod's data

> **Preview, API 0.x: written and tested without the game, not yet confirmed in it.** How `save` follows the
> game's save slots rests on what the game does with its save files ([what a game run must
> confirm](#what-a-game-run-must-confirm)). While the API is 0.x, a new minor version may change anything here.

A script mod keeps its own data through the module `"claysong/storage"`: a key-value store with string keys and
structured values, in three scopes, `global`, `profile` and `save`. Each scope is a **`Store`**: the same eight
functions, written once. There are no paths: a mod reaches only its own data, and nothing it stores ever lands in the
game's own save files, which stay as the unmodded game writes them. It needs the `storage` permission ("Can keep its
own data on this PC", low risk). The members are listed in [the reference](reference.md#claysongstorage) and the
`Store` once in [its own entry](reference.md#store-interface); this page says how they behave.

**Contents:** [The three scopes](#the-three-scopes) · [Values and keys](#values-and-keys) · [Quotas](#quotas) ·
[save and the game's saves](#save-and-the-games-saves) · [Migrating your data](#migrating-your-data) ·
[Testing it](#testing-it) · [On the disk](#on-the-disk) · [For the launcher](#for-the-launcher) ·
[What a game run must confirm](#what-a-game-run-must-confirm)

## The three scopes

| Scope | Lives | For | Quota |
|---|---|---|---|
| `global` | With the mod, for all play on this PC | Caches, records, totals across every save | 16 MB |
| `profile` | With the mod list the game was started with | Settings-like state for one set of mods | 4 MB |
| `save` | With the save slot | Anything that is part of a playthrough | 4 MB a slot |

Each is a `Store`: `get(key)`, `has(key)`, `set(key, value)`, `remove(key)`, `keys()`, `usedBytes()`, `dataVersion()`
and `setDataVersion(n)`. `save` also has `slot()`, the slot its data belongs to, and the event `loaded`, which fires when
a slot's data becomes current ([below](#save-and-the-games-saves)).

```js
import { global, profile, save } from "claysong/storage";   // or: import storage from "claysong/storage"

const seen = save.get("seen") ?? {};                  // null when the key has none
seen[mapName] = true;
save.set("seen", seen);                               // a copy is kept

global.set("bestTime", Math.min(time, global.get("bestTime") ?? Infinity));
profile.get("showTimer") ?? true;
if (global.has("oldCache")) global.remove("oldCache");
save.keys();                                          // ["seen"], in byte order
```

In TypeScript a value is `Value` (`import type { Value, Store } from "claysong"`); `get` returns a `Value`, so give it
your shape with a check or an `as`. The functions are plain: `const { get } = save` works, and a function written
against a `Store` takes any of the three.

**The name `global`.** Lua 5.5 makes `global` a keyword for its global declarations. The scope keeps the name: the Lua
adapter (after 1.0) is built with Lua's `LUA_COMPAT_GLOBAL`, under which `global` is a keyword only where a declaration
starts, so `storage.global.get(k)` reads the same in Lua as in JavaScript (failing that, Lua would write
`storage["global"]`). Each scope is a table there, its functions called with `.`, no `self`.

A **profile** is the launcher's: each launcher profile has its own list of mods (its `profile.json`), so `profile`
data is one profile's. A game started without a profile (no `LONGSHOT_PROFILE`) shares the profile "default".

Every call answers at once: reads come from memory, and writes go to the disk in the background. `global` and `profile`
are written about a second after their last change, and when the game closes; `save` is written when the game saves
(below).

## Values and keys

A value is JSON's data: `null`, a boolean, a finite number, a string, a list of values, or a plain object of string
keys and values ([the reference's Values](reference.md#values)). What JSON cannot hold as it is, is refused with
`ArgumentError` naming where it is, never quietly changed or dropped: `undefined` (also as an object's property: leave
it out, or use `null`), functions, symbols, BigInts, `NaN` and the infinities, strings with a lone surrogate, arrays
with holes, and objects that are not plain (`Map`, `Set`, `Date`, class instances, typed arrays, handles, proxies).
Store a `Map` as `Object.fromEntries(map)` or `[...map]`, a `Date` as `date.getTime()`.

- `get` returns a **fresh copy** each time: changing it changes nothing stored until you `set` it again.
- `set(key, null)` removes the key, as `remove(key)` does; `get` of a key with no value is `null`, and `has(key)` is
  false.
- `-0` comes back as `0`, and an object's keys come back in JavaScript's own order (whole-number keys first).
- A key is 1 to 256 bytes of UTF-8 text. A value is at most 262,144 bytes as JSON text, and at most 64 lists and
  objects deep.

Reading and writing a value costs its size in time, inside your callback's 5 ms: keep values that change every frame
small, and split big data over several keys.

## Quotas

| | Limit | Past it |
|---|---|---|
| `global` | 16,777,216 bytes a mod | `QuotaError` (its `scope` says which), and nothing changes |
| `profile` | 4,194,304 bytes a mod and list | the same |
| `save` | 4,194,304 bytes a mod and slot | the same |
| Keys in one scope | 8,192 | the same |
| One value | 262,144 bytes as JSON | `ArgumentError` |

A scope's size is each key's bytes and its value's JSON text, added up; `usedBytes()` says it. A change that does not make a
scope bigger is always allowed, so a scope found over its quota (written by a version with a bigger one) can still be
cleaned up.

## save and the game's saves

`save` holds the data of the playthrough that is running. The game's save is the truth, and the mod's data
follows it:

- **Changes are kept in memory** until the game saves. Nothing of `save` is on the disk before that.
- **When the game asks to save**, the data is taken as it is at that frame; **when the game has written its save
  file**, that data is committed to the same slot. A crash between the two leaves the slot's last committed data,
  as the game's own save would be.
- **When the game loads a slot** (the file select), `save` holds that slot's committed data, `slot()` says which,
  and `save.loaded` fires.
- **When the game goes back to its save** (reading the slot's save file again, as loading it does), changes since the
  last save are dropped with the game's: a tracker never gets ahead of the save. `save.loaded` fires.
- **On the title screen** there is no playthrough: `save` is empty, `slot()` is `null`, `save.loaded` fires with
  `slot: null`, and a new game starts empty. The title screen is the one `game.state()` reports as its `mode`
  (`"title"`).
- **A new game** has no slot until its first save: `slot()` is `null`, and the data is kept until then.
- **A slot deleted** takes its mod data along, and **a slot copied** by the launcher too ([For the
  launcher](#for-the-launcher)). A copy the game makes by reading one slot and saving it as another carries the data
  as a load and a save do.

So data that must survive belongs in `save` only if it should also go back with the game; a count that must never go
back (how many times anything happened on this PC) belongs in `global`.

**`save.loaded`** (an event, needing `storage`) fires whenever `save`'s data becomes another slot's or none: a slot
loaded or read again, a new game started in a slot while another was loaded, the title screen. Its payload is
`{ slot: number | null }`. It fires at the acquire phase of that frame, after `frame` and before `update`, so a listener
can migrate or re-read the data and that frame's `update` already sees the result. It does not fire for a save: saving
keeps the data as it is. The data is current from the start of that frame: a read in `frame` sees it too.

```js
import { save } from "claysong/storage";
let cache = save.get("seen") ?? {};
save.loaded.on(() => { cache = save.get("seen") ?? {}; });   // another slot: drop what was kept
```

## Save flags

A mod that keeps a few switches and counters per playthrough (a boss met, a count of kills, which of three endings was
seen) declares them in mod.toml's `saveFlags` and reads and writes them by name with `save.flags`, as `game.flags` does
the game's:

```toml
permissions = ["storage"]

[[saveFlags]]
id = "metSaria"
kind = "switch"

[[saveFlags]]
id = "kills"
kind = "counter"
max = 999

[[saveFlags]]
id = "lives"
kind = "counter"
min = 1
max = 9
default = 3
```

```js
import { save } from "claysong/storage";
if (!save.flags.get("metSaria")) save.flags.set("metSaria", 1);
save.flags.set("kills", Math.min(999, save.flags.get("kills") + 1));
```

- **Declared**: at most 256, each an `id` (1 to 64 of letters, digits, `.`, `_`, `-`) and a `kind`: `switch` (0 or 1)
  or `counter` (a whole number from `min` to `max`, 0 to 2147483647 when not given, within 32 bits). `default` is
  what a flag never set reads (0, or the end of its range nearer to 0). A mod with `saveFlags` needs `storage`. A rule
  broken refuses the manifest, naming `saveFlags`.
- **`get(id)`** reads the value, **`set(id, value)`** changes it at once (a value outside its kind or range is
  `ArgumentError` and nothing changes; an id mod.toml does not declare is `UnknownNameError`), **`has(id)`** says
  whether it is declared, **`names()`** lists the ids in mod.toml's order.
- **They are `save`'s data**: committed with the game's save, back to the slot's values when the game reads it again,
  none on the title screen (every flag reads its default), copied and deleted with the slot, counted in `save`'s quota
  and refused with it (`NewerDataError`). `save.keys()` never lists them; on the disk they are the data's entry of the
  empty key, an object of the flags set so far by id (`"":{"kills":12,"metSaria":1}`), which no key of yours can be.
- A value stored outside a flag's range now (a later version narrowed it) reads its default; a stored flag mod.toml no
  longer declares is kept as it is.
- **Only the mod reads them.** The game's own code never sees them. A flag the game itself reads for the session is a
  content module's [`flag`](content.md#flags); one it must also keep in its save (a new chest that remembers it was
  opened) changes the save's layout and is not built
  ([docs/dev/reference/content.md](../dev/reference/content.md#new-flags-in-the-games-list)).

In the fake game, `game.storedFlags(slot?)` shows them as stored (the playthrough's, or a slot's committed ones).

## A mod's own save folder

The player's own saves are the game's files where they always were, byte for byte what the unmodded game and the
emulators read, and nothing of a mod's is written beside them. A mod that changes progression (a randomizer, a new
quest) keeps away from them by declaring

```toml
saves = "separate"
```

Then, whenever it loads, the game plays in **a save folder of the mod's own**, and the player's own saves are never
opened: its save slots, the game's work copies and every mod's [`save` data](#save-and-the-games-saves) are that
folder's. A mod that holds `save.flags` (it adds flags to the game's own save) plays in its own save folder too,
whatever its `"saves"` says, and that folder is marked **not vanilla-compatible**: its saves are never offered to the
player's own. (The API's names, `saves.profile()` and `SaveProfile`, are older than this guide's: a "profile" is the
launcher's.)

```js
import { saves } from "claysong/storage";

const p = saves.current();       // { id, separate, vanillaCompatible, name }
if (!saves.profile(`seed-${seed}`)) ui.toast("Restart the game to play this seed");
```

- **`profile(name)`** chooses the save folder this mod plays in from the next start: one per seed or room
  (`"seed-12"`: 1 to 64 of letters, digits, `-`, `_`, `.`, not beginning or ending with `.`), or with `""` its base
  one. The folder is chosen when the game starts, before it reads a save, so the running game keeps the one it started in; the
  call returns whether that already is the one asked for. The name is kept with the player's saves folder, for every
  later start until changed. A mod without `saves = "separate"` or `save.flags` gets `ContextError`.
- **`current()`** is the saves the game plays with: `id` (`"default"` for the player's own, or the save folder's
  name), `separate`, `vanillaCompatible`, `name` (the one this mod chose that is playing, else null). The folder's
  mods are in its `id`.
- **Which folder.** The mods that load with `saves = "separate"` or `save.flags` together make it, each with the name
  it chose: a randomizer alone plays in `mooki~rando@seed-12`, with a second such mod in `a~b+mooki~rando@seed-12`.
  Turning one of them off plays in another folder; the one with its flags is never loaded without it. It is
  `save/.profiles/<name>/` in the saves' folder: a launcher profile's `saves/` when the game plays one, so each
  launcher profile has its mods' own save folders apart.
- `storage.profile` (above) is the launcher profile's (its mod list's), not the mod's own save folder's.
- In the fake game, `game.saveProfileName` is the name this start plays in (null until set) and `game.saveProfileNext`
  what `profile(name)` asked for.

## Migrating your data

Each scope carries a **data version**, a number of yours: 0 until you set one. When your data changes shape between
versions, give the new shape a new number and migrate data that has an older one:

```ts
import { save } from "claysong/storage";

const DATA_VERSION = 2;
function migrateSave() {
  const from = save.dataVersion();
  if (from === DATA_VERSION) return;
  if (from === 1) {                               // 0.1.0 kept a list of names; 0.2.0 keeps { name: frame }
    const done = save.get("done");                // (a Value: its shape is checked, not assumed)
    const names = Array.isArray(done) ? done.filter((n): n is string => typeof n === "string") : [];
    save.set("firstDone", Object.fromEntries(names.map((n) => [n, 0])));
    save.remove("done");
  }
  save.setDataVersion(DATA_VERSION);
}
migrateSave();                  // a slot may be loaded when the mod starts
save.loaded.on(migrateSave);    // and another one after every load
```

`global` and `profile` can be migrated once, when the entry module runs. `save` is a different slot's data after every
load: migrate it when the mod starts and at `save.loaded`, as the [save-tally example](examples/save-tally)
does. A function that migrates one `Store` can take any of the three.

Data written by a **newer version of your mod** than the one running (a player went back a version) is never handed to
the older one: every call on that scope throws `NewerDataError`, whose `scope` and `version` say which scope and which
version wrote it (its message names both versions), and the file is kept exactly as it is, for the newer version to find
again. The same holds for data from a newer Claysong (its `version` is the mod version in the file, or `unknown`).
Catch it if your mod can work without that scope. For `save`, the file stays in the slot it was read from: when the game
saves that playthrough to another slot, that slot keeps none of your mod's data.

A save keeps nothing of `storage.save` that your mod never touched in that playthrough, and leaves no file of another
playthrough in the slot either: a new game saved over an old slot starts that slot's data empty.

## Testing it

The fake game keeps storage the way the game does, and a test drives the game's save moments:

| Call | What it does |
|---|---|
| `game.saveGame(slot)` | The game saves into the slot (default: the playthrough's own, else 0): `save` is committed to it |
| `game.loadSlot(slot)` | The game loads the slot: `save` holds its committed data, and `save.loaded` fires at the next frame |
| `game.reload()` | The game goes back to its last save: changes since are dropped (`save.loaded` fires) |
| `game.copySlot(from, to)`, `game.deleteSlot(slot)` | As the launcher or the file select does it |
| `game.toTitle()` | The title screen: no playthrough (`save.loaded` fires with `slot: null`, when it was not there already) |
| `game.saveSlot` | The playthrough's slot (what `save.slot()` answers the mod), or null on the title screen |
| `game.storedData(scope, slot)` | What is stored, as plain values: `"global"`, `"profile"`, `"save"` (the playthrough's), or `"save"` and a slot (that slot's committed data) |
| `game.seedStorage(scope, data, { dataVersion, modVersion, slot })` | Data as an earlier (or later) version of the mod left it |
| `new FakeGame({ modDir: game.modDir, manifest: game.manifest, storage: game.storageSnapshot() })` | A restart: the same disk, a new run |

[save-tally's tests](examples/save-tally/test/tally.test.ts) use each of them.

## On the disk

Under the user folder, beside the game's `save` folder and never inside it (`save/` is under the saves' folder, a launcher
profile's `saves/` when there is one, else the user folder):

```
<user folder>/modstore/
  global/<owner>~<name>.json                         global
  profile/<list>/<owner>~<name>.json                 profile; <list> is "default" or "list-<16 hex digits>"
  save/<user id>/slot_NN/<owner>~<name>.json         save, of save slot NN
  save/<user id>/slot_NN/.profiles/<profile>/<owner>~<name>.json
                                                     save, of slot NN of a save profile (below)
```

The user folder is the one the game keeps its saves in (`~/.local/share/claysong` on Linux, `%APPDATA%\Claysong`
with the launcher on Windows: [where Claysong keeps saves](../user/saves.md#where-claysong-keeps-them)). Each file is
one mod's scope, as JSON:

```json
{"format":1,"mod":"local/save-tally","modVersion":"0.2.0","scope":"save","slot":0,"dataVersion":2,"data":{
"firstDone":{"example.first-goal":1}
}}
```

`format` is Claysong's (1); `modVersion` the version of the mod that wrote it; `dataVersion` the mod's own number; `data`
the keys, in byte order, one a line (the empty key `""`, first, is the [save flags](#save-flags)'). A profile's file also names its list (`"profile"`). A file is written whole or
not at all (written beside itself as `.hosnew`, flushed, then moved over the old one). One that cannot be read as such
a file is kept aside as `<file>.bad` and the scope starts empty, with a warning in the game's log.

The `<list>` of a profile is `list-` and the FNV-1a 64-bit hash, in hex, of the path of the profile's `profile.json`
(with `/` for `\`), and the file says the path.

## For the launcher

The launcher copies, imports, exports and backs up the game's slots ([moving your saves](../user/saves.md)); the mods' data
of a slot is `modstore/save/<user id>/slot_NN/` beside them, and should go the same way:

- **Copying slot A to slot B**: replace `slot_BB/` with a copy of `slot_AA/` (or remove `slot_BB/` when A has none).
- **Deleting a slot**: remove its `slot_NN/`.
- **Importing saves from an emulator or Upstream** replaces the slots: remove `modstore/save/<user id>/` of each slot
  replaced, since that data belonged to the playthrough that was there. Emulators run no script mods, so an export
  takes nothing of `modstore`.
- **Backups** of the save folder should take `modstore/save/<user id>/` with them, and an undo put both back.
- **Copying a save between instances** takes `modstore/save/<user id>/`; `global` and `profile` stay with the PC and
  the list.

The game keeps the slots and their mod data together itself (its deletions, loads and saves are seen at its file
calls), so the launcher only has to when it moves files with the game closed.

**Save profiles** live inside the saves folder's `save/`, in a dotted folder that is no user's saves:

```
<saves folder>/save/.profiles/
  names.json                       {"format":1,"names":{"mooki/rando":"seed-12"}}: each mod's profile(name)
  <profile>/save/<user id>/        the profile's game saves, laid out as the player's own
  <profile>/save-work/             their work copies
  <profile>/profile.json           its record: {"format":1,"profile":...,"vanillaCompatible":...,"owners":{...},"mods":[{"id","version"}...]}
```

`<profile>` is the owning mods' ids in order (`/` as `~`), each with `@` and its name, joined by `+`; past 120 bytes,
`p-` and 16 hex digits of the FNV-1a hash of that. `profile.json` is written at each start in the profile: every mod
that loads, with its version (the log says what changed since the last start). A tool that copies the player's saves
leaves `.profiles` out of an emulator's copy; one that offers a profile's saves to the default profile offers none of a
profile whose `vanillaCompatible` is false.

The mods' save data of a profile's slots is not in that folder: it is in the one store above, slot NN's
`modstore/save/<user id>/slot_NN/.profiles/<profile>/`, so copying or deleting a slot's `slot_NN/` takes the profiles'
data of that slot with it. An older Claysong kept it in `<profile>/modstore/save/`; the start that plays that profile
moves it once: each file is written into the store, then deleted. A file the store already has is left where it was,
never overwritten, and the folders emptied are removed. The profile's game saves stay where they are.

## What a game run must confirm

Written and tested without the game. These rest on the game's own save code and need a run in the game:

- **Which file calls are a load and a save.** The game's slot moments are seen where it reads and writes
  `slot_NN/progress.sav`: an open for reading is a load, a write that ends (or a rename onto it) a save, a slot folder
  or `progress.sav` made anew while another slot is loaded a new game, and a deletion a deletion. If the file select
  reads every slot's `progress.sav` to show it (rather than `caption.sav`), or the game loads a slot it read earlier
  without reading it again, `slot()` would name the wrong slot, and `save.loaded` would fire for a slot that was only shown.
- **Going back after a game over.** The data goes back exactly when the game reads its save file again. If the game
  restores from a copy in memory instead, the mod's data would not go back with it.
- **Copies in the game.** If the game copies a slot by making the other slot's files anew while one is loaded, the
  copy is taken for a new game there and starts empty.
- **The save request.** The data is taken at the save request site (the one Transition autosave uses), at the next
  frame; requests the game makes elsewhere fall back to the data as it is when the save is written.
- **The title screen.** It is seen through `game.state()`'s `mode` (`"title"`). If that mode is late or missed at the
  title, a new game started after playing another slot, without a restart and in a slot the game does not make anew,
  begins with that slot's data.
- **Save profiles.** With a `saves = "separate"` mod on, the log says `fs: the saves are kept in ...` with the
  profile's folder before any save is read, the file select shows no slot of the player's own, and a save made there
  lands in `save/.profiles/<profile>/save/<user id>/` while the player's own `save/<user id>/` keeps its bytes. The
  sandbox (Linux and Windows) lets the game make and write the dotted folder inside `save/`.
