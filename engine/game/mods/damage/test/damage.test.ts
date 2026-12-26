// Damage taken's tests, on the fake game (Longshot.exe mod test game/mods/damage; cargo test -p modtool runs them
// too): its row and its options line, each choice's scale as the native mod had it, and the hits Hero takes through
// its rule, after another mod's, while the Cheats mod's Enable cheats is on. The rule's arithmetic at both of the game's
// writes is game_core::rules' test.

import type { Tests } from "claysong/testing";
import { damageScale } from "../src/damage.ts";

export default {
  "the row is the menu's, with its key, kept in the options file": async (game, assert) => {
    await game.frames(1);
    const row = game.menuRow("damage_taken");
    assert.ok(row, "the row in the Insert menu");
    assert.deepEqual([row!.tab, row!.after], ["cheats", "heart_protection"]);
    assert.ok(row!.presetExempt, "the quality presets leave it alone");
    game.setSetting("damage_taken", 2);
    await game.frames(1);
    assert.equal(game.optionsLine("damage_taken"), "2", "kept as damage_taken= in longshot_options.ini");
  },

  "each choice's scale is the native mod's": async (_game, assert) => {
    assert.deepEqual([0, 1, 2, 3, 4, -1].map((c) => damageScale(c, true)), [0.5, 1, 2, 4, 1, 1]);
    assert.deepEqual([0, 2, 3].map((c) => damageScale(c, false)), [1, 1, 1], "Enable cheats off: Normal");
  },

  "Hero takes the scaled hit while Enable cheats is on": async (game, assert) => {
    const cheats = game.systemMod("cheats");
    game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12 });
    game.setSetting("damage_taken", 0);
    await game.frames(2);
    assert.deepEqual(game.damage({ hit: 4 }), { life: 8, hit: 4 }, "Enable cheats off: the game's damage");
    cheats.setSetting("debug_tools", true);
    await game.frames(2);
    assert.deepEqual(game.damage({ hit: 1 }), { life: 7, hit: 1 }, "Half rounds up: a quarter still hurts");
    assert.deepEqual(game.damage({ hit: 4 }), { life: 5, hit: 2 });
    game.setSetting("damage_taken", 3);
    await game.frames(2);
    assert.deepEqual(game.damage({ hit: 1 }), { life: 1, hit: 4 }, "Quadruple");
    assert.deepEqual(game.damage({ hit: 4 }), { life: 0, hit: 1 }, "never below 0");
  },
} satisfies Tests;
