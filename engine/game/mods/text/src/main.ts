// Text speed and size, a system mod: how fast the letters of dialogue, GuideWisp and signs appear, and how large they are
// drawn. TypeScript on rules (docs/dev/reference/hooks.md#rules): rules.toml scales the step's time and keeps the
// pane's text scale at the mod's own site text.letterStep, natively, on whichever game thread steps a text pane; this
// script only publishes the two settings' numbers (the snapshot of mod.toml). The rules' parity with the native mod
// it replaced, on written hits, is game-sites' test of this rules.toml.
//
// Its settings keep the Insert menu's keys, text_speed and text_size ("store": "options": longshot_options.ini), and
// their rows' places. Turning the mod off takes its rules away, and each pane's text scale is given its game's value back.

import { publish } from "claysong/hooks";
import settings, { changed } from "claysong/settings";
import { sizeScale, speedScale } from "./text.ts";

function update() {
  publish({ speed: speedScale(Number(settings.get("text_speed"))), size: sizeScale(Number(settings.get("text_size"))) });
}

update();
changed.on(["text_speed", "text_size"], update);
