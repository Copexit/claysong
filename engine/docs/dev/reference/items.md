# Items

How `claysong/items` and the item rules of `claysong/rules` work inside the game: where checks and items are seen, how
a mod's grant reaches Hero, and where the game reads what a placement, an event, a shop and a bottle give. What a mod
sees is [Items](../../modding/items.md) and [Rules](../../modding/rules.md) in the
modding docs. Items and places are named by the game's own names: an item by its actor name (`Item_Bomb`), a place by
its map and its placement's 64-bit id.

| What | Where |
|---|---|
| The API: `checked`, `granted`, `grant`, `held`, `remove`, the grant queue | `game/crates/api/src/services/items.rs` |
| The game's half: the pouch's add watched, checks found, give and take | `game/crates/game-core/src/items.rs` |
| The rules' tables (`rules.rewards`, `prices`, `bottles`, `rupees`) | `game/crates/api/src/services/rules.rs`; the game's side `game/crates/game-core/src/rewards.rs` and `game/crates/game-core/src/rules.rs` |
| The sites | `items.pouchAdd`, `items.pouchAdded`, `save.load`, `rewards.drop`, `rewards.dropOther`, `rewards.gift`, `rewards.giftCount`, `rules.rupees`, `rules.bottle`, `rules.price`, `rules.priceOther` in `game/sites/sites.toml` |
| The checks | `cargo test -p api`, `cargo test -p game-core` |

## Items that reach Hero

Every item that reaches the pouch passes through the pouch's add, with its name, its count and the game's own reason.
Two sites watch it: `items.pouchAdd` at its entry (x1 the name, w3 the count, w4 the reason) and `items.pouchAdded` at
its return (bit 0 of w0: whether the add happened). They run on the game's threads; each add is recorded (a
per-thread stack, since the add calls itself to grow a wallet or a quiver) and handed over at the next poll on the main
thread, which fires `items.granted`.

The game's reason numbers map to Claysong's (`REASONS` in `game/crates/game-core/src/items.rs`): 0 `pickedUp`, 1 `used`, 2 `putBack`,
3 `broke`, 4 `sold`, 5 `bought`, 6 `borrowed`, 7 `event`, 8 `sequence`, 9 `script`, 10 `museumTrade`, 11
`museumReturn`; any other number is `unknown`.

Not pouch contents:

- **Songs** are `IsGet.<actor>` Bool flags, read at each poll (`reason: "learned"`); `game_core::songs` lists them from the
  player's RomFS.
- **Dungeon items** (`Item_Dungeon_<Map|Compass|BossKey|SmallKey>_<dungeon>`) are the game's `DungeonInfo.<dungeon>`
  flags, which give, held and take read and write. A dungeon the player's game has no flag for is no item.

## Checks

A checked place (a chest opened, a heart taken) is a `Bool64bitKey` flag named by the placement's id. The game's setter
was not found, so each poll compares the container with its copy from the last: a flag gone from 0 to 1 is a check. A
save loaded puts the flags back as that save had them: a lasting flag going from 1 to 0, or the container replaced,
says so, and the next poll starts again from the save's flags. Nothing is read and no site is on until a running mod
holds `items.read` or `items.grant`.

## Grants

`grant(item, { count, key })` queues the grant; one grant a frame is given when the game can take one (`ready`: a save
loaded, Hero in play, no event, nothing loading) and its mod runs. A pouch content is given through the event action
`OneShotAddOrRemovePouchContent` with the reason Script, as the Debug tab's Inventory page adds one; a song by its
`IsGet` flag; a dungeon item by its flags. `remove` takes through the same action with a negative count.

A grant is queued, then given (the game took it since its last save: a save loaded or the game's next start puts it
back to queued), then saved (the game saved after it: one with a key is kept so for ever, so the key stays known; one
without is dropped). The queue is one file in the player's user folder, `claysong_mod_items.txt`, written whole at a
frame's end when it changed, one line a grant: `<q|g|s> <count> <mod id> <item> <key>`. It is per mod, not per save
slot.

## The rules' tables

Each rule kind is a table the API makes from every running mod's rules and publishes whole; the site's inline C calls a
host function `longshot-game` exports with the table's pointer, and reads none of its fields itself. While no rule of a
kind was ever set its sites cost one load.

### What a placement gives

When the game creates an actor that drops something (a chest, a pot, an enemy), it reads the drop's actor name from the
actor's placement (its parameter `Drop__DropActor`, or `Drop__OverwriteDropActor`) into the drop's record. The sites
`rewards.drop` and `rewards.dropOther` sit just after the two callers of that reader: a reward whose placement id is the
dropping actor's writes its item's name in place of the game's. So the reward is the item the drop is, its model and what
reaches the pouch. It applies to drops set up after the table is published, that is when the placement's actor is
created (its map loaded, or the actor coming back in range). A placement whose id cannot be read (no saved key) is never
matched.

**What an event gives**: `rewards.gift`, in `OneShotAddOrRemovePouchContent`, turns the item an event action is about to
give, by name, map and giver's placement, into another; `rewards.giftCount`, later in the same action, gives the gift's
count. A giver's reward wins over a map's, a map's over one for any map.

### What a shop asks

The sites `rules.price` and `rules.priceOther` are after the price reader of a shopkeeper's offers' set-up (its two
walks): the entry's price is taken from the table by its item, the host's map and the shopkeeper's placement. A shop
already open keeps its prices until it sets its offers up again.

### What a bottle is filled with

`rules.bottle` is in `OneShotPushToEmptyBottle`, before the pouch's fill: the content's number (w2) is replaced from the
table. A cow's milk is such a fill. The numbers are the pouch's own, asked of its name lookup for each rule's two names
when the table is made (once a save is loaded); a name it does not know leaves the rule out, and the log says so.

### Rupee gains

`rules.rupees` is in the pouch's add, where it is about to add rupees to the wallet (w28 the amount, w24 the reason's
number): the amount is multiplied by every matching rule's scale (`where.reason` keyed by the reason), rounded to the
nearest whole one (halves up), at least 0. An amount of 0 or less (spending) is the game's.

## What a game run has to confirm

All of this was read from the game's code; the feature tests are its only runs. A first run should confirm:

- A chest opened fires one check with its map and id, and its item one `granted` with the right reason; a pot fires a
  check with `resets: true`; a save loaded reports no old checks.
- A grant arrives in play, is given back after a load of a save made before it, and is kept as saved after a save.
- A reward changes a chest's item, its model and what reaches the pouch; an event's gift and its count change.
- A shop's price set is the one shown and the one paid.
- A cow's milk is replaced by a bottle rule's content.
- A rupee rule scales gains of its reason, and the wallet's size still holds a scaled gain.
