// The misbehaving test mod's tests: each misdeed becomes the fault the docs promise, and the fake game (and the test
// runner) go on afterwards. Map names are the mod's own made-up ones.
//
// `Longshot.exe mod test` hands each test a strict fake game, where a fault fails the frames() that met it: that is how
// the first tests see each fault's name. The last ones need the game's own rule (a mod that faults 3 times in a minute
// is stopped), so they make a lenient game for the same mod.

import type { FakeGame, Tests } from "claysong/testing";

/** Runs body with the game started again as a lenient one (strict: false) for this mod, and stops it afterwards. */
async function lenient(game: FakeGame, body: (g: FakeGame) => Promise<void>) {
  const g = game.fresh({ strict: false });
  try {
    await body(g);
  } finally {
    g.stop();
  }
}

export default {
  // ---- each misdeed, by name (strict) ----

  "a call without its permission: PermissionError, and the mod does not start": async (game, assert) => {
    game.revoke("state.read");
    await assert.rejects(game.start(), /PermissionError: claysong\/game update\.on\(\) needs the permission "state\.read"/);
    assert.deepEqual(game.logs, []);
  },

  "flooding the log: no error; past 100 lines they are dropped, and the log says how many": async (game, assert) => {
    game.enterMap("misbehave-flood");
    await game.frames(1);
    assert.equal(game.logs.filter((l) => l.text.startsWith("flood line ")).length, 100);
    assert.deepEqual(game.faults, []);
    // (the second is over: the game says the count at the mod's next line, in the game's own log (the host's, as the
    // player's log file has it); the mod's own log holds its lines and nothing else)
    await game.frames(1, { dt: 1 });
    assert.deepEqual(game.logs.filter((l) => !l.text.startsWith("flood line ")), []);
    assert.ok(game.hostLogs.some((l) => l.level === "warn"
      && l.text.endsWith("local/misbehaving-test-mod: 50 log lines dropped (more than 100 in a second)")),
      JSON.stringify(game.hostLogs.filter((l) => l.text.includes("dropped"))));
  },

  "a listener that never returns: Timeout, and the game goes on": async (game, assert) => {
    game.enterMap("misbehave-loop");
    await assert.rejects(game.frames(1),
      /the mod threw in game\.update at frame 1: Error: interrupted: it ran past the 5 ms of CPU it may/);
    game.enterMap("calm-room");
    await game.frames(3);                          // the realm still works: no new fault
    assert.deepEqual(game.faults.map((f) => f.name), ["Error"]);
    assert.equal(game.stopped, false);
  },

  "a number for a feature's name: ArgumentError": async (game, assert) => {
    game.enterMap("misbehave-wrong-type");
    await assert.rejects(game.frames(1), /ArgumentError: claysong has\(\): argument 1 \(feature\) of has must be a feature's name, not a number/);
  },

  "a name that is no feature of this API: false, not an error": async (game, assert) => {
    game.enterMap("misbehave-unknown-feature");
    await game.frames(1);
    assert.ok(game.logs.some((l) => l.text === "mana: false"));
    assert.deepEqual(game.faults, []);
  },

  "a missing argument: ArgumentError": async (game, assert) => {
    game.enterMap("misbehave-no-argument");
    await assert.rejects(game.frames(1), /ArgumentError: claysong\/game flags\.has\(\): game\.flags\.has takes 1 argument, not 0/);
  },

  "a lone surrogate: ArgumentError, and nothing logged": async (game, assert) => {
    game.enterMap("misbehave-lone-surrogate");
    await assert.rejects(game.frames(1), /ArgumentError: .*lone surrogate/);
    assert.deepEqual(game.logs, []);
  },

  "an option on() does not have: ArgumentError, naming it": async (game, assert) => {
    game.enterMap("misbehave-bad-option");
    await assert.rejects(game.frames(1), /ArgumentError: claysong\/game update\.on\(\): its options have no field "once"/);
  },

  "the API's objects are frozen: assigning to one throws": async (game, assert) => {
    game.enterMap("misbehave-assign");
    await assert.rejects(game.frames(1), /the mod threw in game\.update at frame 1: TypeError/);
  },

  "a non-finite number is refused (API 0.1 takes none from a mod: the test's own setters show the check)":
    async (game, assert) => {
      assert.throws(() => game.setPlayer({ position: { x: Number.NaN } }), /setPlayer\.position\.x must be a finite number/);
      assert.throws(() => game.setState({ mode: "play", map: "calm-room", age: "child", timeOfDay: Infinity }),
        /setState\.timeOfDay must be a finite number/);
    },

  "a listener that throws: the fault carries the mod's error": async (game, assert) => {
    game.enterMap("misbehave-throw");
    await assert.rejects(game.frames(1), /the mod threw in game\.update at frame 1: Error: thrown on purpose/);
    assert.equal(game.faults[0].where, "game.update");
  },

  // ---- writes refused (state.write: the deny list, the kinds, the ranges, play only) ----

  "writing a flag on the deny list: WriteRefusedError, and the flag untouched": async (game, assert) => {
    game.enterMap("misbehave-write-denied").setFlag("Sequence_IsChildhood", 1, { kind: "bool" });
    await assert.rejects(game.frames(1),
      /WriteRefusedError: claysong\/game flags\.set\(\): "Sequence_IsChildhood" is on the deny list/);
    assert.equal(game.flag("Sequence_IsChildhood"), 1);
    assert.deepEqual(game.writes.map((w) => w.result), ["WriteRefusedError"]);
  },

  "more life than the heart containers: ArgumentError, not clamped, and nothing written": async (game, assert) => {
    game.enterMap("misbehave-write-too-much").setPlayer({ life: 8, maxLife: 12, rupees: 0 });
    await assert.rejects(game.frames(1),
      /ArgumentError: claysong\/player set\(\): 16 is outside "PlayerStatus\.Life"'s range, 0 to 12/);
    assert.equal(game.flag("PlayerStatus.Life"), 8);
    assert.equal(game.flag("PlayerStatus.CurrentRupee"), 0, "player.set writes all of its fields or none");
  },

  "a field PlayerChanges does not have: ArgumentError": async (game, assert) => {
    game.enterMap("misbehave-write-no-field");
    await assert.rejects(game.frames(1), /ArgumentError: .*mana/);
  },

  "a flag of a kind no mod writes: WriteRefusedError": async (game, assert) => {
    game.enterMap("misbehave-write-enum").setFlag("example.option", 0, { kind: "enum" });
    await assert.rejects(game.frames(1),
      /WriteRefusedError: claysong\/game flags\.set\(\): "example\.option" is a flag of a kind no mod writes/);
  },

  "a counter past 32 bits: ArgumentError": async (game, assert) => {
    game.enterMap("misbehave-write-overflow").setFlag("example.counter", 0);
    await assert.rejects(game.frames(1), /ArgumentError: .*2147483648 is outside the values of example\.counter's kind, int/);
    assert.equal(game.flag("example.counter"), 0);
  },

  "a write outside play: false, nothing written, no fault": async (game, assert) => {
    game.enterMap("misbehave-write-paused").setState({ mode: "paused" }).setFlag("example.switch", 0, { kind: "bool" });
    await game.frames(1);
    assert.deepEqual(game.logs.map((l) => l.text), ["write while paused: false"]);
    assert.equal(game.flag("example.switch"), 0);
    assert.deepEqual(game.writes.map((w) => w.result), ["later"]);
  },

  "a write in play: true, and made by the end of the frame": async (game, assert) => {
    game.enterMap("misbehave-write-paused").setFlag("example.switch", 0, { kind: "bool" });
    await game.frames(1);
    assert.deepEqual(game.logs.map((l) => l.text), ["write while paused: true"], "(in play now: taken)");
    assert.equal(game.flag("example.switch"), 1, "made by the end of the frame");
  },

  "a write without state.write: PermissionError, before anything is looked at": async (game, assert) => {
    game.revoke("state.write");
    game.enterMap("misbehave-write-paused").setFlag("example.switch", 0, { kind: "bool" });
    await assert.rejects(game.frames(1),
      /PermissionError: claysong\/game flags\.set\(\) needs the permission "state\.write"/);
    assert.deepEqual(game.writes, []);
  },

  // ---- the fault count (lenient, as in the game) ----

  "three faults in a minute stop the mod, and a stopped mod hears nothing": async (game, assert) => {
    await lenient(game, async (g) => {
      g.enterMap("misbehave-throw");
      await g.frames(10);                          // no rejection: faults are counted, not thrown
      assert.equal(g.faults.length, 3);
      assert.equal(g.stopped, true);
      // (the game's frames go on after a mod's stop: what stops is the mod, which hears nothing more, its log and its
      // faults as they were at the stop)
      const logs = g.logs.length, faults = g.faults.length;
      g.enterMap("calm-room");
      await g.frames(5);
      assert.equal(g.logs.length, logs, "nothing of the mod runs after the stop");
      assert.equal(g.faults.length, faults);
      assert.equal(g.stopped, true);
    });
  },

  "faults further apart than a minute do not stop it": async (game, assert) => {
    await lenient(game, async (g) => {
      g.enterMap("misbehave-throw");
      await g.frames(5, { dt: 30 });               // one fault every 30 s: never 3 within 60 s
      assert.equal(g.faults.length, 5);
      assert.equal(g.stopped, false);
    });
  },

  "every kind of fault counts toward the stop": async (game, assert) => {
    await lenient(game, async (g) => {
      for (const map of ["misbehave-no-argument", "misbehave-wrong-type", "misbehave-lone-surrogate"]) {
        g.enterMap(map);
        await g.frames(1);
      }
      assert.deepEqual(g.faults.map((f) => f.name), ["ArgumentError", "ArgumentError", "ArgumentError"]);
      assert.equal(g.stopped, true);
    });
  },
} satisfies Tests;
