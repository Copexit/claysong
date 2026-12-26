// Text speed and size's numbers: what each choice of the two settings publishes for the rules (rules.toml), as the
// native mod it replaced had them (game/mods/text/src/settings.rs and hooks.rs, removed).

/** The step's time's scale a speed huge enough to show a page at once, one frame a pause (as pressing A does). */
export const INSTANT = 1e6;

/** Text speed's choice (0 Normal, 1 2x, 2 4x, 3 Instant; past the last: Instant) as the step's time's scale. */
export function speedScale(choice: number): number {
  if (choice === 1) return 2;
  if (choice === 2) return 4;
  if (choice >= 3) return INSTANT;
  return 1;
}

/** Text size's choice (0 Original ... 4 175%; anything else: Original) as the pane's text scale. */
export function sizeScale(choice: number): number {
  return [1, 1.1, 1.25, 1.5, 1.75][choice] ?? 1;
}
