// The mod test runner of the real game: the game's test mode (`claysong --mod-tests <folder>`, HOS_MOD_TESTS) runs a
// mod's own tests (test/*.test.ts, or .js, compiled by the game as it loads them: no build) with this, inside the
// game, in a QuickJS runtime of its own beside the mod's (docs/modding/testing.md; host/modapi/testing.c). It is the
// source of truth for both places it is used:
//
//   - the game: modapi/generate.py turns this file into host/modapi/testing_js.h (a C string), and host/modapi/testing.c
//     evaluates it in the runner's context when the runner's entry imports "claysong/testing" (a module only the runner
//     has);
//   - the fake game (`Longshot.exe mod test`): the same file, run on the game's own engine over a fake game
//     (game/crates/modtool/src/testing_game/), so both places read a test file and write a result the same way.
//
// It is one function expression (no `;` after it), called once with:
//
//   native  the host's part (host/modapi/testing.c; null in the fake game): mod() the id of the mod under test, save()
//           the repository save the run started from (HOS_MOD_TESTS_SAVE) or null, destinations() the teleport's
//           destinations ([[child map, adult map], ...]), teleport(index) and age(adult) a ticket, result(ticket)
//           [state, why, map] (1 sent, -1 refused, 2 already that age, 0 not yet, -2 dropped), faults() [the runner's
//           faults so far, its last], say(line) a line in the game's log, report(json, junit, passed, failed,
//           skipped) the mod's results (the run goes on with the next mod, or ends), filter() the text a test's name
//           must hold to run, or null (a live run's, the control bridge's mod_test: the others are left out), and
//           setup(fn) fn's result, called with the runner's grants beside the mod's (its setup API's calls alone: a
//           test's own code holds the mod's grants)
//
// and, on a fake game (`Longshot.exe mod test`: the game under the API faked in Rust, one game a test), also:
// fakeGame its members of `game` ({ extend(game, runner), stepped(kind, info) }), fake(op, json) its calls, onStep(fn)
// fn(kind, info) after each frame ("frame") and the mod's start ("start"), only() the number of the one test to run
// among those the filter keeps. Then `game.isReal` is false, the run does not wait for the game to be in play, and the
// report's `total` says how many tests the filter keeps.
//
// and returns { run(files, api), parseReplay, options, junit, AssertionError, assert }. run() takes the test files'
// modules ([[name, module namespace], ...], their default exports the tests) and the API's modules, as the runner's
// entry imports them.
//
// A test file is the same file in both places: `export default { "name": async (game, assert) => {...} } satisfies
// Tests`. In the real game its `game` is the game itself, through the API: what reads or waits works as in the fake
// game, what acts goes through the API (player.setPosition, input presses, flags, items.grant), and what only a fake can
// do (setActor, damage, enterMap, ...) throws FakeOnlyError. Nothing here comes from the game's files.
(function claysongTesting(native) {
  "use strict";

  // ---- the test entries: a function, or { run, fake, game, timeout, skip } ----

  const DEFAULT_TIMEOUT = 3600;   // (frames: a minute at 60 fps; a test's own `timeout` overrides it)

  // A test entry's options, the same in both places: where it runs, its timeout in frames, why it is skipped
  function options(entry) {
    if (typeof entry === "function")
      return { run: entry, fake: true, game: true, timeout: DEFAULT_TIMEOUT, skip: null };
    if (!entry || typeof entry !== "object" || typeof entry.run !== "function")
      return { run: null, fake: true, game: true, timeout: DEFAULT_TIMEOUT, skip: null,
        error: "not a test: a function (game, assert) => ..., or { run, fake?, game?, timeout?, skip? }" };
    // (`fake: true` alone: only in the fake game; `game: true` alone: only in the real game; neither, or both: both)
    const onlyFake = entry.fake === true && entry.game !== true;
    const onlyGame = entry.game === true && entry.fake !== true;
    const timeout = Number.isInteger(entry.timeout) && entry.timeout > 0 ? entry.timeout : DEFAULT_TIMEOUT;
    const skip = typeof entry.skip === "string" && entry.skip ? entry.skip : null;
    return { run: entry.run, fake: !onlyGame, game: !onlyFake, timeout, skip };
  }

  // ---- the replay format: HOS_INPUT_SCRIPT's names, timed in frames ----
  //
  // "<at>:<input>[+<input>...][/<frames>],..." with at and frames in game frames (frames: 6 when left out), the inputs
  // HOS_INPUT_SCRIPT's: buttons A B X Y L R ZL ZR PLUS MINUS LS RS LEFT UP RIGHT DOWN, the sticks at their edge LUP LDOWN
  // LLEFT LRIGHT RUP RDOWN RLEFT RRIGHT, and a stick's axis LX=<-1..1> LY= RX= RY=. Or the parsed form itself: an array
  // of { at, frames, buttons: PadButton[], left?: {x, y}, right?: {x, y} }.

  const BUTTONS = { A: "a", B: "b", X: "x", Y: "y", L: "l", R: "r", ZL: "zl", ZR: "zr", PLUS: "plus", MINUS: "minus",
    LS: "ls", RS: "rs", LEFT: "dpadLeft", UP: "dpadUp", RIGHT: "dpadRight", DOWN: "dpadDown" };
  const EDGES = { LUP: ["left", "y", 1], LDOWN: ["left", "y", -1], LLEFT: ["left", "x", -1], LRIGHT: ["left", "x", 1],
    RUP: ["right", "y", 1], RDOWN: ["right", "y", -1], RLEFT: ["right", "x", -1], RRIGHT: ["right", "x", 1] };
  const AXES = { LX: ["left", "x"], LY: ["left", "y"], RX: ["right", "x"], RY: ["right", "y"] };
  const PRESS_FRAMES = 6;
  const PAD_BUTTONS = Object.values(BUTTONS);
  // A button as the pad's draft names it: a PadButton ("a", "dpadLeft"), any case, or a replay's name ("A", "LEFT").
  // Thrown here, at the test's call: the draft is sealed, so a name it lacks threw in the pad filter, every frame.
  function buttonOf(name) {
    const up = typeof name === "string" ? name.toUpperCase() : "";
    const b = BUTTONS[up] ?? PAD_BUTTONS.find((p) => p.toUpperCase() === up);
    if (!b)
      throw new TypeError(`${JSON.stringify(name)} is no button (${PAD_BUTTONS.join(", ")})`);
    return b;
  }

  function parseReplay(script) {
    if (Array.isArray(script))
      return script.map((s, i) => step(s, i));
    if (typeof script !== "string")
      throw new TypeError("a replay is a string (\"0:A/6,30:LUP/60\") or an array of steps");
    const out = [];
    for (const part of script.split(",").map((p) => p.trim()).filter(Boolean)) {
      const m = /^(\d+):([^/]+)(?:\/(\d+))?$/.exec(part);
      if (!m)
        throw new SyntaxError(`replay: "${part}" is not <at>:<input>[+<input>...][/<frames>] (frames)`);
      const s = { at: Number(m[1]), frames: m[3] === undefined ? PRESS_FRAMES : Number(m[3]), buttons: [] };
      for (const name of m[2].split("+")) {
        const up = name.trim().toUpperCase();
        const axis = /^(LX|LY|RX|RY)=(-?\d+(?:\.\d+)?)$/.exec(up);
        if (BUTTONS[up]) {
          s.buttons.push(BUTTONS[up]);
        } else if (EDGES[up]) {
          const [stick, k, v] = EDGES[up];
          s[stick] = { ...(s[stick] ?? { x: 0, y: 0 }), [k]: v };
        } else if (axis) {
          const [stick, k] = AXES[axis[1]];
          const v = Number(axis[2]);
          if (!(v >= -1 && v <= 1))
            throw new RangeError(`replay: ${name}: an axis goes from -1 to 1`);
          s[stick] = { ...(s[stick] ?? { x: 0, y: 0 }), [k]: v };
        } else {
          throw new SyntaxError(`replay: "${name}" is no button, stick edge or axis (${Object.keys(BUTTONS).join(" ")}, `
            + `${Object.keys(EDGES).join(" ")}, LX= LY= RX= RY=)`);
        }
      }
      out.push(step(s, out.length));
    }
    return out;
  }
  function step(s, i) {
    if (!s || typeof s !== "object" || !Number.isInteger(s.at) || s.at < 0)
      throw new TypeError(`replay step ${i}: { at: frames from the start (0 or more), frames, buttons, left, right }`);
    const frames = s.frames === undefined ? PRESS_FRAMES : s.frames;
    if (!Number.isInteger(frames) || frames < 1 || frames > 216000)
      throw new RangeError(`replay step ${i}: frames: 1 to 216000`);
    const buttons = [...(s.buttons ?? [])];
    const valid = new Set(Object.values(BUTTONS));
    for (const b of buttons)
      if (!valid.has(b))
        throw new TypeError(`replay step ${i}: "${b}" is not a PadButton`);
    const stick = (v) => v ? { x: Number(v.x ?? 0), y: Number(v.y ?? 0) } : null;
    return { at: s.at, frames, buttons, left: stick(s.left), right: stick(s.right) };
  }
  // What a replay holds at a frame (0 = its first): { buttons: Set, left, right } or null when nothing (and done: past
  // its last step)
  function replayAt(steps, k) {
    let any = false, done = true;
    const held = { buttons: new Set(), left: null, right: null };
    for (const s of steps) {
      if (k < s.at + s.frames)
        done = false;
      if (k < s.at || k >= s.at + s.frames)
        continue;
      any = true;
      for (const b of s.buttons)
        held.buttons.add(b);
      if (s.left)
        held.left = s.left;
      if (s.right)
        held.right = s.right;
    }
    return { held: any ? held : null, done };
  }
  // The replay of recorded frames ([{buttons, left, right}] one a frame): a step for each stretch held alike
  function toReplay(frames) {
    const steps = [];
    const key = (f) => JSON.stringify([Object.keys(f.buttons).filter((b) => f.buttons[b]).sort(), f.left, f.right]);
    let from = 0;
    for (let k = 1; k <= frames.length; k++) {
      if (k < frames.length && key(frames[k]) === key(frames[from]))
        continue;
      const f = frames[from];
      const buttons = Object.keys(f.buttons).filter((b) => f.buttons[b]);
      const moved = (st) => st && (Math.abs(st.x) > 0.05 || Math.abs(st.y) > 0.05);
      if (buttons.length || moved(f.left) || moved(f.right))
        steps.push({ at: from, frames: k - from, buttons, left: moved(f.left) ? { ...f.left } : null,
          right: moved(f.right) ? { ...f.right } : null });
      from = k;
    }
    return steps;
  }

  // ---- the results: one JSON document a mod, and its JUnit testsuite ----

  const xml = (s) => String(s).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", "\"": "&quot;" })[c])
    // (characters XML 1.0 cannot hold at all)
    .replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f]/g, "?");
  function junit(result) {
    const n = (s) => result.tests.filter((t) => t.status === s).length;
    const secs = (ms) => (Math.max(0, ms) / 1000).toFixed(3);
    const lines = [`  <testsuite name="${xml(result.mod)}" tests="${result.tests.length}" failures="${n("failed")}" `
      + `errors="${n("error")}" skipped="${n("skipped")}" time="${secs(result.ms)}">`,
    `    <properties><property name="where" value="${xml(result.where)}"/></properties>`];
    for (const t of result.tests) {
      const head = `    <testcase classname="${xml(result.mod)}.${xml(t.file.replace(/\.[mc]?[jt]s$/, ""))}" `
        + `name="${xml(t.name)}" time="${secs(t.ms)}"`;
      if (t.status === "passed")
        lines.push(head + "/>");
      else if (t.status === "skipped")
        lines.push(head + `><skipped message="${xml(t.message)}"/></testcase>`);
      else
        lines.push(head + `><${t.status === "error" ? "error" : "failure"} message="${xml(t.message.split("\n")[0])}">`
          + `${xml(t.stack || t.message)}</${t.status === "error" ? "error" : "failure"}></testcase>`);
    }
    lines.push("  </testsuite>");
    return lines.join("\n");
  }
  function summary(result) {
    const n = (s) => result.tests.filter((t) => t.status === s).length;
    return { ...result, passed: n("passed"), failed: n("failed") + n("error"), skipped: n("skipped") };
  }

  // ---- assert: node:assert/strict's calls (the fake game gives Node's own) ----

  // (the realm's Error.prototype is frozen, its name too: an instance's own name is defined, never assigned)
  const named = (e, name) => Object.defineProperty(e, "name", { value: name, writable: true, configurable: true });
  class AssertionError extends Error {
    constructor({ message, actual, expected, operator }) {
      super(message);
      named(this, "AssertionError");
      this.actual = actual;
      this.expected = expected;
      this.operator = operator;
      this.code = "ERR_ASSERTION";
    }
  }
  function show(v, depth = 0) {
    if (typeof v === "string")
      return JSON.stringify(v);
    if (typeof v === "bigint")
      return v + "n";
    if (typeof v === "function")
      return `[Function${v.name ? ": " + v.name : ""}]`;
    if (v === null || typeof v !== "object")
      return String(v);
    if (depth > 2)
      return Array.isArray(v) ? "[Array]" : "[Object]";
    if (Array.isArray(v))
      return "[" + v.slice(0, 20).map((x) => show(x, depth + 1)).join(", ") + (v.length > 20 ? ", ..." : "") + "]";
    if (v instanceof Error)
      return `${v.name}: ${v.message}`;
    const keys = Object.keys(v);
    return "{ " + keys.slice(0, 20).map((k) => `${k}: ${show(v[k], depth + 1)}`).join(", ") + (keys.length > 20 ? ", ..." : "")
      + " }";
  }
  function same(a, b, seen = new Map()) {
    if (Object.is(a, b))
      return true;
    if (typeof a !== "object" || typeof b !== "object" || a === null || b === null)
      return false;
    if (Object.getPrototypeOf(a) !== Object.getPrototypeOf(b))
      return false;
    if (seen.get(a) === b)
      return true;
    seen.set(a, b);
    if (a instanceof Date)
      return a.getTime() === b.getTime();
    if (a instanceof RegExp)
      return String(a) === String(b);
    if (a instanceof Map || a instanceof Set) {
      if (a.size !== b.size)
        return false;
      if (a instanceof Set)
        return [...a].every((x) => b.has(x) || [...b].some((y) => same(x, y, seen)));
      return [...a].every(([k, v]) => b.has(k) && same(v, b.get(k), seen));
    }
    if (ArrayBuffer.isView(a) || a instanceof ArrayBuffer) {
      const x = new Uint8Array(a.buffer ?? a), y = new Uint8Array(b.buffer ?? b);
      return x.length === y.length && x.every((v, i) => v === y[i]);
    }
    const ka = Object.keys(a), kb = Object.keys(b);
    if (ka.length !== kb.length)
      return false;
    return ka.every((k) => Object.prototype.hasOwnProperty.call(b, k) && same(a[k], b[k], seen));
  }
  function fail(message, actual, expected, operator, fallback) {
    if (message instanceof Error)
      throw message;
    throw new AssertionError({ message: message ?? fallback, actual, expected, operator });
  }
  function matches(err, want) {
    if (want === undefined)
      return true;
    if (want instanceof RegExp)
      return want.test(String(err && err.name && err.message !== undefined ? `${err.name}: ${err.message}` : err));
    if (typeof want === "function") {
      if (want.prototype !== undefined && err instanceof want)
        return true;
      if (Error.isPrototypeOf(want) || want === Error)
        return false;
      return want.call({}, err) === true;
    }
    if (want && typeof want === "object")
      return Object.keys(want).every((k) => want[k] instanceof RegExp && typeof err[k] === "string"
        ? want[k].test(err[k]) : same(err[k], want[k]));
    return false;
  }
  const assert = function ok(value, message) {
    if (!value)
      fail(message, value, true, "==", value === undefined ? "No value argument passed to `assert.ok()`"
        : `The expression evaluated to a falsy value: ${show(value)}`);
  };
  assert.ok = assert;
  assert.equal = assert.strictEqual = (a, b, m) => Object.is(a, b)
    || fail(m, a, b, "strictEqual", `Expected values to be strictly equal:\n\n${show(a)} !== ${show(b)}`);
  assert.notEqual = assert.notStrictEqual = (a, b, m) => !Object.is(a, b)
    || fail(m, a, b, "notStrictEqual", `Expected "actual" to be strictly unequal to: ${show(b)}`);
  assert.deepEqual = assert.deepStrictEqual = (a, b, m) => same(a, b)
    || fail(m, a, b, "deepStrictEqual", `Expected values to be strictly deep-equal:\n+ actual - expected\n\n+ ${show(a)}\n- ${show(b)}`);
  assert.notDeepEqual = assert.notDeepStrictEqual = (a, b, m) => !same(a, b)
    || fail(m, a, b, "notDeepStrictEqual", `Expected "actual" not to be strictly deep-equal to: ${show(b)}`);
  assert.match = (s, re, m) => (typeof s === "string" && re.test(s))
    || fail(m, s, re, "match", `The input did not match the regular expression ${re}. Input:\n\n${show(s)}`);
  assert.doesNotMatch = (s, re, m) => (typeof s === "string" && !re.test(s))
    || fail(m, s, re, "doesNotMatch", `The input was expected to not match the regular expression ${re}. Input:\n\n${show(s)}`);
  assert.fail = (m) => fail(m, undefined, undefined, "fail", "Failed");
  assert.throws = (fn, want, m) => {
    if (typeof want === "string")
      m = want, want = undefined;
    try {
      fn();
    } catch (err) {
      if (!matches(err, want))
        fail(m, err, want, "throws", `The error is not what was expected: ${show(err)}`);
      return;
    }
    fail(m, undefined, want, "throws", "Missing expected exception.");
  };
  assert.doesNotThrow = (fn, m) => {
    try {
      fn();
    } catch (err) {
      fail(m, err, undefined, "doesNotThrow", `Got unwanted exception.\nActual message: "${err && err.message}"`);
    }
  };
  assert.rejects = async (p, want, m) => {
    if (typeof want === "string")
      m = want, want = undefined;
    try {
      await (typeof p === "function" ? p() : p);
    } catch (err) {
      if (!matches(err, want))
        fail(m, err, want, "rejects", `The error is not what was expected: ${show(err)}`);
      return;
    }
    fail(m, undefined, want, "rejects", "Missing expected rejection.");
  };
  assert.doesNotReject = async (p, m) => {
    try {
      await (typeof p === "function" ? p() : p);
    } catch (err) {
      fail(m, err, undefined, "doesNotReject", `Got unwanted rejection.\nActual message: "${err && err.message}"`);
    }
  };
  assert.AssertionError = AssertionError;
  assert.strict = assert;
  Object.freeze(assert);

  // ---- the errors the setup API throws ----

  class FakeOnlyError extends Error {
    constructor(what) {
      super(`game.${what}: fake game only (the real game cannot be made to do that): mark the test { fake: true, run }, `
        + "or check game.isReal");
      named(this, "FakeOnlyError");
    }
  }
  class SkipTest extends Error {
    constructor(reason) {
      super(reason);
      named(this, "SkipTest");
    }
  }
  class WaitTimeout extends Error {
    constructor(what, frames) {
      super(`${what}: not within ${frames} frames`);
      named(this, "WaitTimeout");
    }
  }

  // The FakeGame members the real game refuses (the fake game's, testing_game/fake.js): what only a fake can set up or see
  const FAKE_ONLY = new Set(["setActor", "removeActor", "damage", "spawnMaxLife", "dropFor", "giftCountFor", "priceFor", "scaleFor", "bottleFor", "allowRay", "contentData",
    "allowTextShown", "showText", "claimHeldBy", "modStats", "grant", "revoke", "removeFeature", "setState", "enterMap",
    "toTitle", "setSetting", "setting", "answer", "hotReload", "turnOff", "turnOn", "checkPlace", "takeItem", "setHeld",
    "setVersion", "saveGame", "loadSlot", "reload", "copySlot", "deleteSlot", "storedData", "storedFlags", "seedStorage",
    "storageSnapshot", "addMod", "fakeMod", "mod", "allowPause", "allowHideHud", "setGamePaused", "setGameHudShown",
    "ui", "input", "camera", "memory", "romfs", "stats", "sites", "audio", "net", "gfx", "content", "writes",
    "actorWrites", "lights", "rules", "rulesPublished", "rewards", "texts", "grants", "prompts", "controls", "claims",
    "saveSlot", "reloads", "turnedOff", "paused", "hudHidden", "granted", "system", "devMode", "manifest", "modDir"]);

  // ---- the run, in the real game ----

  // The API as the runner's own setup calls it: each function through native.setup, which holds the runner's grants
  // beside the mod's for the call alone (a test's own code holds the mod's grants, no more). Its results as they are.
  // Data (arrays, constants) is given as it is; a module, a namespace or a function is a proxy that reads through.
  function asSetup(o, seen = new WeakMap(), self = undefined) {
    const callable = typeof o === "function";
    if (o === null || (typeof o !== "object" && !callable) || Array.isArray(o))
      return o;
    const holds = callable || Object.values(o).some((v) => typeof v === "function" || (v && typeof v === "object"));
    if (!holds)
      return o;
    if (!seen.has(o))
      // (over a target of its own: a proxy of a frozen module must give its properties back unchanged)
      seen.set(o, new Proxy(callable ? () => {} : Object.create(null), {
        get: (_, k) => asSetup(o[k], seen, o),
        apply: (_, __, args) => native.setup(() => o.apply(self, args)),
      }));
    return seen.get(o);
  }

  function run(files, modApi) {
    const api = asSetup(modApi);
    const L = api.claysong;
    const modId = native.mod();
    const started = Date.now();
    const result = { mod: modId, where: "game", save: native.save(), tests: [], ms: 0 };
    let frame = 0;               // (the runner's frames since it started)
    const waits = [];            // ({ at, resolve } frames; { until, test, resolve, reject, what } predicates)
    const held = [];             // (what the setup API holds: { from, until, buttons: Set, left, right })
    let recording = null;        // ({ frames: [], until, resolve })
    let current = null;          // (the test running: { timeoutAt, fail, faults })

    const say = (line) => native.say(line);
    const only = typeof native.filter === "function" ? native.filter() : null;   // (null: every test)
    const fake = native.fakeGame ?? null;   // (a fake game's members, or null: the real game)
    const pick = fake ? native.only() : null;   // (a fake game's one test, by its number; null: every test)
    const state = () => api.game.state();
    const playerState = () => api.player.state();

    // ---- the frame: waits settled, the timeout and the faults looked at ----
    function tick() {
      frame++;
      for (let i = waits.length - 1; i >= 0; i--) {
        const w = waits[i];
        let done = false, value;
        if (w.at !== undefined) {
          done = frame >= w.at;
        } else {
          try {
            value = w.test();
          } catch (err) {
            waits.splice(i, 1);
            w.reject(err);
            continue;
          }
          done = !!value;
          if (!done && frame >= w.until) {
            waits.splice(i, 1);
            w.reject(new WaitTimeout(w.what, w.frames));
            continue;
          }
        }
        if (done) {
          waits.splice(i, 1);
          w.resolve(value);
        }
      }
      if (recording) {
        const s = api.input.pad.state();
        recording.frames.push({ buttons: { ...s.buttons }, left: { ...s.left }, right: { ...s.right } });
        if (frame >= recording.until) {
          const r = recording;
          recording = null;
          r.resolve(toReplay(r.frames));
        }
      }
      if (current) {
        const [n, last] = native.faults();
        if (n > current.faults)
          current.fail(new Error(`the test's code faulted (the runner's budget, as a mod's): ${last}`), "error");
        else if (frame >= current.timeoutAt)
          current.fail(new Error(`timed out: not done within ${current.timeout} frames (a test's \`timeout\`, in `
            + "frames, sets another)"), "error");
      }
    }
    // (a fake game steps the runner itself, after each whole frame: a test resumes once the frame is done)
    if (fake)
      native.onStep((kind, info) => {
        // (the fake game's own part of the frame first: its network's servers answer what the frame sent)
        fake.stepped(kind, JSON.parse(info));
        if (kind === "frame")
          tick();
      });
    else
      api.game.frame.on(tick);

    // ---- the controller: one filter holds what the setup API presses, replays and holds ----
    let filter = null;
    function pressing() {
      if (filter || !held.length)
        return;
      filter = api.input.pad.intercept((draft) => {
        for (let i = held.length - 1; i >= 0; i--)
          if (frame >= held[i].until)
            held.splice(i, 1);
        for (const h of held) {
          if (frame < h.from)
            continue;
          for (const b of h.buttons)
            draft.buttons[b] = true;
          if (h.left)
            draft.left.x = h.left.x, draft.left.y = h.left.y;
          if (h.right)
            draft.right.x = h.right.x, draft.right.y = h.right.y;
        }
        if (!held.length && filter) {
          const f = filter;
          filter = null;
          f.off();
        }
      });
    }
    function hold(input, frames, from = frame + 1) {
      const names = typeof input === "string" ? [input] : Array.isArray(input) ? input : input.buttons ?? [];
      const buttons = new Set(Array.from(names, buttonOf));
      held.push({ from, until: from + frames, buttons, left: input.left ?? null, right: input.right ?? null });
      pressing();
    }

    const framesLater = (n) => new Promise((resolve) => waits.push({ at: frame + Math.max(1, n | 0), resolve }));
    function until(what, test, frames) {
      return new Promise((resolve, reject) => waits.push({ until: frame + frames, frames, test, what, resolve, reject }));
    }
    async function inPlay(what, frames = 1800) {
      await until(`${what}: the game in play`, () => {
        const s = state();
        return s.mode === "play" && playerState() !== null;
      }, frames);
    }

    // (in play and staying there: a map's arrival plays its own event (mode "movie") after the load's end, so a teleport or
    //  an age switch is over once Hero has been in play for `quiet` frames in a row)
    async function settled(what, quiet = 30, frames = 1800) {
      let run = 0;
      await until(`${what}: the game in play for ${quiet} frames`, () => {
        const s = state();
        run = s.mode === "play" && playerState() !== null ? run + 1 : 0;
        return run >= quiet;
      }, frames);
    }

    // ---- the real game as a test's `game` ----
    // (the mod's log, read once a frame however often a predicate looks)
    let logFrame = -1, logLines = [];
    function modLog() {
      if (logFrame !== frame) {
        logLines = api.mods.logs(modId);
        logFrame = frame;
      }
      return logLines;
    }
    function makeGame(test) {
      const subs = [];
      let self = null;   // (the Proxy the test holds: what every call returns, so a chained call is refused the same way)
      const g = {
        isReal: !fake,
        get frame() { return state().frame; },
        get time() { return (Date.now() - started) / 1000; },
        get started() { return true; },
        get stopped() { return false; },
        // (the mod under test's log from its start, as the fake game's game.logs is: claysong/mods logs(), which keeps a
        //  tested mod's whole log in the test mode; its faults apart, as game.faults)
        get logs() {
          return modLog().filter((l) => !/^fault in |^stopped after /.test(l.text))
            .map((l) => ({ level: l.level, text: l.text, frame: l.frame }));
        },
        get faults() {
          return modLog().filter((l) => /^fault in /.test(l.text)).map((l) => {
            const t = l.text.replace(/^fault in /, "");
            const at = t.indexOf(": ");
            return { frame: l.frame, time: 0, where: at < 0 ? t : t.slice(0, at), name: "Fault",
              message: at < 0 ? t : t.slice(at + 2), stack: "" };
          });
        },
        async start() { await inPlay("start()"); return self; },
        async frames(count = 1) { await framesLater(count); return self; },
        stop() { return self; },
        hasFeature: (name) => L.has(name),
        state,
        player: playerState,
        actors: (query) => api.actors.list(query),
        flag(name) { return api.game.flags.has(name) ? api.game.flags.get(name) : undefined; },
        setFlag(name, value) {
          api.game.flags.set(name, value);
          return self;
        },
        setPlayer(partial) {
          if (partial === null)
            throw new FakeOnlyError("setPlayer(null)");
          const { position, velocity, ...rest } = partial;
          if (velocity)
            throw new FakeOnlyError("setPlayer({ velocity })");
          if (position) {
            const p = playerState();
            api.player.setPosition({ x: position.x ?? p.position.x, y: position.y ?? p.position.y,
              z: position.z ?? p.position.z });
          }
          if (Object.keys(rest).length)
            api.player.set(rest);
          return self;
        },
        give(item, count = 1) {
          return api.items.grant(item, { count });
        },
        skip(reason) { throw new SkipTest(reason); },

        // ---- the setup API ----
        async loadSave(name) {
          const from = native.save();
          if (from !== name)
            throw new SkipTest(from === null
              ? `needs the save "${name}": this run did not say which save it started from (start it with `
                + `HOS_MOD_TESTS_SAVE=${name} from that save; scripts/dev.py game-tests --save ${name})`
              : `needs the save "${name}": this run started from "${from}"`);
          await settled(`loadSave("${name}")`);
          return self;
        },
        async teleport(map, position) {
          await inPlay(`teleport("${map}")`);
          if (state().map !== map) {
            const adult = state().age === "adult";
            const list = native.destinations();
            let index = typeof map === "number" ? map : list.findIndex((d) => d[adult ? 1 : 0] === map);
            if (index < 0)
              index = list.findIndex((d) => d[0] === map || d[1] === map);
            if (index < 0 || index >= list.length)
              throw new Error(`teleport("${map}"): no teleport destination has that map (they are: `
                + `${[...new Set(list.flat().filter(Boolean))].join(", ")})`);
            // (the game takes one teleport every 8 s: one asked sooner is refused "still in progress", so the test asks again
            //  once that has passed, as a player would, up to three times)
            for (let attempt = 0; ; attempt++) {
              try {
                await ticket(`teleport("${map}")`, native.teleport(index));
                break;
              } catch (e) {
                if (attempt >= 2 || !/still in progress/.test(String(e && e.message)))
                  throw e;
                await framesLater(5 * 60);
              }
            }
            const want = typeof map === "number" ? null : map;
            await until(`teleport("${map}"): the map loaded`, () => {
              const s = state();
              return s.mode === "play" && (want === null || s.map === want) && playerState() !== null;
            }, 1800);
            await settled(`teleport("${map}")`);   // (the arrival's own event: Hero is placed once it ends)
          }
          if (position)
            await g.setPosition(position);
          return self;
        },
        async setPosition(position) {
          await inPlay("setPosition()");
          if (!api.player.setPosition(position))
            throw new Error("setPosition(): the game did not take it (not in play)");
          await framesLater(2);
          return self;
        },
        async switchAge(age) {
          await inPlay(`switchAge("${age}")`);
          if (state().age === age)
            return self;
          await ticket(`switchAge("${age}")`, native.age(age === "adult"));
          await until(`switchAge("${age}"): the map loaded`, () => state().mode === "play" && state().age === age, 1800);
          await settled(`switchAge("${age}")`);
          return self;
        },
        async press(button, frames = PRESS_FRAMES) {
          hold(button, frames);
          await framesLater(frames + 1);
          return self;
        },
        hold(button, frames = PRESS_FRAMES) {
          hold(button, frames);
          return self;
        },
        release() {
          held.length = 0;
          return self;
        },
        async replay(script) {
          const steps = parseReplay(script);
          const from = frame + 1;
          for (const s of steps)
            hold({ buttons: s.buttons, left: s.left, right: s.right }, s.frames, from + s.at);
          const end = steps.reduce((m, s) => Math.max(m, s.at + s.frames), 0);
          await framesLater(end + 1);
          return self;
        },
        record(frames) {
          if (recording)
            throw new Error("record(): one recording at a time");
          return new Promise((resolve) => { recording = { frames: [], until: frame + frames, resolve }; });
        },
        waitFor(what, timeoutFrames = 600, filter) {
          if (typeof what === "function")
            return until("waitFor(predicate)", what, timeoutFrames);
          if (typeof what !== "string" || !/^[a-z]+(\.[a-zA-Z]+)+$/.test(what))
            throw new TypeError("waitFor(event, timeoutFrames): an event's name (\"actors.damaged\") or a predicate");
          const parts = what.split(".");
          let target = api[parts[0]];
          for (const p of parts.slice(1))
            target = target && target[p];
          if (!target)
            throw new TypeError(`waitFor("${what}"): no such event in the API`);
          return new Promise((resolve, reject) => {
            let sub = null, timer = null;
            const done = (fn, v) => {
              if (sub) sub.off();
              const i = waits.indexOf(timer);
              if (i >= 0) waits.splice(i, 1);
              fn(v);
            };
            const got = (payload) => done(resolve, payload);
            // (a filter, game.textShown: its draft seen, left as it is)
            sub = typeof target === "function" ? target((draft) => got({ ...draft }), filter)
              : target.on(got, filter);
            subs.push(sub);
            timer = { at: frame + timeoutFrames, resolve: () => done(reject, new WaitTimeout(`waitFor("${what}")`,
              timeoutFrames)) };
            waits.push(timer);
          });
        },
      };
      if (fake)
        fake.extend(g, { framesLater, until, self: () => self, hold, held, modId, frame: () => frame });
      g.cleanup = () => {
        for (const s of subs)
          try { s.off(); } catch { /* (gone already) */ }
        held.length = 0;
      };
      self = new Proxy(g, {
        get(t, k) {
          if (typeof k === "string" && FAKE_ONLY.has(k) && !(k in t))
            throw new FakeOnlyError(k);
          return t[k];
        },
      });
      return self;
    }
    async function ticket(what, t) {
      if (!t)
        throw new Error(`${what}: the game took no request`);
      const r = await until(`${what}: the game's answer`, () => {
        const [s] = native.result(t);
        return s !== 0 ? native.result(t) : null;
      }, 900);
      if (r[0] === -1)
        throw new Error(`${what}: refused: ${r[1]}`);
      if (r[0] === -2)
        throw new Error(`${what}: replaced by another request`);
      return r;
    }

    // ---- the run ----
    async function each(file, name, entry) {
      const o = options(entry);
      const t = { file, name, status: "passed", message: "", stack: "", frames: 0, ms: 0 };
      result.tests.push(t);
      if (o.error)
        return Object.assign(t, { status: "error", message: o.error });
      if (!o.game && !fake)
        return Object.assign(t, { status: "skipped", message: "fake game only" });
      if (!o.fake && fake)
        return Object.assign(t, { status: "skipped", message: "real game only" });
      if (o.skip)
        return Object.assign(t, { status: "skipped", message: o.skip });
      const t0 = Date.now(), f0 = frame;
      const test = { gameFrame: state().frame };
      const game = makeGame(test);
      try {
        await new Promise((resolve, reject) => {
          current = { timeoutAt: frame + o.timeout, timeout: o.timeout, faults: native.faults()[0],
            fail: (err) => reject(err) };
          Promise.resolve().then(() => o.run(game, assert)).then(resolve, reject);
        });
      } catch (err) {
        const skipped = err && err.name === "SkipTest";
        t.status = skipped ? "skipped" : err && err.name === "AssertionError" ? "failed" : "error";
        t.message = err && err.message !== undefined ? (skipped ? err.message : `${err.name}: ${err.message}`) : String(err);
        t.stack = skipped ? "" : String(err && err.stack || "");
      } finally {
        current = null;
        game.cleanup();
        t.ms = Date.now() - t0, t.frames = frame - f0;
      }
      say(`mod tests: ${t.status === "passed" ? "ok" : t.status === "skipped" ? "skip" : "not ok"} - ${file}: ${name}`
        + (t.status === "passed" ? "" : ` (${t.message.split("\n")[0]})`));
    }

    (async () => {
      say(`mod tests: ${modId}: ${files.length} test file${files.length === 1 ? "" : "s"}, waiting for the game to be in `
        + "play");
      let ready = true;
      try {
        // (a fake game starts on its title screen, its mod not started yet: each test sets it up)
        if (!fake)
          await inPlay("the run", 36000);
      } catch (err) {
        ready = false;
        result.error = `the game was never in play (10 minutes): ${err.message}`;
      }
      let n = 0;   // (the tests the filter keeps so far: a fake game's run takes the one numbered `pick`)
      for (const [file, ns] of files) {
        const tests = ns && ns.default;
        if (!tests || typeof tests !== "object") {
          if (pick === null || n++ === pick)
            result.tests.push({ file, name: "(the file)", status: "error", frames: 0, ms: 0, stack: "",
              message: "its default export must be an object of { \"test name\": async (game, assert) => {...} }" });
          continue;
        }
        for (const [name, entry] of Object.entries(tests)) {
          if (only !== null && !name.includes(only))
            continue;
          if (pick !== null && n++ !== pick)
            continue;
          if (!ready) {
            result.tests.push({ file, name, status: "error", message: result.error, stack: "", frames: 0, ms: 0 });
            continue;
          }
          await each(file, name, entry);
        }
      }
      result.ms = Date.now() - started;
      if (pick !== null)
        result.total = n;
      const s = summary(result);
      native.report(JSON.stringify(s), junit(s), s.passed, s.failed, s.skipped);
    })().catch((err) => {
      result.error = `the runner failed: ${err && err.stack || err}`;
      const s = summary(result);
      native.report(JSON.stringify(s), junit(s), s.passed, s.failed, s.skipped);
    });
  }

  return { run, parseReplay, replayAt, toReplay, options, junit, summary, assert, AssertionError, FakeOnlyError, SkipTest,
    WaitTimeout, FAKE_ONLY: [...FAKE_ONLY], DEFAULT_TIMEOUT, PRESS_FRAMES };
})
