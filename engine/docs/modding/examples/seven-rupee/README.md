# Seven Rupee

An example of the content stage ([docs/modding/content.md](../../content.md)): a mod that adds to the
game rather than changing it.

- [src/content.ts](src/content.ts) (mod.toml's `content`, compiled by the game as it loads it) runs once while the game starts, before it reads its first file. It declares a new
  item, `Rupee7`: a copy of the blue rupee worth seven, in the purple rupee's colour, with its name and description in
  three languages; and a new actor, `LuckyPot`, a copy of the game's pot, placed in Forest Village (as a child) to drop
  the new rupee.
- [src/main.ts](src/main.ts) gives Hero one seven rupee, once, with `items.grant(":Rupee7", { key: "welcome" })`, and logs the rupee's
  name as the game shows it (`read.actorName(":Rupee7")` of `claysong/content`, permission `content.read`): the text its
  content module made, read back from the game's merged texts.

Its game names are made of its id: `Obj_M37444242_Rupee7` and `Obj_M37444242_LuckyPot` (`M37444242` is the FNV-1a 32 of
`local/seven-rupee`), the same on every PC and at every start. The pot's position is a made-up point near the forest's
other pots: stand where you want one and read `player.state().position` to choose your own.

`Longshot.exe mod test` runs `test/seven.test.ts` in the fake game, which runs the content module, checks the names and the
files the game would make, then the grant.

What a game run has to confirm is in [docs/dev/reference/content.md](../../../../docs/dev/reference/content.md#what-a-game-run-has-to-confirm).

It is TypeScript, laid out as [the guide](../../scripting.md#getting-started) says:
[src/main.ts](src/main.ts) and its tests in `test/*.test.ts`. The game loads `src/` from this folder and
compiles it as it loads it: there is nothing to build.
