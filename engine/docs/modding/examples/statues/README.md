# Statues

A few seconds after Hero enters a map, the enemies within 15 m of him stand still for five seconds, drawn as they
stood, and Hero tilts his head at them until they move again.

What it shows:

- **holding an actor still** ([Actors](../../actors.md#holding-an-actor-still)): `freeze(actor, true)` makes the game
  skip the actor's whole update from its next frame (its behaviour, movement and animation) while it is still drawn in
  its last pose, under `actors.write`; `freeze(actor, false)` lets it go. Not Hero;
- **posing bones** ([Actors](../../actors.md#posing)): `setPose(hero, [{ bone, rotation }, ...])` turns bones of his
  model on top of his animation, all in one frame, every frame until `clearPose`, under `actors.pose` (a permission of its own, low: it
  changes only the picture). Hero may be posed;
- both end by themselves when the mod stops, and with the actors' map.

`head` and `spine` are the API's aliases for Hero's main bones; `pose(hero)` lists the bones of his model, with their
names (the game's data), aliases and parents.
A name the model lacks is left out (the log says so once).

Its tests ([test/statues.test.ts](test/statues.test.ts)) read the fake game's skeletons and holds from
`game.bones(key)`. Run them from the root of a Claysong checkout:

```sh
Longshot.exe mod test docs/modding/examples/statues
```

Nothing is built: the game compiles `src/` as it loads the mod (`entry = "src/main.ts"`), as the fake game does.
