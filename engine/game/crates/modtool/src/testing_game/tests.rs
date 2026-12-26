//! `mod test` on made-up mods: the harness (a test passing and failing, the filter, a throw, a mod that faults, a mod
//! that does not start, the JSON), the fake game's setup (a map, Hero, flags, settings, permissions) and the mod's UI
//! as the test reads it; and every example mod's own tests.

use std::path::PathBuf;

use super::*;
use crate::cx::OutputMode;
use crate::testing::{FakeBuilder, Scratch};

const MANIFEST: &str = r#"{ "id": "local/t", "name": "T", "version": "0.1.0", "api": "0.1", "runtime": "js",
  "entry": "src/main.js", "permissions": ["state.read", "ui.hud"],
  "settings": [{ "id": "warn_at", "type": "slider", "label": "Warn at", "min": 1, "max": 10, "step": 1, "default": 1 }] }"#;

/// A mod made of `main` (src/main.js) and one test file (test/t.test.js).
fn a_mod(name: &str, main: &str, tests: &str) -> Scratch {
    let s = Scratch::new(name);
    s.write("mod.toml", crate::testing::toml_of(MANIFEST));
    s.write("src/main.js", main);
    s.write("test/t.test.js", tests);
    s
}

fn run_dir(s: &Scratch, filter: Option<&str>) -> Run {
    run(s.path(), filter, false, &mut |_| {}).expect("a run")
}

fn status_of<'a>(r: &'a Run, name: &str) -> &'a TestResult {
    r.tests.iter().find(|t| t.name == name).unwrap_or_else(|| panic!("no test {name}: {r:#?}"))
}

const HEARTS: &str = r#"
import { update } from "claysong/game";
import player from "claysong/player";
import log from "claysong/log";
let last = null;
update.on(() => {
  const p = player.state();
  if (!p) { last = null; return; }
  if (p.life !== last) { log.info(`hearts: ${p.life / 4} / ${p.maxLife / 4}`); last = p.life; }
});
"#;

#[test]
fn a_passing_and_a_failing_test_each_in_a_game_of_its_own() {
    let s = a_mod(
        "pass-fail",
        HEARTS,
        r#"export default {
  "logs the hearts": async (game, assert) => {
    game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12 });
    await game.frames(3);
    game.setPlayer({ life: 10 });
    await game.frames(3);
    assert.deepEqual(game.logs.map((l) => l.text), ["hearts: 3 / 3", "hearts: 2.5 / 3"]);
  },
  "fails": async (game, assert) => {
    await game.frames(1);
    assert.equal(game.logs.length, 1, "nothing logged on the title screen");
  },
  "a fresh game": async (game, assert) => {
    assert.equal(game.started, false);
    await game.frames(2);
    assert.deepEqual(game.logs, []);
    assert.equal(game.player(), null);
    assert.equal(game.state().mode, "title");
  },
};"#,
    );
    let r = run_dir(&s, None);
    assert_eq!(r.id, "local/t");
    assert_eq!(r.tests.len(), 3, "{r:#?}");
    assert_eq!(status_of(&r, "logs the hearts").status, Status::Passed, "{r:#?}");
    let f = status_of(&r, "fails");
    assert_eq!(f.status, Status::Failed);
    assert!(f.message.contains("nothing logged on the title screen"), "{f:?}");
    assert_eq!(status_of(&r, "a fresh game").status, Status::Passed, "{r:#?}");
    assert_eq!(r.counts(), (2, 1, 0));
}

/// `game.time` is the game's seconds, each frame's dt added: not the wall clock.
#[test]
fn the_fake_games_time_is_its_frames_dt() {
    let s = a_mod(
        "time",
        "",
        r#"export default {
  "time": async (game, assert) => {
    await game.frames(1);
    const t0 = game.time;
    assert.ok(Math.abs(t0 - 1 / 60) < 1e-6, String(t0));
    await game.frames(10, { dt: 1 });
    assert.ok(Math.abs(game.time - t0 - 10) < 1e-6, String(game.time));
  },
};"#,
    );
    assert_eq!(status_of(&run_dir(&s, None), "time").status, Status::Passed);
}

/// `game.press` and `game.hold` hold their buttons through the runner's pad filter, whose draft is sealed: a replay's
/// name (`"A"`) is taken as the PadButton (it threw "object is not extensible" in the filter, every frame), and a name
/// that is no button throws at the call. The mod holds no `input.*`: the filter alone has the controller read.
#[test]
fn a_press_reaches_the_game_through_the_runner_s_pad_filter() {
    let s = a_mod(
        "press",
        "",
        r#"export default {
  "press": async (game, assert) => {
    game.enterMap("test-field");
    game.input.setPad({});
    await game.frames(1);
    game.hold("A", 3);
    await game.frames(2);
    assert.equal(game.input.gameReads.buttons.a, true, JSON.stringify(game.input.gameReads));
    await game.press("dpadLeft", 2);
    assert.equal(game.input.gameReads.buttons.a, false);
    assert.throws(() => game.hold("start"), /"start" is no button/);
    await game.frames(2);
  },
};"#,
    );
    let r = run_dir(&s, None);
    let t = status_of(&r, "press");
    assert_eq!(t.status, Status::Passed, "{t:?}");
}

/// A test's own code holds the mod's grants, no more (it held the runner's alone: not the mod's `ui.hud`, and
/// `items.grant` the mod never declared); the runner's setup API holds its own beside them for its calls.
#[test]
fn a_test_holds_the_mod_s_grants_and_the_setup_api_its_own() {
    let s = a_mod(
        "grants",
        "",
        r#"import permissions from "claysong/permissions";
import items from "claysong/items";
export default {
  "grants": async (game, assert) => {
    await game.frames(1);
    assert.equal(permissions.has("ui.hud"), true, "the mod's");
    assert.equal(permissions.has("state.read"), true, "the mod's");
    assert.equal(permissions.has("items.grant"), false, "the runner's alone");
    assert.throws(() => items.grant("bombs", { count: 1 }), /items\.grant/);
    game.input.setPad({});
    await game.press("b", 2);   // (the setup's pad filter: the runner's input.write)
    assert.equal(permissions.has("input.write"), false, "the setup's, given back after its call");
  },
};"#,
    );
    let r = run_dir(&s, None);
    let t = status_of(&r, "grants");
    assert_eq!(t.status, Status::Passed, "{t:?}");
}

#[test]
fn the_filter_keeps_the_tests_whose_name_holds_it() {
    let s = a_mod(
        "filter",
        "",
        r#"export default { "one a": (game, assert) => {}, "two": (game, assert) => {}, "one b": () => {} };"#,
    );
    let r = run_dir(&s, Some("one"));
    let names: Vec<&str> = r.tests.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["one a", "one b"]);
    assert!(run_dir(&s, Some("nothing")).tests.is_empty());
}

#[test]
fn custom_equipment_uses_the_mods_content_and_native_selection_state() {
    use ::content::byml::{Dict, Document, Node};
    let mut donor = Dict::new();
    donor.insert("ActorShort", Node::String(b"Item_Test".to_vec()));
    let mut row = Dict::new();
    row.insert("BtnName", Node::String(b"Pa_Original".to_vec()));
    row.insert("Actor", Node::Array(vec![Node::Dict(donor)]));
    let mut table = Dict::new();
    table.insert("ItemArray", Node::Array(vec![Node::Dict(row)]));
    let bytes = Document { big_endian: false, version: 7, root: Some(Node::Dict(table)) }.write().unwrap();
    let s = a_mod(
        "usable-items",
        r#"
import {registerUsable, isSelected, setUsableCount} from "claysong/items";
import {update} from "claysong/game";
import log from "claysong/log";
registerUsable(":First");
setUsableCount(":First", 7);
registerUsable(":First");
update.on(() => log.info(String(isSelected(":First"))));
"#,
        &r#"export default { selection: async (game, assert) => {
    game.romfs.add("UI/Pouch/PouchTable/PouchTable.game__ui__PouchTable.bgyml", BYTES);
    await game.frames(1);
    assert.equal(game.content.error, null);
    const rows = game.content.outputs["patches/pouch.json"].ops;
    assert.deepEqual(rows.map(r => r.path), ["ItemArray/-", "ItemArray/-"]);
    assert.ok(rows[0].value.BtnName !== rows[1].value.BtnName);
    assert.deepEqual(rows.map(r => r.value.Actor[0].ActorShort), [game.content.names.First, game.content.names.Second]);
    assert.deepEqual(game.usableDisplay(":First"), {count: 7, selected: false});
    game.selectUsable(":First", {cancel: true});
    assert.equal(game.usableDisplay(":First").selected, false);
    game.selectUsable(":First");
    game.input.setPad({buttons: {zl: true, zr: true}});
    await game.frames(1);
    assert.equal(game.logs.at(-1).text, "true");
    assert.equal(game.input.gameReads.buttons.zr, false);
    game.selectUsable(null);
    assert.equal(game.input.gameReads.buttons.zl, false);
    game.input.setPad({buttons: {zl: false, zr: false}});
    await game.frames(1);
    game.input.setPad({buttons: {zr: true}});
    assert.equal(game.input.gameReads.buttons.zr, true);
    game.selectUsable(":First");
    game.revoke("input.write");
    await game.frames(1);
    assert.equal(game.usableDisplay(":First"), null);
} }"#
            .replace("BYTES", &serde_json::to_string(&bytes).unwrap()),
    );
    s.write(
        "mod.toml",
        crate::testing::toml_of(
            &MANIFEST
                .replace(
                    "\"state.read\", \"ui.hud\"",
                    "\"state.read\", \"items.read\", \"input.write\", \"content.add\"",
                )
                .replace("\"settings\":", "\"content\": \"src/content.js\", \"multiplayer\": \"all\", \"settings\":"),
        ),
    );
    s.write(
        "src/content.js",
        r#"
import {item} from "claysong/content";
for (const id of ["First", "Second"]) item({id, from: "Item_Test", slot: {id}});
"#,
    );
    let r = run_dir(&s, None);
    assert_eq!(status_of(&r, "selection").status, Status::Passed, "{r:#?}");
}

#[test]
fn a_test_that_throws_and_one_skipped() {
    let s = a_mod(
        "throws",
        "",
        r#"export default {
  "throws": async () => { throw new TypeError("no such thing"); },
  "skipped": { skip: "not today", run: () => {} },
  "real game only": { game: true, run: () => { throw new Error("ran"); } },
  "says why": (game) => game.skip("the build lacks it"),
};"#,
    );
    let r = run_dir(&s, None);
    let t = status_of(&r, "throws");
    assert_eq!(t.status, Status::Error);
    assert!(t.message.starts_with("TypeError: no such thing"), "{t:?}");
    assert_eq!(status_of(&r, "skipped").status, Status::Skipped);
    assert_eq!(status_of(&r, "skipped").message, "not today");
    assert_eq!(status_of(&r, "real game only").status, Status::Skipped);
    assert_eq!(status_of(&r, "says why").message, "the build lacks it");
}

#[test]
fn a_mod_that_faults_and_one_that_does_not_start() {
    let s = a_mod(
        "faults",
        r#"import { update } from "claysong/game";
update.on(() => { throw new RangeError("out of range"); });"#,
        r#"export default {
  "its faults are seen": async (game, assert) => {
    await assert.rejects(game.frames(2), /the mod threw in game\.update at frame 1: RangeError: out of range/);
    assert.equal(game.faults.length, 1, JSON.stringify(game.faults));
    assert.equal(game.faults[0].name, "RangeError");
    assert.match(game.faults[0].message, /out of range/);
  },
  "a start refused": async (game, assert) => {
    game.revoke("state.read");
    await assert.rejects(game.start(), /PermissionError/);
  },
};"#,
    );
    let r = run_dir(&s, None);
    assert_eq!(status_of(&r, "its faults are seen").status, Status::Passed, "{r:#?}");
    assert_eq!(status_of(&r, "a start refused").status, Status::Passed, "{r:#?}");
}

#[test]
fn changed_on_ids_hears_only_those_settings() {
    let s = Scratch::new("changed-ids");
    s.write(
        "mod.toml",
        crate::testing::toml_of(
            r#"{ "id": "local/t", "name": "T", "version": "0.1.0", "api": "0.1", "runtime": "js",
  "entry": "src/main.js", "permissions": [],
  "settings": [{ "id": "a", "type": "toggle", "label": "A" }, { "id": "b", "type": "toggle", "label": "B" },
    { "id": "c", "type": "toggle", "label": "C" }] }"#,
        ),
    );
    s.write(
        "src/main.js",
        r#"import log from "claysong/log";
import { changed } from "claysong/settings";
changed.on("a", ({ id }) => log.info(`one ${id}`));
changed.on(["a", "b"], ({ id }) => log.info(`two ${id}`));
changed.on(({ id }) => log.info(`all ${id}`));
for (const bad of ["nope", ["a", "nope"], [], 3]) {
  try { changed.on(bad, () => {}); log.info("refused none"); } catch (e) { log.info(`refused ${e.name}`); }
}"#,
    );
    s.write(
        "test/t.test.js",
        r#"export default {
  "ids": async (game, assert) => {
    await game.frames(1);
    for (const id of ["a", "b", "c"]) game.setSetting(id, true);
    await game.frames(2);
    const said = game.logs.map((l) => l.text);
    assert.deepEqual(said.filter((t) => t.startsWith("one ")), ["one a"], said.join("\n"));
    assert.deepEqual(said.filter((t) => t.startsWith("two ")), ["two a", "two b"], said.join("\n"));
    assert.deepEqual(said.filter((t) => t.startsWith("all ")), ["all a", "all b", "all c"], said.join("\n"));
    assert.deepEqual(said.filter((t) => t.startsWith("refused ")),
      ["refused UnknownNameError", "refused UnknownNameError", "refused ArgumentError", "refused ArgumentError"],
      said.join("\n"));
  },
};"#,
    );
    let r = run_dir(&s, None);
    assert_eq!(status_of(&r, "ids").status, Status::Passed, "{r:#?}");
}

#[test]
fn a_content_flag_by_its_id_in_the_mod_and_its_test() {
    let s = a_mod(
        "flag-ids",
        r#"import game, { flagChanged, flags, update } from "claysong/game";
import log from "claysong/log";
flagChanged.on((e) => log.info(`changed ${e.flag} ${e.previous} -> ${e.value}`), { flag: ":Seen" });
let said = false;
update.on(() => {
  if (said || game.state().mode !== "play" || !flags.has(":Seen")) return;
  said = true;
  log.info(`read ${flags.get(":Seen")}, set ${flags.set(":Seen", 1)}, has bad ${flags.has(":9Seen")}`);
});"#,
        r#"export default {
  "the mod's own flag by \":Seen\"": async (game, assert) => {
    game.enterMap("test-field").setFlag(":Seen", false);
    await game.frames(3);
    const said = (p) => game.logs.map((l) => l.text).filter((t) => t.startsWith(p));
    assert.deepEqual(said("read "), ["read 0, set true, has bad false"]);
    assert.equal(said("changed ").length, 1, JSON.stringify(game.logs));
    assert.match(said("changed ")[0], /^changed M[0-9a-f]{8}\.Seen 0 -> 1$/);
    assert.equal(game.flag(":Seen"), 1);
    assert.equal(game.flag(said("changed ")[0].split(" ")[1]), 1, "the same flag by its game name");
    assert.equal(game.flag(":9Seen"), undefined);
  },
};"#,
    );
    // (it writes its flag: state.write, and so says who in a session runs it)
    let manifest = MANIFEST
        .replace(r#"["state.read","#, r#"["state.read", "state.write","#)
        .replace(r#""runtime": "js","#, r#""runtime": "js", "multiplayer": "all","#);
    s.write("mod.toml", crate::testing::toml_of(&manifest));
    let r = run_dir(&s, None);
    assert_eq!(status_of(&r, "the mod's own flag by \":Seen\"").status, Status::Passed, "{r:#?}");
}

#[test]
fn songs_played_their_filter_and_a_flag_bound_to_how() {
    let s = a_mod(
        "songs",
        r#"import { paused, songPlayed } from "claysong/game";
import log from "claysong/log";
paused.on((e) => log.info(`pause ${e.paused} ${e.frame}`));
songPlayed.on((e) => log.info(`song ${e.song} ${e.source}`));
songPlayed.on((e) => log.info(`frame song ${e.frame}`));
songPlayed.on((e) => log.info(`suns sung ${e.frame > 0}`), { song: "sunsSong", source: "microphone" });"#,
        r#"// (the bound flag's game name: "M", the FNV-1a of the mod's id, "." and its id, as content.flag makes it)
let h = 0x811c9dc5;
for (const c of "local/t") h = Math.imul(h ^ c.charCodeAt(0), 0x01000193) >>> 0;
const SUNG = "M" + h.toString(16).padStart(8, "0") + ".Sung";
export default {
  "songs": async (game, assert) => {
    game.enterMap("test-field").setFlag(SUNG, false, { kind: "bool" });
    await game.frames(1);
    const said = () => game.logs.map((l) => l.text).filter((t) => t.startsWith("song ") || t.startsWith("suns "));
    game.playSong("sunsSong", { source: "microphone" });
    assert.equal(game.flag(SUNG), 1, "set at once, heard");
    await game.frames(1);
    assert.deepEqual(said(), ["song sunsSong microphone", "suns sung true"]);
    game.playSong("preludeOfLight");
    assert.equal(game.flag(SUNG), 0, "set at once, on the buttons");
    game.playSong("sunsSong", { source: "buttons" });
    await game.frames(1);
    assert.deepEqual(said().slice(2), ["song preludeOfLight buttons", "song sunsSong buttons"]);
    assert.throws(() => game.playSong("songOfNothing"), /no song by that name/);
    game.setGamePaused(true);
    game.playSong("sunsSong");
    await game.frames(1);
    const ordered = game.logs.map((l) => l.text).filter((t) => t.startsWith("pause ") || t.startsWith("frame song "));
    const last = ordered.slice(-2);
    assert.equal(last[0].split(" ")[0], "pause");
    assert.equal(last[1].split(" ")[0], "frame");
    assert.equal(last[0].split(" ")[2], last[1].split(" ")[2]);
  },
};"#,
    );
    s.write(
        "mod.toml",
        crate::testing::toml_of(
            r#"{ "id": "local/t", "name": "T", "version": "0.1.0", "api": "0.1", "runtime": "js",
  "entry": "src/main.js", "content": "src/content.js", "permissions": ["state.read", "content.add"],
  "multiplayer": "all" }"#,
        ),
    );
    s.write(
        "src/content.js",
        r#"import { flag } from "claysong/content";
flag({ id: "Sung", kind: "bool", bind: "clayflute.sung" });"#,
    );
    let r = run_dir(&s, None);
    assert_eq!(status_of(&r, "songs").status, Status::Passed, "{r:#?}");
}

#[test]
fn flags_settings_and_the_ui_as_the_mod_wrote_it() {
    let s = a_mod(
        "ui",
        r#"import { update } from "claysong/game";
import player from "claysong/player";
import { Text, mount, styles, useGame, useSetting } from "claysong/ui";
import { jsx } from "claysong/ui/jsx-runtime";
const s = styles({ ok: { color: "$ink" }, low: { color: "$danger" } });
function Hearts() {
  const life = useGame(() => player.state()?.life ?? null);
  const [warnAt] = useSetting("warn_at");
  if (life === null) return null;
  return jsx(Text, { style: life <= warnAt * 4 ? s.low : s.ok, children: `${life / 4} hearts` });
}
mount(jsx(Hearts, {}), { surface: "hud", region: "top-left" });"#,
        r#"export default {
  "the HUD": async (game, assert) => {
    game.enterMap("test-field").setPlayer({ life: 8, maxLife: 12 });
    await game.frames(1);
    assert.equal(game.ui.text(), "2 hearts");
    assert.deepEqual(game.ui.look("2 hearts").color, game.ui.color("$ink"));
    game.setSetting("warn_at", 2);
    await game.frames(2);
    assert.deepEqual(game.ui.look("2 hearts").color, game.ui.color("$danger"));
  },
  "flags": async (game, assert) => {
    game.setFlag("Test.Bool", true).setFlag("Test.Int", 7).setFlag("Test.Text", "hello");
    assert.equal(game.flag("Test.Int"), 7);
    assert.equal(game.flag("Test.Text"), "hello");
    assert.equal(game.flag("Test.None"), undefined);
  },
};"#,
    );
    let r = run_dir(&s, None);
    assert_eq!(status_of(&r, "the HUD").status, Status::Passed, "{r:#?}");
    assert_eq!(status_of(&r, "flags").status, Status::Passed, "{r:#?}");
}

/// A kept element is not looked at again (its Canvas not drawn again); a new one is. A canvas's flat path and its fill's
/// fillTo, and a text's shadow, reach the draw list; a `d` kept past its onDraw adds nothing to another canvas's.
#[test]
fn a_kept_element_is_not_drawn_again_and_the_draw_lists_keep_their_parts() {
    let s = a_mod(
        "canvas-kept",
        r##"import { Box, Canvas, mount } from "claysong/ui";
import { every } from "claysong/time";
import { jsx } from "claysong/ui/jsx-runtime";
globalThis.draws = 0;
let kept = null;
const still = jsx(Canvas, { style: { size: { width: 40, height: 20 } }, onDraw: (d) => {
  globalThis.draws++;
  kept = d;
  d.path({ points: [0, 0, 10, 0, 10, 10], closed: true, fill: "#ff0000", fillTo: "#ff000000" });
  d.text("drawn " + globalThis.draws, { x: 1, y: 2, shadow: "#000000" });
} });
let n = 0;
const root = mount(jsx(Box, { children: [still] }), { surface: "hud", region: "top-left" });
every(0.001, () => {
  n++;
  const moving = jsx(Canvas, { style: { size: { width: 40, height: 20 } }, onDraw: (d) => {
    if (kept) kept.rect({ x: 0, y: 0, w: 1, h: 1 });   // (the other canvas's d: adds nothing here)
    d.line({ x1: 0, y1: 0, x2: n % 40, y2: 1 });
  } });
  root.update(jsx(Box, { children: [still, moving] }));
});"##,
        r##"export default {
  "kept": async (game, assert) => {
    await game.frames(10);
    const [a, b] = game.ui.findAll({ kind: "Canvas" });
    const first = game.ui.canvas(a), second = game.ui.canvas(b);
    assert.equal(first.length, 2);
    assert.deepEqual(first[0].points, [[0, 0], [10, 0], [10, 10]]);
    assert.deepEqual(first[0].fillTo, game.ui.color("#ff000000"));
    assert.deepEqual(first[1].shadow, game.ui.color("#000000"));
    assert.equal(first[1].text, "drawn 1", "the kept Canvas drawn once");
    assert.deepEqual(second.map((c) => c.op), ["line"], "the kept d drew nothing here");
  },
};"##,
    );
    let r = run_dir(&s, None);
    assert_eq!(status_of(&r, "kept").status, Status::Passed, "{r:#?}");
}

/// `useHost`: a render whose deps changed never returns the old deps' value (undefined until the next frame's read); an event fired between a
/// render that changed the events and their subscription is not lost; a read that fires its own event does not loop.
#[test]
fn use_host_never_gives_the_old_deps_value_and_loses_no_event_while_it_resubscribes() {
    let s = a_mod(
        "use-host",
        r#"import { Text, mount, useHost, useSetting } from "claysong/ui";
import { jsx } from "claysong/ui/jsx-runtime";
function event() {
  const fs = new Set();
  return { on(f) { fs.add(f); return { off() { fs.delete(f); } }; }, fire() { for (const f of [...fs]) f(); } };
}
const a = event(), b = event(), loud = event();
let data = 0, fired = false, wrong = 0;
function Show() {
  const [at] = useSetting("warn_at");
  const v = useHost(() => "v" + at, a, [at]);
  if (v !== undefined && v !== "v" + at) wrong++;   // (undefined while the new deps' read is pending)
  // (warn_at 3: the events change, and one fires in that render, before the effect subscribes)
  const d = useHost(() => data, at === 3 ? b : a);
  if (at === 3 && !fired) { fired = true; data = 5; b.fire(); }
  // (a read that fires its own event each time)
  useHost(() => { loud.fire(); return 0; }, loud);
  return jsx(Text, { children: `${at} ${wrong} ${d}` });
}
mount(jsx(Show, {}), { surface: "hud", region: "top-left" });"#,
        r#"export default {
  "useHost": async (game, assert) => {
    await game.frames(2);
    const shown = game.ui.text();
    game.setSetting("warn_at", 2);
    await game.frames(2);
    assert.equal(game.ui.text(), "2 0 0", "the new deps' value, never the old one's (was " + shown + ", now " + game.ui.text() + ")");
    game.setSetting("warn_at", 3);
    await game.frames(3);
    assert.equal(game.ui.text(), "3 0 5", "the event fired before the subscription is read");
  },
};"#,
    );
    let r = run_dir(&s, None);
    assert_eq!(status_of(&r, "useHost").status, Status::Passed, "{r:#?}");
}

#[test]
fn the_debug_key_opens_and_closes_the_debug_page() {
    let s = a_mod(
        "debug-key",
        r#"import { Text, Window, mount } from "claysong/ui";
import { jsx } from "claysong/ui/jsx-runtime";
mount(jsx(Window, { title: "Dbg", children: jsx(Text, { children: "inside" }) }), { surface: "debug" });"#,
        r#"export default {
  "its key toggles the page": async (game, assert) => {
    await game.frames(1);
    assert.throws(() => game.ui.pressDebugKey(), /unset until the player sets one/);
    assert.throws(() => game.ui.setDebugKey(""), /a key's name/);
    game.ui.setDebugKey("F9");
    assert.equal(game.ui.debugPage().open, false);
    game.ui.pressDebugKey();
    await game.frames(2);
    assert.equal(game.ui.debugPage().open, true);
    game.ui.pressDebugKey();
    await game.frames(2);
    assert.equal(game.ui.debugPage().open, false);
  },
};"#,
    );
    // (a Window needs ui.settings: the debug page's mod asks for it)
    s.write("mod.toml", crate::testing::toml_of(&MANIFEST.replace(r#""ui.hud"]"#, r#""ui.hud", "ui.settings"]"#)));
    let r = run_dir(&s, None);
    assert_eq!(status_of(&r, "its key toggles the page").status, Status::Passed, "{r:#?}");
}

#[test]
fn a_test_file_that_does_not_load_is_one_error() {
    let s = a_mod("no-load", "", "export default { oops: () => {} ");
    let r = run_dir(&s, None);
    assert_eq!(r.tests.len(), 1, "{r:#?}");
    assert_eq!(r.tests[0].status, Status::Error);
}

#[test]
fn the_command_prints_each_test_and_its_json_has_each_result() {
    let s = a_mod("json", "", r#"export default { "passes": () => {}, "fails": (g, assert) => assert.equal(1, 2) };"#);
    let dir = s.path().to_string_lossy().into_owned();
    let b = FakeBuilder::new("test-text");
    let (r, text) = b.run(&["test", &dir]);
    assert!(r.is_err(), "a failure fails the command");
    assert!(text.contains("ok - test/t.test.js: passes"), "{text}");
    assert!(text.contains("not ok - test/t.test.js: fails"), "{text}");
    assert!(text.contains("1 passed, 1 failed"), "{text}");
    let mut b = FakeBuilder::new("test-json");
    b.output = OutputMode::Json;
    let (_, text) = b.run(&["test", &dir, "--filter", "pass"]);
    let doc: serde_json::Value = serde_json::from_str(text.trim()).expect("one JSON document");
    assert_eq!(doc["ok"], true, "{doc}");
    let t = &doc["result"]["tests"][0];
    assert_eq!(
        (t["name"].as_str(), t["file"].as_str(), t["ok"].as_bool()),
        (Some("passes"), Some("test/t.test.js"), Some(true))
    );
    assert!(t["error"].is_null() && t["ms"].is_u64());
    assert_eq!(doc["result"]["passed"], 1);
}

#[test]
fn tests_are_found_in_test_tests_and_beside_the_sources() {
    let s = Scratch::new("find");
    for f in ["test/a.test.ts", "test/deep/b.test.js", "tests/c.test.mjs", "src/d.test.ts", "src/main.ts", "test/x.ts"]
    {
        s.write(f, "");
    }
    s.write("test/.hidden/e.test.ts", "");
    s.write("node_modules/f.test.ts", "");
    assert_eq!(find_tests(s.path()), ["src/d.test.ts", "test/a.test.ts", "test/deep/b.test.js", "tests/c.test.mjs"]);
}

#[test]
fn a_write_to_an_actor_is_made_at_its_next_update() {
    let s = Scratch::new("writes");
    s.write(
        "mod.toml",
        crate::testing::toml_of(
            r#"{ "id": "local/w", "name": "W", "version": "0.1.0", "api": "0.1", "runtime": "js",
  "entry": "src/main.js", "permissions": ["state.read", "actors.read", "actors.write"] }"#,
        ),
    );
    s.write("src/main.js", r#"import actors from "claysong/actors";
import log from "claysong/log";
actors.spawned.on((a) => { log.info("spawned " + a.type); try { log.info("set " + a.actor.setLife(3)); } catch (e) { log.info("threw " + e); } });"#);
    s.write(
        "test/t.test.js",
        r#"export default {
  "the write": async (game, assert) => {
    game.enterMap("f").setActor("a", { type: "Enemy_Octorok", life: 8, maxLife: 8 });
    await game.frames(4);
    assert.ok(game.logs.some((l) => l.text === "set true"), JSON.stringify(game.logs));
    assert.deepEqual(game.actorWrites, [{ key: "a", life: 3 }]);
  },
};"#,
    );
    let r = run_dir(&s, None);
    assert_eq!(status_of(&r, "the write").status, Status::Passed, "{r:#?}");
}

/// One example's tests with its log, for a diagnosis: `MT_EXAMPLE=<name> cargo test -p modtool one_example -- --ignored
/// --nocapture`.
#[test]
#[ignore = "a diagnosis: names its example in MT_EXAMPLE"]
fn one_example() {
    let Some(name) = std::env::var_os("MT_EXAMPLE") else { return };
    let r = run(&examples().join(name), None, true, &mut |l| eprintln!("{l}")).expect("a run");
    for t in &r.tests {
        eprintln!("{}", line(t));
    }
}

/// The examples' folder.
fn examples() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../docs/modding/examples")
}

/// Every example mod's own tests, on the fake game: each must pass.
#[test]
fn every_example_passes_its_tests() {
    let mut failed = Vec::new();
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(examples())
        .expect("the examples")
        .flatten()
        .map(|e| e.path())
        .filter(|p| api::manifest::file::has(p) && p.join("test").is_dir())
        .collect();
    dirs.sort();
    assert!(dirs.len() >= 30, "the examples: {dirs:?}");
    let mut passed = 0;
    for d in &dirs {
        let name = d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match run(d, None, false, &mut |_| {}) {
            Ok(r) => {
                for t in r.tests.iter().filter(|t| t.status.failed()) {
                    failed.push(format!(
                        "{name}: {}: {}: {}",
                        t.file,
                        t.name,
                        t.message.lines().take(8).collect::<Vec<_>>().join(" | ")
                    ));
                }
                passed += r.counts().0;
            }
            Err(e) => failed.push(format!("{name}: {e}")),
        }
    }
    assert!(failed.is_empty(), "{passed} passed, {} failed:\n{}", failed.len(), failed.join("\n"));
}

/// The Insert menu's system mods (TypeScript, `game/mods/menu` and `game/mods/mods-tab`) pass their own tests on the fake
/// game: the menu's parity with the C++ menu's every row, the Mods tab's lines and edits; and the system mods that were
/// Rust (the CRT filter, Colour vision, Area names) theirs: the effects, rows and options lines the Rust mods made; and
/// the mod inspector its window over stand-ins' numbers (`game.fakeMod`, `game.modStats`, `game.controls`), and the FPS
/// counter its levels over the fake renderer's statistics (`game.frameStats`).
#[test]
fn the_typescript_system_mods_pass_their_tests() {
    let mods = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../mods");
    // (every mod's failures together: one mod's do not hide the next one's)
    let mut failed = Vec::new();
    // (CLAYSONG_COST_REPORT=1: each cost test's measured ms, its log line, printed passed or not)
    let report = std::env::var_os("CLAYSONG_COST_REPORT").is_some_and(|v| v == "1");
    let mut cost = |l: &str| {
        if l.contains("[test info]") && l.contains(" cost: ") {
            println!("{}", l.trim_start());
        }
    };
    for name in ["menu", "mods-tab", "crt", "colour-vision", "area-names", "mod-inspector", "fps-counter"] {
        let r = run(&mods.join(name), None, report, &mut cost).expect("a run");
        failed.extend(
            r.tests
                .iter()
                .filter(|t| t.status.failed())
                .map(|t| format!("{name}: {}: {}", t.name, t.message.lines().take(12).collect::<Vec<_>>().join(" | "))),
        );
        if r.counts().0 < 5 {
            failed.push(format!("{name}: its tests ran: {:?}", r.counts()));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// Skip title screen (`game/mods/skip-title`) passes its own tests on the fake game: its rows, the skip asked for only
/// with the row on, and the row turned off with no save.
#[test]
fn skip_title_passes_its_tests() {
    let r = run(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../mods/skip-title"), None, false, &mut |_| {})
        .expect("a run");
    let failed: Vec<String> =
        r.tests.iter().filter(|t| t.status.failed()).map(|t| format!("{}: {}", t.name, t.message)).collect();
    assert!(failed.is_empty(), "{}", failed.join("\n"));
    assert!(r.counts().0 >= 4, "its tests ran: {:?}", r.counts());
}

/// The test of a made-up mod (`dir`'s mod.toml and src/main.js beside its other files) run alone: it must pass.
fn passes(s: &Scratch, dir: &str) {
    let r = run(&s.path().join(dir), None, false, &mut |_| {}).expect("a run");
    let failed: Vec<String> =
        r.tests.iter().filter(|t| t.status.failed()).map(|t| format!("{}: {}", t.name, t.message)).collect();
    assert!(failed.is_empty(), "{}", failed.join("\n"));
    assert!(r.counts().0 >= 1, "its tests ran: {r:#?}");
}

#[test]
fn a_stand_in_answers_throws_hears_emits_and_stops() {
    let s = Scratch::new("stand-in");
    s.write(
        "t/mod.toml",
        crate::testing::toml_of(r#"{ "id": "local/t", "name": "T", "version": "0.1.0", "api": "0.1", "runtime": "js", "entry": "src/main.js",
  "permissions": ["state.read"], "dependencies": ["local/fake"] }"#),
    );
    s.write(
        "t/src/main.js",
        r#"import { update } from "claysong/game";
import log from "claysong/log";
import { event, emit } from "claysong/mods";
import { twice, boom, later } from "mod:local/fake";
let n = 0;
event("local/fake:pong").on((d) => log.info(`pong ${JSON.stringify(d)}`));
update.on(() => {
  n += 1;
  if (n === 1) {
    twice(21).then((v) => log.info(`twice ${v}`));
    boom().then(() => log.info("no throw"), (e) => log.info(`boom ${e.message}`));
    later(1).then((v) => log.info(`later ${v}`));
    emit("ping", { n });
  }
  if (n === 5)
    twice(1).then(() => log.info("answered"), (e) => log.info(`refused ${e.message}`));
});"#,
    );
    s.write(
        "t/test/t.test.js",
        r#"export default {
  "a stand-in": async (game, assert) => {
    const fake = game.fakeMod("local/fake", { exports: {
      twice(n) { return n * 2; },
      boom() { throw new Error("no"); },
      async later(n) { return n + 1; },
    } });
    fake.on("local/t:ping", () => {});
    assert.equal(fake.running, false, "not before the game starts");
    assert.deepEqual(fake.manifest.exports, ["twice", "boom", "later"]);
    await game.frames(1);
    assert.equal(fake.running, true);
    fake.emit("pong", { hi: 1 });
    await game.frames(3);
    fake.stop();
    await game.frames(2);
    // (the async export's answer may come at the next frame, with the stand-in's event: their order is not the test's)
    assert.deepEqual(game.logs.map((l) => l.text).sort(), ["twice 42", "boom local/fake's boom threw: Error: no",
      "later 2", "pong {\"hi\":1}", "refused local/fake is not running (not installed, off, failed or stopped)"].sort());
    assert.deepEqual(fake.calls.map((c) => [c.caller, c.name, c.args]),
      [["local/t", "twice", [21]], ["local/t", "boom", []], ["local/t", "later", [1]]]);
    assert.deepEqual(fake.heard, [{ name: "local/t:ping", data: { n: 1 }, from: "local/t" }]);
    assert.equal(fake.running, false);
    assert.equal(game.mod("local/fake"), fake);
    assert.equal(game.mod("local/none"), null);
    assert.throws(() => game.fakeMod("local/late", {}), /before the game starts/);
  },
};"#,
    );
    passes(&s, "t");
}

#[test]
fn an_added_mod_runs_before_the_mod_that_needs_it_and_off_keeps_that_one_off() {
    let s = Scratch::new("added");
    s.write(
        "t/mod.toml",
        crate::testing::toml_of(r#"{ "id": "local/t", "name": "T", "version": "0.1.0", "api": "0.1", "runtime": "js", "entry": "src/main.js",
  "dependencies": ["local/lib"] }"#),
    );
    s.write(
        "t/src/main.js",
        r#"import log from "claysong/log";
import { hello } from "mod:local/lib";
hello("t").then((v) => log.info(v));"#,
    );
    s.write(
        "lib/mod.toml",
        crate::testing::toml_of(r#"{ "id": "local/lib", "name": "Lib", "version": "1.0.0", "api": "0.1", "runtime": "js", "entry": "src/main.js",
  "exports": ["hello"] }"#),
    );
    s.write(
        "lib/src/main.js",
        r#"import log from "claysong/log";
import { caller } from "claysong/mods";
export function hello(who) { return `hello ${who}, from ${caller()}`; }
log.info("lib up");"#,
    );
    s.write(
        "t/test/t.test.js",
        r#"export default {
  "beside it": async (game, assert) => {
    const lib = game.addMod("../lib");
    assert.equal(lib.id, "local/lib");
    assert.equal(lib.started, false);
    await game.frames(2);
    assert.deepEqual(lib.logs.map((l) => l.text), ["lib up"]);
    assert.deepEqual(game.logs.map((l) => l.text), ["hello t, from local/t"]);
    assert.ok(lib.started && !lib.stopped);
    assert.equal(game.mod("local/lib"), lib);
    lib.stop();
    await game.frames(1);
    assert.ok(lib.stopped);
  },
  "switched off": async (game, assert) => {
    game.addMod("../lib", { off: true });
    await assert.rejects(game.start(), /a mod it needs is off \(local\/lib\)/);
  },
  "an option the fake game lacks": async (game, assert) => {
    assert.throws(() => game.addMod("../lib", { dev: true }), /not in the fake game yet/);
  },
};"#,
    );
    passes(&s, "t");
}

#[test]
fn a_system_mod_inspects_the_mods_beside_it_and_its_controls_are_listed() {
    let s = Scratch::new("inspect");
    s.write(
        "insp/mod.toml",
        crate::testing::toml_of(
            r#"{ "id": "system/insp", "name": "Insp", "version": "0.1.0", "api": "0.1", "runtime": "js",
  "entry": "src/main.js", "permissions": ["state.read", "mods.inspect", "mods.control"],
  "system": { "enabled": "with-mods", "required": false } }"#,
        ),
    );
    s.write(
        "insp/src/main.js",
        r#"import { update } from "claysong/game";
import log from "claysong/log";
import { inspect, logs, restart, setEnabled, reload } from "claysong/mods";
let n = 0;
update.on(() => {
  n += 1;
  if (n !== 2)
    return;
  const s = inspect();
  // (a line each: a log line is cut at 239 bytes)
  log.info(JSON.stringify({ total: s.totalMs, native: s.nativeMs, running: s.running, faults: s.faults }));
  for (const m of s.mods)
    log.info(JSON.stringify([m.id, m.name, m.state, m.system, m.frameMs, m.budgetUsed, m.canRestart, m.canReload,
      m.claims, m.native]));
  log.info(JSON.stringify(logs("mooki/b")));
  setEnabled("mooki/a", false);
  restart("mooki/b");
  reload("mooki/a");
});"#,
    );
    s.write(
        "insp/test/t.test.js",
        r#"export default {
  "inspect() and the controls": async (game, assert) => {
    assert.equal(game.system, true);
    game.fakeMod("mooki/a", { name: "A" });
    const b = game.fakeMod("mooki/b", {});
    game.modStats("mooki/a", { frameMs: 2, native: { frameMs: 0.5, sitesMs: 0.25 }, claims: ["camera"] });
    game.modStats("mooki/b", { faults: 2, logs: [{ frame: 7, level: "warn", text: "b1" }] });
    assert.throws(() => game.modStats("mooki/none", {}), /no mod of this game's/);
    assert.throws(() => game.modStats("mooki/a", { speed: 1 }), /no number "speed"/);
    await game.frames(1);
    b.stop();
    await game.frames(2);
    const [snap, ...rest] = game.logs.map((l) => l.text).filter((t) => /^[[{]/.test(t)).map((t) => JSON.parse(t));
    const mods = rest.slice(0, 3), blog = rest[3];
    const native = { frameMs: 0.5, averageMs: 0, maxMs: 0, sitesMs: 0.25, siteCalls: 0, totalMs: 0, on: true };
    assert.deepEqual(snap, { total: 2, native: 0.75, running: 2, faults: 2 });
    assert.deepEqual(mods, [
      ["system/insp", "Insp", "running", true, 0, 0, false, false, [], null],
      ["mooki/a", "A", "running", false, 2, 0.25, false, false, ["camera"], native],
      ["mooki/b", "mooki/b", "stopped", false, 0, 0, true, false, [], null]]);
    assert.deepEqual(blog, [{ frame: 7, level: "warn", text: "b1" }]);
    assert.deepEqual(game.controls, [{ op: "setEnabled", id: "mooki/a", on: false }, { op: "restart", id: "mooki/b" }]);
  },
};"#,
    );
    passes(&s, "insp");
}

/// `claysong/stats`' `modTime()` is the mod's own script time with no permission, null at the first read (the view is
/// made from it on); `mods()` needs `mods.inspect`, and a system mod holding it reads every running mod's.
#[test]
fn a_mod_reads_its_own_time_and_a_system_mod_every_mods() {
    let s = a_mod(
        "mod-time",
        r#"import { update } from "claysong/game";
import log from "claysong/log";
import stats from "claysong/stats";
let n = 0;
update.on(() => {
  n += 1;
  if (n !== 1 && n !== 3)
    return;
  log.info(JSON.stringify(stats.modTime()));
  try { stats.mods(); log.info("mods: read"); } catch (e) { log.info(`mods: ${e.name}`); }
});"#,
        r#"export default {
  "its own time": async (game, assert) => {
    game.modStats("local/t", { frameMs: 1.5, averageMs: 1.25, maxMs: 3 });
    await game.frames(3);
    const lines = game.logs.map((l) => l.text);
    assert.deepEqual(lines.filter((t) => t.startsWith("mods:")), ["mods: PermissionError", "mods: PermissionError"]);
    const times = lines.filter((t) => !t.startsWith("mods:")).map((t) => JSON.parse(t));
    assert.deepEqual(times, [null, { id: "local/t", frameMs: 1.5, averageMs: 1.25, maxMs: 3 }]);
  },
};"#,
    );
    let r = run_dir(&s, None);
    assert!(r.tests.iter().all(|t| !t.status.failed()) && !r.tests.is_empty(), "{r:#?}");

    let s = Scratch::new("mods-time");
    s.write(
        "insp/mod.toml",
        crate::testing::toml_of(
            r#"{ "id": "system/insp", "name": "Insp", "version": "0.1.0", "api": "0.1", "runtime": "js",
  "entry": "src/main.js", "permissions": ["state.read", "mods.inspect"], "system": { "enabled": "with-mods", "required": false } }"#,
        ),
    );
    s.write(
        "insp/src/main.js",
        r#"import { update } from "claysong/game";
import log from "claysong/log";
import stats from "claysong/stats";
update.on(() => log.info(JSON.stringify(stats.mods().map((m) => [m.id, m.frameMs]))));"#,
    );
    s.write(
        "insp/test/t.test.js",
        r#"export default {
  "every running mod's time": async (game, assert) => {
    game.fakeMod("mooki/a", {});
    game.modStats("mooki/a", { frameMs: 2 });
    await game.frames(2);
    const got = game.logs.map((l) => JSON.parse(l.text));
    // (a mod holding mods.inspect has the view made every frame: its first read is filled)
    assert.deepEqual(got, [[["system/insp", 0], ["mooki/a", 2]], [["system/insp", 0], ["mooki/a", 2]]]);
  },
};"#,
    );
    passes(&s, "insp");
}

/// `items.grant`'s queue per save slot: a grant made while slot 0 is played waits while slot 1 is, and is given once
/// slot 0 is loaded again; one made on a new game not saved yet takes the slot of the first save.
#[test]
fn a_grant_follows_the_save_slot_it_was_made_in() {
    let s = Scratch::new("grant-slot");
    s.write(
        "mod.toml",
        crate::testing::toml_of(
            r#"{ "id": "local/g", "name": "G", "version": "0.1.0", "api": "0.1", "runtime": "js",
  "entry": "src/main.js", "permissions": ["items.grant", "state.read"], "multiplayer": "all",
  "settings": [{ "id": "key", "type": "text", "label": "Key" }] }"#,
        ),
    );
    s.write(
        "src/main.js",
        r#"import { update } from "claysong/game";
import { grant, pending } from "claysong/items";
import log from "claysong/log";
import settings, { changed } from "claysong/settings";
changed.on(() => void grant("Item_Bomb", { key: settings.get("key") }));
let last = -1;
update.on(() => {
  const n = pending();
  if (n !== last) log.info(`pending ${n}`);
  last = n;
});"#,
    );
    s.write(
        "test/t.test.js",
        r#"export default {
  "a grant waits for its slot": async (game, assert) => {
    game.enterMap("test-field");
    game.saveGame(0);
    game.setState({ mode: "movie" });
    await game.frames(1);
    game.setSetting("key", "a");
    await game.frames(1);
    assert.deepEqual(game.grants.map((g) => [g.key, g.slot, g.state]), [["a", 0, "queued"]]);
    game.saveGame(1);
    game.loadSlot(1);
    await game.frames(3);
    assert.deepEqual(game.grants.map((g) => [g.key, g.slot, g.state]), [["a", 0, "queued"]], "not in slot 1");
    game.loadSlot(0);
    await game.frames(3);
    assert.deepEqual(game.grants.map((g) => [g.key, g.slot, g.state]), [["a", 0, "given"]], "given in slot 0");
    // (1 while slot 0 is played, 0 in slot 1, and still 0 in slot 0: it is given in the frame its slot is back)
    assert.deepEqual(game.logs.map((l) => l.text).filter((t) => t.startsWith("pending")),
      ["pending 0", "pending 1", "pending 0"]);
  },
  "a grant of no slot takes the first save's": async (game, assert) => {
    game.enterMap("test-field");
    game.setState({ mode: "movie" });
    await game.frames(1);
    game.setSetting("key", "b");
    await game.frames(1);
    assert.deepEqual(game.grants.map((g) => [g.key, g.slot]), [["b", null]]);
    game.saveGame(3);
    await game.frames(2);
    assert.deepEqual(game.grants.map((g) => [g.key, g.slot]), [["b", 3]]);
  },
};"#,
    );
    let r = run_dir(&s, None);
    for t in &r.tests {
        assert!(!t.status.failed(), "{}: {}", t.name, t.message);
    }
    assert_eq!(r.tests.len(), 2, "{r:#?}");
}

/// The two mods of the lib-and-dependent example (each in a folder of its own, beside the other) pass their tests.
#[test]
fn the_library_and_its_dependent_pass_their_tests() {
    let dir = examples().join("lib-and-dependent");
    for name in ["lib", "dependent"] {
        let r = run(&dir.join(name), None, false, &mut |_| {}).expect("a run");
        let failed: Vec<String> = r
            .tests
            .iter()
            .filter(|t| t.status.failed())
            .map(|t| format!("{name}: {}: {}", t.name, t.message.lines().take(12).collect::<Vec<_>>().join(" | ")))
            .collect();
        assert!(failed.is_empty(), "{}", failed.join("\n"));
        assert!(r.counts().0 >= 3, "{name}: its tests ran: {:?}", r.counts());
    }
}

/// game.ipc's fake programs: a listener reached, both ways, and its close heard; nobody listening is "failed"; an
/// unset variable and the other system's endpoint are "unavailable"; every attempt listed.
#[test]
fn a_fake_ipc_program_is_reached_and_the_rest_close_as_the_engine_closes_them() {
    let s = Scratch::new("ipc");
    s.write(
        "mod.toml",
        crate::testing::toml_of(
            r#"{ "id": "system/ipct", "name": "Ipc", "version": "0.1.0", "api": "0.1", "runtime": "js",
  "entry": "src/main.js", "permissions": ["ipc", "state.read"],
  "ipc": ["unix:$XDG_RUNTIME_DIR/discord-ipc-{0-9}", "unix:/tmp/discord-ipc-{0-9}", "pipe:discord-ipc-{0-9}"],
  "system": { "enabled": "always", "required": false } }"#,
        ),
    );
    s.write(
        "src/main.js",
        r#"import { update } from "claysong/game";
import ipc from "claysong/ipc";
import log from "claysong/log";
let c = null;
update.on(() => {
  if (c) return;
  c = ipc.connect("unix:$XDG_RUNTIME_DIR/discord-ipc-0");
  c.data.on((b) => { log.info("data " + Array.from(b).join(",")); c.send(Uint8Array.of(9, 8)); });
  c.closed.on((e) => log.info("closed " + e.error));
  c.send(Uint8Array.of(1, 2, 3));
  for (const e of ["unix:$XDG_RUNTIME_DIR/discord-ipc-1", "unix:/tmp/discord-ipc-0", "pipe:discord-ipc-0"])
    ipc.connect(e).closed.on((x) => log.info(e + " " + x.error));
});"#,
    );
    s.write(
        "test/t.test.js",
        r#"export default {
  "the program": async (game, assert) => {
    const got = [];
    const l = game.ipc.listen("unix:$XDG_RUNTIME_DIR/discord-ipc-0", (conn) => {
      conn.on("data", (b) => got.push(Array.from(b)));
      conn.send([7]);
    });
    await game.frames(6);
    const conn = game.ipc.connections("unix:$XDG_RUNTIME_DIR/discord-ipc-0")[0];
    assert.deepEqual(got, [[1, 2, 3], [9, 8]]);
    assert.deepEqual(Array.from(conn.bytes()), [1, 2, 3, 9, 8]);
    assert.ok(game.logs.some((x) => x.text === "data 7"), JSON.stringify(game.logs));
    assert.ok(game.logs.some((x) => x.text === "unix:$XDG_RUNTIME_DIR/discord-ipc-1 failed"));
    assert.ok(game.logs.some((x) => x.text === "unix:/tmp/discord-ipc-0 failed"));
    assert.ok(game.logs.some((x) => x.text === "pipe:discord-ipc-0 unavailable"));
    assert.deepEqual(game.ipc.attempts.map((a) => [a.mod, a.endpoint]), [
      ["system/ipct", "unix:$XDG_RUNTIME_DIR/discord-ipc-0"], ["system/ipct", "unix:$XDG_RUNTIME_DIR/discord-ipc-1"],
      ["system/ipct", "unix:/tmp/discord-ipc-0"], ["system/ipct", "pipe:discord-ipc-0"]]);
    conn.close();
    l.close();
    await game.frames(3);
    assert.ok(conn.closed);
    assert.ok(game.logs.some((x) => x.text === "closed null"), JSON.stringify(game.logs));
  },
  "unset and windows": async (game, assert) => {
    game.ipc.unset("$XDG_RUNTIME_DIR");
    game.ipc.platform = "windows";
    await game.frames(6);
    const said = (t) => game.logs.some((x) => x.text === t);
    assert.ok(said("closed unavailable"), JSON.stringify(game.logs));
    assert.ok(said("unix:/tmp/discord-ipc-0 unavailable"));
    assert.ok(said("pipe:discord-ipc-0 failed"));
    assert.throws(() => game.ipc.unset("$PATH"));
  },
};"#,
    );
    let r = run_dir(&s, None);
    for name in ["the program", "unset and windows"] {
        assert_eq!(status_of(&r, name).status, Status::Passed, "{name}: {r:#?}");
    }
}

#[test]
fn a_system_mods_switch_its_dependents_and_the_ipc_pid() {
    let s = Scratch::new("switch");
    s.write(
        "mod.toml",
        crate::testing::toml_of(
            r#"{ "id": "system/sw", "name": "Sw", "version": "0.1.0", "api": "0.1", "runtime": "js",
  "entry": "src/main.js", "permissions": ["ipc"], "ipc": ["unix:/tmp/sw-{0-9}"], "exports": ["hi"],
  "system": { "enabled": "always", "required": false } }"#,
        ),
    );
    s.write(
        "src/main.js",
        r#"import ipc from "claysong/ipc";
import log from "claysong/log";
log.info("pid " + ipc.pid);
export function hi() { return 1; }"#,
    );
    s.write(
        "needs/mod.toml",
        crate::testing::toml_of(
            r#"{ "id": "test/needs", "name": "N", "version": "0.1.0", "api": "0.1", "runtime": "js", "entry": "main.js",
  "dependencies": ["system/sw"] }"#,
        ),
    );
    s.write("needs/main.js", r#"import log from "claysong/log"; log.info("needs ran");"#);
    s.write(
        "opt/mod.toml",
        crate::testing::toml_of(
            r#"{ "id": "test/opt", "name": "O", "version": "0.1.0", "api": "0.1", "runtime": "js", "entry": "main.js",
  "dependencies": ["? system/sw"] }"#,
        ),
    );
    s.write("opt/main.js", r#"import log from "claysong/log"; log.info("opt ran");"#);
    s.write(
        "test/t.test.js",
        r#"const ran = (game) => game.logs.map((l) => l.text).filter((t) => t.startsWith("pid "));
export default {
  "off by its switch: not started, its dependent not loaded, an optional one loads; on, it starts": async (game, assert) => {
    game.switches["system/sw"] = false;
    const needs = game.addMod("needs"), opt = game.addMod("opt");
    await game.frames(3);
    assert.equal(game.turnedOff, true);
    assert.deepEqual(ran(game), []);
    assert.equal(needs.notLoaded, "dependency-disabled: system/sw");
    assert.equal(needs.logs.length, 0);
    assert.equal(opt.notLoaded, null);
    assert.deepEqual(opt.logs.map((l) => l.text), ["opt ran"]);
    await game.turnOn();
    assert.equal(game.switches["system/sw"], true);
    assert.equal(game.turnedOff, false);
    assert.deepEqual(ran(game), ["pid 4242"]);
    await game.turnOff();
    await game.frames(2);
    assert.equal(game.stopped, true);
    assert.equal(game.switches["system/sw"], false);
  },
  "an old options line is not its switch: on, no entry written": async (game, assert) => {
    game.optionsFile.sw_on = "0";
    await game.frames(2);
    assert.equal(game.turnedOff, false);
    assert.equal("system/sw" in game.switches, false);
    assert.equal(game.optionsLine("sw_on"), "0", "the line left as it is");
  },
  "the pid is the test's": async (game, assert) => {
    game.ipc.pid = 77;
    await game.frames(2);
    assert.equal(game.turnedOff, false);
    assert.equal("system/sw" in game.switches, false);
    assert.deepEqual(ran(game), ["pid 77"]);
    assert.throws(() => { game.ipc.pid = 0; });
  },
};"#,
    );
    let r = run_dir(&s, None);
    for name in [
        "off by its switch: not started, its dependent not loaded, an optional one loads; on, it starts",
        "an old options line is not its switch: on, no entry written",
        "the pid is the test's",
    ] {
        assert_eq!(status_of(&r, name).status, Status::Passed, "{name}: {r:#?}");
    }
}

#[test]
fn turn_off_fires_stopping_to_the_mod_and_its_dependents() {
    let s = Scratch::new("stopping");
    s.write(
        "mod.toml",
        crate::testing::toml_of(r#"{ "id": "test/lib", "name": "Lib", "version": "0.1.0", "api": "0.1", "runtime": "js", "entry": "main.js" }"#),
    );
    s.write(
        "main.js",
        r#"import { stopping } from "claysong";
import log from "claysong/log";
stopping.on((e) => log.info("lib " + e.reason + " " + e.mod));"#,
    );
    s.write(
        "needs/mod.toml",
        crate::testing::toml_of(
            r#"{ "id": "test/needs", "name": "N", "version": "0.1.0", "api": "0.1", "runtime": "js", "entry": "main.js",
  "dependencies": ["test/lib"] }"#,
        ),
    );
    s.write(
        "needs/main.js",
        r#"import { stopping } from "claysong";
import log from "claysong/log";
stopping.on((e) => log.info("needs " + e.reason + " " + e.mod));"#,
    );
    s.write(
        "test/t.test.js",
        r#"export default {
  "turnOff: stopping to the mod and its dependent, then both stop": async (game, assert) => {
    const needs = game.addMod("needs");
    await game.frames(2);
    await game.turnOff();
    await game.frames(1);
    assert.deepEqual(needs.logs.map((l) => l.text), ["needs dependency test/lib"]);
    assert.deepEqual(game.logs.map((l) => l.text).filter((t) => t.startsWith("lib ")), ["lib disabled test/lib"]);
    assert.equal(game.stopped, true);
    assert.equal(needs.stopped, true);
  },
  "stop(): no stopping": async (game, assert) => {
    await game.frames(1);
    game.stop();
    await game.frames(1);
    assert.deepEqual(game.logs.map((l) => l.text).filter((t) => t.startsWith("lib ")), []);
  },
};"#,
    );
    let r = run_dir(&s, None);
    for name in ["turnOff: stopping to the mod and its dependent, then both stop", "stop(): no stopping"] {
        assert_eq!(status_of(&r, name).status, Status::Passed, "{name}: {r:#?}");
    }
}
