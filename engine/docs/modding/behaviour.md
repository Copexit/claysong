# Behaviour: scripted components and behaviour trees

Two ways to give actors a behaviour of your own:

- a **scripted component** (`claysong/behaviour`): TypeScript callbacks for each actor of a type, with a state of its
  own, fed by the actors' events and the frame's snapshot, and writing through [`actors.write`](actors.md#writes);
- a **behaviour tree** of your own (`content.tree`): a copy of one of the game's trees with its values and links changed
  and [new nodes](#new-nodes) added, for one of your [new actors](content.md#components).

For contributors, how both are built and what is known of the game's side: [actor-components.md](../dev/reference/actor-components.md)
and [behaviour-trees.md](../dev/reference/behaviour-trees.md). The examples: [custom-enemy](examples/custom-enemy)
and [magic-item](examples/magic-item).

> **Preview.** Built from the game's files and checked in the fake game and Claysong's own runtime; not yet played with.

## Scripted components

```ts
import { attach, component } from "claysong/behaviour";
import player from "claysong/player";

export default component("mymod.Flee", {
  rate: "frame",                                   // onUpdate every frame (or n times a second, up to 60; 10 when left out)
  state: () => ({ max: 0, left: 0 }),              // each actor's own, kept by its key
  onSpawn(a, s) { s.max = a.maxLife ?? 0; },
  onDamaged(a, s, hit) { if (hit.life * 2 < s.max) s.left = 3; },
  onUpdate(a, s, dt) {
    if ((s.left -= dt) <= 0) return;
    const connection = player.state()?.position, at = a.position;
    if (connection && at) a.actor.setVelocity({ x: at.x - connection.x, y: 0, z: at.z - connection.z });
  },
  onDied(a, s) {},
  onLifted(a, s) {},
  onRemoved(a, s) {},                              // the last call with its state, dropped after
});
```

**Declaring.** `component(name, def)` declares one of the mod's components, once, by a name of parts between `.`
(`"mymod.Flee"`). Declare them in the entry (or a file it imports): a file of the mod that `export default`s one is the
usual way. At most 64 a mod.

**Attaching.** A component runs for the actors of the types it is attached to:

- **a new actor of the mod's**: `content.actor({ ..., scripts: ["mymod.Flee"] })` in the content module. It is attached
  when the entry declares the component;
- **a game's type**: `attach("Enemy_Octorok", flee)` (or the component's name). It returns `{ off() }`, which detaches it
  and drops its states.

The actors there when it is attached get `onSpawn` then; those that appear later, at their first frame.

**The callbacks** are given the actor (`a`: its snapshot this frame for `onSpawn` and `onUpdate`, with `position`,
`life`, `maxLife`...; the event for the others: every one has `actor`, `key` and `type`), its state (`s`) and:

| Callback | When | Also given |
|---|---|---|
| `onSpawn` | the actor appears (or is there at the attach) | |
| `onUpdate` | at the component's `rate`, from the frame's snapshot (`actors.list({ type })`, made once a frame) | `dt`: seconds since its last call |
| `onDamaged` | it was hit (after the mods' [damage rules](rules.md)) | the hit: `amount`, the `life` left |
| `onDied` | its life went to 0 | |
| `onLifted` | it was picked up | |
| `onRemoved` | it is gone | |

In one frame the events come in the actors' order: removed, spawned, died, lifted, damaged ([actors.md](actors.md#events)):
a lethal hit's `onDied` comes before its `onDamaged`.

**State** is the mod runtime's, by the actor's key: made by `state()` at its first callback (`{}` without one), dropped
when the actor is removed or the component detached. `stateFor(key, name)` reads one; `stats()` says what the module holds.

**Writes** are [`actors.write`](actors.md#writes)'s (`a.actor.setVelocity(...)`, `setLife`, `setPosition`...), with its
permission and its limits.

**Cost and limits.** Nothing is listened to until a component is attached (a mod that only declares components costs
nothing), and only the attached types' events are told to the mod. Every callback runs in the mod's own time, under its
[budget](scripting.md): an `onUpdate` that runs too long is the mod's fault, as any callback's. At most 256 actors have
components a mod (the others get none; `stats().dropped` counts them), 64 types, 16 components a type, and 512
`onUpdate` calls a frame (past that, the actors that waited longest go first; `dt` says how long). A throw in one
callback does not stop the others of that frame; it is counted as one fault.

**Permissions**: `actors.read` (the events and the snapshot), `actors.write` for writes; `content.add` for `scripts` on
new actors (the content module's).

**Testing**: the fake game runs the same module. `game.setActor`, `game.damage`, `game.removeActor` and a `lift`
change drive the callbacks; `game.actorWrites` shows the writes. A new actor's scripts are attached by its game name
from `game.content` ([custom-enemy's tests](examples/custom-enemy/test/custom-enemy.test.ts)).

## Trees

An actor's behaviour is the game's behaviour trees (AINB files): its components name them (the `BSA` component's
`ActionSlotMainAin` is its main one). A new actor can have its own: a copy of one of the trees of the pack it copies,
with values and links changed.

```ts
import { actor, tree } from "claysong/content";

const brave = tree({
  id: "BraveAction",
  from: "AI/Enemy_Octorok.action.root.ainb",       // a tree of the copied actor's pack
  patch: [
    { op: "param", node: 3, name: "<a parameter>", value: 2.5 },       // a node's own parameter
    { op: "input", node: "<a node's name>", name: "<an input>", value: [0, 1, 0] },   // an input's value
    { op: "blackboard", name: "<an entry>", value: true },              // a blackboard default
    { op: "connection", node: 0, connection: 1, to: 4 },                            // node 0's second child is node 4
  ],
});
actor({ id: "Brave", from: "Enemy_Octorok", components: { BSA: { ActionSlotMainAin: brave } } });
```

- **`from`**: `AI/<name>.<kind>.ainb`, a tree of the pack of the actor that uses it. The result is the tree's name
  (`M1a2b3c4d_BraveAction.action.root`); a component's value that is that name becomes the reference the game reads, and
  the copy goes into that actor's pack.
- **A node** is its index, or its name when one node has it. A tree's nodes and parameters are the player's game's: the
  repository holds none of them, so read your own tree's (its JSON: [behaviour-trees.md](../dev/reference/behaviour-trees.md)).
- **What a change can do**: a value (int, bool, float, string, `[x, y, z]`) where the tree has a constant; a connection to
  another node. **Refused** (and the actor not added; the log says why): a parameter bound to the blackboard or an
  expression, an input another node feeds, a connection past the node's children, a value of another type.
- **`root`**: `{ op: "root", command: 0, to: <node> }` makes a command (its index or name) start at another node.
- **What it cannot**: rewire data (an input fed by another node, a blackboard binding), or make new kinds of nodes: a
  tree is the game's own nodes, each a class of the game's code; [new ones](#new-nodes) are of those classes. A tree
  node cannot call a mod's script either: the game has no node that calls
  something by name ([what would be needed](../dev/reference/behaviour-trees.md#calling-a-mods-code-from-a-tree)),
  so the two ways meet in the actor (a component's writes, a tree's values), not in the tree.

At most 256 changes a tree. The fake game makes the tree's files (`game.content.outputs["trees/<name>.json"]`) but has
no tree to apply them to: the game applies them on the player's PC.

### New nodes

`add` puts nodes in the copy (at most 256 a tree), after the tree's own (no node of it moves, so every index you read
stays right). A node runs only when something leads to it: a `connection` or `root` change, or another new node's child.

```ts
const brave = tree({
  id: "BraveAction",
  from: "AI/Enemy_Octorok.action.root.ainb",
  add: [
    { id: "Start", kind: "sequence", children: ["Hop", { command: 0 }] },        // the hop, then what command 0 ran
    { id: "Hop", class: "OneShotPhysicsRigidBodySetVelocityMps", inputs: { LinearVelocity: [0, 3, 0] } },
    { id: "Pick", kind: "selector.bool", inputs: { Input: true }, children: { true: "Hop", false: 2 } },
  ],
  patch: [{ op: "root", command: 0, to: "Start" }, { op: "connection", node: 0, connection: 1, to: "Pick" }],
});
```

- **A node** is a built-in (`kind`): `sequence` and `simultaneous` (`children: [...]`), `selector.bool` (`children:
  { true, false }`), `selector.int` (`cases: [{ is: 2, child }]`, `default`), `selector.random` (`children`, `weights`);
  or a class of the game's code (`class`) that the game's own trees use in that tree's category, so the game has it
  there: a `OneShot`, or an `Execute` tagged `Generic` or `Blackboard`. Queries, event and flowchart nodes, nodes with
  pointer inputs or attachments, and module calls are refused (a query needs data links: [not yet](#what-new-nodes-cannot-do)).
- **Its children**: an existing node (its index, or its name), another new node (its `id`), or `{ command: n }`: the node
  that command started at in the tree you copied. `patch` can name new nodes by their `id` too.
- **`params` and `inputs`** by name, each its class's and of its type. One you leave out is written with its class's
  default (its NodeDefinition's, else the value the game's own trees give it most). An input whose class has none
  must be given.
- **Checked against your own game** when the game makes the actor's pack: the content stage reads the game's node
  classes (its `NodeDefinition` files and every tree of your RomFS, once, into `modcache/ainb-schema.txt`, only when a
  mod adds nodes), and the new tree is read back and compared with the copy: every node you did not name the same, no
  cycle, every new node reached from a command. **Refused** (the actor is not added; the log says why, naming
  `add[1] (Hop)` or `patch[0]` and the valid alternatives: the classes near a misspelt name, a class's parameters): a
  class the category's trees do not use or of a refused kind, an unknown or mistyped parameter or input, a node nothing
  reaches, a cycle, a tree with a child-replacement table.
- **In the fake game**: the shape, and with `claysong-ainb-schema.txt` in the mod's folder (your game's node classes,
  which `Longshot.exe mod types --game` writes: [tools](tools.md#types)) the new nodes against it, as the game checks
  them: the tree one of your game's, each class one its category uses and may be added, each parameter and input the
  class's and of its type, each input with no default given, each child slot the class's, each new node reached.
  What it finds is in `game.content`'s `problems`.

### Calling your script from a tree

A tree cannot run your script, but it can set and read a game flag by its name, and a flag can be yours
([`content.flag`](content.md#flags)). `call` and `query` of `claysong/behaviour` do the rest:

```ts
// content module
import { flag, tree } from "claysong/content";
const PING = flag({ id: "Ping", kind: "bool" });        // "M1a2b3c4d.Ping"
const NEAR = flag({ id: "Near", kind: "bool" });
tree({ id: "Guard", from: "AI/Some.action.root.ainb",   // (the node's flag name and value: the inputs your game's schema
  add: [                                                // names, read from your own game)
    { id: "Start", kind: "sequence", children: ["Tell", { command: 0 }] },
    { id: "Tell", class: "OneShotSetNonStructGameDataBool", inputs: { /* the flag: PING, the value: true */ } },
  ],
  patch: [{ op: "root", command: 0, to: "Start" }] });

// entry
import { call, query } from "claysong/behaviour";
import log from "claysong/log";
let near = false;                                        // (set by your own code: a distance, a timer...)
call("M1a2b3c4d.Ping", (value) => log.info("the guard's tree got there"));
query("M1a2b3c4d.Near", () => near);                     // true or false, once a frame
```

- `call(flag, fn)`: a tree's node that sets your flag (`OneShotSetNonStructGameDataBool`, or `...Int` for an `int` flag)
  calls `fn(value)` at the next frame's serial point, and the flag is set back to 0 so the next set is heard too. The sets
  of one frame are one call, and no actor is passed. Needs `state.read` and `state.write`.
- `query(flag, fn)`: once a frame `fn()` answers `true`, `false` or a whole number, written to your flag when it holds
  another; a tree's query of a game flag (`QueryGetNonStructGameDataBool` or `...Int`) pointed at your flag with a
  `patch` reads it, a frame late. One answer for every actor: an answer for each actor is not yet. Needs `state.write`.

At most 32 calls and 32 queries a mod; each returns `{ off() }`. Nothing of yours runs on the game's threads: the trees
only set and read flags. **Preview**: a tree's set heard and a query answered so are not yet seen in a game run
([what a run must show](../dev/reference/behaviour-trees.md#calling-a-mods-code-from-a-tree)).

#### What new nodes cannot do

- Take data from another node or the blackboard (an input `{ from }` or `{ blackboard }`), or be a query under a
  selector: the game's data links follow rules not yet read from every tree ([where that stands](../dev/reference/behaviour-trees.md#adding-nodes)).
- Be a float or string selector, have attachments, or call a module of the mod's own.

> **Not yet played.** No game run has loaded a tree with new nodes: whether the game makes each class's node, runs a new
> sequence in order and keeps it over a map change is what the first run confirms
> ([the list](../dev/reference/behaviour-trees.md#what-a-game-run-has-to-confirm)).
