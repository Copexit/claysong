# Actor components

How a mod's new actor (`content.actor`) gets its components, and how scripted components (`claysong/behaviour`) run.
What a mod sees is [Content](../../modding/content.md#components) and
[Behaviour](../../modding/behaviour.md) in the modding docs; a new actor's behaviour trees are
[behaviour-trees.md](behaviour-trees.md).

| What | Where |
|---|---|
| The declaration's checks (`components`, `add`, `remove`, `scripts`) | `game/crates/content/src/plan/declare.rs` |
| The pack spec written from the plan | `game/crates/content/src/plan/outputs.rs` |
| A new actor's pack, made from the pack of the actor it copies | `game/crates/content/src/pack.rs` |
| Scripted components | `game/modapi/behaviour/runtime.js`, loaded as `claysong/behaviour` by `game/crates/script/src/modules.rs`; the components a new actor's scripts name, `api::services::content` (`content_scripts`) |
| The checks | `cargo test -p content` (`pack.rs`'s tests make packs from small made ones); `mod test`'s fake game, `cargo test -p modtool` |

## What the game's packs say

Read on the player's PC from the game's own packs (`pack.rs`):

- An actor's entry point is `Actor/<name>.engine__actor__ActorParam.bgyml`: a `"$parent"`
  (`Work/Actor/<parent>...gyml`) and `"Components"`, each reference's value `"?<member path>"` (the `?` on almost
  every one) or `""`, the game's own way to take a parent's component away (some 1,900 of the game's ActorParams do it).
- A component file has a `"$parent"` of its own, and values that name other files as `"Work/<path>.gyml"`: the member
  `<path>.bgyml` of the same pack (LifeParam's `"LifeParameters"`, where an enemy's MaxLife is).

## A new actor's pack

The content stage writes a spec per new actor (`packs/<name>.txt`): text, a line a fact, `claysong content pack 1`
first, then `name`, `from <actor>` and lines `component <ref> <patch file>`, `add-file <ref> <member>`,
`add-from <ref> <actor>`, `remove <ref>` and `tree <id> <spec file> <member>` (plus model and skin lines other steps
read). The builder copies the pack of the `from` actor and makes the changes:

- **a component change** patches the component's file under the new actor's name. A path may go through a reference
  (`"LifeParameters/MaxLife"`): the file it names is copied under the new name too, the change made there, and the
  copy's reference names the copy;
- **add**: `add-file` points a reference at a member the pack has; `add-from` copies another actor's component of that
  reference from its pack, with the files it needs (at most 32 adds an actor);
- **remove**: the reference set to `""` (at most 32). A removal is **refused** when the actor's own behaviour trees
  have a node whose name holds the component's word as a CamelCase word (`LiftableRef`: a node
  `QueryLiftableIsBindState`); the error names the node and its tree. The game's code may still use a component no tree
  names;
- **tree**: a behaviour tree copied and changed ([behaviour-trees.md](behaviour-trees.md#adding-nodes)).

Nothing of a pack is trusted: names, chains of `$parent` (at most 16 deep) and the pack's size (256 MiB) are bounded.

## Scripted components

`claysong/behaviour` is JavaScript Claysong ships, evaluated in each mod's own runtime (and the same file in the fake
game). It adds no hook in the game: a component is fed by the actors' events (spawned, removed, died, damaged, lifted,
each subscribed with its type as the filter) and by `game.update`, where each component with `onUpdate` runs for its
actors at its own rate from `actors.list({ type })`, the frame's snapshot. Its writes go through
[`actors.write`](actors.md#writes). With nothing attached there is no subscription at all; every callback runs in the
mod's own time, under its budget.

Caps: 64 component definitions, 64 attached types, 256 actors with state, 512 `onUpdate` calls a frame (the rest wait
for the next, and each actor's `dt` says how long it waited), 16 components on one type.

## What a game run has to confirm

- A new actor made from a copy spawns with its changed component (a [custom-enemy](../../modding/examples/custom-enemy)
  Octorok with its new MaxLife) and the game's own components otherwise.
- An added component (`add-from`) works on its new actor; a removed one (`""`) leaves the actor running: whether a
  removal is safe for an actor is for a test in the game.
- A scripted component's callbacks run for the actors of its type, and its writes act.
