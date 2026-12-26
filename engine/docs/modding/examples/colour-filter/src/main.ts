// Colour Filter: a grade of the whole screen with no LUT (exposure, contrast, saturation, a tint), a look (sepia or
// black and white) and a vignette, each a setting in the mod's page of the Mods tab. An output effect of claysong/gfx
// (docs/modding/gfx.md#output-effects): one pass, effects/grade.glsl, over the finished picture at present, HUD
// included. `hdr: true`: while the game presents HDR its pass sees nits, so it still runs there. A setting changed
// sets the params of the effect there is (`set`); nothing is made again.

import gfx from "claysong/gfx";
import settings, { changed } from "claysong/settings";

/** `"#rrggbb"` as three numbers 0 to 1. */
export const rgb = (hex: string): number[] =>
  [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255);

/** The shader's params from the settings. */
export const params = () => ({
  exposure: settings.get("exposure"),
  contrast: settings.get("contrast") / 100,
  saturation: settings.get("saturation") / 100,
  look: settings.get("look"),
  lookAmount: settings.get("lookAmount") / 100,
  vignette: settings.get("vignette") / 100,
  tint: rgb(settings.get("tint")),
});

const effect = gfx.outputEffect({ passes: [{ shader: "effects/grade.glsl", params: params() }], hdr: true });
// (a live before/after: the picture as it is left of the line, filtered right of it; null, off)
const split = () => effect.setSplit(settings.get("compare") ? settings.get("compare") / 100 : null);
split();

changed.on(({ id }) => (id === "compare" ? split() : effect.set(params())));
