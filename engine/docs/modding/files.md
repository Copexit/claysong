# Files in a mod: the RomFS layers

This page is for mod authors. It says how Claysong serves the files of the mods that are on, and what happens when
several mods have the same file. [The mods reference](../dev/reference/mods.md) has the rest of the file contract: where mods live, the
list and its order, the size table and the code mods.

## Layers

The game's data is a read-only file system, the RomFS. Claysong serves it as layers:

- **Layer 0** is the game's own RomFS, extracted from your dump. A mod never ships it.
- **Each mod that is on is a layer above it**, in the order of the Insert menu's Mods tab (the profile's `profile.json`). The mod lowest
  in the list is the top layer.
- A path that no mod has is the game's own file.

Which files your game has (its models, textures, sound archives and streams, tables, maps, text archives) is in the
reference your game makes on your PC, [`Longshot.exe mod data`](tools.md#data): each row names its file in the RomFS.
- A path that several mods have is served **the last layer's copy** (the mod lowest in the list), whole. The Mods tab
  says how many of a mod's files are taken by a mod lower in the list.
- An **archive** that several mods ship whole (a `.zs` file that is a SARC archive in the game: an actor pack, a text
  archive) is made one archive of all their copies: each file inside it from the mod that changed it from the game's,
  the mod lower in the list where several did (the log names both). A file the lowest mod's copy leaves out is left
  out. A copy that cannot be read, or an archive that would be too large, leaves the lowest mod's whole copy served.

A mod's files are the ones under its `romfs` folder, at the path they have there:

```
mods/
  01-brighter-ui/romfs/UI/Some/File.bntx.zs      replaces the game's UI/Some/File.bntx.zs
  02-other/romfs/UI/Some/File.bntx.zs            lower in the list: this one is served
```

The layers are built at each start, before the game opens its first file, and again while the game runs when a folder
mod's `romfs`, `patches` or content module changes ([hot reload](dev.md#files-content-and-patches)). The log says what
each mod's layer holds:

```
mods: local/tougher-octoroks: 0 RomFS files, 1 typed patches
mods: merged files: 3 served from modcache (0 written now), 2 ms
```

With no mod on, nothing is indexed and nothing is written: every file is the game's own.

## Pack members by their path

Many of the game's files live inside archives: an actor pack (`Pack/Actor/<Actor>.pack.zs`) holds the actor's parameter
files, and the same parameter file is often in many packs (one drop table is in about three hundred). Replacing the
whole pack to change one file inside it means shipping the game's other files, and two mods that change different files
of one pack would fight over the whole pack.

Ship the one file instead, in a folder named as the archive, at its path inside the archive:

```
mods/
  03-tougher-octorok/romfs/Pack/Actor/Enemy_Octorok.pack.zs/Life/LifeParameters/Enemy_Octorok.game__life__LifeParameters.bgyml
```

- The folder `romfs/<archive's path>/` is a folder whose name ends in `.zs`, named as the archive's file is in the RomFS.
  Use the archive's exact spelling for the member's path: names inside an archive are matched exactly, case included.
- The member goes into **every pack of the game's that carries a member of that path**, not only the one its folder
  names: the game loads a file by its path once, from whichever pack it reads first, so every copy has to agree.
- A member the named archive does not have is added to that archive alone. Its name must be printable ASCII with `/`
  between its parts. Other packs only have members they already carry replaced.
- The archive the member goes into is the one the layers serve: the game's own, a mod's whole copy of it, or the one
  archive made of several mods' copies. Each member keeps the alignment its archive gave it.
- Two mods that put the same member into one pack: the mod lower in the list wins it, in every pack. The log names
  both, and the Mods tab says the other's member is taken.
- A mod lower in the list that serves the whole pack and changes that member in it wins over a member file of a mod
  above it (last layer wins). A whole copy that leaves the member as the game has it does not. Where several mods' copies
  of the pack are made one, the copy that changed the member decides, not the lowest copy.
- A member file whose archive no mod and not the game has goes nowhere; the Mods tab says so.

Claysong writes each changed pack on your PC, in `modcache/files/`, and serves it in the game's pack's place. The first
start after a change looks into the game's packs once to find which carry the members (a few seconds), and keeps what it
found in `modcache/members.txt`. A start with the same files makes nothing again.

## Typed patches: changing keys, not whole files

Most balance and behaviour changes are a few values in a parameter file (`.bgyml`, `.byml`). Shipping the whole file
means shipping the game's file, and two mods that change different values of it fight over the whole file. A typed patch
names only the keys it changes, and Claysong applies it to your own copy of the file at the start.

Put patch files in a `patches` folder beside your mod's `romfs` folder, at any path, ending in `.json`:

```
mods/
  03-tougher-octorok/
    romfs/                                    (a mod is a folder with romfs, exefs or cheats: it may be empty)
    patches/Life/LifeParameters/Enemy_Octorok.json
```

```json
{
  "target": "Life/LifeParameters/Enemy_Octorok.game__life__LifeParameters.bgyml",
  "description": "Octoroks take three hits",
  "ops": [
    { "op": "set", "path": "MaxLife", "value": 12 },
    { "op": "set", "path": "Speed", "value": 1.5, "type": "float" },
    { "op": "add", "path": "Drops/-", "value": { "Name": "Rupee", "Count": 1 } },
    { "op": "remove", "path": "Unused" }
  ]
}
```

(`MaxLife` is the file's own key. The other three show the forms only: the file has no such keys, so the log would name
them as left out.)

- `target` is the file's path inside the RomFS, `/` between its parts (no leading `/`, no `.` or `..` part, no `\` or
  `:`). When it is a file of the RomFS (the game's own, or one a mod serves) that file is
  patched; otherwise it is a path inside the packs, and the member is patched in **every pack that carries it**, as a
  member file is.
- `ops` are applied in order. `path` names a value from the file's root, its parts between `/`: a key, an array's
  index, or a hash map's key as a number (`0x1A2B3C4D` or decimal). Inside a part, write `~1` for a `/` and `~0` for a
  `~`.
  - `set` changes the value at `path`. A number keeps the type the value has (an int stays an int, a float a float)
    and must fit it; `type` names another (`bool`, `int`, `uint`, `float`, `int64`, `uint64`, `double`, `string`,
    `null`).
  - `add` puts a new value in: a new key of a dictionary or hash map, or into an array before the index (`-`: at its
    end). Without `type`, a whole number is an int, another number a float, an object a dictionary, an array an array.
  - `remove` takes the value at `path` out.
- Any other key is an error, except `description` and keys starting with `$`.
- An op that does not apply (its path is not in the file, its value does not fit) is left out, the others are applied,
  and the log and the Mods tab say so. A file that is not a patch file is named, with the line and what is wrong.

**Order and conflicts.** The patches of one file are applied in the order of the mods in the list, the mod lowest in the
list last, so its value wins. Two mods that change different keys of one file both apply. Two that set the same key to
different values are a **conflict**: the log and both mods' lines on the Mods tab name it ("Both 01-life and
03-life-too set Octorok's Life: 03-life-too's is used"), with the value used in the end (when the lower mod's op does
not apply, the other's; when a mod lower still serves the whole file, that file's); move a mod in the list to choose. Two mods adding to the end of
one array are not a conflict: both are added. A mod lower in the list that ships the whole file (or the whole member,
or the whole pack with its own change of the member) wins over the patches of mods above it, as layers do.

The patched file is written on your PC by Claysong's own writer and kept in `modcache/files/`; the game's parser only
ever sees a well-formed file. Nothing of the game's file is in your mod: share the patch file freely.

### Rows, placements, texts, flags and rails

Five more kinds of patch file, for the files that are lists of things rather than one thing's keys. Each has its own key
in place of `ops` (one kind a file), and a script mod's [content module](content.md) writes these for you. A content
module can also give any patch file of this page as a call, [`patch`](content.md#typed-patches), which the content stage
writes as such a file of the mod.

**Rows of a table** (`"rows"`): the game's data tables (`RSDB/*.rstbl.byml.zs`) are arrays of rows, each named by its
key column (`__RowId`, or the one `"column"` names), kept in that column's order.

```json
{ "target": "RSDB/ActorInfo.Product.111.rstbl.byml.zs",
  "rows": [
    { "op": "add", "key": "Obj_M37444242_Rupee7", "from": "Obj_Rupee_Blue", "set": { "ModelVariationFmabFrame": 3.0 } },
    { "op": "set", "key": "Enemy_Octorok", "path": "CalcRadius", "value": 50.0 },
    { "op": "remove", "key": "Obj_Unused" } ] }
```

`add` puts a new row in at its sorted place: the whole row (`"value"`), or a copy of the row of another key (`"from"`)
with the paths of `"set"` set where the row has them and added where not (a copied row's `ActorName`, when it names the
row copied, names the new row). `set` changes a path inside the row of `key` (a number keeps the value's type, as for
keys), `remove` takes the row out. A key the table has already does not add; a key it has not does not set.

**Placements in a map** (`"placements"`): a map's file (`Banc/<map>/<map>_<Child|Adult>_<Dynamic|Static>.bcett.byml.zs`)
lists its placed actors, each named by its 64-bit `Hash`, written as `"0x"` and up to 16 hex digits.

```json
{ "target": "Banc/ForestFolkForest/ForestFolkForest_Child_Dynamic.bcett.byml.zs",
  "placements": [
    { "op": "add", "hash": "0xb8d89c9c5eee78d8",
      "value": { "Gyaml": "Obj_Pot_A_01", "Translate": [-77, 117, -4], "Rotate": [0, 0.785, 0],
                 "Dynamic": { "Drop__DropActor": "Obj_Rupee_Red" } } },
    { "op": "set", "hash": "0x1234567890abcdef", "path": "Dynamic/Drop__DropActor", "value": "Obj_Rupee_Blue" } ] }
```

`add` appends the placement with its `Hash` and `Phive`/`Placement`/`ID` set to the hash (a hash the file has already
does not add), its `Translate`, `Rotate` (radians) and `Scale` numbers as floats and its `SRTHash` as a uint; `set`
changes a path inside the placement, `remove` takes it out. Choose a hash no other mod will: a content module's
placements get one made of the mod's id.

A `set` with `"rail"` in place of `path` and `value` makes the placement **follow a rail** of the same file (below):

```json
{ "op": "set", "hash": "0x1234567890abcdef", "rail": "0x9f3c2a1b4d5e6f70" }
```

Its `Rails` names that rail, in place of the rail of the same kind it named before (a walker follows one `Guide`) or
added when it named none, and its `MoveRadius` becomes the distance from where it is placed to the rail's farthest
place, unless it was larger already. A rail or a placement the file does not have does not apply. A content module's
[`patrol`](content.md#paths-and-patrols) writes these.

A `set` with `"hero"` links the placement to **another placement** of the same file, as the game links a character to
the places its schedule goes to:

```json
{ "op": "set", "hash": "0x1234567890abcdef", "hero": "0x0fedcba987654321" }
```

Its `Links` leads to that placement, in place of its hero to a placement of the same actor (a character has one anchor
of each kind) or added when it has none, and its `MoveRadius` reaches it. A content module's
[`schedule`](content.md#a-schedule) writes these.

**Rails of a map** (`"rails"`): a map's static file also lists its rails, the lines its actors move along (a walker's
path, a moving platform's), each named by its 64-bit `Hash`.

```json
{ "target": "Banc/SomeVillage/SomeVillage_Adult_Static.bcett.byml.zs",
  "rails": [
    { "op": "add", "hash": "0x9f3c2a1b4d5e6f70",
      "value": { "Gyaml": "Guide", "Name": "Guide", "IsClosed": true, "Points": [
        { "Gyaml": "Guide", "Hash": "0x9f3c2a1b4d5e6f71", "Translate": [12, 40.2, -8],
          "Control0": [10, 40.2, -8], "Control1": [14, 40.2, -8], "PrevDistance": 9.1, "NextDistance": 8.2 },
        { "Gyaml": "Guide", "Hash": "0x9f3c2a1b4d5e6f72", "Translate": [20, 40.2, -8],
          "PrevDistance": 8.2, "NextDistance": 9.1 } ] } },
    { "op": "set", "hash": "0x1122334455667788", "path": "IsClosed", "value": false } ] }
```

`add` appends the rail with its `Hash` set to the hash (a hash the file has already does not add). The rail has
`Points`, 2 to 256, each with a `Hash` of its own (`"0x..."` or a whole number) and a `Translate`. The way from a
point to the next is a curve that leaves toward the point's `Control1` and arrives from the next point's `Control0`; a
point without them is a corner. `NextDistance` and `PrevDistance` are the length of the way to the next point and from
the one before. A point may have a `Rotate` and a `Dynamic` (a walker's wait there: `WaitFrame`, `WaitASKeyName`,
`IsAdjustPosAndDirToPoint`). The numbers are written as the game's types whatever the JSON says: a `Hash` a uint64, the
three-number lists, the distances and `WaitFrame` floats. `set` changes a path inside the rail, `remove` takes the rail out; a placement that
still names it is not changed. A content module's [`path`](content.md#paths-and-patrols) writes a `Guide` rail from
your points, handles and lengths made for you.

**Texts by label** (`"texts"`): a language's text archive (`Mals/<language>.Product.<n>.sarc.zs`) holds message files;
`"file"` names one, and its ops change labels.

```json
{ "target": "Mals/USen.Product.110.sarc.zs", "file": "ActorMsg/PouchContent.msbt",
  "texts": [ { "op": "set", "label": "Obj_Rupee_Blue_Name", "text": "Sky Rupee" },
             { "op": "remove", "label": "Obj_Unused_Name" } ] }
```

`set` gives the label its text (added when the file has none), `remove` takes the label out. A line break is `\n`; the
game's control tags are written between braces, so a brace of the text is written twice (`{{`, `}}`): a tag by its
numbers, `{tag:<group>.<type>:<hex>}`, as `read.text` with `{ tags: true }` gives the game's, and the named ones
(`{color:red}`...) once a build knows them ([control tags](content.md#control-tags)). An op whose text has an unknown
tag does not apply, and the log names the tag. `"create": true` makes the message file when the archive has none of
that name (a mod's own: [`messages`](content.md#new-message-files) writes these). `"replace": true` changes only the
labels the file has: a set of a label it lacks does not apply (the log names it) rather than adding one, as a
[game language](i18n.md#game-languages)'s texts are applied. One patch file is one language: a
content module writes one for every language the game has. Where no mod serves the archive, the patch applies to the one Claysong's build reworded for
the PC (the microphone hint), so that wording stays.

**Flags** (`"flags"`): the game's flag list (`GameData/GameDataList.Product.<n>.byml.zs`) keeps its flags in a list for
each kind, each named by the MurmurHash3 x86 32 of its name. Only `add`:

```json
{ "target": "GameData/GameDataList.Product.110.byml.zs",
  "flags": [ { "op": "add", "name": "M37444242.ChestOpened", "kind": "bool" },
             { "op": "add", "name": "M37444242.Mood", "kind": "enum", "values": ["Calm", "Angry"], "default": "Calm" } ] }
```

`kind` is `bool`, `int`, `uint`, `float`, `enum` or `string`, `default` its value at the start, `values` an enum's names,
`reset` the game's `ResetTypeValue` bits. The flag goes at the end of its kind's list and is **never saved** (its
`SaveFileIndex` is -1); a name whose hash the list has already does not add. A content module's
[`flag`](content.md#flags) writes these for you, with names no other mod has.

Kind `bool64` is the one saved yet: a placement's done flag (a chest opened, a heart taken), `"saved": true`, its `name`
the placement's 64-bit id as `"0x"` and 16 hex digits, no `default` or `values`:

```json
{ "op": "add", "name": "0x1a2b3c4d5e6f7081", "kind": "bool64", "saved": true }
```

It goes in at its sorted place in the list of such flags, which the game keeps sorted, so no offset of the save moves: a
save made with it loads without your mod (the key is skipped), and one made before it loads with it unset. A key the list
has already does not add. `"saved"` on any other kind is refused: such a flag would move the save's offsets. **Preview**:
not yet seen in a game run ([content.md](content.md#saved-flags)). A content module's `patch` with one needs the permission
`save.flags`; [`flag`](content.md#saved-flags) with `saved: true` writes one for your own placement.

Conflicts are as for keys: two mods adding one row's key, setting one path of one row, placement or rail, one label,
or adding one flag's name, to different values are named, the lower mod's used. Two mods giving one placement different
rails are one too; two links of one placement to different placements both apply.

### Event flows

The game's cutscenes and the scripted moments around them (a song played, a chest opened, a door's question) are **event
flows** (`Event/EventFlow/<name>.bfevfl.zs`): graphs of events, each an action of an actor, a switch on a query, a fork, a
call into another flow. A `"flow"` patch adds events to one and routes around the game's, by the flow's own event names,
so the mod ships no part of the game's file:

```json
{ "target": "Event/EventFlow/Dm_SY_ClayFlute.bfevfl.zs",
  "flow": [
    { "op": "action", "id": "Tune", "actor": "GameSystemActor", "action": "EventTriggerPlayAutoFixedTune",
      "params": { "IsLearningWarpMelodyDemo": false }, "next": "Event137" },
    { "op": "branch", "id": "TuneIfSung", "before": "Event171", "flag": ":Sung", "then": "Tune" } ] }
```

- **`action`** adds an action event: an `actor` and its `action` the flow already has (the game's own actions, by their
  names in it), its `params` (a bool, a whole number, another number or text each; none: no params), then `next` (an
  event; none: its branch ends there).
- **`branch`** checks a bool game flag before an event: whatever went to `before` goes to the check instead (the events
  before it, a switch's cases, a fork's branches, an entry point that started there), which goes on to `before` while the
  flag is clear and to `then` while it is set. (It is the game's own check, `EventQueryIsGameDataBool`, which answers 0
  for a set flag and 1 for a clear one: in a flow you read, a check's case 0 is the flag set.) A fork's join is never
  moved: the fork still waits on its own. Two checks before one event chain, the later one on the earlier one's clear
  side. The flag may be the game's own, by its name,
  or a mod's [content flag](content.md#flags) by its id, as the runtime takes your content: `":Sung"` is your mod's
  own, `"owner/name:Sung"` another mod's. The mod's script sets it, and the flow reads it as it gets there.
- An event is named by its name in the flow (`"Event171"`) or by an `id` an op before it in the same patch gave. Each op's
  `id` is the mod's own (a letter, then letters and digits, at most 24); its event's name in the flow is the mod's name,
  a `.` and the id, so two mods' ids never meet.
- An op that does not apply (an event, an actor or an action the flow does not have, an id used twice, a text param over
  65535 bytes, the longest a flow holds) is left out, the rest applied, and the log says why.
- A flow patch applies to an event flow alone, by the file's own header: one aimed at another file fails by itself, and
  that file's other patches still apply. A flow whose flowchart or events are not before its relocation table (a
  damaged file, or one in its place) takes no flow patch. The patches of one flow are applied in the order of the mods in the list, each on
  what the ones before it made. They are never a conflict: each mod's events are its own.

To see a flow's events and their names, read your own copy of the file with any BFEVFL reader (the
[evfl](https://github.com/leoetlino/evfl) library prints them). The patched flow is written by Claysong's own writer,
keeping every byte of the game's file as it is and adding the new events after it
(`game/crates/content/src/evfl.rs` has how).

## The merged-file cache

Everything Claysong makes from the game's files and the mods' (merged archives, packs with members put in, patched
files, the size table) stays on your PC, in the game folder's `modcache/`. It is never shipped. Each made file is named by the content of
what it was made of, so switching back to a set of mods you used before finds its files made already. Files no mod that
is on uses are removed, oldest first, at each start while `modcache/files/` holds more than about 1 GiB (the log says how
many). Deleting `modcache/` is always
safe: the next start makes what it needs again.

## The resource size table

The game sizes the memory it loads a file into from its entry in the resource size table
(`System/Resource/ResourceSizeTable.*.rsizetable.zs`). A file larger than the game's own needs a larger entry, and a file
the game does not have needs one of its own, or the game can wait at a loading screen for ever.

**Do not count on shipping a table.** Claysong computes the table from the final files at each start that needs it: the
game's entries, each served file's entry raised to fit its size, and each file inside a pack (`Pack/.../*.pack.zs`) the
same. A table a mod ships is still read: its entries are a floor (the larger entry wins), so an emulator mod made with
its own table keeps working. A table for another game version gives only the entries of its own mod's files.

The table is kept in `modcache/` with a record of the files it was made of, by their content: a start with the same mods
serves the table made before and does no work. Changing a file, the order or a switch makes it again.
