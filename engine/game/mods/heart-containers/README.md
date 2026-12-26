# Heart containers (`system/heart-containers`)

A system mod.

Counts how many of the eight boss heart containers Hero has taken. The game keeps only the pieces of heart Hero holds
now (0 to 3), so Claysong makes the total he found from his hearts, those pieces and this count: it is what
`player.state()`'s `heartPieces` and the Discord status's `{heart_pieces}` show. The containers' ids are read once, the
first time Hero is in play, from the player's own map files (on Claysong's reader thread, 512 actors a frame); their
flags are read every 2 s after. While it is off, or before the ids are read, the pieces of heart are not known.

## Settings and keys

None. No keys.

## API and permissions

- `claysong/romfs`'s `load`, under **`romfs.read`**: the player's own map files, to find the containers' ids. The BYML
  reader is `src/byml.ts`, the count `src/containers.ts`.
- `claysong/game`'s flags, under **`state.read`**: which containers are taken.
- `claysong/player`'s `provideStat("heartContainers")`, under **`state.write`**: gives Claysong the count.
- `claysong/time`, `claysong/log`.

## Sites and hooks

None.

## Testing

```sh
Longshot.exe mod test game/mods/heart-containers
Longshot.exe mod check game/mods/heart-containers
```

## Why it is built in

Claysong's own heart pieces count needs it, in every profile. It was a native mod; `test/parity.test.ts` holds it to the old count.
