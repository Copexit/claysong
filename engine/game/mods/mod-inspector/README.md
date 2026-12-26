# Mod inspector (`system/mod-inspector`)

A script system mod: a debugger and profiler of the mods that run. Its guide is
[docs/modding/system-mods.md](../../../docs/modding/system-mods.md#the-mod-inspector).

- `src/main.tsx`: the mod (TSX on `claysong/ui` and `claysong/ui/kit`, its graphs on a `Canvas`). The game compiles it as it loads it.
- `mod.toml`: its id, version, permissions and settings.
- `types/`: the API's types for your editor and TypeScript 7's `tsgo`, written by `Longshot.exe mod types`.

`Longshot.exe mod check --types` checks it, and `Longshot.exe mod test` runs `test/` in the fake game.
