// Sound Cues: a chime where an enemy dies, heard from where it fell (to the left or the right, quieter far away), and a
// ping on a key of the player's choosing (F7 until they change it in the mod's settings page). Built on claysong/audio
// (docs/modding/audio.md): both files are in the mod's own folder, decoded off the game's thread at the start, and mixed
// over the game's sound after the mod's Sound volume (its row in the Mods tab) and the player's Volume.
//
// The enemies' deaths come from claysong/actors' `died`, its actor followed by the voice (playOn) for as long as the
// chime lasts. TypeScript, compiled by the game as it loads it.

import audio from "claysong/audio";
import { died } from "claysong/actors";
import { action } from "claysong/input";

const chime = audio.load("sounds/chime.ogg");   // (loading at first: a voice played before it is ready waits for it)
const ping = audio.load("sounds/ping.wav");
const pingKey = action("ping");

died.on((e) => {
  if (!e.type.startsWith("Enemy_"))
    return;
  // (a little higher or lower each time, so a group falling together does not sound like one)
  chime.playOn(e.actor, { pitch: 0.9 + Math.random() * 0.2, near: 3, far: 60 });
});

pingKey.pressed.on(() => {
  ping.play({ volume: 0.8 });
});
