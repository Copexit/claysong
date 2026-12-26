# Turbo Remap

An example of `claysong/input` ([the input guide](../../input.md)): a filter that remaps L+R to ZL and
flips the left stick while the D-pad's down is held, and an action (the keybind setting `turbo`: the T key, or ZL+ZR)
that taps A eight times a second while held, with `consume` so its chord does not also reach Hero.

```sh
Longshot.exe mod test docs/modding/examples/turbo-remap
```

It is TypeScript, laid out as [the guide](../../scripting.md#getting-started) says:
[src/main.ts](src/main.ts) and its tests in `test/*.test.ts`. The game loads `src/` from this folder and
compiles it as it loads it: there is nothing to build.

Permissions: `input.read` and `input.write`.
