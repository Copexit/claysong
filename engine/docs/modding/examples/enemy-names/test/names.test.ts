// Enemy Names' tests, against the fake game: actors a test places (game.setActor) are spawned at the next frame's poll,
// so a label is mounted a frame after; game.ui.worlds() is each World root as the game's host places it this frame,
// through the fake camera (game.camera: from (0, 1.6, 3) toward (0, 1, 0), 50 degrees, 16:9 unless a test sets it).

import type { FakeGame, Tests, UiTreeNode } from "claysong/testing";

const labels = (game: FakeGame) => game.ui.worlds().map((w) => game.ui.text(w.root));
// (the kit's Progress under a node: its track, 120 wide, and its fill's share of it and its colour)
function bars(game: FakeGame, within?: UiTreeNode) {
  const all = game.ui.nodes();
  const under = within ? new Set(game.ui.findAll({ kind: "Box" }, { within: all.find((n) => n.id === within.id
    && n.kind === within.kind) }).map((n) => n.id)) : null;
  return all.filter((n) => n.kind === "Box" && (!under || under.has(n.id)) && n.children?.length === 1
    && n.children[0].kind === "Box" && !n.children[0].children?.length && game.ui.layout(n).width === 120)
    .map((track) => {
      const fill = all.find((n) => n.parent === track.id && n.mod === track.mod)!;
      return { share: game.ui.layout(fill).width / 120, color: game.ui.look(fill).background };
    });
}
const debugText = (game: FakeGame) => {
  const p = game.ui.debugPage();
  if (!p)
    throw new Error("no debug page mounted");
  return p.open ? game.ui.text(p.root) : "";
};

export default {
  "a name over each enemy near Hero, from its type, with its health": async (game, assert) => {
    game.enterMap("test-field");
    game.setActor("a", { type: "Enemy_Peahat_Larva", life: 4, maxLife: 8, position: { x: 1, y: 0, z: -4 } });
    game.setActor("b", { type: "Enemy_DekuBaba", life: null, maxLife: null, position: { x: -2, y: 0, z: -6 } });
    game.setActor("c", { type: "Enemy_ReDead", life: 40, maxLife: 40, position: { x: 0, y: 0, z: -8 } });
    game.setActor("npc", { type: "Npc_Mido", life: 4, maxLife: 4, position: { x: 0, y: 0, z: -3 } });
    await game.frames(3);
    assert.deepEqual(labels(game).sort(), ["GreatTree Baba", "Peahat Larva", "ReDead"]);
    const larva = game.ui.worlds().find((w) => game.ui.text(w.root) === "Peahat Larva");
    if (!larva)
      throw new Error("no label for the Peahat Larva");
    assert.deepEqual(bars(game, larva.root).map((b) => b.share), [0.5]);
    assert.equal(bars(game).length, 2, "no bar for an enemy whose health is unknown");
  },

  "the host places each label over its enemy, and follows it with no new batch": async (game, assert) => {
    game.enterMap("test-field");
    game.setActor("a", { type: "Enemy_Octorok", life: 8, maxLife: 8, position: { x: 0, y: -0.5, z: -5 } });
    await game.frames(3);
    let [w] = game.ui.worlds();
    assert.ok(w.visible);
    assert.ok(Math.abs(w.x - 960) < 0.5, `centred across the picture (x ${w.x})`);
    assert.ok(w.y > 0 && w.y < 1080);
    const commits = game.ui.commits;
    game.setActor("a", { position: { x: 2, y: -0.5, z: -5 } });
    await game.frames(2);
    [w] = game.ui.worlds();
    assert.ok(w.visible && w.x > 1100, `moved right with the enemy (x ${w.x})`);
    assert.equal(game.ui.commits, commits, "the mod sent nothing: the host followed the actor");
    assert.deepEqual(w.point, { x: 2, y: 1, z: -5 }, "standing 1.5 m over the enemy's feet, where it is now");
  },

  "a label goes when its enemy leaves the range, is defeated or is removed": async (game, assert) => {
    game.enterMap("test-field");
    game.setActor("a", { type: "Enemy_Octorok", life: 8, maxLife: 8, position: { x: 0, y: 0, z: -5 } });
    game.setActor("b", { type: "Enemy_Keese", life: 2, maxLife: 2, position: { x: 1, y: 0, z: -5 } });
    game.setActor("c", { type: "Enemy_Tektite", life: 4, maxLife: 4, position: { x: -1, y: 0, z: -5 } });
    await game.frames(3);
    assert.equal(game.ui.worlds().length, 3);
    game.setActor("a", { position: { x: 0, y: 0, z: -30 } });   // (past 25 m of Hero)
    game.damage({ target: "b", hit: 2 });
    game.removeActor("c");
    await game.frames(3);
    assert.deepEqual(labels(game), []);
  },

  "a label behind the camera is hidden by the host": async (game, assert) => {
    game.enterMap("test-field");
    game.setActor("a", { type: "Enemy_Octorok", life: 8, maxLife: 8, position: { x: 0, y: 0, z: 10 } });
    await game.frames(3);
    const [w] = game.ui.worlds();
    assert.ok(w && !w.visible, "mounted (within 25 m of Hero) but not shown: it is behind the camera");
  },

  "health changes send the label again; nothing else does": async (game, assert) => {
    game.enterMap("test-field");
    game.setActor("a", { type: "Enemy_Octorok", life: 8, maxLife: 8, position: { x: 0, y: 0, z: -5 } });
    await game.frames(3);
    const idle = game.ui.commits;
    await game.frames(5);
    assert.equal(game.ui.commits, idle, "an idle frame sends no batch");
    game.damage({ target: "a", hit: 6 });
    await game.frames(2);
    const [bar] = bars(game);
    assert.equal(bar.share, 0.25);
    assert.deepEqual(bar.color, game.ui.color("$danger"));
  },

  "at most 32 labels, the nearest, among hundreds of actors": async (game, assert) => {
    // (Hero stands at the origin in the fake game once a map is entered: 40 enemies half a metre apart in a line ahead
    //  of him, and 300 others)
    game.enterMap("test-field");
    for (let i = 0; i < 40; i++)
      game.setActor("e" + i, { type: "Enemy_Keese", life: 2, maxLife: 2, position: { x: 0, y: 0, z: -1 - i * 0.5 } });
    for (let i = 0; i < 300; i++)
      game.setActor("o" + i, { type: i % 2 ? "Npc_Mido" : "Obj_Pot", life: null, maxLife: null,
        position: { x: (i % 20) - 10, y: 0, z: -(i / 20) } });
    // (32 labels made at once take a few frames more: a flush renders a slice of them; until none is left)
    await game.frames(2);
    for (let i = 0; i < 30 && game.ui.pending; i++)
      await game.frames(1);
    const worlds = game.ui.worlds();
    assert.equal(worlds.length, 32);
    assert.ok(worlds.every((w) => game.ui.text(w.root) === "Keese"), "enemies only");
  },

  "no Hero, no labels": async (game, assert) => {
    game.setActor("a", { type: "Enemy_Octorok", life: 8, maxLife: 8, position: { x: 0, y: 0, z: -5 } });
    await game.frames(3);
    assert.deepEqual(game.ui.worlds(), []);
  },

  "without gfx.world the mod cannot mount its labels": async (game, assert) => {
    // (a World root is the world layer's: the game asks gfx.world for it, as mod.toml does, not ui.hud)
    game.revoke("gfx.world");
    game.enterMap("test-field");
    game.setActor("a", { type: "Enemy_Octorok", life: 8, maxLife: 8, position: { x: 0, y: 0, z: -5 } });
    await assert.rejects(game.frames(3), /PermissionError/);
  },

  "the debug page: closed (nothing rendered), opened by the player, a table of the enemies; closed again": async (game, assert) => {
    game.enterMap("test-field");
    game.setActor("a", { type: "Enemy_Octorok", life: 8, maxLife: 8, position: { x: 0, y: 0, z: -5 } });
    game.setActor("far", { type: "Enemy_Keese", life: 2, maxLife: 2, position: { x: 0, y: 0, z: -60 } });
    await game.frames(3);
    const page = game.ui.debugPage();
    assert.ok(page, "a debug page mounted");
    assert.equal(page!.open, false, "it starts closed: the player opens it");
    assert.equal(page!.title, "Enemies");
    assert.equal(game.ui.findAll("Enemy").length, 0, "closed, it renders nothing");
    game.ui.openDebug();
    await game.frames(2);
    assert.equal(game.ui.debugPage()!.open, true);
    assert.match(debugText(game), /Octorok 5\.0 8\/8 yes/);
    assert.ok(!debugText(game).includes("Keese"), "the enemies without a label are left out until asked for");
    game.ui.activate(game.ui.find({ kind: "Pressable", label: "Show the enemies without a label" }));
    await game.frames(2);
    assert.match(debugText(game), /Keese 60\.0 2\/2 no/);
    game.ui.closeDebug();
    await game.frames(2);
    assert.equal(game.ui.debugPage()!.open, false);
    assert.equal(game.ui.findAll("Enemy").length, 0, "closed again: its table is gone");
    const idle = game.ui.commits;
    await game.frames(5);
    assert.equal(game.ui.commits, idle, "closed, it costs no batch");
  },

  "the debug page with no Hero (the game paused, a map loading): every enemy, distances unknown, and it says why": async (game, assert) => {
    game.enterMap("test-field");
    game.setActor("a", { type: "Enemy_Octorok", life: 8, maxLife: 8, position: { x: 0, y: 0, z: -5 } });
    game.setActor("far", { type: "Enemy_Keese", life: 2, maxLife: 2, position: { x: 0, y: 0, z: -60 } });
    await game.frames(3);
    game.setPlayer(null);
    await game.frames(2);
    game.ui.openDebug();
    await game.frames(2);
    const table = debugText(game);
    assert.match(table, /Octorok \? 8\/8 no/);
    assert.match(table, /Keese \? 2\/2 no/, "the unlabelled too: with no Hero none can be labelled");
    assert.match(table, /Hero is not in play/);
  },

  "the log says the enemies listed, near Hero and labelled when that changes, checked once a second": async (game, assert) => {
    game.enterMap("test-field");
    game.setActor("a", { type: "Enemy_Octorok", life: 8, maxLife: 8, position: { x: 0, y: 0, z: -5 } });
    game.setActor("b", { type: "Enemy_Keese", life: 2, maxLife: 2, position: { x: 0, y: 0, z: -60 } });
    game.setActor("npc", { type: "Npc_Mido", life: 4, maxLife: 4, position: { x: 0, y: 0, z: -3 } });
    const said = () => game.logs.map((l) => l.text).filter((t) => t.startsWith("enemies: "));
    await game.frames(70);
    assert.equal(said().length, 2, `the first frame's, then a second later's (${said().join(" | ")})`);
    assert.equal(said()[1], "enemies: listed 2, near 1, labels 1");
    await game.frames(300);   // (five seconds of the same: nothing more, never a flood of the same line)
    assert.equal(said().length, 2, said().join(" | "));
    game.setActor("b", { position: { x: 0, y: 0, z: -8 } });   // (the Keese comes near)
    await game.frames(70);
    assert.deepEqual(said().slice(2), ["enemies: listed 2, near 2, labels 2"]);
  },

  "with no Hero (the title screen) no labels, and the log says so once; Hero back in play, his position measures": async (game, assert) => {
    game.enterMap("test-field");
    game.setActor("a", { type: "Enemy_Octorok", life: 8, maxLife: 8, position: { x: 0, y: 0, z: -5 } });
    await game.frames(70);
    assert.deepEqual(labels(game), ["Octorok"]);
    game.toTitle();
    await game.frames(200);
    assert.deepEqual(labels(game), [], "no Hero to measure from: no labels");
    const said = game.logs.map((l) => l.text).filter((t) => t.startsWith("enemies: "));
    assert.equal(said.filter((t) => t.endsWith("(Hero is not in play)")).length, 1, said.join(" | "));
    game.enterMap("test-field");
    game.setPlayer({ position: { x: 0, y: 0, z: -30 } });   // (Hero where the fake game puts him, then 25 m on)
    game.setActor("a", { type: "Enemy_Octorok", life: 8, maxLife: 8, position: { x: 0, y: 0, z: -34 } });
    await game.frames(3);
    assert.deepEqual(labels(game), ["Octorok"], "measured from Hero's position");
    game.setPlayer({ position: { x: 0, y: 0, z: 0 } });   // (34 m from it)
    await game.frames(3);
    assert.deepEqual(labels(game), [], "too far from Hero's position");
  },
} satisfies Tests;
