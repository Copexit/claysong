// Controller speaker, a system mod: which of the game's own sounds play on a DualSense's speaker, each kind where its
// row of the Controller speaker page says (Off, Controller only, Controller + TV). TypeScript over claysong/audio's
// routeToPad (docs/modding/audio.md#the-controller-speaker): the host reads the player's sound archives and plays each
// sound a route matches on the pad, and knows no sound's name; the routes are this mod's (./sounds.ts).
//
// The rows keep the Insert menu's keys (pad_speaker_*, "store": "options": longshot_options.ini) and places. The
// speaker's volume, sync and headphones stay the Audio area mod's, read by the host. Turning the mod off takes its
// routes away: every sound plays with the rest of the game's.

import audio from "claysong/audio";
import settings, { changed } from "claysong/settings";
import { ROUTES, modeOf } from "./sounds.ts";

const made = ROUTES.map((r) => ({
  setting: r.setting,
  route: audio.routeToPad(r.archive, r.asset, { mode: modeOf(settings.get(r.setting)), rumble: r.rumble ?? 100 }),
}));

for (const setting of new Set(ROUTES.map((r) => r.setting))) {
  changed.on(setting, () => {
    const mode = modeOf(settings.get(setting));
    for (const m of made) if (m.setting === setting) m.route.setMode(mode);
  });
}
