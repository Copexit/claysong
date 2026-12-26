// Site Rules' test, on the fake game (Longshot.exe mod test docs/modding/examples/site-rules): it starts, publishes its
// factor and logs once a second with no fault.

import type { Tests } from "claysong/testing";

export default {
  "it starts and runs a few seconds with no fault": async (game, assert) => {
    await game.frames(3, { dt: 1 });
    assert.deepEqual(game.faults, [], "no fault");
  },
} satisfies Tests;
