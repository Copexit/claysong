# Content

How `claysong/content` works inside the game: the content stage that runs a mod's content module once at the start,
the files made of its declarations, the RomFS layers that serve them, and `content.read`, the game's data as the mods
left it. What a mod sees is [Content](../../modding/content.md) in the modding docs; models, skins and
animations are [Assets](assets.md).

| What | Where |
|---|---|
| The stage's declarations, the names they gave, `content.read` | `game/crates/api/src/services/content.rs`; the stage run by `api::loader` |
| The plan: declarations checked, mod-owned names, the outputs | `game/crates/content/src/plan/` |
| Typed patches (rows, texts, placements, rails, flags) applied to the game's files | `game/crates/content/src/patch/` |
| A path's curve: the rail made of a mod's points | `game/crates/content/src/plan/curve.rs` |
| The RomFS layers | `game/crates/content/src/layers.rs` |
| The reader of `content.read` | `game/crates/content/src/read.rs`, `game/crates/longshot-game/src/reader.rs` |
| The checks | `cargo test -p content`, `cargo test -p api`; `game/crates/content/vectors/content.json` holds the game side and the fake game (`mod-tools/lib/fake-content.js`) to the same outputs |

## The stage

A mod's content module runs once while the game starts, before the game opens its first file: the loader drives it at
`game_init` (`content_begin`, the module run in the `content` context, `content_end`, or `content_abort` when it fails).
Its calls declare what the mod adds into a `content::plan::Content`; the loader makes the outputs from it, and a later
start with the same files takes the plan from the cache instead of running the module. Every mod's declarations are
given to the runtime's services at the first acquire phase and kept for the session, so `items.grant("owner/name:id")`,
`actors.list` and the others resolve a mod's own names, and the declarations are features (`has()`) from then on.

**Mod-owned names.** A mod's word is `M` and 8 lower-case hex digits, the FNV-1a 32 of its id (`owner/name`), the same
at every start and on every PC. A new actor's or item's game name is `<category>_<word>_<id>`, the category being the
first part of the actor it copies (`Obj`, `Enemy`, `Npc`, `Item`..., `Mod` when it has none), at most 63 bytes. A
model's name is `<word>_<id>`; a message file's `<folder>/<word>_<name>.msbt`; a flag's `<word>.<id>`; a placement's id
the FNV-1a 64 of `claysong content place`, the mod's id, the map's file and the id, each followed by a NUL. A
placement's SRTHash is not known: the FNV-1a 32 of its scale, rotation and position stands in.

**The outputs**, in the stage's folder (`modcache/content/<key>/`): typed patches (`patches/rows-<table>.json`,
`texts-<code>-<n>.json`, `place-<n>.json`, `change-<n>.json`, `rails-<n>.json`, `anchors-<n>.json`, `walk-<n>.json`,
`schedule-<n>.json`,
`flags.json`, `patch-<n>.json`, `pouch.json`), each new or changed actor's pack spec (`packs/`), behaviour-tree changes (`trees/`), the mod's files copied or made on the player's
PC by a recipe (`skins/`, `romfs/`: `bntx:`, `bwav:`, `zs:`), and `plan.json` last.

**The layers.** Layer 0 is the game's own RomFS; each mod that is on is a layer above it, in the list's order, and a
path several layers have is served the last layer's copy whole. A file made in `modcache/` (a merged archive, the
resource size table fitted to the served files) is served in the copies' place. The table is published whole: a game
open takes it with one short read lock, so it never waits for a rebuild and never sees half of one.

## New flags in the game's list

A content module's `flag` adds an entry to the game's flag list for the session. A **saved** flag (`saved: true`) is a
`bool64` flag only: a `Bool64bitKey` entry whose key is the id of the mod's placement of its id. The list is sorted by
key and the save writes the keys set of that list, 8 bytes each, in the room the save keeps for every entry, so the
stage puts the new entry in at its sorted place (`apply_flag64` in `patch/apply.rs`) and no offset of the save moves. A
key of 0 is refused (the game takes it for no flag). A saved flag of another kind is refused, since it would move the
save's offsets. Declaring a saved flag needs `save.flags`. A name whose hash the list already has is not added, and the
log says so.

`has("content.flag.saved")` stays false until a game run has shown the cases below.

## Paths and patrols

`content.path`, `content.patrol` and `content.schedule` make what the game's own scheduled characters have, read from
the game's files:

**The rail.** A map's static file (`..._Static.bcett.byml.zs`) has a `Rails` array beside its `Actors`. A walker's rail
has `Gyaml` and `Name` `Guide`, its `Hash` (a uint64), `IsClosed` and `Points`; a point has `Gyaml` `Guide`, its own
`Hash` (a uint64), `Translate`, and where the rail curves `Control0` and `Control1`, `PrevDistance` and
`NextDistance` (floats; an open rail's first point has no `PrevDistance`, its last no `NextDistance`). A point may have
a `Rotate` and a `Dynamic` with a wait (`WaitFrame`, a float), an animation (`WaitASKeyName`) and
`IsAdjustPosAndDirToPoint` (true wherever the point has a `Rotate`, and only there): a path's point with `wait` is
written so, its seconds as 30 frames each. The game's waits are on corners and on rounded points, on closed and on open
rails alike; most are 60 to 900 frames. A point may also wait for a flag (`OnFlagName`, `OffFlagName`): not written.

**The curve.** The way from a point to the next is the cubic Bezier from the point by its `Control1` and the next
point's `Control0` (a point without them standing for its own handle): over the game's 1,296 Guide spans, that curve's
length measured in ten straight pieces is the stored `NextDistance` to a millimetre at the median. So
`plan/curve.rs` measures a way the same. The game's handles are 0.20 to 0.38 of their stretch (the quartiles; the
median 0.28) and follow the slope in three points of five: the stage's are a third, along the curve's direction in
all three axes. A path's direction at a point is its two stretches' directions, each weighed by the other's length.

**The reference.** A placement that follows a rail has `Rails`: a list of `{ Dst, Gyaml: "Reference", Name:
"Reference" }`, `Dst` the rail's hash (a uint64). It also has a `MoveRadius` (a float): on the game's placements that
only follow a rail it is the distance from the placement to the rail's farthest place, and larger where the placement's
`Links` lead further. The patch applier's `follow` (`patch/apply.rs`, a placements `set` with `"rail"`) writes both
from the document it is applied to: the reference in place of one to a rail of the same `Gyaml`, the radius the rail's
reach sampled 16 times a span, never smaller than it was. It is an op of its own because a placements `set` only
changes a key the placement has, and a number inside a list a patch adds takes its type from how the JSON wrote it (a
hash under 2^63 would be an int64).

**The schedule.** An NPC's AISchedule component is a file of its own in the RomFS
(`Component/AIScheduleParam/<name>...bgyml`), not a member of its pack; the actor's `AIScheduleRef` names it, through
its ActorParam's parents (`pack::reference`). Its `DefaultSchedule/ActionSchedule` is a list of actions, each with an
`ActionTimeDivision` and an `ActionType` (uints: the MurmurHash3 x86 32 of the game's name for each, `patch::flag_hash`)
and a `Setting`; `ConditionalSchedule` is a list of the same under a flag of the story's. The game's own
single-action wanderers are `{ ActionTimeDivision: Always, ActionType: Wander1, Setting }`, 29 of them: the action that
walks the Guide rail the placement names. The stage writes that action as a keys patch of the schedule file
(`patches/schedule-<n>.json`): the list set, the two names added with `"type": "uint"`, in `DefaultSchedule` and in each
entry of `ConditionalSchedule` alike (`ConditionalSchedule/<n>/ActionSchedule`). Each of those schedules has an
`EventEntry` of its own, the events of that state of the story: `OnPlayerTalk` is what the character says when
talked to. The stage first emptied `ConditionalSchedule`, which left the default's talk in every state, and in a
run in the adult village two of four characters then did not answer the talk button. The default's talk may not be
one that save's state can play (Npc_Hylia_007_Adult's default is a talk of its group, `..._C6_GT`, while its first
story schedule has a talk of its own, `..._C0_T`), so the stage changes the actions of every schedule and nothing else
of them. In the next run Npc_Hylia_007_Adult answered; two others still did not
([what a game run has to confirm](#what-a-game-run-has-to-confirm)). `Setting` has `IsTurnToTargetFromVeryClose: false` and `WaitMovePostTalkTime: 0`, as most of
the game's wanderers do, and `MovingAS: "Run"` for a run (no `MovingAS` is the actor's own walk). A run needs the
actor's clip of it: the 15 game actors whose schedules ask for `Run` each have `Def_Move_Run` (people) or `Move_Run`
(animals) in an animation file their Animation component names (`AnimationResources[].ModelProjectName`,
`Model/<name>.anim.bfres.zs`), and of the Highland bodies looked at (`ML`, `MN`, `MO`, `WN`, `WX`) only `MN` has it; one
without it stands still, as seen in a run with Npc_Hylia_005_Adult (an `MO` body). The stage asks `GameFiles::runs` and refuses a run for an actor without the clip
(`assets::anim_named`, `plan::RUN_CLIPS`). The stage reads the
player's schedule file first (`GameFiles::schedule_of`) to set what is there and add what is not, and the map's file to
refuse a placement that is not there or is another actor's.

**A day of several actions.** The game's schedules of one action are `Always`; its days of two are a `Noon` and a
`Night` action with a start hour each; its days of more (up to twelve) are `Free` actions, each with `StartTime` and
often `StartTime_Minutes` (uints). `content.schedule` writes one action as `Always` and several as `Free` with both
times. An action that goes to a place is `Action1` to `Action9` (the hashes of those names); the character's placement
has a connection (`Links`: `{ Dst, Src, Gyaml: "Reference", Name: "Reference" }`, `Src` its own hash) to a placement of the
actor `AnchorAction<n>`, which is only a place and a rotation. Its `Setting` has `ArrivalAS` (what it does there) and
`IsAlignmentWaitPosition` (it takes the anchor's rotation). The stage adds each place as such an anchor
(`patches/anchors-<n>.json`, its id [`anchor_hash`]) and links the placement to it with a placements `set` with
`"connection"`: the applier's `connection` replaces the connection to a placement of the same actor (the game's character has an anchor
of that number already) and makes `MoveRadius` reach it.

**A mod's own actor.** A copy's ActorParam inherits the `AIScheduleRef` of the actor it copies, a file of the RomFS
both would share. The pack builder (`pack::make`) takes a component file the pack does not hold from the RomFS
(`read("romfs:<path>")`), changes it and puts the copy in the new actor's pack under its name, so a routine of a mod's
actor is a `component AIScheduleRef` line of its pack spec with the same ops, and the game's actor's file is left. A
mod's own placement is added by `place-<n>.json` before the walk's patch applies; the stage does not look for it in
the game's file.

**The order.** One mod's patches of one file apply in their files' names' order: `anchors-<n>.json`, `place-<n>.json`
and `rails-<n>.json` (the places, placements and rails added) before `walk-<n>.json` (the placement that follows and
is linked).

A path's points are kept at least 0.65 apart: the village tests of the hand-written rails found a walker stalling
between points closer than its reach of one.

## Reading the merged data

`content.read` answers from the game's data as the RomFS serves it, every mod's layer included. A call checks its names
and queues the read (at most 64 wait, all mods together); a reader thread reads through `longshot-game`'s
`ContentReader` and settles the Promise at a later frame.

- **Rows**: `RSDB/<table>.Product.<n>.rstbl.byml.zs`, the highest `<n>` the RomFS has. The rows are indexed once by
  their `__RowId`, sorted in byte order, so a lookup is a binary search.
- **Texts**: `Mals/<code>.Product.<n>.sarc.zs`, the archive of the language asked, else the game's own. An actor's name
  is the label `<actor>_Name` in the pouch's, the enemies' or the people's message file; a map's name is its label in
  `LocationMsg/Location.msbt` with `_MQ`, `_Alternative`, `_Child`, `_Adult` taken off, else the label of its `Banc/`
  folder.
- **Components**: the actor's pack (`Pack/Actor/<actor>.pack.zs`), the component resolved and made a document.
- **Placements**: the map's `Dynamic` and `Static` files. A map's answer is made in parts and settles in parts; the
  reader waits while more than 8 MiB wait to be handed to the mods, and stops a read whose Promise was let go.

The bytes may come from a mod, so nothing in them is trusted: every offset is checked, containers nest to a fixed depth
and a value's JSON is capped. A file read once (a table, a language's texts) is kept for the session.

## What a game run has to confirm

Built from reading the game's files; the feature tests are its only runs in the game. A first run should confirm:

- A new item and a new actor copied from the game's appear and behave as the copied one; a changed game actor takes its
  changes.
- An item of a mod in a pause menu slot shows its icon.
- A placement of a mod's appears in its map, and a changed placement takes its change.
- New texts show, with the named control tags (`color`, `icon`, `page`) drawn as the game draws its own.
- A replaced music stream plays, and loops where it is set to.
- A saved flag is kept through a save and a load, an older save loads with it unset, and a save made with it loads
  with the mod off.
- A patrol: **seen in a run** (Windows, the adult village): the game's placed character walks to a closed path and
  around it, on a slope and round bends.
- Talking to a walker. **Seen in a run** with the story schedules kept: Npc_Hylia_007_Adult, who had not answered
  before, stops and talks. Npc_Hylia_052_Adult and Npc_Hylia_003_Adult did not answer while on their paths: for
  Npc_Hylia_003_Adult the talk's camera starts and lets go before the first line, and its other placement in the
  village, which follows no path, answers. Not yet known: whether those two answer at that spot on the game's own
  routine in the same save, and whether the walk is what ends the talk.
- A path's stops: the walker waits the seconds given (30 frames a second is read from the game's values, not measured),
  plays the animation and turns the way given; an open path is walked to its end and back.
- A schedule: the character changes action at each start, walks to a place by itself and stands there as given; whether
  the village's clock moves, and what a `Free` day does before its first start.
- A mod's own actor and placement: the copy patrols by the schedule in its pack while the game's actor keeps its own.
