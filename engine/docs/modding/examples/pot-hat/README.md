# Pot Hat

A few seconds after Hero enters a map, the nearest pot within 5 m of him goes on his head; the first time he is hurt,
it falls off.

What it shows:

- **attaching** ([Actors](../../actors.md#attaching)): `attach(child, parent, { bone, offset, mode })`
  puts a pot on a bone of Hero's model, the game's own model bind, made at the pot's next update, under
  `actors.write`; Hero can be the parent, never the child;
- **`attached()`** telling whether the attachment still stands (the game may take the pot: Hero lifts it, or it
  breaks), and **`detach()`** ending it;
- **`list({ file, near, nearest })`** finding the nearest pot of one actor file, `Obj_Pot_A_01`: an actor's `type` is
  its life parameters' name, which every pot shares (`Pot`), and its `file` names the kind;
- `"requires"` for the features it cannot do without.

The pot goes **half a metre from the head bone**, not on it: a pot is breakable, and one bound inside Hero's body
breaks there. The first game run that made a bind (2026-11-20, `tests/game-features/attach`) bound a pot to his hand
bone, `Weapon_R`: the game made the bind ("the game's bind made" in the log), and in the same frame the pot died
(damage not Hero's, a green rupee dropped) and the game removed it. `attached()` turns false then, and the host's log
says "an attachment ended (the child died: ...)". Keep a breakable child clear of its parent's body with `offset`, or
attach one that does not break.

The bone's name, `Head`, is the game's data, and the offset is in the bone's own axes: that `y` is up from his head,
and that the pot on it lasts, no game run has confirmed yet. A pot that stays where it was means Hero's model has no
bone of that name. What a run must confirm is in
[docs/dev/reference/actors.md](../../../../docs/dev/reference/actors.md#what-a-game-run-has-to-confirm).

Its tests ([test/hat.test.ts](test/hat.test.ts)) read what is attached from the fake game's `attached`. Run them from
the root of a Claysong checkout:

```sh
Longshot.exe mod test docs/modding/examples/pot-hat
```

Nothing is built: the game compiles `src/` as it loads the mod (`entry = "src/main.ts"`), as the fake game does.
