# Photo Mode

An example of `claysong/camera` with `claysong/input` ([the camera guide](../../camera.md)): the keybind
setting `photo` (P, or Minus with the right stick pressed in) takes the camera where it is under the claim `camera`, keeps
the controller from Hero with an exclusive pad filter (the claim `input.pad`), and flies: the left stick moves, the right
stick or the mouse (a pointer capture) turns, the D-pad's up and down change the field of view and its left and right
roll the view. `shot` (O, or Y) saves the frame to the player's screenshots folder (`gfx.screenshot`), and `big_shot`
(I, or X) takes it as 2 x 2 tiles through the camera's lens, each at the screen's size, for a picture twice as wide and
as high ([tiled photos](../../camera.md#tiled-photos)). Pressing `photo` again gives
everything back. It also holds the game still (`game.pause`: Hero, the enemies, the effects and the game's timers stop
while the camera flies) and hides the game's HUD (`hideGameHud`); on a game build without them it flies over a world
that goes on, and its tests show both.

```sh
Longshot.exe mod test docs/modding/examples/photo-mode
```

It is TypeScript, laid out as [the guide](../../scripting.md#getting-started) says:
[src/main.ts](src/main.ts) and its tests in `test/*.test.ts`. The game loads `src/` from this folder and
compiles it as it loads it: there is nothing to build.

Permissions: `state.read`, `input.read`, `input.write`, `camera.write`, `gfx.capture`. Claims: `camera`.
