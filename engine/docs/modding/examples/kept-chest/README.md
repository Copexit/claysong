# Kept Chest

An example of the permission `save.flags` ([saved flags](../../content.md#saved-flags)): a chest of the mod's own,
placed in Forest Village, whose done flag the game keeps in the save, so it stays open after a load.

- [src/content.ts](src/content.ts) places the chest and declares `flag({ id: "Chest1", kind: "bool64", saved: true })`,
  the game's own kind for what a placement remembers. Its key goes in the game's sorted flag list, so no offset of the
  save moves.

**Preview**: `has("content.flag.saved")` is false in the game until a run confirms it. The chest's position is made up.

`Longshot.exe mod test docs/modding/examples/kept-chest` checks the flag list's patch the game would make.
