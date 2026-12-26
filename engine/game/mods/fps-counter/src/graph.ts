// The FPS counter's graph: the last 4 s of the renderer's columns (claysong/stats history, each stamped with its
// slot's start on the present clock), drawn into one Canvas when a new column comes (a few bulk commands from typed
// arrays), which slides left a column's width a slot by its drift: the game moves it every present.

import type { Draw, DrawColor } from "claysong/ui";
import type { StatsHistory } from "claysong";

/** The 64 columns shown, the one sliding out at the left, two waiting past the right edge (a hitch longer than a slot
 *  still finds the edge covered), the newest (filling); the strip's length in columns before it is anchored again. */
export const COLS = 64, KEEP = 68, SPAN = 1000;

/** The columns, oldest first: their slots' starts (ms), slowest frames (ms), parts (7 each, FrameParts' order),
 *  render thread's (3 each) and marks. */
export const hist = {
  n: 0, at: new Float64Array(KEEP), ms: new Float32Array(KEEP), parts: new Float32Array(KEEP * 7),
  rt: new Float32Array(KEEP * 3), marked: new Uint8Array(KEEP),
};

/** Slow motion (a developer's check, the hidden `fps_graph_slowmo`): only every tenth slot's column kept, so the
 *  strip moves a column each 625 ms. */
export const SLOW = { every: 1 };

/** A read merged in: a column read again (the newest, as it filled) replaced, new ones appended, the oldest let go. */
export function merge(r: StatsHistory): boolean {
  const at = new Float64Array(r.at), ms = new Float32Array(r.ms), parts = new Float32Array(r.parts);
  const rt = new Float32Array(r.renderThread), marked = new Uint8Array(r.marked), h = hist;
  let changed = false;
  for (let k = 0; k < r.count; k++) {
    if (SLOW.every > 1 && Math.round(at[k] / r.slotMs) % SLOW.every !== 0)
      continue;
    let i = h.n - 1;
    if (i < 0 || at[k] > h.at[i]) {
      if (h.n === KEEP) {
        h.at.copyWithin(0, 1), h.ms.copyWithin(0, 1), h.parts.copyWithin(0, 7), h.rt.copyWithin(0, 3);
        h.marked.copyWithin(0, 1);
        h.n--;
      }
      i = h.n++;
    } else if (at[k] !== h.at[i])
      continue;   // (older than the newest: had already)
    h.at[i] = at[k], h.ms[i] = ms[k], h.marked[i] = marked[k];
    h.parts.set(parts.subarray(k * 7, k * 7 + 7), i * 7);
    h.rt.set(rt.subarray(k * 3, k * 3 + 3), i * 3);
    changed = true;
  }
  return changed;
}

/** The scale's top (ms): twice the cap's frame time, doubled until the usual (90th percentile) frame fits, four times
 *  it at most; with no cap from 4 ms, 100 at most. */
export function graphTop(target: number, typical: number): number {
  let top = target > 0 ? 2 * target : 4;
  const most = target > 0 ? 4 * target : 100, fit = target > 0 ? 1.1 : 1.5;
  while (top < typical * fit && top < most)
    top *= 2;
  return Math.min(top, most);
}

let top = 0, lowerSince = 0;
/** The scale at `now` (s): up at once, down only once the lower one has held 2 s. */
export function scale(target: number, now: number): number {
  const ms = Array.from(hist.ms.subarray(0, Math.max(0, hist.n - 1))).filter((v) => v > 0).sort((a, b) => a - b);
  const want = graphTop(target, ms.length ? ms[Math.floor(ms.length * 0.9)] : 0);
  if (want >= top)
    top = want, lowerSince = 0;
  else if (!lowerSince)
    lowerSince = now;
  else if (now - lowerSince >= 2)
    top = want, lowerSince = 0;
  return top;
}
const spikes = new Map<number, boolean>();
export const resetScale = (): void => void (top = 0, lowerSince = 0, spikes.clear());

/** The stack's parts bottom up (their place in FrameParts' 7) and colours; the render thread's lane's. */
const PART_AT = [0, 1, 6, 4, 5, 2, 3];
export const PART_COLOR = ["#60a0e8", "#a0c8f5", "#386cc4", "#a884e6", "#e8483c", "#f69682", "#787878"];
export const RT_COLOR = ["#a884e6", "#e8483c"];
const fill = (c: string): DrawColor => (c + "eb") as DrawColor;

/** Where the graph and its lane are in the graph's area (px): see counter.ts plan. */
export interface GraphBox { gw: number; gy0: number; gy1: number; ry0: number; ry1: number; lane: boolean;
  breakdown: boolean; s: number }

const partBufs = Array.from({ length: 7 }, () => new Float32Array(KEEP));
const rtBufs = [new Float32Array(KEEP), new Float32Array(KEEP)];
// (read when the drawing is sent: valid until the next drawing, which replaces it)
const xs = new Float32Array(KEEP), ys = new Float32Array(KEEP), under = new Float32Array(KEEP);

/** The complete columns drawn into the strip, a Canvas SPAN columns long from a column left of the graph, sliding
 *  left a column a slot from its origin's slot: `along` columns since then, so column i at (KEEP - n + along + i) cw,
 *  the newest complete one two columns past the graph's right edge at the filling slot's start. */
export function drawStrip(d: Draw, b: GraphBox, top: number, target: number, along: number): void {
  const n = Math.max(0, hist.n - 1), cw = b.gw / COLS, x0 = (KEEP - n + along) * cw, h = hist;
  if (SLOW.every > 1)   // (the strip's bounds, outlined)
    d.rect({ x: x0 - cw + 0.5, y: 0.5, w: (n + 2) * cw - 1, h: b.gy1 + 2, stroke: "#ffff00", lineWidth: 1 });
  if (!n)
    return;
  const py = (b.gy1 - b.gy0) / top, thin = Math.max(1, 1.75 * b.s), o = Math.max(1, b.s);
  if (b.breakdown) {
    for (let k = 0; k < 7; k++)
      for (let i = 0; i < n; i++)
        partBufs[k][i] = h.ms[i] > 0 ? h.parts[i * 7 + PART_AT[k]] : 0;
    d.bars(partBufs, { n, x0, w: cw, floor: b.gy1, ceil: b.gy0, scale: py, colors: PART_COLOR.map(fill) });
    if (b.lane) {
      for (let i = 0; i < n; i++)
        rtBufs[0][i] = h.ms[i] > 0 ? h.rt[i * 3] : 0, rtBufs[1][i] = h.ms[i] > 0 ? h.rt[i * 3 + 1] : 0;
      d.bars(rtBufs, { n, x0, w: cw, floor: b.ry1, ceil: b.ry0, scale: (b.ry1 - b.ry0) / top,
        colors: RT_COLOR.map(fill) });
    }
  }
  // (the line through the columns with a frame, joined across those without; a dark copy under it)
  let m = 0, usual = 0;
  for (let i = 0; i < n; i++)
    if (h.ms[i] > 0) {
      xs[m] = x0 + i * cw + cw / 2, ys[m] = Math.max(b.gy0, b.gy1 - h.ms[i] * py), under[m] = ys[m] + o;
      usual += h.ms[i], m++;
    }
  if (m >= 2) {
    if (!b.breakdown)
      d.area(xs, ys, { n: m, base: b.gy1, fill: "#78e18c50", fillTo: "#78e18c00" });
    d.polyline(xs, under, { n: m, color: "#00000096", lineWidth: thin + o });
    d.polyline(xs, ys, { n: m, color: "#82f096", lineWidth: thin });
  }
  // (red dots: spikes, past twice the cap and half again the usual or past the top; at the Breakdown the frames that
  //  built shaders or left draws out)
  usual /= Math.max(1, m);
  for (const at of spikes.keys())   // (the marks of columns gone let go; the rest kept, decided once)
    if (at < h.at[0])
      spikes.delete(at);
  for (let i = 0; i < n; i++) {
    const ms = h.ms[i];
    let spike = spikes.get(h.at[i]);   // (decided once a column, so a dot never comes and goes)
    if (spike === undefined && ms > 0)
      spikes.set(h.at[i], spike = (ms > 2 * target && ms > 1.5 * usual) || ms > top);
    if (spike || (b.breakdown && ms > 0 && h.marked[i])) {
      const x = x0 + i * cw + cw / 2;
      d.circle({ x, y: b.gy0 - 3 * b.s, r: 2.2 * b.s, fill: "#00000078" });
      d.circle({ x, y: b.gy0 - 3 * b.s, r: 1.6 * b.s, fill: "#f06455" });
    }
  }
}
