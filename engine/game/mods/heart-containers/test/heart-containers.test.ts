// Heart containers on the fake game (Longshot.exe mod test game/mods/heart-containers; cargo test -p modtool runs it
// too): the eight map files read with romfs.load once Hero is in play, the containers' flags counted every 2 s, and
// the count given to Claysong (player.provideStat), which its map refresh makes the pieces of heart from
// (game_core::travel's test). The map files are the test's own fixtures, not the game's.

import type { FakeGame, Tests } from "claysong/testing";
import { CONTAINER_GYAML, DUNGEONS, mapFile as path } from "../src/containers.ts";
import { bigMapFile, mapFile } from "./map-file.ts";

/** A container's id in the fixtures: the dungeon's number in its last digit. */
const idOf = (i: number) => `00000000c0ffee0${i}`;

function maps(game: FakeGame, skip?: number) {
  DUNGEONS.forEach((dungeon, i) => {
    if (i !== skip)
      game.romfs.add(path(dungeon), mapFile(CONTAINER_GYAML, idOf(i)));
  });
}

export default {
  "no count until Hero is in play and the ids are read; then the flags'": async (game, assert) => {
    maps(game);
    await game.frames(150);
    assert.equal(game.stats.heartContainers, null, "the title screen: nothing read, no count");
    for (let i = 0; i < DUNGEONS.length; i++)
      game.checkPlace(idOf(i));
    game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12 });
    await game.frames(400);
    assert.ok(game.logs.some((l) => l.text.includes("hearts: the boss heart containers: 8 of 8 found in the RomFS")),
      "the read's line");
    assert.equal(game.stats.heartContainers, 8, "every fixture's flag set: all taken");
  },

  "a missing map file: no count": async (game, assert) => {
    maps(game, 3);
    game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12 });
    await game.frames(400);
    assert.ok(game.logs.some((l) => l.text.includes("7 of 8 found in the RomFS (no total of the pieces of heart)")));
    assert.equal(game.stats.heartContainers, null);
  },

  "a flag the game has no entry for: not known; turning the mod off takes its count away": async (game, assert) => {
    maps(game);
    for (let i = 0; i < 3; i++)
      game.checkPlace(idOf(i));
    game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12 });
    await game.frames(400);
    assert.equal(game.stats.heartContainers, null, "five flags with no entry: the count is not known");
    for (let i = 3; i < DUNGEONS.length; i++)
      game.checkPlace(idOf(i));
    await game.frames(150);
    assert.equal(game.stats.heartContainers, 8);
    await game.turnOff();
    assert.equal(game.stats.heartContainers, null, "off: no count");
  },

  "large map files are read within the CPU budget, over several frames": async (game, assert) => {
    // (each map 60,000 actors, the container last: read in one continuation, as it was before, the actors ran
    // past the callback's 5 ms and faulted, as the game's own maps did)
    DUNGEONS.forEach((dungeon, i) => game.romfs.add(path(dungeon), bigMapFile(CONTAINER_GYAML, idOf(i), 60_000)));
    for (let i = 0; i < DUNGEONS.length; i++)
      game.checkPlace(idOf(i));
    game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12 });
    await game.frames(2_000);
    assert.deepEqual(game.faults.map((f) => f.message), [], "no fault");
    assert.ok(game.logs.some((l) => l.text.includes("8 of 8 found in the RomFS")), "every container found");
    assert.equal(game.stats.heartContainers, 8);
  },
} satisfies Tests;
