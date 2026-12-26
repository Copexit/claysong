// Scanlines: the finished picture shown as a low raster of lines, over the game's HUD, at present. An output effect of
// claysong/gfx (docs/modding/gfx.md#output-effects): two passes, effects/raster.glsl down to 240 or 480 lines (an image
// of the mod's size, capped at half the output's height so a small window keeps two pixels a line) and
// effects/lines.glsl at the output's size, which samples that image nearest with a black edge, and the picture itself.
// `hdr: true`: while the game presents HDR its passes see nits, so it still runs there.

import type { Effect } from "claysong";
import gfx from "claysong/gfx";
import settings, { changed } from "claysong/settings";

const LINES = [240, 480];
let effect: Effect | null = null;

const make = () => {
  effect?.release();
  effect = gfx.outputEffect({
    passes: [
      { shader: "effects/raster.glsl", size: { lines: LINES[settings.get("lines")] ?? 240, maxScale: 0.5 } },
      {
        shader: "effects/lines.glsl",
        inputs: [{ filter: "nearest", edge: "black" }, { from: "picture" }],
        params: { strength: settings.get("strength") / 100 },
      },
    ],
    hdr: true,
  });
  split();
};
// (a live before/after: the picture as it is left of the line, with the lines right of it; null, off)
const split = () => effect?.setSplit(settings.get("compare") ? settings.get("compare") / 100 : null);

make();
// (the lines are the first pass's image's size: a new effect; the strength a param of the one there is)
changed.on(({ id }) =>
  id === "lines" ? make() : id === "compare" ? split() : effect?.set({ strength: settings.get("strength") / 100 }));
