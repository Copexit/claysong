# Actors

How `claysong/actors` and the actor parts of `claysong/rules` work inside the game: how Claysong sees the game's
actors, what it reads of them, how a mod's writes, lit bombs, answers, attachments and spawns reach the game, and
where the damage, life and scale rules apply. What a mod sees is in the modding docs:
[Actors](../../modding/actors.md) and [Rules](../../modding/rules.md). Everything here was
read from the lifted code of one game build (e0f3ccfa); each feature is offered only where its locations resolve.

| What | Where |
|---|---|
| The API: the list, events, writes, lights, answers, attach, spawn and despawn | `game/crates/api/src/services/actors.rs` |
| The list, its poll and its events; the reads | `game/crates/game-core/src/actors.rs`, `game/crates/game-core/src/actors/list.rs` |
| The fields read and written | `game/crates/game-core/src/layout/actors.rs` |
| The writes and the lights | `game/crates/game-core/src/actors/writes.rs`, `game/crates/game-core/src/actors/lights.rs` |
| The answers to behaviour-tree queries | `game/crates/game-core/src/queries.rs`, `game/crates/game-core/src/layout/queries.rs` |
| Attaching | `game/crates/game-core/src/attach.rs`, `game/crates/game-core/src/layout/attach.rs` |
| Posing and holding still | `game/crates/game-core/src/pose.rs`, `game/crates/game-core/src/layout/pose.rs`; the API's side `game/crates/api/src/services/poses.rs` |
| Spawning and despawning | `game/crates/game-core/src/spawn.rs` |
| The rules: damage, life at spawn, heals, falls, rupees | `game/crates/game-core/src/rules.rs`, `game/crates/game-core/src/layout/rules.rs` |
| The sites | `actors.update`, `actors.write`, `actors.bind`, `actors.hold`, `actors.pose` (and `actors.poseInline`, `actors.poseLoop`, `actors.poseCall`, `actors.poseCallOther`), `actors.lights`, `actors.answers.*`, `rules.*` in `game/sites/sites.toml` |
| The checks | `cargo test -p game-core`, `cargo test -p api` (game-free: the tables, the slots, the rules' arithmetic) |

## The list

Every actor Hero meets is a GameActor (the class the game registers by that name; Hero is one too), and each frame the
game calls one GameActor method per actor (f_82c3d740) on its job threads. The site `actors.update`, at that method's
entry, records each actor in a lock-free set and calls nothing else. At the acquire phase the main thread's `poll` turns
the set into the list (at most 1,024 actors):

- an actor seen for the first time is **spawned**;
- one not seen for 3 frames that saw actors (`GONE_FRAMES`), or whose class is no longer GameActor, is **removed**;
- one whose life went from above 0 to 0 **died**;
- another actor at a known address (other components, another type or file, or dead and alive again) is the old one
  removed and a new one spawned, with a new generation.

The game's own creation and deletion of actors were not found as sites, so spawned and removed are what the frames
show: an actor the game stops updating (frozen out of range) is removed, and spawns again when it is updated. The events
fire once the list is whole: removed, spawned, died, then the liftables' changes. An actor's handle is its list's
(slot, generation). Nothing runs while nothing watches: the site is off and nothing is read.

Reads are bounded and checked (a name a word, a position finite and within 1e6 m, a rotation a rotation, every pointer
8-aligned), since a deleted or half-built actor's memory may be read: never a crash, at worst a value a frame late.

### The actors' other fields

Each field is where the game's own event queries read it (`layout/actors.rs`). From the actor:

| Field | Where | Found by |
|---|---|---|
| type | the life component's resource name ("Player", "Enemy_Octorok"); with no life component, the actor file's name | QueryActorLife's reads |
| file | the actor file's name at +0x260 ("Obj_Pot_A_01"), read again only when its pointer changes | what a spawn asks for |
| position | three floats at +0x31c, metres | |
| rotation | a 3x3 by rows at +0x328; forward (+z) the third column | QueryActorGetForwardDir |
| scale | three floats at +0x34c | ExecuteActorChangeScale |
| serial | a u32 at +0x458, never reused | |
| life, maximum | the life component (components +0x2b8): pointers at +0x1c10 and +0x1c18 to parameters whose int at +8 is the value, in quarter hearts | QueryActorLife |
| velocity | the main rigid body's (components +0x50, +0x20, +0x190), its +0xe0 | QueryPhysicsGetActorVelocity |
| ground | the character controller's state record, 0 at its +0x10 on the ground | QueryPhysicsCctIsOnGround |
| shown | the model controller's (components +0x260) byte +0xe5 | OneShotSetModelVisible |
| lift, lifter | the liftable component (components +0x2c0): state at +0x2c, valid while bit 0 of +0x28 is set; the lifter a checked connection at +0xc0 | QueryLiftableGetLifterHero |
| target | the target component (components +0x418), slot 0, while its state byte is 2 | the game's target queries |
| action | the BSA component (components +0x188): its slot 0's record's verb (one verb stands for an inner one at +0x4c) | |

A checked connection is the game's own guard against a reused actor: the serial of the actor it was set to, then an actor
connection, which names that actor only while it still has that serial (f_8039ad80). An actor connection names an actor through a
handle object whose +0x48 must still be the id and whose +0x40 is the actor, in a state other than 7 to 11 (being torn
down).

### Lifting and throwing

The liftable component's state numbers are mapped to Claysong's: 2 lifting, 3 carried, 6 thrown, 7 fell, 4 putting
down, 5 put down, 8 putting away, 9 put away; any other number is free. A change between polls is the `lifted`,
`thrown` and `dropped` events. A bomb put back in the bag is not deleted: the game hides it (`shown` false, put away)
and keeps it to use again.

## Writes

A write is never made from the main thread: the actor's update runs on the game's job threads through the acquire
phase, so a store from there would race it. The main thread queues the frame's writes (at most 256) and publishes them
as one table, `actors.writes`; the site `actors.write`, at the entry of GameActor's per-frame method, finds the actor
in it and makes the write on the thread about to update it, before anything of that frame's update.

- life: the life parameter, by compare-and-swap (as the game writes it), held to the maximum;
- position, rotation, velocity: the character controller's own methods (its vtable +0xe8, +0x110, +0x78); an actor
  without a controller has its main rigid body's transform or velocity set instead;
- shown: the model controller's byte and its change bit 0x800, as OneShotSetModelVisible sets them;
- a hit: a one-shot internal hit (type 9) registered with the life component's internal damage calculator, which the
  life apply later in the update makes, with the game's own death processing.

A write not taken within 3 frames (`WRITE_FRAMES`: the actor frozen or gone) is dropped. Each pending write has a
ticket, `(epoch << 2) | state`, taken by compare-and-swap, so a site holding an older table never takes a write the main
thread has handed on or dropped, and two sites never take one.

## Bombs

Writing a bomb's Shootable component froze its logic. `light(bomb)` instead answers its behaviour tree's
QueryShootableGetState with 2 (lit) for 4 frames (`LIGHT_FRAMES`), so the tree lights the fuse itself and the
countdown and the blast are the game's. The lit actors are a table, `actors.lights` (at most 64); the inline site
`actors.lights`, at the query's store of its answer, answers 2 for an actor in it and the game's own answer for every
other. With nothing published the site is one relaxed load. How long a fuse has left is not read: its likeliest place
(the bomb's chemical burn count) is not confirmed to be the fuse.

## Answers

`actors.answer` answers a question an actor's behaviour tree asks the game, in place of the game's answer, for the
actors its filter names. Each query has a table (at most 256 answers), built whole by the main thread and published
with one exchange; the site of each, an inline table rule just before the query stores its answer, finds the node's
actor (node +8, +8, +0x1f0) and answers the mod's value, the game's for every other actor. No mod code runs on the
game's thread: the table holds what the mods answered at the frame's serial point.

| Query | Function | What the game reads | Site |
|---|---|---|---|
| `isDead`, QueryDeathIsDead | f_808541b0 | the death component's (components +0x1c0) flags +0x20: dead when `flags & 0xe` and `flags & 0x6000 != 0x2000`. An actor with no death component never reaches the store: not answered | `actors.answers.isDead` |
| `isThrown`, QueryLiftableIsThrownState | f_82a6b220 | the liftable active and its state 6. Without a liftable component the output stays false: not answered | `actors.answers.isThrown` |
| `isPutAway`, QueryLiftableIsPutState | f_82a6aeb0 | active and state 8 or 9, through the shared setter on every path (an actor without a liftable too: 0) | `actors.answers.isPutAway` |

Not answered, and why: QueryActorLife sets three outputs through shared setters and works its ratio out again, so no
one store is its answer; QueryLiftableIsBindState stores false itself but answers true through the shared setter on
another path, so one site cannot answer both ways; QueryIsPlayerChild reads a game flag, not its actor.

## Attaching

`actors.attach(child, parent, bone, ...)` uses the game's own model bind, as the behaviour-tree action
OneShotModelBindSetModelBind (f_829108c0) makes it from the child's tree. What was read (`layout/attach.rs`, not run
beyond the one bind below):

- an actor's ModelBind component is components +0x18 (its class's vtable stored by its constructor f_83b3d8a0; a
  subclass is not taken). It keeps the parent as an actor connection at +0x70, the bone's name in a buffer at +0x88, the bind
  type at +0x1a0, flags at +0x1a4 and the offset from the bone as a 3x4 matrix at +0x40. Its per-frame calc (vtable
  +0xf8, f_83b3dea0) resolves the bone by name once and gives the child's transform as the bone's world matrix times
  the offset;
- the action builds a request on its stack and hands it to the bind's set, which clears any old bind first;
- the bind types (the request's +0x38) map to Claysong's modes: the bone's position and rotation; position and the turn
  about up only; position only; position and the parent model's rotation; position, rotation and scale; position and
  scale.

Every call is made at the child's own update (the site `actors.bind`, at GameActor's per-frame method, after
`actors.write`), on the thread about to update it. The main thread fills a slot (64 in all) and publishes a table of
asks and clears, a clear before a bind of the same child; the child's update takes a slot by compare-and-swap, calls
the game and stores made or ended. Each slot's state carries a generation, so an old table entry takes nothing of a new
ask. A bind or clear not taken in 30 frames is given up. The bone name is 1 to 63 printable bytes.

Not offered: a bind to several bones (type 5, a list of sub-binds at +0x1a8/+0x1b0: no action of the game builds one,
only an actor's resource data), and a physics joint between two actors (the game's joint needs a heap that lives as long
as it, and what the world does when one of its bodies is deleted was not read). When the game carries a pot it also sets
the pot's own lift state; attach does not.

One game run has made a bind: a pot in Hero's hand bone `Weapon_R`, which the game bound, and in the same frame the pot
died (damage not Hero's), dropped a rupee and was removed.

## Posing

`actors.pose`, `actors.poseBone`, `actors.setPose` and `actors.clearPose` read and write the bones of an actor's model. What was read
(`layout/pose.rs`), with the code index, a write-watch and a function-hit trace, then run:

- **The skeleton's step.** Once a frame per skeleton, inside its actor's update on the actor's job thread, a method of
  the skeleton makes each bone's world matrix from its parent's and its local transform, in the array's order (a parent
  before its children). At its entry the frame's local transforms are final and no world matrix of the frame is made.
  The site `actors.pose` is an inline table rule there (`skeleton_pose`, x0 the skeleton), `hot`: about 16 skeletons a
  frame in Hero's house. A write-watch of the world matrices named only this step as their writer.
- **Five methods.** The step has five sibling methods, one per kind of skeleton, each reading the same skeleton (x0;
  local transforms at +0x18, world matrices at +0x20) and the same flags: the one above (the player's), two short ones
  (one making the bones itself, one through a loop: GuideWisp's, the plants', about three skeletons in four in Hero's house)
  and two more with a per-bone callback (not seen run). The same rule is at the entry of each: `actors.pose`,
  `actors.poseInline`, `actors.poseLoop`, `actors.poseCall`, `actors.poseCallOther`. Each reads a bone's scale from its
  local transform under the same pair of flags (the short ones too), so a posed scale applies on each.
- **The skeleton** and its resource, a bone's record and a local transform are laid out as `layout/pose.rs` says: a
  local transform is a flags word, a scale and four rows (the bone's axes in its parent's space, then its translation);
  a pair of flag bits stands for no rotation and translation, another for a scale of 1. A pose written clears the pair
  of what it sets, as the game's own per-bone callback does before it writes a record.
- **Whose skeleton.** The skeleton names its world matrices; so does its actor's model (through the model component).
  The main thread reads the model's pointer for each posed or read actor and keys the table by it; the site reads the
  skeleton's, looks it up (a binary search), and notes the skeleton for the main thread, which reads the bones' names
  and transforms from it. An actor has other skeletons too (what it holds or wears); only its model's is keyed.

The main thread keeps each actor's pose (at most 64 bones; 64 actors posed, held or read) and publishes the table
`actors.poses` when it changes, taken back when nothing is posed or read: with no table the site is one relaxed load.
The site writes each posed bone: `add` turns the bone in its own axes, adds the translation and multiplies the scale;
`set` puts each given part in place. It keeps what it found under its write and what it wrote: a bone the game did not
write again since (no animation moves it) starts from what was found, so an added turn never adds up frame after frame,
and a bone no longer posed is put back while it still holds the site's write (the entry stays until each is put back, so a pose cleared while the actor was held is put back at its next step). A read
(`pose`) puts the actor in the table for 60 frames with no bones, so its next frame finds the skeleton; the skeleton
last found is kept after, so a later read finds it at once.

After the site, the step calls a per-bone callback of the skeleton's for one bone, which makes that bone's world
matrix again (a look-at, by its use): a pose of that bone is then the game's. A read on the main thread sees the
transforms as they are when read: an animated bone as its animation left it, a bone no animation moves as posed.

Run (2026-11-30, one shared run on this PC from `forestfolk-start`): `pose(connection)` named the bones of his model; `poseBone`
of `Head` (roll 60, scale 1.8) and `Arm_1_L` (pitch 80) turned and grew his head and raised his arm in the screenshot,
and `clearPose` put both back. A later run posed `head`, `armL` and `handR` by their aliases in one
`setPose`, as the screenshot showed, and read back every alias. GuideWisp's skeleton was not found then: it is stepped by another of the five methods (above), hooked since; a later run
read her 22 bones and posed one.

Hero's main bones also have aliases of the API's own (`game_core::pose::HERO_ALIASES`, read from his model in
a run), resolved by the API for Hero's actor alone.

## Holding an actor still

`actors.freeze` skips an actor's whole update. GameActor's per-frame method (the site `actors.update`'s function) first
rebuilds the actor's frame flags once a frame, then skips the rest of the update when one of them is set. A flag set
from outside the frame is rebuilt away before it is tested, so the site `actors.hold` is right after the rebuild,
before the test (`actor_hold`, an inline table rule, x19 the actor): an actor in the table `actors.holds` gets the
flag, and its update skips the frame. The site `actors.update` and the queued writes and binds at the method's entry
still run: a held actor stays listed and takes its writes.

Everything of the update is skipped: the behaviour tree, the movement, the animation and the skeleton's step (the
world matrices stay those of the last frame it was updated, and it is drawn with them). No smaller switch (the
behaviour alone, the physics alone) was looked for. The held actors are every mod's holds together.

Runs (2026-11-30): a rolling rock of Forest Village held for 2 s kept its place exactly, and rolled on from it when let
go; GuideWisp held for 2 s was drawn in the same place and the same wing pose in two screenshots a second apart, and flew
on when let go.

## Animations

`actors.animation`, `faceNames`, `play`, `expression`, `stopAnimation`, `setAnimRate`, `clearAnimRate`, `setAnimVar`,
`setAnimationRules` and the `animated` event work on an actor's **animation controller**. What was read (`layout/anim.rs`),
with the code index, a write-watch and a function-hit trace, then run:

- **The controller** is reached from the actor's components: the animation sequence component (+0x40), its info object
  (+0x18), and that one's current controller (+0x18). The info object is a registry of controllers (a count and an array);
  the game searches them last to first for a state's name and makes the one that has it current. A controller holds its
  slots (a count, and 72-byte records whose first word is the slot object). A slot object holds the playing state's name
  (a pointer to NUL-ended text), its speed (f32), its cross-fade in game frames (f32) and a flag whose bit 0 locks it (a
  play or a removal is refused). Hero's controller has nine slots and GuideWisp's two; the stable names (`body` 0, `face` 4,
  `voice` 6, `mask` 8) are Hero's, seen by reading the names change in a run.
- **The names.** A controller names a state graph (+0x48): a resource whose states, sorted, are looked up by a binary
  search of `strcmp` over their names (real strings in the resource's pool, not hashes). A simple graph (one class) holds
  its states' records in a blob; a composite graph (another class) holds several simple ones. Any state of a slot's graph
  plays on that slot: no state says which layer it is for, so `faceNames` is the states whose names begin `Face`, the
  game's data's own convention, and `expression` plays one on the face slot. The registry's controllers' graphs together
  are the actor's set. A name the lookup does not find does nothing through the registry; on the direct path it empties the
  slot's state and name before the play fails, so the API checks a name against the list first.
- **The play.** One function every animation node and the NPC face code reaches (37 callers) takes the controller, a
  pointer to a pointer to the name, the slot, an interpolation type, a start offset, a cross-fade and three flags, and
  answers whether it played. The site `actors.animPlay` is an engine site at its entry (`can_return`: a non-zero answer
  returns at once, with x0 0, the game's own refusal): the callback ([`game_core::anim::on_play`]) does nothing but one
  relaxed load while no mod listens (`animated`) or rules. With either, it reads the name, notes the play in a ring the main
  thread takes at the acquire phase (the damage notes' sequence lock), and applies the first rule that matches: a cancel,
  or another name, cross-fade or speed. The request function above it (a 48-byte record: the actor, the name's text, the
  slot, a speed, two floats, three bytes, the owning node, which may be null) is what `play` calls, from the actor's own
  update.
- **Where asks are made.** `play`, `setAnimVar` and `stopAnimation` are queued on the main thread and published as the
  table `actors.animOps`; the inline rule `actors.animate` (the `actor_animate` template, at the entry of the actor's update,
  with `actors.write` and `actors.bind`) takes each once by a compare-and-swap and makes the call on the thread about to
  update the actor, with the record on the stack below the caller's. An ask not taken in four frames is dropped.
- **The speed.** The player's step resets his slots 0 to 4 to a speed of 1 when it is 0.1 or more, at the start of his
  update; no other actor is reset, and slots 5 and up never are. The controller's advance, later in the same update, steps
  each slot's time by its speed. The inline rule `actors.animAdvance` (`anim_advance`, at the advance's entry) writes the
  held speeds there from the table `actors.animRates`; clearing writes 1 for four frames more, so a speed no one puts
  back is put back.
- **Variables.** The controller's variables are an object (+0x40) with three setters by name (integer, float, boolean),
  each answering 1 when the variable exists; the name is the real string, not a hash. The game sets its own constantly,
  the face's emotion on events.
- **Stopping.** The removal function clears a slot's state and name with a cross-fade (a negative cross-fade is the
  frame's step) and refuses a locked slot.

Runs (2026-12-01, `dev.py game-tests` of a probe mod, headless from `forestfolk-start`; the list is what the reader gave):

- **Reads.** `animation(connection)` read nine slots (body 0 `Wait`, face 4 `Wait` before any face, voice 6 and mask 8 with
  their own); GuideWisp two, a GreatTree Baba three, a rupee one. The names of Hero's graph (119 first words of state records, sorted,
  then records of another size) include four `Face` states; a state record's word at +48 names the state it goes on to,
  which is how `Wait`, the default face and the lock-on face were found (not in the records' first words). Whether the list
  holds every state is not confirmed. The layer list behind the header's +0x6c is not the slots' (GuideWisp's has twelve names
  for two slots): not used.
- **The hook.** `animated` told the plays the game asked (slot 4, the default face, cross-fade none, speed 1, no flags) and
  those a mod asked; Hero idle makes none for ten seconds.
- **A play.** `expression` and `play` through the request made the slot hold the asked state at once (read on the same thread
  after the call), and the game's behaviour replaced it within the same update: Hero's body went back to `Wait`, his face to
  its default. With a rule cancelling the face slot's plays, an asked face stayed 40 frames until the rule was cleared, then
  the default came back.
- **A rule.** A rule on the face slot's `FaceDefault` with `replace` turned the game's own play after a stop into another
  face (`changed`, held 10 frames); a cancel held the face; a mod's own play passed the rule.
- **A stop.** The removal cleared a face to the empty state at once; with the game's plays cancelled it stayed so.
- **A speed.** The held speed read back exactly (0.05, 0.5, 3, as the controller held them when read: the earlier note's 0.05 reading back 0 was not seen). Hero's bones stood exactly still over 480 frames at speed 0, moved faster at 2
  and slower at 0.25 than at 1; the idle animation has variants of its own, so the sums of motion over windows are not a
  proportion: a controlled time-warp comparison was not made.
- **A variable.** `setAnimVar` of an integer the game's data does not have was refused by the game (the setter answered 0): the
  call and the answer are confirmed, an effect on a face or a body is not.

## Spawning

`actors.spawn`, `actors.remove` and `actors.despawn` use the spawner taken from
[#68](https://git.upstream.invalid/ClaysongDev/Claysong/pulls/68) (co-op, whose two-game runs proved the calls): the same
routines in the same order with the same arguments.

- The create request: the game loads `Pack/Actor/<name>.pack` and makes the actor over the next frames. The request's
  state (the low 16 bits of its first word): 3 made, then taken; 4 given up; 5 and 6 failed.
- A request whose actor is not taken yet is cancelled: found in the queue of pending creates and freed, else its actor
  deleted. A request not made in 20 s is cancelled.
- A taken actor is placed once, with the engine's transform setter, and removed with the generic delete only while it
  is still the one made (its number and file name as at the take, its state 3 or 4).

Every call into the game is made from Hero's own update, on the worker that updates him; the main thread only fills a
slot (64, every user's together) and flips its state, with release and acquire on each side. The gate, read there:

- **closed**: no save played, a save loading, a scene change, or the play clock not ticked since it was read or since it
  jumped: what was asked or made is removed at once, and nothing new is asked;
- **held**: the play clock stood 2.5 s (a menu, a pause), an event plays, or there is no event manager: nothing is
  asked, taken, placed or removed;
- **active**: everything else.

On another build, or with a routine missing, nothing is offered. The feature tests spawn a pot and an Octorok in the
game.

## The rules

Each kind of rule is a table published whole for an inline data rule of the lifted code: the site's C tests the table's
pointer and calls the host function for it (`hos_rules_life`, `hos_rules_spawn_max`, ...), which runs the rule in
`game_core::rules`. Never a script on a game thread.

### Who dealt a hit

The damage site `rules.lifeHit` is just before the damage's compare-and-swap of an actor's life (the new life in w12).
A write that lowers a life reaches the rules with the life component, the life loaded, the life the game is about to
write and the hit. The same function's other compare-and-swap (`player.lifeWrite`: `add w12, w11, w10`, the life plus
a change of the game's own reckoning) is not the damage's write: the mods' rules never ran there, and only Hero's last
rules (`last`, Damage taken's) do, in the core's engine callback (`game_core::rules::life_last`, over the published table
read with its reader count). Which of the two a hit goes through is said in the log, the first 32 at each
(`damage: Hero's life <old> -> <new> at <site>`); not yet seen in a run. Who hit is read there, only when a rule names it or the hits are watched:

- the source: the life component's external damage calculator's last attacker, an actor connection at +0x238 (filled before
  the write): a projectile, or the attacker for a blow;
- its owner: the source's Shootable component's creator connection (+0x70), else its own creator connection (+0x438, what
  QueryActorGetCreatorHero reads), else the source itself;
- the source kind: bit 0 of the life component's +0x1370, set before the write when the hit came from Hero (the apply
  copies it to +0x18b8, which QueryGetLastInternalDamageIsDamagedFromPlayer reads).

Addresses go with their serials, so a source names the actor only while it is the same one. The source kind is read
from the code and not confirmed by a run yet. The damage watch (`actors.damaged`) publishes the table even with no rule,
and notes each hit after the rules in a ring the main thread takes at the acquire phase.

How the rules combine for one hit: the rules of the hit's side whose `where` all hold; the hit multiplied by every
`scale` in order and rounded to the nearest quarter heart; every `add` added; clamped to the largest `min` and the
smallest `max` and never below 0; the life written is the life loaded less that hit, within 0 and the maximum. A write
that does not lower the life, and a hit of 0, are never changed.

### An actor's life at spawn

The sites `rules.lifeInitMax` and `rules.lifeInit` are in the function that sets a life component's maximum and life
from the actor's data, at its creation and its reset: the first, as it stores the maximum (w8), rules it; the second
holds the life that follows to it. Hero's component is synced with his save and never reaches either store; he is left
out besides. Read from the code; the feature tests are its only runs.

### Heals and falls

The scale rules (an amount multiplied by every matching rule's scale, rounded to the nearest whole one, halves up, at
least 0; 0 and a negative amount are the game's):

| Rule | Site | Where |
|---|---|---|
| heals | `rules.heal` | a pickup's heal just worked out (its unit amount times the count, w8), before it is stored |
| falls | `rules.fall` | a fall's damage just loaded (w8), before it is stored in the damage dealt |
| rupees | `rules.rupees` | the pouch's add about to add rupees to the wallet (w28 the amount, w24 the reason's number) |

## What a game run has to confirm

- Whether the game freezes far actors, and how far: such an actor is removed and spawned again with a new key.
- The fields marked read from the code (`lifter`, `target`, `action`, velocity, ground) on a few actors.
- `sourceKind`: a hit by Hero is `player`, one by an enemy or a fall `other`; the source and owner of an arrow.
- Writes: a life, a position and `shown` set on an Octorok hold, and a scripted hit kills it the game's way.
- A lit bomb lights, counts down and blows up; an answered `isDead` changes what its tree does, and nothing else.
- Attaching: which bones follow as expected, each mode, and a child that lasts (an unbreakable one, such as
  `Weapon_DekuStick`).
- The [octorok-ambush](../../modding/examples/octorok-ambush) example: an Octorok appears a few seconds after a
  map change and is removed a minute later, and nothing is left at a load or a map change.
- Life at spawn: a ruled maximum on a new enemy, and Hero left as he is.
- Posing: `set` on several models; which of the game's passes turn a bone after the pose; the two callback methods (not seen run); an actor posed and then held drawn in its pose.
- Holding still: an enemy held mid-attack, and its hit boxes and sound while held.
- Animations: the full name list (whether a state is left out of the records read), a speed against a fixed animation
  (the time-warp comparison), a variable the game's data has, GuideWisp's and an enemy's `play` and `expression`, the rules over an
  enemy's own plays, a stop of a body slot.
