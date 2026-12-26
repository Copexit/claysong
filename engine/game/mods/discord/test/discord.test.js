// The Discord status's tests, run with `Longshot.exe mod test game/mods/discord` over the fake game. Three parts:
//   - src/status.ts and src/discord.ts against golden.json: what the engine's own C said (host/discord_activity.c,
//     and discord_rpc.c, before the status became this mod) for a table of states, its maps made up: hearts, versions,
//     500-odd templates and 270 whole states, each the same activity (its areas: the place a player's game would name
//     each made-up map, given to the status as main.ts reads it, content.read.mapName);
//   - the place: the player's game's own name for the map, in the game's language (the fake game's contentData), else
//     the map's own name;
//   - the mod against a fake Discord: game.ipc puts a program at Discord's endpoint that speaks its
//     IPC (the handshake answered by Ready, SET_ACTIVITY answered, Ping, Close), as a Discord client on the PC would;
//   - its switch (the Mods tab's, profile.json; an old discord_status= line not read), its settings and the texts;
//   - other mods setting the status (setActivity, clearActivity): slots, priority, a stopped mod's slot gone, the limits,
//     the player's modsMaySet (off until the player turns it on), the caller's discord.status, a caller with raw game
//     data refused (spec 12.5), through caller mods in test/callers (a stand-in, test/driver, tells them what to call).
import { activity, heartsText, lines, utf8, versionParts, text } from "../src/status.ts";
import { Frames, discordActivity, frame, imageOk, line, setActivity } from "../src/discord.ts";
import { slotOf, winner } from "../src/mods.ts";
import { APP, FIRST, fakeDiscord } from "./fake-discord.js";
// (the table, as a JSON module: a test imports what a mod may, the API's modules and its own files)
import golden from "./golden.json" with { type: "json" };


/** an options line as host/discord_activity.c discord_lines_line kept it: a 0x1e a space, cut at a whole letter */
function hostLine(s, size) {
  if (s === null) return null;
  const b = utf8(s.replace(/\x1e/g, " "));
  let n = Math.min(b.length, size - 1);
  while (n && n < b.length && (b[n] & 0xc0) === 0x80) n--;
  return text(b.slice(0, n));
}

const PLAYER = { life: 11, maxLife: 12, rupees: 120, skulltulas: 12, heartPieces: 2 };
/** golden.json's areas: each made-up map's place, as a player's game would name it */
const PLACE = new Map(golden.areas);
/** The place names of the made-up maps these tests enter, in the fake game's Location file (labelled by the map's name
 *  without its age, as the game's are), in English and French */
const LOCATION = "LocationMsg/Location.msbt";
const PLACES = { USen: { [LOCATION]: { SunkenPeak: "Sunken Peak", QuietGlade: "Quiet Glade", CopperFord: "Copper Ford",
  WindyRidge: "Windy Ridge", Arena: "Hall of Echoes" } }, EUfr: { [LOCATION]: { SunkenPeak: "Pic englouti" } } };

/** The mod started in the fake game on a release candidate's build. Two frames by default: Discord's answers come at
 *  the next frame's poll, as in the game, so the handshake goes at the first frame and Ready, with the first
 *  SET_ACTIVITY, at the second */
async function started(game, frames = 2) {
  game.contentData({ texts: PLACES, maps: { GiantStage: "Arena" } });
  game.setVersion({ claysong: "v3.0.0-rc.7-25-g7a029028" });
  await game.frames(frames);
}
/** s seconds of game frames, one a second */
const seconds = (game, s) => game.frames(s, { dt: 1 });
/** A float's slack in a difference of two game times (game.time is the clock's nanoseconds as seconds) */
const EPS = 1e-6;

/**
 * Mods that set the status: test/callers/<name> (each names system/discord in its dependencies, "opt" as optional),
 * and ask(id, op, activity), the driver (a stand-in) telling one of them to call setActivity ("set"), clearActivity
 * ("clear") or claysong/ipc itself ("ipc"), heard at the next serial phase
 */
function callers(game, ...names) {
  game.setSetting("modsMaySet", true);   // (off until the player turns it on)
  for (const n of names)
    game.addMod(`test/callers/${n}`);
  const driver = game.fakeMod("test/driver", {});
  const ask = (to, op, activity) => driver.emit("do", activity === undefined ? { to, op } : { to, op, activity });
  return ask;
}
/** What a caller mod was answered, in order: "answer {...}" or "error <name> [reason]" */
const answers = (game, id) => game.mod(id).logs.map((l) => l.text).filter((t) => /^(answer|error) /.test(t));
const A = "test/caller-a", B = "test/caller-b";
const NOPERM = "test/caller-noperm", RAW = "test/caller-raw";

export default {
  // ---- the old engine's answers, over made-up maps ----

  "the place is the player's game's name for the map, else the map's own name": async (game, assert) => {
    const at = (map, place) => activity({ map, place, inMap: true, age: null, life: null, maxLife: null, rupees: null,
      skulltulas: null, heartPieces: null, version: "v3.0.0",
      options: { text: "{location}", image: null, imageText: null, gameStarted: 1 } }).details;
    assert.equal(at("SunkenPeak_Adult", "Sunken Peak"), "Sunken Peak");
    assert.equal(at("SunkenPeak_Adult", null), "SunkenPeak_Adult");
    assert.equal(at("Bosque_Niño", "Bosque niño"), "Bosque niño");
  },

  "hearts, and the version in parts, are the engine's": async (game, assert) => {
    for (const [q, want] of golden.hearts)
      assert.equal(heartsText(q), want, String(q));
    for (const [raw, version, build, commit, release] of golden.versions)
      assert.deepEqual(versionParts(raw), { version, build, commit, release }, raw);
  },

  "every template gives the engine's two lines": async (game, assert) => {
    for (const [template, k, first, second] of golden.lines)
      assert.deepEqual(lines(template, golden.fields[k]), [first, second], `${template} with ${JSON.stringify(golden.fields[k])}`);
  },

  "every whole state gives the activity the engine sent Discord": async (game, assert) => {
    assert.ok(golden.states.length >= 200);
    for (const s of golden.states) {
      const stat = (v) => (s.flagsRead && v >= 0 ? v : null);
      const now = {
        map: s.map, place: PLACE.get(s.map) ?? null, inMap: s.heroSeen, age: s.flagsRead ? s.age : null,
        life: stat(s.life), maxLife: stat(s.maxLife), rupees: stat(s.rupees), skulltulas: stat(s.skulltulas),
        heartPieces: stat(s.heartPieces), version: s.version,
        options: { text: hostLine(s.text, 512), image: hostLine(s.image, 260), imageText: hostLine(s.imageText, 256),
          gameStarted: 1700000000 },
      };
      // (the engine took an https:// url for the large picture; the mod takes an art asset's key only, so where the
      //  engine sent a url the mod sends its own picture)
      // (a copy: the test's realm is QuickJS's, which has no structuredClone, in the game as in the fake game)
      const want = s.activity == null ? s.activity : JSON.parse(JSON.stringify(s.activity));
      if (want?.assets && /^https?:/i.test(want.assets.large_image)) want.assets.large_image = "claysong";
      assert.deepEqual(discordActivity(activity(now)), want, JSON.stringify(s).slice(0, 400));
    }
  },

  "Discord's rules: 128 bytes at a whole letter, a line under 2 left out, the picture checked, JSON escaped": async (game, assert) => {
    assert.equal(utf8(line("é".repeat(100))).length, 128);
    assert.equal(line("a" + "é".repeat(64)), "a" + "é".repeat(63));   // (129 bytes: cut back to a whole letter)
    assert.ok(imageOk("claysong") && imageOk("a_b-9"));
    // (an art asset's key only: Discord fetches a url itself, so a url would be a way off the PC that no net: grant
    //  covers; mp:, a Discord media path, is a url too)
    assert.ok(!imageOk("") && !imageOk("x".repeat(33)) && !imageOk("https://") && !imageOk("https://a b")
      && !imageOk('https://a"b') && !imageOk("https://a\\b") && !imageOk("https://" + "a".repeat(249)) && !imageOk("a.b"));
    for (const url of ["https://example.org/a.png", "http://example.org/a.png", "HTTPS://example.org/a.png",
      "mp:external/abc/https/example.org/a.png", "//example.org/a.png"])
      assert.ok(!imageOk(url), url);
    const a = { details: "x", state: "a \"quoted\" \\ line\u0001", largeImage: "nope!", largeText: "", startTimestamp: 5 };
    const json = setActivity(a, 7, 99);
    assert.deepEqual(JSON.parse(json), { cmd: "SET_ACTIVITY", nonce: "7", args: { pid: 99, activity: {
      state: "a \"quoted\" \\ line\u0001", timestamps: { start: 5 }, assets: { large_image: "claysong" } } } });
    assert.deepEqual(JSON.parse(setActivity(null, 8, 99)), { cmd: "SET_ACTIVITY", nonce: "8", args: { pid: 99 } });
    const f = frame(1, "{\"é\":1}");
    assert.deepEqual([...f.slice(0, 8)], [1, 0, 0, 0, 8, 0, 0, 0]);   // (op, then the JSON's bytes, both u32 LE)
    const fr = new Frames();
    assert.deepEqual(fr.push(f.slice(0, 5)), []);
    assert.deepEqual(fr.push(f.slice(5)), [{ op: 1, json: "{\"é\":1}" }]);
    assert.equal(new Frames().push(Uint8Array.from([1, 0, 0, 0, 0, 0, 2, 0])), null);   // (a frame past 64 KiB)
  },

  // ---- the mod and a fake Discord ----

  "is a system mod that starts in every game, and holds ipc": async (game, assert) => {
    assert.equal(game.system, true);
    assert.equal(game.manifest.system.enabled, "always");
    assert.ok(game.granted.has("ipc") && game.granted.has("state.read"));
  },

  "the handshake: v1 and the application's id, on Discord's first endpoint": async (game, assert) => {
    const d = fakeDiscord(game);
    await started(game);
    assert.equal(d.handshakes.length, 1);
    assert.deepEqual(d.handshakes[0].json, { v: 1, client_id: APP });
    assert.ok(game.logs.some((l) => l.text === `Discord: connected (application ${APP})`));
  },

  "on the title: SET_ACTIVITY with a nonce, the game's pid, the version and the time played from the start": async (game, assert) => {
    game.gameStarted = 1712345678;
    const d = fakeDiscord(game);
    await started(game);
    assert.equal(d.activities.length, 1);
    const j = d.activities[0].json;
    assert.equal(j.cmd, "SET_ACTIVITY");
    assert.equal(j.nonce, "1");
    assert.equal(j.args.pid, 4242);   // (the fake game's ipc.pid)
    assert.deepEqual(j.args.activity, { details: "v3.0.0 RC7", timestamps: { start: 1712345678 },
      assets: { large_image: "claysong", large_text: "Claysong v3.0.0 RC7" } });
  },

  "in a map: the place and his age over his hearts, tokens and pieces, 15 s after the first": async (game, assert) => {
    const d = fakeDiscord(game);
    await started(game);
    game.enterMap("SunkenPeak_Adult", { age: "adult" }).setPlayer(PLAYER);
    await seconds(game, 13);
    assert.equal(d.activities.length, 1, "a change is held back until 15 s after the last send");
    await seconds(game, 3);
    assert.equal(d.activities.length, 2);
    assert.ok(d.activities[1].time >= 15 && d.activities[1].time <= 16.5, String(d.activities[1].time));
    assert.equal(d.last().details, "Sunken Peak - Adult");
    assert.equal(d.last().state, "❤️ 2.75/3 · 🕷️ 12 · 💗 2");
  },

  "the place in the game's language, a fight's room by its folder's, a map with none by its own name": async (game, assert) => {
    const d = fakeDiscord(game);
    await started(game);
    game.contentData({ language: "fr" });
    game.enterMap("SunkenPeak_Adult", { age: "adult" }).setPlayer(PLAYER);
    await seconds(game, 16);
    assert.equal(d.last().details, "Pic englouti - Adult");
    game.contentData({ language: "en-US" });
    game.enterMap("GiantStage", { age: "adult" });
    await seconds(game, 16);
    assert.equal(d.last().details, "Hall of Echoes - Adult");
    game.enterMap("Nowhere_Child", { age: "child" });
    await seconds(game, 16);
    assert.equal(d.last().details, "Nowhere_Child - Child");
    game.enterMap("test-room", { age: "child" });   // (a name read.mapName refuses at once: its own name, nothing thrown)
    await seconds(game, 16);
    assert.equal(d.last().details, "test-room - Child");
  },

  "the rate: never more often than one in 15 s, whatever changes; a change after a quiet spell goes at once": async (game, assert) => {
    const d = fakeDiscord(game);
    await started(game);
    game.enterMap("QuietGlade_Adult", { age: "adult" }).setPlayer(PLAYER);
    for (let s = 0; s < 70; s++) {
      game.setPlayer({ life: 4 + (s % 8) });   // (a change every second: the hearts the status shows)
      await seconds(game, 1);
    }
    const times = d.activities.map((a) => a.time);
    assert.ok(times.length >= 4 && times.length <= 6, JSON.stringify(times));
    for (let i = 1; i < times.length; i++)
      assert.ok(times[i] - times[i - 1] >= 15 - EPS, JSON.stringify(times));
    // (quiet: nothing new, for 15 s past the last send. The loop's last send can come up to 15 s after it ends: the
    // hearts repeat every 8 s, so a look every 2 s can find the one sent again when a hold ends. Hence 35 s)
    await seconds(game, 35);
    assert.ok(game.time - d.activities.at(-1).time >= 15, JSON.stringify(d.activities.map((a) => a.time)));
    const before = d.activities.length;
    game.setPlayer({ life: 2 });
    await seconds(game, 3);   // (within a look, 2 s)
    assert.equal(d.activities.length, before + 1, JSON.stringify(d.activities.map((a) => [a.time, a.json.args.activity?.state])));
    assert.equal(d.last().state, "❤️ 0.5/3 · 🕷️ 12 · 💗 2");
  },

  "the keep-alive: the same activity again every 60 s, and nothing else": async (game, assert) => {
    const d = fakeDiscord(game);
    await started(game);
    await seconds(game, 130);
    assert.deepEqual(d.activities.map((a) => Math.round(a.time / 10) * 10), [0, 60, 120]);
    assert.deepEqual(d.activities[2].json.args.activity, d.activities[0].json.args.activity);
    assert.deepEqual(d.activities.map((a) => a.json.nonce), ["1", "2", "3"]);
  },

  "no Discord: one sweep every 15 s of discord-ipc-0 to 9 and Flatpak's and Snap's, nothing else": async (game, assert) => {
    await started(game);
    await game.frames(60);   // (a sweep: one attempt after another)
    const first = game.ipc.attempts.map((a) => a.endpoint);
    assert.equal(first.length, 31, JSON.stringify(first));   // (30 of $XDG_RUNTIME_DIR's, and the pipe once: not on Linux)
    assert.equal(first[0], FIRST);
    assert.equal(first[1], "unix:$XDG_RUNTIME_DIR/app/com.discordapp.Discord/discord-ipc-0");
    assert.equal(first[2], "unix:$XDG_RUNTIME_DIR/snap.discord/discord-ipc-0");
    assert.equal(first[29], "unix:$XDG_RUNTIME_DIR/snap.discord/discord-ipc-9");
    assert.equal(first[30], "pipe:discord-ipc-0");
    assert.ok(!first.some((e) => e.includes("$TMPDIR") || e.includes("/tmp/")), "only the first base that is set");
    await seconds(game, 12);
    assert.equal(game.ipc.attempts.length, 31, "nothing between sweeps");
    await seconds(game, 5);
    await game.frames(60);
    assert.equal(game.ipc.attempts.length, 61, "the next sweep, 15 s on, without the pipe");
    assert.ok(game.logs.filter((l) => l.text.startsWith("Discord: no Discord client")).length === 1, "said once");
  },

  "Flatpak's Discord, on discord-ipc-1, is found": async (game, assert) => {
    const d = fakeDiscord(game, "unix:$XDG_RUNTIME_DIR/app/com.discordapp.Discord/discord-ipc-1");
    await started(game, 20);
    assert.equal(d.handshakes.length, 1);
    assert.equal(d.activities.length, 1);
  },

  "$XDG_RUNTIME_DIR not set: $TMPDIR's, as discord_rpc.c chose": async (game, assert) => {
    game.ipc.unset("$XDG_RUNTIME_DIR");
    const d = fakeDiscord(game, "unix:$TMPDIR/snap.discord/discord-ipc-0");
    await started(game, 20);
    assert.equal(d.activities.length, 1);
  },

  "neither set: /tmp's": async (game, assert) => {
    game.ipc.unset("$XDG_RUNTIME_DIR").unset("$TMPDIR");
    const d = fakeDiscord(game, "unix:/tmp/discord-ipc-2");
    await started(game, 40);
    assert.equal(d.activities.length, 1);
  },

  "on Windows: Discord's pipe": async (game, assert) => {
    game.ipc.platform = "windows";
    const d = fakeDiscord(game, "pipe:discord-ipc-0");
    await started(game, 20);
    assert.equal(d.activities.length, 1);
  },

  "an endpoint that does not answer the handshake within 2 s is left for the next": async (game, assert) => {
    const mute = fakeDiscord(game, FIRST, { ready: false });
    const d = fakeDiscord(game, "unix:$XDG_RUNTIME_DIR/discord-ipc-1");
    await started(game);
    await seconds(game, 3);
    await game.frames(20);
    assert.equal(mute.handshakes.length, 1);
    assert.equal(mute.activities.length, 0);
    assert.equal(d.activities.length, 1);
  },

  "Discord restarting: the connection ends, the mod tries again 15 s on and says it all again": async (game, assert) => {
    const d = fakeDiscord(game);
    await started(game);
    game.enterMap("CopperFord_Child", { age: "child" }).setPlayer(PLAYER);
    await seconds(game, 20);
    d.stop();   // (Discord quits)
    await seconds(game, 5);
    const again = fakeDiscord(game);
    await seconds(game, 9);
    assert.equal(again.handshakes.length, 0, "no try before the 15 s are up");
    await seconds(game, 3);
    await game.frames(5);
    assert.equal(again.handshakes.length, 1);
    assert.equal(again.activities.length, 1);
    assert.equal(again.last().details, "Copper Ford - Child");
    assert.ok(game.logs.some((l) => l.text.startsWith("Discord: Discord closed the connection")));
  },

  "a Ping is answered with a Pong of its own payload; a Close ends it": async (game, assert) => {
    const d = fakeDiscord(game);
    await started(game);
    d.conns[0].send(frame(3, "{\"ping\":7}"));
    await game.frames(2);
    assert.deepEqual(d.pongs, ["{\"ping\":7}"]);
    d.conns[0].send(frame(2, "{\"code\":1000}"));
    await game.frames(2);
    assert.ok(d.conns[0].closed, "the mod closed it");
    await seconds(game, 16);
    await game.frames(5);
    assert.equal(d.handshakes.length, 2, "and connected again 15 s on");
  },

  "Hero gone (the title): the place for 90 s more, then the version, as the engine's": async (game, assert) => {
    const d = fakeDiscord(game);
    await started(game);
    game.enterMap("WindyRidge_Child", { age: "child" }).setPlayer(PLAYER);
    await seconds(game, 16);
    assert.equal(d.last().details, "Windy Ridge - Child");
    game.toTitle();
    await seconds(game, 70);
    assert.equal(d.last().details, "Windy Ridge - Child");
    await seconds(game, 40);
    assert.equal(d.last().details, "v3.0.0 RC7");
    assert.equal(d.last().state, undefined);
  },

  // ---- its settings ----

  "one switch: the Mods tab's (profile.json); off, it does not run and tries no connection; on, it connects": async (game, assert) => {
    assert.equal(game.manifest.settings.some((s) => s.id === "enabled"), false, "no setting of its own for it");
    const d = fakeDiscord(game);
    game.switches["system/discord"] = false;
    await started(game);
    await seconds(game, 40);
    assert.equal(game.turnedOff, true);
    assert.equal(game.ipc.attempts.length, 0);
    await game.turnOn();
    await game.frames(3);
    assert.equal(d.activities.length, 1);
    await game.turnOff();
    await game.frames(2);
    assert.ok(d.conns[0].closed, "off again: the connection closed");
    assert.equal(game.switches["system/discord"], false);
  },

  "an old discord_status=0 line is not read: the switch is profile.json's alone": async (game, assert) => {
    game.optionsFile.discord_status = "0";
    const d = fakeDiscord(game);
    await started(game);
    assert.equal(game.turnedOff, false);
    assert.equal("system/discord" in game.switches, false, "no entry written");
    assert.equal(d.handshakes.length, 1);
  },

  // ---- other mods: setActivity and clearActivity ----

  "a slot: one request checked, Discord's rules applied; the winner the highest priority, the latest on a tie": async (game, assert) => {
    const s = slotOf("a/b", { details: "é".repeat(100), state: "x", smallImage: "fish", smallText: "Fishing" }, 1);
    assert.equal(utf8(s.details).length, 128);
    assert.equal(s.state, "", "under 2 bytes: left out");
    assert.equal(s.priority, 50);
    assert.equal(s.startTimestamp, null);
    assert.equal(slotOf("a/b", { details: "x", smallText: "only with a picture" }, 2).smallText, "");
    for (const bad of [null, [], "x", { largeImage: "x" }, { details: 3 }, { priority: 101 }, { priority: 1.5 },
      { smallImage: "not one!" }, { smallImage: "https://example.org/a.png" }, { smallImage: "http://example.org/a.png" },
      { startTimestamp: 5 }, { startTimestamp: 1.5e9 + 0.5 }])
      assert.equal(typeof slotOf("a/b", bad, 3), "string", JSON.stringify(bad));
    const at = (mod, priority, seq) => ({ mod, priority, seq });
    assert.equal(winner([at("a", 20, 1), at("b", 80, 2), at("c", 80, 3), at("d", 10, 4)]).mod, "c");
    assert.equal(winner([at("a", 80, 5), at("b", 80, 2)]).mod, "a");
    assert.equal(winner([]), null);
  },

  "another mod sets the status: its lines and small picture over Claysong's picture; it is told it shows": async (game, assert) => {
    const d = fakeDiscord(game);
    const ask = callers(game, "a");
    await started(game);
    await seconds(game, 16);
    ask(A, "set", { details: "Fishing: 12 caught", state: "GreatLake", smallImage: "fish", smallText: "Fishing" });
    await game.frames(2);
    assert.deepEqual(answers(game, A), ['answer {"shown":true}']);
    await seconds(game, 2);
    assert.deepEqual(d.last(), { details: "Fishing: 12 caught", state: "GreatLake", timestamps: { start: 1700000000 },
      assets: { large_image: "claysong", large_text: "Claysong v3.0.0 RC7", small_image: "fish", small_text: "Fishing" } });
    assert.ok(game.logs.some((l) => l.text === `Discord: the status is ${A}'s now (priority 50)`), "the log says who");
  },

  "priority: the highest shows, the latest on a tie; the others are told lower-priority": async (game, assert) => {
    const d = fakeDiscord(game);
    const ask = callers(game, "a", "b");
    await started(game);
    ask(A, "set", { details: "A high", priority: 80 });
    await game.frames(1);
    ask(B, "set", { details: "B low", priority: 20 });
    await game.frames(1);
    assert.deepEqual(answers(game, A), ['answer {"shown":true}']);
    assert.deepEqual(answers(game, B), ['answer {"shown":false,"reason":"lower-priority"}']);
    await seconds(game, 16);
    assert.equal(d.last().details, "A high");
    ask(B, "set", { details: "B as high", priority: 80 });   // (a tie: the latest set)
    await game.frames(1);
    assert.equal(answers(game, B)[1], 'answer {"shown":true}');
    await seconds(game, 16);
    assert.equal(d.last().details, "B as high");
  },

  "clearActivity: the next slot shows, then Claysong's own again": async (game, assert) => {
    const d = fakeDiscord(game);
    const ask = callers(game, "a", "b");
    await started(game);
    ask(A, "set", { details: "Mod A", priority: 80 });
    ask(B, "set", { details: "Mod B", priority: 20 });
    await seconds(game, 16);
    assert.equal(d.last().details, "Mod A");
    ask(A, "clear");
    await seconds(game, 16);
    assert.equal(d.last().details, "Mod B");
    assert.equal(answers(game, A)[1], 'answer {"shown":false}');
    ask(B, "clear");
    await seconds(game, 16);
    assert.equal(d.last().details, "v3.0.0 RC7");
    assert.equal(d.last().assets.small_image, undefined);
    assert.ok(game.logs.some((l) => l.text === "Discord: the status is its own again"));
  },

  "a mod that stops: its slot goes, and Claysong's own status shows again": async (game, assert) => {
    const d = fakeDiscord(game);
    const ask = callers(game, "a");
    await started(game);
    ask(A, "set", { details: "Speedrun: Forest 12:34" });
    await seconds(game, 16);
    assert.equal(d.last().details, "Speedrun: Forest 12:34");
    game.mod(A).stop();
    await seconds(game, 16);   // (a look every 2 s finds it stopped; the change waits for the 15 s since the last send)
    assert.equal(d.last().details, "v3.0.0 RC7");
  },

  "Discord not running: the slot is kept and shown when Discord comes; the answer says discord-not-running": async (game, assert) => {
    const ask = callers(game, "a");
    await started(game);
    ask(A, "set", { details: "Fishing: 3 caught" });
    await game.frames(2);
    assert.deepEqual(answers(game, A), ['answer {"shown":false,"reason":"discord-not-running"}']);
    const d = fakeDiscord(game);
    // (the sweep under way tries one endpoint a frame, then the next sweep is 15 s on: Discord is found within one
    //  sweep's endpoints and RETRY_S, whatever the frames' length)
    for (let s = 0; s < 60 && !d.last(); s++)
      await seconds(game, 1);
    assert.equal(d.last()?.details, "Fishing: 3 caught");
  },

  "the player's Let mods set my Discord status off: no mod's status shows (disabled-by-player); on again, it does": async (game, assert) => {
    const d = fakeDiscord(game);
    const ask = callers(game, "a");
    game.setSetting("modsMaySet", false);
    await started(game);
    ask(A, "set", { details: "Fishing" });
    await seconds(game, 16);
    assert.deepEqual(answers(game, A), ['answer {"shown":false,"reason":"disabled-by-player"}']);
    assert.equal(d.last().details, "v3.0.0 RC7");
    game.setSetting("modsMaySet", true);
    await seconds(game, 3);
    assert.equal(d.last().details, "Fishing");
  },

  "no application id: the status is off, and a mod is told so": async (game, assert) => {
    const ask = callers(game, "a");
    game.setSetting("appId", "abc");
    await started(game);
    ask(A, "set", { details: "Fishing" });
    await game.frames(2);
    assert.deepEqual(answers(game, A), ['answer {"shown":false,"reason":"off"}']);
  },

  "a mod calls at most 10 times in 10 s (LimitError), then again; a wrong request is ArgumentError": async (game, assert) => {
    fakeDiscord(game);
    const ask = callers(game, "a", "b");
    await started(game);
    for (let i = 0; i < 11; i++)
      ask(A, "set", { details: `try ${i}` });
    ask(B, "set", { details: "B's own count" });
    await game.frames(2);
    const got = answers(game, A);
    assert.equal(got.length, 11);
    assert.equal(got.filter((t) => t.startsWith("answer ")).length, 10);
    assert.deepEqual(got.filter((t) => t.startsWith("error ")), ["error LimitError"]);
    assert.equal(answers(game, B).length, 1, "another mod's calls are its own");
    await seconds(game, 11);
    ask(A, "set", { details: "later" });
    ask(B, "set", { largeImage: "mine" });   // (the large picture stays the player's)
    await game.frames(2);
    assert.equal(answers(game, A).length, 12);
    assert.ok(answers(game, A)[11].startsWith("answer "), answers(game, A)[11]);
    assert.equal(answers(game, B)[1], "error ArgumentError");
  },

  "Discord's rate stays one queue: two mods changing it every second send one in 15 s at most": async (game, assert) => {
    const d = fakeDiscord(game);
    const ask = callers(game, "a", "b");
    await started(game);
    for (let s = 0; s < 60; s++) {
      ask(s % 2 ? A : B, "set", { details: `change ${s}`, priority: 50 });
      await seconds(game, 1);
    }
    const times = d.activities.map((a) => a.time);
    assert.ok(times.length >= 4 && times.length <= 5, JSON.stringify(times));
    for (let i = 1; i < times.length; i++)
      assert.ok(times[i] - times[i - 1] >= 15 - EPS, JSON.stringify(times));
  },

  "a mod's own lines may count from its own time: startTimestamp, and its lines cut to Discord's 128 bytes": async (game, assert) => {
    const d = fakeDiscord(game);
    const ask = callers(game, "a");
    await started(game);
    await seconds(game, 16);
    ask(A, "set", { details: "é".repeat(100), state: "x", startTimestamp: 1712000000 });
    await seconds(game, 2);
    assert.equal(utf8(d.last().details).length, 128);
    assert.equal(d.last().state, undefined);
    assert.deepEqual(d.last().timestamps, { start: 1712000000 });
  },

  "a mod calling never holds ipc: the export runs as system/discord, its caller has its own permissions": async (game, assert) => {
    fakeDiscord(game);
    const ask = callers(game, "a");
    await started(game);
    ask(A, "set", { details: "x" });
    ask(A, "ipc");
    await game.frames(2);
    assert.deepEqual(answers(game, A).sort(), ['answer {"shown":true}', "error PermissionError ipc"]);
    assert.equal(game.mod(A).granted.has("ipc"), false);
  },

  "by default the player has not let mods set the status: a mod is told disabled-by-player, Claysong's own shows": async (game, assert) => {
    const d = fakeDiscord(game);
    game.addMod("test/callers/a");
    const driver = game.fakeMod("test/driver", {});
    await started(game);
    driver.emit("do", { to: A, op: "set", activity: { details: "Fishing" } });
    await seconds(game, 16);
    assert.deepEqual(answers(game, A), ['answer {"shown":false,"reason":"disabled-by-player"}']);
    assert.equal(d.last().details, "v3.0.0 RC7");
  },

  "setting the status needs discord.status, the caller's own: without it, PermissionError and nothing set": async (game, assert) => {
    const d = fakeDiscord(game);
    const ask = callers(game, "noperm");
    await started(game);
    ask(NOPERM, "set", { details: "Phishing url here" });
    ask(NOPERM, "clear");
    await seconds(game, 16);
    assert.deepEqual(answers(game, NOPERM), ["error PermissionError discord.status", "error PermissionError discord.status"]);
    assert.equal(d.last().details, "v3.0.0 RC7");
  },

  "a mod with raw game data never sets the status (spec 12.5: what Discord shows leaves the PC)": async (game, assert) => {
    const d = fakeDiscord(game);
    const ask = callers(game, "raw");
    await started(game);
    ask(RAW, "set", { details: "data" });
    await seconds(game, 16);
    assert.deepEqual(answers(game, RAW), ["error ModCallError refused"]);
    assert.equal(d.last().details, "v3.0.0 RC7");
  },

  "switched off: a mod that needs it does not load; one that names it optional loads, its calls refused": async (game, assert) => {
    game.switches["system/discord"] = false;
    const ask = callers(game, "a", "opt");
    await started(game);
    assert.equal(game.mod(A).notLoaded, "dependency-disabled: system/discord");
    assert.equal(game.mod(A).logs.length, 0);
    ask("test/caller-opt", "set", { details: "x" });
    await game.frames(2);
    assert.deepEqual(answers(game, "test/caller-opt"), ["error ModCallError not-running"]);
  },

  "a picture's url is not used (an art asset's key only)": async (game, assert) => {
    const d = fakeDiscord(game);
    await started(game);
    game.setSetting("text", "{map}{break}{rupees} rupees");
    game.setSetting("image", "https://example.org/a.png");
    game.setSetting("imageText", "");
    game.enterMap("CopperFord_Child", { age: "child" }).setPlayer(PLAYER);
    await seconds(game, 16);
    assert.deepEqual(d.last(), { details: "CopperFord_Child", state: "120 rupees", timestamps: { start: 1700000000 },
      assets: { large_image: "claysong" } });
  },

  "a text changed in the Mods tab is sent (within 15 s of the last)": async (game, assert) => {
    const d = fakeDiscord(game);
    await started(game);
    await seconds(game, 20);
    game.setSetting("text", "Somewhere{break}{version}");
    await game.frames(3);
    assert.equal(d.last().details, "Somewhere");
    assert.equal(d.last().state, "v3.0.0");
  },

  "another application id: connected again with it; not digits: the status stays off": async (game, assert) => {
    const d = fakeDiscord(game);
    await started(game);
    game.setSetting("appId", "123");
    await seconds(game, 16);
    await game.frames(3);
    assert.equal(d.handshakes[d.handshakes.length - 1].json.client_id, "123");
    game.setSetting("appId", "abc");
    await seconds(game, 40);
    assert.equal(d.handshakes.length, 2);
    assert.ok(game.logs.some((l) => l.text.startsWith("Discord: no application id")));
  },
};
