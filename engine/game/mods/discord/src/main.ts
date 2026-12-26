// The Discord status: Claysong's built-in mod that says what the player is doing in their Discord status ("Playing
// Claysong", the time played, and under it the place Hero is and his age over his hearts; the version on the title).
// A system mod (docs/modding/system-mods.md#the-discord-status), and the whole of it: the engine has no Discord code.
// It talks to the Discord client on this PC itself, over claysong/ipc (Discord's local socket, or its pipe on Windows,
// which the builder opens when the game is confined), in Discord's own protocol (discord.ts).
//
// It starts in every game ("always"), so what it does while Discord is not running is kept to a timer: every 15 s it
// tries Discord's endpoints once, and nothing else; no look at the game. Once a Discord client answers the handshake it
// looks every 2 s and at each map loaded (status.ts says what; the place's name is the player's game's own, read once a
// map with content.read.mapName in the game's language, the map's own name until it is known or when it has none), and
// sends a change at once, but never sooner than 15 s after the last send (then when those 15 s are up), and the last
// one again every 60 s (the keep-alive). Its texts are its settings (mod.toml). Its switch is its switch in the Mods
// tab, the one every mod has (profile.json); the engine's old discord_*= lines of longshot_options.ini are not read.
//
// Other mods set the status through its exports, setActivity and clearActivity (mods.ts: a slot each, the highest
// priority shows), while the player's setting modsMaySet lets them (off until the player turns it on), and only a caller
// that holds discord.status, the player's yes at its prompt (guard: the host checks the caller's grant). A call runs
// here, with this mod's permissions: the caller never holds ipc for it. What a caller sets shows on the player's Discord
// profile, so its pictures are an art asset's key, never a url Discord would fetch (discord.ts imageOk), and a mod with
// raw game data is refused before its call runs (spec 12.5: this mod holds ipc, a way off the PC).
import { ArgumentError, ContextError, LimitError, version } from "claysong";
import type { Age } from "claysong";
import { read } from "claysong/content";
import game from "claysong/game";
import ipc from "claysong/ipc";
import type { Connection } from "claysong/ipc";
import log from "claysong/log";
import { caller, guard, running } from "claysong/mods";
import player from "claysong/player";
import settings from "claysong/settings";
import { after, every, gameStarted } from "claysong/time";
import { Frames, OP_CLOSE, OP_FRAME, OP_HANDSHAKE, OP_PING, OP_PONG, appIdOk, frame, handshake, imageOk,
  setActivity as setActivityJson } from "./discord.ts";
import { CALL_WINDOW_S, CALLS_PER_WINDOW, slotOf, winner } from "./mods.ts";
import type { Reason, Slot } from "./mods.ts";
import { activity, IN_MAP_MS } from "./status.ts";
import type { Activity } from "./status.ts";

/** Seconds between sweeps of Discord's endpoints while none answers, and the least between two activities sent */
const RETRY_S = 15;
/** Seconds between two sends of the same activity: the keep-alive */
const KEEP_ALIVE_S = 60;
/** Seconds a handshake waits for Discord's Ready */
const HANDSHAKE_S = 2;
const LOOK_EVERY = 2;   // seconds between looks at the game, as the engine's own status looked

// Where Discord's IPC is, in the order discord_rpc.c tried them: the first of $XDG_RUNTIME_DIR, $TMPDIR and /tmp that
// is set (Flatpak's and Snap's one folder down), then Windows' pipe
const UNIX_BASES = ["$XDG_RUNTIME_DIR", "$TMPDIR", "/tmp"];
const SUBS = ["", "app/com.discordapp.Discord/", "snap.discord/"];
/** The endpoints of one base ("pipe": Windows'), discord-ipc-0 to 9 */
function endpoints(base: string): string[] {
  const out: string[] = [];
  for (let i = 0; i < 10; i++) {
    if (base === "pipe") out.push(`pipe:discord-ipc-${i}`);
    else for (const sub of SUBS) out.push(`unix:${base}/${sub}discord-ipc-${i}`);
  }
  return out;
}

interface Stats {
  readonly life: number | null;
  readonly maxLife: number | null;
  readonly rupees: number | null;
  readonly skulltulas: number | null;
  readonly heartPieces: number | null;
}
type Off = { off(): void };

// ---- what the game is doing (looked at only while Discord is connected) ----

let clock = 0;                      // ms the mod has counted while connected (its looks, as the engine's status counted)
let map: string | null = null;      // the map Hero was last in, and his age there
let age: Age | null = null;
// The maps' place names as the player's game names them (read.mapName), each read once: a name, or null when it has none
const places = new Map<string, string | null>();
const PLACES_MAX = 512;              // (a map past them is read again each time it is entered: there are some 150)
let asking: string | null = null;    // the map whose name is being read
let saidNoPlace = false;
let seenAt: number | null = null;   // when player.state() last had Hero
let stats: Stats = { life: null, maxLife: null, rupees: null, skulltulas: null, heartPieces: null };
let own: Activity | null = null;       // the status's own activity at the last look
let current: Activity | null = null;   // what is sent: its own, or another mod's slot over it

// ---- other mods' slots (setActivity, clearActivity) ----

const slots = new Map<string, Slot>();
let seq = 0;
const calls = new Map<string, number>();   // calls each mod made in its own window
let shownBy: string | null = null;         // the mod whose slot was last made the status, for the log

/** The slot that shows now, or null: none, or the player keeps the status to itself. A stopped mod's slot goes */
function shownSlot(): Slot | null {
  for (const id of [...slots.keys()])
    if (!running(id)) slots.delete(id);
  return settings.get("modsMaySet") ? winner(slots.values()) : null;
}

/** current made again from the status's own and the slot that shows, said in the log when the mod showing it changes */
function compose(): void {
  const s = shownSlot();
  if ((s?.mod ?? null) !== shownBy) {
    shownBy = s?.mod ?? null;
    log.info(s ? `Discord: the status is ${s.mod}'s now (priority ${s.priority})` : "Discord: the status is its own again");
  }
  if (!own || !s) {
    current = own;
    return;
  }
  current = { ...own, details: s.details, state: s.state, smallImage: s.smallImage, smallText: s.smallText,
    startTimestamp: s.startTimestamp ?? own.startTimestamp };
}

/** A call counted against its mod's CALLS_PER_WINDOW (LimitError past it); the mod's own window starts at its first call */
function count(mod: string): void {
  const n = calls.get(mod) ?? 0;
  if (n >= CALLS_PER_WINDOW)
    throw new LimitError(`system/discord: ${mod} called it ${CALLS_PER_WINDOW} times in ${CALL_WINDOW_S} s, the most a mod `
      + "may (Discord shows a change every 15 s at most)");
  calls.set(mod, n + 1);
  if (n === 0)
    after(CALL_WINDOW_S, () => calls.delete(mod));
}

/** Why mod's slot is not what Discord shows (or will at the next send), or null when it is */
function reasonFor(mod: string): Reason | null {
  if (!settings.get("modsMaySet")) return "disabled-by-player";
  if (!appIdOk(settings.get("appId"))) return "off";
  if (!conn) return "discord-not-running";
  return shownSlot()?.mod === mod ? null : "lower-priority";
}

/** The caller of an export, or ContextError when the mod calls its own */
function callerOf(what: string): string {
  const mod = caller();
  if (mod === null) throw new ContextError(`system/discord ${what}: for other mods to call (it is keyed by the caller)`);
  return mod;
}

/** A change of the slots: the status made again and offered to Discord, while connected */
function changed(): void {
  compose();
  if (conn) offer();
}

/**
 * Sets the calling mod's Discord status: its two lines (details over state), a small picture with its text, and the
 * time it counts from. One status a mod: a call replaces the last. Of the mods that set one, the highest priority
 * (0 to 100, 50 when not given) shows, the latest set on a tie; with none, Claysong's own status (the place and the
 * hearts). A line is cut to Discord's 128 bytes and left out under 2. The small picture is an art asset's key of the
 * application, never a url. The large picture and its text and the application stay the player's. Needs the caller's
 * discord.status (PermissionError without it), and shows only while the player lets mods set the status. At most 10
 * calls in 10 s a mod (LimitError past that); Discord shows a change every 15 s at most. The answer says whether this
 * status is the one shown, and why not.
 */
export function setActivity(activity: { details?: string; state?: string; smallImage?: string; smallText?: string;
  startTimestamp?: number; priority?: number }): { shown: boolean;
  reason?: "discord-not-running" | "off" | "lower-priority" | "disabled-by-player" } {
  return guardedSet(activity);
}
/** (the caller's discord.status checked by the host: PermissionError to a caller without it) */
const guardedSet = guard("discord.status", (activity: unknown): { shown: boolean; reason?: Reason } => {
  const mod = callerOf("setActivity");
  const slot = slotOf(mod, activity, ++seq);
  if (typeof slot === "string") throw new ArgumentError(slot);
  count(mod);
  slots.set(mod, slot);
  changed();
  const why = reasonFor(mod);
  return why ? { shown: false, reason: why } : { shown: true };
});

/** Clears the calling mod's Discord status: the next slot, or Claysong's own status, shows. Counted as setActivity is */
export function clearActivity(): { shown: boolean;
  reason?: "discord-not-running" | "off" | "lower-priority" | "disabled-by-player" } {
  return guardedClear();
}
const guardedClear = guard("discord.status", (): { shown: boolean } => {
  const mod = callerOf("clearActivity");
  count(mod);
  if (slots.delete(mod)) changed();
  return { shown: false };
});

/** The place name of a map, if it is known; else null, and its read asked for (one at a time): a look follows its answer */
function placeOf(m: string | null): string | null {
  if (m === null) return null;
  if (places.has(m)) return places.get(m) ?? null;
  if (asking === null) {
    asking = m;
    const done = (name: string | null): void => {
      if (places.size >= PLACES_MAX) places.clear();
      places.set(m, name);
      asking = null;
      if (conn) look(), offer();   // (its place shown, or the map entered since asked for)
    };
    const failed = (e: unknown): void => {
      if (!saidNoPlace) log.warn(`Discord: the game's place names cannot be read (${String(e)}): the maps' own names show`);
      saidNoPlace = true;
      done(null);
    };
    try {
      read.mapName(m).then(done, failed);
    } catch (e) {   // (a name the call refuses at once, one no map of the game's has: its own name shows)
      if (e instanceof ArgumentError) done(null);
      else failed(e);
    }
  }
  return null;
}

function look(): void {
  const s = game.state();
  if (s.map) map = s.map, age = s.age;
  const p = player.state();
  if (p) {
    seenAt = clock;
    stats = { life: p.life, maxLife: p.maxLife, rupees: p.rupees, skulltulas: p.skulltulas, heartPieces: p.heartPieces };
  }
  const inMap = map !== null && seenAt !== null && clock - seenAt < IN_MAP_MS;
  const image = settings.get("image");
  if (typeof image === "string" && image !== "" && !imageOk(image) && image !== saidImage) {
    // (a url from an older discord_image=: Discord would fetch it off the PC itself, so only an art key is sent)
    log.warn(`Discord: the picture "${image.slice(0, 80)}" is not one of the application's art keys (1 to 32 letters, ` +
      `digits, _ and -; a url is no longer sent): "claysong" shows`);
    saidImage = image;
  }
  own = activity({ map, place: placeOf(map), inMap, age, ...stats, version: version.claysong,
    options: { text: settings.get("text"), image: settings.get("image"), imageText: settings.get("imageText"),
      gameStarted: gameStarted() } });
  compose();
}

// ---- the connection ----

let conn: Connection | null = null;
let frames = new Frames();
let nonce = 0;
let sent = "";                     // the activity last sent, as JSON
let holding = false;               // a send went less than 15 s ago: a change waits for hold
let hold: Off | null = null, keepAlive: Off | null = null;
let pending: Off[] = [];           // what runs only while connected
let sweepTimer: Off | null = null;
let sweeping = false;
const unavailable = new Set<string>();   // bases this system does not have (a variable unset; pipe: on Linux)
let unixBase: string | null = null;      // the first unix base set here (as discord_rpc.c, the only one tried after)
let saidNoClient = false, saidRefused = false, saidSet = false, saidNoApp = false;
let saidImage: string | null = null;   // the picture setting last said to be no art key

function stopPending(): void {
  for (const p of pending.splice(0)) p.off();
  hold?.off(), keepAlive?.off();
  hold = keepAlive = null, holding = false;
}

function appId(): string | null {
  const id = settings.get("appId");
  if (appIdOk(id)) return id;
  if (!saidNoApp) log.warn(`Discord: no application id (the setting is "${id}", not 1 to 20 digits): the status stays off`);
  saidNoApp = true;
  return null;
}

/** The next sweep, RETRY_S on (none while one is under way) */
function schedule(): void {
  if (sweepTimer || sweeping || conn) return;
  sweepTimer = after(RETRY_S, () => {
    sweepTimer = null;
    sweep();
  });
}

/** Disconnected: nothing runs but the next sweep */
function disconnected(why: string): void {
  if (conn) conn.close();
  conn = null, frames = new Frames();
  stopPending();
  log.info(`Discord: ${why}; connecting again`);
  schedule();
}

/** The endpoints of a sweep, in order */
function candidates(): string[] {
  const out: string[] = [];
  for (const b of unixBase ? [unixBase] : UNIX_BASES.filter((x) => !unavailable.has(x))) out.push(...endpoints(b));
  if (!unavailable.has("pipe")) out.push(...endpoints("pipe"));
  return out;
}

const baseOf = (endpoint: string): string =>
  endpoint.startsWith("pipe:") ? "pipe" : UNIX_BASES.find((b) => endpoint.startsWith(`unix:${b}/`)) ?? "";

/** Tries Discord's endpoints one after another until one answers the handshake with a frame (Ready) */
function sweep(): void {
  if (conn || sweeping) return;
  const id = appId();
  if (!id) return;
  sweeping = true;
  const list = candidates();
  let at = 0;
  const next = (): void => {
    while (at < list.length) {   // (a base found missing, or another unix base chosen, since the list was made)
      const b = baseOf(list[at]);
      if (!unavailable.has(b) && (b === "pipe" || unixBase === null || b === unixBase)) break;
      at++;
    }
    if (at >= list.length) {
      sweeping = false;
      if (!saidNoClient) log.info(`Discord: no Discord client is running; trying again every ${RETRY_S} s`);
      saidNoClient = true;
      schedule();
      return;
    }
    const endpoint = list[at++];
    const base = baseOf(endpoint);
    let c: Connection;
    try {
      c = ipc.connect(endpoint);
    } catch (e) {   // (LimitError: too many attempts; this sweep ends, the next is 15 s on)
      log.warn(`Discord: ${String(e)}`);
      sweeping = false;
      schedule();
      return;
    }
    let done = false;
    const give_up = (): void => {
      if (done) return;
      done = true;
      wait.off();
      c.close();
      next();
    };
    const wait = after(HANDSHAKE_S, give_up);   // (no Ready within 2 s: not Discord, or not answering)
    c.closed.on((e) => {
      if (done) return;
      done = true;
      wait.off();
      if (e.error === "unavailable") unavailable.add(base);   // (not on this system: none of its endpoints again)
      else if (base !== "pipe" && unixBase === null) unixBase = base;
      next();
    });
    const f = new Frames();
    c.data.on((bytes) => {
      if (done) return;
      const got = f.push(bytes);
      if (got === null) return give_up();
      for (const fr of got) {
        if (fr.op === OP_PING) {
          c.send(frame(OP_PONG, fr.json));
          continue;
        }
        if (fr.op !== OP_FRAME) return give_up();   // (a Close: not this one)
        done = true;
        wait.off();
        if (base !== "pipe") unixBase = base;
        sweeping = false;
        connected(c, id);
        return;
      }
    });
    c.send(frame(OP_HANDSHAKE, handshake(id)));
  };
  next();
}

function connected(c: Connection, id: string): void {
  conn = c, frames = new Frames();
  saidNoClient = false;
  log.info(`Discord: connected (application ${id})`);
  sent = "", holding = false;
  clock = 0, seenAt = null;
  c.closed.on((e) => {
    if (conn !== c) return;
    conn = null;
    disconnected(e.error ? `the connection broke (${e.reason})` : "Discord closed the connection");
  });
  c.data.on((bytes) => answer(c, bytes));
  const lookAndOffer = (): void => {
    look();
    offer();
  };
  pending.push(every(LOOK_EVERY, () => {
    clock += LOOK_EVERY * 1000;
    lookAndOffer();
  }), game.mapLoaded.on(lookAndOffer));
  lookAndOffer();
}

/** What Discord says: a Ping answered, a Close ends it, the first answer and an ERROR said once in the log */
function answer(c: Connection, bytes: Uint8Array): void {
  if (conn !== c) return;
  const got = frames.push(bytes);
  if (got === null) return disconnected("Discord sent a frame too big to read");
  for (const fr of got) {
    if (fr.op === OP_PING) c.send(frame(OP_PONG, fr.json));
    else if (fr.op === OP_CLOSE) return disconnected("Discord closed the connection");
    else if (fr.op === OP_FRAME && fr.json.includes('"evt":"ERROR"')) {
      if (!saidRefused) log.warn(`Discord: the status was refused: ${fr.json.slice(0, 300)}`);
      saidRefused = true;
    } else if (fr.op === OP_FRAME && !saidSet) {
      saidSet = true;
      log.info("Discord: status set");
    }
  }
}

/** The activity now, to Discord when it changed and the last send was 15 s ago or more (else when those 15 s are
 *  up), and the last one again 60 s after each send (the keep-alive). A send that fails ends the connection */
function offer(): void {
  if (!conn || !current) return;
  if (JSON.stringify(current) !== sent && !holding) send();
}

function send(): void {
  if (!conn || !current) return;
  const json = JSON.stringify(current);
  if (!conn.send(frame(OP_FRAME, setActivityJson(current, ++nonce, ipc.pid)))) return disconnected("the connection broke");
  if (json !== sent) log.info(`Discord: the status: ${current.details || "-"} / ${current.state || "-"}`);
  sent = json;
  holding = true;
  hold?.off();
  keepAlive?.off();
  hold = after(RETRY_S, () => {   // (15 s since this send: a change kept back goes now)
    hold = null;
    holding = false;
    offer();
  });
  keepAlive = after(KEEP_ALIVE_S, () => {
    keepAlive = null;
    send();
  });
}

// ---- the texts, and whether other mods may set the status ----

settings.changed.on((e) => {
  if (e.id === "modsMaySet") {
    changed();   // (another mod's slot shown, or the status's own again: sent now, or 15 s after the last send)
  } else if (e.id === "appId") {
    saidNoApp = false;
    if (conn) disconnected("another application id");
    else if (!sweeping && !sweepTimer) sweep();
  } else if (conn) {
    look();   // (a text or the picture changed: sent now, or 15 s after the last send)
    offer();
  }
});

sweep();
