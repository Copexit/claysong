// Field of view's number: what the setting's value asks of the game's lens, as the native mod it replaced had it
// (game/mods/fov/src/settings.rs and game_core::sysmods::fov, removed).

/** The slider's values; anything else is the game's own angle. */
export const MIN = 50;
export const MAX = 150;

/** Field of view's value (a percentage of the game's angle) as the factor `camera.setFovScale` takes: the value over
 *  100, or 1 (the game's angle) for one outside 50 to 150 or not a whole number. */
export function fovScale(percent: number): number {
  if (!Number.isInteger(percent) || percent < MIN || percent > MAX) return 1;
  return percent / 100;
}
