// FPS counter, a system mod: the frame rate in a corner of the screen, and as much more as the player chooses (its
// row's levels: counter.ts). Through the public API alone: the renderer's frame statistics (claysong/stats), one HUD
// root (ui.hud) and its settings (mod.toml: the keys the renderer's rows saved, kept in longshot_options.ini).
//
// Cheap: nothing runs while the counter is Off (the renderer then measures nothing). The texts are read and drawn four
// times a second. From the graph on, its columns are read when a new one comes and drawn into one Canvas (graph.ts,
// a few bulk commands, redraw: no render), which slides left by its drift: the game moves it every present.

import settings, { changed } from "claysong/settings";
import stats from "claysong/stats";
import { every, now } from "claysong/time";
import { Box, Canvas, createCanvas, mount } from "claysong/ui";
import type { Mounted, UiElement } from "claysong/ui";
import type { FrameStats, SettingId, SystemInfo } from "claysong";
import { BREAKDOWN, DETAIL, DEV, DEV_KEYS, GRAPH, OFF, Steady, bodyKey, drawBody, drawGraphStill, drawHead, graphBox,
  plan } from "./counter.ts";
import type { Look, Plan } from "./counter.ts";
import { COLS, KEEP, SLOW, SPAN, drawStrip, hist, merge, resetScale, scale } from "./graph.ts";
import log from "claysong/log";

const REGION = ["top-right", "top-left", "bottom-right", "bottom-left"] as const;
const num = (id: SettingId): number => {
  const v: unknown = settings.get(id);
  return typeof v === "number" ? v : 0;
};
const on = (id: SettingId): boolean => settings.get(id) === true;
const clamp = (v: number, hi: number): number => Math.max(0, Math.min(hi, Math.trunc(v)));

function look(): Look {
  return { level: clamp(num("fps_counter"), 5), corner: clamp(num("fps_counter_position"), 3),
    size: clamp(num("fps_counter_size"), 3), footerAlways: on("version_and_hardware_at_every_level"),
    dev: DEV_KEYS.map(on), hardware: on("cpu_and_gpu_lines"), renderLines: on("render_lines") };
}
/** A text's width estimate in virtual px (the Canvases are laid out before they draw). */
const measure = (t: string, size: number): number => t.length * size * 0.56;

const steady = new Steady(), strip = createCanvas();
let kept = look(), shown: Mounted | null = null, placed = -1, timers: { off(): void }[] = [];
let p: Plan | null = null, st: FrameStats | null = null, sys: SystemInfo | null = null, sysAt = -1e9;
let head: UiElement | null = null, body: UiElement | null = null, names: UiElement | null = null, namesKey = "";
let still: UiElement | null = null, stillKey = "";
let since = 0, nextRead = 0, slot = 62.5, top = 0, drift = { x: 0, since: 0 }, loggedAt = 0, anchorKey = "";

/** The tree: the head, the graph (its clipped box: the strip sliding, the still part over it) and the body. */
function render(): void {
  const l = kept, pl = p!;
  let graph: UiElement | null = null;
  if (pl.graphH > 0) {
    const b = graphBox(pl), cw = b.gw / COLS;
    graph = <Box style={{ position: "relative", size: { width: pl.w, height: pl.graphH } }}>
      <Box style={{ position: "absolute", inset: { left: b.x0, top: 0 }, size: { width: b.gw, height: pl.graphH },
        overflow: "clip" }}>
        <Box style={{ position: "absolute", inset: { left: -cw, top: 0 }, drift }}>
          <Canvas canvas={strip} style={{ size: { width: (SPAN + KEEP) * cw, height: pl.graphH } }} />
        </Box>
      </Box>
      {still}
    </Box>;
  }
  const el = <Box style={{ flexDirection: "column", alignItems: l.corner & 1 ? "flexStart" : "flexEnd",
    gap: Math.round(6 * pl.s) }}>{head}{graph}{body}</Box>;
  if (shown && placed === l.corner)
    shown.update(el);
  else {
    shown?.unmount();
    placed = l.corner;
    // (hideWithGame false: a rate is wanted in cutscenes and movies too, where the game hides its own HUD)
    shown = mount(el, { surface: "hud", id: "counter", title: "FPS counter", region: REGION[l.corner],
      anchor: l.corner & 1 ? "start" : "end", margin: 16, hideWithGame: false });
  }
}

/** The texts read and drawn again (four times a second). */
function texts(): void {
  const l = kept, footer = l.level >= DEV || l.footerAlways;
  const s = stats.frame(DETAIL[l.level]!, footer && l.renderLines);
  if (s === null || s.detail === null || s.fps <= 0)
    return hide();
  if (footer && (sys === null || now() - sysAt > 5000))
    sys = stats.system(), sysAt = now();
  const rate = steady.rate(s.fps), pl = p = plan(s, footer ? sys : null, l, measure, String(rate).length);
  st = s;
  head = <Canvas style={{ size: { width: pl.w, height: pl.headH } }} onDraw={(d) => drawHead(d, s, rate, pl)} />;
  body = null;
  if (pl.bodyH > 0) {
    const size = { width: pl.w, height: pl.bodyH }, key = bodyKey(s, pl);
    if (key !== namesKey)   // (the names, dots and rules: drawn again only when what shows changes)
      namesKey = key, names = <Canvas style={{ size }} onDraw={(d) => drawBody(d, s, pl, false)} />;
    body = <Box style={{ position: "relative", size }}>{names}
      <Canvas style={{ position: "absolute", inset: { left: 0, top: 0 }, size }}
        onDraw={(d) => drawBody(d, s, pl, true)} /></Box>;
  }
  render();
  if (pl.graphH > 0)
    graphRead(true);
}

/** The graph's columns read when a new one is due (or with the texts: `force`), and drawn again when they changed. */
function graphRead(force = false): void {
  const t = now(), pl = p, s = st;
  if (!pl || !s || pl.graphH <= 0 || (!force && t < nextRead))
    return;
  const h = stats.history(since, false);
  const fresh = h !== null && h.count > 0 && merge(h);
  if (h && h.count) {
    since = h.next;
    slot = (h.slotMs > 0 ? h.slotMs : 62.5) * SLOW.every;
    // (again at the next column's start, and halfway through this one as its slowest frame may change)
    nextRead = Math.max(Math.min(h.next + slot, t + slot / 2), t + slot / 4);
  } else
    nextRead = t + slot;
  const newTop = scale(s.targetMs, t / 1000), key = [pl.w, pl.s, pl.level, pl.rtLane, newTop, s.targetMs].join();
  let changed = false;
  if (key !== stillKey) {   // (the floors, cap lines and scale: drawn again only when they change)
    stillKey = key;
    changed = true;
    const box = graphBox(pl);
    still = <Canvas style={{ position: "absolute", inset: { left: 0, top: 0 }, size: { width: pl.w, height: pl.graphH } }}
      onDraw={(d) => {
        drawGraphStill(d, s, pl, newTop);
        if (SLOW.every > 1)   // (the clip box, outlined)
          d.rect({ x: box.x0, y: 0, w: box.gw, h: pl.graphH, stroke: "#ff00ff", lineWidth: 1 });
      }} />;
  }
  if (!fresh && !force && newTop === top) {
    if (changed)
      render();
    return;
  }
  top = newTop;
  const b = graphBox(pl), target = s.targetMs, at = top, cw = b.gw / COLS, newest = hist.n ? hist.at[hist.n - 1] : t;
  // (one drift from a fixed origin, the strip's columns drawn further along it: anchored again (a render) only when the
  //  strip is used up or its column's width or time changed, so a column costs a redraw alone)
  let along = Math.round((newest - drift.since) / slot);
  if (anchorKey !== `${cw},${slot}` || !drift.since || along > SPAN - KEEP || along < 0) {
    anchorKey = `${cw},${slot}`;
    drift = { x: -cw / slot * 1000, since: newest };
    along = 0;
    changed = true;
  }
  if (SLOW.every > 1 && t - loggedAt >= 1000) {   // (the strip's x range against the clip box's, once a second)
    loggedAt = t;
    const n = Math.max(0, hist.n - 1), x = -cw + drift.x * (t - drift.since) / 1000 + (KEEP - n + along) * cw;
    log.info(`fps graph: columns x ${x.toFixed(1)} to ${(x + n * cw).toFixed(1)}, clip 0 to ${b.gw.toFixed(1)}, `
      + `${hist.n} columns, a column ${cw.toFixed(2)} px`);
  }
  if (changed)
    render();   // (a new drift or still part asked for first: the redraw goes in the same batch)
  strip.redraw((d) => drawStrip(d, { ...b, lane: pl.rtLane, breakdown: pl.level >= BREAKDOWN, s: pl.s }, at, target,
    along));
}

function hide(): void {
  shown?.unmount();
  shown = p = st = head = body = names = still = null;
  namesKey = stillKey = "";
  hist.n = since = nextRead = top = loggedAt = 0;
  drift = { x: 0, since: 0 };
  anchorKey = "";
  slot = 62.5;
  resetScale();
}

/** The timers for the level: none while Off. */
function start(): void {
  for (const t of timers)
    t.off();
  timers = [];
  hide();
  const l = kept = look();
  SLOW.every = on("fps_graph_slowmo") ? 10 : 1;
  if (l.level === OFF)
    return;
  texts();
  timers.push(every(0.25, texts));
  if (l.level >= GRAPH)
    timers.push(every(0.001, () => graphRead()));   // (a look at the clock a frame: a read when a column is due)
}

start();
changed.on(start);
