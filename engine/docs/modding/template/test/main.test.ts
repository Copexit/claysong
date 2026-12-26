// {{title}}'s tests: `Longshot.exe mod test` runs them headless on the game's own engine over a fake game (no game
// run); in a Claysong checkout, `python -I scripts/dev.py game-tests <mod folder>` runs them in the game. Map names are
// made up: tests hold no game data.

import type { FakeGame, Tests } from "claysong/testing";

const hearts = (game: FakeGame): string[] => game.logs.filter((l) => l.text.startsWith("hearts:")).map((l) => l.text);

export default {
  // in both places: Hero in play (made up in the fake game), then the mod's line of his hearts
  "logs Hero's hearts once he is in play": async (game, assert) => {
    if (!game.isReal)
      game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12 });
    await game.waitFor(() => hearts(game).length > 0, 600);
    assert.match(hearts(game)[0], /^hearts: [0-9.]+ \/ [0-9.]+$/);
  },

  // the fake game only: it sets Hero's life to what the test wants
  "logs the hearts again when they change": { fake: true, run: async (game, assert) => {
    game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12 });
    await game.frames(3);
    game.setPlayer({ life: 10 });
    await game.frames(3);
    assert.deepEqual(hearts(game), ["hearts: 3 / 3", "hearts: 2.5 / 3"]);
  } },
} satisfies Tests;
