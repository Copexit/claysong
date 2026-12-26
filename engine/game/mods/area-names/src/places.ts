// The place a map of the game is, in English: what the banner
// shows. No game state: a map's name in, a place out.
//
// The game names its maps in its data (80 of them on the supported build), with the age, a changed state or Master
// Quest as a suffix: _Child, _Adult, _Alternative (HillVillage after the fire, RiverClan's Domain frozen), _MQ. The suffixes are
// taken off and the rest looked up; a few places are named by the age (the market's ruins). The rooms of the bosses and
// of the fights inside a dungeon are maps of their own (GohmaStage): they get the fight's name. The names are the
// places' usual English ones; the game's own, translated, are in its message files and not read here (the Discord
// status reads those: content.read.mapName).

/** Each map's place, by the map's name or, where that name is the game's own words, by its hash (MurmurHash3 x86-32,
 *  seed 0, of its bytes: [`nameHash`]); exact names first (a place named by the age or state), then the places, the dungeons, the bosses'
 *  rooms, the fights inside a dungeon and the rest. */
export const NAMES: readonly (readonly [string | number, string])[] = [
  ["Market_Adult", "Market Ruins"],
  [0x51e3f274, "Hill Village"],
  [0xf5c97574, "RiverClan's Domain (frozen)"],
  // places
  [0xe4f73c62, "Forest Village"],
  ["LostWood", "DeepWoods"],
  ["SacredForestMeadow", "Sacred Forest Meadow"],
  [0x187c064e, "Overworld Field"],
  ["Market", "Overworld Market"],
  [0x6b696847, "Overworld Castle"],
  [0xa1999368, "ShadowKing's Castle"],
  [0x15b7494b, "Hill Village"],
  ["Graveyard", "HillVillage Graveyard"],
  [0x21516432, "VolcanoPeak Trail"],
  [0x01fc7df8, "VolcanoPeak Crater"],
  [0x426cff74, "StoneClan City"],
  [0x090bb8a2, "RiverClan's River"],
  [0xb4300ba7, "RiverClan's Domain"],
  [0x7e92354e, "RiverClan's Fountain"],
  [0x70e375e3, "DesertClan Valley"],
  [0xcc2b44d9, "DesertClan's Fortress"],
  ["HountedWasteland", "Haunted Wasteland"], // (the game's spelling)
  ["DesertColossus", "Desert Colossus"],
  ["SageRoom", "Chamber of Sages"],
  // dungeons
  [0xa51fa350, "Inside the Great Tree"],
  [0xa045d7be, "Cave Lizard's Cavern"],
  ["InsideJabuJabuBelly", "Inside Jabu-Jabu's Belly"],
  ["ForestTemple", "Forest Temple"],
  ["FireTemple", "Fire Temple"],
  ["WaterTemple", "Water Temple"],
  ["ShadowTemple", "Shadow Temple"],
  ["SpiritTemple", "Spirit Temple"],
  ["BottomOfTheWell", "Bottom of the Well"],
  ["IceCavern", "Ice Cavern"],
  [0x2937dffe, "DesertClan Training Ground"],
  [0x0a302cf6, "Inside ShadowKing's Castle"],
  [0x884cb186, "Escaping ShadowKing's Castle"],
  // the bosses' rooms
  [0x799077f6, "Fighting Queen Arachnid"],
  [0x69f89e83, "Fighting King Cave Lizard"],
  [0xf554c6a7, "Fighting Jellyfish Lord"],
  [0x9c4c1aa8, "Fighting Phantom ShadowKing"],
  [0x379712ea, "Fighting Fire Dragon"],
  [0x85330e44, "Fighting Water Blob"],
  [0xb98e0519, "Fighting Shadow Drummer"],
  [0x930dd85b, "Fighting Twin Witches"],
  [0x2ed5896a, "Fighting DarkLord"],
  [0x35d83063, "Fighting ShadowKing"],
  ["FinalBattleField", "The Final Battle"],
  // the fights inside a dungeon
  ["BigOctoStage", "Fighting Big Octo"],
  ["DarkHeroStage", "Fighting Dark Hero"],
  ["DeadHandStage", "Fighting Dead Hand"],
  ["DinolfosStage", "Fighting Dinolfos"],
  ["FlareDancerStage", "Fighting Flare Dancer"],
  [0x1b032c4e, "Fighting the DesertClan"],
  ["IronKnuckleBlackStage", "Fighting an Iron Knuckle"],
  ["IronKnuckleWhiteStage", "Fighting an Iron Knuckle"],
  [0x53d41f90, "Fighting Lizard Warrior"],
  ["MegStage", "Fighting Meg"],
  ["NaboruStage", "Fighting DesertSage"],
  [0x0261119f, "Fighting Skeleton Knight"],
  [0x4da5438e, "Fighting Skeleton Knight"],
  ["WolfosStage", "Fighting Wolfos"],
  ["WolfosWhiteStage", "Fighting White Wolfos"],
  // the rest
  ["BossRushIntervalRoom", "Boss Rush"],
  ["EnemyMuseum", "Enemy Museum"],
  ["Demo_ShootingLocation_Tapestry_ED", "The Ending"],
];

/** The most bytes of a map's name looked at (a 96-byte key, its NUL included). */
const KEY_MAX = 95;

const BY_MAP = new Map<string | number, string>(NAMES);

/** MurmurHash3 (x86, 32 bits, seed 0) of an ASCII name's bytes: the game's own hash of a name. */
export function nameHash(s: string): number {
  const mix = (k: number) => {
    k = Math.imul(k, 0xcc9e2d51);
    k = (k << 15) | (k >>> 17);
    return Math.imul(k, 0x1b873593);
  };
  let h = 0;
  const n = s.length;
  const at = (i: number) => s.charCodeAt(i) & 0xff;
  let i = 0;
  for (; i + 4 <= n; i += 4) {
    h ^= mix(at(i) | (at(i + 1) << 8) | (at(i + 2) << 16) | (at(i + 3) << 24));
    h = (h << 13) | (h >>> 19);
    h = (Math.imul(h, 5) + 0xe6546b64) | 0;
  }
  let k = 0;
  for (let j = n - i - 1; j >= 0; j--)
    k |= at(i + j) << (8 * j);
  if (n > i)
    h ^= mix(k);
  h ^= n;
  h ^= h >>> 16;
  h = Math.imul(h, 0x85ebca6b);
  h ^= h >>> 13;
  h = Math.imul(h, 0xc2b2ae35);
  h ^= h >>> 16;
  return h >>> 0;
}

/** A map's place in the table, by its name, then by its name's hash. */
const lookup = (key: string) => BY_MAP.get(key) ?? BY_MAP.get(nameHash(key));

/** `s` without `suffix`, when it ends with it and is longer. */
function strip(s: string, suffix: string): string | null {
  return s.length > suffix.length && s.endsWith(suffix) ? s.slice(0, s.length - suffix.length) : null;
}

/** `s` cut to at most `max` bytes of UTF-8, on a letter's edge. */
function cut(s: string, max: number): string {
  let bytes = 0;
  let i = 0;
  for (const ch of s) {
    const c = ch.codePointAt(0) ?? 0;
    const n = c < 0x80 ? 1 : c < 0x800 ? 2 : c < 0x10000 ? 3 : 4;
    if (bytes + n > max)
      break;
    bytes += n;
    i += ch.length;
  }
  return s.slice(0, i);
}

/** The place `map` (the game's own map name, "HillVillageVillage_Adult") is, in English ("Hill Village"). A map the
 *  table does not know is spelt out from its name ("SomeNewPlace_Child": "Some New Place"). null for an empty map. */
export function areaName(map: string): string | null {
  if (map === "")
    return null;
  let key = cut(map, KEY_MAX);
  // (Master Quest's: the same place)
  const k = strip(key, "_MQ");
  const mq = k !== null;
  if (k !== null)
    key = k;
  let name = lookup(key);
  if (name === undefined) {
    key = strip(key, "_Alternative") ?? key;
    name = lookup(key);
    const aged = name === undefined ? strip(key, "_Child") ?? strip(key, "_Adult") : null;
    if (aged !== null) {
      key = aged;
      name = lookup(key);
    }
  }
  if (name !== undefined)
    return mq ? `${name} (Master Quest)` : name;
  return speltOut(key);
}

const lower = (c: string) => c >= "a" && c <= "z";
const upper = (c: string) => c >= "A" && c <= "Z";

/** A name not in the table spelt out: a space before each capital that follows a small letter, _ as a space, runs of
 *  spaces as one, none at the end. */
function speltOut(key: string): string {
  let out = "";
  let prev: string | null = null;
  for (const ch of key) {
    const c = ch === "_" ? " " : ch;
    if (prev !== null && lower(prev) && upper(c))
      out += " ";
    if (!(c === " " && out.endsWith(" ")))
      out += c;
    prev = ch;
  }
  return out.replace(/ +$/, "");
}
