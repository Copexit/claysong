# Expressions

A few seconds after Hero enters a map, his face plays each face animation his animation set has, a second and a half
each, while his body moves at half speed; the mod then counts the animations the game asked for meanwhile.

What it shows:

- **reading what an actor's animation set has** ([Actors](../../actors.md#animations)): `faceNames(actor)` lists the
  face animations as the game's data names them, read when it is called;
- **playing a face** (`expression(actor, name)`, under `actors.animate`): the name is checked against that list, an
  unknown one is an `ArgumentError` naming the ones the actor has;
- **keeping a face** (`setAnimationRules([{ slot: animSlots.face, cancel: true }])`): the game's own face code plays its
  state again at each update, so a rule cancels its plays of the face slot while the mod's faces play; `expression` itself is
  never ruled, and `clearAnimationRules()` gives the slot back;
- **holding a speed** (`setAnimRate(actor, animSlots.body, 0.5)`): set again every frame, after the game put it back
  and before the animation moves, until `clearAnimRate`, the actor going, or the mod stopping;
- **hearing the game's own animations** (the `animated` event, under `actors.read`): one event for each animation the
  game asks of a controller, with the slot, the name, the cross-fade and the speed. `animSlots.body` and the others
  are the slots' stable names.

Its tests ([test/expressions.test.ts](test/expressions.test.ts)) read the fake game's animation controllers from
`game.animation(key)`; `game.setFaces` gives an actor its face animations and `game.playAnimation` makes the game ask for
one. Run them from the root of a Claysong checkout:

```sh
Longshot.exe mod test docs/modding/examples/expressions
```

Nothing is built: the game compiles `src/` as it loads the mod (`entry = "src/main.ts"`), as the fake game does.
