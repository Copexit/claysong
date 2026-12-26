// The settings page's tests on the fake game (docs/modding/ui.md, "Testing it"): hosted as the Insert menu hosts a
// mod's page, with UI's own layout, focus and drawing.

import type { Tests } from "claysong/testing";

const MOD = "local/settings-page";

export default {
  "every control is reached by the keys and the pad": async (game, assert) => {
    game.ui.host(MOD);
    await game.frames(3);
    const { missed } = game.ui.reachable();
    assert.deepEqual(missed.map((n) => n.props?.focusKey ?? n.kind), [], "none missed");
  },

  "every Field's control is one width, whatever its label": async (game, assert) => {
    game.ui.host(MOD);
    await game.frames(3);
    const colour = game.ui.layout(game.ui.find({ focusKey: "colour" }));
    const size = game.ui.layout(game.ui.find({ focusKey: "size" }));
    assert.ok(Math.abs(colour.width - size.width) < 1 && Math.abs(colour.x - size.x) < 1,
      `${JSON.stringify(colour)} ${JSON.stringify(size)}`);
  },

  "a click opens the Choice as a dropdown and a click on an option chooses it": async (game, assert) => {
    game.ui.host(MOD);
    await game.frames(3);
    game.ui.click(game.ui.find({ focusKey: "colour" }));
    await game.frames(1);
    assert.ok(game.ui.dropdown(), "open");
    game.ui.pick(2);
    await game.frames(2);
    assert.equal(game.ui.dropdown(), null, "closed");
    assert.equal(game.ui.find({ focusKey: "colour" }).value, 2, "Water");
  },

  "a checkbox's long label takes the row up to the box, not cut where the controls' width starts": async (game, assert) => {
    game.ui.host(MOD);
    await game.frames(3);
    const label = game.ui.layout(game.ui.find("Glow while the controller is in another player's hands"));
    const row = game.ui.find({ focusKey: "glow_shared" });
    const box = game.ui.layout(game.ui.find({ kind: "Icon" }, { within: row }));
    const colour = game.ui.layout(game.ui.find({ focusKey: "colour" }));
    assert.ok(label.x + label.width > colour.x + 20, `the label past where the choices start: ${JSON.stringify(label)}`);
    assert.ok(label.x + label.width <= box.x, "and short of the box");
  },

  "a click anywhere on a checkbox's row checks it once, and the pointer lights the row": async (game, assert) => {
    game.ui.host(MOD);
    await game.frames(3);
    const row = () => game.ui.find({ focusKey: "glow" });
    const on = () => row().props?.selected === true;
    assert.ok(on());
    // (its label, the room between the label and the box (the row's middle), the box)
    const box = game.ui.find({ kind: "Icon" }, { within: row() });
    for (const [where, at] of [["the label", game.ui.find("Glow")], ["the room between", row()], ["the box", box]] as const) {
      const was = on();
      game.ui.click(at);
      await game.frames(2);
      assert.equal(on(), !was, `${where}: checked once`);
    }
    assert.equal(game.ui.layout(row()).width > game.ui.layout(box).width * 5, true, "the row is the control, its width");
    // (the Slider beside it in the next row keeps its own: a click on Glow size's label does not check Glow)
    const was = on();
    game.ui.click(game.ui.find("Glow size"));
    await game.frames(2);
    assert.equal(on(), was, "another row's label: Glow unchanged");
  },

  "a section shuts and opens from its title, eased, and the focus walks past its rows while shut": async (game, assert) => {
    game.ui.host(MOD);
    await game.frames(3);
    const more = () => game.ui.layout(game.ui.find({ label: "More" })).y;
    const open = more();
    game.ui.activate(game.ui.find({ label: "Tunic" }));
    await game.frames(4);
    const partly = more();
    const turn = () => game.ui.look(game.ui.findAll({ kind: "Icon" })[0]!).rotate;
    assert.ok(turn() < 0 && turn() > -90, `the chevron turns: ${turn()}`);
    await game.frames(30);
    assert.equal(turn(), -90, "to point at the title");
    const shut = more();
    assert.ok(shut < open - 100, `the next section moved up as it eased shut: ${open} to ${shut}`);
    assert.ok(partly < open - 5 && partly > shut + 5, `eased, not at once: ${open}, ${partly}, ${shut}`);
    // (the focus from the shut section's title goes on to the next section's)
    for (let i = 0; i < 6; i++)
      game.ui.nav("up");
    assert.equal(game.ui.focused().control, game.ui.find({ kind: "Tabs" }).id, "the tab bar");
    game.ui.nav("down");
    assert.equal(game.ui.focused().control, game.ui.find({ label: "Tunic" }).id, "the shut section's title");
    game.ui.nav("down");
    await game.frames(1);
    const f = game.ui.focused().control;
    assert.equal(f, game.ui.find({ label: "More" }).id, "past its rows");
    game.ui.activate(game.ui.find({ label: "Tunic" }));
    await game.frames(30);
    assert.ok(Math.abs(more() - open) < 1, `open again: as it was: ${open} ${shut} ${more()}`);
    // (Enter on the title shuts it too, and a click opens it)
    for (let i = 0; i < 8; i++)
      game.ui.nav("up");
    game.ui.nav("down");
    assert.equal(game.ui.focused().control, game.ui.find({ label: "Tunic" }).id, "its title, from the tab bar");
    game.ui.nav("confirm");
    await game.frames(30);
    assert.ok(more() < open - 100, "Enter: shut");
    game.ui.click(game.ui.find({ label: "Tunic" }));
    await game.frames(30);
    assert.ok(Math.abs(more() - open) < 1, "a click: open");
  },

  "the compact menu: the same page, smaller, every control reached, its rows lit whole": async (game, assert) => {
    game.ui.host(MOD);
    await game.frames(3);
    const full = game.ui.layout(game.ui.find({ focusKey: "colour" }));
    game.ui.nav("compact");
    await game.frames(20);
    const m = game.ui.menu();
    assert.ok(m.compact);
    const small = game.ui.layout(game.ui.find({ focusKey: "colour" }));
    assert.ok(Math.abs(small.width - full.width * m.density) < 2 && Math.abs(small.height - full.height * m.density) < 1,
      `${JSON.stringify(full)} ${JSON.stringify(small)}`);
    assert.ok(small.x + small.width <= m.card.x + m.card.width, "inside the card");
    assert.deepEqual(game.ui.reachable().missed.map((n) => n.props?.focusKey ?? n.kind), [], "none missed");
    game.ui.nav("compact");
    await game.frames(20);
    assert.deepEqual(game.ui.layout(game.ui.find({ focusKey: "colour" })), full, "and back");
  },

  "the page's hints go to the controller bar": async (game, assert) => {
    game.ui.host(MOD);
    await game.frames(3);
    assert.deepEqual(game.ui.hints(), [
      { action: "confirm", label: "Change", keyName: null },
      { action: "key", label: "Reset all", keyName: "R" },
    ]);
  },

  "a Hero opens its page and Back comes back": async (game, assert) => {
    game.ui.host(MOD);
    await game.frames(3);
    game.ui.activate(game.ui.find({ focusKey: "advanced" }));
    await game.frames(5);
    assert.ok(game.ui.query({ focusKey: "fast" }), "the Advanced page");
    game.ui.activate(game.ui.find({ focusKey: "@back" }));
    await game.frames(5);
    assert.ok(game.ui.query({ focusKey: "colour" }), "back on Look");
  },
} satisfies Tests;
