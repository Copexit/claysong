# Magic Item

An example of a new item with a behaviour of its own ([docs/modding/content.md](../../content.md) and
[docs/modding/behaviour.md](../../behaviour.md)).

- [src/content.ts](src/content.ts) declares the **Shock Stone**, `Obj_Mf4405914_ShockStone`: a copy of the game's
  bomb, with its name and description, placed in Forest Village (as a child), and the scripted component
  `magic-item.Shockwave` on every one (`scripts`).
- [src/shockwave.ts](src/shockwave.ts) is that component: when Hero lifts a stone (`onLifted`, the liftable's state),
  every enemy within eight metres is thrown back (`setVelocity`), and the stone counts its uses in its state.
- [src/main.ts](src/main.ts) imports it, which declares it.

`Longshot.exe mod test` runs [test/magic-item.test.ts](test/magic-item.test.ts) in the fake game. A copy of a bomb still
behaves as a bomb (its fuse, its blast): what the game does with the copy is for a game run to show
([docs/dev/reference/actor-components.md](../../../../docs/dev/reference/actor-components.md#what-a-game-run-has-to-confirm)).

There is nothing to build: the game compiles `src/` as it loads it, as the fake game does in the tests.
