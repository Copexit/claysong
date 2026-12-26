// CRT filter, a system mod: the finished picture, the game's HUD included, shown through one of four CRT filters
// (ported from gpu/vk/menu/crt.cpp, #1633; the player's guide: docs/user/graphics-and-controls.md). TypeScript, through
// the public API alone: an output effect of claysong/gfx (docs/modding/gfx.md#output-effects) and two settings.
//
// The effect is two passes over the picture at present, after the window's scaling, frame generation and the HUD,
// before Claysong's overlays. effects/downsample.glsl reduces the picture into a virtual raster of the mod's size (240,
// 480 or 720 lines, at most half the output's height, as wide as its aspect makes them; RGBA8, an area-weighted box), and
// the filter's shader (effects/lottes.glsl, hyllian.glsl, zfast.glsl, the pinned libretro sources' adapters:
// third_party/crt_shaders) draws the output from it, sampled nearest (zfast: linear) with an opaque-black edge. The
// shaders are compiled beside them by `Longshot.exe mod shaders`.
//
// Its two settings keep the Insert menu's keys, crt_filter and crt_lines: "store": "options" keeps them in
// longshot_options.ini, so players' files read the same, and their "place" puts their rows where they were. With the
// filter Off it holds no effect, so the renderer makes no pass nor image (the row's own promise). The effect takes only
// the SDR picture (no `hdr`): with Expanded HDR it runs before the expansion, and while the game presents its own HDR the
// renderer bypasses it; while it holds an effect the mod reads that from gfx.renderer() each frame and says so in the filter row's hints
// (settings.setHints). Turning the mod off takes the effect away, as any mod's.

import type { Effect } from "claysong";
import { frame } from "claysong/game";
import gfx from "claysong/gfx";
import log from "claysong/log";
import settings, { changed } from "claysong/settings";
import { BYPASSED_HINTS, options, wanted } from "./crt.ts";

let effect: Effect | null = null;
let made: string | null = null;   // (what the effect was made for: "filter/lines")

function update() {
  const want = wanted(settings.get("crt_filter"), settings.get("crt_lines"));
  const key = want && `${want.filter}/${want.lines}`;
  if (key === made)
    return;
  effect?.release();
  effect = null;
  made = null;
  if (want) {
    effect = gfx.outputEffect(options(want.filter, want.lines));
    made = key;
  }
}

/** update(), a refused effect said in the log: the picture is left unfiltered, the next change tries again, and the
 *  mod goes on (its frame hook below still registered) */
function tryUpdate() {
  try {
    update();
  } catch (e) {
    log.warn(`the CRT filter could not be made: ${e instanceof Error ? e.message : String(e)}`);
  }
}

tryUpdate();
changed.on(["crt_filter", "crt_lines"], tryUpdate);

// (the renderer bypasses the filter while the game presents its own HDR: the row says so. Read each frame only while
// there is an effect to bypass: with the filter Off the mod runs nothing a frame)
let bypassed = false;
let watching: { off(): void } | null = null;
function bypassSaid(now: boolean) {
  if (now !== bypassed) {
    bypassed = now;
    settings.setHints("crt_filter", now ? BYPASSED_HINTS : null);
  }
}
function watchBypass() {
  if (effect && !watching)
    watching = frame.on(() => bypassSaid(gfx.renderer().nativeHdr));
  else if (!effect && watching) {
    watching.off();
    watching = null;
    bypassSaid(false);
  }
}
watchBypass();
changed.on(["crt_filter", "crt_lines"], watchBypass);
