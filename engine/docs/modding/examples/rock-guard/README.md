# Rock Guard

Whatever an Octorok hits Hero with, the rocks it spits or itself, takes half as much, and the mod's log says what hit
him and who threw it.

What it shows:

- a damage rule's `where.source` ([Rules](../../rules.md#who-dealt-a-hit-wheresource)): `owner` names who threw
  or shot what hit (the Octorok, for its rock), `type` what hit (the rock, or the attacker itself for a blow);
- `actors.damaged`'s `sourceType` and `ownerType` (and their keys), filtered to Hero's hits with `{ type: "Player" }`.

Its tests ([test/guard.test.ts](test/guard.test.ts)) deal hits with the fake game's `damage({ source, owner })`. Run them
from the root of a Claysong checkout:

```sh
Longshot.exe mod test docs/modding/examples/rock-guard
```

Which actor a hit names in the game, and who the game says threw it, is read from the game's own links at each hit:
not confirmed by a game run yet.
