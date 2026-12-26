# The navmesh

`claysong/nav` asks the game's navmesh: the surfaces its characters can walk on, as its own AI sees them. The navmesh
is the game's, baked for each map (and the moving ones some actors carry), with the cuts the game makes in it while it
runs (a door shut, a platform moved). The reference has each call's signature ([reference](reference.md#claysongnav));
how it is made in the game is [docs/dev/reference/nav.md](../dev/reference/nav.md).

## The closest point

```ts
import nav from "claysong/nav";
import player from "claysong/player";

const here = player.state()!.position;
const p = await nav.closest(here);                          // within 2 m
if (p) log.info(`stand at ${p.position.x}, ${p.position.y}, ${p.position.z} (${p.distance} m away)`);
const ground = await nav.closest({ ...here, y: here.y + 5 }, { radius: 8 });   // the walkable ground below a spot
```

- `nav.closest(position, { radius })` settles with the point on the navmesh closest to `position`, looked for within
  `radius` metres of it (along the ground and up and down alike: more than 0, at most 50; left out, 2), as a
  `NavPoint`: the point and its distance from `position`.
- Null when no navmesh is within the radius, when the game has none now (the title screen, a load, a map with no
  navmesh), or when it was not made within 4 frames (a pause, a load, or a backlog of queries).
- It needs `state.read`. At most 64 queries a frame a mod.
- It settles at a later frame: up to 32 queries across all mods are made per navmesh update, on that update's own
  thread, as the game answers its own AI. Others wait for a later update.
- The navmesh asked is the one for the map's first kind of character, with every cut the game has made in it.

Uses: put an actor you spawn where a character could stand (`actors.spawn` at the point), check that a spot is on
walkable ground, snap a marker or a camera target to the ground.

**Preview**: `has("nav.closest")` says whether this game build answers it.

## What is not here yet

Paths (`nav.path`), line of sight along the navmesh, cuts and marked areas of a mod's own, and moving an actor along a
path are the next calls ([docs/dev/reference/nav.md](../dev/reference/nav.md#what-comes-next) has what the game offers
for them).
