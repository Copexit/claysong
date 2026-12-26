// Discord Splits: puts the run's split in the player's Discord status, through Claysong's built-in Discord status
// (system/discord), as another mod's API: "Speedrun: split 3" over the area, with Discord's clock counting from the
// split's start. Back on the title screen (the run is over) it clears its status, and Claysong's own shows again.
//
// system/discord is a system mod: it ships with Claysong, so there is nothing to install, and mod.toml names it as an
// optional dependency ("? system/discord >= 0.3.0"): this mod runs whether or not the player has the Discord status
// switched on. An optional dependency on a system mod is imported like a required one (its exports are always known);
// while it is off, each call is refused with ModCallError (reason "not-running"). The types of "mod:system/discord"
// are in the API's claysong.d.ts.
//
// The call needs discord.status, which the player grants this mod at its prompt ("Can change your Discord status"), and
// shows only once the player lets mods set the status (system/discord's "Let mods set my Discord status", off till
// then). It runs in system/discord, with its permissions: this mod never holds ipc, and never talks to Discord itself.
// A mod that stops needs no clean-up: system/discord drops a stopped mod's status by itself.

import game, { update } from "claysong/game";
import log from "claysong/log";
import { every, gameStarted } from "claysong/time";
import { clearActivity, setActivity } from "mod:system/discord";

/** Above an ordinary mod's 50: a run's split is what the player wants shown while they run */
const PRIORITY = 60;

let seconds = 0;   // since the game started, counted here (Discord's clock: gameStarted() + seconds)
every(1, () => {
  seconds += 1;
});

let area: string | null = null;
let split = 0;

/** What system/discord answered, said in the log when the status is not this mod's (and why) */
const said = (what: string) => (r: { shown: boolean; reason?: string }): void => {
  if (!r.shown && r.reason) log.info(`${what}: not shown (${r.reason})`);
};
/** A call refused: system/discord is off (not-running), or the request was wrong */
const refused = (what: string) => (e: unknown): void => {
  const reason = e instanceof Error && "reason" in e ? ` (${String(e.reason)})` : "";
  log.info(`${what}: the Discord status is not there${reason}`);
};

update.on(() => {
  const map = game.state().map;
  if (map === area) return;
  if (map === null) {   // (the title screen: the run is over)
    area = null;
    if (split > 0) clearActivity().then(said("cleared"), refused("cleared"));
    split = 0;
    return;
  }
  area = map;
  split += 1;
  const what = `split ${split}`;
  setActivity({ details: `Speedrun: ${what}`, state: map, startTimestamp: gameStarted() + seconds, priority: PRIORITY })
    .then(said(what), refused(what));
});
