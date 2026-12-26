// The FPS counter's drawing (main.tsx mounts it): up to three Canvases in a column, no plate, drawn as the renderer's
// own counter drew them (gpu/vk/vk_menu.cpp draw_fps, before #2434 moved it here), from a frozen claysong/stats
// FrameStats and the mod's settings. The head (the number, the frame generation line, the frame time) and the body
// (the legend, Dev's numbers, the footer) are drawn four times a second; the graph (graph.ts) is
// one strip Canvas drawn when a column comes (claysong/stats history), sliding left by one drift the game moves every
// present (main.tsx), so the graph scrolls smoothly at any frame rate with no script between columns. Every text has the game's outline (d.text's
// shadow), legible over any ground.
//
// The head: the number in even digit cells (tabular: it never shifts as it changes), held on the edge between two rates
// (Steady), "FPS" beside it, the game's own rate under it with frame generation on. Past FPS (the levels): the frame
// time (green, amber or red against the cap's) and its 1% low; the graph of the last 4 s (a column a 62.5 ms slot with
// its slowest frame, an anti-aliased line with a dark line under it over an area fading to the floor, a dashed line at
// the cap's frame time, red dots over spikes); the Breakdown (the frame's parts stacked as bars, the render thread's
// lane, the legend with the values, the GPU's time, shaders built and draws left out); Dev (the renderer's counters).
// At the foot, at Dev or with "Version and hardware at every level": the version, the CPU, GPU and driver, the render
// lines.

import type { DevStats, FrameParts, FrameStats, RenderThreadParts, SystemInfo } from "claysong";
import { t } from "claysong/i18n";
import type { Draw, DrawColor } from "claysong/ui";

/** The FPS counter row's levels (its options' indexes). */
export const OFF = 0, FPS = 1, FRAME_TIME = 2, GRAPH = 3, BREAKDOWN = 4, DEV = 5;
/** What stats.frame is asked for at each level (Off asks nothing). */
export const DETAIL = [null, "fps", "frameTime", "graph", "breakdown", "dev"] as const;

/** The Dev lines' toggles, in DevStats' order, then the footer's CPU, GPU and driver, and its render lines. */
export const DEV_KEYS = ["vram_line", "textures_line", "draws_line", "dispatches_line", "render_passes_line",
  "draws_skipped_line", "texture_uploads_line", "pipelines_built_line", "gpu_slot_waits_line", "queue_submits_line",
  "write-backs_line"] as const;
const DEV_FIELDS: readonly (keyof Omit<DevStats, "vramOver" | "nrTime" | "nrVram">)[] = ["vram", "textures", "draws",
  "dispatches", "passes", "skipped", "uploads", "pipelines", "slotWaits", "submits", "writeBacks"];
/** Their names in the grid, short (the details page's rows have the full ones). */
const DEV_SHORT = ["VRAM", "Textures", "Draws", "Dispatches", "Passes", "Skipped", "Uploads", "Pipelines", "Slot waits",
  "Submits", "Write-backs"];
/** The Dev grid's row of DLSS 5's VRAM, under the VRAM line while DLSS 5 runs (DevStats nrVram). */
const NR_VRAM = -3;
/** The grid's order after VRAM, which has a row of its own: pairs that read together. */
const DEV_GRID = [1, 6, 2, 3, 4, 5, 8, 9, 10, 7];

/** What the counter is drawn with: the settings as the player has them. */
export interface Look {
  level: number;
  /** 0 top right, 1 top left, 2 bottom right, 3 bottom left. */
  corner: number;
  /** 0 Auto, 1 Small, 2 Medium, 3 Large. */
  size: number;
  footerAlways: boolean;
  /** The Dev lines shown (DEV_KEYS' order). */
  dev: readonly boolean[];
  hardware: boolean;
  renderLines: boolean;
}

/** Virtual px a point at each size (Auto is Medium). Small and Large are the Menu size's steps from Medium
 *  (vk_ui_theme.h `unit`: Small 0.78 / 0.9 of Medium, Large 1.2 / 0.9). */
const SCALE = [1.5, 1.3, 1.5, 2.0];
export const scaleOf = (size: number): number => SCALE[size] ?? SCALE[0];

// (the old counter's colours: its green, amber and red, its soft white texts, their dark outline)
const GREEN: DrawColor = "#48ff6e", AMBER: DrawColor = "#ffc83c", RED: DrawColor = "#ff5f50";
const INK: DrawColor = "#f2f2f2", SOFT: DrawColor = "#d2d2d2", DIM: DrawColor = "#9a9a9a";
const GRADE: readonly DrawColor[] = [GREEN, AMBER, RED];
const OUTLINE: DrawColor = "#000000c8", RULE: DrawColor = "#ffffff28", FLOOR: DrawColor = "#ffffff3c";

/** The colour grade of a rate against the target's: 0 at it (5% under counts), 1 under it, 2 under two thirds.
 *  No target (Uncapped): against the console's 60. */
export function rateGrade(fps: number, targetMs: number): number {
  const want = targetMs > 0 ? 1000 / targetMs : 60;
  return fps >= want * 0.95 ? 0 : fps >= want * 2 / 3 ? 1 : 2;
}

/** "16.7 ms" ("120 ms" from 100). */
export const msText = (ms: number): string => (ms >= 100 ? ms.toFixed(0) : ms.toFixed(1)) + " ms";
/** The 1% low as a frame time: "1% low 40.0 ms"; "1% low -" with none. */
export const lowText = (fps: number): string => (fps > 0 ? "1% low " + msText(1000 / fps) : "1% low -");
/** The frame generation line in the menu's language: "Base 72, DLSS FG"; "" with it off. */
export function baseText(st: Pick<FrameStats, "frameGeneration" | "gameFps" | "frameGenerationBy">): string {
  if (!st.frameGeneration)
    return "";
  const rate = Math.round(st.gameFps);
  return st.frameGenerationBy ? t("Base %.0f, %s", [rate, st.frameGenerationBy]) : t("Base %.0f", [rate]);
}

/** The number shown for a rate, with hysteresis: it moves only once the rate is HOLD past the number shown, so a rate
 *  on the edge between two (143.5) does not flicker between them at each reading; a real change shows at once. */
export const HOLD = 0.75;
export function steadyRate(shown: number, rate: number): number {
  if (!(rate > 0))
    return 0;
  return shown > 0 && Math.abs(rate - shown) < HOLD ? shown : Math.round(rate);
}
/** The number the counter keeps between readings (steadyRate's `shown`). */
export class Steady {
  shown = 0;
  rate(r: number): number {
    return (this.shown = steadyRate(this.shown, r));
  }
}

/** The parts in the legend's and the stack's order, their names, colours and whether they are waits (graph.ts's
 *  PART_AT and PART_COLOR are the same order: change them together). */
const PARTS: readonly { key: keyof FrameParts; at: number; name: string; color: string; wait: boolean }[] = [
  { key: "game", at: 0, name: "Game", color: "#60a0e8", wait: false },
  { key: "renderer", at: 1, name: "Renderer", color: "#a0c8f5", wait: false },
  { key: "mainThread", at: 6, name: "Game's main thread", color: "#386cc4", wait: true },
  { key: "renderThread", at: 4, name: "Render thread", color: "#a884e6", wait: true },
  { key: "gpuFence", at: 5, name: "GPU fence", color: "#e8483c", wait: true },
  { key: "gpuPresent", at: 2, name: "GPU present", color: "#f69682", wait: true },
  { key: "pacing", at: 3, name: "Pacing", color: "#787878", wait: false },
];
const RT_PARTS: readonly { key: keyof RenderThreadParts; name: string; color: string }[] = [
  { key: "recording", name: "Recording", color: "#a884e6" },
  { key: "gpuSlot", name: "GPU slot", color: "#e8483c" },
  { key: "idle", name: "Idle", color: "#6e6e6e" },
];


/** The footer's lines, by their toggles: the version, the CPU, the GPU, its driver (`sys`, stats.system's; none yet:
 *  left out), the render lines. */
export function footerLines(st: FrameStats, sys: SystemInfo | null, look: Look): string[] {
  if (look.level < DEV && !look.footerAlways)
    return [];
  const out: string[] = [];
  if (sys) {
    out.push(sys.version);
    if (look.hardware)
      out.push(sys.cpu || "-", sys.gpu || "-", sys.driver || "-");
  }
  if (look.renderLines)
    out.push(st.renderSize, st.renderUpscale);
  return out;
}

/** The counter's size in virtual px, and where each part is: what its Canvases are laid out at. */
export interface Plan {
  s: number; w: number; left: boolean; level: number;
  /** The head's, the graph's (0: none) and the body's (0: none) heights. */
  headH: number; graphH: number; bodyH: number;
  /** The graph's width (the column's from the graph on). */
  gw: number;
  footer: string[];
  /** The Dev grid's rows: [a, b], b -1 a row of its own, -2 the left half alone; a -3 DLSS 5's VRAM (NR_VRAM). */
  devRows: [number, number][];
  rtLane: boolean;
}

/** The Dev lines' layout keeps a line that went wide wide until it fits with room to spare (its value changes every
 *  half second, and it would jump between the two). */
const devWide: boolean[] = [];

/** Sizes of the parts, in points (times s). */
const BIG = 28, SMALL = 13, LABEL = 12, ROW = 17, LH = 16, GH = 50, LANE = 30;

export function plan(st: FrameStats, sys: SystemInfo | null, look: Look, measure: (t: string, size: number) => number,
  digits: number): Plan {
  const s = scaleOf(look.size), level = look.level, left = (look.corner & 1) === 1;
  const gw = (level >= BREAKDOWN ? 280 : 208) * s, row = ROW * s, lh = LH * s;
  const base = baseText(st);
  const headH = Math.ceil(32 * s + (base ? row : 0) + (level >= FRAME_TIME && st.frameMs !== null ? row : 0));
  const rtLane = level >= BREAKDOWN && st.renderThread !== null;
  const graphH = level >= GRAPH ? Math.ceil(8 * s + GH * s + (rtLane ? 6 * s + LANE * s : 4 * s)) : 0;
  let body = 0;
  if (level >= BREAKDOWN)
    body += (rtLane ? 6 * lh : 0) + 11 * lh + 6 * s;
  // (DLSS 5 evaluating, at Dev: its GPU time under the GPU's, its VRAM under the VRAM line)
  if (level >= DEV && (st.dev?.nrTime ?? null) !== null)
    body += lh;
  const devRows: [number, number][] = [];
  if (level >= DEV && st.dev) {
    const room = gw / 2 - 8 * s;
    let pending = -1;
    if (look.dev[0]) {
      devRows.push([0, -1]);
      if (st.dev.nrVram !== null)
        devRows.push([NR_VRAM, -1]);
    }
    for (const g of DEV_GRID) {
      if (!look.dev[g])
        continue;
      const need = measure(DEV_SHORT[g], LABEL * s) + measure(st.dev[DEV_FIELDS[g]], SMALL * s) + 8 * s;
      devWide[g] = need > room || (devWide[g] === true && need > room * 0.85);
      if (devWide[g])
        devRows.push([g, -1]);
      else if (pending < 0)
        pending = g;
      else {
        devRows.push([pending, g]);
        pending = -1;
      }
    }
    if (pending >= 0)
      devRows.push([pending, -2]);
    if (devRows.length)
      body += 6 * s + devRows.length * lh;
  }
  const footer = footerLines(st, sys, look);
  if (footer.length)
    body += (body ? 6 * s : 0) + footer.length * lh;
  // (the number's width from its digit cells, never fewer than 3: the counter does not change width at each reading)
  const num = Math.max(3, digits) * measure("0", BIG * s) * 1.15 + 4 * s + measure("FPS", SMALL * s);
  const raw = Math.max(level >= GRAPH ? gw + 36 * s : 0, num, base ? measure(base, SMALL * s) : 0,
    level >= FRAME_TIME ? 150 * s : 0, ...footer.map((l) => Math.min(measure(l, LABEL * s), gw)));
  const step = 16 * s;   // (widths in steps: a line a little longer or shorter does not move the counter's edge)
  return { s, w: Math.ceil(Math.ceil(raw / step) * step), left, level, headH, graphH, bodyH: Math.ceil(body), gw,
    footer, devRows, rtLane };
}

/** Bold texts' widths as the game measured them, by size and text: a drawing measures the same few texts again (its
 *  "FPS", its frame times), and each measure is a call to the game with its style. Let go past 256, and whenever the
 *  probe's width moved (no event says the game's fonts or the menu's language changed: freshWidths checks each head). */
const widths = new Map<string, number>();
let probeWidth = -1;
const PROBE = "FPS 0123456789 ms Wy";
function freshWidths(d: Draw): void {
  const w = d.measure(PROBE, { size: 16, weight: "bold" }).width;
  if (w !== probeWidth) {
    widths.clear();
    probeWidth = w;
  }
}
function boldWidth(d: Draw, text: string, size: number): number {
  const k = size + "|" + text;
  let w = widths.get(k);
  if (w === undefined) {
    if (widths.size >= 256)
      widths.clear();
    w = d.measure(text, { size, weight: "bold" }).width;
    widths.set(k, w);
  }
  return w;
}
/** The widest digit's width at a size: the number's cell. */
function digitCell(d: Draw, size: number): number {
  let w = 0;
  for (let k = 0; k <= 9; k++)
    w = Math.max(w, boldWidth(d, String(k), size));
  return w;
}

/** The head drawn into a Canvas `p.w` by `p.headH`: the number (`rate`, Steady's) and "FPS", the frame generation
 *  line, the frame time and its 1% low; at the corner's edge. */
export function drawHead(d: Draw, st: FrameStats, rate: number, p: Plan): void {
  const { s, left, level } = p;
  const edge = left ? 0 : p.w, align = left ? "start" : "end";
  const big = BIG * s, small = SMALL * s;
  freshWidths(d);
  // (the number: the classic green at FPS whatever the rate; from Frame time on graded against the cap's rate)
  const numColor = level >= FRAME_TIME && st.gameFps > 0 ? GRADE[rateGrade(st.gameFps, st.targetMs)] : GREEN;
  const n = String(rate), cell = digitCell(d, big), fw = boldWidth(d, "FPS", small), gap = 4 * s;
  const nw = n.length * cell;
  const nx = left ? 0 : p.w - fw - gap - nw;
  for (let k = 0; k < n.length; k++)   // (each digit centred in its cell: tabular, the number never shifts)
    d.text(n[k], { x: nx + (k + 0.5) * cell, y: 0, color: numColor, size: big, weight: "bold", align: "center",
      shadow: OUTLINE });
  d.text("FPS", { x: nx + nw + gap, y: 14 * s, color: numColor, size: small, weight: "bold", shadow: OUTLINE });
  let y = 32 * s;
  const base = baseText(st);
  if (base) {
    d.text(base, { x: edge, y, color: SOFT, size: small, weight: "bold", align, shadow: OUTLINE });
    y += ROW * s;
  }
  if (level >= FRAME_TIME && st.frameMs !== null) {
    const mc = GRADE[rateGrade(1000 / st.frameMs, st.targetMs)];
    const ms = msText(st.frameMs), low = lowText(st.lowFps);
    const mw = boldWidth(d, ms, small), lw = boldWidth(d, low, small), between = 10 * s;
    const x = left ? 0 : p.w - mw - between - lw;
    d.text(ms, { x, y, color: mc, size: small, weight: "bold", shadow: OUTLINE });
    d.text(low, { x: x + mw + between, y, color: SOFT, size: small, weight: "bold", shadow: OUTLINE });
  }
}

/** Where the graph is in its area (`p.w` by `p.graphH`): its left, width, top and floor, and the lane's. */
export function graphBox(p: Plan) {
  const s = p.s, gw = p.gw, x0 = p.left ? 0 : p.w - gw, gy0 = 8 * s, gy1 = gy0 + GH * s;
  const ry0 = gy1 + 6 * s, ry1 = ry0 + LANE * s;
  return { x0, gw, gy0, gy1, ry0, ry1 };
}

/** The graph's still part, over the moving one, drawn into a Canvas `p.w` by `p.graphH` when the scale changes: the
 *  floors, the dashed lines at the cap's frame time, the scale's values beside them. */
export function drawGraphStill(d: Draw, st: FrameStats, p: Plan, top: number): void {
  const { s, left } = p, target = st.targetMs, label = LABEL * s;
  const { x0, gw, gy0, gy1, ry0, ry1 } = graphBox(p);
  const x1 = x0 + gw;
  const scaleLabel = (text: string, ty: number, color: DrawColor) =>
    d.text(text, { x: left ? x1 + 5 * s : x0 - 5 * s, y: ty - label * 0.55, color, size: label, weight: "bold",
      align: left ? "start" : "end", shadow: OUTLINE });
  const capLine = (ty: number) => {   // (dashed, a dark line under it: in view over any part's colour)
    const w = Math.max(1, 1.25 * s);
    d.line({ x1: x0, y1: ty + w, x2: x1, y2: ty + w, color: "#0000008c", lineWidth: w });
    for (let x = x0; x < x1; x += 7 * s)
      d.line({ x1: x, y1: ty, x2: Math.min(x + 4 * s, x1), y2: ty, color: "#ffffffe6", lineWidth: w });
  };
  const lane = (y0: number, y1: number) => {
    d.line({ x1: x0, y1, x2: x1, y2: y1, color: FLOOR, lineWidth: Math.max(1, s) });
    const capY = target > 0 ? y1 - target * (y1 - y0) / top : -1;
    if (capY > y0) {
      capLine(capY);
      scaleLabel(target.toFixed(1), capY, "#ebebeb");
    }
    scaleLabel(top < 10 ? top.toFixed(1) : top.toFixed(0), y0, "#c8c8c8");
  };
  lane(gy0, gy1);
  if (p.rtLane)
    lane(ry0, ry1);
}

/** What the body's names show: they are drawn again only when it changes. */
export const bodyKey = (st: FrameStats, p: Plan): string =>
  [p.w, p.s, p.level, p.rtLane && st.renderThread !== null, p.level >= DEV && (st.dev?.nrTime ?? null) !== null,
    JSON.stringify(p.devRows), p.footer.join("|"), p.bodyH, t("Game")].join(",");

/** The body's names (`values` false: the dots, the names, the rules, the footer; drawn again only when bodyKey
 *  changes) or its values (four times a second, a text each), into a Canvas `p.w` by `p.bodyH`: the legend (the parts,
 *  adding up to the frame time, the render thread's, the GPU's, the stutters' causes), Dev's numbers, the footer. */

export function drawBody(d: Draw, st: FrameStats, p: Plan, values: boolean, from = 0, to = Infinity): void {
  const { s, left, level } = p;
  const small = SMALL * s, label = LABEL * s, lh = LH * s;
  const gw = p.gw, x0 = left ? 0 : p.w - gw, x1 = x0 + gw, half = gw / 2;
  let by = 0, item = 0;
  /** Whether the next item (a row's name or value, a heading, a rule, a footer line) is this drawing's: items
   *  `from` to `to` (main.tsx draws the body in parts, one a frame). */
  const mine = () => {
    const k = item++;
    return k >= from && k < to;
  };
  const cell = (column: number, dot: string | null, indent: boolean, name: string, value: string, color: DrawColor) => {
    const c0 = column < 0 ? x0 : x0 + column * half, c1 = column < 0 ? x1 : c0 + half - (column ? 0 : 8 * s);
    let nx = c0 + (indent ? 10 * s : 0);
    if (!mine())
      return;
    if (values) {
      d.text(value, { x: c1, y: by, color, size: small, weight: "bold", align: "end", shadow: OUTLINE });
      return;
    }
    if (dot) {
      d.rect({ x: nx, y: by + lh / 2 - 3 * s, w: 6 * s, h: 6 * s, radius: 2 * s, fill: dot as DrawColor });
      nx += 10 * s;
    }
    d.text(t(name), { x: nx, y: by + s, color: SOFT, size: label, weight: "bold", shadow: OUTLINE });
  };
  const rule = () => {
    if (!values && mine())
      d.line({ x1: x0, y1: by + 3 * s, x2: x1, y2: by + 3 * s, color: RULE, lineWidth: Math.max(1, s) });
    by += 6 * s;
  };
  if (level >= BREAKDOWN) {
    const header = (title: string) => {
      const own = !values && mine();
      if (own)
        d.text(t(title), { x: x0, y: by + s, color: "#ffffffc8", size: label, weight: "bold", shadow: OUTLINE });
      if (own)
        d.text(t("in parallel"), { x: x1, y: by, color: DIM, size: small, weight: "bold", align: "end",
          shadow: OUTLINE });
      by += lh;
    };
    const waitingOn = () => {
      if (!values && mine())
        d.text(t("Waiting on"), { x: x0, y: by + s, color: SOFT, size: label, weight: "bold", shadow: OUTLINE });
      by += lh;
    };
    PARTS.forEach((part, k) => {
      if (part.wait && (k === 0 || !PARTS[k - 1].wait))
        waitingOn();
      cell(-1, part.color, part.wait, part.name, msText(st.parts[part.key]), INK);
      by += lh;
    });
    if (p.rtLane && st.renderThread) {
      header("Render thread");
      for (const part of RT_PARTS) {
        if (part.key === "gpuSlot")
          waitingOn();
        cell(-1, part.color, part.key === "gpuSlot", part.name, msText(st.renderThread[part.key]), INK);
        by += lh;
      }
    }
    header("GPU");
    const busy = st.frameMs ? Math.min(100, 100 * st.gpuMs / st.frameMs) : 0;
    cell(-1, null, false, "GPU time", msText(st.gpuMs) + "  " + busy.toFixed(0) + "%", INK);
    by += lh;
    const nrTime = level >= DEV ? st.dev?.nrTime ?? null : null;
    if (nrTime !== null) {
      cell(-1, null, false, "NR time", nrTime, INK);
      by += lh;
    }
    rule();
    cell(0, null, false, "Shaders built", String(st.shadersBuilt), st.shadersBuilt ? RED : DIM);
    cell(1, null, false, "Draws left out", String(st.drawsLeftOut), st.drawsLeftOut ? RED : DIM);
    by += lh;
  }
  if (level >= DEV && st.dev && p.devRows.length) {   // (Dev: the renderer's own numbers the details page leaves on)
    const dev = st.dev;
    rule();
    const devCell = (column: number, i: number) => {
      if (i === NR_VRAM) {
        cell(column, null, false, "NR VRAM", dev.nrVram ?? "-", INK);
        return;
      }
      const value = dev[DEV_FIELDS[i]];
      const alarm = (i === 0 && dev.vramOver) || (i === 5 && value !== "0" && value !== "-");
      cell(column, null, false, DEV_SHORT[i], value, alarm ? RED : INK);
    };
    for (const [a, b] of p.devRows) {
      devCell(b === -1 ? -1 : 0, a);
      if (b >= 0)
        devCell(1, b);
      by += lh;
    }
  }
  if (p.footer.length && !values) {
    let fy = p.bodyH - p.footer.length * lh;
    const edge = left ? 0 : p.w, align = left ? "start" : "end";
    for (const line of p.footer) {
      if (mine())
        d.text(line, { x: edge, y: fy + s, color: SOFT, size: label, weight: "bold", align, shadow: OUTLINE });
      fy += lh;
    }
  }
}
