// Field of view, a system mod: the gameplay camera's vertical angle as a percentage of the game's own. TypeScript over
// claysong/camera's setFovScale (docs/modding/camera.md): the game's own lens at camera.lens scales camera zero's
// gameplay angle by the factor, held to 5 to 140 degrees, on whichever game thread updates the camera; event cameras,
// portraits, reflections and the UI keep theirs. This script only sets the factor when the setting changes. Its
// parity with the native mod it replaced, on written hits, was game_core::camera::lens's test in the commit before its crate
// went.
//
// Its setting keeps the Insert menu's key, field_of_view ("store": "options": longshot_options.ini), and its row's
// place. Turning the mod off takes its factor away, and the camera has the game's angle again at its next update.

import camera from "claysong/camera";
import log from "claysong/log";
import settings, { changed } from "claysong/settings";
import { fovScale } from "./fov.ts";

let said = 0;   // (the applied percentage last said in the log)

function update() {
  const scale = fovScale(Number(settings.get("field_of_view")));
  camera.setFovScale(scale);
  const pct = Math.round(scale * 100);
  if (pct !== said) log.info(`field of view ${(said = pct)}`);
}

update();
changed.on("field_of_view", update);
