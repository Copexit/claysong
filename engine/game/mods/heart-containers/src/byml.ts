// The map files' placements, from their BYML: the 64-bit placement ids of the actors of one kind, read with bounds
// (anything short or odd reads as "not found", never a fault). Ported from the native mod's containers.rs
// (`byml_actor_ids`), with its tests (test/byml.test.ts).
//
// A map file (`Banc/<map>/<map>_Static.bcett.byml`, once decoded) is a BYML document of either byte order ("YB" little,
// "BY" big): a header with the key table's place at 4, the string table's at 8 and the root at 12; the root a
// dictionary with `Actors`, a list of dictionaries each with `Gyaml` (the actor's kind, a string) and `Hash` (its
// placement id, a 64-bit number, or a 32-bit one).

/** BYML node types this reads. */
const STRING = 0xa0;
const LIST = 0xc0;
const DICT = 0xc1;
const TABLE = 0xc2;
const U32 = 0xd3;
const I64 = 0xd4;
const U64 = 0xd5;

const hex8 = (n: number) => n.toString(16).padStart(8, "0");

/** A BYML document's bytes, its byte order and its key and string tables. */
class Byml {
  readonly be: boolean;
  keys = 0;
  strs = 0;

  constructor(readonly d: Uint8Array) {
    this.be = d[0] === 0x42; // ("BY": big-endian)
  }

  /** The `bytes`-byte number at `o` (at most 4), 0 when it is not all there. */
  rd(o: number, bytes: number): number {
    const n = this.d.length;
    if (o > n || bytes > 4 || n - o < bytes)
      return 0;
    let v = 0;
    for (let i = 0; i < bytes; i++)
      v += this.d[o + (this.be ? bytes - 1 - i : i)]! * 2 ** (8 * i);
    return v;
  }

  /** The 64-bit number at `o`, as 16 lower-case hex digits (0 where its bytes are not there). */
  rd64(o: number): string {
    const a = this.rd(o, 4), b = this.rd(o + 4, 4);
    return this.be ? hex8(a) + hex8(b) : hex8(b) + hex8(a);
  }

  /** The index of `text` in the string table at `table` (ASCII; another text is never found), -1 when it has none:
   *  looked up once, so a dictionary's keys and an actor's Gyaml are numbers compared after. */
  indexOf(table: number, text: string): number {
    const d = this.d, n = d.length;
    if (table === 0 || table >= n || d[table] !== TABLE)
      return -1;
    const count = this.rd(table + 1, 3);
    for (let i = 0; i < count; i++) {
      if (this.entryIs(table, i, text))
        return i;
    }
    return -1;
  }

  /** Whether entry `i` of the string table at `table` is `text`. */
  private entryIs(table: number, i: number, text: string): boolean {
    const d = this.d, n = d.length;
    const at = table + this.rd(table + 4 + 4 * i, 4);
    if (!(at < n && n - at > text.length))
      return false;
    for (let k = 0; k < text.length; k++) {
      if (d[at + k] !== text.charCodeAt(k))
        return false;
    }
    return d[at + text.length] === 0;
  }

  /** The value of the key table's entry `key` in the dictionary at `off`: its type and its value word's place; null
   *  when it has none (or `key` is -1, a key the table does not have). */
  get(off: number, key: number): [number, number] | null {
    const d = this.d;
    if (key < 0 || off >= d.length || d[off] !== DICT)
      return null;
    const count = this.rd(off + 1, 3);
    for (let i = 0; i < count; i++) {
      const e = off + 4 + 8 * i;
      if (e + 8 > d.length)
        return null;
      if (this.rd(e, 3) === key)
        return [d[e + 3]!, e + 4];
    }
    return null;
  }
}

/** How many of the actors' list is read before a scan yields (each yield lets the caller wait for the next frame, so
 *  a large map file is read over several frames, each well within a callback's CPU budget). */
export const ACTORS_PER_STEP = 512;

/**
 * The placement ids (16 lower-case hex digits, as `game.flags.placement` takes them) of the actors whose Gyaml is
 * `gyaml` in the map file `d`, at most `cap` of them, in the file's order. Null when `d` is not a map file.
 */
export function bymlActorIds(d: Uint8Array, gyaml: string, cap: number): string[] | null {
  const scan = scanActorIds(d, gyaml, cap);
  for (;;) {
    const r = scan.next();
    if (r.done)
      return r.value;
  }
}

/**
 * {@hero bymlActorIds} in steps: it yields after each ACTORS_PER_STEP actors, and returns the ids (or null) when done.
 */
export function* scanActorIds(d: Uint8Array, gyaml: string, cap: number): Generator<void, string[] | null, void> {
  if (d.length < 16 || !((d[0] === 0x59 && d[1] === 0x42) || (d[0] === 0x42 && d[1] === 0x59)))
    return null;
  const b = new Byml(d);
  b.keys = b.rd(4, 4);
  b.strs = b.rd(8, 4);
  // (the keys and the kind looked for, as their tables' numbers, once)
  const ACTORS = b.indexOf(b.keys, "Actors"), GYAML = b.indexOf(b.keys, "Gyaml"), HASH = b.indexOf(b.keys, "Hash");
  const kindIndex = b.indexOf(b.strs, gyaml);
  const actors = b.get(b.rd(12, 4), ACTORS);
  if (actors === null || actors[0] !== LIST)
    return null;
  const list = b.rd(actors[1], 4);
  if (list >= d.length || d[list] !== LIST)
    return null;
  const count = b.rd(list + 1, 3);
  const types = list + 4;
  const values = types + ((count + 3) & ~3);
  const found: string[] = [];
  if (kindIndex < 0)
    return found; // (no string is the kind: no actor of it)
  for (let i = 0; i < count && found.length < cap; i++) {
    if (i > 0 && i % ACTORS_PER_STEP === 0)
      yield;
    if (types + i >= d.length || d[types + i] !== DICT)
      continue;
    const actor = b.rd(values + 4 * i, 4);
    const kind = b.get(actor, GYAML);
    if (kind === null || kind[0] !== STRING || b.rd(kind[1], 4) !== kindIndex)
      continue;
    const hash = b.get(actor, HASH);
    if (hash === null)
      continue;
    if (hash[0] === I64 || hash[0] === U64)
      found.push(b.rd64(b.rd(hash[1], 4))); // (64-bit: the word is where the number is)
    else if (hash[0] === U32)
      found.push(hex8(0) + hex8(b.rd(hash[1], 4)));
  }
  return found;
}
