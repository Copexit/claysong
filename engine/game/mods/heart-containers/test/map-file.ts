// A map file for the tests: the native mod's test fixture (containers.rs `map_file`), in either byte order. A BYML
// with a root dictionary {Actors: [ {Gyaml, Hash} ]}, one actor of the kind `gyaml` and the 64-bit id `id` (16 hex
// digits); `hash: "u32"` gives it a 32-bit Hash instead (the low 8 digits). Nothing in it is the game's.

/** How a fixture is written: its byte order, and its Hash's width. */
export interface MapFileOptions {
  be?: boolean;
  hash?: "u64" | "u32";
}

export function mapFile(gyaml: string, id: string, { be = false, hash = "u64" }: MapFileOptions = {}): Uint8Array {
  const d = new Uint8Array(0x100);
  const put = (o: number, v: number) => {
    for (let i = 0; i < 4; i++)
      d[o + (be ? 3 - i : i)] = Math.floor(v / 2 ** (8 * i)) & 0xff;
  };
  const put3 = (o: number, v: number) => {
    for (let i = 0; i < 3; i++)
      d[o + (be ? 2 - i : i)] = (v >> (8 * i)) & 0xff;
  };
  const text = (o: number, s: string) => {
    for (let i = 0; i < s.length; i++)
      d[o + i] = s.charCodeAt(i);
  };
  text(0, be ? "BY" : "YB");
  // the key table at 0x10: "Actors", "Gyaml", "Hash"
  put(4, 0x10);
  put(8, 0x40);
  put(12, 0x60);
  d[0x10] = 0xc2;
  put3(0x11, 3);
  put(0x14, 0x10);
  put(0x18, 0x17);
  put(0x1c, 0x1d);
  text(0x20, "Actors\0Gyaml\0Hash\0");
  // the string table at 0x40: the gyaml
  d[0x40] = 0xc2;
  put3(0x41, 1);
  put(0x44, 8);
  text(0x48, gyaml);
  // the root at 0x60: {Actors: the list at 0x70}
  d[0x60] = 0xc1;
  put3(0x61, 1);
  put3(0x64, 0);
  d[0x67] = 0xc0;
  put(0x68, 0x70);
  // the list at 0x70: one dictionary, at 0x80
  d[0x70] = 0xc0;
  put3(0x71, 1);
  d[0x74] = 0xc1;
  put(0x78, 0x80);
  // the actor at 0x80: {Gyaml: string 0, Hash: the id}
  d[0x80] = 0xc1;
  put3(0x81, 2);
  put3(0x84, 1);
  d[0x87] = 0xa0;
  put(0x88, 0);
  put3(0x8c, 2);
  const hi = parseInt(id.slice(0, 8), 16), lo = parseInt(id.slice(8), 16);
  if (hash === "u32") {
    d[0x8f] = 0xd3;
    put(0x90, lo);
  } else {
    d[0x8f] = 0xd5;
    put(0x90, 0xa0);
    put(0xa0, be ? hi : lo);
    put(0xa4, be ? lo : hi);
  }
  return d;
}

/**
 * A large map file for the tests (little-endian): `others` actors of another kind (`Obj_Other`, 32-bit Hashes), then
 * one of the kind `gyaml` with the 64-bit id `id`: as many actors as a big map holds, to read within the CPU budget.
 */
export function bigMapFile(gyaml: string, id: string, others: number): Uint8Array {
  const count = others + 1;
  const keys = 0x10, strs = 0x40, root = 0x80, list = 0x90;
  const values = list + 4 + ((count + 3) & ~3);
  const firstActor = values + 4 * count;
  const ACTOR = 20; // (a dictionary of two: its head and two entries)
  const id64 = firstActor + ACTOR * count;
  const d = new Uint8Array(id64 + 8);
  const put = (o: number, v: number) => {
    for (let i = 0; i < 4; i++)
      d[o + i] = Math.floor(v / 2 ** (8 * i)) & 0xff;
  };
  const put3 = (o: number, v: number) => {
    for (let i = 0; i < 3; i++)
      d[o + i] = (v >> (8 * i)) & 0xff;
  };
  const text = (o: number, s: string) => {
    for (let i = 0; i < s.length; i++)
      d[o + i] = s.charCodeAt(i);
  };
  text(0, "YB");
  put(4, keys);
  put(8, strs);
  put(12, root);
  // the key table: "Actors", "Gyaml", "Hash"
  d[keys] = 0xc2;
  put3(keys + 1, 3);
  put(keys + 4, 0x10);
  put(keys + 8, 0x17);
  put(keys + 12, 0x1d);
  text(keys + 0x10, "Actors\0Gyaml\0Hash\0");
  // the string table: "Obj_Other" (0) and the gyaml (1)
  d[strs] = 0xc2;
  put3(strs + 1, 2);
  put(strs + 4, 0x0c);
  put(strs + 8, 0x16);
  text(strs + 0x0c, "Obj_Other\0");
  text(strs + 0x16, gyaml);
  // the root: {Actors: the list}
  d[root] = 0xc1;
  put3(root + 1, 1);
  put3(root + 4, 0);
  d[root + 7] = 0xc0;
  put(root + 8, list);
  d[list] = 0xc0;
  put3(list + 1, count);
  for (let i = 0; i < count; i++) {
    const a = firstActor + ACTOR * i;
    d[list + 4 + i] = 0xc1;
    put(values + 4 * i, a);
    d[a] = 0xc1;
    put3(a + 1, 2);
    put3(a + 4, 1);
    d[a + 7] = 0xa0;
    put(a + 8, i === others ? 1 : 0);
    put3(a + 12, 2);
    if (i === others) {
      d[a + 15] = 0xd5;
      put(a + 16, id64);
    } else {
      d[a + 15] = 0xd3;
      put(a + 16, i);
    }
  }
  put(id64, parseInt(id.slice(8), 16));
  put(id64 + 4, parseInt(id.slice(0, 8), 16));
  return d;
}
