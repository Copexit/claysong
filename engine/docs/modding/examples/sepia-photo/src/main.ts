// Sepia Photo: press F7 to turn the picture into an old brown print (with a soft dark edge), and again to turn it back.
// A screen effect of claysong/gfx (docs/modding/gfx.md): effects/sepia.glsl, compiled by the game when the effect is made,
// run by the renderer over the upscaled picture, before the game draws its HUD. Its strength
// and its vignette are the mod's settings, changed while it is on with set(). Together with Photo Mode (its own mod), it
// is a photo mode's look; alone, a look for the whole game.

import type { Effect } from "claysong";
import gfx from "claysong/gfx";
import { action } from "claysong/input";
import log from "claysong/log";
import settings, { changed } from "claysong/settings";

const TINT = [1.07, 0.74, 0.43];   // (an old print's brown at full brightness)
const sepia = action("sepia");
let effect: Effect | null = null;

const params = () => ({ amount: settings.get("amount") / 100, vignette: settings.get("vignette") / 100 });

sepia.pressed.on(() => {
  if (effect) {
    effect.release();
    effect = null;
    log.info("sepia: off");
    return;
  }
  effect = gfx.effect({ shader: "effects/sepia.glsl", at: "afterUpscale", params: { ...params(), tint: TINT } });
  log.info("sepia: on");
});

changed.on(() => effect?.set(params()));
