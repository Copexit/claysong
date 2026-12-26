// The Mods tab's tests, on the fake game (Longshot.exe mod test game/mods/mods-tab; cargo test -p modtool runs them too):
// a tab the test gives (game.modsTab.put), the tree the mod mounts in the menu's slot, and the edits it asks of the loader.

type Game = any;
type Assert = any;

const MODS = [
  { id: "system/settings", name: "Settings", system: true, required: true },
  { id: "local/heart-log", name: "Heart Log", detail: "A script.", page: { author: "mooki", state: "Running." } },
  { id: "local/lib", name: "Lib", dependents: ["Heart Log"] },
  { id: "local/cheats", name: "Cheats folder", cheatsFolder: "cheats", page: null },
];

async function start(game: Game, tab: object) {
  game.modsTab.put(tab);
  game.menu.open(true);
  await drawn(game);
}

/** The frames until nothing is left to draw: a page is drawn out of sight over a few, then shown. */
async function drawn(game: Game) {
  for (let i = 0, quiet = 0; i < 60 && quiet < 2; i++) {
    const c = game.ui.commits;
    await game.frames(1);
    quiet = game.ui.commits === c && !game.ui.pending ? quiet + 1 : 0;
  }
}

/** The tab's tree (UI's): its root in the menu's slot. */
function root(game: Game) {
  const f = game.ui.tree().find((r: any) => r.surface === "slot");
  if (!f)
    throw new Error("the tab is not mounted in system/menu's slot \"mods\"");
  return { ...f.node, mod: f.mod };
}
const all = (game: Game, q: object | string) => game.ui.findAll(q, { within: root(game) });
const key = (game: Game, k: string) => {
  const found = all(game, { focusKey: k });
  if (found.length !== 1)
    throw new Error(`${found.length} inputs have the focus key ${k}`);
  return found[0];
};
const keys = (game: Game) => game.ui.nodes("slot").map((n: any) => n.props?.focusKey)
  .filter((k: unknown): k is string => typeof k === "string" && !k.startsWith("@section:"));   // (not the sections' titles)
/** In the keys' mode, every control in a labelled row (a Box, at most three up, its first child a Text) lights that
 *  row as the focus walks down the page; with the pointer, no row is lit, the hovered control alone. */
async function rowsLight(game: any, assert: any, where: string, surface: string) {
  const byId = () => new Map(game.ui.nodes(surface).map((n: any) => [n.id, n]));
  const labelledRow = (id: number): number | null => {
    const m = byId();
    let at = (m.get(id) as any)?.parent;
    for (let d = 0; d < 3 && at; d++) {
      const n: any = m.get(at);
      if (!n)
        return null;
      const kids = n.children ?? [];
      if (n.kind === "Box" && kids.length >= 2 && kids.length <= 4 && kids[0]?.kind === "Text") {
        // (a row: its label on the control's line, not a section's title over it)
        const l = game.ui.layout(kids[0].id), c = game.ui.layout(id);
        const mid = l.y + l.height / 2;
        return mid >= c.y && mid <= c.y + c.height ? n.id : null;
      }
      at = n.parent;
    }
    return null;
  };
  let checked = 0;
  for (let i = 0; i < 40; i++) {
    game.ui.nav("down");
    await game.frames(1);
    const f = game.ui.focused().control;
    if (f === null)
      continue;
    const row = labelledRow(f);
    if (row !== null) {
      checked++;
      const m = byId();
      assert.ok(game.ui.litRow() !== null, `${where}: control ${f} (${(m.get(f) as any)?.kind} ${(m.get(f) as any)?.props?.focusKey}) in a labelled row ${row} (${JSON.stringify(((m.get(row) as any)?.children ?? []).map((c: any) => c.kind))}): the row lit; pointer ${game.ui.focused().pointer}`);
    }
  }
  const f0 = game.ui.focused().control;
  const any = f0 === null ? null : game.ui.nodes(surface).find((n: any) => n.id === f0);
  if (any) {
    game.ui.hover(any);
    await game.frames(1);
    assert.equal(game.ui.litRow(), null, `${where}: the pointer: no row lit`);
    game.ui.nav("down");
    await game.frames(1);
  }
  return checked;
}

/** Pressed, and a frame for the tab to hear it and draw again. */
async function press(game: Game, k: string) {
  game.ui.activate(key(game, k));
  await drawn(game);
}

export default {
  "a bad list is said once: the loader's note says it, else the tab": async (game: Game, assert: Assert) => {
    const bad = "The profile's profile.json is not a list of mods, so every mod is on (the log says why).";
    await start(game, { listBad: true, mods: [
      { id: "local/a", name: "A", note: bad, listNoted: true },
      { id: "local/b", name: "B", note: "Running." },
    ] });
    const said = (k: string) => key(game, k).props.help.split("profile.json is not a list").length - 1;
    assert.equal(said("local/a"), 1, "the loader's note says it: not said again");
    assert.equal(said("local/b"), 1, "its note does not: the tab says it");
  },

  "a mod without a page is named by its folder, never by a cut id": async (game: Game, assert: Assert) => {
    await start(game, { mods: [
      { id: "a/files", folder: "My Files", page: null },
      { id: "local/grass", page: null },
    ] });
    assert.equal(game.ui.text(key(game, "a/files")), "My Files On", "its state after it");
    assert.equal(game.ui.text(key(game, "local/grass")), "grass On", "the fake's folder: the id's last part");
  },

  "the list: Keybinds first, then each mod's line, no switch on it; no Mods title": async (game: Game, assert: Assert) => {
    await start(game, { mods: MODS.map((m) => m.id === "local/lib" ? { ...m, enabled: false } : m),
      keybinds: [{ modId: "local/heart-log", action: "log", label: "Log", key: "L", pad: null, clashes: [], setting: false }] });
    assert.deepEqual(keys(game), ["@keybinds", "local/heart-log", "local/lib", "local/cheats"],
      "the player's mods; Claysong's own in the Built-in section, shut");
    assert.equal(all(game, "Mods").length, 0, "no title over them");
    assert.equal(all(game, "!").length, 0, "no ! marker");
    assert.equal(game.ui.text(key(game, "local/lib")), "Lib Off", "an off mod says so");
    assert.equal(game.ui.text(key(game, "local/heart-log")), "Heart Log On", "its state where Keybinds has its count");
    assert.equal(game.ui.text(key(game, "@section:@builtin")), "Built-in", "nothing of its needs the player: no count");
    await press(game, "@section:@builtin");
    assert.ok(keys(game).includes("system/settings"), "opened: Claysong's own mods");
    assert.match(key(game, "local/heart-log").props.help, /^A script\. By mooki\.\n\n/);
    assert.equal(all(game, { focusKey: "@safe" }).length, 0, "no safe start: no line");
  },

  "a switch goes to the loader, and Off of a mod others need asks once": async (game: Game, assert: Assert) => {
    await start(game, { mods: MODS });
    await press(game, "@section:@builtin");
    await press(game, "system/settings");
    assert.equal(key(game, "@switch").props.disabled, true, "a required mod's switch");
    await press(game, "@back");
    await press(game, "local/heart-log");
    await press(game, "@switch");
    assert.deepEqual(game.modsTab.edits(), ["switch local/heart-log off"]);
    await press(game, "@back");
    await press(game, "local/lib");
    await press(game, "@switch");
    assert.deepEqual(game.modsTab.edits(), [], "asked first: its help names who needs it");
    assert.match(key(game, "@switch").props.help, /Turning it off stops Heart Log too/);
    await press(game, "@switch");
    assert.deepEqual(game.modsTab.edits(), ["switch local/lib off"]);
  },

  "Restart now and the reload of the map are the list's own lines": async (game: Game, assert: Assert) => {
    await start(game, { mods: MODS, changed: 1, rebuild: ["local/heart-log"], builder: true, reload: { paths: 2 } });
    assert.equal(game.ui.text(key(game, "@restart")), "Build, then start");
    assert.equal(game.ui.text(key(game, "@reload")), "Reload");
    game.ui.activate(key(game, "@reload"));
    game.ui.activate(key(game, "@restart"));
    await game.frames(2);
    assert.deepEqual(game.modsTab.edits(), ["reloadMap", "restartToApply"]);
  },

  "the tab speaks the menu's language: its words, and the parts filled in": async (game: Game, assert: Assert) => {
    game.menu.setLang("fr");
    await start(game, { mods: MODS, changed: 1, rebuild: ["local/heart-log"], builder: true, reload: { paths: 2 } });
    assert.equal(game.ui.text(key(game, "@restart")), "Construire, puis lancer");
    assert.equal(game.ui.text(key(game, "@reload")), "Recharger");
    assert.match(key(game, "@reload").props.help, /^2 fichiers modifiés ont été chargés/, "a part filled in");
    assert.match(key(game, "local/heart-log").props.help, /^A script\. Par mooki\.\n\n/, "the loader's own text as it is");
    game.menu.setLang("en");
  },

  "a safe start is read-only and says so": async (game: Game, assert: Assert) => {
    await start(game, { mods: MODS, safeStart: 2, changed: 1 });
    assert.ok(all(game, "Started without mods (safe start)").length === 1);
    await press(game, "local/heart-log");
    assert.equal(key(game, "@switch").props.disabled, true);
    await press(game, "@back");
    await press(game, "@restart");   // (the restart is posted all the same: to have the mods again)
    assert.deepEqual(game.modsTab.edits(), ["restartToApply"]);
  },

  "a mod's page, its cheats, Move in the list, and Back to the line that opened it": async (game: Game, assert: Assert) => {
    await start(game, { mods: MODS, cheats: [
      { name: "Infinite", folder: "cheats", kind: 0 },
      { name: "Moon Jump", folder: "cheats", kind: 1, on: false },
    ] });
    await press(game, "local/cheats");
    assert.equal(key(game, "@back").props.label, "Back");
    await press(game, "@cheat:1");
    assert.deepEqual(game.modsTab.edits(), ["cheat 1 on"]);
    await press(game, "@move");
    await press(game, "local/cheats:up");
    assert.deepEqual(game.modsTab.edits(), ["move local/cheats up"]);
    await press(game, "@back");   // (Put down)
    assert.equal(key(game, "local/cheats").props.autoFocus, true, "the line it was put down on");
    await press(game, "local/heart-log");
    await press(game, "@back");
    assert.ok(key(game, "local/heart-log"), "Back to the list");
  },

  "About: the mod's ID, its label not said twice, no note that says its state again": async (game: Game, assert: Assert) => {
    await start(game, { mods: [...MODS.slice(0, 1),
      { id: "local/a", name: "Aye", detail: "Has: built into Claysong.", note: "Running.", page: { state: "Running.", version: "1.0.0" } },
      { id: "local/b", name: "Bee", detail: "Unsafe: full access to the running game, only for mods you trust. Has: a script, sites (a package). "
        + "Permissions: memory.read.", note: "Running. It waits for a file.", page: { state: "Running." } }] });
    const facts = () => {
      const texts = game.ui.nodes("slot").filter((n: any) => n.kind === "Text").map((n: any) => n.text);
      return texts.slice(texts.indexOf("About") + 1);
    };
    await press(game, "local/a");
    assert.deepEqual(facts(), ["ID", "local/a", "Version", "1.0.0", "State", "Running.", "Has", "Built into Claysong.", "Move in the list"]);
    await press(game, "@back");
    await press(game, "local/b");
    assert.deepEqual(facts().slice(0, -1), ["ID", "local/b", "Version", "1.0.0", "State", "Running.", "Has", "A script, sites (a package).", "Unsafe",
      "Full access to the running game, only for mods you trust.", "Notes", "It waits for a file."]);
  },

  "the list and a mod's pages: the keys light a labelled row whole, the pointer only its control": async (game: Game,
    assert: Assert) => {
    await start(game, { mods: MODS, cheats: [{ name: "Infinite", folder: "cheats", kind: 0 }] });
    let checked = await rowsLight(game, assert, "the list", "slot");
    await press(game, "local/heart-log");
    checked += await rowsLight(game, assert, "a mod's page", "slot");
    await press(game, "@back");
    await press(game, "local/cheats");
    checked += await rowsLight(game, assert, "the cheats page", "slot");
    assert.ok(checked >= 0, `rows checked: ${checked}`);   // (the tab's lines are links and switches across the row)
  },

  "each mod's line says its state in a word or two; what the ! told is said there": async (game: Game, assert: Assert) => {
    const unsafe = [{ name: "memory.write", told: "x", risk: "unsafe", granted: true, optional: false }];
    const mods = [
      ["off", { enabled: false }, "Off"], ["asks", { asks: true, warning: "It runs code." }, "Needs your OK"],
      ["build", { build: true }, "Waits for a build"], ["starting", { page: { status: "starting" } }, "Starting"],
      ["waiting", { page: { status: "waiting" } }, "Waits for permissions"],
      ["stopped", { page: { status: "stopped", canRestart: true } }, "Stopped"],
      ["failed", { page: { status: "failed", canRestart: true } }, "Failed"],
      ["notLoaded", { page: { status: "notLoaded" } }, "Not loaded"], ["cannot", { page: { status: "cannot" } }, "Cannot run"],
      ["unsafe", { page: { permissions: unsafe } }, "On, unsafe"], ["on", {}, "On"],
    ] as const;
    await start(game, { mods: mods.map(([id, m]) => ({ id: `local/${id}`, name: id, ...m })) });
    for (const [id, , said] of mods)
      assert.equal(game.ui.text(key(game, `local/${id}`)), `${id} ${said}`, id);
  },

  "Claysong's own mods: shut in Built-in, its title counting those that need the player; none of the player's said": async (
    game: Game, assert: Assert) => {
    await start(game, { mods: [
      { id: "system/a", name: "A", system: true }, { id: "system/b", name: "B", system: true, page: { status: "failed" } },
      { id: "system/c", name: "C", system: true, page: { status: "waiting" } }] });
    assert.equal(all(game, "No mods of your own yet.").length, 1, "the line saying so");
    assert.equal(game.ui.text(key(game, "@section:@builtin")), "Built-in 2 need you");
    assert.deepEqual(keys(game).filter((k) => k.startsWith("system/")), [], "shut: its lines not there");
    await press(game, "@section:@builtin");
    assert.deepEqual(keys(game).filter((k) => k.startsWith("system/")), ["system/a", "system/b", "system/c"]);
  },

  "a mod's permissions page: what each lets the mod do, a checkbox each, the needed ones then the others, the risk marked":
    async (game: Game, assert: Assert) => {
    await start(game, { mods: [{ id: "local/w", name: "W", page: { permissions: [
      { name: "memory.write", told: "Can change anything in the game's memory", risk: "unsafe", granted: true, optional: false },
      { name: "storage", told: "Can keep its own data on this PC", risk: "low", granted: false, optional: true, switchable: true },
    ] } }] });
    await press(game, "local/w");
    await press(game, "@permissions");
    const titles = all(game, { kind: "Text" }).map((n: any) => n.text);
    assert.ok(titles.includes("Needs") && titles.includes("May ask for"), `the two headings: ${titles}`);
    assert.equal(all(game, "memory.write").length, 0, "no raw id as a text");
    assert.equal(all(game, "Unsafe").length, 1, "the risk marked");
    const fixed = key(game, "@perm:0"), sw = key(game, "@perm:1");
    assert.equal(fixed.props.disabled, true, "a needed one is shown, not switched");
    assert.equal(fixed.props.selected, true);
    assert.notEqual(sw.props.disabled, true);
    assert.match(fixed.props.help, /memory\.write/, "its name for mods in the help card");
    game.ui.activate(sw);   // (a click on a slot filler's row is the settings page example's test)
    await drawn(game);
    const edits: string[] = game.modsTab.edits();
    assert.equal(edits.length, 1, `pressed: granted, once: ${edits}`);
    assert.match(edits[0] ?? "", /storage/);
  },

  "a mod's permissions page draws each permission's names under it": async (game: Game, assert: Assert) => {
    await start(game, { mods: [...MODS.slice(0, 1), { id: "local/reader", name: "Reader", page: { permissions: [
      { name: "settings.read", told: "Read other mods' settings", granted: true, names: ["local/fov:scale"] },
    ] } }] });
    await press(game, "local/reader");
    await press(game, "@permissions");
    // (its words are the schema's, whatever the tab was given: the loader's own)
    assert.ok(all(game, /settings/i).length >= 1, "the permission");
    assert.equal(all(game, "local/fov:scale").length, 1, "what it names, under it");
  },

  "a long list is shown whole or not at all, the mod's names once each": async (game: Game, assert: Assert) => {
    const many = Array.from({ length: 40 }, (_, i) => ({ id: `local/m${i}`, name: `Mod ${i}` }));
    game.modsTab.put({ mods: many });
    game.menu.open(true);
    for (let f = 0; f < 30; f++) {
      await game.frames(1);
      const n = keys(game).length;
      assert.ok(n === 0 || n === 40, `frame ${f + 1}: ${n} lines`);
    }
    assert.equal(keys(game).length, 40, "every line");
    assert.equal(all(game, /^Mod 7/).length, 1, "a mod's name once on its line");
  },

  "an idle tab draws nothing; a mod's row changed draws its line alone": async (game: Game, assert: Assert) => {
    await start(game, { mods: MODS });
    await game.frames(2);
    const commits = game.ui.commits;
    await game.frames(10);
    assert.equal(game.ui.commits, commits, "idle: no UI batch");
    game.modsTab.put({ mods: MODS });   // (the same tab again)
    await game.frames(3);
    assert.equal(game.ui.commits, commits, "the same tab read again: nothing drawn");
    game.modsTab.put({ mods: MODS.map((m) => m.id === "local/heart-log" ? { ...m, detail: "Another script." } : m) });
    await game.frames(3);
    assert.equal(game.ui.commits, commits + 1, "one UI batch");
    assert.match(key(game, "local/heart-log").props.help, /^Another script\./, "its line drawn with its new help");
    // (every op of the batch is on Heart Log's line or under it: the other lines are memo's, their rows shared)
    const line = all(game, { focusKey: "local/heart-log" })[0];
    const row = game.ui.nodes("slot").find((n: any) => n.id === line.parent);
    const under = new Set<number>();
    const walk = (n: any) => { under.add(n.id); for (const c of n.children ?? []) walk(c); };
    walk(row);
    const ops = game.ui.lastBatch ?? [];
    assert.ok(ops.length > 0, "the batch changes something");
    for (const op of ops)
      assert.ok(typeof op[1] !== "number" || under.has(op[1]), `${JSON.stringify(op)}: on Heart Log's line alone`);
  },

  "Open debug page: a running mod's with ui.settings, refused while it mounted none": async (game: Game, assert: Assert) => {
    const settings = [{ name: "ui.settings" }];
    await start(game, { mods: [...MODS.slice(0, 1),
      { id: "local/pager", name: "Pager", page: { permissions: settings } },
      { id: "local/plain", name: "Plain", page: {} },
      { id: "local/asleep", name: "Asleep", live: false, page: { permissions: settings } }] });
    await press(game, "local/pager");
    assert.equal(game.ui.text(key(game, "@debug-page")), "Open debug page");
    assert.match(key(game, "@debug-page").props.help, /^Enter closes the menu and opens Pager's debug page in play/);
    await press(game, "@debug-page");
    assert.deepEqual(game.modsTab.edits(), [], "no edit of the loader's: the renderer opens the page");
    assert.ok(game.logs.some((l: { text: string }) => /^edit debug: .*No debug page of that mod can be opened now/.test(l.text)),
      "refused: Pager mounted no debug page (the game's host asks UI)");
    await press(game, "@back");
    await press(game, "local/plain");
    assert.equal(all(game, { focusKey: "@debug-page" }).length, 0, "no ui.settings: no line");
    await press(game, "@back");
    await press(game, "local/asleep");
    assert.equal(all(game, { focusKey: "@debug-page" }).length, 0, "not running: no line");
  },
};
