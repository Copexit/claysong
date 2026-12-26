// The CRT filter's tests, on the fake game (Longshot.exe mod test game/mods/crt; cargo test -p modtool runs them too):
// the output effect it makes for each filter and raster, what the Rust mod it replaced made (the same passes, formats,
// inputs and params), its rows in the Insert menu and their lines in longshot_options.ini, and the hints while the
// game presents its own HDR. The pixels are tests/test_output_fx_parity.py's (the same shaders on a Vulkan device).

import type { FakeGame, Tests } from "claysong/testing";
import { BYPASSED_HINTS, FILTERS, ORDER, RASTER_LINES, options, wanted } from "../src/crt.ts";

/** Each filter's second pass, as the Rust mod made it: its shader and how it samples the raster. */
const SHADERS: [number, string, "nearest" | "linear"][] = [
  [1, "effects/lottes.glsl", "nearest"],
  [2, "effects/lottes.glsl", "nearest"],
  [3, "effects/hyllian.glsl", "nearest"],
  [4, "effects/zfast.glsl", "linear"],
];

const effects = (game: FakeGame) => game.gfx.effects.filter((e) => e.at === "output");

export default {
  "off by default: no effect, no pass": async (game, assert) => {
    await game.frames(2);
    assert.equal(effects(game).length, 0);
  },

  "the rows are where the menu had them, with their keys, kept in the options file": async (game, assert) => {
    await game.frames(1);
    const filter = game.menuRow("crt_filter");
    const lines = game.menuRow("crt_lines");
    assert.ok(filter && lines, "both rows in the Insert menu");
    assert.deepEqual([filter!.tab, filter!.section, filter!.after, filter!.order], ["graphics", "screen",
      "fullscreen_monitor", 30]);
    assert.deepEqual([lines!.tab, lines!.section, lines!.after, lines!.order], ["graphics", "screen",
      "fullscreen_monitor", 40]);
    assert.ok(filter!.presetExempt && lines!.presetExempt, "the quality presets leave them alone");
    assert.equal(lines!.shown, false, "CRT lines only with a filter on");
    assert.equal(filter!.hints.length, FILTERS.length);
    game.setSetting("crt_filter", 2);
    await game.frames(1);
    assert.equal(game.optionsLine("crt_filter"), "2", "kept as crt_filter= in longshot_options.ini");
    assert.equal(game.menuRow("crt_lines")!.shown, true);
  },

  "a player's crt_filter= and crt_lines= lines are its settings": async (game, assert) => {
    game.setOptionsLine("crt_filter", "3").setOptionsLine("crt_lines", "2");
    await game.frames(1);
    const [e] = effects(game);
    assert.ok(e, "the filter on, from the file");
    assert.equal((e.passes ?? [])[1].shader, "effects/hyllian.glsl");
    assert.deepEqual((e.passes ?? [])[0].size, { lines: 720, maxScale: 0.5 });
  },

  "each filter is the raster, then its shader, as the Rust mod made them": async (game, assert) => {
    await game.frames(1);
    for (const [filter, shader, sampled] of SHADERS) {
      for (let lines = 0; lines < RASTER_LINES.length; lines++) {
        game.setSetting("crt_filter", filter).setSetting("crt_lines", lines);
        await game.frames(1);
        const all = effects(game);
        assert.equal(all.length, 1, "one effect at a time");
        const [e] = all;
        assert.equal(e.hdr ?? false, false, "the SDR picture only: bypassed while the game presents its own HDR");
        assert.equal(e.order, ORDER);
        const [raster, out] = e.passes ?? [];
        assert.equal(raster.shader, "effects/downsample.glsl");
        assert.deepEqual(raster.size, { lines: RASTER_LINES[lines], maxScale: 0.5 }, "half the output's height at most");
        assert.equal(raster.format, "rgba8", "the raster kept as the renderer kept it");
        assert.deepEqual(raster.inputs, [{ from: "picture", filter: "linear", edge: "clamp" }]);
        assert.deepEqual(raster.fills, ["OutputSize"]);
        assert.equal(out.shader, shader);
        assert.equal(out.size, null, "the output's own");
        assert.deepEqual(out.inputs, [{ from: "previous", filter: sampled, edge: "black" }]);
        assert.deepEqual(out.params.style, [filter], "the Lottes shader's flat or curved profile");
        assert.deepEqual(out.fills, ["SourceSize", "OutputSize"]);
      }
    }
    game.setSetting("crt_filter", 0);
    await game.frames(1);
    assert.equal(effects(game).length, 0, "Off takes it away");
  },

  "the same lines again make no new effect": async (game, assert) => {
    game.setSetting("crt_filter", 1);
    await game.frames(1);
    const first = effects(game)[0].id;
    game.setSetting("crt_lines", 0);
    await game.frames(1);
    assert.equal(effects(game)[0].id, first);
    game.setSetting("crt_lines", 1);
    await game.frames(1);
    assert.notEqual(effects(game)[0].id, first, "a new raster: a new effect");
  },

  "while the game presents its own HDR the filter row says it is bypassed": async (game, assert) => {
    game.setSetting("crt_filter", 1);
    await game.frames(1);
    assert.equal(game.menuRow("crt_filter")!.hints[1], "Timothy Lottes' crt-lottes: flat aperture grille, a PVM-style look, not a calibrated Sony model.");
    game.gfx.setRenderer({ nativeHdr: true });
    await game.frames(2);
    assert.deepEqual(game.menuRow("crt_filter")!.hints, BYPASSED_HINTS);
    game.gfx.setRenderer({ hdr: false, nativeHdr: false });
    await game.frames(2);
    assert.equal(game.menuRow("crt_filter")!.hints[4], "Greg Hogan's zfast CRT: softer scanlines and a monochrome aperture mask.");
  },

  "with the filter Off nothing is read a frame, and a bypass said goes with the effect": async (game, assert) => {
    game.setSetting("crt_filter", 1);
    game.gfx.setRenderer({ nativeHdr: true });
    await game.frames(2);
    assert.deepEqual(game.menuRow("crt_filter")!.hints, BYPASSED_HINTS);
    game.setSetting("crt_filter", 0);
    await game.frames(2);
    assert.notDeepEqual(game.menuRow("crt_filter")!.hints, BYPASSED_HINTS, "Off: no effect, nothing bypassed");
  },

  "turned off, its effect goes": async (game, assert) => {
    game.setSetting("crt_filter", 4);
    await game.frames(1);
    assert.equal(effects(game).length, 1);
    await game.turnOff();
    await game.frames(1);
    assert.equal(effects(game).length, 0);
  },

  "what the rows ask for, out of range too": async (_game, assert) => {
    assert.equal(wanted(0, 2), null);
    assert.equal(wanted(5, 0), null, "past the last filter: Off");
    assert.equal(wanted(-1, 0), null);
    assert.deepEqual(wanted(1, 0), { filter: 1, lines: 0 });
    assert.deepEqual(wanted(3, 9), { filter: 3, lines: 0 }, "past the last raster: 240");
    assert.deepEqual((options(1, 7).passes[0] as { size: unknown }).size, { lines: 240, maxScale: 0.5 });
    assert.equal(BYPASSED_HINTS.length, FILTERS.length);
  },
} satisfies Tests;
