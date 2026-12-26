// Sparkline's tests, on the fake game: the columns read by their slot's start, drawn by the script itself (redraw,
// bulk commands) only when they change, the game sliding them by the present clock with no script a frame, and the
// cost of a redraw.

import type { FakeGame, Tests } from "claysong/testing";

const columns = (n: number) => Array.from({ length: 64 }, (_, i) => ({ ms: 10 + ((n + i) % 5), id: n + i + 1 }));
type Op = { op: string; points?: number[][]; stroke?: unknown; closed?: boolean };
const paths = (game: FakeGame) => game.ui.findAll({ kind: "Canvas" })
  .flatMap((c) => game.ui.canvas(c) as Op[]).filter((c) => c.op === "path");
const lines = (game: FakeGame) => paths(game).filter((p) => p.stroke && !p.closed);
const slid = (game: FakeGame) => game.ui.findAll({ kind: "Box" })
  .map((b) => game.ui.look(b).translate[0]).find((x) => x !== 0) ?? 0;

export default {
  "the columns as bars and a line, sliding by real time": async (game, assert) => {
    game.frameStats({ detail: "graph", fps: 60, columns: columns(0), scroll: 0 });
    await game.frames(4);
    assert.equal(lines(game).length, 1, "one line");
    assert.ok(lines(game)[0].points!.length >= 60, "a point a complete column");
    assert.ok(paths(game).some((p) => p.closed), "the bars, one shape");
    // (no script between columns: the slide is the game's, by the clock)
    const a = slid(game);
    await game.frames(2);
    const b = slid(game);
    assert.ok(b < a, `slides left as time passes: ${a} then ${b}`);
  },

  "a new column draws it again; none, nothing": async (game, assert) => {
    game.frameStats({ detail: "graph", fps: 60, columns: columns(0), scroll: 0 });
    await game.frames(4);
    const commits = game.ui.commits;
    await game.frames(6);
    assert.equal(game.ui.commits, commits, "the same columns: nothing sent");
    const before = JSON.stringify(lines(game)[0].points);
    game.frameStats({ detail: "graph", fps: 60, columns: columns(1), scroll: 0 });   // (its slot now: newer)
    await game.frames(6);
    assert.notEqual(JSON.stringify(lines(game)[0].points), before, "a new column: drawn again");
  },

  "a redraw of 64 bars and the line costs under 0.2 ms of script": async (game, assert) => {
    // (a new column every 4 frames; the least of 5 runs' worst frame, times cpuScale: a busy PC's slow frame is not
    //  the mod's)
    let worst = Infinity;
    for (let run = 0, k = 0; run < 5; run++) {
      const from = game.scriptTime.frames.length;
      for (let f = 0; f < 40; f++, k++) {
        game.frameStats({ detail: "graph", fps: 60, columns: columns(k >> 2), scroll: 0 });
        await game.frames(1);
      }
      worst = Math.min(worst, Math.max(0, ...(game.scriptTime.frames as number[]).slice(from)));
    }
    assert.ok(worst < 0.2 * game.cpuScale, `the worst frame ${worst.toFixed(3)} ms (x${game.cpuScale.toFixed(2)})`);
  },
} satisfies Tests;
