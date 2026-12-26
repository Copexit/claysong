// The Insert menu's texts are keys, never finished English: every key the menu shows from the area mods'
// declarations (their labels) and its own layout (its tabs', pages', headings' and links' labels) has a translation
// in each strings/<lang>.json, or is on UNTRANSLATED with why, or is the same word in the languages SAME_IN_SOME
// lists; a key those lists hold that the menu no longer shows comes off them.

import { OWN, PAGES, TABS } from "../src/layout.ts";
import s_de from "../strings/de.json" with { type: "json" };
import s_es from "../strings/es.json" with { type: "json" };
import s_es_419 from "../strings/es-419.json" with { type: "json" };
import s_fr from "../strings/fr.json" with { type: "json" };
import s_it from "../strings/it.json" with { type: "json" };
import s_ja from "../strings/ja.json" with { type: "json" };
import s_ko from "../strings/ko.json" with { type: "json" };
import s_nl from "../strings/nl.json" with { type: "json" };
import s_pl from "../strings/pl.json" with { type: "json" };
import s_pt_BR from "../strings/pt-BR.json" with { type: "json" };
import s_ru from "../strings/ru.json" with { type: "json" };
import s_zh_Hans from "../strings/zh-Hans.json" with { type: "json" };
import s_zh_Hant from "../strings/zh-Hant.json" with { type: "json" };

type Game = any;
type Assert = any;

const STRINGS: Record<string, Record<string, unknown>> = { "de": s_de, "es": s_es, "es-419": s_es_419, "fr": s_fr, "it": s_it, "ja": s_ja, "ko": s_ko, "nl": s_nl, "pl": s_pl, "pt-BR": s_pt_BR, "ru": s_ru, "zh-Hans": s_zh_Hans, "zh-Hant": s_zh_Hant };

/** The area mods whose rows' labels the menu translates (a system mod's own texts are its own strings'). */
const AREAS = new Set(["audio", "controls", "developer", "gameplay", "graphics", "interface"].map((a) => `system/${a}`));

/** Keys no strings file has, and why: each looked at when it is added. */
const UNTRANSLATED: Record<string, string> = {
  "DLSS 5": "a name",
  [OWN.no_recordings.help]: "the empty Play recording page's help: English until it is translated",
  "A": "a button",
  "B": "a button",
  "X": "a button",
  "Y": "a button",
  "L": "a button",
  "R": "a button",
  "ZL": "a button",
  "ZR": "a button",
  "HDR": "a name",
  "V-Sync": "a name",
  "NVIDIA Reflex": "a name",
  "AMD Anti-Lag 2": "a name",
  "DualSense HD Haptics": "a name",
  "NFC": "a name",
  "DLAA before the bloom": "a name (a developer row)",
  "Input recording": "the debug tab's",
  "Record input": "the debug tab's",
  "Play recording": "the debug tab's",
  "Last recording": "the debug tab's",
  "No recordings yet": "the debug tab's",
  "Stop playback": "the debug tab's",
  "Drift correction": "the debug tab's",
  "Debug": "the debug tab's",
  "Intel quick compute builds": "a developer row",
  "Game queue priority": "a developer row",
  "Intel shader compiles": "a developer row",
  "Present queue": "a developer row",
  "Threaded rendering": "a developer row",
  "Autosave": "the debug tab's",
  "Skip cinematics": "the debug tab's",
  "Set up for a weak laptop": "the debug tab's",
};
/** Keys some files leave out: the same word in those languages. */
const SAME_IN_SOME: Record<string, string[]> = {
  "Audio": ["de", "es", "es-419", "fr", "it", "nl"],
  "Cheats": ["de", "nl"],
  "Controller": ["de", "it", "nl"],
  "Debug": ["de", "it", "nl", "pl", "pt-BR"],
  "Microphone": ["fr"],
  "Minus": ["de", "pl"],
  "Plus": ["de", "fr", "nl", "pl"],
  "Restart": ["pl"],
  "Volume": ["fr", "it", "nl", "pt-BR"],
};

/** Every key the menu shows from the declarations and the layout, a url's and an own line's help too (view.ts
 *  translates each); one with no letters is the same in all. */
function keysNow(game: Game): Set<string> {
  // (the menu's own lines: the Microphone level meter and the empty Play recording page's)
  const keys = new Set<string>();
  for (const o of Object.values(OWN) as { label: string; help?: string }[]) {
    keys.add(o.label);
    if (o.help)
      keys.add(o.help);
  }
  for (const d of game.menu.systemSettings() as { mod: string; label: string }[])
    if (AREAS.has(d.mod) && d.label)
      keys.add(d.label);
  for (const p of [...TABS, ...PAGES]) {
    keys.add(p.label);
    for (const e of p.entries) {
      if ("label" in e)
        keys.add(e.label);
      if ("help" in e && e.help)
        keys.add(e.help);
    }
  }
  return new Set([...keys].filter((k) => /[A-Za-z]/.test(k)));
}

export default {
  "every text the menu shows is translated, or listed with why": async (game: Game, assert: Assert) => {
    const keys = keysNow(game);
    const langs = Object.keys(STRINGS);
    for (const k of [...keys].sort()) {
      const missing = langs.filter((l) => !(k in STRINGS[l]));
      if (!missing.length || k in UNTRANSLATED)
        continue;
      assert.ok(missing.every((l) => SAME_IN_SOME[k]?.includes(l)),
        `${JSON.stringify(k)} has no translation in ${missing.join(", ")}: translate it, or put it on UNTRANSLATED with why`);
    }
    const stale = [...Object.keys(UNTRANSLATED), ...Object.keys(SAME_IN_SOME)].filter((k) => !keys.has(k));
    assert.deepEqual(stale, [], `listed but the menu no longer shows them: take them off the lists: ${JSON.stringify(stale)}`);
    for (const k of Object.keys(UNTRANSLATED))
      assert.ok(!langs.every((l) => k in STRINGS[l]), `${JSON.stringify(k)} is translated now: take it off UNTRANSLATED`);
  },
};
