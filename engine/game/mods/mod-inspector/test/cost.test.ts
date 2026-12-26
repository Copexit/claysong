// The mod inspector's cost, over the fake game: its script CPU (game.scriptTime, the runtime's own count, as the game's
// budgets count it) with a full PC's worth of mods, each with its last frames, its log and a slow frame, as the window
// opens, as it reads again four times a second, and as each tab and mod is switched to. The game's budget is 5 ms a
// callback (its UI flush's too); the ceilings here are well under it, on this PC's CPU. `mod test --echo` prints the
// numbers ("inspector cost: ...").

import type { FakeGame, Tests } from "claysong/testing";
import log from "claysong/log";

const TITLE = "Mod inspector";
/** Mods besides the inspector: the built-in ones and a player's few */
const MODS = 36;
/** The ceilings (ms), each frame's. scriptTime sums the frame's callbacks (the timer's reads and the UI flush), as the
 *  window opens, a tab or mod is switched to and it reads again. A steady frame: 1 ms (a read draws only what changed). A switch:
 *  under the fake game a flush renders 24 components (the game's own renders 2 ms of the wall's), so the window's
 *  opening and the Frame tab cost about 8.5 ms a frame on the dev PC quiet; 12 is well over it and under a 2x slowdown */
const SWITCH_MS = 12;
const STEADY_MS = 1;   // (between the reads nothing is drawn: the median frame is an idle one)

const ramp = <T,>(n: number, f: (i: number) => T): T[] => Array.from({ length: n }, (_v, i) => f(i));

/** The most script CPU (ms) in the frames since `from` (an index of game.scriptTime's frames). */
function mostSince(game: FakeGame, from: number): number {
  return Math.max(0, ...(game.scriptTime.frames as number[]).slice(from));
}

/** The middle of the frames' script CPU since `from`: a steady state's, one slow frame of a busy PC left out. */
function medianSince(game: FakeGame, from: number): number {
  const f = [...(game.scriptTime.frames as number[]).slice(from)].sort((a, b) => a - b);
  return f.length ? f[f.length >> 1] : 0;
}

/** Times a switch is measured (the least kept): the code's cost at its least, not what a busy PC adds; a real 2x
 *  slowdown is 2x in every sample */
const SAMPLES = 6;

/** Runs `step`, then `frames` frames: the most script CPU in them */
async function cost(game: FakeGame, frames: number, step: () => void): Promise<number> {
  const from = game.scriptTime.frames.length;
  step();
  await game.frames(frames);
  return mostSince(game, from);
}

/** As cost, SAMPLES times after a warm-up (`back` between them, unmeasured): the least */
async function least(game: FakeGame, frames: number, step: () => void, back: () => void): Promise<number> {
  let out = Infinity;
  for (let k = 0; k <= SAMPLES; k++) {
    back();
    await game.frames(frames);
    const ms = await cost(game, frames, step);
    if (k > 0)
      out = Math.min(out, ms);
  }
  return out;
}

function fakeMods(game: FakeGame): void {
  for (let i = 0; i < MODS; i++) {
    const id = `mooki/mod-${String(i).padStart(2, "0")}`;
    game.fakeMod(id, {});
    game.modStats(id, {
      frameMs: 0.1 + (i % 7) * 0.3, averageMs: 0.2 + (i % 5) * 0.25, maxMs: 1 + (i % 9), warnings: i % 4, faults: i % 3 ? 0 : 1,
      heapBytes: (200 + i * 37) << 10, gcMs: 0.1, gcRuns: i % 6, subscriptions: 3 + (i % 5), ui: { nodes: 40 + i, ops: 300 + i },
      history: ramp(120, (k) => ((k * 7 + i * 13) % 50) / 10), lastFault: i % 3 ? undefined : "a fault in its frame listener",
      lastSlow: { frame: 400 + i, faulted: i % 2 === 0, cpuMs: 6.2, wallMs: 7.4, apiMs: 2.5, apiCalls: 30,
        calls: [{ name: "actors.list", ms: 1.5, count: 3 }, { name: "game.flags.get", ms: 0.6, count: 20 }], gcMs: 0.4, gcRuns: 1,
        ownMs: 4.1, pageFaults: 0 },
      logs: ramp(50, (k) => ({ frame: 100 + k * 3, level: k % 9 === 0 ? "warn" as const : k % 17 === 0 ? "error" as const : "info" as const,
        text: `line ${k} of mod ${i}: something it said about its work, long enough to be cut at the column's end` })),
    });
  }
}

export default {
  "cost: opened with many mods, read again, each tab and mod switched to, under the ceilings": async (game, assert) => {
    fakeMods(game);
    await game.frames(2);
    const steps: string[] = [];
    let switchMost = 0;
    const switched = (what: string, ms: number) => {
      steps.push(`${what} ${ms.toFixed(2)}`);
      switchMost = Math.max(switchMost, ms);
    };
    // (the window opens: its first render, the Mods tab, the first mod beside the table)
    const isOpen = () => game.ui.window(TITLE)?.open === true;
    switched("open", await least(game, 8, () => game.input.tapKey("F8"), () => {
      if (isOpen())
        game.input.tapKey("F8");   // (closed between the samples)
    }));
    await game.frames(2);
    assert.ok(game.ui.window(TITLE)?.open, "the window is open");
    // (steady: four reads a second, each a snapshot and the page drawn again from it)
    let from = game.scriptTime.frames.length;
    await game.frames(120);
    const steady = medianSince(game, from);
    // (each tab, and back to Mods; then other mods beside the table)
    const tabs = game.ui.find({ kind: "Tabs" });
    for (const [i, name] of [[1, "log"], [2, "frame"], [0, "mods"]] as const)
      switched(name, await least(game, 6, () => game.ui.change(tabs, i), () => game.ui.change(tabs, (i + 1) % 3)));
    game.ui.change(tabs, 1);
    await game.frames(6);
    from = game.scriptTime.frames.length;
    await game.frames(60);
    const logSteady = medianSince(game, from);
    game.ui.change(tabs, 0);
    await game.frames(6);
    for (const i of [3, 10, 20])
      switched(`mod ${i}`, await least(game, 6, () => game.ui.change(game.ui.find({ kind: "List", focusKey: "mods" }), i),
        () => game.ui.change(game.ui.find({ kind: "List", focusKey: "mods" }), 0)));
    log.info(`inspector cost: steady ${steady.toFixed(2)} ms (median), the Log tab's ${logSteady.toFixed(2)} (ceiling `
      + `${STEADY_MS}); switched to: ${steps.join(", ")} ms (ceiling ${SWITCH_MS})`);
    const cpuScale = game.cpuScale;   // (measured now, beside the samples: one value for every ceiling)
    assert.ok(steady < STEADY_MS * cpuScale, `a read again's script CPU ${steady.toFixed(2)} ms, under ${(STEADY_MS * cpuScale).toFixed(2)} ms`);
    assert.ok(logSteady < STEADY_MS * cpuScale, `the Log tab's read again ${logSteady.toFixed(2)} ms, under ${(STEADY_MS * cpuScale).toFixed(2)} ms`);
    assert.ok(switchMost < SWITCH_MS * cpuScale, `a switch's script CPU ${switchMost.toFixed(2)} ms, under ${(SWITCH_MS * cpuScale).toFixed(2)} ms`);
  },
} satisfies Tests;
