// Turbo Remap: three things a controller mod does, each with claysong/input (docs/modding/input.md).
//
//  - L and R together are ZL (a remap, in a filter: the game reads the pad as the filter leaves it);
//  - the left stick is flipped left to right while the D-pad's down is held (a filter changing a stick);
//  - while the "turbo" action is held (the T key, or ZL+ZR on the controller: mod.toml's keybind setting), A is tapped
//    eight times a second (timed presses), with a short rumble when turbo starts.
//
// TypeScript, compiled by the game as it loads it.

import input, { action, pad, press, rumble } from "claysong/input";
import log from "claysong/log";
import { frame } from "claysong/game";   // (frame needs no permission: turbo keeps time, it reads no state)

pad.intercept((draft) => {
  if (draft.buttons.l && draft.buttons.r) {
    draft.buttons.l = false;
    draft.buttons.r = false;
    draft.buttons.zl = true;
  }
  if (draft.buttons.dpadDown) {
    draft.buttons.dpadDown = false;
    draft.left.x = -draft.left.x;
  }
});

const turbo = action("turbo", { consume: true });   // (ZL+ZR do not also reach Hero while turbo is held)
let next = 0;
turbo.pressed.on(() => {
  log.info("turbo: on");
  rumble({ strength: 0.3, seconds: 0.1 });
  next = 0;
});
turbo.released.on(() => log.info("turbo: off"));

let time = 0;
frame.on((f) => {
  time += f.dt;
  if (!turbo.held() || time < next)
    return;
  press("a", { seconds: 0.06 });
  next = time + 0.125;
});

// (input is the module's namespace object: input.pad.state() is what the player holds, before this mod's filter)
export const holding = () => input.pad.state();
