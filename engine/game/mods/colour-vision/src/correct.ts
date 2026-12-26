// Colour vision's row and its output effect, as data: what main.ts makes of the setting (and its tests check).

import type { OutputEffectOptions } from "claysong/gfx";

/** The modes, as the row shows them (0 Off). */
export const MODES = ["Off", "Protan (red-green)", "Deutan (red-green)", "Tritan (blue-yellow)"];
/** Its place among the output effects: after the CRT filter's (-10), recolouring what was made. */
export const ORDER = 10;

/** The mode for the row's value (1 Protan, 2 Deutan, 3 Tritan), null for Off and for a value outside the row's range
 *  (which the renderer read as Off). */
export function modeOf(value: number): number | null {
  return Number.isInteger(value) && value >= 1 && value < MODES.length ? value : null;
}

/** The output effect for a mode: one pass in nits while the game presents HDR (Native included), in full floats: the
 *  correction takes small differences of large nits, which half floats lose in dark channels. */
export function options(mode: number): OutputEffectOptions {
  return {
    passes: [{ shader: "effects/correct.glsl", params: { mode } }],
    hdr: true,
    nitsFormat: "rgba32f",
    order: ORDER,
  };
}
