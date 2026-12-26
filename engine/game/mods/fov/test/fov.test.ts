// Field of view's tests, on the fake game (Longshot.exe mod test game/mods/fov; cargo test -p modtool runs them too):
// its row and its line in longshot_options.ini, the factor each value asks for as the native mod had it, and the angle
// the fake game's lens draws with it. The lens itself is game_core::camera::lens's test.

import type { Tests } from "claysong/testing";
import { fovScale } from "../src/fov.ts";

/** The angle the fake game draws, in degrees: the game's lens is an f32 in radians, so within a thousandth. */
const near = (a: number | null | undefined, b: number) => a != null && Math.abs(a - b) < 1e-3;

export default {
  "the row is the menu's, with its key, kept in the options file": async (game, assert) => {
    await game.frames(1);
    const row = game.menuRow("field_of_view");
    assert.ok(row, "the row in the Insert menu");
    assert.deepEqual([row!.tab, row!.order], ["gameplay", 310]);
    assert.ok(row!.presetExempt, "the quality presets leave it alone");
    game.setSetting("field_of_view", 120);
    await game.frames(1);
    assert.equal(game.optionsLine("field_of_view"), "120", "kept as field_of_view= in longshot_options.ini");
  },

  "each value's factor is the native mod's": async (_game, assert) => {
    assert.deepEqual([50, 75, 100, 120, 150].map(fovScale), [0.5, 0.75, 1, 1.2, 1.5]);
    assert.deepEqual([49, 151, 0, -100, 102.5, NaN].map(fovScale), [1, 1, 1, 1, 1, 1], "outside the slider: the game's");
  },

  "the gameplay angle is the game's times the setting": async (game, assert) => {
    game.camera.set({ position: { x: 0, y: 2, z: 5 }, target: { x: 0, y: 2, z: 0 }, fov: 50 });
    await game.frames(2);
    assert.ok(near(game.camera.view?.fov, 50), "100%: the game's own angle");
    game.setSetting("field_of_view", 150);
    await game.frames(2);
    assert.ok(near(game.camera.view?.fov, 75), "150%: half as wide again");
    game.setSetting("field_of_view", 50);
    await game.frames(2);
    assert.ok(near(game.camera.view?.fov, 25), "25 degrees");
    game.camera.set({ fov: 120 });
    await game.frames(2);
    assert.ok(near(game.camera.view?.fov, 60), "60 degrees");
    game.setSetting("field_of_view", 150);
    await game.frames(2);
    assert.ok(near(game.camera.view?.fov, 140), "held to 140 degrees");
    assert.equal(game.camera.view?.overridden, false, "a scale is no override");
  },
} satisfies Tests;
