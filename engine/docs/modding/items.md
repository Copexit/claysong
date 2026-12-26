# Items: checks, items and grants

The module `claysong/items` tells a mod when Hero checks a place and when an item reaches his inventory, and lets a
mod give him items. It is what a tracker, a randomizer's client or a multiworld (Archipelago) client is built on. The
reference is [claysong/items](reference.md#claysongitems); how the game does it underneath is
[docs/dev/reference/items.md](../dev/reference/items.md).

> **Preview.** Built from reading the game's code; the feature tests ([a mod's own tests in the game](../dev/developing.md#run-the-game-for-a-test)) are its only runs in the game, and the list below says what they have not yet confirmed. [docs/dev/reference/items.md](../dev/reference/items.md#what-a-game-run-has-to-confirm)
> lists what a first run will confirm.

## Two events: a check, and an item

```ts
import { checked, granted } from "claysong/items";
import * as log from "claysong/log";

checked.on((e) => log.info(`checked ${e.location}`));          // a chest opened, a heart taken
granted.on((e) => log.info(`got ${e.count} x ${e.item} (${e.reason})`));
```

Each event is a value with `on(listener)`, as `update` is, and returns a subscription (`off()`).

A **check** and an **item** are different things (the spec's 8.2): opening a chest is a check, and its item is a grant.
In a multiworld, a chest may hold another player's item, so the check comes without a local item; and an item sent by
another player arrives without a check. Keep them apart. What a chest itself holds is set with a reward
(`rules.rewards` of `claysong/rules`, [Rules](rules.md#rewards)), by the same `location` the check names.

Both need `items.read`, and fire after `update` at the frame's serial point, once for each check and each item, in the
order the game made them. The game adds items on its own threads; they are told at the next frame.

### Names are the game's own

| What | Named by | Example |
|---|---|---|
| An item | the game's actor name of it: every one your game has is in its `items` list ([`Longshot.exe mod data`](tools.md#data)) | `Item_Bomb`, `Item_Melody_SariaSong` (a song) |
| A place (a check) | `map/id`: the map Hero was in (as `state().map` of `claysong/game`) and the placement's 64-bit id, 16 hex digits | `InsideTheDekuTree/00a1b2c3d4e5f607` |
| A reason | why an item reached the pouch, in the API's own words, plus `learned` for a song | `pickedUp`, `bought`, `borrowed`, `event`, `script`... |

The ids are stable: the same chest has the same id in every save and every session. Readable names for places (which
chest is which) are not in the API yet; a tracker keeps its own table from id to name.

### What counts

- **Checks**: anything whose done state the save keeps by its placement: chests, heart containers, pieces of heart and
  other collectibles. Places the game sets back by itself (pots, grass, some enemies) come with `resets: true`: they are
  no lasting check, and most mods skip them. A save loaded does not report the places that save already had done.
- **Items**: everything that goes into Hero's pouch (items, ammunition, masks, pieces of heart, Gold Spider tokens)
  and songs (`reason: "learned"`).
- **Not items here**: rupees, hearts and heart containers (`player.state()` has them).
- **Dungeon items** are named `Item_Dungeon_<Map|Compass|BossKey|SmallKey>_<dungeon>` (the game's DungeonInfo flags;
  your game's are in its `items` list): `grant`, `held` and `remove` take them.

### Reading the inventory

`held(item)` says how many Hero holds now (1 or 0 for a song), or `null` when the game cannot say (the title
screen). It asks the game at the call, so ask it in `update` or an item event, not every frame for a long list.

## Giving items

```ts
import { grant } from "claysong/items";

// needs "items.grant" in mod.toml's permissions, and "multiplayer": "all" or "host"
const result = await grant("Item_Bomb", { count: 5, key: "ap-item-42" });   // "given" once it arrived, or "known"
void grant("Item_Melody_SariaSong");                                        // one, with no key: no need to wait
```

`grant(item, options)` answers with a **Promise** that settles when the grant is done: `"given"` once the item has
reached Hero (at the frame after its `granted`), `"known"` at once when a grant with this key was made before, and
`"dropped"` when the game takes nothing of that name. A pouch with no room keeps it waiting, the Promise too. It takes
an options record, `{ count, key }` ([GrantOptions](reference.md#grantoptions-record)):
both may be left out (one, no key), and so may the record. `count` is 1 to 999; a `key` is 1 to 200 bytes. A name that
is not an item's name is `UnknownNameError`; a count or key out of range `ArgumentError`; a full queue (65,536 grants)
`LimitError`. An item a mod's [content module](content.md) added is named by its id, `"owner/name:Rupee7"`, or
`":Rupee7"` for the mod's own (its game name, `Obj_M37444242_Rupee7`, works too); `held` takes the same.

- The grant **waits in the mod's queue** and is given at the next frame where the game can take an item: in play, not
  in a cutscene, not loading. One is given a frame.
- The queue is **kept on the PC** (`claysong_mod_items.txt` in the user folder), so a crash or a quit does not lose a
  grant: the next session gives it.
- **A key makes a grant once only.** With a key, a second `grant` with the same key does nothing and settles `known`,
  in this session and later ones. A multiworld client uses the server's item index (or the sender and the location) as
  the key, and can then grant everything the server sends after a reconnect without counting.
- **Saves and loads.** A grant given since the game last saved is not in the save. When a save is loaded, such grants
  wait in the queue again and are given again; once the game has saved after a grant, a load does not give it again.
- When it arrives, `granted` fires with `mod` (your id) and `key`, `reason: "script"` (`learned` for a song):

```ts
granted.on((e) => {
  if (e.mod === "mooki/ap-client") log.info(`received ${e.item} (${e.key})`);
});
```

- `pending()` says how many of your grants wait.
- `remove(item, { count })` takes items from Hero at the call (count 1 to 999, one when left out; a song by unlearning
  it), in play only: elsewhere it takes nothing and returns `false`. Nothing is queued, a load does not give it back,
  and `granted` does not report it.
- A name the game does not have is dropped when its turn comes, with a line in the log. A pouch with no room takes
  nothing: the grant then waits in the queue and is tried again some seconds later (the log says so once), and
  `granted` fires when it is taken.
- A mod keeps at most 16,384 grants with a key (each key is kept for ever, to stay known); past it a grant with a key
  is `LimitError`, and the log says so.

A grant waiting from an earlier session (the queue is kept on the PC) has no Promise in this one: `granted` with your
`key` tells when it arrives. A mod that stops leaves its Promises pending; its grants still wait in the queue.

**Each grant belongs to a save slot**: the one loaded when it was asked. It is given only while that slot is the one
played, so a multiworld mod's items follow the save they were sent to: loading another slot leaves them waiting
(`pending()` counts only what the slot played now would be given), and loading theirs again gives them. A grant asked
with no slot loaded (the title screen, a new game not saved yet) is given in whatever is played, and takes the slot of
the next load or save; if it is still waiting and that slot knows its key for the mod already, it settles `known` and
is dropped (one already given takes the slot, and the slot's other row of that key goes). Keys are known per mod and
slot. After a save is loaded, nothing is given until the game has said which slot it was (half a second at most).

What happens to a slot's grants follows its playthrough:

- **Deleted, or a new game made or saved over it**: the old playthrough's keys are forgotten there (a key sent again
  is given to the new one), and its grants still waiting go to no slot, so they reach whatever is played next.
- **The played game saved into another slot** (a copy): the keys it knows, and the grants given since its last save,
  go with it to that slot; the slot it came from keeps its own, and is given again what its file does not have. Grants
  still waiting stay with the slot they were sent to.
- **A queue from before grants had slots**: its saved keys are known in every slot, so nothing granted before is
  granted twice in any of them.

These follow what the game tells of its save files (Preview: a slot deleted, a new game and a copy are not yet
checked in the game).

## In the fake game

| Call | What it does |
|---|---|
| `game.checkPlace(id, { map, resets })` | Hero checks a place (`id`: 16 hex digits; the map is the current one unless given) |
| `game.takeItem(item, count, reason)` | An item reaches the inventory by the game's doing (`reason` default `pickedUp`) |
| `game.setHeld(item, count)` | What `held` reads, with no event |
| `game.saveGame(slot)`, `game.loadSlot(slot)`, `game.reload()` | The game saves (the grants given so far are in the save); a save is loaded (grants given since the last save wait again) |
| `game.grants` | The mod's grants as the game's queue keeps them: `{ item, count, key, state }`, `state` `"queued"`, `"given"` or `"saved"` |

Each is reported at the next frame, as in the game; a queued grant is given after a frame's events, in play only, one
a frame, its `granted` comes the frame after, and its Promise settles `given` the frame after that. See the examples
[item-tracker](examples/item-tracker) and [check-gift](examples/check-gift).
