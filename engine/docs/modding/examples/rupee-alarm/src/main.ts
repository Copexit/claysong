// Rupee Alarm: tells the player when Hero's wallet passes an amount they choose. The example of docs/modding/settings.md
// and docs/modding/dev.md: declared settings read and heard (claysong/settings), an optional permission asked for while
// it runs (claysong/permissions), timers in real and game time (claysong/time, game.after), and state that survives a
// hot reload (claysong/dev). TypeScript, compiled by the game as it loads it.

import { update, after as afterGameTime } from "claysong/game";
import player from "claysong/player";
import log from "claysong/log";
import settings, { changed } from "claysong/settings";
import permissions from "claysong/permissions";
import dev from "claysong/dev";
import { every } from "claysong/time";
import type { Subscription } from "claysong";

// (kept across a hot reload in dev mode: a reload does not tell the player again what they were told. toldFor is the
//  amount they were told the wallet passed, null while they were not: a new amount tells again, read where update reads
//  it, since settings.changed comes after update in the frame it changed)
type State = { toldFor: number | null; alarms: number };
const state = dev.keep<State>("state", () => ({ toldFor: null, alarms: 0 }));

let repeat: Subscription | null = null;

function message(rupees: number): string {
  return `${settings.get("note")} (${rupees} rupees, past ${settings.get("threshold")})`;
}

function stopRepeating(): void {
  repeat?.off();
  repeat = null;
}

update.on(() => {
  const p = player.state();
  if (!settings.get("enabled"))
    state.toldFor = null;   // (turned on again: told again)
  if (!p || !settings.get("enabled")) {
    stopRepeating();
    return;
  }
  const threshold = settings.get("threshold");
  const past = p.rupees >= threshold;
  if (past && state.toldFor !== threshold) {
    state.toldFor = threshold;
    state.alarms += 1;
    log.info(message(p.rupees));
    stopRepeating();   // (a new amount: one repeat, the new one)
    if (settings.get("style") === 1)   // "Every 30 seconds", in real time
      repeat = every(30, () => {
        const now = player.state();
        if (now) log.info(message(now.rupees));
      });
  } else if (!past && state.toldFor !== null) {
    // (below it again: told again only after five seconds of play below it, so a wallet going up and down by one rupee
    //  does not tell the player each time; game time, which stops while the game is paused)
    stopRepeating();
    afterGameTime(5, () => {
      const now = player.state();
      if (now && now.rupees < settings.get("threshold")) state.toldFor = null;
    });
  }
});

// A setting the player changed in the Mods tab: what it changes now
// (a new amount or the alarm turned off or on is update's: it reads them each frame, and has already this frame)
changed.on(async ({ id, by }) => {
  if (id === "badge" && settings.get("badge") && !permissions.has("ui.hud")) {
    // (an optional permission, asked for when it is needed: the game asks the player, and the answer comes later)
    const granted = await permissions.request("ui.hud");
    if (!granted) {
      log.warn("no badge: the ui.hud permission was not granted");
      settings.set("badge", false);
    }
  }
  if (by === "player") log.debug(`setting ${id} changed`);
});

permissions.changed.on(({ permission, granted }) => {
  if (permission === "ui.hud" && !granted && settings.get("badge")) settings.set("badge", false);
});

dev.reloading.on(({ reason }) => log.debug(`reloading (${reason}) after ${state.alarms} alarm(s)`));
