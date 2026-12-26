// {{title}}: writes Hero's hearts to the log whenever they change. A start to change into your own mod: the game
// compiles this TypeScript itself as it loads it (no build), and reloads it when you save a file.

import { update } from "claysong/game";
import player from "claysong/player";
import log from "claysong/log";

let last: number | null = null;

// `update` fires once per game frame, where the game's state is read consistently.
update.on(() => {
  const p = player.state();
  if (!p) {                // no Hero: the title screen, loading
    last = null;
    return;
  }
  if (p.life !== last) {
    log.info(`hearts: ${p.life / 4} / ${p.maxLife / 4}`);   // life is in quarter hearts
    last = p.life;
  }
});
