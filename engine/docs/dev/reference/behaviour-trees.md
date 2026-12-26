# Behaviour trees

How a mod's behaviour tree (`content.tree`) is made: the game's AINB format as Claysong reads it, how a copy of one of
the game's trees is changed and given new nodes, and how a tree reaches a mod's script. What a mod sees is
[Behaviour](../../modding/behaviour.md#trees) in the modding docs. A tree is made at the content stage,
on the player's PC, from the player's own game files: the repository holds no tree of the game's.

| What | Where |
|---|---|
| The format: read with bounds, shown as JSON, changed in place | `game/crates/content/src/ainb/mod.rs` |
| The whole-file model, for a tree that grows | `game/crates/content/src/ainb/model.rs` |
| New nodes, and the schema of the player's game they are checked against | `game/crates/content/src/ainb/add.rs` |
| The `tree` lines of a new actor's pack | `game/crates/content/src/pack.rs` |
| Calls and queries from a tree | `game/modapi/behaviour/runtime.js` (`call`, `query`) |
| The checks | `cargo test -p content` (a file read and written with no change is the same bytes; changes and adds on made trees); `mod test`'s fake game, `cargo test -p modtool` |

The code was ported from C that never ran in the game (Phase 5's behaviour-tree calls), and no game run has loaded a
changed tree yet.

## The format

AINB version 0x408, as read from every AINB of the game on a developer's PC. Nothing in a file is trusted (it may come
from a mod's pack): every read is bounded, and a file is at most 16 MiB.

- **The header**, 0x74 bytes: `"AIB "`, u32 0x408, the file's name, the counts of commands, nodes, queries,
  attachments and outputs, then the sections' offsets: +0x20 the blackboard, +0x24 the string pool (to the end of the
  file), +0x2C the immediate parameters, +0x34 the inputs and outputs, +0x60 the category's name.
- **The commands**, 0x18 bytes each at 0x74: name, GUID, root node (u16 at +0x14).
- **The nodes**, 0x3C bytes each after them: u16 type (0 a class of the game's code, named; others the built-ins), u16
  index, u16 attachments, u8 flags, the name, its murmur3, the body's offset (+0x14), a GUID.
- **A node's body**, 0xA4 bytes and its connection entries' offsets: 6 (first, count) pairs of immediate parameters by type
  (int, bool, float, string, vec3, user-defined), 12 pairs of inputs and outputs from +0x30, 10 connection groups by connection
  type at +0x90 (type 2: its children), then the connection entries' offsets from +0xA4.
- **A parameter**: name, flags, value (12 bytes; a vec3 20). **An input**: name, s16 source node, s16 source output,
  flags, value (16 bytes; a vec3 24; user-defined 20). Flags `0x80000000 | i`: bound to blackboard entry i;
  `0xC2000000 | i`: an expression's result.
- **The blackboard**: 7 slots (string, int, -, float, bool, vec3, pointer) of (count, first, value offset), 8 bytes an
  entry, then the defaults.
- **The strings**: NUL-terminated, each once.

A change keeps the file's layout: a value is written where it is and a new string is appended to the pool, so a file
read and written with no change is the same bytes.

## Changes

A tree is `from` a tree of the pack of the actor that uses it (`AI/<name>.<kind>.ainb`); its copy goes into the new
actor's pack under a new name, which a component's value then names (`pack.rs`'s `tree <id> <spec file> <member>`
line, made by `ainb::tree`). A change can set a value where the tree has a constant, change a connection to another node
within the node's children, or make a command start at another node (`root`). It is refused, with where, for a
parameter bound to the blackboard or an expression, an input another node feeds, a connection past the node's children, or a
value of another type. At most 256 changes a tree.

## Adding nodes

New nodes go through the whole-file model (`model.rs`), which reads every section, refuses a file with a hole or a byte
read twice, and writes the file back with every absolute offset computed again: the header's section offsets, each
node's body offset, each body's connection-entry offsets, the parameter and input tables, each attachment's body offset and
the resident section's pointers. Everything else is an index or a string offset, which a node appended at the end and a
string appended to the pool leave as they are. New nodes are appended after the tree's own (at most 256), so no index
moves; the changes are then made over that file and may name the new nodes by their ids.

Each new node is checked against **the schema** of the player's game, made at the content stage the first time a mod's
tree adds nodes, into the game folder's `modcache/ainb-schema.txt`: one line a fact, sorted, from each category's
NodeDefinition files and every tree of the RomFS (each class's parameters, inputs and outputs by name and type, its
flags, child slots and the values its uses have; a parameter's default is the value its uses have most).
`claysong-mod types --game` writes the same file, which the fake game checks a mod's tree against.

A new node may be a built-in (a sequence, simultaneous, a bool, int or random selector) or a class of the game's code
that the category's trees use, with one shape in all of them, no attachments, flags 0, no pointer parameter or input,
tagged OneShot, or Execute with Generic or Blackboard, and none of the Event tags, Flowchart, Debug or Query. Every
other class is a `deny` line with why.

Where that stands: a new node takes no data from another node or the blackboard, and is not a query under a selector,
because the game's data links follow rules not yet read from every tree; float and string selectors, attachments and a
module of the mod's own are not offered.

## Calling a mod's code from a tree

The game has no node that calls something by name, so a tree reaches a mod's script through the mod's own flags
(`content.flag`), and no script ever runs on the game's threads:

- `call(flag, fn)`: a tree's node that sets the flag (`OneShotSetNonStructGameDataBool` or `...Int`) is heard by
  `claysong/game`'s flag change at the next frame's serial point; `fn(value)` runs then, and the flag is set back to 0
  so the next set is heard too. A frame's sets are one call, and no actor is passed.
- `query(flag, fn)`: once a frame (`game.update`) `fn()` answers, and the answer is written to the flag when it holds
  another; a tree's query of a game flag (`QueryGetNonStructGameDataBool` or `...Int`) pointed at it reads it, a frame
  late. One answer for every actor: a flag is the game's, not an actor's, so an answer for each actor would need a
  query site per actor, as [`actors.answer`](actors.md#answers) has for three of the game's own queries.

At most 32 calls and 32 queries a mod.

## What a game run has to confirm

- A changed tree loads: its new name is read through the component that names it, and the changed values act (a
  changed speed or range on a [custom-enemy](../../modding/examples/custom-enemy) Octorok).
- A tree with new nodes: the game makes each class's node, runs a new sequence in order, and keeps it over a map change.
- A tree's set of a mod's flag is heard by `call`, once per set; a tree's query of a flag reads what `query` wrote.
