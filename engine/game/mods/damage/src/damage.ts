// Damage taken's numbers: what each choice asks of the damage rules, as the native mod it replaced had it
// (game/mods/damage/src and game_core::sysmods::damage's DamageScale, removed).

/** Normal's choice: the game's own damage. */
export const NORMAL = 1;

/** Damage taken's choice (0 Half, 1 Normal, 2 Double, 3 Quadruple; anything else Normal) as the hit's scale, while
 *  the cheats are `tools` (off: Normal, as the native mod had it). */
export function damageScale(choice: number, tools: boolean): number {
  if (!tools) return 1;
  if (choice === 0) return 0.5;
  if (choice === 2) return 2;
  if (choice === 3) return 4;
  return 1;
}
