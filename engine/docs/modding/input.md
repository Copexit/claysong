# Input: the controller, for mods

`claysong/input` lets a mod take input of its own (actions the player binds), read the controller as the game reads it,
change what the game reads (a filter), press buttons for the player, rumble the controller, and take the mouse for its own
window or camera. The design is the spec's 9.9; [the reference](reference.md#claysonginput) has every member;
[`turbo-remap`](examples/turbo-remap) and [`photo-mode`](examples/photo-mode) are worked
examples. How it works inside the game is [docs/dev/reference/mods-input.md](../dev/reference/mods-input.md).

| Permission | Allows |
|---|---|
| `input.read` | `action()` (it reads a key) and its events, `pad.state()`, `pointer.capture()` |
| `input.write` | `pad.intercept()`, `press()`, `rumble()`, an action's `consume` |

**A mod never sees the keyboard.** It sees its own actions (held or not), the game's buttons and sticks, and the mouse's
movement only while its own window is open or it holds the camera. It cannot read what the player types, and its input can
never operate the Insert menu or answer a permission prompt.

## Actions: keys and buttons the player binds

Declare a **keybind setting** in `mod.toml`, and ask for its action:

```toml
[[settings]]
id = "turbo"
type = "keybind"
label = "Hold for turbo A"
default = "T"
pad = "zl+zr"
```

```js
import { action } from "claysong/input";

const turbo = action("turbo");                    // an Action handle
turbo.pressed.on((e) => log.info("down at", e.frame));
turbo.released.on(() => log.info("up"));
if (turbo.held()) { /* ... */ }
```

- The key is the setting's value: what the player picks in the mod's settings page (the `Keybind` element's names: `F6`,
  `A`, `Num1`, `Space`...), or the `default`. `pad` is a controller button or a chord, `PadButton` names joined with `+`
  (`"l+r"`, `"minus+rs"`, in any case); the action is held while the key is down or every button of the chord is. A mod
  has at most 16 actions at once, and the mods 64 together (`LimitError`).
- `pressed` and `released` fire once a frame at the most, after `update`, on the frame the action changed.
- `action("turbo", { consume: true })` (needs `input.write`) keeps the chord's buttons from the game while the chord
  holds the action, so ZL+ZR for turbo does not also make Hero do something. The key never reaches the game either way: Claysong's
  own bindings come first, so pick a key the game's controls do not use.
- The game's log names each action's key and chord as the action is made (`mods: you/turbo: action turbo on key T and
  pad zl+zr`) and its first press (`action turbo pressed, its first time (by key T)`): when a key seems to do nothing,
  the log says whether it reached your mod.
- An action is a handle: `turbo.release()`, or the end of a `using` block, ends it.
- Two mods (or one) whose keys or chords are the same both act on them. The Mods tab's **Keybinds** page lists every
  running mod's keybind settings side by side, with Claysong's own keys (the menu's, the game's keyboard controls), marks
  those that share a key or a chord, and rebinds each mod's in place; a key the mod binds another way joins the list as
  an entry of the registry `keybinds`
  ([Claysong's own registries](mods-together.md#claysongs-own-registries)).

## Reading the controller

```js
import { pad } from "claysong/input";

update.on(() => {
  const s = pad.state();          // the same frozen object within a frame
  if (s.buttons.zr && s.left.y > 0.5) { /* ... */ }
});
```

`pad.state()` is the controller as the player holds it (on a mod's first frame there may be none yet: `connected` false), through their own bindings (a keyboard or a mouse as the game sees
them included), **before** any mod's filter or press. Buttons are by `PadButton`'s names; sticks go from -1 to 1 with up and
right positive. `connected` is false when the game sees no controller.

```js
const s = pad.state();
if (s.device === "ps5") { /* show a DualSense's glyphs */ }
if (s.gyro) yaw -= s.gyro.rate.z * dt;     // degrees a second about the controller's z (out of its face)
```

- `device` is the kind of controller the player plays with (`PadDevice`: `console` (a Switch controller), `xbox`, `ps4`, `ps5`, `steamDeck`,
  `keyboard`), as the game's own Auto button prompts tell it: the first controller's by its name and type, `keyboard` with
  none. It is the device's kind, not the player's Button prompts setting. A controller the game does not know is `xbox`.
- `gyro` is the controller's motion as the game is given it for aiming, or `null` while the game is given a controller
  lying still: Motion controls off, no controller with a gyroscope, or the game's window behind another (unless the
  player lets the controller count there). `rate` is how fast it turns, in degrees a second, and `accel` what it feels, in
  G (lying face up and still, `{ x: 0, y: 0, z: -1 }`), both in the controller's own frame: `x` to its right, `y` away from
  the player, `z` out of its face, after the player's Motion sensitivity and Invert motion settings. The fake game's
  `game.input.setPad({ device, gyro })` sets both.

## Changing what the game reads: a filter

```js
pad.intercept((draft) => {
  if (draft.buttons.l && draft.buttons.r) {     // L+R is ZL
    draft.buttons.l = draft.buttons.r = false;
    draft.buttons.zl = true;
  }
  draft.left.x *= -1;                           // mirror the stick
});
```

- The filter runs once a game frame, after the frame's events, with a **draft**: the controller as the player holds it (or
  as the filter before it left it: filters chain in the mods' load order). What it leaves is what the game reads until the
  next frame. `draft.frame`, `draft.connected`, `draft.device` and `draft.gyro` are fixed; no field can be added or removed, and a value of the wrong type
  (a string for a stick) skips the filter for that frame and counts as a fault, as a throw does.
- `draft.cancel()` gives the game nothing this frame: every button up, the sticks at rest. No later filter runs.
- A synchronous filter on the input thread, with no delay, is [system mods only for now](system-mods.md#system-mods-only-for-now).
- **A filter adds up to one frame of delay** to the controller while it is on (script runs only at the frame's serial point;
  the game reads the controller in between). With no filter, the game reads the controller exactly as it always does.
- `intercept` returns a subscription: `off()` ends the filter.
- **Taking the controller away** (a photo mode, a cutscene editor) is `pad.intercept(fn, { exclusive: true })`. It takes the
  claim `input.pad`: the filter runs after every other mod's and has the last word, and another mod asking for the claim
  gets `ClaimError` naming this one. Declare `claims = ["input.pad"]` in `mod.toml` when the mod always takes it, so two
  such mods are found to conflict before the game starts.

## Pressing buttons for the player

```js
import { press } from "claysong/input";
press("a");                        // a tap: 0.1 seconds
press("zl", { seconds: 2 });       // held for two seconds
```

The button is added to what the player holds from the next time the game reads the controller, for its seconds of real
time (0.01 to 60), the control bridge's press for mods. At most 64 presses a frame from one mod, and 256 held at once
by the mods together (`LimitError`). A mod that stops takes
its presses (and its rumble) with it.

## Rumble

```js
import { rumble } from "claysong/input";
rumble({ strength: 0.4, seconds: 0.15 });
```

Played on the player's controller over the game's own rumble (which comes back after it), scaled by the player's Vibration
setting, so nothing when they turned it off. Strength 0 to 1 (0.5 left out), 0.01 to 2 seconds (0.2 left out); more than 10 a second from one mod are
dropped, not refused.

## The mouse: pointer capture

```js
import { pointer } from "claysong/input";
const mouse = pointer.capture();
mouse.moved.on((m) => { yaw -= m.dx * 0.003; pitch -= m.dy * 0.003; });
// ... mouse.release();
```

While the mod has one of its windows open, or holds the camera (`camera.override`), the mouse's movement goes to the
capture's `moved` instead of the game's mouse look (in the mouse's counts, after the player's sensitivity; once a frame,
when it moved). At other times the game keeps it. Never the pointer's position, and nothing while the Insert menu is open.
One capture a mod at once.

## Testing input in the fake game

```js
export default {
  "L and R together reach the game as ZL": async (game, assert) => {
    game.input.setPad({ buttons: { l: true, r: true } });
    await game.frames(1);
    assert.equal(game.input.gameReads.buttons.zl, true);
  },
  "turbo by its key": async (game, assert) => {
    game.input.holdKey("T");
    await game.frames(60);
    assert.equal(game.input.presses.length, 8);
  },
};
```

`game.input.setPad(...)` is what the player holds from then on, `holdKey`/`releaseKey` a key (only actions see keys),
`movePointer(dx, dy)` the mouse; `game.input.gameReads` is what the game reads this frame (after the filters, consumed
buttons and presses), `game.input.presses` and `game.input.rumbles` what the mod did. `game.claimHeldBy("input.pad",
"other/mod")` makes another mod hold a claim.
