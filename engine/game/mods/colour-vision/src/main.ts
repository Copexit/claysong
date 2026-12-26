// Colour vision, a system mod: the picture recoloured for red-green or blue-yellow colour vision deficiency (ported
// from gpu/vk/menu/colour_vision.cpp). TypeScript, through the public API alone: an output effect of claysong/gfx
// (docs/modding/gfx.md#output-effects) and one setting.
//
// One pass, effects/correct.glsl (compiled beside it by `Longshot.exe mod shaders`), at present after the CRT filter
// (its order -10) and before Claysong's overlays. It takes nits (`hdr: true`): on the SDR picture it decodes the
// display's colours to light, corrects them in Rec. 709 and encodes them again; while the game presents HDR it corrects
// the light in nits (Rec. 2020) before PQ, as the renderer's HDR pass did, Native HDR included. Its param `mode` is the
// row's (1 Protan, 2 Deutan, 3 Tritan), set in place when the row changes; Off holds no effect.
//
// Its setting keeps the Insert menu's key, colour_vision ("store": "options": players' longshot_options.ini reads the
// same; its "place" puts the row where it was). The renderer reads the same row for the Insert menu's own palette
// (menu_colour_vision_mode), which is drawn after every output effect, while this mod's effect runs. Turning the mod
// off takes the effect away, as any mod's.

import type { Effect } from "claysong";
import gfx from "claysong/gfx";
import log from "claysong/log";
import settings, { changed } from "claysong/settings";
import { modeOf, options } from "./correct.ts";

let effect: Effect | null = null;
let mode: number | null = null;

function update() {
  const want = modeOf(settings.get("colour_vision"));
  if (want === mode)
    return;
  if (effect && want !== null) {
    // (a mode is a param: the same effect, from the next frame)
    effect.set({ mode: want });
    mode = want;
    return;
  }
  effect?.release();
  effect = null;
  mode = null;
  if (want !== null) {
    effect = gfx.outputEffect(options(want));
    mode = want;
  }
}

update();
changed.on("colour_vision", () => {
  try {
    update();
  } catch (e) {
    // (a refused effect leaves the picture as it is; the next change tries again)
    log.warn(`the colour vision correction could not be made: ${e instanceof Error ? e.message : String(e)}`);
  }
});
