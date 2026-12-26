# Memory Viewer

A window that shows the running game's memory as hex, 16 bytes a line, read again each frame; type an address (hex) to
move, Back and On to page. The example of [the unsafe tier](../../unsafe.md).

What it shows:

- `read(address, length)` and `regions()` of `claysong/memory`, behind `memory.read`: a read is a frozen ArrayBuffer
  copy, and a range the game was not given (or Claysong's own) is refused with `MemoryError` and its `reason`;
- that a mod holding raw game data (`memory.read`, `romfs.read`) holds no network permission: the manifest would be
  refused;
- the Mods tab marks it **Unsafe**.

Its tests ([test/viewer.test.ts](test/viewer.test.ts)) map made-up memory in the fake game (`game.memory.map`, `poke`).
Run them from the root of a Claysong checkout (no game needed: they run headless on the game's own engine over a fake
game; or `Longshot.exe mod test` in this folder):

```sh
Longshot.exe mod test docs/modding/examples/memory-viewer
```

It is TSX, laid out as [the guide](../../scripting.md#getting-started) says:
[src/main.tsx](src/main.tsx) and its tests in `test/*.test.ts`. The game loads `src/` from this folder and
compiles it as it loads it: there is nothing to build.
