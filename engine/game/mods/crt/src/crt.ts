// The CRT filter's rows and its output effect, as data: what main.ts makes of the settings (and its tests check).

import type { OutputEffectOptions } from "claysong/gfx";

/** The filters, as the row shows them (0 Off). */
export const FILTERS = ["Off", "Lottes aperture grille", "Lottes consumer TV", "Hyllian Fast", "zfast CRT"];
/** The raster's lines, by the CRT lines row's value. */
export const RASTER_LINES = [240, 480, 720];
/** Its place among the output effects: before Colour vision's (10), which recolours what the CRT made. */
export const ORDER = -10;

const BYPASSED =
  "Bypassed: the game is presenting Native HDR (PQ). The saved CRT choice is kept; SDR and Expanded HDR can use it.";
/** The filter row's hints while the game presents its own HDR: the filter is bypassed (Off's own line kept). */
export const BYPASSED_HINTS = ["Off: no extra CRT passes or image allocations.", BYPASSED, BYPASSED, BYPASSED, BYPASSED];

/** What the rows ask for: the filter (1 to 4) and the lines (0 to 2), null with the filter Off. A lines value outside
 *  the row's range reads as its first. */
export function wanted(filter: number, lines: number): { filter: number; lines: number } | null {
  if (!Number.isInteger(filter) || filter < 1 || filter >= FILTERS.length)
    return null;
  return { filter, lines: Number.isInteger(lines) && lines >= 0 && lines < RASTER_LINES.length ? lines : 0 };
}

/** The output effect for a filter and its lines: the raster, then the filter, as the renderer's CRT pass drew them
 *  (style: the filter row's value, which the Lottes shader reads as its flat or curved profile). */
export function options(filter: number, lines: number): OutputEffectOptions {
  const [shader, sampled] = filter <= 2 ? ["effects/lottes.glsl", "nearest"] as const
    : filter === 3 ? ["effects/hyllian.glsl", "nearest"] as const : ["effects/zfast.glsl", "linear"] as const;
  return {
    passes: [
      { shader: "effects/downsample.glsl", size: { lines: RASTER_LINES[lines] ?? RASTER_LINES[0], maxScale: 0.5 },
        format: "rgba8" },
      { shader, inputs: [{ filter: sampled, edge: "black" }], params: { style: filter } },
    ],
    order: ORDER,
  };
}
