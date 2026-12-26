// Hero HUD's tests, run with `Longshot.exe mod test` on the game's engine over a fake game, which lays the mod's UI out
// as the game does (game.ui) and lets a test read the trees and act as the player. Map names are made up.
// The UI shows from the end of the first frame (the batch is sent at the end of each frame's update), so a test steps
// a frame before it reads; a change an effect makes (the window's list) shows a frame later. The rupee log starts closed:
// its key (F7, the keybind setting "rupee_log") opens it, as the player would.

import type { FakeGame, Tests } from "claysong/testing";

const hudText = (game: FakeGame) =>
  game.ui.nodes("hud").filter((n) => n.parent === 0).map((n) => game.ui.text(n)).join(" ");

function windowText(game: FakeGame) {
  const w = game.ui.window("Rupees");
  if (!w || !w.open)
    throw new Error("no rupee log open");
  return game.ui.nodes("window").filter((n) => n.parent === 0).map((n) => game.ui.text(n)).join(" ");
}

/** The kit's Badge around a text: the box of its tone's colour. */
function badgeOf(game: FakeGame, text: string) {
  const b = game.ui.nodes().find((n) => n.kind === "Box" && n.children?.[0]?.text === text);
  if (!b)
    throw new Error(`no badge "${text}"`);
  return b;
}

/** The player presses the rupee log's key (F7) once, a frame on (the mod is running then): the window opens, or closes,
 *  at that frame's end */
async function pressKey(game: FakeGame) {
  await game.frames(1);
  game.input.holdKey("F7");
  await game.frames(1);
  game.input.releaseKey("F7");
  await game.frames(1);
}

export default {
  "shows the hearts and the rupees on the HUD": async (game, assert) => {
    game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12, rupees: 5 });
    await game.frames(1);
    assert.equal(hudText(game), "3 / 3 hearts 5 rupees");
    assert.deepEqual(game.ui.look(badgeOf(game, "5 rupees")).background, game.ui.color("$accent"));
  },

  "shows nothing of Hero on the title screen": async (game, assert) => {
    await game.frames(2);
    assert.equal(hudText(game), "");
    assert.equal(game.ui.nodes("world").length, 0);
  },

  "his rupees are over his head, in the world": async (game, assert) => {
    game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12, rupees: 7, position: { x: 10, y: 0, z: 4 } });
    await game.frames(1);
    const [label] = game.ui.nodes("world").filter((n) => n.parent === 0);
    assert.ok(label, "a World root");
    assert.equal(label.kind, "World");
    assert.equal(game.ui.text(label), "7");
  },

  "a low heart count is danger, and bold": async (game, assert) => {
    game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12, rupees: 0 });
    await game.frames(1);
    game.setPlayer({ life: 3 });
    await game.frames(1);
    const look = game.ui.look(game.ui.find("0.75 / 3 hearts"));
    assert.deepEqual(look.color, game.ui.color("$danger"));
    assert.equal(look.fontWeight, 700);
  },

  "sends nothing while nothing changes": async (game, assert) => {
    game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12, rupees: 5 });
    await game.frames(2);
    const commits = game.ui.commits;
    await game.frames(30);
    assert.equal(game.ui.commits, commits);
    game.setPlayer({ life: 8 });
    await game.frames(1);
    assert.equal(game.ui.commits, commits + 1);
    assert.deepEqual(game.ui.lastBatch, [["text", game.ui.find("2 / 3 hearts").id, "2 / 3 hearts"]]);
  },

  "the rupee log starts closed, and its key opens and closes it": async (game, assert) => {
    await game.frames(2);
    assert.equal(game.ui.windows().length, 0);
    await pressKey(game);
    assert.deepEqual(game.ui.windows().map((w) => w.title), ["Rupees"]);
    await pressKey(game);
    assert.equal(game.ui.windows().length, 0);
  },

  "opened, it leaves the game its input until the player clicks it, and a click outside gives it back": async (game,
    assert) => {
    await pressKey(game);
    assert.equal(game.ui.focused().window, null);
    game.ui.click("No change yet");
    await game.frames(1);
    assert.equal(game.ui.focused().window, game.ui.window("Rupees")!.root);
    game.ui.clickOutside();
    await game.frames(1);
    assert.equal(game.ui.focused().window, null);
    assert.equal(game.ui.windows().length, 1, "still open");
  },

  "the window lists each change of rupees, and Clear empties it": async (game, assert) => {
    game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12, rupees: 5 });
    await pressKey(game);
    assert.equal(windowText(game), "No change yet Clear");
    assert.equal(game.ui.find({ kind: "Pressable", label: "Clear" }).props?.disabled, true);
    game.setPlayer({ rupees: 25 });
    await game.frames(2);
    game.setPlayer({ rupees: 15 });
    await game.frames(2);
    assert.equal(windowText(game), "2 changes -10 15 +20 25 Clear");
    assert.deepEqual(game.ui.look(badgeOf(game, "15")).background, game.ui.color("$danger"));
    game.ui.activate(game.ui.find({ kind: "Pressable", label: "Clear" }));
    await game.frames(1);
    assert.equal(windowText(game), "No change yet Clear");
  },

  "it lists the changes made while it was closed": async (game, assert) => {
    game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12, rupees: 5 });
    await game.frames(1);
    game.setPlayer({ rupees: 8 });
    await game.frames(2);
    await pressKey(game);
    assert.equal(windowText(game), "1 change +3 8 Clear");
  },

  "choosing an entry logs it": async (game, assert) => {
    game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12, rupees: 5 });
    await pressKey(game);
    game.setPlayer({ rupees: 6 });
    await game.frames(2);
    game.ui.press("+1");
    await game.frames(1);
    assert.deepEqual(game.logs.map((l) => l.text), ["change 1: 1"]);
  },

  "the player closes the window: closed at once, onClose only hears it, and the key opens it again": async (game,
    assert) => {
    await pressKey(game);
    game.ui.click("No change yet");
    assert.equal(game.ui.windows().length, 1);
    game.ui.close("Rupees");
    assert.equal(game.ui.windows().length, 0);
    assert.equal(game.ui.focused().window, null);
    await game.frames(1);
    assert.deepEqual(game.logs.map((l) => l.text), ["rupee log closed"]);
    assert.equal(game.ui.windows().length, 0);
    await pressKey(game);   // (the handle says closed: one press opens it)
    assert.deepEqual(game.ui.windows().map((w) => w.title), ["Rupees"]);
  },
} satisfies Tests;
