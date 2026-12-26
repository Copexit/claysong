// The reconciler's rules (docs/modding/ui.md), through the fake game's UI (game.ui), which applies each batch with the
// game's own host and lays it out as the game does. Each test picks a case of src/main.tsx with the setting "case" before
// the mod starts. game.ui.lastBatch is the last batch's changes, [op, id] each (["text", id, text] a Text's).

import type { FakeGame, Tests } from "claysong/testing";

const start = async (game: FakeGame, name: string) => {
  game.setSetting("case", name);
  await game.frames(1);
};
const ops = (game: FakeGame) => game.ui.lastBatch?.map((op) => op[0]) ?? [];
/** The kit's Toggle (a Pressable) by its label: on when it is selected */
const toggleOn = (game: FakeGame, label: string) =>
  game.ui.find({ kind: "Pressable", label }).props?.selected === true;
/** The roots shown on a surface, as their texts */
const rootsOn = (game: FakeGame, surface: string) =>
  game.ui.nodes(surface).filter((n) => n.parent === 0).map((n) => game.ui.text(n));

export default {
  "the first frame's batch makes the tree and mounts it": async (game, assert) => {
    await start(game, "idle");
    assert.deepEqual(ops(game), ["create", "create", "text", "insert", "mount"]);
    assert.equal(game.ui.window("idle")?.open, true);
    assert.equal(game.ui.text(), "still");
  },

  "an idle tree sends nothing": async (game, assert) => {
    await start(game, "idle");
    const commits = game.ui.commits;
    await game.frames(20);
    assert.equal(game.ui.commits, commits);
  },

  "keyed children keep their state when they move, and move without being made again": async (game, assert) => {
    await start(game, "keys");
    assert.equal(game.ui.text(), "a 0 +a b 0 +b c 0 +c Reverse Drop first");
    game.ui.activate("+b");
    await game.frames(1);
    assert.deepEqual(game.ui.lastBatch, [["text", game.ui.find("b 1").id, "b 1"]]);
    game.ui.activate("Reverse");
    await game.frames(1);
    assert.equal(game.ui.text(), "c 0 +c b 1 +b a 0 +a Reverse Drop first");
    assert.ok(ops(game).every((op) => op === "insert"), JSON.stringify(game.ui.lastBatch));
    game.ui.activate("Drop first");
    await game.frames(1);
    assert.deepEqual(ops(game), ["remove"]);
    assert.equal(game.ui.text(), "b 1 +b a 0 +a Reverse Drop first");
  },

  "effects run after the commit, and their cleanups when the component goes": async (game, assert) => {
    await start(game, "effects");
    assert.deepEqual(game.logs.map((l) => l.text), ["child mounted"]);
    game.ui.activate("Toggle child");
    await game.frames(1);
    assert.deepEqual(game.logs.map((l) => l.text), ["child mounted", "child gone"]);
    assert.equal(game.ui.text(), "Toggle child");
  },

  "a flush cut short (no finally ran) leaves no dead UI: the next one resets the host and renders anew": async (game, assert) => {
    await start(game, "hang");
    assert.equal(game.ui.text(), "waiting Hang");
    game.ui.activate("Hang");
    await assert.rejects(game.frames(1), /interrupted: it ran past the 5 ms of CPU/);   // (cut in the middle of a render: nothing committed)
    assert.equal(game.ui.text(), "waiting Hang");
    game.ui.activate("Hang");   // (the next request: the trees made again from their elements, the host reset)
    await game.frames(1);
    assert.equal(game.ui.lastBatch?.[0][0], "reset");
    assert.equal(game.ui.text(), "waiting Hang");
    game.ui.activate("Hang");
    await game.frames(1);
    assert.equal(game.ui.text(), "came back Hang");
  },

  "a component that throws is a fault naming it, and its mount goes": async (game, assert) => {
    await start(game, "throws");
    game.ui.activate("Arm");
    await assert.rejects(game.frames(1), /<Bomb> threw while it rendered: RangeError: boom/);
    assert.equal(game.ui.window("throws"), null);
  },

  "hooks out of order are a fault that says so": async (game, assert) => {
    await start(game, "order");
    game.ui.activate("Flip");
    await assert.rejects(game.frames(1), /<Order> threw while it rendered: Error: useRef\(\) was useState\(\) the last render/);
  },

  "useFrame runs every frame while the component is there": async (game, assert) => {
    await start(game, "frame");
    assert.equal(game.ui.text(), "ticks 0");
    await game.frames(3);
    assert.equal(game.ui.text(), "ticks 3");
  },

  "useGame renders again only when the selection changes": async (game, assert) => {
    game.enterMap("test-field").setPlayer({ rupees: 5 });
    await start(game, "game");
    assert.equal(game.ui.text(), "rupees 5 renders 1");
    await game.frames(5);
    assert.equal(game.ui.text(), "rupees 5 renders 1");
    game.setPlayer({ rupees: 7 });
    await game.frames(1);
    assert.equal(game.ui.text(), "rupees 7 renders 2");
  },

  "useGame compares a new object shallowly by default": async (game, assert) => {
    game.enterMap("test-field").setPlayer({ life: 12, rupees: 5 });
    await start(game, "purse");
    assert.equal(game.ui.text(), "life 12 tens 0 renders 1");
    await game.frames(5);   // (a new { life, rupees } each update, the same parts: no render)
    assert.equal(game.ui.text(), "life 12 tens 0 renders 1");
    game.setPlayer({ life: 8 });
    await game.frames(1);
    assert.equal(game.ui.text(), "life 8 tens 0 renders 2");
  },

  "useGame's isEqual decides when given": async (game, assert) => {
    game.enterMap("test-field").setPlayer({ rupees: 5 });
    await start(game, "tens");
    assert.equal(game.ui.text(), "rupees 5 renders 1");
    game.setPlayer({ rupees: 9 });
    await game.frames(2);   // (5 and 9: the same ten, so the same to it)
    assert.equal(game.ui.text(), "rupees 5 renders 1");
    game.setPlayer({ rupees: 12 });
    await game.frames(1);
    assert.equal(game.ui.text(), "rupees 12 renders 2");
  },

  "useSetting reads and sets a declared setting, and hears the player change it": async (game, assert) => {
    await start(game, "settings");
    assert.equal(toggleOn(game, "Loud"), false);
    game.ui.activate(game.ui.find({ kind: "Pressable", label: "Loud" }));
    await game.frames(1);
    assert.equal(game.setting("loud"), true);
    await game.frames(1);
    assert.equal(toggleOn(game, "Loud"), true);
    game.setSetting("loud", false);
    await game.frames(1);
    assert.equal(toggleOn(game, "Loud"), false);
  },

  "SettingRow draws a declared setting as its standard row, bound to its value": async (game, assert) => {
    await start(game, "settingrows");
    assert.equal(toggleOn(game, "Loud"), false);
    game.ui.activate(game.ui.find({ kind: "Pressable", label: "Loud" }));
    await game.frames(1);
    assert.equal(game.setting("loud"), true);
    await game.frames(1);
    assert.equal(toggleOn(game, "Loud"), true);
    game.setSetting("loud", false);
    await game.frames(1);
    assert.equal(toggleOn(game, "Loud"), false);
    assert.equal(game.ui.find({ kind: "TextInput" }).value, "settingrows");
    assert.ok(game.ui.find("Case"), "the text setting's row is labelled");
  },

  "a slot is filled by a mount on it, after its own children": async (game, assert) => {
    await start(game, "slots");
    await game.frames(1);   // (the fill is mounted by an effect, after the first batch: it shows a frame later)
    assert.equal(game.ui.text(), "host own filled");
    assert.deepEqual(rootsOn(game, "slot"), ["filled"]);
    assert.ok(game.ui.find({ kind: "Slot", name: "extra" }));
  },

  "text typed and submitted, and a list's item chosen": async (game, assert) => {
    await start(game, "chat");
    game.ui.submit(game.ui.find({ kind: "TextInput", label: "Message" }), "hello");
    await game.frames(2);
    assert.equal(game.ui.text(), "hello");
    assert.equal(game.ui.find({ kind: "TextInput" }).value, "");
    game.ui.press("hello");
    await game.frames(1);
    assert.deepEqual(game.logs.map((l) => l.text), ["picked 0 hello"]);
  },

  "a batch the host refuses is a fault, and nothing of it is kept": async (game, assert) => {
    await start(game, "refused");
    game.ui.activate("Break");
    await assert.rejects(game.frames(1), /\(style\): .*opacity is a number from 0 to 1/);
    assert.equal(game.ui.look(game.ui.find("x")).opacity, 1);
  },

  "a Canvas draws when it renders, and sends its list only when it changed": async (game, assert) => {
    await start(game, "canvas");
    assert.deepEqual(game.ui.canvas().map((c) => c.op), ["rect", "clip", "circle", "unclip", "text"]);
    assert.deepEqual(game.ui.canvas()[0], { op: "rect", x: 0, y: 0, w: 100, h: 60, fill: null,
      stroke: game.ui.color("$border"), lineWidth: 2, radius: 0 });
    const text = game.ui.canvas()[4];
    assert.deepEqual([text.x, text.y, text.text, text.size, text.align, text.bold], [50, 4, "n 1", 21, "center", false]);
    game.ui.activate("More");
    await game.frames(1);
    assert.equal(game.ui.canvas().filter((c) => c.op === "circle").length, 2);
    assert.ok(ops(game).includes("draw"));
    game.ui.activate("Other");   // (the Canvas renders again with a new onDraw: the same list, so none is sent)
    await game.frames(1);
    assert.ok(!ops(game).includes("draw"), JSON.stringify(game.ui.lastBatch));
    const commits = game.ui.commits;
    await game.frames(10);
    assert.equal(game.ui.commits, commits, "an idle canvas costs nothing");
  },

  "an onDraw that throws is a fault of the component that holds the Canvas": async (game, assert) => {
    await start(game, "canvas");
    game.ui.activate("Boom");
    await assert.rejects(game.frames(1), /<Drawing> threw while it rendered: RangeError: drawn wrong/);
    assert.equal(game.ui.window("canvas"), null);
  },

  "past a canvas's 10,000 commands, the draw call throws": async (game, assert) => {
    game.setSetting("case", "many");
    await assert.rejects(game.frames(1), /a Canvas draws at most 10000 commands/);
  },

  "an image that is not there fails and keeps its place; a name that is no icon is refused": async (game, assert) => {
    await start(game, "pictures");
    await game.frames(1);   // (an image is read at the frame's end)
    const im = game.ui.image();
    assert.equal(im.src, "images/missing.png");
    assert.equal(im.state, "failed");
    assert.ok((im.why ?? "") !== "", "the log says why");
    assert.equal(game.ui.layout(game.ui.find({ kind: "Image" })).width, 64, "its place kept");
    game.ui.activate("Bad icon");
    await assert.rejects(game.frames(1), /"smiley" is no built-in icon/);
  },

  "HUD roots mounted from an effect, one with hideWithGame false": async (game, assert) => {
    // (which of them the game draws while it hides its own HUD is the host's: game-ui's core tests)
    await start(game, "huds");
    await game.frames(1);   // (the effect's mounts: sent at the end of the next frame's update)
    assert.deepEqual(rootsOn(game, "hud"), ["hearts", "timer"]);
  },

  "project(): a point in front of the camera visible, one behind it behind; null with no camera": async (game, assert) => {
    game.enterMap("ExampleField");
    await start(game, "project");
    await game.frames(1);
    assert.equal(game.ui.text(game.ui.find({ kind: "Window", title: "project" })), "true false / false true");
  },

  "memo: a line is drawn again only when its props changed by their fields": async (game, assert) => {
    await start(game, "memo");
    const lines = () => game.logs.map((l) => l.text).filter((t) => t.startsWith("line "));
    assert.deepEqual(lines(), ["line a", "line b"]);
    game.ui.activate("Again");
    await game.frames(1);
    assert.deepEqual(lines(), ["line a", "line b"], "rows made anew with the same fields: neither drawn again");
    game.ui.activate("Bump b");
    await game.frames(1);
    assert.deepEqual(lines(), ["line a", "line b", "line b"], "b changed: b alone drawn again");
    assert.equal(game.ui.text(), "a 0 b 1 Again Bump b");
  },
} satisfies Tests;
