// The mod inspector's tests, run with `Longshot.exe mod test game/mods/mod-inspector` over the fake game, which lays the
// mod's UI out as the game does (game.ui). The fake game times nothing: a test sets the numbers inspect() gives
// (game.modStats, a stand-in's log lines too), and reads what the mod's mods.control calls asked (game.controls). It
// trusts this mod as a system mod by its folder, game/mods/. The UI shows from the end of a frame; what the player does
// reaches the mod at its next frame. TypeScript, compiled on the fly by `mod test`, as src/ is.

import type { FakeGame, Tests, UiDraw, UiTreeNode, UiQuery } from "claysong/testing";

const TITLE = "Mod inspector";

/** The player presses the inspector's key (F8) once: the window opens at that frame's end (or, while the game has the
 *  input, closes) */
async function pressKey(game: FakeGame): Promise<void> {
  await game.frames(1);
  game.input.holdKey("F8");
  await game.frames(1);
  game.input.releaseKey("F8");
  await game.frames(2);
  await drawn(game);
}

/** More frames until the window is drawn whole: a big page takes a few (a flush renders a slice of its components),
 *  done once nothing is left to render and a frame commits nothing */
async function drawn(game: FakeGame): Promise<void> {
  for (let i = 0; i < 60; i++) {
    const c = game.ui.commits;
    await game.frames(1);
    if (game.ui.commits === c && !game.ui.pending)
      return;
  }
}

/** Opens the window: it takes the input as it opens */
const open = pressKey;

/** The player closes it (its close box): closed at once, and the mod unmounts it at its next frame */
async function close(game: FakeGame): Promise<void> {
  game.ui.close(TITLE);
  await game.frames(2);
}

const TABLE: UiQuery = { kind: "List", focusKey: "mods" };
/** The window's root node, or it throws */
function root(game: FakeGame): UiTreeNode {
  const w = game.ui.window(TITLE);
  const r = w && w.open ? game.ui.nodes("window").find((n) => n.parent === 0 && n.id === w.root) : undefined;
  if (!r)
    throw new Error("no inspector open");
  return r;
}
const windowText = (game: FakeGame): string => game.ui.text(root(game));
const listText = (game: FakeGame): string => game.ui.text(game.ui.find(TABLE));
const stored = (game: FakeGame): Record<string, unknown> =>
  ((game.storedData("global") ?? {}) as Record<string, Record<string, unknown>>).view ?? {};
const texts = (draw: UiDraw[]): string[] => draw.flatMap((c) => (c.op === "text" ? [String(c.text)] : []));
const hudText = (game: FakeGame): string =>
  game.ui.nodes("hud").filter((n) => n.parent === 0).map((n) => game.ui.text(n)).join(" ");
/** A button by its label (the kit's Button: a Pressable) */
const button = (game: FakeGame, label: string): UiTreeNode => game.ui.find({ kind: "Pressable", label });
/** The player presses a button by its label, wherever it is scrolled to */
async function pressButton(game: FakeGame, label: string): Promise<void> {
  game.ui.activate(button(game, label));
  await game.frames(2);
  await drawn(game);
}
/** Shows a tab: 0 Mods, 1 Log, 2 Frame */
async function tab(game: FakeGame, i: number): Promise<void> {
  game.ui.change(game.ui.find({ kind: "Tabs" }), i);
  await game.frames(2);
  await drawn(game);
  await nextRead(game);
}

/** The next of the window's reads (four a second: the Log tab's lines are read and merged in it), and the page drawn */
async function nextRead(game: FakeGame): Promise<void> {
  await game.frames(16);
  await drawn(game);
}
/** Chooses the table's row i (0: the inspector itself, the system mods first): the mod shown beside it */
async function choose(game: FakeGame, i: number): Promise<void> {
  game.ui.change(game.ui.find(TABLE), i);
  await game.frames(2);
  await drawn(game);
}
/** A control given a value (a Slider's, a Choice's) and the frames for the mod to hear it */
async function set(game: FakeGame, query: UiQuery, value: number): Promise<void> {
  game.ui.change(game.ui.find(query), value);
  await game.frames(2);
  await drawn(game);
  await nextRead(game);
}

const ramp = (n: number, f: (i: number) => number): number[] => Array.from({ length: n }, (_v, i) => f(i));
const SLOW = { frame: 40, faulted: true, cpuMs: 9.1, wallMs: 14.8, apiMs: 9.8, apiCalls: 12,
  calls: [{ name: "actors.list", ms: 7.5, count: 3 }, { name: "game.flags.get", ms: 1.5, count: 8 }], gcMs: 1, gcRuns: 2,
  ownMs: 4, pageFaults: 3 };
/** The sort a column's header says: "most" (the most first), "least", or null (not sorted by it) */
const sortOf = (game: FakeGame, title: string): string | null => {
  const help = String(button(game, title).props?.help ?? "");
  return /the most first/.test(help) ? "most" : /the least first/.test(help) ? "least" : null;
};
/** Whether a node, or one under it, is an Icon (a header cell's sort arrow) */
const hasIcon = (n: UiTreeNode): boolean => n.kind === "Icon" || (n.children ?? []).some(hasIcon);
/** The frame (frames ago) at x of a graph `w` wide: the plot between the scale's 64 px at its left and 10 at its right */
const frameAt = (x: number, w: number): number => 119 - Math.min(119, Math.floor((x - 64) / ((w - 74) / 120)));
const framesAgo = (n: number): string => (n === 1 ? "1 frame ago" : `${n} frames ago`);

export default {
  "is a system mod, and holds mods.inspect, mods.control and its storage": async (game, assert) => {
    assert.equal(game.system, true);
    assert.ok(game.granted.has("mods.inspect") && game.granted.has("mods.control") && game.granted.has("storage"));
  },

  "costs nothing with the window closed: no window, no UI sent, nothing stored": async (game, assert) => {
    game.fakeMod("mooki/heart-hud", {});
    await game.frames(60);
    assert.equal(game.ui.windows().length, 0);
    assert.equal(game.ui.tree().length, 0);
    assert.equal(game.ui.commits, 0);
    assert.equal(stored(game).page, undefined);
  },

  "its key opens it fullscreen with the input: the cards, a row a mod and the totals, the mod beside; closed, it unmounts":
  async (game, assert) => {
    game.fakeMod("mooki/heart-hud", {});
    game.modStats("mooki/heart-hud", { frameMs: 1.5, averageMs: 1.25, maxMs: 9, history: [0.5, 1, 1.5], heapBytes: 300 << 10,
      faults: 1, warnings: 4 });
    await open(game);
    assert.deepEqual(game.ui.windows().map((w) => w.title), [TITLE]);
    assert.equal(game.ui.focused().window, game.ui.window(TITLE)?.root, "the game gets no input while it is open");
    const text = windowText(game);
    for (const s of ["Mod inspector", "Live: 4 reads a second", "Pause", "Scripts this frame", "1.50 ms", "Over a second",
      "1.25 ms", "a mod's most 9.00 ms", "Mods running", "2 of 2", "Faults", "4 frames over 2 ms", "Heap", "300 KB"])
      assert.ok(text.includes(s), `${s} in: ${text}`);
    assert.deepEqual(game.ui.find({ kind: "Tabs" }).props?.options, ["Mods", "Log", "Frame"]);
    const rows = listText(game);
    assert.ok(rows.includes("mooki/heart-hud") && rows.includes("running"), rows);
    assert.ok(rows.includes("1.50 ms") && rows.includes("1.25 ms") && rows.includes("9.00 ms"), rows);
    assert.ok(rows.includes("1 / 4") && rows.includes("300 KB"), rows);
    assert.ok(text.includes("All 2 mods"), text);
    assert.ok(text.includes("Its last frames") && text.includes("mooki/heart-hud"), "the first mod not itself, beside: " + text);
    assert.equal(game.ui.findAll({ kind: "Canvas" }).length, 1, "only the tab shown has its content: the mod's graph");
    await close(game);
    assert.equal(game.ui.windows().length, 0);
    assert.equal(game.ui.tree().length, 0, "its onClose unmounted it");
    assert.equal(game.ui.focused().window, null);
    await pressKey(game);
    assert.equal(game.ui.focused().window, game.ui.window(TITLE)?.root, "opened again, with the input again");
  },

  "Back (Esc, B) closes it, once: it unmounts, and the game has the input": async (game, assert) => {
    await open(game);
    game.ui.nav("back");
    assert.equal(game.ui.windows().length, 0, "Back closed the window with the input");
    assert.equal(game.ui.focused().window, null);
    await game.frames(2);
    assert.equal(game.ui.tree().length, 0, "its onClose unmounted it");
    game.ui.nav("back");
    await game.frames(2);
    assert.equal(game.ui.windows().length, 0, "Back with no window open opens nothing of the mod's");
  },

  "a tap of its key between two frames opens it, and one closes it while it has the input": async (game, assert) => {
    await game.frames(1);
    game.input.tapKey("F8");
    await game.frames(2);
    await drawn(game);
    assert.equal(game.ui.windows().length, 1, "a tap opened it (no frame saw the key held)");
    game.input.tapKey("F8");
    await game.frames(3);
    assert.equal(game.ui.windows().length, 0, "a tap closed it through the focused window");
  },

  "its key closes it while it has the input (closeOn), and opens it again after": async (game, assert) => {
    await open(game);
    assert.equal(game.ui.focused().window, game.ui.window(TITLE)?.root, "opened with the input");
    await pressKey(game);
    assert.equal(game.ui.windows().length, 0, "F8 closed it through the focused window");
    assert.equal(game.ui.tree().length, 0, "its onClose unmounted it");
    assert.equal(game.ui.focused().window, null);
    await pressKey(game);
    assert.equal(game.ui.focused().window, game.ui.window(TITLE)?.root, "one press opens it again");
  },

  "a fullscreen window: the whole screen, never dragged nor resized; its graphs as large as the game laid them out":
  async (game, assert) => {
    game.fakeMod("mooki/heart-hud", {});
    game.modStats("mooki/heart-hud", { history: ramp(120, () => 1) });
    await open(game);
    const at = game.ui.window(TITLE);
    assert.ok(at && at.x === 0 && at.y === 0 && at.width === 1920 && at.height === 1080, JSON.stringify(at));
    assert.throws(() => game.ui.clickOutside(), /cover it all/, "no place of the screen outside it");
    game.ui.move(TITLE, 300, 200);
    await game.frames(1);
    const after = game.ui.window(TITLE);
    assert.deepEqual([after?.x, after?.y, after?.width, after?.height], [0, 0, 1920, 1080]);
    const w = game.ui.layout(game.ui.find({ kind: "Canvas" })).width;
    assert.ok(w >= 600, `the mod's graph keeps its room: ${w}`);
    const plot = game.ui.canvas().find((c) => c.op === "rect");
    assert.equal(Math.round(Number(plot?.w)), Math.round(w - 64 - 10), "drawn at the size laid out (onLayout)");
    await tab(game, 2);
    const big = game.ui.layout(game.ui.find({ kind: "Canvas" }));
    assert.ok(big.width > w && big.height > 300, `the stacked graph beside its legend: ${JSON.stringify(big)}`);
    const stacked = game.ui.canvas().find((c) => c.op === "rect");
    assert.equal(Math.round(Number(stacked?.w)), Math.round(big.width - 64 - 10), "drawn at its size too");
  },

  "every pane inside the window, each tab: nothing laid out past the screen": async (game, assert) => {
    game.fakeMod("mooki/heart-hud", {});
    game.modStats("mooki/heart-hud", { history: ramp(120, () => 1), lastSlow: SLOW, native: { frameMs: 0.4, averageMs: 0.4,
      maxMs: 1, sitesMs: 0.1, siteCalls: 3, totalMs: 4 } });
    await open(game);
    await choose(game, 1);
    for (let page = 0; page < 3; page++) {
      await tab(game, page);
      const box = game.ui.layout(root(game));
      // (the panes of each tab: the mod pane's content scrolls inside its Scroll, so only the Scroll itself is checked)
      const panes: UiQuery[][] = [[{ kind: "Tabs" }, TABLE, { kind: "Scroll" }], [{ kind: "Tabs" }, { kind: "List" }],
        [{ kind: "Tabs" }, { kind: "Canvas" }]];
      for (const q of panes[page] ?? [])
        for (const n of game.ui.findAll(q)) {
          const r = game.ui.layout(n);
          assert.ok(r.x >= box.x - 0.5 && r.y >= box.y - 0.5 && r.x + r.width <= box.x + box.width + 0.5
            && r.y + r.height <= box.y + box.height + 0.5, `tab ${page}: ${n.kind} ${JSON.stringify(r)} in ${JSON.stringify(box)}`);
        }
    }
  },

  "a column's header sorts the table, again turns it round, again is the load order": async (game, assert) => {
    game.fakeMod("mooki/aaa", {});
    game.fakeMod("mooki/bbb", {});
    game.modStats("mooki/aaa", { frameMs: 1, averageMs: 1 });
    game.modStats("mooki/bbb", { frameMs: 3, averageMs: 3 });
    await open(game);
    const order = () => {
      const t = listText(game);
      return ["Mod inspector", "mooki/aaa", "mooki/bbb"].map((n) => ({ n, at: t.indexOf(n) })).sort((a, b) => a.at - b.at)
        .map((x) => x.n);
    };
    assert.deepEqual(order(), ["Mod inspector", "mooki/aaa", "mooki/bbb"]);
    assert.equal(sortOf(game, "1 s"), null);
    assert.ok(!hasIcon(button(game, "1 s")), "no arrow: not sorted by it");
    await pressButton(game, "1 s");
    assert.deepEqual(order(), ["mooki/bbb", "mooki/aaa", "Mod inspector"]);
    assert.equal(sortOf(game, "1 s"), "most", "the most first");
    assert.ok(hasIcon(button(game, "1 s")), "an arrow beside its title");
    await pressButton(game, "1 s");
    assert.deepEqual(order(), ["Mod inspector", "mooki/aaa", "mooki/bbb"]);
    assert.equal(sortOf(game, "1 s"), "least", "the least first");
    await pressButton(game, "1 s");
    assert.equal(sortOf(game, "1 s"), null, "the load order again");
    await pressButton(game, "Mod");
    assert.equal(sortOf(game, "Mod"), "least", "names from A");
    await pressButton(game, "Mod");
    assert.deepEqual(order(), ["mooki/bbb", "mooki/aaa", "Mod inspector"]);
    assert.equal(sortOf(game, "Mod"), "most");
  },

  "choosing a row shows it beside the table: its numbers, its claims, its UI": async (game, assert) => {
    game.fakeMod("mooki/heart-hud", {});
    game.modStats("mooki/heart-hud", { frameMs: 3, averageMs: 2.5, maxMs: 6, history: [1, 3, 9], warnings: 4,
      claims: ["camera"], ui: { nodes: 12, ops: 40 }, heapBytes: 2 << 20, gcMs: 0.5, gcRuns: 7, subscriptions: 5 });
    await open(game);
    await choose(game, 0);
    assert.ok(windowText(game).includes("system/mod-inspector (built in)"), windowText(game));
    await choose(game, 1);
    assert.equal(game.ui.find(TABLE).props?.selected, 1);
    const text = windowText(game);
    for (const s of ["mooki/heart-hud", "3.00 ms", "2.50 ms", "6.00 ms", "38% of 8 ms", "2.0 MB", "of 64.0 MB", "0.50 ms", "7 runs",
      "12 nodes", "40 ops", "camera", "Slow frames", "over 2 ms", "the slowest of the last 3: 9.00 ms, the newest"])
      assert.ok(text.includes(s), `${s} in: ${text}`);
  },

  "mods by their names; the id only beside a name two mods share, and under the name in the mod's pane": async (game, assert) => {
    game.fakeMod("mooki/enemy-names", { name: "Enemy Names" });
    game.fakeMod("mooki/aaa", { name: "Twins" });
    game.fakeMod("mooki/bbb", { name: "Twins" });
    game.modStats("mooki/bbb", { logs: [{ frame: 7, level: "warn", text: "b1" }] });
    await open(game);
    const t = listText(game);
    for (const s of ["Enemy Names", "Twins (mooki/aaa)", "Twins (mooki/bbb)"])
      assert.ok(t.includes(s), `${s} in: ${t}`);
    assert.ok(!t.includes("mooki/enemy-names"), t);
    await choose(game, 1);
    assert.ok(game.ui.query(/^Enemy Names /) && windowText(game).includes("mooki/enemy-names"), windowText(game));
    await tab(game, 1);
    assert.ok(game.ui.query("7  [Twins (mooki/bbb)]  warn: b1"), game.ui.text(game.ui.find({ kind: "List" })));
    const options = game.ui.find({ kind: "Choice", label: "Mod" }).props?.options as string[];
    assert.deepEqual(options.slice(2), ["Enemy Names", "Twins (mooki/aaa)", "Twins (mooki/bbb)"]);
  },

  "moving the table's selection (the arrows, the D-pad) shows that mod, and it is kept": async (game, assert) => {
    game.fakeMod("mooki/aaa", {});
    game.fakeMod("mooki/bbb", {});
    await open(game);
    // (it opens on the first mod not itself: row 1, mooki/aaa; the table has the focus)
    assert.ok(game.ui.query(/^mooki\/aaa /), windowText(game));
    game.ui.nav("down");
    // (until drawn whole, not two frames: the reconciler renders 2 ms a frame, so a busy PC's took more)
    await drawn(game);
    assert.ok(game.ui.query(/^mooki\/bbb /), "Down: the next row, " + windowText(game));
    assert.equal(stored(game).mod, "mooki/bbb");
  },

  "the graph: a bar a frame, the budget lines, the frame marked; within its commands' cap": async (game, assert) => {
    game.fakeMod("mooki/heart-hud", {});
    game.modStats("mooki/heart-hud", { frameMs: 1, history: ramp(120, (i) => (i === 100 ? 12 : 0.5 + (i % 7) * 0.5)) });
    await open(game);
    await choose(game, 1);
    let draw = game.ui.canvas();
    const rects = draw.filter((c) => c.op === "rect"), lines = draw.filter((c) => c.op === "line");
    assert.equal(rects.length, 121, "the plot and 120 bars");
    assert.ok(draw.length <= 120 + 18, `${draw.length} commands`);
    const danger = JSON.stringify(game.ui.color("$danger"));
    assert.equal(rects.filter((r) => JSON.stringify(r.fill) === danger).length, 1, "the 12 ms frame, past a callback's budget");
    for (const label of ["warning 2 ms", "callback 5 ms", "fault 8 ms"])
      assert.ok(texts(draw).includes(label), label);
    assert.equal(lines.length, 5, "the middle, three budget lines and the cursor");
    await pressButton(game, "Slowest");
    assert.ok(windowText(game).includes("19 frames ago: 12.0 ms"), windowText(game));
    draw = game.ui.canvas();
    assert.ok(texts(draw).includes("12.0 ms"), "the marked frame's value");
    await set(game, { kind: "Slider", label: "Frames ago" }, 3);
    assert.ok(windowText(game).includes("3 frames ago: "), windowText(game));
  },

  "a click on the graph marks the frame under it": async (game, assert) => {
    game.fakeMod("mooki/heart-hud", {});
    game.modStats("mooki/heart-hud", { frameMs: 1, history: ramp(120, (i) => (i === 100 ? 12 : 1)) });
    await open(game);
    await choose(game, 1);
    const canvas = game.ui.find({ kind: "Canvas" });
    const w = game.ui.layout(canvas).width;
    const ago = frameAt(w / 2, w);   // (the player's click: the Canvas's middle)
    game.ui.press(canvas);
    await game.frames(2);
    assert.ok(windowText(game).includes(`${framesAgo(ago)}: ${ago === 19 ? "12.0" : "1.00"} ms`),
      `a click marks frame ${ago}: ` + windowText(game));
    assert.equal(game.ui.find({ kind: "Slider", label: "Frames ago" }).value, ago, "the slider says it too");
  },

  "where the time of its last slow frame went, as bars: inspect()'s lastSlow": async (game, assert) => {
    game.fakeMod("mooki/heart-hud", {});
    game.modStats("mooki/heart-hud", { lastSlow: SLOW, lastFault: "the frame: its script ran 9.1 ms in one frame" });
    await open(game);
    await choose(game, 1);
    const text = windowText(game);
    assert.ok(game.ui.query("Its last slow frame (frame 40, a fault for time)"), text);
    for (const s of ["9.10 ms of CPU, 14.8 ms on the wall clock; 3 major page faults", "actors.list (3 calls)", "7.50 ms",
      "game.flags.get (8 calls)", "1.50 ms", "the API's other calls (1)", "0.80 ms", "the garbage collector (2 runs)", "1.00 ms",
      "its own JavaScript", "4.00 ms", "Last fault: the frame: its script ran 9.1 ms in one frame"])
      assert.ok(text.includes(s), `${s} in: ${text}`);
  },

  "a slow frame only warned about, without page faults counted, and none before one": async (game, assert) => {
    game.fakeMod("mooki/aaa", {});
    game.fakeMod("mooki/bbb", {});
    game.modStats("mooki/aaa", { lastSlow: { cpuMs: 3, calls: [], pageFaults: null } });
    await open(game);
    await choose(game, 1);
    const text = windowText(game);
    assert.ok(game.ui.query(/^Its last slow frame .*over the warning\)$/), text);
    assert.ok(text.includes("major page faults not counted here")
      && text.includes("the garbage collector (0 runs)") && text.includes("its own JavaScript"), text);
    await choose(game, 2);
    assert.equal(game.ui.query(/^Its last slow frame/), null, windowText(game));
  },

  "its log, with level colours and a filter": async (game, assert) => {
    game.fakeMod("mooki/heart-hud", {});
    game.modStats("mooki/heart-hud", { logs: [{ frame: 10, level: "debug", text: "tick" },
      { frame: 11, level: "info", text: "hello" }, { frame: 12, level: "error", text: "boom" }] });
    await open(game);
    await choose(game, 1);
    // (the Text's own look: a text given as the target is the control it is in, here the log's List)
    assert.deepEqual(game.ui.look(game.ui.find("10  debug: tick")).color, game.ui.color("$muted"));
    assert.deepEqual(game.ui.look(game.ui.find("11  hello")).color, game.ui.color("$ink"));
    assert.deepEqual(game.ui.look(game.ui.find("12  error: boom")).color, game.ui.color("$danger"));
    await set(game, { kind: "Choice", label: "Show" }, 3);
    assert.equal(game.ui.query("11  hello"), null);
    assert.ok(game.ui.query("12  error: boom"));
    assert.equal(stored(game).level, 3, "the filter is kept");
  },

  "Turn off asks the game to switch the mod, as the Mods tab would; never the inspector's own": async (game, assert) => {
    game.fakeMod("mooki/heart-hud", {});
    await open(game);
    await choose(game, 0);
    assert.equal(game.ui.query({ kind: "Pressable", label: "Turn off" }), null, "the inspector cannot turn itself off");
    await choose(game, 1);
    await pressButton(game, "Turn off");
    assert.deepEqual(game.controls, [{ op: "setEnabled", id: "mooki/heart-hud", on: false }]);
    assert.equal(game.ui.query({ kind: "Pressable", label: "Reload" }), null, "no Reload for a stand-in, which is no folder mod");
  },

  "Restart for a mod stopped by its faults, and the card counts it": async (game, assert) => {
    const mod = game.fakeMod("mooki/heart-hud", {});
    await game.frames(1);
    mod.stop();
    await open(game);
    await choose(game, 1);
    assert.ok(windowText(game).includes("stopped by faults") && windowText(game).includes("1 stopped or failed"),
      windowText(game));
    await pressButton(game, "Restart");
    assert.deepEqual(game.controls, [{ op: "restart", id: "mooki/heart-hud" }]);
  },

  "the Log tab: every mod's lines by frame, filtered by mod and level": async (game, assert) => {
    game.fakeMod("mooki/aaa", {});
    game.fakeMod("mooki/bbb", {});
    game.modStats("mooki/aaa", { logs: [{ frame: 5, level: "info", text: "a1" }, { frame: 9, level: "warn", text: "a2" }] });
    game.modStats("mooki/bbb", { logs: [{ frame: 7, level: "error", text: "b1" }] });
    await open(game);
    await tab(game, 1);
    const logText = (): string => game.ui.text(game.ui.find({ kind: "List" }));
    const t = logText();
    assert.ok(t.indexOf("a1") < t.indexOf("b1") && t.indexOf("b1") < t.indexOf("a2"), t);
    assert.ok(game.ui.query("7  [mooki/bbb]  error: b1"), t);
    await set(game, { kind: "Choice", label: "Mod" }, 3);   // (All mods, the inspector, aaa, bbb)
    assert.ok(game.ui.query("7  error: b1") && !logText().includes("a1"), logText());
    await set(game, { kind: "Choice", label: "Mod" }, 0);
    await set(game, { kind: "Choice", label: "Show" }, 2);
    assert.ok(!logText().includes("a1") && logText().includes("a2"), logText());
  },

  "the Frame tab stacks the mods' frames, with each one's share of the marked frame": async (game, assert) => {
    for (let i = 0; i < 9; i++) {
      game.fakeMod(`mooki/m${i}`, {});
      game.modStats(`mooki/m${i}`, { frameMs: 0.1 * (i + 1), averageMs: 0.1 * (i + 1), history: ramp(120, () => 0.1 * (i + 1)) });
    }
    await open(game);
    await tab(game, 2);
    const draw = game.ui.canvas();
    assert.equal(draw.filter((c) => c.op === "rect").length - 1, 7 * 120,
      "six mods by name and the others together, a bar each a frame");
    assert.ok(draw.length <= 7 * 120 + 16, `${draw.length} commands`);
    const text = windowText(game);
    assert.ok(text.includes("mooki/m8") && text.includes("3 other mods"), text);
    assert.ok(text.includes("The newest frame 4.50 ms the mods' scripts together"), text);
    assert.ok(texts(draw).includes("all mods' warning 4 ms"), "the all-mods warning");
    await set(game, { kind: "Slider", label: "Frames ago" }, 7);
    assert.ok(windowText(game).includes("7 frames ago 4.50 ms"), windowText(game));
  },

  "it keeps its tab, sort and mod, and opens with them again; 0.3.0's size and place are not read": async (game, assert) => {
    game.fakeMod("mooki/heart-hud", {});
    game.seedStorage("global", { view: { page: 2, tab: 3, width: 1400, height: 1000, x: 300, y: 40, size: 2, sort: "heapBytes",
      desc: true, future: 1 } });
    await open(game);
    assert.equal(game.ui.find({ kind: "Tabs" }).props?.selected, 2);
    const at = game.ui.window(TITLE);
    assert.deepEqual([at?.x, at?.y, at?.width], [0, 0, 1920], "fullscreen: no place or size of its own");
    await tab(game, 0);
    assert.equal(sortOf(game, "Heap"), "most", "the sort kept");
    await choose(game, 0);
    const kept = stored(game);
    assert.deepEqual([kept.page, kept.sort, kept.desc, kept.mod], [0, "heapBytes", true, "system/mod-inspector"]);
    assert.ok(!("width" in kept) && !("x" in kept) && !("tab" in kept), JSON.stringify(kept));
    await close(game);
    await open(game);
    assert.ok(windowText(game).includes("system/mod-inspector (built in)"), "the mod kept: " + windowText(game));
  },

  "it reads the numbers four times a second, and Pause holds them": async (game, assert) => {
    game.fakeMod("mooki/heart-hud", {});
    game.modStats("mooki/heart-hud", { frameMs: 1 });
    await open(game);
    assert.ok(listText(game).includes("1.00 ms"), listText(game));
    game.modStats("mooki/heart-hud", { frameMs: 2 });
    await game.frames(16);
    assert.ok(listText(game).includes("2.00 ms"), listText(game));
    await pressButton(game, "Pause");
    game.modStats("mooki/heart-hud", { frameMs: 3 });
    await game.frames(32);
    assert.ok(listText(game).includes("2.00 ms") && windowText(game).includes("Paused: numbers held"), listText(game));
    await pressButton(game, "Resume");
    await game.frames(16);
    assert.ok(listText(game).includes("3.00 ms"), listText(game));
  },

  "a native mod's time: its card and its section beside the table, and native in the corner's words": async (game, assert) => {
    game.fakeMod("mooki/native-hud", {});
    game.modStats("mooki/native-hud", { frameMs: 0.5, native: { frameMs: 0.4, averageMs: 0.375, maxMs: 1.2, sitesMs: 0.1,
      siteCalls: 312, totalMs: 40 } });
    game.setSetting("overlay", true);
    await open(game);
    await choose(game, 1);
    const text = windowText(game);
    assert.ok(text.includes("native code: this frame 0.40 ms, over a second 0.38 ms, at most 1.20 ms; sites 0.10 ms (312 calls)"),
      text);
    assert.ok(text.includes("40.0 ms since it started"), text);
    assert.ok(text.includes("Native this frame 0.50 ms"), text);
    assert.equal(hudText(game), "mods: 0.50 ms, native 0.50 ms, 0 faults");
  },

  "the corner line, with its setting on": async (game, assert) => {
    game.fakeMod("mooki/heart-hud", {});
    game.modStats("mooki/heart-hud", { frameMs: 1.2 });
    game.setSetting("overlay", true);
    await game.frames(2);
    assert.equal(hudText(game), "mods: 1.20 ms, 0 faults");
    assert.deepEqual(game.ui.look("mods: 1.20 ms, 0 faults").color, game.ui.color("$muted"));
    game.setSetting("overlay", false);
    await game.frames(2);
    assert.equal(game.ui.nodes("hud").length, 0);
  },
} satisfies Tests;
