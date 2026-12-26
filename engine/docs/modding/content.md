# Content: adding items, actors, models, placements, texts, flags and sounds

A mod can **add** to the game, not only change it: a new item, a new enemy or character, a model of its own, an actor
placed in one of the game's maps, a path through a map and a villager's day along it, new texts and message files, flags
of the game's own list, its own music in place of the game's, and any typed patch. The game reads its definition tables while it loads, before a script's first
frame, so what a mod adds is declared in a **content module** that runs once at the start (as Factorio's data stage
does), and Claysong makes the game's own kinds of files of it on your PC. The reference is
[claysong/content](reference.md#claysongcontent); how the game defines these things, and what is confirmed, is
[docs/dev/reference/content.md](../dev/reference/content.md). The example is
[seven-rupee](examples/seven-rupee).

**The game's names** (the actor to copy, the map, the item, the label, the model) are your own game's: these pages show
a few as examples and list none. Your game lists every one on your PC: [`Longshot.exe mod data`](tools.md#data), which the
launcher shows as the docs' Game data page.

> **Preview.** Built from reading the game's files; the feature tests ([a mod's own tests in the game](../dev/developing.md#run-the-game-for-a-test)) are its only runs in the game, and the list below says what they have not yet confirmed. [docs/dev/reference/content.md](../dev/reference/content.md#what-a-game-run-has-to-confirm)
> lists what a first run will confirm.

## In short

A new rupee worth seven, and a pot of the mod's own that drops it, declared by the mod's content module
(`src/content.ts`, named by `mod.toml`'s `"content"`), which runs once while the game starts:

```ts
import { actor, item, place } from "claysong/content";

const rupee = item({                        // a copy of the blue rupee, worth seven green ones
  id: "Rupee7",
  from: "Obj_Rupee_Blue",
  name: { en: "Seven Rupee" },
  pouch: { BundleActorNum: 7 },
});
const pot = actor({ id: "LuckyPot", from: "Obj_Pot_A_01" });
place({ id: "LuckyPot1", map: "ForestFolkForest", age: "child", actor: pot, position: [-77, 117, -4],
  params: { Drop__DropActor: rupee } });   // each declaration returns its game name, for the next
```

Then the mod's script gives it like any item: `items.grant(":Rupee7")`. The whole mod, with its colour and its tests,
is [seven-rupee](examples/seven-rupee).

## The content module

```toml
id = "local/seven-rupee"
runtime = "js"
content = "src/content.ts"
entry = "src/main.ts"
permissions = ["content.add", "items.grant"]
multiplayer = "all"
```

`"content"` names a module of the mod, TypeScript or JavaScript: the game compiles `src/content.ts` as it loads it, as
it does the entry ([How TypeScript runs](scripting.md#how-typescript-runs)). It runs **once**, while the game starts, before the game reads its first
file, and never again in that session:

- It has **no game**: no frames, no events, no state. It imports only `claysong` (the version, `has()`, the errors),
  `claysong/log`, `claysong/content`, `claysong/settings` (its `get` only: the mod's own values, read only),
  `claysong/files` and the mod's own files, its JSON files too ([a mod's own files](data-files.md): a table of items
  imported `with { type: "json" }`, or read at the call with `files.textSync`). The entry imports `claysong/content`
  too, for [`read`](#reading-the-games-data), but declares nothing: a declaration there is `ContextError`.
- What it declares is kept by the mod's files and the values of its settings marked `restart`: change one of those
  (in the Mods tab, the launcher, or the mod's own `settings.set`) and the content module runs again at the next start,
  with the new values. A setting without `restart` is read as it is at the start, and a later change of it is not seen
  until the files or a restart setting change. A setting of scope `save` reads its default there (no save is loaded).
- It needs the permission **`content.add`** (the player is asked: "Can add new items, characters and places to your
  game"), or, for a module that only gives [typed patches](#typed-patches), **`content.patch`** alone. Without the grant it
  does not run, and nothing is added; each declaration needs its own (`patch` needs `content.patch`, the others
  `content.add`).
- A mod with `content.add` cannot be `multiplayer = "local"`: what it adds is part of the world everyone plays in. A
  module of typed patches alone may be, as a mod's `patches/` files may.
- `"entry"` is optional with a content module: a mod that only adds things needs no script.
- A throw in the content module (a declaration refused, your own bug) adds **nothing** of the mod's content; the log says
  why. The rest of the mod still loads.

What it declares is **data**: the same declarations make the same files on every PC. Claysong keeps them by the content
of your script files (and by the path, size and time of writing of the mod's other files, the data it may read), so an
unchanged mod runs no content script at the next start and makes nothing again. A change of
a script file runs the content module again: at the next start, or while the game runs for a folder mod
([hot reload](dev.md#files-content-and-patches)), its new files served from their next load. The log says what each mod's content came to, and
whether its module ran or its kept plan was used:

```
mods: mooki/rupees: content: 1 actor, 1 item, 1 place (its module run, made now), 4 ms
```

## Names: ids and game names

Each thing you declare has an **id** of yours (a letter, then letters and digits, at most 24) and gets a **game name**
made of it, which is what the game sees:

| You declare | Its game name |
|---|---|
| `item({ id: "Rupee7", from: "Obj_Rupee_Blue" })` | `Obj_M37444242_Rupee7` |
| `actor({ id: "LuckyPot", from: "Obj_Pot_A_01" })` | `Obj_M37444242_LuckyPot` |
| `model({ id: "Lantern", ... })` | `M37444242_Lantern` |
| `place({ id: "LuckyPot1", ... })` | `0x` and 16 hex digits: the placement's id |
| `flag({ id: "ChestOpened", kind: "bool" })` | `M37444242.ChestOpened` |

`M37444242` is your mod's **word**: `M` and the FNV-1a 32 of its id (`local/seven-rupee` here). The first part of an
actor's name is the one of the actor it copies (`Obj`, `Enemy`, `Npc`...), as the game names its own. A game name is at
most 63 bytes: a long category leaves less room for your id. No game file and no other mod has your names, and they are
the same at every start, on every PC: a save keeps them, and a placement's check is the same check every session.

Each declaration returns its game name, to use in the next: an item placed by a pot's `Drop__DropActor`, a model given to
an actor. The runtime takes your ids too: `items.grant(":Rupee7")` (`:` and an id: your own mod's), or
`items.grant("local/seven-rupee:Rupee7")` from another mod; `items.held` and `actors.list({ type })` the same, and so do
`game.flags` and `flagChanged` for your [flags](#flags): `flags.get(":Seen")`.

## Actors

```ts
import { actor } from "claysong/content";

const red = actor({
  id: "RedOctorok",
  from: "Enemy_Octorok",
  components: { Life: { "LifeParameters/MaxLife": 12 } },   // a component's values (below: Components)
  rows: { GameActorInfo: { ModelVariationFmabFrame: 2 } },   // its row in one of the game's actor tables
});
```

A new actor is a **copy** of an existing one (`from`): its pack (`Pack/Actor/<from>.pack.zs`), as your PC's game has it
(and as the mods above yours in the list changed it), under the new name. It behaves as the actor it copies; what you
change is its parameters, its table rows and its model:

- **`components`** (and `params`, the same with `Ref` always added): changes of its component files, [below](#components).
- **`rows`**: changes of its rows in `ActorInfo` and `GameActorInfo` (and `PouchActorInfo`, for an item): paths in the
  row and their values. Its rows are copies of the copied actor's, set where the row has the path, added where not.
- **`model`**: a model of yours (below), in place of the copied one.
- **`skin`**: images of yours in place of textures of the copied model, and **`animations`**: animation files of yours in
  its AnimationResources ([Assets](assets.md)).

It behaves as what it copies, unless you give it a behaviour of your own: a [scripted component](behaviour.md) (`scripts`)
or a changed copy of its [behaviour tree](behaviour.md#trees), [new nodes](behaviour.md#new-nodes) and all.

### Changing the game's actors

A copy is a new actor, placed where you place it. To change **the game's own** actor, every one the game places, give
the same kit to `changeActor`:

```ts
import { changeActor, modelOf } from "claysong/content";

changeActor({
  actor: "Enemy_Octorok",
  components: { Life: { "LifeParameters/MaxLife": 12 } },
  skin: { Mt_Body_Alb: "skins/red_octorok.png" },
});
```

It takes `model` (yours, or a game model's: `modelOf`), `skin`, `components`, `add`, `remove`, `rows` (the actor's own
rows in `ActorInfo`, `GameActorInfo` and `PouchActorInfo`: set where the row has the path) and `animations`, as `actor()`
does; not `scripts` and not `id` (it is the game's actor, under its own name). Its pack is your copy of the game's actor's
pack, changed in place: its own ActorParam with the references you change, its component files with your changes. One
`changeActor` an actor a mod; your own actors are changed in their `actor()`. It is `changeActor`, not `change.actor`:
`change` is the function that changes a placement.

Two mods may change one actor: their changes are made one over the other, in the list's order. Two that change **one
place** (one component's path, one row's field, or a component one takes away and the other changes) are a conflict,
named in the log and on both mods' Mods tab lines: the one lower in the list is used. Turned off, the game's own actor is
back at the next start. **Preview**: no game run has shown a changed actor yet.

## Components

An actor is made of **components**: its life, its drops, its model, its physics, its behaviour tree's slots... Each is a
file of parameters its actor names by a **reference** (`LifeRef`, `DropRef`, `BSARef`, `ModelInfoRef`; a few have no
`Ref`: `CppExecutorParam`). A new actor can change any of them, get new ones and lose some:

```ts
import { actor } from "claysong/content";

actor({
  id: "Brave",
  from: "Enemy_Octorok",
  components: {
    Life: { "LifeParameters/MaxLife": { $mul: 3 } },     // three times the Octorok's
    Drop: { "DropTableResourceList/0/SubTableList/0/Items/2/DropCreateCount": 3 },
  },
  add: [{ ref: "LiftableRef", from: "Obj_Pot_A_01" }],   // a pot's liftable component, copied
  remove: ["AttentionSenderRef"],
  scripts: ["mymod.Flee"],                               // behaviour.md
});
```

- **`components`**: by the reference, with or without `Ref` (`Life` is `LifeRef`, found through the actor's parents'
  parameters if it inherits it): an object of [paths](files.md#typed-patches-changing-keys-not-whole-files) inside the
  component's file and their values. The copy gets its own copy of the file, changed. **A path may go through a file the
  component names**: a component's value `"Work/Life/LifeParameters/X.game__life__LifeParameters.gyml"` is another
  file of the pack, and `"LifeParameters/MaxLife"` goes on inside it; that file is copied under your actor's name too,
  and the copy names it (four files down at most: the drop above is three). A path the file lacks but its parent file
  has is added to the copy.
- **Relative values**: `{ $add: x }` or `{ $mul: x }` in place of a value changes the number the game's file has (an
  integer stays one, rounded): your change follows the player's game and the other mods' changes of it.
- **`add`**: components it gets, at most 32: `{ ref, file }`, a component file the pack has
  (`Component/<Folder>/<Name>.<type>.bgyml`), or `{ ref, from }`, another actor's component of that reference, copied
  from that actor's pack with the files it needs.
- **`remove`**: references it loses, at most 32: the game's own way, the reference set to `""`. A removal is
  **refused** (and the actor not added: the log says why) when the actor's own behaviour trees have a node of that
  component's name (`LiftableRef` and a node `Query...Liftable...`). The game's code may also use one it expects:
  whether a removal is safe for an actor is for your own test in the game ([what a run must
  confirm](../dev/reference/actor-components.md#what-a-game-run-has-to-confirm)).
- **`scripts`**: the mod's [scripted components](behaviour.md) every one of these actors runs (at most 16).

Which components an actor has, and which paths each has, are the player's game's: read them with
[`read.component`](#reading-the-games-data), or typed by `Longshot.exe mod types --game` ([below](#component-types)).

### Component types

`Longshot.exe mod types --game` ([tools](tools.md#types)) reads the actor components of **your own copy of the game**
and writes `claysong-components.d.ts` and `claysong-components.json` beside mod.toml (a type for each component type
with its paths and their types, and `ContentComponents`, which `components` takes, with each reference), and
`claysong-ainb-schema.txt` (the node classes of your game's behaviour trees). These files are made of the game's files:
**never commit or ship them** (the examples' `.gitignore` lists them, and `Longshot.exe mod pack` leaves them out).
With `claysong-components.json` in the mod's folder, `mod test`'s fake game checks each item's and actor's
`components` and `params` against it (a component your game's actors have, a path its type has, a value of the path's
type), and lists what does not fit in `game.content`'s `problems`.

## Items

```ts
import { item } from "claysong/content";

const rupee = item({
  id: "Rupee7",
  from: "Obj_Rupee_Blue",
  name: { en: "Seven Rupee", fr: "Rubis sept" },
  description: "A rupee in purple, worth seven.",
  getMessage: { en: "You got a seven rupee!" },
  params: { PouchContent: { BundleActorNum: 7 }, ModelInfo: { "ModelVariationAnims/0/Frame": 3.0 } },
  rows: { ActorInfo: { ModelVariationFmabFrame: 3.0 }, GameActorInfo: { "ModelVariationAnims/0/Frame": 3.0 } },
  pouch: { BundleActorNum: 7 },
});
```

An item is an actor (all of the above) with its row in the pouch's table (`pouch`: paths in its `PouchActorInfo` row,
a copy of the copied item's) and its texts: `name` (its `_Name`), `description` (its `_Caption` and `_GetCaption`: the
pause menu's and the get box's description) and `getMessage` (its `_GetMessage`; the name when left out), in the
`ActorMsg/PouchContent.msbt` of every language.

### A slot and an icon in the pause menu

```ts
const hook = item({
  id: "GrappleHook",
  from: "Item_Hookshot",
  icon: "icons/grapple.png",                 // or { file: "icons/grapple.png", shadow: "icons/grapple-shadow.png" }
  slot: { with: "Item_Hookshot" },           // one more of the actors of the slot that holds Item_Hookshot
});
```

`slot: { with }` puts the item in the pause menu's slot that holds the actor `with` names, as one more of that slot's
actors (the slot of the upstream and its upgrade holds both, and the menu shows the one Hero has). The content stage
finds the slot in the player's own pause-menu table (`UI/Pouch/PouchTable`) when it makes your content, and adds the
item to that slot's list: a copy of `with`'s entry (its strings and switches: the pouch model it shows, the ages that may
use it) under your item's name. A `with` no slot holds stops your content with the stage's error, naming it. A **new**
grid button requires a corresponding pane in the layout.

Use `slot: { id: "Beacon" }` for an independent item. The ID belongs to the mod and follows the same naming rules as
an item ID. The content stage appends a pouch row for both ages using the donor's pouch model. Quick Select Items displays
independent items first and keeps the game's relative order within each group. The + Items page
looks for `Pa_<mod word>_Beacon`. Until the layout supplies that button, the item stays available in Quick Select Items and
the donor keeps its own button. Require `content.item.independentSlot` in the manifest. When migrating a hand-written
selector patch, remove its extra row for the item.

`icon` is a PNG of yours, made the game's icon texture on the player's PC as a [skin](#components)'s images are, under
your item's name: the menu finds an item's icon by its actor's name (`UI/Tex/Icon/<name>` and its shadow
`UI/Tex/IconSh/<name>_Sh`). `shadow` is the shadow's own image (the icon's when left out). Any size; square, as the
game's are.

**Preview**: no game run has shown an item of a mod in a slot with its icon, nor which of a slot's actors the menu shows
when Hero has two. Items that need no slot (rupees, an item a script reads with `items.held`) work without either.

## Models

```ts
import { actor, model } from "claysong/content";

const lantern = model({ id: "Lantern", file: "models/lantern.bfres.zs", textures: ["models/M37444242_Lantern_Alb.bntx.zs"] });
actor({ id: "Lamp", from: "Obj_Lamp", model: lantern });
```

A model is **your own** `.bfres.zs` file, served as `Model/<its name>.<its name>.bfres.zs`. Its textures are your own
`.bntx.zs` files (at most 64), served as `Tex/<file name>`: each file is named `<your word>_<name>.bntx.zs`, so it can be
no game texture's, and your model's materials must name them so. Only your own files ship: never a file of the game, or
one made from it.

Its textures may also be **PNG images**, made BNTX files on the player's PC, and the model is checked before an actor
uses it (its version, its name, its textures, the bones its actor's components name): [Assets](assets.md#models). No
community tool is known to write this game's models (BFRES 10.4) yet: until one can, `content.model` is for files you can
make yourself, and no mod's model has been run in the game yet. For a new look on a copied actor, a [skin](assets.md#skins)
needs no model file at all.

### A game model

`modelOf` names one of **the game's** models, for an actor's (or item's) `model`: a pot that looks like an Octorok, with
nothing shipped.

```ts
import { actor, modelOf } from "claysong/content";

actor({ id: "OctoPot", from: "Obj_Pot_A_01", model: modelOf("Enemy_Octorok") });
```

It takes an actor's name (the model that actor uses: its ModelInfo component's project and file), or a model's: its
project (`Octorok`, the file `Model/Octorok.Octorok.bfres.zs`) or its project and file (`<project>.<fmdb>`). It returns
the name you gave it, the handle `model` takes; the content stage reads the model's names from your copy of the game as it
makes the outputs, and writes only the reference (the new actor's ModelInfo and its ActorInfo row name the game's model).
No file of the game ships. A name your game has no actor or model of is the stage's error at the start: your mod's content
is not added, and the log says which name.

The copy keeps its own animations and components, and those name bones: the model is checked against them before the
actor is added ([Assets](assets.md#models)). `modelOf` names the game's own models only, never a mod's (a mod's model is
`content.model`'s). It is **Preview** with the rest of this page: no game run has drawn a copied actor with another
actor's model yet.

## Placements

```ts
import { place } from "claysong/content";

const id = place({
  id: "LuckyPot1",
  map: "ForestFolkForest",
  age: "child",                     // "child", "adult" or "both" (the default): which of the map's two versions
  actor: pot,                       // a game name: the game's, or one your item() or actor() gave
  position: [-77, 117, -4],         // the map's units (player.state().position, standing there)
  rotation: [0, 45, 0],             // degrees about x, y and z
  params: { Drop__DropActor: rupee },
});
```

An actor placed in one of the game's maps (`Banc/<map>/<map>_<Child|Adult>_<Dynamic|Static>.bcett.byml.zs`; `layer:
"static"` for the static file). `params` is the placement's own parameters (its `Dynamic`: a pot's drop, a chest's
contents). Its id is made of your mod's id, the map's file and your id, so it is the same every session; `items.checked`
names it as `<map>/<its id without 0x>` when the game saves it as a check. **New maps** are not possible: a map is terrain,
baked collision and lighting nobody can make yet.

## Changing the game's placements

```ts
import { change } from "claysong/content";

change({
  file: "Banc/ForestFolkForest/ForestFolkForest_Child_Dynamic.bcett.byml.zs",   // the placement's file, as read.placements gives it
  placement: "00a1b2c3d4e5f607",                                        // its id
  actor: "Obj_Heart_Piece",                                             // what is placed there from now on (optional)
  params: { NextStartPosName: "Exit_02" },                              // keys of its Dynamic it has (optional)
});
```

Changes one of the game's own placements: its actor (`Gyaml`) and keys of its own parameters (`Dynamic`) that it already
has, each value a string, a number or a boolean. Its `file` and `placement` are what
[`read.placements`](#reading-the-games-data) gives (each placement's `file` and `id`): the entry reads a map's
placements, decides, and keeps what to change in a setting marked `restart`; the content module reads that setting
([settings in the content module](settings.md#in-the-content-module)) and declares the changes, which take effect at the
next start. For an entrance randomizer (an exit's `NextBancParamNameChild`, `NextBancParamNameAdult`, `NextStartPosName`
and `NextEventName`), a randomizer's freestanding items (the actor placed) and business scrubs (their
`ScrubBusiness_ShopItemActorName0..2`). A placement the file does not have, or a key it lacks, is an error of the stage at
the start (the patch says which): the mod's content is not added.

## Paths and patrols

```ts
import { path, patrol } from "claysong/content";

const loop = path({
  id: "WellLoop",
  map: "SomeVillage",
  age: "adult",
  closed: true,                                   // a circuit: the last point leads back to the first
  points: [                                       // where a walker's feet go, in the order walked
    [12, 40.2, -8],
    [20, 40.2, -8],
    [24, 41.6, -2],                               // the top of a slope
    { at: [20, 41.6, 4], corner: true },          // a point the curve does not round
    [12, 40.3, 2],
  ],
});

patrol({
  path: loop,
  actor: "Npc_SomeVillager",                      // the game's actor that is placed there
  placement: "00a1b2c3d4e5f607",                  // its placement, as read.placements gives it
});
```

> **Preview.** Made from reading the game's own rails and schedules. A game run has confirmed a game character's
> patrol of a closed path, on a slope and round bends. The rest is tested without the game: what a run has yet to
> confirm is in [docs/dev/reference/content.md](../dev/reference/content.md#paths-and-patrols).

Three declarations: a **path** is a line through a map, a **patrol** has a placed character walk it at every hour, and
a **schedule** gives a character a day of several actions. From them Claysong makes what the game's own walkers have:
the rail in the map's file, the placement's reference to it, and the character's schedule. Nothing moves the character
from your script: the game's own schedule walks it, as it walks the game's villagers, so it steps around what is in
its way and finds the path again by itself.

### A path

A path is the game's own kind of rail for walkers (a `Guide` rail), put in the map's static file
(`Banc/<map>/<map>_<Child|Adult>_Static.bcett.byml.zs`), where the game keeps its rails.

| Field | What | Left out |
|---|---|---|
| `id` | your name for it: a letter, then letters and digits, at most 24 | (required) |
| `map` | the map: `SomeVillage` | (required) |
| `points` | 2 to 64 points (a closed path 3 or more) in the order walked: `[x, y, z]`, or `{ at: [x, y, z], ... }` with what happens there ([below](#stopping-at-a-point)) | (required) |
| `age` | `"child"`, `"adult"` or `"both"`: which of the map's two versions | `"both"` (a rail in each) |
| `closed` | `true`: a circuit, its last point leading back to its first | `false`: it ends at its last point |
| `curve` | `"smooth"`: a curve through the points; `"straight"`: straight from point to point | `"smooth"` |

It returns the path's id, `0x` and 16 hex digits (the child's, when it is for both ages): the same at every start.

**The curve.** A smooth path is a spline: it goes through every point, and at each one it is rounded by the two points
beside it, the nearer one counting for more, so a short stretch after a long one does not swing wide. Each point gets
the two handles the game's own rails have, each a third as long as its own stretch, and the handles follow the slope.
A point with `corner: true` is not rounded (the path arrives and leaves straight), and `curve: "straight"` rounds
none. A wide bend takes three or four points around it; the further apart they are, the wider it is.

**Choosing the points.** A point is where a walker's feet go:

- Take each standing there with Hero (`player.state().position`), on ground the map's walkers can reach.
- Put a point at the bottom and the top of a slope, and where its grade changes: the path's height between two points
  is the curve's, not the ground's. The walker stands on the ground either way; a path near the ground keeps it on the
  right floor.
- Two points that follow each other are at least 0.65 apart (a closed path's last and first too). Closer than that is
  refused, saying which.

### Stopping at a point

```ts
path({ id: "Rounds", map: "SomeVillage", age: "adult", points: [
  { at: [12, 40.2, -8], wait: 6, animation: "Act_LookAround", face: 90 },   // stands 6 seconds, looking about
  [20, 40.2, -8],
  { at: [24, 41.6, -2], wait: 2 },                                           // a short stop, as it arrived
] });
```

A point given as an object may hold the walker a while before it walks on, as the game's own rails do:

| Field | What | Left out |
|---|---|---|
| `corner` | `true`: a smooth path does not round the point | rounded |
| `wait` | seconds it stands there, above 0 and at most 3600 | it walks through |
| `animation` | what it does while it waits: the actor's own name for an animation, with `wait` | it stands |
| `face` | the way it stands on the point, in degrees about y as a placement's rotation (0 faces along z, 90 along x), with `wait` | as it arrived |

An animation's name is the actor's own (`Act_LookAround`, `Act_Think_Wait`): a name the actor does not have is not
played. The game counts a wait in frames, 30 to a second.

### A patrol

| Field | What | Left out |
|---|---|---|
| `path` | the path walked: `path()`'s result, a path of one age | (required) |
| `actor` | the actor that is placed there: the game's, or [your own](#your-own-actors-and-placements) | (required) |
| `placement` | that actor's placement in the path's map: its id, 16 hex digits | (required) |
| `gait` | `"walk"` or `"run"` | `"walk"`: the actor's own walk |

**Not every character can run.** A run plays the actor's own run animation, and many of the game's people have
none: of the five Highland bodies looked at (`ML`, `MN`, `MO`, `WN`, `WX`) only `MN` has one; the dogs and cuccos do.
A `gait: "run"` for an actor without one is refused when the game starts (`plan.patrol`: "has no run"), since the
character would stand where it is instead. An actor of your own that brings animations is not checked: its run is
yours to bring.

It returns the placement's id. What it makes:

- **The placement follows the rail.** Its `Rails` names the path's rail, in place of the rail it followed before, and
  its `MoveRadius` (how far from where it is placed the game lets it go) reaches the path's farthest place. The
  placement stays where the game placed it: the character walks to the path first, as the game's own do.
- **The schedule is the walk.** The actor's schedule becomes one action at every hour: the game's own walk along the
  rail its placement names, in place of its other actions for as long as your mod is on. The game keeps a schedule
  for each state of the story the character has something to say in, and the walk goes into every one of them, so
  the character walks your path whatever the player has done, and keeps what the story has it say in each.

**The schedule is the actor's, not the placement's.** Every placement of that actor follows it. The game itself names
an actor for each place it schedules differently, so most characters are placed once; one placed in several maps
patrols in the map your path is in and would stand in the others. So an actor has one patrol or one schedule (several
placements of one actor may each patrol a path, at the same gait).

### A schedule

```ts
import { path, schedule } from "claysong/content";

const rounds = path({ id: "Rounds", map: "SomeVillage", age: "adult", closed: true, points: [...] });

schedule({
  actor: "Npc_SomeVillager",
  placement: "00a1b2c3d4e5f607",
  map: "SomeVillage",
  age: "adult",
  actions: [
    { at: "6:00", walk: rounds },                                                  // the morning's rounds
    { at: "12:30", go: [14, 40.2, 3], face: 180, animation: "Act_Think_Wait" },    // noon by the well
    { at: "20:00", go: [30, 41.0, -12], gait: "run" },                             // home, in a hurry
  ],
});
```

A schedule is a character's day: each action holds from its hour (`at`) until the next action's, and the last one
through the night until the first. A schedule of one action has no `at`: it holds at every hour (`patrol` is that, with
a walk).

| An action's field | What | Left out |
|---|---|---|
| `at` | when it starts: `"6:30"`, `"18:00"`, or a whole hour (`20`); in the order of the hours | (required, but for a schedule of one action) |
| `walk` | a path walked: `path()`'s result, of the schedule's map and age | one of `walk` and `go` |
| `go` | a place gone to and stayed at: `[x, y, z]` | one of `walk` and `go` |
| `face` | the way it stands at the place, in degrees about y | as it arrived |
| `animation` | what it does at the place: the actor's own name for an animation | it stands |
| `gait` | `"walk"` or `"run"`: how it walks the path or goes to the place | `"walk"` |

It returns the placement's id. What it makes, beside what a patrol makes:

- **Each place is an anchor.** A place gone to is put in the map's static file as a placement of the game's own kind
  for it, and the character's placement is linked to it (and reaches it). The game's own characters have theirs the
  same way.
- **The schedule is the day.** Each action is the game's own action of its kind (a walk along the rail, or going to
  the anchor of its number), with its start. The character walks to the place by itself when the hour comes.

A schedule walks **one path** (its placement names one rail; several actions may walk it) and goes to **at most 9
places**. The hours are the game's clock: where the game holds the time still, the action of that hour holds.

### Your own actors and placements

```ts
import { actor, path, patrol, place } from "claysong/content";

const guard = actor({ id: "Guard", from: "Npc_SomeVillager" });
const post = place({ id: "Post", map: "SomeVillage", age: "adult", layer: "static", actor: guard, position: [12, 40.2, -8] });
patrol({ path: path({ id: "Beat", map: "SomeVillage", age: "adult", points: [...] }), actor: guard, placement: post });
```

A patrol's or a schedule's `actor` may be one your `actor()` made of a game actor, and its `placement` one your
`place()` made:

- **The actor gets a schedule of its own**: a copy of the schedule of the actor it copies, changed, in its own pack.
  The game's actor keeps its own, so a copy is how one of several placements, or a stand-in for a game character, gets a
  different day. Not with a change of its `AISchedule` component in the same `actor()`: one of them. An actor that
  copies another mod actor is refused.
- **The placement is in the map's static file**, where the rails are: `layer: "static"`, and one age (the path's).
  A game placement you gave your actor with [`change`](#changing-the-games-placements) walks too.

**Finding the placement.** From your entry, in an earlier session: `await read.placements("SomeVillage_Adult", { actor:
"Npc_SomeVillager" })` gives each placement's `id`. It must be one of the map's static file (`layer: "static"`), the
file of the rail. At the start the stage checks it against your game: a map the game does not have, a placement the
file does not have, one that is another actor's, or an actor with no schedule stops your content, and the log says
which. Your own actor at one of the game's placements needs your `change()` of that placement to it (or a `place()` of
its own): without one the placement is still the game's actor, and the stage says so.

### Not yet for paths

- **A schedule under a flag of the story.** A patrol or a schedule is the same in every state of the story (the
  game's own talk for each state is kept); a routine of your own for one state only is not yet.
- **Talking to every walker.** In the adult village's test one walker stopped and talked, and two did not answer the
  talk button while on their paths (one of them answers at its other placement, which follows no path). Why is not
  yet known, so try the talk of the character you choose.
- **More than one path a schedule**, sleeping, and the other settings of the game's actions (what a character does
  when Hero comes near, what it holds).
- **A point's wait until a flag**, which the game's rails have beside the wait in seconds.
- **Other kinds of rail** (a moving platform's, a sound's). A typed patch's [`rails`](files.md#rows-placements-texts-flags-and-rails)
  adds any.

## Texts

```ts
import { text } from "claysong/content";
## Texts

```ts
import { text } from "claysong/content";

text({ file: "ActorMsg/Npc.msbt", label: "MyMod_Greeting", text: { en: "The woods are quiet today.", fr: "Les bois sont calmes aujourd'hui." } });
```

Sets a label of a message file in every language's text archive, added or in place of the game's text (the label
and the line above are made up: a label of the game's is one you read from your own game's message files). Line breaks
are kept; control tags are written between braces, so a brace of your text is written twice: `{{` and `}}`.

A new language of the game's, with its own choice on the Game language row, is a [game language](i18n.md#game-languages)
instead: its texts are files of the mod's, no content module.

**Languages.** A text is one string (every language), or an object by language: `en`, `fr`, `es`, `de`, `it`, `nl`, `pl`,
`ru`, `pt`, `ja`, `ko`, `zh-Hans`, `zh-Hant`, or an archive's own code (`USen`, `EUfr`: the American and European
English differ). A language you leave out gets your manifest's `defaultLanguage`'s text, else English's, else the first.

### Control tags

A message file's text holds the game's control tags (a colour, a button's icon, a pause, the player's name, a new page)
between its words. Write them between braces:

| Tag | What | In this build |
|---|---|---|
| `{tag:<group>.<type>}`, `{tag:<group>.<type>:<hex>}`, `{/tag:<group>.<type>}` | a tag by its numbers, as the game's file has it: its group and type (0 to 65535) and its parameters' bytes (two hex digits each), or a tag's end | **yes** |
| `{color:highlight}` ... `{/color}` | words in the colour the game uses for key words (places, items, prices) | Preview |
| `{icon:<name>}` | a button's icon: `A`, `B`, `ZL`, `Plus` | Preview |
| `{pause:<n>}` | a pause | not in this game: refused |
| `{name}` | the player's name (Hero's) | not in this game: refused |
| `{page}` | a new page of the message box | Preview |

**The named tags are Preview:** Claysong knows which of the game's tags each one is (found from where the game's own
texts use them), but no game run has shown each yet: the highlight's colour and which button each icon draws are for a
run. `{pause}` and `{name}` have no tag in this game, and any other colour or icon name is refused, naming it. The
numbered form always works, taken from the player's own game: read the text with
`read.text(file, label, { tags: true })` and you get it with each of its tags as `{tag:...}`; give that text (your
words changed around its tags) to `text()`, and the same tags are written back.

```ts
// (in an earlier session, from the entry: the text with its tags, kept in storage)
const line = await read.text("ActorMsg/Npc.msbt", "MyMod_Greeting", { tags: true });   // "Hi {tag:...}there"
```

`{{` is a `{` and `}}` a `}`. Anything else between braces is an unknown tag and refused, naming it, as is a lone `{`
or `}`: the mod's content is not added (the log says why).

### New message files

```ts
import { messages, text } from "claysong/content";

const signs = messages({ file: "EventFlowMsg/Signs.msbt", labels: { Sign1: "Welcome!", Sign2: { en: "Keep out", fr: "Défense d'entrer" } } });
// "EventFlowMsg/M37444242_Signs.msbt": text({ file: signs, ... }) adds labels to it, read.text reads it
```

A message file of the mod's own, in every language's text archive, named with your mod's word so no game file and no
other mod's has it: `<folder>/<name>.msbt` (a folder of letters, digits and `_`, a name as an id) becomes
`<folder>/<word>_<name>.msbt`. Its texts are as `text` takes them. The game reads a message file only where its own
data names it (an event flow, a component of an actor), so it is for your own actors and events: **Preview**, as no game
run has shown the game reading a new one yet.

## Typed patches

```ts
import { patch } from "claysong/content";

patch({ target: "Life/LifeParameters/Enemy_Octorok.game__life__LifeParameters.bgyml",
        ops: [{ op: "set", path: "MaxLife", value: 12 }] });
```

Any [patch file](files.md#typed-patches-changing-keys-not-whole-files) a mod's `patches/` folder can hold, as a call: keys of a parameter file
(`ops`), rows of a table (`rows`), placements of a map (`placements`), its rails (`rails`), texts of a message file
(`texts`, with `file`; `create` for a file the archive lacks), new flags (`flags`). The content stage writes it as such a file of your mod, so
it applies, conflicts and is logged exactly as the file would be. It needs the permission **`content.patch`** (low: "Can
change the game's data in checked ways"); a content module that only calls `patch` needs no `content.add`. A patch the file's rules refuse (no `target`, an op that is not one, two kinds
of ops) is refused here with the same reason, and your mod's content is not added; an op that does not apply to the
player's file (a key or path it lacks, a text with an unknown tag) is left out and named in the log, as the file's is.
It returns nothing. Use it for patches made at the start, from your settings or from what an earlier session read
(`read`, kept in `storage`); a patch that never changes is simpler as a file.

## Sounds: the game's music replaced

```ts
import { sound } from "claysong/content";

sound({ replace: "BGM_Field", file: "music/field.ogg" });   // the stream's name, and your file
```

`sound` puts your file in place of one of the game's **streams**: its music and long sounds, the files of
`Sound/Resource/Stream/` (`replace` is a file's name there without `.bwav`; your game lists them as its `songs` and
`sounds`, [`Longshot.exe mod data`](tools.md#data)). Wherever the game plays that stream, it plays yours. Nothing of the
game ships with your mod: the content stage decodes your `.ogg` (Ogg Vorbis) or `.wav` file on the player's PC, gives it
the stream's channels (a mono file to both sides of a stereo stream, a stereo one mixed for a mono stream), resamples it
to 48 kHz and writes it in the game's own format (a DSP-ADPCM BWAV), once: the next start with the same files writes
nothing. It needs `content.add`, and returns the stream's name.

| Field | What | Left out |
|---|---|---|
| `replace` | the game's stream: letters, digits and `_` | (required) |
| `file` | an `.ogg` or `.wav` file of your mod's folder, at most 16 MB and 20 minutes | (required) |
| `loop` | `true`: it plays again from its start (or `loopStart`) each time it ends; `false`: once | as the game's stream: a looping stream's music loops whole, from its start |
| `loopStart` | where its loop starts, in seconds from its start (on a 14-sample frame, so within 0.3 ms) | its start |

A stream the game does not have, or one of more than two channels or of another format (some cutscenes' 5.1 sound),
is not replaced: the log says why and the game's own plays. Two mods replacing one stream: the one lower in the list is
heard. **Preview**: the format is written from reading the game's files, and a game run has yet to play a replaced
stream (docs/dev/reference/content.md#what-a-game-run-has-to-confirm).

**Not yet: a sound inside a `.bars` archive** (the game's effects, voices and short sounds, which it keeps many to an
archive, `Sound/Resource/*.bars.zs`). The game plays the first part of such a sound (its *prefetch*, about 0.3 s) from
the archive in memory and the rest from a stream of its own, so replacing one means rebuilding the archive, its
metadata and its prefetch exactly; until that writer exists, a mod's own short sounds are played with
[claysong/audio](audio.md).

## Flags

```ts
import { flag } from "claysong/content";

const opened = flag({ id: "ChestOpened", kind: "bool" });                         // "M37444242.ChestOpened"
flag({ id: "Visits", kind: "int", default: 0 });
flag({ id: "Mood", kind: "enum", values: ["Calm", "Angry"], default: "Calm" });
```

Adds a flag to the game's own flag list (`GameData/GameDataList.Product.<n>.byml.zs`), under your game name. The game's
code and data can then name it as one of theirs, and your entry reads and writes it with
[`game.flags`](reference.md#claysonggame) and hears it change in `flagChanged`, as the game's own flags:

```ts
import { flags, flagChanged } from "claysong/game";
import log from "claysong/log";

flagChanged.on((e) => log.info(`opened: ${e.value}`), { flag: ":ChestOpened" });   // e.flag: "M37444242.ChestOpened"
flags.set(":ChestOpened", 1);
```

Your script names your flag by its id, `":ChestOpened"` (another mod's: `"owner/name:ChestOpened"`), as it names your
items; Claysong reads and writes the flag of that game name, your word and the id. `flagChanged` tells its game name
(`e.flag`), whichever way the listener named it. A name with a `:` that is not a declaration's id is `UnknownNameError`.

| `kind` | The game's list | `default` (when left out) | `game.flags` |
|---|---|---|---|
| `bool` | `Bool` | `false` | `get` 0 or 1, `set` |
| `int` | `Int` | `0` (32 bits, signed) | `get`, `set` |
| `uint` | `UInt` | `0` (0 to 4294967295) | `get` |
| `enum` | `Enum` | the first of `values` (1 to 512 names) | `get`: the value's hash (MurmurHash3 x86 32 of its name) |
| `float` | `Float` | `0.0` | not read (the game's other code can) |
| `string` | `String64` | `""` (at most 63 bytes) | not read |

`reset` (optional) is the game's `ResetTypeValue` bits: which of the game's resets set the flag back to its default. What
each bit means is not known; leave it out (0: no reset) or copy the bits of a game flag that behaves as you want.

`bind` (optional, a `bool` only) has Claysong keep the flag set to something it knows, at the moment the game knows it,
on the game's own thread: an event flow can branch on it with nothing waiting on your script. `"clayflute.sung"` is set
as the clayflute recognises a song, before the flow goes on with it: true when it was heard (the microphone), false when
it was played on the note buttons ([Songs](game-events.md#songs)). A game build without the song's hook site sets
nothing (`has("game.songPlayed")` is false).

**Not saved.** A flag of yours lives from the game's start until it quits, the same in every slot: the game never writes
it into a save. For a value kept with the playthrough, use [`storage.save.flags`](storage.md#save-flags) (kept beside the
save, the game never reads it), or, for one of your placements, a saved flag (below).

### Saved flags

```ts
import { flag, place } from "claysong/content";

place({ id: "Chest1", map: "SomeField", actor: "Obj_SomeChest", position: [10, 0, 4], age: "child" });
const done = flag({ id: "Chest1", kind: "bool64", saved: true });   // "0x...": the placement's id, its key
```

A `bool64` flag is the game's own kind for what a placement remembers (a chest opened, a heart taken): its key is the
placement's 64-bit id, and the game keeps it in the save. `flag({ id, kind: "bool64", saved: true })` gives the game
that flag for one of **your** placements: `id` is the placement's (`place`, declared before it; one placed for both ages
has a key for each), and the result is its key, as `items.checked` reports it. Without it the game has no such flag for
your placement, and a chest of yours closes again at the next load. `reset` is as above; there is no `default` (it starts
not set). It needs the permission **`save.flags`** (high: "Can change what your game saves and how"), as a `patch` with
a `bool64` flag does.

The game's list of these flags is sorted by key and a save keeps the keys that are set, so the stage puts yours in at
its sorted place and no offset of the save moves: a save made with your mod loads without it (the game skips a key it
does not have; your flag is dropped at its next save), and a save made before your mod loads with it unset. Only
`bool64` flags are saved yet: `saved: true` on another kind is refused, as such a flag would move the save's offsets.

**Preview**: `has("content.flag.saved")` is false until a game run shows a saved flag kept through a save and a load,
an older save loading with it unset, and a save made with it loading with the mod off
([docs/dev/reference/content.md](../dev/reference/content.md#new-flags-in-the-games-list)).

A name whose hash the game's list has already (any kind) is not added, and the log says so; two mods adding one name
differently are a conflict.

## Reading the game's data

From your entry (not the content module), `read` of `claysong/content` gives facts from the game's data as it is played:
after every mod's changes, your own content included. It needs the permission **`content.read`** (low: "Can read the
names and data of the game's actors and texts"). These are facts of play, values never bytes, so a mod may hold it with
network permissions (a multiworld client naming items).

```ts
import { read } from "claysong/content";

const row = await read.row("ActorInfo", "Enemy_Octorok");               // { CalcRadius: 80, ModelProjectName: ..., __RowId }
const info = await read.row("GameActorInfo", "Enemy_Octorok");          // null: no such row
const life = info && typeof info === "object" && "Life" in info ? info.Life : null;    // (a row is a Value: narrow it)
const name = await read.actorName("Enemy_Octorok");                     // "Octorok", in the game's language
const mine = await read.actorName(":Rupee7");                           // your own item, by its id
const place = await read.mapName("ForestFolkForest_Child");                 // the place's name the game shows, or null
const fr = await read.text("ActorMsg/PouchContent.msbt", "Obj_Rupee_Blue_Name", { language: "fr" });
```

- **`row(table, key)`**: a row of one of the game's tables (`RSDB/<table>.Product.<n>.rstbl.byml.zs`: `ActorInfo`,
  `GameActorInfo`, `PouchActorInfo`, `Location`...) by its key (`__RowId`: an actor's name in the actor tables), or
  `null`. Numbers and strings are as they are; a 64-bit number past 2^53 is its decimal text; a hash map's keys are
  decimal text; binary data is `null`. A table the game does not have is `UnknownNameError`.
- **`text(file, label, { language, tags })`**: a label of a message file in a language's text archive, as plain text (the
  game's control tags, its colours and icons and the player's name, left out), or `null`. With `tags: true`, the text with
  its tags, written as `text()` takes them ([control tags](#control-tags): `{tag:...}`, braces doubled).
- **`component(actor, name)`**: an actor's component as the actor has it (`read.component("Enemy_Octorok", "Life")`):
  its file with what it inherits filled in, and each file it names in that value's place, so a path read
  (`LifeParameters.MaxLife`) is the path `components` changes. `null` when the actor has no such component. For a value
  relative to the game's, `{ $mul: 2 }` in `components` is simpler: it is computed on the player's PC.
- **`placements(map, { param, actor })`** (each with its `file`, which `change` names): the actors placed in one of the game's maps (`state().map`'s name:
  `ForestFolkForest_Child`, `InsideTheDekuTree`), from its `Banc/.../<map>_Dynamic` and `_Static` files as the layers serve
  them: each `{ id, actor, layer, file, name?, position, params }`, `name` the placement's `Name` when it has one (a
  Hint Stone's message label), `id` the placement id that `items.checked` names a check by and
  `rules.rewards` takes, `params` its placement's parameters (a chest's `Drop__DropActor`). `param` keeps the ones
  whose parameters have that key, `actor` those of that actor (`Obj_GossipStone_A_01`). `null` when there is no such
  map. This is how a randomizer or a tracker learns the
  game's checks from the player's own game at run time, with no table of ids in the mod. Each call reads the files
  again: read a map once. A map's placements are at most 8 MiB as JSON: past it the read is `LimitError` (read fewer,
  with `param` or `actor`), and a map file that cannot be read is `HostError`; either way none of that map is given. The
  placements are made into values in your mod's heap (64 MB): a very large map that
  does not fit there is `LimitError` too, its values let go. A
  placement whose `Translate` is not three numbers, or whose id is 0, is left out.
- **`actorName(actor, { language })`**: what the game calls an actor: its `_Name` label in `ActorMsg/PouchContent.msbt`,
  `ActorMsg/Enemy.msbt` or `ActorMsg/Npc.msbt`, or `null` (most objects have none).
- **`mapName(map, { language })`**: the name of the place a map is, as the game shows it to the player (`state().map`'s
  name: `ForestFolkForest_Child`). It is the label of the map's name in `LocationMsg/Location.msbt`, with `_MQ`, then
  `_Alternative`, then `_Child` or `_Adult` taken off its end. Failing that, it is the label of the `Banc/` folder the
  map's files are in, so a boss's room is named by the place it is in. `null` when neither has a label: show the map's
  own name then.
- **The language**: the game's own (the Insert menu's Game language) unless you give one: an archive's
  code (`USen`, `EUen`, `EUfr`, `USfr`, `JPja`...) or a language (`en`, `en-GB`, `fr`, `fr-CA`, `es-419`, `pt-BR`,
  `zh-Hans`...). One the game has no archive of is `ArgumentError`.
- **Each answers with a Promise**, at a later frame. The first read of a table, or of a language's texts, in a session
  reads that file (some 2 MB) on a thread of Claysong's, never in your callback's time; it is then kept for the session,
  so later reads answer at the next frame. Ask in your start or in `update`, keep what you need.

In the fake game, `game.contentData({ tables: { ActorInfo: [{ __RowId: "Enemy_Octorok", ... }] }, texts: { USen: {
"ActorMsg/Enemy.msbt": { Enemy_Octorok_Name: "Octorok" } } }, language: "en-US", components: { Enemy_Octorok: {
LifeRef: { LifeParameters: { MaxLife: 4 } } } }, placements: { ForestFolkForest_Child: [{ id: "00a1b2c3d4e5f607", actor:
"Obj_TreasureBox", params: { Drop__DropActor: "Item_Bomb" } }] }, maps: { GohmaStage: "DreamWorld" } })` gives the game's
data (`maps`: the `Banc/` folder of a map `read.mapName` asks for, else its placements' folder; a text is written as `text()`
takes one, its tags as `{tag:...}`); your content module's rows, texts (`patch`'s too),
component changes, placements (`place`) and changed placements (`change`) are applied over it, as the game's layers do (a new actor's `read.component` is its copied actor's,
changed).

## Conflicts

What you declare becomes [typed patches](files.md) of your mod, applied in the list's order with everyone else's: two mods
adding a row of the same key, setting one field of one row or one text's label differently are a conflict, named in the
log and on both mods' Mods tab lines, the lower mod's used. Two mods changing one place of one game actor
([`changeActor`](#changing-the-games-actors)) are too. Your own names never meet another mod's.

## Testing in the fake game

`Longshot.exe mod test` runs your content module before your entry, as the game does, and gives the test what it made:

```js
export default {
  "the rupee is worth seven": async (game, assert) => {
    await game.start();
    assert.equal(game.content.names.Rupee7, "Obj_M37444242_Rupee7");
    assert.deepEqual(game.content.outputs["patches/rows-PouchActorInfo.json"].rows[0].set, { BundleActorNum: 7 });
  },
};
```

`game.content` has `names` (your items' and actors' ids and their game names), `results` (each declaration's), `plan` (the declarations),
`outputs` (the files the game would make: `patches/*.json`, `packs/<name>.txt` and the component changes, your model files
as `{ from }`, a sound's stream as `{ from: "bwav:<loop>:<file>" }`, what the game makes the BWAV of), `problems` (what
would not apply against the fake RomFS: with `romfs.streams`, a list of stream names, a sound of a stream not in it) and
`error` (the content module's throw, or
`null`). `new FakeGame({ romfs: { actors: [...], maps: [...], mals: [...] } })` gives the fake game a RomFS of names to check
against: an actor you copy that it has no pack of, a map file it lacks, is in `problems`. `romfs.models` (`{ "Enemy_Octorok":
["Enemy_Octorok", "Enemy_Octorok"] }`: a name `modelOf` takes, and its project and file) is the game's models: a name
not there is the stage's error (`error`); without it every name is the model `<name>.<name>`. Your `bool`, `int`, `uint` and
`enum` flags are in the fake game's flags from the start (`game.flag(name)`), as they are in the game's.

## What is not yet

Not made by this Claysong yet (its game side is the Rust rewrite's; the C before it made them):

- Two mods' `changeActor` of one actor are made one over the other, but the log does not name the places both change.
- An actor that copies another mod's new actor made after it (lower in the list): it is not added, as the copied one
  has no pack yet when it is made.

Not in the game at all yet:

- A new slot in the pause menu (its layout's panes are the game's): an item goes into a slot the game has
  ([`slot: { with }`](#a-slot-and-an-icon-in-the-pause-menu)).
- New kinds of behaviour tree nodes: a [tree](behaviour.md#trees) is made of the game's own nodes (its [new
  nodes](behaviour.md#new-nodes) too: each a class of the game's code). A tree reaches your script through your flags
  ([calls and queries](behaviour.md#calling-your-script-from-a-tree)), with one answer for every actor: an answer for
  each actor is not yet ([why](../dev/reference/behaviour-trees.md#calling-a-mods-code-from-a-tree)).
- New maps, and new scenes.
- A schedule under a flag of the story, and more than one path a schedule ([Paths and patrols](#not-yet-for-paths)).
- Control tags the game has no tag for (`{pause}`, `{name}`), and colours other than the key-word highlight: the numbered
  form (`{tag:...}`) writes any tag the game's own texts use.
- Saved flags of the kinds other than `bool64` (`save.flags`): a new item the game would remember by a flag of its own
  (`IsGet.<actor>`). A saved flag of those kinds moves the save's offsets, which needs a fix-up of the save's layout and
  a game run first. Your other flags are the session's.
