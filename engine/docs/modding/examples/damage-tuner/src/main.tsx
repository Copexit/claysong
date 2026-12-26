// Damage Tuner: how much damage Hero takes and deals, as data rules (claysong/rules): values the game applies itself, on
// its own threads, at each hit. No code of the mod runs when a hit lands; the mod only says what the rules are, once,
// and again when the player changes a setting. docs/modding/rules.md explains rules and how they combine.
// TSX, compiled by the game as it loads it.

import { NotAvailableError } from "claysong";
import type { ModSettings, Rule, SettingId, SettingValue } from "claysong";
import { damageDealt, damageTaken } from "claysong/rules";
import { mount, useEffect, useSetting } from "claysong/ui";
import log from "claysong/log";

/** The declared settings' defaults (mod.toml): what the mod uses until the player changes one. */
const DEFAULTS: ModSettings = { taken: 0.5, dealt: 2, cap: true };

let current: ModSettings | null = null;   // the settings the rules are for
let active: Rule[] = [];                  // their Rule handles

/** The rules for these settings, in place of the ones before. They reach the game at the end of this frame. */
function tune(settings: ModSettings) {
  if (current && current.taken === settings.taken && current.dealt === settings.dealt && current.cap === settings.cap)
    return;
  for (const rule of active)
    rule.remove();
  active = [
    damageTaken.add({ scale: settings.taken }),
    // (only the hits Hero deals: a bomb an enemy throws at another is the game's own)
    damageDealt.add({ scale: settings.dealt, where: { sourceKind: "player" } }),
  ];
  // a hit of more than two hearts (8 quarter hearts) is held to two, whatever the scales made of it
  if (settings.cap)
    active.push(damageTaken.add({ max: 8, where: { damage: { min: 9 } } }));
  current = { ...settings };
  log.info(`tuned: Hero takes x${settings.taken} and deals x${settings.dealt}${settings.cap ? ", two hearts at most" : ""}`);
}

tune(DEFAULTS);

/** A setting's value, or its default on a build that has no mods' settings yet (the spec's 11.5). */
function useValue<K extends SettingId>(id: K, fallback: SettingValue<K>): SettingValue<K> {
  try {
    return useSetting(id)[0];
  } catch (e) {
    if (e instanceof NotAvailableError)
      return fallback;
    throw e;
  }
}

// Draws nothing: it is here to hear the settings change (useSetting renders it again when one does).
function Tuner() {
  const taken = useValue("taken", DEFAULTS.taken), dealt = useValue("dealt", DEFAULTS.dealt);
  const cap = useValue("cap", DEFAULTS.cap);
  useEffect(() => tune({ taken, dealt, cap }), [taken, dealt, cap]);
  return null;
}

mount(<Tuner />);
