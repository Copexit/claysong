// Skip title screen's tests on the fake game (Longshot.exe mod test game/mods/skip-title; cargo test -p modtool runs
// them too): its rows and their lines in longshot_options.ini, the skip asked for only with the row on, the row
// turned off when there is no save, and Skip opening turned on and off while the game runs. The skip itself (the
// title graph and the pick) is the engine's: game/crates/api/src/title_skip.rs and its tests.

import type { Tests } from "claysong/testing";
import { KEY, OPENING_EVENTS } from "../src/skip.ts";

export default {
  "the rows are the menu's, with their keys, kept in the options file": async (game, assert) => {
    await game.frames(1);
    const skip = game.menuRow("skip_title_screen");
    const opening = game.menuRow("skip_opening");
    assert.ok(skip && opening, "both rows in the Insert menu");
    assert.deepEqual([skip!.tab, skip!.order], ["gameplay", 340]);
    assert.deepEqual([opening!.tab, opening!.order], ["gameplay", 600]);
    assert.ok(skip!.presetExempt && opening!.presetExempt, "the quality presets leave them alone");
    game.setSetting("skip_opening", true);
    await game.frames(1);
    assert.equal(game.optionsLine("skip_opening"), "1", "kept as skip_opening= in longshot_options.ini");
    assert.deepEqual([...OPENING_EVENTS], ["Opening_Introduction", "#b1c5fc82"]);
  },

  "with the row on and no save, the title stays and the row turns itself off": async (game, assert) => {
    game.setSetting(KEY, true); // (before the first frame: the row as the game starts)
    await game.frames(3);
    assert.deepEqual(game.faults, [], "no fault");
    assert.ok(game.logs.some((l) => l.text.includes("Skip title screen is turned off")),
      game.logs.map((l) => l.text).join("\n"));
    assert.equal(game.optionsLine(KEY), "0", "the row is off for the next start");
  },

  "with the row off at the start, no skip is asked for": async (game, assert) => {
    await game.frames(5);
    assert.ok(!game.logs.some((l) => l.text.startsWith("skip title: ")), game.logs.map((l) => l.text).join("\n"));
    assert.equal(game.input.presses.length, 0, "no press");
  },

  "Skip opening on and off while the game runs faults nothing": async (game, assert) => {
    game.setSetting("skip_opening", true);
    await game.frames(2);
    game.setSetting("skip_opening", false);
    await game.frames(2);
    game.setSetting("skip_opening", true);
    await game.frames(2);
    assert.ok(!game.logs.some((l) => l.level === "error"), game.logs.map((l) => l.text).join("\n"));
  },
} satisfies Tests;
