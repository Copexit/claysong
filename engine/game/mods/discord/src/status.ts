// What the Discord status says (system/discord, docs/modding/system-mods.md#the-discord-status): the player's template
// filled in with the place Hero is, his age, his hearts and the version. Plain functions of their inputs, no API: main.ts
// gathers the inputs from the game, and discord.ts makes Discord's frame of the result. The place is the
// player's game's own name, which main.ts reads; test/golden.json holds the expected lines for a table of states.
//
// The texts are the player's, the mod's settings (mod.toml):
//   text       the two lines, a template (DEFAULT_TEXT): in a map "Some Place - Adult" over
//              "❤️ 2.75/3 · 🕷️ 12 · 💗 2"; with no location (the title screen) the version, "v3.0.0 RC7"
//   image      the large picture: an art asset's key of the Discord application (a URL is not taken: "claysong")
//   imageText  the picture's hover text, a template (DEFAULT_IMAGE_TEXT)
// A template's parts:
//   {location}  the place Hero is, as the player's game names it in the player's language (main.ts reads it with
//               content.read.mapName), else the map's own name; empty when he is not in a map (the title)
//   {age}       Child or Adult, {map} the game's own name for the map: both empty when not in a map
//   {hearts} 2.75, {max_hearts} 3, {rupees} 120, {skulltulas}, {heart_pieces}: all empty when not in a map
//   {version} v3.0.0, {build} RC7, {commit} 25-g7a029028, {release} v3.0.0-rc.7-25-g7a029028: Claysong's version
//   {break}     the end of the first line: what follows is the second, smaller one
//   {name|text} text (itself a template) when name is not empty; {!name|text} when it is; {{ and }} a brace
// An empty part takes with it the brackets around it, its extra space and a dash or a middle dot it leaves at a line's
// end. Discord takes 2 to 128 bytes a line: a shorter line is left out (discord.ts), a longer one cut at a whole letter.
//
// Everything works on UTF-8 bytes, and the limits (128 bytes a line) are bytes.

import type { Age } from "claysong";

/** The player's texts (the mod's settings; null: the default) and when this game started (time.gameStarted()) */
export interface Options {
  readonly text: string | null;
  readonly image: string | null;
  readonly imageText: string | null;
  readonly gameStarted: number;
}

/** UTF-8 bytes, one number (0 to 255) each */
type Bytes = number[];

/** A template's values by field name ("location", "hearts"...): "" or null (or left out) when not known */
export type Fields = { readonly [name: string]: string | null | undefined };

/** Claysong's version in the parts a template names */
export interface VersionParts {
  version: string;
  build: string;
  commit: string;
  release: string;
}

/** What activity() makes of the game's state now */
export interface Now {
  /** the map Hero was last in (game.state().map, the last one known), null none yet */
  readonly map: string | null;
  /** the map's place name, as the player's game names it (content.read.mapName); null not known: the map's name shows */
  readonly place: string | null;
  /** a map known and Hero seen within IN_MAP_MS (main.ts inMap) */
  readonly inMap: boolean;
  readonly age: Age | null;
  /** quarter hearts; maxLife, rupees, skulltulas, heartPieces: null when not known */
  readonly life: number | null;
  readonly maxLife: number | null;
  readonly rupees: number | null;
  readonly skulltulas: number | null;
  readonly heartPieces: number | null;
  /** claysong.version.claysong */
  readonly version: string;
  /** the player's texts and the game's start */
  readonly options: Options;
}

/** What the status says, before Discord's rules (discord.ts discordActivity) */
export interface Activity {
  readonly details: string;
  readonly state: string;
  readonly largeImage: string;
  readonly largeText: string;
  readonly startTimestamp: number;
  /** (another mod's slot, mods.ts) the small picture and its text; never the status's own */
  readonly smallImage?: string;
  readonly smallText?: string;
}

export const DEFAULT_TEXT = "{location|{location} - {age}{break}{hearts|❤️ {hearts}/{max_hearts} · }"
  + "{skulltulas|🕷️ {skulltulas} · }{heart_pieces|💗 {heart_pieces}}}{!location|{version} {build}{!version| {commit}}}";
export const DEFAULT_IMAGE = "claysong";
export const DEFAULT_IMAGE_TEXT = "Claysong {version} {build}{!version| {commit}}";
/** How long Hero may go without an update and still be "in a map" (the pause menu, a cutscene, a load), ms */
export const IN_MAP_MS = 90000;

const BREAK = 0x1e;   // ({break} in a filled template: no setting has it, a text setting having no control character)
const FIELDS = ["location", "map", "age", "version", "build", "commit", "release", "break", "hearts", "max_hearts",
  "rupees", "skulltulas", "heart_pieces"];

// ---- UTF-8 ----

/** A string as its UTF-8 bytes (a lone surrogate as U+FFFD, as the host's conversion makes it) */
export function utf8(s: string): Bytes {
  const out: Bytes = [];
  for (let i = 0; i < s.length; i++) {
    let c = s.charCodeAt(i);
    if (c >= 0xd800 && c <= 0xdbff && i + 1 < s.length) {
      const d = s.charCodeAt(i + 1);
      if (d >= 0xdc00 && d <= 0xdfff) {
        c = 0x10000 + ((c - 0xd800) << 10) + (d - 0xdc00);
        i++;
      } else c = 0xfffd;
    } else if (c >= 0xd800 && c <= 0xdfff) c = 0xfffd;
    if (c < 0x80) out.push(c);
    else if (c < 0x800) out.push(0xc0 | c >> 6, 0x80 | (c & 63));
    else if (c < 0x10000) out.push(0xe0 | c >> 12, 0x80 | (c >> 6 & 63), 0x80 | (c & 63));
    else out.push(0xf0 | c >> 18, 0x80 | (c >> 12 & 63), 0x80 | (c >> 6 & 63), 0x80 | (c & 63));
  }
  return out;
}

/** Bytes as a string (a malformed sequence as U+FFFD: none is made here, every cut being at a whole letter) */
export function text(b: readonly number[]): string {
  let s = "";
  for (let i = 0; i < b.length;) {
    const c = b[i];
    const n = c < 0x80 ? 1 : c >= 0xf0 && c < 0xf8 ? 4 : c >= 0xe0 ? 3 : c >= 0xc0 ? 2 : 0;
    let cp = n === 1 ? c : n === 2 ? c & 31 : n === 3 ? c & 15 : c & 7;
    let ok = n > 0 && i + n <= b.length;
    for (let k = 1; ok && k < n; k++) {
      if ((b[i + k] & 0xc0) !== 0x80) ok = false;
      else cp = cp << 6 | (b[i + k] & 63);
    }
    if (!ok) {
      s += "�";
      i++;
      continue;
    }
    s += String.fromCodePoint(cp);
    i += n;
  }
  return s;
}

const isAlnum = (c: number): boolean => (c >= 48 && c <= 57) || (c >= 65 && c <= 90) || (c >= 97 && c <= 122);
const isAlpha = (c: number): boolean => (c >= 65 && c <= 90) || (c >= 97 && c <= 122);
const isDigit = (c: number): boolean => c >= 48 && c <= 57;
const isXdigit = (c: number): boolean => isDigit(c) || (c >= 65 && c <= 70) || (c >= 97 && c <= 102);
const ascii = (s: string): Bytes => [...s].map((ch) => ch.charCodeAt(0));
const same = (b: readonly number[], at: number, s: readonly number[]): boolean =>
  s.length <= b.length - at && s.every((c, k) => b[at + k] === c);

/** (a cut that does not split a UTF-8 letter: back to the start of the letter at n) */
function utf8Cut(b: readonly number[], n: number): number {
  while (n && (b[n] & 0xc0) === 0x80) n--;
  return n;
}

// ---- the template ----

/** The field called name (bytes t[a..e)): its value's bytes ([] when unknown), null when no field has that name */
function field(f: Fields, t: Bytes, a: number, e: number): Bytes | null {
  const name = text(t.slice(a, e));
  const k = FIELDS.indexOf(name);
  if (k < 0) return null;
  if (name === "break") return [BREAK];
  const v = f[name];
  return v ? utf8(v) : [];
}

/** where the "}" that closes a {name|...} whose text starts at t[i] is, or n (host/discord_activity.c closing) */
function closing(t: Bytes, i: number, n: number, depth: number): number {
  while (i < n) {
    if (t[i] === 123) {   // {
      if (i + 1 < n && t[i + 1] === 123) {
        i += 2;
        continue;
      }
      const at = i + 1 + (i + 1 < n && t[i + 1] === 33 ? 1 : 0);   // ({!name|...}: its name after the !)
      let e = at;
      while (e < n && (isAlnum(t[e]) || t[e] === 95)) e++;
      if (e > at && e < n && t[e] === 125 && at === i + 1) {
        i = e + 1;
        continue;
      }
      if (e > at && e < n && t[e] === 124) {
        const end = closing(t, e + 1, n, depth + 1);
        if (end >= n) return n;
        i = end + 1;
        continue;
      }
      i++;
      continue;
    }
    if (t[i] === 125) return i;
    i++;
  }
  return n;
}

const FILL_CAP = 1200;   // (1,199 bytes at most)

function add(buf: Bytes, s: readonly number[]): void {
  for (let k = 0; k < s.length && buf.length + 1 < FILL_CAP; k++) buf.push(s[k]);
}

/** t[0..n) filled into buf: {name} its value, {name|text} text when name's value is not empty, {{ and }} braces */
function fill(t: Bytes, from: number, n: number, f: Fields, buf: Bytes, depth: number): void {
  for (let i = from; i < n;) {
    if ((t[i] === 123 || t[i] === 125) && i + 1 < n && t[i + 1] === t[i]) {
      add(buf, [t[i]]);
      i += 2;
      continue;
    }
    if (t[i] === 123) {
      const negate = i + 1 < n && t[i + 1] === 33;
      const at = i + 1 + (negate ? 1 : 0);
      let e = at;
      while (e < n && (isAlnum(t[e]) || t[e] === 95)) e++;
      const value = e < n && (t[e] === 125 || t[e] === 124) ? field(f, t, at, e) : null;
      if (value && t[e] === 125 && !negate) {
        add(buf, value);
        i = e + 1;
        continue;
      }
      if (value && t[e] === 124) {
        const end = closing(t, e + 1, n, depth + 1);
        if (end < n) {
          if ((value.length !== 0) !== negate && depth < 8) fill(t, e + 1, end, f, buf, depth + 1);
          i = end + 1;
          continue;
        }
      }
    }
    add(buf, [t[i]]);
    i++;
  }
}

/** One line, bytes s, cleaned and cut (host/discord_activity.c tidy): its bytes */
function tidy(s: Bytes): Bytes {
  const buf: Bytes = [];
  for (let r = 0; r < s.length && buf.length + 1 < 600;) {   // ("[]", "()" and "[ ]" go, runs of spaces become one)
    const open = s[r];
    if (open === 91 || open === 40) {
      let q = r + 1;
      while (q < s.length && s[q] === 32) q++;
      if (q < s.length && s[q] === (open === 91 ? 93 : 41)) {
        r = q + 1;
        continue;
      }
    }
    if ((s[r] === 32 || s[r] === 9) && buf.length && buf[buf.length - 1] === 32) {
      r++;
      continue;
    }
    buf.push(s[r] === 9 ? 32 : s[r]);
    r++;
  }
  let a = 0, b = buf.length;
  for (let again = true; again;) {   // (outer spaces, and a dash or a middle dot an empty part left at either end)
    again = false;
    while (a < b && buf[a] === 32) a++;
    while (b > a && buf[b - 1] === 32) b--;
    if (b - a >= 2 && buf[b - 1] === 45 && buf[b - 2] === 32) b -= 2, again = true;
    if (b - a >= 2 && buf[a] === 45 && buf[a + 1] === 32) a += 2, again = true;
    if (b - a === 1 && buf[a] === 45) b = a;
    if (b - a >= 3 && buf[b - 2] === 0xc2 && buf[b - 1] === 0xb7 && buf[b - 3] === 32) b -= 3, again = true;
    if (b - a >= 3 && buf[a] === 0xc2 && buf[a + 1] === 0xb7 && buf[a + 2] === 32) a += 3, again = true;
    if (b - a === 2 && buf[a] === 0xc2 && buf[a + 1] === 0xb7) b = a;
  }
  const line = buf.slice(a, b);
  let len = line.length;
  if (len > 128) len = utf8Cut(line, 128);
  const out = line.slice(0, len);
  while (out.length && out[out.length - 1] === 32) out.pop();
  return out;
}

/**
 * A template filled in as the status's two lines: [first, second] (second "" when there is no {break}). Each line
 * cleaned of what empty parts leave, cut to Discord's 128 bytes at a whole letter.
 * @param template  null as ""
 * @param fields  location, map, age, version, build, commit, release, hearts, max_hearts, rupees, skulltulas,
 *   heart_pieces: "" or null when not known
 */
export function lines(template: string | null, fields: Fields): [string, string] {
  const t = utf8(template ?? "");
  const buf: Bytes = [];
  fill(t, 0, t.length, fields, buf, 0);
  const brk = buf.indexOf(BREAK);
  if (brk < 0) return [text(tidy(buf)), ""];
  const rest = buf.slice(brk + 1).map((c) => (c === BREAK ? 32 : c));   // (a second {break}: a space)
  return [text(tidy(buf.slice(0, brk))), text(tidy(rest))];
}

// ---- the parts ----

/** Life in quarter hearts as hearts, in plain digits: 12 "3", 11 "2.75", 2 "0.5"; "" for a negative or none */
export function heartsText(quarters: number | null | undefined): string {
  if (quarters === null || quarters === undefined || quarters < 0) return "";
  return String(Math.trunc(quarters / 4)) + ["", ".25", ".5", ".75"][quarters % 4];
}

const CAP = 63;   // (each of the version's parts: 63 bytes at most)
const capped = (b: Bytes): string => text(b.slice(0, CAP));   // (cut at a whole byte)

/** (a pre-release's name made readable: "rc.7" "RC7", "beta.2" "Beta 2", "nightly-70" "N70") */
function prettyBuild(s: Bytes): Bytes {
  const word: Bytes = [], num: Bytes = [];
  let i = 0;
  while (i < s.length && isAlpha(s[i]) && word.length + 1 < 32) word.push(s[i++]);
  while (i < s.length && (s[i] === 46 || s[i] === 45 || s[i] === 95)) i++;
  while (i < s.length && isDigit(s[i]) && num.length + 1 < 32) num.push(s[i++]);
  if (!word.length || i !== s.length) return s.slice();
  const w = word.length;
  const up = (c: number): number => (c >= 97 && c <= 122 ? c - 32 : c);
  const low = (c: number): number => (c >= 65 && c <= 90 ? c + 32 : c);
  const shaped = word.map((c, k) => (w <= 2 ? up(c) : k ? low(c) : up(c)));
  if (num.length && text(shaped) === "Nightly") return [78, ...num];
  return [...shaped, ...(num.length && w > 2 ? [32] : []), ...num];
}

function isHex(s: Bytes, from: number, to: number): boolean {
  if (to <= from) return false;
  for (let i = from; i < to; i++)
    if (!isXdigit(s[i])) return false;
  return true;
}

/**
 * Claysong's version (claysong.version.claysong, git describe's: "v3.0.0-rc.7-25-g7a029028-dirty") in parts: version
 * "v3.0.0", build "RC7" (rc.7 and rc7 alike; "beta.2" "Beta 2"; none on a release), commit "25-g7a029028-dirty" (none on
 * the release's own commit), release the whole before " (source". A name that is not v<numbers>: all of it the version
 * (a nightly, "nightly-486-09a20cd6": build "N486", commit "09a20cd6"), or a bare hash the commit.
 */
export function versionParts(raw: string | null | undefined): VersionParts {
  const out: VersionParts = { version: "", build: "", commit: "", release: "" };
  if (raw === null || raw === undefined) return out;
  const all = utf8(raw);
  let cut = all.findIndex((c) => c === 32 || c === 43);   // ("v3.0.0-rc.7 (source ...)": the release alone)
  if (cut < 0) cut = all.length;
  let s = all.slice(0, cut);
  if (s.length > CAP) s = s.slice(0, CAP);   // (cut to 63 whole bytes)
  out.release = text(s);
  let n = s.length;
  let dirty = false;
  if (n >= 6 && same(s, n - 6, ascii("-dirty"))) dirty = true, n -= 6;
  let tail = n;
  {
    let g = n;
    while (g && s[g - 1] !== 45) g--;   // (the last part)
    if (g >= 2 && s[g] === 103 && isHex(s, g + 1, n)) {
      let c = g - 1;
      while (c && s[c - 1] !== 45) c--;   // (the count before it)
      let digits = c < g - 1;
      for (let k = c; k < g - 1; k++) digits = digits && isDigit(s[k]);
      if (c >= 2 && digits) tail = c - 1;
    }
  }
  const dirtyTag = dirty ? ascii("-dirty") : [];
  let commit: Bytes = [];
  if (tail < n) commit = [...s.slice(tail + 1, n), ...dirtyTag];
  else if (dirty) commit = ascii("dirty");
  n = tail;
  let v = 0;
  if (v < n && s[v] === 118) v++;
  const digitsAt = v;
  while (v < n && (isDigit(s[v]) || s[v] === 46)) v++;
  let version: Bytes = [], build: Bytes = [];
  if (v > digitsAt && isDigit(s[digitsAt]) && s.slice(digitsAt, v).includes(46)) {
    version = [...(s[0] === 118 ? [] : [118]), ...s.slice(0, v)];
    if (v < n && s[v] === 45) build = prettyBuild(s.slice(v + 1, n));
    else if (v < n) build = s.slice(v, n);
  } else if (!commit.length && isHex(s, 0, n) && n >= 7) {
    commit = [...s.slice(0, n), ...dirtyTag];   // (a bare hash: a checkout with no tag)
  } else {
    // ("nightly-70": a name and a number, made readable, as the build; a nightly's own name, "nightly-486-09a20cd6",
    // has its commit after the number; anything else as it is, the version)
    let dash = 0;
    while (dash < n && s[dash] !== 45) dash++;
    let end = n;
    if (dash < n) {
      let d2 = dash + 1;
      while (d2 < n && s[d2] !== 45) d2++;
      if (!commit.length && d2 + 8 <= n && isHex(s, d2 + 1, n)) end = d2;
    }
    let named = dash > 0 && dash + 1 < end;
    for (let k = 0; k < dash && named; k++) named = isAlpha(s[k]);
    for (let k = dash + 1; k < end && named; k++) named = isDigit(s[k]);
    if (named) {
      build = prettyBuild(s.slice(0, end));
      if (end < n) commit = [...s.slice(end + 1, n), ...dirtyTag];
    } else {
      version = s.slice(0, n);
    }
  }
  out.version = capped(version), out.build = capped(build), out.commit = capped(commit);
  return out;
}

// ---- the status ----

/** The activity for what the game is doing now. */
export function activity(now: Now): Activity {
  const v = versionParts(now.version);
  const known = (x: number | null | undefined): x is number => x !== null && x !== undefined && x >= 0;
  const inMap = !!(now.inMap && now.map);
  const f: Record<string, string | null> = {
    location: inMap ? now.place ?? now.map ?? "" : "", map: inMap ? now.map : "",
    age: inMap && now.age ? (now.age === "child" ? "Child" : "Adult") : "",
    version: v.version, build: v.build, commit: v.commit, release: v.release,
    hearts: "", max_hearts: "", rupees: "", skulltulas: "", heart_pieces: "",
  };
  if (inMap) {
    if (known(now.life) && known(now.maxLife) && now.maxLife > 0)
      f.hearts = heartsText(now.life), f.max_hearts = heartsText(now.maxLife);
    if (known(now.rupees)) f.rupees = String(now.rupees);
    if (known(now.skulltulas)) f.skulltulas = String(now.skulltulas);
    if (known(now.heartPieces)) f.heart_pieces = String(now.heartPieces);
  }
  const o = now.options;
  const [details, state] = lines(o.text ?? DEFAULT_TEXT, f);
  const [largeText] = lines(o.imageText ?? DEFAULT_IMAGE_TEXT, f);
  return { details, state, largeImage: o.image ?? DEFAULT_IMAGE, largeText, startTimestamp: o.gameStarted };
}
