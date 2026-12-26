// FPS counter's tests, on the fake game (Longshot.exe mod test game/mods/fps-counter): Off draws and asks nothing, each
// level asks the renderer for its detail and draws its lines, the corner and the footer follow the settings, the graph,
// its lines kept in longshot_options.ini under the renderer's old keys, and the script's cost.

import type { FakeGame, FakeStats, Tests, UiDraw } from "claysong/testing";
import log from "claysong/log";
import { now } from "claysong/time";
import { baseText, lowText, msText, rateGrade, steadyRate, Steady } from "../src/counter.ts";
import { graphTop } from "../src/graph.ts";

const huds = (game: FakeGame) => game.ui.tree().filter((r) => r.surface === "hud" && !r.closed);
/** Every draw command of the counter's Canvases (its head, graph and body), in order. */
const ops = (game: FakeGame): UiDraw[] =>
  game.ui.findAll({ kind: "Canvas" }).flatMap((c) => game.ui.canvas(c) as UiDraw[]);
/** The texts the counter's Canvases draw (each once; the number a digit a cell, so its digits joined). */
function texts(game: FakeGame): string[] {
  const seen = new Set<string>();
  let digits = "";
  for (const c of ops(game))
    if (c.op === "text") {
      const s = String(c.text);
      if (/^[0-9]$/.test(s) && c.align === "center")
        digits += s;
      else
        seen.add(s);
    }
  if (digits)
    seen.add(digits);
  return [...seen];
}

const STATS: FakeStats = {
  detail: "dev", fps: 143.6, gameFps: 71.8, frameGeneration: true, frameGenerationBy: "DLSS FG", targetMs: 1000 / 144,
  frameMs: 13.9, lowFps: 50, parts: [6, 2, 0.5, 4, 0.25, 0.75, 0.4], renderThread: [3, 1, 9.9], gpuMs: 8.5,
  shadersBuilt: 3, drawsLeftOut: 0, scroll: 0.5,
  columns: Array.from({ length: 64 }, (_, i) => ({ ms: i % 2 ? 7 : 0, id: i + 1, parts: [4, 1, 0, 2, 0, 0, 0],
    renderThread: [2, 1, 4], marked: i === 63 })),
  dev: ["5.2 of 7.8 GB", "1843, 2.1 GB", "2481", "120", "40", "0", "12.3 MB/s", "2190", "0.10 ms", "0.40 ms", "1.5 MB"],
  vramOver: false, version: "Claysong v2.0.5", cpu: "AMD Ryzen 5 5600X", gpu: "NVIDIA GeForce RTX 3090",
  driver: "NVIDIA 580.0", render: ["Render 2560x1440", "DLSS Quality, DLAA"],
};

export default {
  "the words and numbers": async (_game, assert) => {
    assert.equal(msText(16.66), "16.7 ms");
    assert.equal(msText(120.4), "120 ms");
    assert.equal(lowText(25), "1% low 40.0 ms");
    assert.equal(lowText(0), "1% low -");
    assert.equal(rateGrade(140, 1000 / 144), 0);
    assert.equal(rateGrade(100, 1000 / 144), 1);
    assert.equal(rateGrade(30, 0), 2, "Uncapped: against 60");
    assert.equal(graphTop(1000 / 60, 10), 2000 / 60);
    assert.equal(graphTop(0, 30), 64);
    const st = { frameGeneration: true, gameFps: 71.8, frameGenerationBy: "DLSS FG" } as Parameters<typeof baseText>[0];
    assert.equal(baseText(st), "Base 72, DLSS FG");
  },

  "the number holds on the edge between two, and follows a real change at once": async (_game, assert) => {
    assert.equal(steadyRate(0, 143.6), 144, "the first reading: rounded");
    assert.equal(steadyRate(144, 143.4), 144, "143.4 after 144: held, not 143");
    assert.equal(steadyRate(144, 143.6), 144);
    assert.equal(steadyRate(144, 143.2), 143, "past the hold: moves");
    assert.equal(steadyRate(60, 59.9), 60);
    assert.equal(steadyRate(60, 45.2), 45, "a drop shows at once");
    assert.equal(steadyRate(60, 0), 0, "no rate");
    const k = new Steady();
    const shown = [143.5, 143.4, 143.6, 143.5, 143.45, 143.55].map((r) => k.rate(r));
    assert.deepEqual(shown, [144, 144, 144, 144, 144, 144], "a rate on the edge: one number, no flicker");
  },

  "Off by default: nothing drawn, nothing asked": async (game, assert) => {
    game.frameStats(STATS);
    await game.frames(30);
    assert.equal(huds(game).length, 0);
    assert.equal(game.frameStatsAsked.detail, null, "the renderer measures nothing");
  },

  "FPS: the number alone, read a few times a second, outlined": async (game, assert) => {
    game.frameStats({ ...STATS, frameGeneration: false, detail: "fps" });
    game.setSetting("fps_counter", 1);
    await game.frames(16);
    assert.equal(game.optionsLine("fps_counter"), "1", "kept as fps_counter= in longshot_options.ini");
    assert.equal(huds(game).length, 1);
    assert.deepEqual(game.frameStatsAsked, { detail: "fps", render: false });
    const t = texts(game);
    assert.ok(t.includes("144") && t.includes("FPS"), JSON.stringify(t));
    assert.ok(!t.some((x) => x.endsWith(" ms")), "no frame time at FPS");
    // (four readings a second, not one a frame)
    const before = game.scriptTime.frames.filter((ms) => ms > 0).length;
    await game.frames(60);
    const busy = game.scriptTime.frames.filter((ms) => ms > 0).length - before;
    assert.ok(busy <= 8, "ran in " + busy + " of 60 frames");
  },

  "frame generation: the game's own rate and who makes the frames": async (game, assert) => {
    game.frameStats({ ...STATS, detail: "fps" });
    game.setSetting("fps_counter", 1);
    await game.frames(16);
    assert.ok(texts(game).includes("Base 72, DLSS FG"));
  },

  "Frame time: and the frame time with its 1% low": async (game, assert) => {
    game.frameStats({ ...STATS, detail: "frameTime" });
    game.setSetting("fps_counter", 2);
    await game.frames(16);
    assert.equal(game.frameStatsAsked.detail, "frameTime");
    const t = texts(game);
    assert.ok(t.includes("13.9 ms") && t.includes("1% low 20.0 ms"), JSON.stringify(t));
  },

  "Graph: a line through the columns and the cap's frame time": async (game, assert) => {
    game.frameStats({ ...STATS, detail: "graph" });
    game.setSetting("fps_counter", 3);
    await game.frames(16);
    assert.equal(game.frameStatsAsked.detail, "graph");
    const drawn = ops(game);
    const paths = drawn.filter((o) => o.op === "path");
    assert.ok(paths.some((o) => o.stroke && !o.closed), "the line");
    assert.ok(paths.some((o) => o.fill && o.fillTo), "the area under it, fading to the floor");
    assert.ok(drawn.filter((o) => o.op === "text").every((o) => o.shadow), "every text outlined");
    assert.ok(!drawn.some((o) => o.op === "rect" && o.radius), "no plate, no well");
    assert.ok(texts(game).includes("6.9"), "the cap's frame time beside its line");
    assert.ok(!texts(game).includes("Game"), "no legend before the Breakdown");
  },

  "Breakdown: the legend, the render thread, the GPU": async (game, assert) => {
    game.frameStats({ ...STATS, detail: "breakdown" });
    game.setSetting("fps_counter", 4);
    await game.frames(16);
    const t = texts(game);
    for (const want of ["Game", "Waiting on", "Render thread", "Recording", "GPU time", "8.5 ms  61%", "Shaders built", "3"])
      assert.ok(t.includes(want), want + ": " + JSON.stringify(t));
    assert.ok(!t.includes("VRAM"), "the counters are Dev's");
  },

  "Dev: the counters the details page leaves on, and the footer": async (game, assert) => {
    game.frameStats(STATS);
    game.setSetting("fps_counter", 5);
    game.setSetting("draws_line", false);
    // (the whole detail at the texts' readings, four a second; the graph's between them)
    const asked = new Set<string>();
    for (let f = 0; f < 20; f++) {
      await game.frames(1);
      asked.add(JSON.stringify(game.frameStatsAsked));
    }
    assert.ok(asked.has(JSON.stringify({ detail: "dev", render: true })), [...asked].join(" "));
    const t = texts(game);
    for (const want of ["VRAM", "5.2 of 7.8 GB", "Write-backs", "Claysong v2.0.5", "NVIDIA GeForce RTX 3090",
      "Render 2560x1440"])
      assert.ok(t.includes(want), want + ": " + JSON.stringify(t));
    assert.ok(!t.includes("2481"), "the Draws line turned off");
    assert.equal(game.optionsLine("draws_line"), "0");
  },

  "Dev with DLSS 5 running: NR time under GPU time, NR VRAM under the VRAM line; none without it": async (game, assert) => {
    game.frameStats({ ...STATS, nr: ["1.8 ms", "0.42 GB"] });
    game.setSetting("fps_counter", 5);
    await game.frames(16);
    let t = texts(game);
    for (const want of ["NR time", "1.8 ms", "NR VRAM", "0.42 GB"])
      assert.ok(t.includes(want), want + ": " + JSON.stringify(t));
    assert.ok(t.indexOf("GPU time") < t.indexOf("NR time") && t.indexOf("VRAM") < t.indexOf("NR VRAM"), JSON.stringify(t));
    game.setSetting("vram_line", false);
    await game.frames(16);
    t = texts(game);
    assert.ok(t.includes("NR time") && !t.includes("NR VRAM"), "the VRAM line off: its DLSS 5 line too");
    game.frameStats({ ...STATS, nr: ["1.8 ms", "0.42 GB"], detail: "breakdown" });
    game.setSetting("fps_counter", 4);
    await game.frames(16);
    assert.ok(!texts(game).includes("NR time"), "below Dev: none");
    game.frameStats(STATS);
    game.setSetting("fps_counter", 5);
    game.setSetting("vram_line", true);
    await game.frames(16);
    t = texts(game);
    assert.ok(t.includes("VRAM") && !t.includes("NR time") && !t.includes("NR VRAM"), "DLSS 5 not running: none");
  },

  "the version and hardware at every level, the CPU and GPU lines off": async (game, assert) => {
    game.frameStats({ ...STATS, detail: "fps" });
    game.setSetting("fps_counter", 1);
    game.setSetting("version_and_hardware_at_every_level", true);
    game.setSetting("cpu_and_gpu_lines", false);
    await game.frames(16);
    const t = texts(game);
    assert.ok(t.includes("Claysong v2.0.5") && !t.includes("AMD Ryzen 5 5600X"), JSON.stringify(t));
  },

  "the corner and back to Off": async (game, assert) => {
    game.frameStats(STATS);
    game.setSetting("fps_counter", 2);
    game.setSetting("fps_counter_position", 3);
    await game.frames(16);
    const [hud] = huds(game);
    const box = game.ui.layout({ ...hud.node, mod: hud.mod });
    assert.ok(box.x < 100 && box.y > 540, "bottom left: " + JSON.stringify(box));
    game.setSetting("fps_counter", 0);
    await game.frames(16);
    assert.equal(huds(game).length, 0);
    game.frameStatsAsked;   // (forget the last ask)
    await game.frames(30);
    assert.equal(game.frameStatsAsked.detail, null, "Off asks nothing");
  },

  "it stays while the game hides its own HUD (cutscenes, movies)": async (game, assert) => {
    game.frameStats(STATS);
    game.setSetting("fps_counter", 1);
    await game.frames(16);
    const [hud] = huds(game);
    assert.equal((hud as { hideWithGame?: boolean }).hideWithGame, false);
  },

  "no renderer: nothing drawn": async (game, assert) => {
    game.frameStats(null);
    game.setSetting("fps_counter", 1);
    await game.frames(10);
    assert.equal(huds(game).length, 0);
  },

  "the strip slides at one speed across its whole width, its ends too, through every redraw": async (game, assert) => {
    // (each frame the renderer's columns on the slot grid of the present clock; the line's points' screen x sampled:
    //  every point a whole number of columns from one origin moving a column's width a slot, the ends covered)
    const SLOT = 62.5;
    const feed = () => {
      const t = now(), slot = Math.floor(t / SLOT);
      game.frameStats({ ...STATS, detail: "graph", slotAt: slot * SLOT, scroll: (t - slot * SLOT) / SLOT,
        columns: Array.from({ length: 64 }, (_, i) => ({ ms: 6 + ((slot - 63 + i) % 3), id: slot - 63 + i + 1,
          parts: [4, 1, 0, 2, 0, 0, 0], renderThread: [2, 1, 4], marked: false })) });
    };
    game.setSetting("fps_counter", 3);
    for (let f = 0; f < 40; f++) {
      feed();
      await game.frames(1);
    }
    let checked = 0, origin = NaN;
    for (let f = 0; f < 90; f++) {
      feed();
      await game.frames(1);
      const t = now();
      for (const canvas of game.ui.findAll({ kind: "Canvas" }) as any[]) {
        const box = canvas.parent;
        if (!box)
          continue;
        const line = (game.ui.canvas(canvas) as UiDraw[]).find((o: any) => o.op === "path" && Array.isArray(o.stroke) && o.stroke[1] > 0.8) as any;   // (the green line, linear light)
        if (!line)
          continue;
        const at = game.ui.layout(canvas), shift = game.ui.look(box).translate[0];
        const xs: number[] = (line.points as number[][]).map((q) => at.x + shift + q[0]);
        const cw = xs[1] - xs[0], gw = cw * 64, v = cw / SLOT;   // (its columns' width: the canvas's laid out whole)
        const bx = { x: at.x + cw };   // (the clipped box: the strip starts a column left of it)
        // (the origin: where a column's centre would be at the clock's zero, by the same slide; one for all frames)
        const o = ((xs[0] + v * t) % cw + cw) % cw;
        if (Number.isNaN(origin))
          origin = o;
        const d = Math.min(Math.abs(o - origin), cw - Math.abs(o - origin));
        assert.ok(d < 0.05, `frame ${f}: the strip ${d.toFixed(3)} px off its one slide`);
        for (let k = 1; k < xs.length; k++)
          assert.ok(Math.abs(xs[k] - xs[k - 1] - cw) < 0.01, `frame ${f}: a column's width between points`);
        assert.ok(xs[0] <= bx.x + cw / 2 + 0.05, `frame ${f}: the tail reaches the left edge (${(xs[0] - bx.x).toFixed(2)})`);
        assert.ok(xs[xs.length - 1] >= bx.x + gw - cw / 2 - 0.05, `frame ${f}: the head reaches the right edge (${(xs[xs.length - 1] - bx.x - gw).toFixed(2)} of ${cw}, ${xs.length} points, t ${(t % SLOT).toFixed(1)})`);
        checked++;
      }
    }
    assert.ok(checked >= 80, "the line sampled every frame: " + checked);
    assert.deepEqual(game.faults, []);
  },

  "the graph's columns by their frames' times, readings far apart, stalls: the slide a number in range, no fault":
  async (game, assert) => {
    // (a column's id is its frame's time in ns, an empty column's 0; readings a slot or more apart, and a long stall)
    let at = 0;
    const play = async (frames: number, every: number) => {
      for (let f = 0; f < frames; f++, at += every) {
        const first = Math.floor(at / 4);
        game.frameStats({ ...STATS, scroll: (at % 4) / 4, columns: Array.from({ length: 64 }, (_, i) => ({
          ms: (first + i) % 5 ? 8 : 0, id: (first + i) % 5 ? 1_700_000_000_000_000 + (first + i) * 62_500_000 + 77 : 0,
          parts: [3, 1, 0.5, 1, 0.25, 0.25, 0.5], renderThread: [2, 1, 3], marked: false })) });
        await game.frames(1);
      }
    };
    game.setSetting("fps_counter", 4);
    await play(40, 1);
    await play(40, 7);
    await game.frames(300);
    await play(40, 3);
    assert.deepEqual(game.faults, [], "no fault: every translate a number within the graph");
    for (const n of game.ui.findAll({ kind: "Box" }) as any[]) {
      const x = game.ui.look(n)?.translate?.[0];
      if (typeof x === "number")
        assert.ok(Number.isFinite(x) && Math.abs(x) <= 16384, "a slide a number in range: " + x);
    }
  },

  "every frame well under the script budget: Dev at Large, the most columns, frame generation": async (game, assert) => {
    // (the worst real case: every view's commands at the largest size, the 64 columns all frames with every part and
    //  the render thread's lane, the Dev lines and the footer. scriptTime is the runtime's own count of the mod's
    //  script time each frame, on the OS's thread CPU clock. Every frame, its first drawings and a change of level and
    //  size among them, must stay under 2 ms (a callback may run 5; the real game ran this mod's flush up to 2.5x the
    //  fake game's time, so 2 here is under 5 there), times game.cpuScale (how much slower this PC runs a fixed piece
    //  of work now than the dev PC did quiet, at least 1). The least of SAMPLES runs' worst frames, so a busy PC's slow
    //  frame is not the mod's)
    // (the window's size is not the script's: it draws in virtual px, and the game scales its triangles to 3840x2160)
    // (the graph as in play: a column moves on every 4 frames (62.5 ms at 60 fps), the scroll sliding between)
    let at = 0;
    const playing = async (frames: number) => {
      for (let f = 0; f < frames; f++, at++) {
        const first = Math.floor(at / 4);
        game.frameStats({ ...STATS, scroll: (at % 4) / 4, columns: Array.from({ length: 64 }, (_, i) => ({
          ms: 6 + ((first + i) % 7) * (first + i === 70 ? 9 : 1), id: first + i + 1,
          parts: [3, 1, 0.5, 1, 0.25, 0.25, 0.5], renderThread: [2, 1, 3], marked: (first + i) % 9 === 0 })) });
        await game.frames(1);
      }
    };
    await playing(1);
    game.setSetting("fps_counter_size", 3);
    const SAMPLES = 5;
    let worst = Infinity, steady = 0;
    for (let k = 0; k < SAMPLES; k++) {
      game.setSetting("fps_counter", 0);
      await playing(4);
      const from = game.scriptTime.frames.length;
      for (const level of [5, 4, 3, 5]) {   // (each view's first drawings too)
        game.setSetting("fps_counter", level);
        await playing(30);
      }
      await playing(90);
      const frames = (game.scriptTime.frames as number[]).slice(from);
      worst = Math.min(worst, Math.max(0, ...frames));
      const sorted = [...frames].sort((a, b) => a - b);
      steady = Math.max(steady, sorted[sorted.length >> 1]);
    }
    const cpuScale = game.cpuScale;
    log.info(`fps-counter cost: the worst frame ${worst.toFixed(2)} ms (the least of ${SAMPLES}; ceiling 2), the median `
      + `frame ${steady.toFixed(2)} ms; x${cpuScale.toFixed(2)} (cpuScale)`);
    // (a debug build's script engine is several times slower than the release's: the ceiling is the release's cost,
    //  so it holds only in an optimised build; the numbers are logged either way)
    if (game.optimized)
      assert.ok(worst < 2 * cpuScale, `a frame at ${worst} ms (x${cpuScale.toFixed(2)})`);
  },
} satisfies Tests;
