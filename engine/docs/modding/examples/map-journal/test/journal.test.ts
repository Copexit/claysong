// Map Journal's tests, against the fake game: a map load is the state the test sets (setState({ mode: "loading" }),
// then enterMap), a save is saveGame, a flag's change is setFlag, and a text shown is showText (allowTextShown first,
// as the game cannot run textShown yet).

import type { FakeGame, Tests } from "claysong/testing";

const LIFE = "PlayerStatus.Life";
const RUPEES = "PlayerStatus.CurrentRupee";

const info = (game: FakeGame) => game.logs.filter((l) => l.level === "info").map((l) => l.text);
const flags = (game: FakeGame) => game.setFlag(LIFE, 12).setFlag(RUPEES, 10);

export default {
  "a map entered through a load: the map left, and the load's time": async (game, assert) => {
    flags(game).enterMap("ExampleField");
    await game.frames(2);
    game.setState({ mode: "loading" });
    await game.frames(30, { dt: 0.1 });
    game.enterMap("ExampleVillage");
    await game.frames(1);
    assert.deepEqual(info(game), ["entered ExampleVillage from ExampleField (2.9 s)"]);   // (29 frames of 0.1 s, then one of 1/60)
  },

  "the map at the start is not told; a change with no load seen is": async (game, assert) => {
    flags(game).enterMap("ExampleField");
    await game.frames(3);
    assert.deepEqual(info(game), []);
    game.enterMap("ExampleCave");
    await game.frames(1);
    assert.deepEqual(info(game), ["entered ExampleCave from ExampleField (0.0 s)"]);
  },

  "from the title screen there is no map left": async (game, assert) => {
    flags(game);
    await game.frames(1);
    game.setState({ mode: "loading" });
    await game.frames(1);
    game.enterMap("ExampleField");
    await game.frames(1);
    assert.match(info(game)[0], /^entered ExampleField \(/);
  },

  "a save names the maps entered since the last one": async (game, assert) => {
    flags(game).enterMap("ExampleField");
    await game.frames(1);
    game.enterMap("ExampleVillage");
    await game.frames(1);
    game.enterMap("ExampleCave");
    await game.frames(1);
    game.saveGame(0);
    await game.frames(1);
    game.saveGame(0);
    await game.frames(1);
    assert.deepEqual(info(game).slice(2), ["saved: 2 maps since the last save: ExampleVillage, ExampleCave",
      "saved: 0 maps since the last save"]);
  },

  "the flags it names, told on a change: a heart lost at once, 50 rupees gained": async (game, assert) => {
    flags(game).enterMap("ExampleField");
    await game.frames(1);
    game.setFlag(LIFE, 11);   // (a quarter heart: no line)
    await game.frames(1);
    game.setFlag(LIFE, 3).setFlag(RUPEES, 60);
    await game.frames(1);
    game.setFlag(LIFE, 2).setFlag(LIFE, 12);   // (2, then 12, in one frame: only 12 is read, a gain)
    await game.frames(1);
    assert.deepEqual(info(game), ["ouch: 8 quarter hearts at once", "rich: +50 rupees"]);
  },

  "a flag this build lacks is said once, and the other still watched": async (game, assert) => {
    game.setFlag(LIFE, 12);   // (no rupees flag in this fake build's list)
    game.enterMap("ExampleField");
    await game.frames(1);
    assert.deepEqual(game.logs.filter((l) => l.level === "warn").map((l) => l.text),
      ["map-journal: this build has no flag PlayerStatus.CurrentRupee"]);
    game.setFlag(LIFE, 4);
    await game.frames(1);
    assert.deepEqual(info(game), ["ouch: 8 quarter hearts at once"]);
  },

  "the game's pause menu: a line when it opens, and how long it was open": async (game, assert) => {
    flags(game).enterMap("ExampleField");
    await game.frames(1);
    game.setGamePaused(true);
    await game.frames(20, { dt: 0.1 });
    game.setGamePaused(false);
    await game.frames(1);
    assert.deepEqual(info(game), ["paused (the game's menu)", "running again after 1.9 s"]);   // (19 frames of 0.1 s after the one it was told at, then one of 1/60)
  },

  "a pause under way when the mod starts is not told": async (game, assert) => {
    flags(game).enterMap("ExampleField").setGamePaused(true);
    await game.frames(3);
    game.setGamePaused(false);
    await game.frames(1);
    assert.deepEqual(info(game), []);
  },

  "textShown: not in this build, so the texts are the game's": async (game, assert) => {
    flags(game).grant("state.write");
    assert.equal(game.hasFeature("game.textShown"), false);
    game.showText("Hello  there.");
    await game.frames(1);
    assert.deepEqual(game.texts.map((t) => t.shown), ["Hello  there."]);
  },

  "textShown where the build has it and state.write is granted: spaces made one": async (game, assert) => {
    flags(game).grant("state.write").allowTextShown();
    // (the game's texts are watched from the mod's first frame, once its filter is there: a text opened before is the
    // game's own)
    await game.frames(1);
    game.showText("Hello  there.   Again.");
    await game.frames(1);
    assert.deepEqual(game.texts.map((t) => t.shown), ["Hello there. Again."]);
  },

  "textShown without state.write: not asked for, the texts the game's": async (game, assert) => {
    flags(game).allowTextShown();
    game.showText("Hello  there.");
    await game.frames(1);
    assert.deepEqual(game.texts.map((t) => t.shown), ["Hello  there."]);
    assert.deepEqual(game.faults, []);
  },
} satisfies Tests;
