# Writes: changing the game from a script

A script mod with the permission `state.write` can change the game's flags (`flags.set` of `claysong/game`), two of
Hero's values, his life and his rupees (`player.set` of `claysong/player`), and where he stands (`player.setPosition`).
This page says what is allowed, why some flags are refused, and what a write means for the player's save.
The tables themselves are in [the reference's Writes](reference.md#writes), generated from the same schema the game
and the fake game apply, so the three never disagree. The design is the
[Modding API Spec](https://git.upstream.invalid/ClaysongDev/Claysong/wiki/Modding-API-Spec)'s 9.3 ("Writes check type
and range, and a short deny list covers flags a mod must not write blind") and 12.4, milestone M7's first piece in the
[Plan](https://git.upstream.invalid/ClaysongDev/Claysong/wiki/Modding-API-Plan).

> **Status:** written and tested without the game (the fake game, and the runtime with a scripted game); **not yet run
> in the game.** What a game run has to confirm is listed [at the end](#not-yet-checked-in-the-game).

## What a mod can write

| Function | Writes | Values |
|---|---|---|
| `flags.set(name, value)` (`claysong/game`) | any flag that is a switch or a counter, by its name, except the [deny list](#flags-no-mod-writes) | a switch 0 or 1; a counter a 32-bit whole number; a flag with a [range](#ranges) within it |
| `player.set({ life?, rupees? })` (`claysong/player`) | Hero's health (`PlayerStatus.Life`, quarter hearts) and the rupees he carries (`PlayerStatus.CurrentRupee`): the fields given, all of them or none | life 0 to his heart containers (`player.state().maxLife`); rupees 0 to 999 |
| `player.setPosition(position)` (`claysong/player`) | where Hero stands in his map: his character controller is asked to go there at his next update, as the Debug tab's Mark and Return move him | metres, finite, within 1,000 km of the origin |
| `world.travel(map)` (`claysong/world`), `player.setAge(age)` (`claysong/player`) | the map Hero is in, or his age (the game's own `Sequence_IsChildhood`, then the map loaded again for that age): through the game's own map change, the event request an entrance sends, as the Debug tab's Teleport and Switch age do. [`world.destinations()`](reference.md) lists the maps | a destination's map; `"child"` or `"adult"` |

The first three return a boolean: **`true`** when the write is taken, **`false`** when the game is not in play now and nothing was
written (see [When](#when-a-write-lands)). A rule a write breaks whenever it is asked (the deny list, a kind no mod
writes, a value out of range) throws instead.

```js
import { flags } from "claysong/game";
import player from "claysong/player";
import log from "claysong/log";

if (!player.set({ life: 12, rupees: 50 })) log.debug("not in play: try again later");
flags.set("example.switch", 1);
```

`player.set`'s fields are each `flags.set` of the flag the field is, with the same checks: a mod that writes
`PlayerStatus.Life` by name meets the same range. Every field given is checked before any is written, so a refused
field leaves the others unwritten too. A field left out (or `undefined`) is not changed; a field `PlayerChanges` does
not have is an `ArgumentError`.

**The permission.** Each needs `state.write`, which the player is told as "Can change your game and what gets saved",
a medium risk (the spec's 12.4). Ask for it in `mod.toml` beside `state.read`:

```toml
permissions = ["state.read", "state.write"]
multiplayer = "all"
```

Without it every write throws `PermissionError`, before anything else is looked at. A mod that changes the game is not
`"local"` (the default `multiplayer`): say `"all"` or `"host"`, or the manifest is refused
([manifest.md](manifest.md)).

## When a write lands

Your script only ever runs at the frame's serial point on the game's main thread (the `acquire` phase), and so do its
writes. Two rules say when:

- **Only in play.** A write is taken only while `state().mode` is `play` (Hero in a map, nothing loading, no event or
  movie playing). On the title screen, the file select, in a load, the pause menu or a cutscene, the call writes
  nothing and returns `false`: a "not now", which a mod waits out (as [rupee-rain](#an-example) does by checking the
  mode first) rather than catches. In a load the game is replacing the very data a write would change, and on the title
  screen the flags still hold the last save's values, which the file select is about to load over.
- **Reads within a frame see the frame's snapshot; writes take effect by the next frame.** A taken write is checked at
  the call and made **after the frame's `update` listeners** (every mod's) have run, at the same phase, in the order the
  calls were made, so a later write of the same flag wins. Within the frame, `player.state()` and `state()` are the
  frame's frozen records, and `flags.get` reads the value before the writes: every mod sees the same frame, whatever
  the others write. From the next frame on, reads see the new values.

How the game takes it: a **counter** (an Int flag: life, rupees, the game's other counts) is written in place; a
**switch** (a Bool flag) goes through the game's own setter, the one it uses itself, which also queues the save's copy
and is applied at the game's next update. Either way the next frame reads it.

**What is refused, and how.** In this order (the game and the fake game alike):

| Check | Result |
|---|---|
| the permission `state.write` | `PermissionError` |
| the flag is on the [deny list](#flags-no-mod-writes) | `WriteRefusedError`, `reason` `"deny"` |
| the game is not in play | `false`, nothing written |
| the flag does not exist in this game build | `UnknownNameError` (`player.set`: `false`, its flags are not there now) |
| the flag is not a switch or a counter (an option, a text, a float...) | `WriteRefusedError`, `reason` `"kind"` |
| the value is outside the flag's kind, or its [range](#ranges) | `ArgumentError` |
| more than 256 writes queued in one frame, all mods together | `LimitError`, nothing of the call written |

`WriteRefusedError`'s `flag` names the flag (for `player.set`, the flag its field is) and `reason` says why. (It is
`flag`, not `name`: an error's `name` is its class's.)

A value outside the range is **refused, not clamped**: the mod learns it asked for too much, and nothing changes.
Clamp it yourself (`Math.min(p.rupees + 5, 999)`). The error's message says which rule refused it.

## Flags no mod writes

The deny list is short on purpose: it is the flags that Claysong itself drives or relies on, and flags whose change the
game cannot recover from. The host compares a flag's hash, not its spelling, so a name that happens to hash the same
is refused too. The full text is in [the reference](reference.md#flags-no-mod-writes).

| Flag | Why |
|---|---|
| `Sequence_IsChildhood` | Hero's age. The game changes it only together with a map change that loads the other age's Hero and map; written alone it leaves the wrong Hero in the map, and a save that loads him there. Claysong's own Debug tab writes it only with that map change |
| `Sequence_IsLoadingBanc` | Whether a map is loading. The game's loader owns it, and Claysong's teleport and `game.state()` read it to keep out of a load |
| `MapIconDeactivateByAreaActor` | A saved switch that hides the minimap in certain areas. Set anywhere else, the minimap stays hidden in that save for good (the bug the Debug tab's teleport works around) |
| `PlayerStatus.MaxLife` | Hero's heart containers. Hearts are progress: the game gives one with a Heart Container or a fourth Piece of Heart, with the pieces held beside them, and a heart written alone leaves the two out of step for the rest of the save. No mod gives hearts yet ([items](items.md) leaves them out) |
| `OptionData.VoiceLanguage` | The Voice Language option, which Claysong follows to load the matching voices: a mod would change it under the player's choice |

Every other switch and counter can be written. That includes progress (a song learned, a chest opened, a boss
beaten): a mod can change a playthrough in ways the player did not plan, which is why `state.write` says "what gets
saved", and why a mod that changes progression should say so in its description.

## Ranges

| Flag | Values | Why |
|---|---|---|
| `PlayerStatus.Life` | 0 to `PlayerStatus.MaxLife` now | quarter hearts, never more than the hearts Hero has |
| `PlayerStatus.CurrentRupee` | 0 to 999 | not the wallet's size: `player.state().maxRupees` reads that, and a count above it is the game's to handle (whether it clamps it is not checked yet) |

Every switch is 0 or 1, and every counter fits 32 bits (−2,147,483,648 to 2,147,483,647), as the game keeps them.

## What happens to saves

A write changes the game's own data, and **the game saves its data as it always does**: the next save, by the player or
the game's own autosave, is meant to keep the change (a switch's, written through the game's setter, goes to the
save's copy with it; a counter's is [not yet checked](#not-yet-checked-in-the-game)). There is no separate copy:

- turning the mod off (or any stop of it) **undoes its changes not saved yet**, each only where the game still has the
  mod's value; changes already in a save stay ([lifecycle](scripting.md#undoing-a-mods-changes)). A mod whose folder
  is removed is off from the next start: what it wrote and the game saved stays;
- reloading a save made **before** the write gives the game back as it was;
- the save's format does not change (a mod's own flags are its [save flags](storage.md#save-flags), kept beside the
  game's save, never in it), so a save a mod wrote to stays loadable by the unmodded game.

A debug mod (infinite rupees, full health) is therefore best played on a save you do not mind. The spec's profiles
(9.6: a mod that changes progression playing in a profile of its own, so the player's saves are never opened) are not
built yet; until they are, saying what your mod changes is up to you.

## Writes in dev mode, and in tests

Every write is recorded, taken or refused. In the game, the log has the first write each mod makes at info level
(`mod runtime: <id>: changed the game (state.write; later writes at debug): player.set PlayerStatus.CurrentRupee
10 -> 15`, logged when it is made, after update), so a bug report shows a mod wrote, and every write after it at debug
level; the host keeps the last 64 for dev mode. In the fake game, `game.writes`
has every attempt the test made happen, `result` `"ok"` (taken), `"later"` (not in play: `false`) or the error's name:

```js
assert.deepEqual(game.writes.map((w) => [w.call, w.flag, w.before, w.value, w.result]),
  [["player.set", "PlayerStatus.CurrentRupee", 10, 15, "ok"]]);
```

and `game.flag(name)` reads a flag as the game holds it after the mod's writes (the fake game makes a frame's writes
after its `update` listeners and their promises, as the game does). `game.setFlag(name, value, { kind })`
makes a flag of a kind (`"bool"` for a switch, `"int"` for a counter, the default; `"enum"`, `"uint"`, `"float"` or
`"text"` for the kinds no mod writes), and Hero's life, heart containers and rupees are the flags `PlayerStatus.Life`,
`PlayerStatus.MaxLife` and `PlayerStatus.CurrentRupee` while he is in a map, as in the game.

## An example

[rupee-rain](examples/rupee-rain) is a debug mod: while its switch is on, Hero gets 5 rupees every half
second up to 999, then it turns its switch off. It waits outside play, clamps before it writes, and its tests check
each of those and when a write lands. [misbehaving](examples/misbehaving) breaks each rule on purpose, and its tests show the
error each one gets.

`world.travel` and `player.setAge` are asked, not written: each returns a Promise that settles `{ done, map, why }` once
the game took the ask at Hero's next update in play (or did not: an event playing, another travel asked after it, his
age having no map at that destination, 30 s without play). One travel waits at a time for the whole game, and the game
takes one every 8 s. Hero arrives at the map's first entrance; `player.setPosition` after `mapLoaded` puts him where a
mod wants.

## The world's state

`world.setState(name, value)` (`claysong/world`) turns a part of the game's story state on or off by name, for a
randomizer's settings: each name is a few of the game's saved switches, written through the game's setter, in play
only. `world.states()` lists the names, `world.state(name)` reads one (null with no save loaded).

| Name | On means |
|---|---|
| `openForest` | the Forest Village's exit is not blocked |
| `openDoorOfTime` | the Door of Time is open |
| `hillvillageGate` | the guard lets Hero up VolcanoPeak |
| `desertclanCard` | Hero has the DesertClan membership card (the guards are friendly) |
| `shadowkingCastleGate` | ShadowKing's castle's main gate is open |
| `trialForest` ... `trialLight` | one trial's barrier is down |
| `trialsCleared` | the tower's barrier is gone |
| `shadowkingBossKey` | Hero has ShadowKing's boss key |

The names are this API's own. The host knows each state's flags by their hashes only (the game keys its flags so), and
checks them in your game when you ask: a flag your game has not leaves the state null and unset. A test sets them in
the fake game by those hashes (`WORLD_STATES` of the mod tools' `lib/services.js`).

Not there yet: RiverClan's Fountain (King RiverClan's moved state was not found), the rainbow bridge (the game shows it at a step
of the `Step_Defeat_ShadowKing` story enum, and no mod writes an enum yet) and the carpenters (counters and four switches not
named with certainty). The game's level logic may write a flag back: set the state at a new playthrough's start. What a
run must confirm is in [the reference](../dev/reference/world.md#the-worlds-state).

## Not written, and why

| What | Why not yet |
|---|---|
| Hero's position as a flag | Not a flag: `player.setPosition` moves him through his character controller's own method, as the Debug tab's Mark and Return do, within his map (a change of map is the game's own event's) |
| Hero's velocity | Read (`player.state().velocity`, his controller's), not written |
| The wallet | Read (`player.state().maxRupees`), not written; the rupee range stays 999 |
| Heart containers | Progress the game gives with its items; [items](items.md) leaves hearts out for now |
| Options, floats, texts and other kinds of flag | Their meanings are not known well enough to check a value; refused with `WriteRefusedError` (`reason` `"kind"`) |

## Not yet checked in the game

These need a run in the game before the writes leave preview:

- a switch written through the game's setter shows up by the next frame, and is in the next save;
- a counter written in place is in the next save (the setter queues the save's copy of a switch; whether a counter
  written in place reaches the save at once or at the game's own next change of it is not yet known);
- the HUD follows a life or rupee write (the hearts and the rupee count redraw);
- `player.set({ life: 0 })`: whether Hero falls at once or at the next hit;
- the moment a write is made (after the last `update` listener, at the acquire phase): that the game's own update in
  that frame does not overwrite a counter the mods just wrote. Hero's life is the exception found so far: the game copies
  his life component into `PlayerStatus.Life` each frame, so a write of the flag alone was undone a frame later (the
  feature suite's first game run, 2026-11-20). A write of his life (`player.set`, or `PlayerStatus.Life` by name) now
  also sets his life component at his next update. The second run found the game's copy comes before that update, so
  the flag read his old life for one frame after the write; for a few frames after one the host now sets the flag to
  his component's value at the start of the frame, before any mod reads, and logs what each frame found
  (`Hero's life written ...`). That it holds is the next run's to confirm;
- a rupee count above the wallet the player has: whether the game clamps it;
- `world.travel` and `player.setAge` from a mod (the Debug tab's and the tests' runner's are the same path): the map
  loads, the Promise settles `done` with it, a second travel asked before the first is taken settles the first
  `done: false`, and `setAge("adult")` on a new file's first frame in play (after the opening) reloads the Forest Village
  as the Market's Sanctuary for the adult (the age switch's fallback destination), with the save keeping his age.

## For people working on Claysong

The rules are `[[writable]]`, `[[deny]]` and `[[range]]` in
[`game/modapi/schema/game.flags.toml`](../../game/modapi/schema/game.flags.toml), each entry with its reason. The
schema crate puts them into the API's generated bindings (`api::bindings`: `FLAG_KINDS`, `FLAG_DENY`, `FLAG_RANGES`),
into the fake game's `schema.json` and into the reference. The game applies them in `api::services::writes`
(`game/crates/api/src/services/writes.rs`), from its own copy of the tables (`DENY`, `RANGES`), which a change of the
rules changes in the same commit; the fake game's `lib/services.js` applies them in the same order. Both queue what
passes and make it after `update` (`Services::writes_apply_step`, in the services' frame after the update event; the
fake game's `_applyWrites`). The writes themselves are `game_core::flags`': `set_bool_queued` (the game's Bool setter,
through `game_call`) and `set_int`, called by `api::services::writes`. To deny a flag or bound one, add an entry
with its reason to the schema and to `api::services::writes`' table, and run `cargo run -p schema-gen`. `player.set`
takes the options record `PlayerChanges`, whose fields must be exactly the ranges' `field`s (the generator checks both
ways); a record parameter is the generator's (an options record whose fields the adapter hands over by name, as a
`Value::Record`, and the thunk checks: [the API schema](api-schema.md#rules-the-generator-enforces)).
