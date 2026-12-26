# Camera: the view, for mods

`claysong/camera` lets a mod read the camera the game draws with each frame, and set a view in its place: a photo mode, a
replay camera, a first-person view. The design is the spec's 9.10; [the reference](reference.md#claysongcamera) has every
member; [`photo-mode`](examples/photo-mode) is a worked example. How it works inside the game is
[docs/dev/reference/camera.md](../dev/reference/camera.md).

| Permission | Allows |
|---|---|
| `state.read` | `camera.state()` |
| `camera.write` | `camera.override()` and its handle's setters, `camera.setFovScale()`, `game.pause()`, `claysong/ui`'s `hideGameHud()` |

## Reading the camera

```js
import camera from "claysong/camera";

update.on(() => {
  const c = camera.state();          // null on the title screen and while a map loads
  if (c) log.info(c.position, c.target, c.fov);
});
```

`position` is the eye and `target` the point it looks at, in metres along the game's axes (y up, as Hero's position).
`fov` is the vertical field of view in degrees, after the player's field-of-view setting, or null while the game has not
told it yet. The record is frozen and the
same within a frame. `overridden` is true while a mod's override sets the view (then the record is that view).

## A wider or closer view: camera.setFovScale

```js
import camera from "claysong/camera";

camera.setFovScale(1.5);             // half as wide again as the game's own view
camera.setFovScale(1);               // the game's again
```

`setFovScale(scale)` multiplies the gameplay camera's vertical field of view by `scale` (0.1 to 10), from the next view
the game builds, until the mod sets 1 or stops. It takes no claim: every mod's factor multiplies, and the angle drawn is
kept within 5 to 140 degrees. Only the gameplay view changes; a cutscene's or a conversation's camera keeps its own angle,
and so do portraits, reflections and the UI. The game's own lens applies it, with no script running there, and
`state().fov` reads the angle drawn. An override with a `fov` sets the angle in its place. The built-in Field of view
setting (`game/mods/fov`) is this call and a slider.

## Setting the view: camera.override

```js
const view = camera.override({ fov: 60 });   // starts where the game's camera is
view.setPosition({ x: 1, y: 2, z: 3 });
view.setTarget({ x: 0, y: 1.5, z: 0 });
view.setFov(45);
// ...
view.release();                               // the game's camera is back at its next view
```

- It takes the claim **`camera`**: one mod at a time sets the view. Another mod asking gets `ClaimError`, whose `holder`
  names the mod that has it, and the Mods tab shows who holds it and who was refused. Declare `claims = ["camera"]` in
  `mod.toml`, so two camera mods are found to conflict before the game starts instead of when the player presses a key.
- The view is applied where the game builds its view each frame, after its own camera update: culling, the picture and the
  upscaler follow it. The game's camera keeps running underneath (its collision, lock-on and cutscene cameras), so releasing
  the override, or the mod stopping, gives the game's view back at once.
- It applies in cutscenes too: release it there if your mod should not. Its field of view does not (the game's is kept in
  an event, as with the player's own setting).
- A view far from Hero shows what the game has loaded there, which may be nothing.
- `setTarget` refuses a point on the eye (less than a centimetre away) and `setPosition` an eye on the target; both refuse
  a point more than 100 km from the world's origin; `setFov` takes 5 to 140 degrees. The handle's
  setters after a release throw `StaleHandleError`.
- With no gameplay camera (the title screen, a load) `override` is a `ContextError`, as is a second `override` from a
  mod that holds one already.

Steer it with your own input: an exclusive `input.pad.intercept` that reads the sticks and cancels the draft keeps the
controller from Hero while you fly ([input.md](input.md)), and a `pointer.capture()` gives the mouse while you hold the
camera.

## Rigs: a view on Hero, looked around by the stick

`override(rig)` takes more than a field of view. A rig is data the game works out where it builds its view, every frame,
so a view attached to Hero follows him with no frame of delay and no script runs there:

```js
using view = camera.override({
  attach: "player",                     // the eye on Hero: his feet plus offset, turned with his facing
  offset: { x: 0, y: 1.55, z: 0.15 },   // metres: x to his right, y up, z ahead
  look: "input",                        // yaw and pitch, which the right stick turns
  pitchMin: -70, pitchMax: 70,
  fov: 75,
  blendSeconds: 0.2,                    // eased from the game's view to this one
});
mouse.moved.on(({ dx, dy }) => {        // mouse look: a pointer capture's movement added to the angles
  const a = view.angles();
  view.setAngles(a.yaw - dx * 0.1, a.pitch - dy * 0.1);
});
```

| Field | What | Left out |
|---|---|---|
| `attach` | `"world"`: the eye is where `setPosition` puts it. `"player"`: Hero's feet plus `offset`, turned with his facing; while Hero is not in play the game's view is drawn | `"world"` |
| `offset` | With `"player"`, the eye from Hero's feet in metres (each within 100); `setOffset` moves it | `{ x: 0, y: 1.5, z: 0 }` |
| `look` | `"target"`: at the point `setTarget` sets. `"input"`: along a yaw and pitch the right stick turns (120 degrees a second across and 90 up and down at full tilt, up looks up, as the player holds the stick before any filter) and `setAngles` sets. `"fixed"`: the same angles, which only `setAngles` changes | `"input"` on Hero, else `"target"` |
| `pitchMin`, `pitchMax` | The lowest and highest pitch, from -89 to 89 | -80, 80 |
| `fov` | 5 to 140 degrees | the game's |
| `blendSeconds` | How long the view eases from the game's to the rig's when the override begins, 0 to 5. Releasing is at once | 0 |
| `drivePlayerFacing` | `true`: the game's own camera turns with the view, so the left stick walks Hero where you look and his camera is behind him when you release. The mouse look leaves the game's camera alone meanwhile. It takes hold after the first frames (once the game has built a view of its own). `has("camera.override.drivePlayerFacing")`; Preview: read from the game's code, not seen in a run yet | `false` |
| `collide` | `true`: the eye is kept out of the walls between it and its pivot (Hero at the offset's height on a rig on Hero; the target on a `"target"` rig in the world; another rig is an `ArgumentError`), 0.2 m in front of what a ray from the pivot hits. The ray is cast each frame as `world.ray` casts it, and its answer used from the next, so a wall is felt a frame or two after the eye reaches it. `has("camera.override.collide")` is false while `has("world.ray")` is (no run has shown the game's rays yet) | `false` |
| `roll` | Degrees the view turns about the way it looks, -180 to 180: positive turns its up toward its right, so the horizon tilts the other way (a Dutch angle). `setRoll` changes it; `angles()` reads it. Applied at once, not blended. `has("camera.override.roll")` | 0 |
| `lens` | An off-centre lens, `{ zoom, x, y }` or `{ tile: { grid, col, row } }`: the picture magnified about a point of the game's picture and that point drawn in the middle ([tiled photos](#tiled-photos)). `setLens` changes it, `{}` takes it away. `has("camera.override.lens")` | none |
| `near` | The near plane in metres, 0.01 to 10: nothing closer to the eye is drawn. An eye inside Hero's head wants it just past the head (about 0.2), so the inside of his face is not drawn. The game's is back once the override ends. `has("camera.override.near")`; Preview: read from the game's code, not seen in a run yet | the game's |

- Angles are degrees: the yaw about the world's up from +z toward +x (an actor's yaw), the pitch up from level. A rig
  starts looking where the game's camera looks. `angles()` reads them (for a `"target"` rig, the direction to its
  target); `setAngles` keeps the yaw from -180 up to 180 and holds the pitch to the limits.
- The setters that do not fit the rig are a `ContextError`: `setPosition` on a rig on Hero, `setOffset` on one in the
  world, `setTarget` on one that looks by its angles, `setAngles` on one that looks at a point.
- The game's camera keeps running underneath: the right stick turns it too, and Hero walks by **its** direction, not
  yours, unless `drivePlayerFacing` makes it turn with your view. A first-person mod sets that, and keeps the right
  stick from the game with an exclusive `pad.intercept` (cancel the right stick) so only the view turns.
- An option this game build does not have is a `NotAvailableError`: each has its own feature,
  `has("camera.override.near")` and so on, for a mod that can do without it.
- In the fake game a rig is drawn at once (no blend), on `game.player`'s position and facing; `game.camera.view.near`
  is the rig's near plane (null: the game's) and `game.camera.view.drivesPlayerFacing` its `drivePlayerFacing`, and `game.removed.add("camera.override.near")` makes a build without it. `collide` is there once the test gives
  `game.allowRay(cast)` a world to cast against (the fake casts at once, with no frame of delay).

### Following an actor, or a bone

`view.follow(actor)` (or `camera.follow(view, actor)`) puts the eye on any actor in Hero's place: its feet plus the
rig's `offset`, turned with its facing, worked out where the game builds its view. `setOffset` moves it, `setPosition`
is a `ContextError`. It returns false for an actor the list does not have now; once the actor is gone the game's own
view is drawn until you follow another or release. It needs `actors.read` to have the actor (the recipe below also `actors.spawn` and `actors.write`); `has("camera.follow")`.

A view on a **bone** (Hero's head, for a first-person view) is an actor on that bone, followed:

```js
import { attach, list, setVisible, spawn } from "claysong/actors";
import camera from "claysong/camera";

const hero = list({ type: "Player" })[0];
const key = await spawn({ type: "Obj_Pot", position: hero.position });   // any small actor, made over a few frames
const anchor = key && list({ key })[0]?.actor;
if (anchor) {
  setVisible(anchor, false);
  attach(anchor, hero.actor, { bone: "Head", mode: "position" });       // the game moves it with the head
  const view = camera.override({ look: "input", offset: { x: 0, y: 0.05, z: 0.1 }, near: 0.2, drivePlayerFacing: true });
  view.follow(anchor);
}
```

The anchor is placed by the game's own model bind at its update, so the view is a frame behind the bone. Pick an
anchor with no collision of its own that matters (`actors.attach` says why a breakable one may break).

Not in this version (spec 9.10): a rig's own `bone` (a bone's place read where the game builds the view, with no
frame of delay) and hiding a part of Hero's model. Each needs something of the game Claysong cannot reach yet; the
anchor above stands in for the first, and an eye inside the head with `near` about 0.2 keeps the inside of it from
being drawn for the second.

## Tiled photos

A rig's `lens` draws one part of the view at the screen's size, so a picture larger than the screen is taken a tile at
a time. `tile: { grid: 3, col, row }` is one of 3 x 3 tiles: put side by side they make a picture three times as wide
and as high as the screen. `{ zoom, x, y }` is the same lens by hand: `zoom` 1 to 16, and the point of the game's
picture drawn in the middle, `x` from its middle (0) toward its right edge (0.5), `y` likewise up. The lens's window
stays inside the game's picture: `x` and `y` are at most `0.5 * (1 - 1 / zoom)` either way (an `ArgumentError` past
it), so `zoom` 1 has no room to move and `zoom` 2 a quarter of the picture.

The lens is put on the projection the game hands the renderer, after the game culls: the game culls with its whole
view, and the window stays inside it, so a tile's edges are never missing what the full view shows. Whatever the
renderer works out again from the game's own projection (the scene's depth for an effect, `depthModel`) is of the
whole view, not the tile's. Screen-space effects of the game that work on the
whole picture (its bloom, its depth of field) are worked out per tile, so a seam may show where they spread across
the edge; keep them off, or take tiles with some overlap and blend them. A temporal upscaler (DLSS, FSR) and the
anti-aliasing blend each frame with the ones before: after each change of lens, wait a few frames before taking the
picture (with the game paused nothing else moves, so the frames settle on the new tile).

```js
import camera from "claysong/camera";
import game from "claysong/game";
import gfx from "claysong/gfx";
import time from "claysong/time";

const grid = 3;
const pause = game.pause();
const view = camera.override();   // where the game's camera is
for (let row = 0; row < grid; row++) {
  for (let col = 0; col < grid; col++) {
    view.setLens({ tile: { grid, col, row } });
    await new Promise((settle) => time.after(0.25, settle));   // the upscaler and anti-aliasing settle on it
    await gfx.screenshot({ name: `tile_${row}_${col}` });
  }
}
view.release();
pause.release();
```

`gfx.screenshot` (permission `gfx.capture`) writes each tile to the player's `screenshots/<mod>/` folder; joining them
is the player's (or a tool's) to do. A screenshot is of the picture as it is shown, the mods' effects included and
Claysong's own overlays left out ([gfx](gfx.md#screenshots)).

## Pausing the game and hiding the HUD

```js
import { has, NotAvailableError } from "claysong";
import game from "claysong/game";
import { hideGameHud } from "claysong/ui";

const pause = has("game.pause") ? game.pause() : null;
let hud = null;
try { hud = hideGameHud(); } catch (e) { if (!(e instanceof NotAvailableError)) throw e; }
// ... pause?.release(); hud?.release();
```

Both are handles (released by `release()`, a `using` block's end, or the mod's stop), and both need `camera.write`.

- **`game.pause()`** holds the world still: Hero, the enemies and every other actor, the effects, the sound and the
  game's timers stop, as in the game's own pause, while the 3D keeps being drawn, your script, your UI and your camera
  override keep running. The game runs again when you release it. Several mods may hold it at once (there is no claim):
  the game runs again when the last is released. It works in play and while the game is already paused (its pause
  menu); on the title screen, while a map loads or in a movie it throws `ContextError`. While it holds,
  `game.state().mode` reads `paused` and game time (`after`) stands still.
- **The game's camera keeps running under the pause**, so `camera.state()` and an override work: take the override
  before or after, either way. The right stick still turns the game's own camera around the still world, unless your
  mod keeps the controller with an exclusive `pad.intercept`, as the example does.
- **`hideGameHud()`** hides everything the game draws in 2D: the hearts, the buttons, the map, and its text boxes and
  menus too (it is the game's 2D layer). Your own UI stays. Counted the same way: the HUD is back when the last hide is
  released. It works anywhere, the title screen included.
- 32 pauses and 32 hides at most, all mods together (`LimitError`).

A game build without them says so: `has("game.pause")` is false and `game.pause()` throws `NotAvailableError`, and so
does `hideGameHud()` (Claysong gives both only on the game build whose pause and layers it knows,
[docs/dev/reference/camera.md](../dev/reference/camera.md)). Guard them as above, as the example does, and the photo mode
works there too, flying over a world that goes on.

## Testing a camera mod in the fake game

```js
"P takes the camera": async (game, assert) => {
  game.camera.set({ position: { x: 0, y: 2, z: 5 }, target: { x: 0, y: 2, z: 0 }, fov: 50 });
  game.input.holdKey("P");
  await game.frames(2);
  assert.equal(game.camera.view.overridden, true);
  assert.equal(game.claims.camera, "local/photo-mode");
},
```

`game.camera.set(view)` is the game's camera from then on (`null`: none), `game.camera.view` the view the game would draw
(its `fov` after the mods' `setFovScale`, as the game's lens draws it).
`game.claimHeldBy("camera", "other/mod")` makes another mod hold the camera. `game.paused` and `game.hudHidden` say
whether the mod holds the game still and its HUD hidden; the fake game, like the game, can do both, and
`game.allowPause(false)` and `game.allowHideHud(false)` make it a game build that cannot (or `new FakeGame({ pausable:
false, hudHidable: false })`). The pause needs the game in play, as in the game: `game.enterMap("Field")` first.
