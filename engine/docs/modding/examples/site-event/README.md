# Site Event

A mod's own hook site: [sites.toml](sites.toml) names one place in the game's code (the entry of the function a text pane's
letter animation steps in) by a signature, and the mod's script hears it. The example of
[the unsafe tier](../../unsafe.md).

What it shows:

- a `sites.toml` row: the format of the game's own table ([hooks.md](../../../../docs/dev/reference/hooks.md)), its
  signature to find it in any game build and a `builds` entry where it is in one, with the mods' rules (a worker site is
  an event, told at the next frame);
- `listen(site, fn)` and `sites()` of `claysong/hooks`, behind `hooks.unsafe`;
- that such a mod changes the game's code: the Mods tab asks the player to accept its warning, marks it **Unsafe**, and
  the game takes its sites at the next build (Restart to apply). Until then it is held back, and says why.

Its tests ([test/site.test.ts](test/site.test.ts)) reach the site in the fake game (`game.sites.reach`). Run them from
the root of a Claysong checkout (no game needed: they run headless on the game's own engine over a fake game; or
`Longshot.exe mod test` in this folder):

```sh
Longshot.exe mod test docs/modding/examples/site-event
```

It is TypeScript, laid out as [the guide](../../scripting.md#getting-started) says:
[src/main.ts](src/main.ts) and its tests in `test/*.test.ts`. The game loads `src/` from this folder and
compiles it as it loads it: there is nothing to build.

Checked without a build: `Longshot.exe mod check docs/modding/examples/site-event`; found in the game on your PC, its
entry for your build added: `Longshot.exe mod sites port docs/modding/examples/site-event --to <work>/sa/image --write` (it
reads the image an earlier build wrote and sends nothing anywhere).
