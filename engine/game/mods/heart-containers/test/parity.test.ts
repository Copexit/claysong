// The port's parity with the native mod it replaced (game/mods/heart-containers/src/containers.rs, in the commit
// before its crate went): its tests' cases, the_container_is_found_by_its_gyaml and the_typescript_ports_cases, each
// answered here as the native code answered them there, over the same fixture byte for byte (./map-file.ts is its
// `map_file_as`). Game-free: no fake game is needed.

import type { Tests } from "claysong/testing";
import { bymlActorIds } from "../src/byml.ts";
import { CONTAINER_GYAML, CONTAINERS, DUNGEONS, MAP_DICTIONARY, containerId, loadedLine, mapFile as path, taken }
  from "../src/containers.ts";
import { mapFile } from "./map-file.ts";

export default {
  "the container is found by its Gyaml (the native test's cases)": async (_game, assert) => {
    const d = mapFile(CONTAINER_GYAML, "1122334455667788");
    assert.deepEqual(bymlActorIds(d, CONTAINER_GYAML, 1), ["1122334455667788"]);
    assert.deepEqual(bymlActorIds(d, "Obj_Heart", 1), [], "a prefix is not the name");
    assert.equal(bymlActorIds(d.subarray(0, 12), CONTAINER_GYAML, 1), null);
    const sarc = Uint8Array.from("SARC and more bytes", (c) => c.charCodeAt(0));
    assert.equal(bymlActorIds(sarc, CONTAINER_GYAML, 1), null);
    // (cut anywhere, nothing throws)
    for (let n = 16; n < d.length; n++)
      bymlActorIds(d.subarray(0, n), CONTAINER_GYAML, 1);
  },

  "both byte orders and both widths of Hash, as the native reader read them": async (_game, assert) => {
    const id = "8000000000000001";
    assert.deepEqual(bymlActorIds(mapFile(CONTAINER_GYAML, id, { be: true }), CONTAINER_GYAML, 1), [id], "BY");
    assert.deepEqual(bymlActorIds(mapFile(CONTAINER_GYAML, "00000000deadbeef", { hash: "u32" }), CONTAINER_GYAML, 1),
      ["00000000deadbeef"], "a 32-bit Hash");
    assert.equal(containerId(mapFile(CONTAINER_GYAML, id)), id);
    assert.equal(containerId(mapFile("Obj_Heart_Piece", id)), null, "another actor");
    assert.deepEqual(bymlActorIds(mapFile(CONTAINER_GYAML, id), CONTAINER_GYAML, 0), [], "cap 0");
  },

  "the files, the dictionary and the log line are the native mod's": async (_game, assert) => {
    assert.equal(CONTAINERS, 8);
    assert.equal(DUNGEONS[0], "InsideTheDekuTree");
    assert.equal(DUNGEONS[7], "SpiritTemple");
    assert.equal(path("WaterTemple"), "Banc/WaterTemple/WaterTemple_Static.bcett.byml.zs");
    assert.equal(MAP_DICTIONARY, "bcett.byml.zsdic");
    assert.equal(loadedLine(8), "hearts: the boss heart containers: 8 of 8 found in the RomFS");
    assert.equal(loadedLine(5),
      "hearts: the boss heart containers: 5 of 8 found in the RomFS (no total of the pieces of heart)");
  },

  "the count is null while a flag is not known, as the native count was": async (_game, assert) => {
    const ids = ["a", "b", "c"];
    assert.equal(taken(ids, (id) => id !== "b"), 2);
    assert.equal(taken(ids, () => false), 0);
    assert.equal(taken(ids, (id) => (id === "c" ? null : true)), null);
    assert.equal(taken([], () => null), 0);
  },
} satisfies Tests;
