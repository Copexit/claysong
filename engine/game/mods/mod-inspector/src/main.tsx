// The mod inspector: Claysong's built-in mod debugger and profiler (a system mod, docs/modding/system-mods.md). Its key (F8
// until the player binds another in its page of the Mods tab) opens it over the whole screen (a fullscreen Window), with
// the focus: the game gets no input while it is open, the arrows or the D-pad move between its controls, the shoulder
// buttons (Home, End) between its tabs, Esc, B or its close box closes it. It is a tool the player opened on purpose
// to read, so it takes the input as it opens; its action does not fire while it has the input (a mod's actions only fire
// while the game has the input).
//
// A desktop tool's layout, every part in a box of its own and nothing over another, laid out by the game (UI's flex
// layout), so it fills any screen, an ultrawide's too:
//   the header bar   its name and whether it reads (or is paused), Pause, and the summary: the mods' scripts' time this
//                    frame and over a second, the mods running, their faults and their heap (and their native code's
//                    time, with a native mod), coloured past their budgets;
//   three tabs       Mods: every mod in a table of columns (the numbers right-aligned) that sorts by any of them, with a
//                    totals row, and beside it the mod chosen: its actions (Restart, Turn off or on, Reload a folder mod),
//                    its numbers, its last 120 frames as a graph with the 2, 5 and 8 ms budget lines, the frame under the
//                    mouse read out and a frame to mark (a slider: the controller's and keyboard's way to point), its
//                    native code's time, where the time of its last slow frame went (inspect()'s lastSlow), its log.
//                    Log: every mod's last lines together, by mod and level. Frame: every running mod's last frames
//                    stacked, with the frame to read and each mod's share of it.
// The focus runs from the header to the tabs, the table and the mod beside it; the table has it as the window opens. Each
// text is one line, cut with an ellipsis where its column is narrower. A graph draws at the size the game laid its Canvas
// out at (onLayout). It remembers its tab, sort, the mod chosen and the filters (storage.global). Its setting "overlay"
// shows a line in the screen's corner instead, always: "mods: 1.2 ms, 0 faults".
//
// Cheap when closed: nothing runs but its key's action. The numbers are the counters the game keeps anyway, read through
// claysong/mods inspect() (one frozen snapshot a frame) four times a second while the window is open, twice a second for
// the corner line; logs() only for what shows them. Nothing runs a frame but at those reads (and the mouse over a graph).
// TSX, compiled by the game as it loads it (the game build installs src/ as it is, with no Node).

import { Box, Canvas, Choice, Icon, List, Scroll, Slider, Tabs, Text, Window, mount, share, styles, useEffect, useMemo,
  useRef, useState } from "claysong/ui";
import type { Draw, DrawColor, Mounted, PointerEvent, Size, StyleRef, UiNode } from "claysong/ui";
import { Badge, Button, Column, Divider, Grid, Progress, Row } from "claysong/ui/kit";
import { inspect, logs, reload, restart, self, setEnabled } from "claysong/mods";
import type { InspectedMod, ModLogLine, ModsSnapshot, SlowFrame } from "claysong/mods";
import { action } from "claysong/input";
import { every } from "claysong/time";
import { global as store } from "claysong/storage";
import settings from "claysong/settings";
import type { Value } from "claysong";

type Budget = ModsSnapshot["budget"];
type Level = ModLogLine["level"];

const WINDOW_EVERY = 0.25;   // seconds between the window's snapshots
const OVERLAY_EVERY = 0.5;   // and the corner line's
const FRAMES = 120;          // inspect()'s history: a mod's last frames
const STACKED = 6;           // the Frame tab's mods by name; the rest together as "others"
const LOG_LINES = 200;       // the Log tab's lines at most (the newest)
const CHOICES = 63;          // a Choice's options at most (64), less the Log tab's "All mods"
const OPTION = 40;           // characters of a mod's name in a Choice (an option is 128 bytes at most)
const PAGES = ["Mods", "Log", "Frame"];
export const TITLE = "Mod inspector";

// ---- the layout: virtual px ----

const PAD = 16;              // the window's padding
const GAP = 12;              // between the header, the tabs and their panes
const PANE_PAD = 12;         // a pane's padding
const BAR = 14;              // the room at a scrolling pane's right for its scroll bar (clear of its rows)
const ROW = 40;              // a table row
const HEAD = 40;             // the table's header row
const NOTE = 24;             // a line of small text
const LINE = 26;             // a log line
const BUTTON_W = 150;        // a button of the mod pane (its label one line, cut with an ellipsis past it)
const LEGEND_W = 420;        // the Frame tab's legend
const MOD_MIN = 220;         // the table's Mod column at least (the table's least width: its columns, laid out)
const GRAPH_H = 300;         // the mod's frame graph
const LOG_H = 360;           // the mod pane's log
const CELL_GAP = 8;

// ---- the table's columns and their sort ----

interface ColumnDef {
  key: string;
  title: string;
  width: number;             // (0: the room left)
  number: boolean;           // (right-aligned)
  value: (m: InspectedMod) => number | string;
  desc: boolean;             // (its first direction: the most first)
}
const COLUMNS: ColumnDef[] = [
  { key: "name", title: "Mod", width: 0, number: false, value: (m) => m.name.toLowerCase(), desc: false },
  { key: "state", title: "State", width: 150, number: false, value: (m) => m.state, desc: false },
  { key: "frameMs", title: "Now", width: 96, number: true, value: (m) => modMs(m), desc: true },
  { key: "averageMs", title: "1 s", width: 96, number: true, value: (m) => m.averageMs, desc: true },
  { key: "maxMs", title: "Most", width: 96, number: true, value: (m) => m.maxMs, desc: true },
  { key: "budgetUsed", title: "Budget", width: 110, number: false, value: (m) => m.budgetUsed, desc: true },
  { key: "faults", title: "Faults", width: 100, number: true, value: (m) => m.faults * 1e6 + m.warnings, desc: true },
  { key: "heapBytes", title: "Heap", width: 100, number: true, value: (m) => m.heapBytes, desc: true },
];
const COLUMN: Record<string, ColumnDef> = Object.fromEntries(COLUMNS.map((c) => [c.key, c]));
/** The table's tracks, one a column: the header row, every row and the totals a Grid of them, so their cells line up */
const TRACKS = COLUMNS.map((c): number | `${number}fr` => (c.width ? c.width : "1fr"));

// ---- the words and colours ----

const GC = "#c792ea";
const PALETTE = ["#4fa3ff", "#ff7a59", "#5fd08a", "#c792ea", "#f2c94c", "#56d4dd", "#8a8f98"];   // the stacked mods, others last
const LEVELS = ["Everything", "Info and up", "Warnings and errors", "Errors"];
const LEVEL_RANK: Record<Level, number> = { debug: 0, info: 1, warn: 2, error: 3 };

/** A text's colour: the theme's ink, muted, accent, danger, warn (between the warning and the callback budget) and
 *  good, and the inspector's purple */
type Tone = "ink" | "muted" | "accent" | "danger" | "warn" | "good" | "gc";
const levelTone = (l: Level): Tone => (l === "error" ? "danger" : l === "warn" ? "warn" : l === "debug" ? "muted" : "ink");

const ms = (x: number): string => (x < 10 ? x.toFixed(2) : x.toFixed(1)) + " ms";
const kb = (bytes: number): string => (bytes >= 1 << 20 ? (bytes / (1 << 20)).toFixed(1) + " MB" : Math.round(bytes / 1024) + " KB");
const plural = (n: number, word: string): string => `${n} ${word}${n === 1 ? "" : "s"}`;
const STATE_WORDS: Record<string, string> = {
  running: "running", starting: "starting", waiting: "waiting for permissions", stopped: "stopped by faults",
  failed: "did not start", off: "off", "not-loaded": "not loaded", cannot: "cannot start", files: "files only",
};
/** The words of the table's State column: short, so its badge fits the column */
const STATE_SHORT: Record<string, string> = { waiting: "waiting", stopped: "stopped", failed: "failed" };
const stateTone = (m: InspectedMod): "plain" | "accent" | "danger" => (m.state === "running" ? (m.faults ? "danger" : "accent")
  : m.state === "off" || m.state === "files" ? "plain" : "danger");
const timeTone = (x: number, budget: Budget): Tone => (x > budget.callbackMs ? "danger" : x > budget.frameWarnMs ? "warn" : "ink");
/** A mod's own time this frame: its script's, and a native mod's main-thread callbacks' and sites' */
function modMs(m: InspectedMod): number {
  return m.frameMs + (m.native ? m.native.frameMs + m.native.sitesMs : 0);
}
const broken = (m: InspectedMod): boolean => m.state === "stopped" || m.state === "failed" || m.state === "cannot";

/** The corner line's words for a snapshot: "mods: 1.2 ms, 0 faults" ("mods: 1.2 ms, native 0.3 ms, 0 faults" with native code) */
export function summary(snap: ModsSnapshot): string {
  const native = snap.mods.some((m) => m.native) ? `, native ${ms(snap.nativeMs ?? 0)}` : "";
  return `mods: ${ms(snap.totalMs)}${native}, ${plural(snap.faults, "fault")}`;
}

/** A native mod's line: "native code: this frame 0.40 ms, over a second 0.38 ms, at most 1.20 ms; sites 0.10 ms (312 calls)" */
export function nativeLine(n: NonNullable<InspectedMod["native"]>): string {
  return `native code${n.on ? "" : " (off)"}: this frame ${ms(n.frameMs)}, over a second ${ms(n.averageMs)}, at most ${ms(n.maxMs)}`
    + `; sites ${ms(n.sitesMs)} (${plural(n.siteCalls, "call")})`;
}

// ---- the styles: made once (styles()), every look a list of them ----

const s = styles({
  /** The window's body whole: the header, then the tabs */
  page: { flexDirection: "column", size: { width: "100%", height: "100%" }, padding: PAD, gap: GAP },
  /** A box of its own: an outline round it */
  pane: { border: 2, borderColor: "$border", borderRadius: "$radius" },
  header: {
    flexDirection: "row", alignItems: "center", gap: 16, flexShrink: 0,
    padding: { left: 16, right: 16, top: 10, bottom: 10 },
  },
  /** As much room as is left along its parent, and no more: what scrolls inside it scrolls */
  fill: { flexGrow: 1, flexShrink: 1, flexBasis: 0, flexDirection: "column", minSize: { width: 0, height: 0 } },
  /** A Tabs' panel: its whole page */
  panel: { flexGrow: 1, flexDirection: "column", size: { width: "100%" }, minSize: { height: 0 }, padding: { top: 8 } },
  /** The Mods tab: the table, the mod beside it */
  across: { flexDirection: "row", gap: 16, alignItems: "stretch", flexGrow: 1, minSize: { height: 0 } },
  /** (half the tab with the mod beside it, and never narrower than its columns: its Grid rows' own least width) */
  table: { flexDirection: "column", gap: 6, padding: PANE_PAD, flexGrow: 1, flexBasis: 0, minSize: { height: 0 } },
  /** The header row, the rows and the totals (Grids of TRACKS): the same room at the right for the rows' scroll bar */
  cells: { size: { height: ROW }, padding: { right: BAR } },
  headCells: { size: { height: HEAD }, padding: { right: BAR }, flexShrink: 0 },
  /** The Mod column's cell: the room the others leave, MOD_MIN at least */
  modCell: { minSize: { width: MOD_MIN } },
  rows: { flexGrow: 1, minSize: { height: 0 } },
  detail: { padding: { left: PANE_PAD, right: PANE_PAD + BAR, top: PANE_PAD, bottom: PANE_PAD } },
  /** A header cell: a button its column wide */
  headCell: { padding: { left: 8, right: 8, top: 0, bottom: 0 }, minSize: { height: HEAD }, gap: 4 },
  logBox: { size: { height: LOG_H }, flexShrink: 0 },
  logPane: { flexGrow: 1, minSize: { height: 0 }, padding: PANE_PAD },
  graph: { size: { width: "100%", height: GRAPH_H }, flexShrink: 0 },
  bigGraph: { flexGrow: 1, size: { width: "100%" }, minSize: { height: 0 } },
  legend: { flexDirection: "column", gap: 10, padding: 16, size: { width: LEGEND_W }, flexShrink: 0 },
  legendRow: { flexDirection: "row", alignItems: "center", gap: 10, size: { height: 32 } },
  controls: { flexDirection: "row", alignItems: "center", gap: CELL_GAP, size: { height: 60 }, flexShrink: 0 },
  button: { size: { width: BUTTON_W }, flexShrink: 0 },
  pause: { size: { width: 150 }, flexShrink: 0 },
  grow: { flexGrow: 1, minSize: { width: 0 } },
  keep: { flexShrink: 0 },
  name: { size: { width: 240 }, flexShrink: 0 },
  stateBox: { flexDirection: "row", justifyContent: "end", size: { width: 240 }, flexShrink: 0 },
  headingBox: { size: { width: 160 }, flexShrink: 0 },
  tile: { flexDirection: "column", gap: 4, padding: { left: 12, right: 12, top: 8, bottom: 8 } },
  icon: { size: { width: 20, height: 20 }, flexShrink: 0 },
  swatch: { size: { width: 16, height: 16 }, borderRadius: 3, flexShrink: 0 },
  // (a bar's track: its cell's width, not the kit's own; or its tile's whole)
  track: { size: { width: "auto", height: 12 }, flexShrink: 0 },
  trackWide: { size: { width: "100%", height: 12 }, flexShrink: 0 },
  // (the corner line: small, on a dark plate, so it reads over any ground)
  corner: { fontSize: "$text.small", background: "#000000a0", borderRadius: 6, padding: { left: 8, right: 8, top: 2,
    bottom: 2 } },
  // (texts)
  small: { fontSize: "$text.small" },
  large: { fontSize: "$text.large" },
  title: { fontSize: "$text.title" },
  bold: { fontWeight: "bold" },
  end: { textAlign: "end" },
  ink: { color: "$ink" },
  muted: { color: "$muted" },
  accent: { color: "$accent" },
  danger: { color: "$danger" },
  warn: { color: "$warn" },
  good: { color: "$good" },
  gc: { color: GC },
  fillGc: { background: GC },
});
const TONE: Record<Tone, StyleRef> = { ink: s.ink, muted: s.muted, accent: s.accent, danger: s.danger, warn: s.warn,
  good: s.good, gc: s.gc };
/** The stacked mods' swatches */
const SWATCH = styles(Object.fromEntries(PALETTE.map((c) => [c, { background: c as `#${string}` }])));

/** One line of text, cut with an ellipsis where its box is narrower: every label, number and name of a cell */
function Line({ style, children }: { style?: StyleRef; children: string }): UiNode {
  return <Text maxLines={1} style={style}>{children}</Text>;
}

/** A bar's tone: the kit Progress's own, or the inspector's purple */
type BarTone = "accent" | "danger" | "warn" | "gc";

/** A bar: `value` (0 to 1) of its track filled, in its tone; `style` its track's width (its cell's, when left out) */
function Bar({ value, tone, style }: { value: number; tone: BarTone; style?: StyleRef }): UiNode {
  return tone === "gc" ? <Progress value={value} fillStyle={s.fillGc} style={style ?? s.track} />
    : <Progress value={value} tone={tone} style={style ?? s.track} />;
}

/** Each mod by its id as the player reads it: its name (its manifest's, the id when it names none), followed by its id,
 *  "Twins (owner/name)", where another mod has the same name, so the two can be told apart */
export function shownNames(mods: readonly InspectedMod[]): Map<string, string> {
  const count = new Map<string, number>();
  for (const m of mods)
    count.set(m.name, (count.get(m.name) ?? 0) + 1);
  return new Map(mods.map((m) => [m.id, (count.get(m.name) ?? 0) > 1 && m.name !== m.id ? `${m.name} (${m.id})` : m.name]));
}

/** The mods in the table's order: by a column (desc: the most first), ties in load order; "order" is the load order */
export function sortMods(mods: readonly InspectedMod[], key: string, desc: boolean): InspectedMod[] {
  const c = COLUMN[key];
  const rows = mods.map((m, i) => ({ m, i }));
  if (c)
    rows.sort((a, b) => {
      const x = c.value(a.m), y = c.value(b.m);
      const d = x < y ? -1 : x > y ? 1 : 0;
      return (desc ? -d : d) || a.i - b.i;
    });
  return rows.map((r) => r.m);
}

// ---- where the time of a slow frame went (inspect()'s lastSlow) ----

export interface SlowBar {
  label: string;
  ms: number;
  tone: BarTone;
}

/** A slow frame's bars, parts of its wall-clock time: each of the API's costliest calls by name, the rest of the API's,
 *  the collector, its own JavaScript */
export function slowBars(f: SlowFrame): SlowBar[] {
  const out: SlowBar[] = [];
  let named = 0, counted = 0;
  for (const c of f.calls) {
    out.push({ label: `${c.name} (${plural(c.count, "call")})`, ms: c.ms, tone: out.length ? "warn" : "danger" });
    named += c.ms, counted += c.count;
  }
  if (f.apiCalls > counted && f.apiMs - named > 0.005)
    out.push({ label: `the API's other calls (${f.apiCalls - counted})`, ms: f.apiMs - named, tone: "warn" });
  out.push({ label: `the garbage collector (${plural(f.gcRuns, "run")})`, ms: f.gcMs, tone: "gc" });
  out.push({ label: "its own JavaScript", ms: f.ownMs, tone: "accent" });
  return out;
}

// ---- the graphs: draw lists made from the snapshot's history, a command a frame and a mod at most ----

/** The graph's top: the most shown, at least past the warning, rounded up to a whole ms (a half below 2 ms) */
export function graphTop(most: number, budget: Budget): number {
  const top = Math.max(most * 1.1, budget.frameWarnMs * 1.25);
  return top <= 2 ? Math.ceil(top * 2) / 2 : Math.ceil(top);
}

// (a graph's margins: the scale's labels at its left, room above the plot for a budget line's label near its top, a little
// at its right, and a line under it for the marked frame's value; every label inside them, never over the canvas's edge)
export const LEFT = 64;
export const RIGHT = 10;
const TOP = 24;
const UNDER = 30;
const SMALL = 21;            // (a small text's height)
const within = (x: number, lo: number, hi: number): number => Math.max(lo, Math.min(hi, x));

/** The frame (frames ago: 0 the newest) at x of a graph `w` wide, or -1 off its bars */
export function frameAt(x: number, w: number): number {
  const slot = (w - LEFT - RIGHT) / FRAMES;
  if (x < LEFT || x >= w - RIGHT || slot <= 0)
    return -1;
  return FRAMES - 1 - Math.min(FRAMES - 1, Math.floor((x - LEFT) / slot));
}

/** A graph's canvas: its size as laid out */
interface Plot {
  d: Draw;
  w: number;
  h: number;
  plotH: number;
}

/** `$warn`'s colour as a hex, for the budget lines: a line takes its colour at three quarters (`c0`), and a theme token
 *  has no alpha of its own. */
const WARN_LINE = "#e0a040" as DrawColor;

/** The budget lines inside a graph of top `top`: [value, label, colour]; each label above its line at the plot's right,
 *  inside the plot */
function budgetLines(p: Plot, top: number, lines: [number, string, DrawColor][]): void {
  for (const [v, label, color] of lines) {
    if (v > top)
      continue;
    const y = TOP + p.plotH - (v / top) * p.plotH;
    p.d.line({ x1: LEFT, y1: y, x2: p.w - RIGHT, y2: y, color: `${color}c0` as DrawColor, lineWidth: 1.5 });
    p.d.text(`${label} ${v} ms`, { x: p.w - RIGHT - 8, y: Math.max(2, y - SMALL - 2), color, size: "small", align: "end" });
  }
}

/** The plot's ground, its scale (the top, the middle and 0, each centred on its line, inside the canvas) and a faint line
 *  at its middle */
function ground(p: Plot, top: number): void {
  const { d, w, plotH } = p, label = (y: number): number => within(y - SMALL / 2, 0, p.h - SMALL);
  d.rect({ x: LEFT, y: TOP, w: w - LEFT - RIGHT, h: plotH, fill: "#0000006b", radius: 6 });
  d.line({ x1: LEFT, y1: TOP + plotH / 2, x2: w - RIGHT, y2: TOP + plotH / 2, color: "#ffffff1a", lineWidth: 1 });
  d.text(`${top} ms`, { x: LEFT - 10, y: label(TOP), color: "$muted", size: "small", align: "end" });
  d.text(`${top / 2}`, { x: LEFT - 10, y: label(TOP + plotH / 2), color: "$muted", size: "small", align: "end" });
  d.text("0", { x: LEFT - 10, y: label(TOP + plotH), color: "$muted", size: "small", align: "end" });
}

/** A vertical mark at the frame `ago` frames back, with a value under the plot, kept inside the plot's width */
function mark(p: Plot, ago: number, label: string | null, color: DrawColor): void {
  const { d, w, plotH } = p, slot = (w - LEFT - RIGHT) / FRAMES;
  const x = LEFT + (FRAMES - 1 - ago) * slot + Math.max(1, slot - 1) / 2;
  d.line({ x1: x, y1: TOP, x2: x, y2: TOP + plotH, color, lineWidth: 1.5 });
  if (label !== null) {
    const half = d.measure(label, { size: "small" }).width / 2 + 4;
    d.text(label, { x: within(x, LEFT + half, w - RIGHT - half), y: TOP + plotH + (UNDER - SMALL) / 2, color, size: "small",
      align: "center" });
  }
}

/**
 * One mod's last frames as bars on a canvas `size` large, the newest at the right, coloured past the warning and past a
 * callback's budget, with the budget lines (the warning, a callback's, the frame's fault), the frame `cursor` frames ago
 * marked and the one under the mouse (`hover`, -1 none) read out. history: inspect()'s, oldest first. At most
 * FRAMES + 18 commands.
 */
export function drawFrames(d: Draw, size: Size, history: readonly number[], budget: Budget, cursor: number,
  hover = -1): void {
  const p: Plot = { d, w: size.width, h: size.height, plotH: size.height - TOP - UNDER };
  let most = 0;
  for (const v of history)
    most = Math.max(most, v);
  const top = graphTop(most, budget);
  ground(p, top);
  const slot = (p.w - LEFT - RIGHT) / FRAMES, bw = Math.max(1, slot - (slot > 3 ? 1 : 0));
  const n = Math.min(history.length, FRAMES);
  for (let k = 0; k < n; k++) {
    const v = history[history.length - n + k] ?? 0;
    if (!(v > 0))
      continue;
    const bh = Math.max(1, (Math.min(v, top) / top) * p.plotH);
    d.rect({ x: LEFT + (FRAMES - n + k) * slot, y: TOP + p.plotH - bh, w: bw, h: bh,
      fill: v > budget.callbackMs ? "$danger" : v > budget.frameWarnMs ? "$warn" : "$accent" });
  }
  budgetLines(p, top, [[budget.frameWarnMs, "warning", WARN_LINE], [budget.callbackMs, "callback", "#ff7a59"],
    [budget.frameFaultMs, "fault", "#ff4d4d"]]);
  const valueAgo = (ago: number): number => history[history.length - 1 - ago] ?? 0;
  if (n && cursor >= 0 && cursor < n)
    mark(p, cursor, hover >= 0 && hover < n ? null : ms(valueAgo(cursor)), "#ffffff");
  if (n && hover >= 0 && hover < n)
    mark(p, hover, `${hover ? plural(hover, "frame") + " ago" : "newest"}: ${ms(valueAgo(hover))}`, "#f2c94c");
  if (!n)
    d.text("No frames yet", { x: LEFT + (p.w - LEFT - RIGHT) / 2, y: TOP + p.plotH / 2 - 12, color: "$muted", align: "center" });
}

export interface Series {
  id: string;
  name: string;
  color: `#${string}`;
  history: readonly number[];
}

/** The stacked graph's series: the STACKED mods of the most time over a second by name and the rest together as
 *  "others", each a history aligned to the newest frame */
export function stackSeries(mods: readonly InspectedMod[]): Series[] {
  const by = mods.filter((m) => m.history.length).sort((a, b) => b.averageMs - a.averageMs);
  const named = by.slice(0, by.length > STACKED + 1 ? STACKED : STACKED + 1);
  const shown = shownNames(mods);
  const out: Series[] = named.map((m, i) => ({ id: m.id, name: shown.get(m.id) ?? m.name, color: PALETTE[i] as `#${string}`,
    history: m.history }));
  const rest = by.slice(named.length);
  if (rest.length) {
    const sum = new Array<number>(FRAMES).fill(0);
    for (const m of rest)
      for (let k = Math.max(0, m.history.length - FRAMES); k < m.history.length; k++) {
        const at = FRAMES - m.history.length + k;
        sum[at] = (sum[at] ?? 0) + (m.history[k] ?? 0);
      }
    out.push({ id: "", name: plural(rest.length, "other mod"), color: PALETTE[PALETTE.length - 1] as `#${string}`, history: sum });
  }
  return out;
}

/** A series' value `ago` frames back (0: the newest), 0 before its first */
const valueAt = (series: Series, ago: number): number =>
  (ago < series.history.length ? series.history[series.history.length - 1 - ago] ?? 0 : 0);

/** Every series stacked a frame on a canvas `size` large, with the all-mods warning (budget.allWarnMs), a mod's fault, the
 *  cursor and the frame under the mouse. At most FRAMES commands a series and 16 more */
export function drawStacked(d: Draw, size: Size, series: readonly Series[], budget: Budget, cursor: number,
  hover = -1): void {
  const p: Plot = { d, w: size.width, h: size.height, plotH: size.height - TOP - UNDER };
  let most = 0;
  for (let ago = 0; ago < FRAMES; ago++) {
    let sum = 0;
    for (const x of series)
      sum += valueAt(x, ago);
    most = Math.max(most, sum);
  }
  const top = graphTop(most, budget);
  ground(p, top);
  const slot = (p.w - LEFT - RIGHT) / FRAMES, bw = Math.max(1, slot - (slot > 3 ? 1 : 0));
  for (let ago = 0; ago < FRAMES; ago++) {
    const x = LEFT + (FRAMES - 1 - ago) * slot;
    let y = TOP + p.plotH;
    for (const one of series) {
      const v = valueAt(one, ago);
      if (!(v > 0))
        continue;
      const bh = Math.max(1, (v / top) * p.plotH);
      d.rect({ x, y: y - bh, w: bw, h: bh, fill: one.color });
      y -= bh;
    }
  }
  budgetLines(p, top, [[budget.allWarnMs, "all mods' warning", WARN_LINE], [budget.frameFaultMs, "a mod's fault", "#ff4d4d"]]);
  if (cursor >= 0 && cursor < FRAMES)
    mark(p, cursor, null, "#ffffff");
  if (hover >= 0 && hover < FRAMES) {
    let sum = 0;
    for (const x of series)
      sum += valueAt(x, hover);
    mark(p, hover, `${hover ? plural(hover, "frame") + " ago" : "newest"}: ${ms(sum)}`, "#f2c94c");
  }
  if (!series.length)
    d.text("No frames yet", { x: LEFT + (p.w - LEFT - RIGHT) / 2, y: TOP + p.plotH / 2 - 12, color: "$muted", align: "center" });
}

/** A graph's Canvas: its size as the game lays it out (onLayout; a guess until then), the frame under the mouse (-1
 *  none) and its onPointer; a press marks the frame (onPick) */
function useGraph(guess: Size, onPick: (ago: number) => void):
  [Size, (s: Size) => void, number, (e: PointerEvent) => void] {
  const [size, setSize] = useState<Size>(guess);
  const [hover, setHover] = useState(-1);
  const pick = useRef(onPick);
  pick.current = onPick;
  const onLayout = (at: Size): void => {
    if (at.width !== size.width || at.height !== size.height)
      setSize({ width: at.width, height: at.height });
  };
  const onPointer = (e: PointerEvent): void => {
    const ago = e.kind === "leave" ? -1 : frameAt(e.x, size.width);
    setHover(e.kind === "down" ? -1 : ago);
    if (e.kind === "down" && ago >= 0)
      pick.current(ago);
  };
  return [size, onLayout, hover, onPointer];
}

// ---- the log ----

export interface LogRow {
  mod: string;
  name: string;
  frame: number;
  level: Level;
  text: string;
  key?: string;
}

/** Every mod's last lines in one list, oldest first, the newest LOG_LINES. modId "": every mod's; minLevel: LEVEL_RANK's */
export function mergeLogs(snap: ModsSnapshot, modId: string, minLevel: number,
  logsOf: (id: string) => readonly ModLogLine[] = logs): LogRow[] {
  const shown = shownNames(snap.mods);
  // (each mod's lines of the level, oldest first; a row made only for the LOG_LINES kept, the newest taken from the
  // lists' ends: the same lines, in the order a stable sort by frame gives, without a row and a sort for each line)
  const lists: { m: InspectedMod; lines: readonly ModLogLine[] }[] = [];
  let ordered = true;
  for (const m of snap.mods) {
    if (modId && m.id !== modId)
      continue;
    const lines = logsOf(m.id).filter((l) => LEVEL_RANK[l.level] >= minLevel);
    for (let k = 1; k < lines.length && ordered; k++)
      ordered = (lines[k - 1] as ModLogLine).frame <= (lines[k] as ModLogLine).frame;
    lists.push({ m, lines });
  }
  const row = (m: InspectedMod, l: ModLogLine): LogRow =>
    ({ mod: m.id, name: shown.get(m.id) ?? m.name, frame: l.frame, level: l.level, text: l.text });
  if (!ordered) {   // (a log out of frame order: the sort itself)
    const out = lists.flatMap(({ m, lines }) => lines.map((l) => row(m, l)));
    out.sort((a, b) => a.frame - b.frame);   // (stable: one mod's lines keep their order)
    return out.length > LOG_LINES ? out.slice(out.length - LOG_LINES) : out;
  }
  const at = lists.map((x) => x.lines.length);
  const out: LogRow[] = [];
  while (out.length < LOG_LINES) {
    // (the newest line left: the latest frame, and of a frame's, the last mod's; a mod's own lines from its end)
    let best = -1;
    for (let i = 0; i < lists.length; i++) {
      const k = at[i] as number;
      if (k > 0 && (best < 0 || ((lists[i] as { lines: readonly ModLogLine[] }).lines[k - 1] as ModLogLine).frame
        >= ((lists[best] as { lines: readonly ModLogLine[] }).lines[(at[best] as number) - 1] as ModLogLine).frame))
        best = i;
    }
    if (best < 0)
      break;
    const x = lists[best] as { m: InspectedMod; lines: readonly ModLogLine[] };
    const k = (at[best] as number) - 1;
    at[best] = k;
    out.push(row(x.m, x.lines[k] as ModLogLine));
  }
  return out.reverse();
}

/** Each line's key, the same while it stays in the list (its mod, frame and place among that mod's lines of the frame), so a
 *  new line moves the others and renders only itself */
function keyed(lines: readonly LogRow[]): LogRow[] {
  const seen = new Map<string, number>();
  return lines.map((l) => {
    const base = `${l.mod}|${l.frame}`;
    const n = seen.get(base) ?? 0;
    seen.set(base, n + 1);
    return { ...l, key: `${base}|${n}` };
  });
}
const lineWords = (l: LogRow): string => `${l.level === "info" ? "" : l.level + ": "}${l.text}`;
// (the rows' renders: the same functions every time, so a row whose line did not change is not rendered again)
const renderLine = (l: LogRow): UiNode =>
  <Line style={[s.small, TONE[levelTone(l.level)]]}>{`${l.frame}  [${l.name}]  ${lineWords(l)}`}</Line>;
const renderOwnLine = (l: LogRow): UiNode =>
  <Line style={[s.small, TONE[levelTone(l.level)]]}>{`${l.frame}  ${lineWords(l)}`}</Line>;
const keyOfLine = (l: LogRow): string => l.key ?? "";

function LogLines({ lines, withMod }: { lines: readonly LogRow[]; withMod: boolean }): UiNode {
  const items = useMemo(() => keyed(lines), [lines]);
  if (!items.length)
    return <Line style={[s.small, s.muted]}>No log lines here yet</Line>;
  // (follow "end": the newest line kept in view as lines come, until the player scrolls back to read; at the end again, it
  // follows again)
  return <List items={items} itemSize={LINE} keyOf={keyOfLine} follow="end" style={s.fill}
    render={withMod ? renderLine : renderOwnLine} />;
}

// ---- what the window keeps: its tab, sort, the mod chosen and the filters (storage.global "view") ----

export interface View {
  page: number;              // (0 Mods, 1 Log, 2 Frame)
  sort: string;
  desc: boolean;
  mod: string;
  level: number;
  logMod: string;
  logLevel: number;
}
const VIEW: View = { page: 0, sort: "order", desc: false, mod: "", level: 0, logMod: "", logLevel: 0 };

/** The kept view, each field checked: what an earlier or later version kept falls back to the default (0.3.0's tab of four,
 *  size, place and size choice are not read: it is fullscreen now, with three tabs) */
export function loadView(v: Value | null): View {
  const out: View = { ...VIEW };
  if (!v || typeof v !== "object" || Array.isArray(v))
    return out;
  const o = v as { readonly [key: string]: Value };
  const int = (x: Value | undefined, n: number): x is number => typeof x === "number" && Number.isInteger(x) && x >= 0 && x < n;
  if (int(o.page, PAGES.length)) out.page = o.page;
  if (typeof o.sort === "string" && (o.sort === "order" || COLUMN[o.sort])) out.sort = o.sort;
  if (typeof o.desc === "boolean") out.desc = o.desc;
  if (typeof o.mod === "string") out.mod = o.mod;
  if (int(o.level, LEVELS.length)) out.level = o.level;
  if (typeof o.logMod === "string") out.logMod = o.logMod;
  if (int(o.logLevel, LEVELS.length)) out.logLevel = o.logLevel;
  return out;
}

type SetView = (patch: Partial<View>) => void;

function useView(): [View, SetView] {
  const [view, setView] = useState<View>(() => loadView(store.get("view")));
  const first = useRef(true);
  useEffect(() => {
    if (first.current)
      first.current = false;
    else
      store.set("view", { ...view });   // (to the disk about a second after the last change)
  }, [view]);
  return [view, (patch) => setView((v) => ({ ...v, ...patch }))];
}

/** A count that goes up every `seconds` while mounted and not paused: what the snapshot and the logs are read again by */
function useTick(seconds: number, paused: boolean): number {
  const [tick, setTick] = useState(0);
  const pausedRef = useRef(paused);
  pausedRef.current = paused;
  useEffect(() => {
    const sub = every(seconds, () => {
      if (!pausedRef.current)
        setTick((t) => t + 1);
    });
    return () => sub.off();
  }, []);
  return tick;
}

/** A mod's log lines: the ones the last read took, else read now */
type LogsOf = (id: string) => readonly ModLogLine[];

/** The mod shown beside the table: the one kept, else the first that is not the inspector itself */
function chosenOf(snap: ModsSnapshot, view: View): InspectedMod | undefined {
  return snap.mods.find((m) => m.id === view.mod) ?? snap.mods.find((m) => m.id !== self) ?? snap.mods[0];
}

interface Reads {
  tick: number;
  snap: ModsSnapshot;
  logs: Map<string, readonly ModLogLine[]>;
  /** The Log tab's lines, merged, and the mod ("": all) and level they are of (null: not the Log tab's read) */
  merged: { modId: string; level: number; lines: LogRow[] } | null;
}

/** The Log tab's mod: one of its Choice's (the first CHOICES mods), else "" (every mod's) */
function logModOf(snap: ModsSnapshot, view: View): string {
  return snap.mods.slice(0, CHOICES).some((m) => m.id === view.logMod) ? view.logMod : "";
}

/** Each mod's log lines as last read (readAll), and where its turns are */
const logCache = new Map<string, readonly ModLogLine[]>();
let logCursor = 0;
const LOG_READS = 6;

/** The snapshot, and the logs the page shown needs (the Log tab's mods, the Mods tab's chosen one), read now */
function readAll(tick: number, view: View): Reads {
  const snap = inspect();
  const ids = (view.page === 1 ? (view.logMod ? [view.logMod] : snap.mods.map((m) => m.id))
    : view.page === 0 ? [chosenOf(snap, view)?.id ?? ""] : []).filter((id) => id && snap.mods.some((m) => m.id === id));
  // (LOG_READS mods' logs a read at most, those not read yet first, then in turn: every mod's lines are a few ms to
  //  read, too many for one callback; the rest kept from the reads before)
  const fresh = ids.filter((id) => !logCache.has(id));
  const turn = ids.filter((id) => logCache.has(id));
  const start = turn.length ? logCursor % turn.length : 0;
  const take = [...fresh, ...turn.slice(start), ...turn.slice(0, start)].slice(0, LOG_READS);
  logCursor += Math.max(0, take.length - fresh.length);
  for (const id of take)
    logCache.set(id, logs(id));
  const read = new Map<string, readonly ModLogLine[]>();
  for (const id of ids)
    read.set(id, logCache.get(id) ?? []);
  // (the Log tab's lines merged here too: 36 mods' 50 lines each are a few ms of their own, never the flush's)
  const modId = logModOf(snap, view);
  const merged = view.page === 1
    ? { modId, level: view.logLevel, lines: mergeLogs(snap, modId, view.logLevel, (id) => read.get(id) ?? []) } : null;
  return { tick, snap, logs: read, merged };
}

/** What the window shows, read every WINDOW_EVERY s while not paused: in the timer's callback, not while the page
 *  renders, so the UI flush draws and reads nothing (a snapshot and 36 mods' logs are about 2 ms of their own) */
function useReads(view: View, paused: boolean):
  { tick: number; snap: ModsSnapshot; logsOf: LogsOf; merged: Reads["merged"] } {
  const viewRef = useRef(view);
  viewRef.current = view;
  const pausedRef = useRef(paused);
  pausedRef.current = paused;
  const tickRef = useRef(0);
  const [reads, setReads] = useState<Reads>(() => readAll(0, view));
  useEffect(() => {
    const sub = every(WINDOW_EVERY, () => {
      if (pausedRef.current)
        return;
      tickRef.current += 1;
      // (what did not change since the last read keeps its objects (share): a mod's row, its tiles and graph whose
      //  numbers are the same are not drawn again)
      const next = readAll(tickRef.current, viewRef.current);
      setReads((was) => ({ ...next, snap: share(was.snap, next.snap),
        merged: was.merged && next.merged ? share(was.merged, next.merged) : next.merged }));
    });
    return () => sub.off();
  }, []);
  const logsOf = useMemo(() => (id: string) => reads.logs.get(id) ?? logs(id), [reads]);
  return { tick: reads.tick, snap: reads.snap, logsOf, merged: reads.merged };
}

// ---- the header bar: its name, Pause and the summary ----

/** A number of the summary: its label, its value, a line under it; one line each, in a cell of its own */
function Stat({ label, value, tone, sub }: { label: string; value: string; tone?: Tone; sub: string }): UiNode {
  return (
    <Column gap={2} style={s.grow}>
      <Line style={[s.small, s.muted]}>{label}</Line>
      <Line style={[s.large, s.bold, TONE[tone ?? "ink"]]}>{value}</Line>
      <Line style={[s.small, s.muted]}>{sub}</Line>
    </Column>
  );
}

function Header({ snap, paused, setPaused }: { snap: ModsSnapshot; paused: boolean; setPaused: (p: boolean) => void }): UiNode {
  const budget = snap.budget, all = snap.totalMs + (snap.nativeMs ?? 0);
  let faults = 0, warnings = 0, heap = 0, most = 0, stopped = 0;
  for (const m of snap.mods) {
    faults += m.faults, warnings += m.warnings, heap += m.heapBytes, most = Math.max(most, m.maxMs);
    if (broken(m))
      stopped++;
  }
  const native = snap.mods.some((m) => m.native);
  return (
    <Box style={[s.header, s.pane]}>
      <Column gap={4} style={s.name}>
        <Line style={s.bold}>{TITLE}</Line>
        <Line style={[s.small, paused ? s.warn : s.muted]}>{paused ? "Paused: numbers held" : "Live: 4 reads a second"}</Line>
      </Column>
      <Button label={paused ? "Resume" : "Pause"} style={s.pause}
        help="Holds the numbers still, or reads them again four times a second" onPress={() => setPaused(!paused)}>
        {paused ? "Resume" : "Pause"}
      </Button>
      <Divider vertical />
      <Stat label="Scripts this frame" value={ms(all)}
        tone={all > budget.allWarnMs ? "danger" : all > budget.allWarnMs / 2 ? "warn" : "good"}
        sub={`of ${budget.allWarnMs} ms for all mods`} />
      <Stat label="Over a second" value={ms(snap.averageMs)} tone={timeTone(snap.averageMs, budget)}
        sub={`a mod's most ${ms(most)}`} />
      {native ? <Stat label="Native this frame" value={ms(snap.nativeMs ?? 0)} tone={timeTone(snap.nativeMs ?? 0, budget)}
        sub="not stopped for time" /> : null}
      <Stat label="Mods running" value={`${snap.running} of ${snap.mods.length}`} tone={stopped ? "danger" : "ink"}
        sub={stopped ? `${stopped} stopped or failed` : "none stopped"} />
      <Stat label="Faults" value={String(faults)} tone={faults ? "danger" : "good"}
        sub={`${plural(warnings, "frame")} over ${budget.frameWarnMs} ms`} />
      <Stat label="Heap" value={kb(heap)} sub="scripts together" />
    </Box>
  );
}

// ---- Mods: the table ----

/** A column's title: a press sorts by it, the next turns the order round, the next is the load order again; an arrow says
 *  the direction (down: the most first) */
function HeaderCell({ c, view, set }: { c: ColumnDef; view: View; set: SetView }): UiNode {
  const on = view.sort === c.key;
  const what = c.title === "1 s" ? "the time over a second" : c.title.toLowerCase();
  return (
    <Button label={c.title} style={[c.width ? null : s.modCell, s.headCell]}
      help={on ? `Sorted by ${what}, ${view.desc ? "the most" : "the least"} first; again turns the order round`
        : `Sort by ${what}`}
      onPress={() => set(!on ? { sort: c.key, desc: c.desc } : view.desc === c.desc ? { desc: !c.desc }
        : { sort: "order", desc: false })}>
      <Line style={[s.grow, s.small, on ? s.bold : null, c.number ? s.end : null]}>{c.title}</Line>
      {on ? <Icon name={view.desc ? "arrow-down" : "arrow-up"} style={s.icon} /> : null}
    </Button>
  );
}

/** A number in a cell: one line, its right edge on the cell's */
function Num({ style, tone, bold, children }: { style?: StyleRef; tone?: Tone; bold?: boolean; children: string }): UiNode {
  return <Line style={[style, s.small, s.end, bold ? s.bold : null, TONE[tone ?? "ink"]]}>{children}</Line>;
}

function ModRow({ mod, name, budget, selected }: { mod: InspectedMod; name: string; budget: Budget; selected: boolean }): UiNode {
  const own = modMs(mod);
  return (
    <Grid columns={TRACKS} gap={CELL_GAP} align="center" style={s.cells}>
      <Line style={[s.modCell, s.small, selected || mod.system ? s.bold : null, selected ? s.accent : s.ink]}>{name}</Line>
      <Box>
        <Badge tone={stateTone(mod)}>{STATE_SHORT[mod.state] ?? STATE_WORDS[mod.state] ?? mod.state}</Badge>
      </Box>
      <Num tone={timeTone(own, budget)}>{mod.state === "running" || mod.native ? ms(own) : "-"}</Num>
      <Num tone={timeTone(mod.averageMs, budget)}>{mod.state === "running" ? ms(mod.averageMs) : "-"}</Num>
      <Num tone={mod.maxMs > budget.frameFaultMs ? "danger" : "muted"}>{mod.maxMs ? ms(mod.maxMs) : "-"}</Num>
      <Bar value={mod.budgetUsed}
        tone={mod.budgetUsed * budget.frameFaultMs > budget.frameWarnMs ? "danger" : "accent"} />
      <Num tone={mod.faults ? "danger" : mod.warnings ? "warn" : "muted"}>{`${mod.faults} / ${mod.warnings}`}</Num>
      <Num tone="muted">{mod.heapBytes ? kb(mod.heapBytes) : "-"}</Num>
    </Grid>
  );
}

function Table({ snap, view, set, chosen }: { snap: ModsSnapshot; view: View; set: SetView; chosen: string }): UiNode {
  const rows = useMemo(() => sortMods(snap.mods, view.sort, view.desc), [snap.mods, view.sort, view.desc]);
  const shown = useMemo(() => shownNames(snap.mods), [snap.mods]);
  const at = Math.max(0, rows.findIndex((m) => m.id === chosen));
  // (one render while the names, budget and choice are the same: a row whose mod did not change is not drawn again)
  const budget = snap.budget;
  const render = useMemo(() => (m: InspectedMod) =>
    <ModRow mod={m} name={shown.get(m.id) ?? m.name} budget={budget} selected={m.id === chosen} />, [shown, budget, chosen]);
  let faults = 0, warnings = 0, heap = 0, most = 0;
  for (const m of snap.mods)
    faults += m.faults, warnings += m.warnings, heap += m.heapBytes, most = Math.max(most, m.maxMs);
  const all = snap.totalMs + (snap.nativeMs ?? 0);
  return (
    <Box style={[s.table, s.pane]}>
      <Grid columns={TRACKS} gap={CELL_GAP} align="center" style={s.headCells}>
        {COLUMNS.map((c) => <HeaderCell key={c.key} c={c} view={view} set={set} />)}
      </Grid>
      {rows.length ? (
        <List items={rows} itemSize={ROW} keyOf={(m) => m.id} selected={at} style={s.rows} focusKey="mods" autoFocus
          help="The mod shown beside the table" onChange={(_i, m) => set({ mod: m.id })} onPress={(m) => set({ mod: m.id })}
          render={render} />
      ) : <Box style={s.rows}><Line style={s.muted}>No mods.</Line></Box>}
      <Divider />
      <Grid columns={TRACKS} gap={CELL_GAP} align="center" style={s.cells}>
        <Line style={[s.modCell, s.small, s.bold]}>{`All ${plural(snap.mods.length, "mod")}`}</Line>
        <Line style={[s.small, s.muted]}>{snap.nativeMs ? `native ${ms(snap.nativeMs)}` : ""}</Line>
        <Num bold tone={all > budget.allWarnMs ? "danger" : "ink"}>{ms(all)}</Num>
        <Num bold>{ms(snap.averageMs)}</Num>
        <Num tone="muted">{most ? ms(most) : "-"}</Num>
        <Bar value={snap.totalMs / budget.allWarnMs}
          tone={snap.totalMs > budget.allWarnMs ? "danger" : "accent"} />
        <Num tone={faults ? "danger" : "muted"}>{`${faults} / ${warnings}`}</Num>
        <Num tone="muted">{kb(heap)}</Num>
      </Grid>
      <Line style={[s.small, s.muted]}>
        {`Faults / frames over ${budget.frameWarnMs} ms. The totals' bar: of the ${budget.allWarnMs} ms all mods may take.`}
      </Line>
    </Box>
  );
}

// ---- Mods: the mod chosen ----

/** A button of the mod pane: its label its name too */
function PaneButton({ label, help, onPress }: { label: string; help: string; onPress: () => void }): UiNode {
  return <Button label={label} help={help} style={s.button} onPress={onPress}>{label}</Button>;
}

/** The buttons a mod's state allows: Restart, Turn off or on (never the inspector's own, nor a required mod off), Reload */
function actionsOf(mod: InspectedMod): UiNode[] {
  const on = mod.state !== "off";
  const out: UiNode[] = [];
  if (mod.canRestart)
    out.push(<PaneButton key="restart" label="Restart" help="Starts it again" onPress={() => void restart(mod.id)} />);
  if (mod.id !== self && !(on && mod.required))
    out.push(<PaneButton key="switch" label={on ? "Turn off" : "Turn on"} help="Its switch in the Mods tab"
      onPress={() => void setEnabled(mod.id, !on)} />);
  if (mod.canReload)
    out.push(<PaneButton key="reload" label="Reload" help="Loads its files again" onPress={() => void reload(mod.id)} />);
  return out;
}

/** A heading in the mod pane: the accent, not a Section's large title */
const Heading = ({ text }: { text: string }): UiNode => <Line style={[s.bold, s.accent]}>{text}</Line>;

/** A number in a cell of its own: its label, its value, and a bar or a line under it */
function Tile({ label, value, tone, bar, sub }:
  { label: string; value: string; tone?: Tone; bar?: [number, BarTone]; sub?: string }): UiNode {
  return (
    <Box style={[s.tile, s.pane]}>
      <Line style={[s.small, s.muted]}>{label}</Line>
      <Line style={[s.bold, TONE[tone ?? "ink"]]}>{value}</Line>
      {bar ? <Bar value={bar[0]} tone={bar[1]} style={s.trackWide} /> : null}
      {sub ? <Line style={[s.small, s.muted]}>{sub}</Line> : null}
    </Box>
  );
}

/** A slow frame's bars: its part's name, its bar and its time, the table's Budget and Heap columns wide */
const SLOW_TRACKS = ["1fr", COLUMN.budgetUsed.width, COLUMN.heapBytes.width] as const;

function Breakdown({ slow }: { slow: SlowFrame }): UiNode {
  const total = Math.max(slow.wallMs, 0.001);
  return (
    <Column gap={6}>
      <Text style={s.small}>{`${ms(slow.cpuMs)} of CPU, ${ms(slow.wallMs)} on the wall clock; `
        + (slow.pageFaults === null ? "major page faults not counted here" : plural(slow.pageFaults, "major page fault"))}</Text>
      {slowBars(slow).map((bar, i) => (
        <Grid key={i} columns={SLOW_TRACKS} gap={CELL_GAP} align="center">
          <Line style={s.small}>{bar.label}</Line>
          <Bar value={bar.ms / total} tone={bar.tone} />
          <Num tone="muted">{ms(bar.ms)}</Num>
        </Grid>
      ))}
    </Column>
  );
}

/** The graph of a mod's last frames, its marked frame and the one under the mouse: a component of its own, so a hover
 *  renders it alone */
function FrameGraph({ mod, budget }: { mod: InspectedMod; budget: Budget }): UiNode {
  const [cursor, setCursor] = useState(0);
  const [size, onLayout, hover, onPointer] = useGraph({ width: 800, height: GRAPH_H }, setCursor);
  const n = mod.history.length;
  const ago = Math.min(cursor, Math.max(0, n - 1));
  let slowest = 0;
  for (let k = 1; k < n; k++)
    if ((mod.history[n - 1 - k] ?? 0) > (mod.history[n - 1 - slowest] ?? 0))
      slowest = k;
  const at = (k: number): number => mod.history[n - 1 - k] ?? 0;
  return (
    <Column gap={8}>
      <Heading text="Its last frames" />
      <Canvas style={s.graph} onLayout={onLayout} onPointer={onPointer}
        onDraw={(d) => drawFrames(d, size, mod.history, budget, ago, hover)} />
      {n ? (
        <Box style={s.controls}>
          <Slider label="Frames ago" style={s.grow} min={0} max={Math.max(1, n - 1)} step={1} value={ago}
            help="The frame the graph marks: 0 is the newest (a click on the graph marks one too)"
            onChange={(v) => setCursor(Math.round(v))} />
          <PaneButton label="Slowest" help="Marks the slowest of these frames" onPress={() => setCursor(slowest)} />
          <PaneButton label="Newest" help="Marks the newest frame" onPress={() => setCursor(0)} />
        </Box>
      ) : null}
      {n ? <Text style={s.small}>{`${ago ? plural(ago, "frame") + " ago" : "The newest frame"}: ${ms(at(ago))}; the slowest `
        + `of the last ${n}: ${ms(at(slowest))}` + (slowest ? `, ${plural(slowest, "frame")} ago` : ", the newest")}</Text>
        : null}
    </Column>
  );
}

function Detail({ mod, budget, view, set, tick, logsOf }:
  { mod: InspectedMod; budget: Budget; view: View; set: SetView; tick: number; logsOf: LogsOf }): UiNode {
  const lines = useMemo(() => logsOf(mod.id).filter((l) => LEVEL_RANK[l.level] >= view.level)
    .map((l): LogRow => ({ mod: mod.id, name: mod.name, frame: l.frame, level: l.level, text: l.text })),
  [tick, mod.id, view.level]);
  const actions = actionsOf(mod);
  const slow = mod.lastSlow;
  const used: BarTone = mod.budgetUsed * budget.frameFaultMs > budget.frameWarnMs ? "danger" : "accent";
  return (
    <Column gap={16}>
      <Row gap={12} align="center">
        <Column gap={2} style={s.grow}>
          <Line style={[s.bold, s.large]}>{`${mod.name} ${mod.version}`}</Line>
          <Line style={[s.small, s.muted]}>{mod.id + (mod.system ? " (built in)" : "")}</Line>
        </Column>
        {/* (its own room, so a long name is cut before its state is) */}
        <Box style={s.stateBox}><Badge tone={stateTone(mod)}>{STATE_WORDS[mod.state] ?? mod.state}</Badge></Box>
      </Row>
      {actions.length ? <Row gap={CELL_GAP}>{actions}</Row> : null}
      {mod.why ? <Text style={[s.small, mod.state === "running" ? s.muted : s.danger]}>{mod.why}</Text> : null}
      {mod.lastFault ? <Text style={[s.small, s.danger]}>{"Last fault: " + mod.lastFault}</Text> : null}
      <Grid columns={4} gap={10}>
        <Tile label="This frame" value={ms(mod.frameMs)} tone={timeTone(mod.frameMs, budget)} />
        <Tile label="Over a second" value={ms(mod.averageMs)} tone={timeTone(mod.averageMs, budget)} />
        <Tile label="The most" value={ms(mod.maxMs)} tone={mod.maxMs > budget.frameFaultMs ? "danger" : "ink"} />
        <Tile label="Budget used" value={`${Math.round(mod.budgetUsed * 100)}% of ${budget.frameFaultMs} ms`}
          bar={[mod.budgetUsed, used]} />
        <Tile label="Heap" value={kb(mod.heapBytes)} sub={`of ${kb(mod.heapLimit)}`}
          bar={[mod.heapLimit ? mod.heapBytes / mod.heapLimit : 0, mod.heapBytes > mod.heapLimit * 0.8 ? "danger" : "accent"]} />
        <Tile label="Collector" value={ms(mod.gcMs)} sub={plural(mod.gcRuns, "run")} />
        <Tile label="Faults" value={String(mod.faults)} tone={mod.faults ? "danger" : "ink"} />
        <Tile label="Slow frames" value={String(mod.warnings)} tone={mod.warnings ? "warn" : "ink"}
          sub={`over ${budget.frameWarnMs} ms`} />
      </Grid>
      <FrameGraph mod={mod} budget={budget} />
      <Grid columns={4} gap={10}>
        <Tile label="Subscriptions" value={String(mod.subscriptions)} />
        <Tile label="UI" value={plural(mod.ui.nodes, "node")} sub={plural(mod.ui.ops, "op")} />
        <Tile label="Claims" value={mod.claims.length ? mod.claims.join(", ") : "none"} />
        <Tile label="Its switch" value={mod.live ? "at once" : "at its next start"} sub="takes effect" />
      </Grid>
      {mod.native ? (
        <Column gap={6}>
          <Heading text="Native code" />
          <Text style={[s.small, mod.native.frameMs > budget.frameWarnMs ? s.danger : s.ink]}>{nativeLine(mod.native)}</Text>
          <Text style={[s.small, s.muted]}>{`${ms(mod.native.totalMs)} since it started. Native code is never stopped `
            + "for its time: this is what it took."}</Text>
        </Column>
      ) : null}
      {mod.sites.length ? (
        <Column gap={6}>
          <Heading text="Its hook sites (last frame)" />
          {mod.sites.map((x, i) => (
            <Text key={i} style={[s.small, x.overBudget ? s.danger : s.ink]}>
              {`${x.name}${x.at && x.at !== x.name ? ` at ${x.at}` : ""}: ${plural(x.hits, "hit")}, ${ms(x.timeMs)}`
                + (x.overBudget ? " (over its 0.5 ms budget)" : "")}
            </Text>
          ))}
        </Column>
      ) : null}
      {slow ? (
        <Column gap={6}>
          <Heading text={`Its last slow frame (frame ${slow.frame}, ${slow.faulted ? "a fault for time" : "over the warning"})`} />
          <Breakdown slow={slow} />
        </Column>
      ) : null}
      <Column gap={8}>
        <Row gap={12} align="center">
          <Box style={s.headingBox}><Heading text="Its log" /></Box>
          <Choice label="Show" style={s.grow} options={LEVELS} value={view.level} onChange={(i) => set({ level: i })} />
        </Row>
        <Box style={s.logBox}><LogLines lines={lines} withMod={false} /></Box>
      </Column>
    </Column>
  );
}

function ModsPage({ snap, view, set, tick, logsOf }:
  { snap: ModsSnapshot; view: View; set: SetView; tick: number; logsOf: LogsOf }): UiNode {
  const mod = chosenOf(snap, view);
  return (
    <Box style={s.across}>
      <Table snap={snap} view={view} set={set} chosen={mod?.id ?? ""} />
      {/* (its right padding holds its scroll bar, clear of its outline and of what scrolls) */}
      <Scroll style={[s.fill, s.pane, s.detail]}>
        {mod ? <Detail key={mod.id} mod={mod} budget={snap.budget} view={view} set={set} tick={tick} logsOf={logsOf} />
          : <Line style={s.muted}>No mods.</Line>}
      </Scroll>
    </Box>
  );
}

// ---- Log ----

function LogPage({ snap, view, set, tick, logsOf, merged, paused }:
  { snap: ModsSnapshot; view: View; set: SetView; tick: number; logsOf: LogsOf; merged: Reads["merged"];
    paused: boolean }): UiNode {
  const mods = snap.mods.slice(0, CHOICES);
  const shown = useMemo(() => shownNames(snap.mods), [snap]);
  const k = mods.findIndex((m) => m.id === view.logMod);
  const modId = logModOf(snap, view);
  // (the lines the timer's read merged for this mod and level; a tab, mod or level switched to shows them at the next
  //  read, a quarter of a second on; paused, they are read and merged here, as nothing else reads)
  const none = useMemo((): LogRow[] => [], []);
  const own = useMemo(() => (paused ? mergeLogs(snap, modId, view.logLevel, logsOf) : none),
    [paused, tick, modId, view.logLevel]);
  const lines = paused ? own
    : merged !== null && merged.modId === modId && merged.level === view.logLevel ? merged.lines : none;
  return (
    <Column gap={8} style={s.fill}>
      <Box style={s.controls}>
        <Choice label="Mod" style={s.grow}
          options={["All mods", ...mods.map((m) => (shown.get(m.id) ?? m.name).slice(0, OPTION))]} value={k + 1}
          onChange={(i) => set({ logMod: i ? mods[i - 1]?.id ?? "" : "" })} />
        <Choice label="Show" style={s.grow} options={LEVELS} value={view.logLevel} onChange={(i) => set({ logLevel: i })} />
      </Box>
      <Line style={[s.small, s.muted]}>{`${plural(lines.length, "line")}, the newest last (each mod keeps its last 50)`}</Line>
      <Box style={[s.logPane, s.pane]}><LogLines lines={lines} withMod={!modId} /></Box>
    </Column>
  );
}

// ---- Frame ----

function FramePage({ snap }: { snap: ModsSnapshot }): UiNode {
  const series = useMemo(() => stackSeries(snap.mods), [snap]);
  const [cursor, setCursor] = useState(0);
  const [size, onLayout, hover, onPointer] = useGraph({ width: 1400, height: 700 }, setCursor);
  let sum = 0;
  for (const x of series)
    sum += valueAt(x, cursor);
  const budget = snap.budget;
  return (
    <Box style={s.across}>
      <Column gap={8} style={s.fill}>
        <Canvas style={s.bigGraph} onLayout={onLayout} onPointer={onPointer}
          onDraw={(d) => drawStacked(d, size, series, budget, cursor, hover)} />
        <Box style={s.controls}>
          <Slider label="Frames ago" style={s.grow} min={0} max={FRAMES - 1} step={1} value={cursor}
            help="The frame whose mods are listed: 0 is the newest (a click on the graph marks one too)"
            onChange={(v) => setCursor(Math.round(v))} />
          <PaneButton label="Newest" help="The newest frame" onPress={() => setCursor(0)} />
        </Box>
      </Column>
      <Box style={[s.legend, s.pane]}>
        <Line style={s.muted}>{cursor ? `${plural(cursor, "frame")} ago` : "The newest frame"}</Line>
        <Line style={[s.title, s.bold, TONE[sum > budget.allWarnMs ? "danger" : sum > budget.frameWarnMs ? "warn" : "ink"]]}>
          {ms(sum)}
        </Line>
        <Line style={[s.small, s.muted]}>the mods' scripts together</Line>
        <Divider />
        {series.length ? series.map((x) => (
          <Box key={x.id || "others"} style={s.legendRow}>
            <Box style={[s.swatch, SWATCH[x.color]]} />
            <Line style={[s.small, s.grow]}>{x.name}</Line>
            <Num tone="muted" style={s.keep}>{ms(valueAt(x, cursor))}</Num>
          </Box>
        )) : <Line style={[s.small, s.muted]}>No mod has run a frame yet.</Line>}
        <Divider />
        <Text style={[s.small, s.muted]}>{`The ${STACKED} mods of the most time over a second by name, the rest together; `
          + `the lines: the ${budget.allWarnMs} ms all mods may take, and a mod's ${budget.frameFaultMs} ms fault.`}</Text>
      </Box>
    </Box>
  );
}

// ---- the window ----

function Inspector({ onClose }: { onClose: () => void }): UiNode {
  const [view, set] = useView();
  const [paused, setPaused] = useState(false);
  const { tick, snap, logsOf, merged } = useReads(view, paused);
  let content: UiNode;
  if (view.page === 0)
    content = <ModsPage snap={snap} view={view} set={set} tick={tick} logsOf={logsOf} />;
  else if (view.page === 1)
    content = <LogPage snap={snap} view={view} set={set} tick={tick} logsOf={logsOf} merged={merged} paused={paused} />;
  else
    content = <FramePage snap={snap} />;
  return (
    <Window title={TITLE} fullscreen closeOn="open" onClose={onClose}>
      <Box style={s.page}>
        <Header snap={snap} paused={paused} setPaused={setPaused} />
        {/* (only the tab shown has its content: the others cost nothing) */}
        <Tabs titles={PAGES} selected={view.page} style={s.fill} onChange={(i) => set({ page: i })}>
          {PAGES.map((title, i) => <Box key={title} style={s.panel}>{i === view.page ? content : null}</Box>)}
        </Tabs>
      </Box>
    </Window>
  );
}

function Corner(): UiNode {
  const tick = useTick(OVERLAY_EVERY, false);
  const snap = useMemo(() => inspect(), [tick]);
  return <Text style={[s.corner, snap.faults ? s.danger : s.muted]}>{summary(snap)}</Text>;
}

// The window: mounted when it opens, with the focus (the player opened it to read it: the game gets no input until it
// closes; Esc, B, its close box or its own key again (closeOn) closes it, and onClose hears it closed), unmounted when it
// closes, so nothing of it runs while it is closed.
let win: Mounted | null = null;
function closeWindow(): void {
  win?.unmount();
  win = null;
}
export function toggleWindow(): void {
  if (win)
    closeWindow();
  else
    win = mount(<Inspector onClose={closeWindow} />, { open: true, focus: true });
}
action("open").pressed.on(toggleWindow);

// The corner line: while its setting is on
let corner: Mounted | null = null;
function showCorner(on: boolean): void {
  if (on && !corner)
    corner = mount(<Corner />, { surface: "hud", id: "corner", title: "Mod inspector's corner line", region: "top-right",
      margin: 12 });
  else if (!on && corner) {
    corner.unmount();
    corner = null;
  }
}
showCorner(settings.get("overlay") === true);
settings.changed.on("overlay", () => showCorner(settings.get("overlay") === true));
