// The boss heart containers: where they are, and how many of them Hero has taken. Ported from the native mod's
// containers.rs.
//
// Each of the eight dungeons with a boss places one container, an `Obj_Heart_Container` actor in its map file, and
// the game data keeps whether Hero took it in a Bool64bitKey flag named by the actor's placement id. The ids are read
// from the player's own RomFS, never written here: the map files are zstd frames made with the game's dictionary
// `bcett.byml.zsdic`, a BYML inside (./byml.ts).

import { bymlActorIds, scanActorIds } from "./byml.ts";

/** The eight dungeons with a boss, by their folder in the RomFS's `Banc`. */
export const DUNGEONS = [
  "InsideTheDekuTree",
  "DodongoCavern",
  "InsideJabuJabuBelly",
  "ForestTemple",
  "FireTemple",
  "WaterTemple",
  "ShadowTemple",
  "SpiritTemple",
] as const;

/** The boss heart containers: one in each of the eight dungeons. */
export const CONTAINERS = DUNGEONS.length;

/** The container's actor, by its Gyaml. */
export const CONTAINER_GYAML = "Obj_Heart_Container";

/** The dictionary the map files' frames are made with, by its name in the game's `Pack/ZsDic.pack.zs`. */
export const MAP_DICTIONARY = "bcett.byml.zsdic";

/** A dungeon's map file in the RomFS. */
export const mapFile = (dungeon: string) => `Banc/${dungeon}/${dungeon}_Static.bcett.byml.zs`;

/** The container's id in one decoded map file: null when the file has none, or more than one is not looked for. */
export function containerId(map: Uint8Array): string | null {
  const ids = bymlActorIds(map, CONTAINER_GYAML, 1);
  return ids !== null && ids.length === 1 ? ids[0]! : null;
}

/** {@hero containerId} in steps: yields after each part of the actors' list, so a caller can let a frame pass. */
export function* scanContainerId(map: Uint8Array): Generator<void, string | null, void> {
  const ids = yield* scanActorIds(map, CONTAINER_GYAML, 1);
  return ids !== null && ids.length === 1 ? ids[0]! : null;
}

/** The log line of a read of the ids (the native mod's, word for word): how many of the eight were found. */
export function loadedLine(found: number): string {
  return `hearts: the boss heart containers: ${found} of ${CONTAINERS} found in the RomFS`
    + (found === CONTAINERS ? "" : " (no total of the pieces of heart)");
}

/**
 * How many of the containers Hero has taken, from each one's flag (`done(id)`: `game.flags.placement`): null when one
 * of them is not known (no game data, or a flag the game has no entry for), as the native count was.
 */
export function taken(ids: readonly string[], done: (id: string) => boolean | null): number | null {
  let n = 0;
  for (const id of ids) {
    const v = done(id);
    if (v === null)
      return null;
    n += v ? 1 : 0;
  }
  return n;
}
