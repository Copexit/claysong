// Area names' tests, on the fake game (Longshot.exe mod test game/mods/area-names; cargo test -p modtool runs them
// too): the names (the Rust mod's table and rules, case for case), when the banner shows, fades and goes (through the
// game's state; the fade is UI's, read at the fake game's frames' time), what it draws, and its row and its line in
// longshot_options.ini.

import type { FakeGame, Tests, UiTreeNode } from "claysong/testing";
import { areaName, NAMES, nameHash } from "../src/places.ts";

/** Seconds the banner is shown whole (its mount's for), then faded out over (its style's exit). */
const SHOWN_S = 3, FADE_S = 1;

/** The HUD roots shown (UI's). */
const huds = (game: FakeGame) => game.ui.tree().filter((r) => r.surface === "hud" && !r.closed);

/** The banner's text, or null while none is shown. */
function bannerText(game: FakeGame): string | null {
  const [hud] = huds(game);
  return hud ? game.ui.text(hud.node) : null;
}

async function seconds(game: FakeGame, s: number) {
  await game.frames(Math.round(s * 60));
}

/** The banner's box (its root), to read its look while it shows and while it leaves. */
function bannerBox(game: FakeGame): UiTreeNode {
  const [hud] = huds(game);
  return { ...hud.node, mod: hud.mod };
}

export default {
  "names by the table and its suffixes": async (_game, assert) => {
    assert.equal(areaName("SacredForestMeadow_Child"), "Sacred Forest Meadow");
    assert.equal(areaName("WaterTemple_Adult"), "Water Temple");
    assert.equal(areaName("Market_Adult"), "Market Ruins", "named by the age");
    assert.equal(areaName("ShadowTemple_Adult_Alternative"), "Shadow Temple");
    assert.equal(areaName("ForestTemple_MQ"), "Forest Temple (Master Quest)");
    assert.equal(areaName("BigOctoStage"), "Fighting Big Octo");
    assert.equal(areaName("HountedWasteland"), "Haunted Wasteland", "the game's spelling");
    assert.equal(areaName(""), null);
  },

  "a map named by its hash is the game's hash of its name": async (_game, assert) => {
    // (MurmurHash3 x86-32, seed 0: the game's, as game_core::flags::hash; each length of tail)
    assert.equal(nameHash("Item_Hammer"), 0x12fbfee8);
    assert.deepEqual(["a", "ab", "abc", "abcd", "abcde"].map(nameHash), [0x3c2569b2, 0x9bbfd75f, 0xb3dd93fa, 0x43ed676a, 0xe89b9af6]);
    assert.ok(NAMES.some(([k]) => typeof k === "number"), "some maps are by hash");
  },

  "a map not in the table is spelt out": async (_game, assert) => {
    assert.equal(areaName("SomeNewPlace_Child"), "Some New Place");
    assert.equal(areaName("Test_Map"), "Test Map");
    assert.equal(areaName("Odd__Name_"), "Odd Name");
    assert.equal(areaName("_MQ"), " MQ", "a suffix alone is no suffix (its space kept)");
    assert.equal(areaName("A".repeat(100) + "_MQ"), "A".repeat(95), "95 bytes looked at");
  },

  "off by default: nothing on the HUD": async (game, assert) => {
    game.enterMap("SpiritTemple");
    await game.frames(3);
    assert.equal(huds(game).length, 0);
  },

  "on, entering an area shows its name at the top centre, then it fades and goes": async (game, assert) => {
    game.setSetting("area_name_banner", true);
    await game.frames(1);
    assert.equal(game.optionsLine("area_name_banner"), "1", "kept as area_name_banner= in longshot_options.ini");
    game.enterMap("SacredForestMeadow_Child");
    await game.frames(2);
    assert.equal(bannerText(game), "Sacred Forest Meadow");
    const [hud] = huds(game);
    // (at the top centre, 40 virtual px down: the HUD root's region, anchor and margin)
    const box = game.ui.layout({ ...hud.node, mod: hud.mod });
    assert.ok(Math.abs(box.x + box.width / 2 - 960) < 1 && box.y === 40, JSON.stringify(box));
    assert.ok(box.width >= 320 && box.width <= 1200, "as wide as the name, within its bounds");
    const box0 = bannerBox(game);
    await seconds(game, SHOWN_S - 0.5);
    assert.equal(game.ui.look(box0).opacity, 1, "whole for 3 s");
    await seconds(game, 1);
    // (its time ran out at 3 s: gone from the mod's tree, its exit fading it out over 1 s)
    assert.equal(bannerText(game), null, "unmounted");
    const half = game.ui.look(box0);
    assert.ok(half.leaving && Math.abs(half.opacity - 0.5) < 0.05, JSON.stringify(half));
    await seconds(game, FADE_S);
    assert.throws(() => game.ui.look(box0), undefined, "gone");
    game.enterMap("LostWood_Child");
    await game.frames(2);
    assert.equal(bannerText(game), "DeepWoods");
  },

  "the fade runs on the game's time: a long frame ends it": async (game, assert) => {
    game.setSetting("area_name_banner", true);
    game.enterMap("SpiritTemple");
    await game.frames(2);
    const box0 = bannerBox(game);
    await game.frames(1, { dt: SHOWN_S + FADE_S * 0.25 });
    assert.ok(Math.abs(game.ui.look(box0).opacity - 0.75) < 0.05, "a quarter of the fade");
    await game.frames(1, { dt: FADE_S });
    assert.throws(() => game.ui.look(box0));
  },

  "a load screen takes it down, the same map after it shows nothing, the title screen forgets it": async (game, assert) => {
    game.setSetting("area_name_banner", true);
    game.enterMap("SpiritTemple");
    await game.frames(2);
    assert.equal(bannerText(game), "Spirit Temple");
    game.setState({ mode: "loading" });
    await game.frames(2);
    assert.equal(bannerText(game), null);
    game.enterMap("SpiritTemple");
    await game.frames(2);
    assert.equal(bannerText(game), null, "the same map after the load");
    game.toTitle();
    await game.frames(1);
    game.enterMap("SpiritTemple");
    await game.frames(2);
    assert.equal(bannerText(game), "Spirit Temple");
  },

  "a player's area_name_banner=1 line turns it on; the setting off takes one down": async (game, assert) => {
    game.setOptionsLine("area_name_banner", "1");
    game.enterMap("IceCavern");
    await game.frames(2);
    assert.equal(bannerText(game), "Ice Cavern");
    game.setSetting("area_name_banner", false);
    await game.frames(2);
    assert.equal(bannerText(game), null);
  },

  "its row is where the menu had it": async (game, assert) => {
    await game.frames(1);
    const row = game.menuRow("area_name_banner");
    assert.ok(row);
    assert.deepEqual([row!.tab, row!.order, row!.before], ["gameplay", 510, "bug_report"]);
    assert.ok(row!.presetExempt);
  },
  "turned off, its banner goes": async (game, assert) => {
    game.setSetting("area_name_banner", true);
    game.enterMap("SpiritTemple");
    await game.frames(2);
    assert.equal(bannerText(game), "Spirit Temple");
    await game.turnOff();
    await game.frames(1);
    assert.equal(huds(game).length, 0);
  },
} satisfies Tests;
