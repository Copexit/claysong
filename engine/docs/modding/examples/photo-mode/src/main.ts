// Photo Mode: press P (or Minus with the right stick pressed in) to stop the game's camera where it is and fly your own;
// press it again to give it back. Built on claysong/camera and claysong/input (docs/modding/camera.md):
//
//  - camera.override() takes the claim `camera` (declared in mod.toml, so no other mod's camera can take it);
//  - an exclusive pad filter (the claim `input.pad`) keeps the controller from Hero while the photo mode is on, and reads
//    the sticks to fly: left stick moves, right stick (or the mouse, through a pointer capture) turns, the D-pad's up and
//    down change the field of view;
//  - game.pause() holds the world still (Hero, the enemies, the effects and the game's timers; the camera override keeps
//    flying) and the UI's hideGameHud() hides the game's HUD, both counted with any other mod's. A game build without
//    them says so (has("game.pause") is false, hideGameHud throws NotAvailableError): the photo mode works there too,
//    flying over a world that goes on.
//  - the D-pad's left and right roll the view (a Dutch angle), and two more keys take a picture: gfx.screenshot saves
//    the frame to the player's screenshots folder, and the big one takes it as 2 x 2 tiles through the camera's lens,
//    each tile at the screen's size, for a picture twice as wide and as high (docs/modding/camera.md#tiled-photos).
//
// Everything it takes is released on the way out, and by the game if the mod stops.

import { has, NotAvailableError } from "claysong";
import type { CameraOverride, Handle, Subscription, Vec3 } from "claysong";
import camera from "claysong/camera";
import game, { update } from "claysong/game";
import { action, pad, pointer } from "claysong/input";
import gfx from "claysong/gfx";
import log from "claysong/log";
import { hideGameHud } from "claysong/ui";

const SPEED = 4;            // metres a second
const TURN = 1.6;           // radians a second at full stick
const MOUSE_TURN = 0.003;   // radians a count
const ROLL = 45;            // degrees a second on the D-pad's left and right
const SETTLE = 20;          // frames a tile waits for the upscaler and the anti-aliasing to settle on it
const photo = action("photo");
const shot = action("shot");
const bigShot = action("big_shot");

/** What the photo mode holds while it is on: the camera's override, every handle and subscription it took (released in
 *  the reverse order), where the eye is and which way it looks, and what the sticks said at the last read. */
interface PhotoMode {
  view: CameraOverride;
  held: (Handle | Subscription)[];
  stick: { lx: number; ly: number; rx: number; ry: number; up: boolean; down: boolean; left: boolean; right: boolean };
  eye: { x: number; y: number; z: number };
  yaw: number;
  pitch: number;
  fov: number;
  roll: number;
  /** A big shot under way: the tiles still to take, and the frames the one set now waits. */
  tiles: { left: { col: number; row: number }[]; wait: number; name: string; taking: boolean } | null;
}

let on: PhotoMode | null = null;

function lookFrom(eye: Vec3, yaw: number, pitch: number): Vec3 {
  return { x: eye.x - Math.sin(yaw) * Math.cos(pitch), y: eye.y + Math.sin(pitch), z: eye.z - Math.cos(yaw) * Math.cos(pitch) };
}

function enter() {
  const now = camera.state();
  if (!now)
    return log.info("photo mode: no camera to take now");
  const held: (Handle | Subscription)[] = [];
  const view = camera.override();   // (ClaimError if another mod's camera holds it; the mod's claims keep that off)
  held.push(view);
  if (has("game.pause"))
    held.push(game.pause());         // (after the override: the view is the mod's from the frame the world stops)
  try {
    held.push(hideGameHud());
  } catch (err) {
    if (!(err instanceof NotAvailableError))
      throw err;
  }
  const stick = { lx: 0, ly: 0, rx: 0, ry: 0, up: false, down: false, left: false, right: false };
  held.push(pad.intercept((draft) => {
    stick.lx = draft.left.x, stick.ly = draft.left.y, stick.rx = draft.right.x, stick.ry = draft.right.y;
    stick.up = draft.buttons.dpadUp, stick.down = draft.buttons.dpadDown;
    stick.left = draft.buttons.dpadLeft, stick.right = draft.buttons.dpadRight;
    draft.cancel();   // (Hero sees nothing while the photo mode flies)
  }, { exclusive: true }));
  const mouse = pointer.capture();
  held.push(mouse);
  const p = now.position, t = now.target;
  const dx = p.x - t.x, dy = p.y - t.y, dz = p.z - t.z;
  const state: PhotoMode = { view, held, stick, eye: { ...p }, yaw: Math.atan2(dx, dz),
    pitch: -Math.atan2(dy, Math.hypot(dx, dz)), fov: now.fov ?? 50, roll: 0, tiles: null };
  on = state;
  mouse.moved.on((m) => {
    state.yaw -= m.dx * MOUSE_TURN;
    state.pitch = Math.max(-1.5, Math.min(1.5, state.pitch - m.dy * MOUSE_TURN));
  });
  log.info("photo mode: on");
}

function leave(state: PhotoMode) {
  for (const h of state.held.reverse())
    h[Symbol.dispose]();   // (a handle's release, a subscription's off: the same for both)
  on = null;
  log.info("photo mode: off");
}

photo.pressed.on(() => (on ? leave(on) : enter()));

/** The picture's name: the time it was taken, to the millisecond, so none is written over. */
const named = () => `photo-${new Date().toISOString().replace(/[^0-9]/g, "").slice(0, 17)}`;

shot.pressed.on(() => {
  if (on && has("gfx.screenshot"))
    gfx.screenshot({ name: named() }).then((path) => log.info(path ? `photo mode: saved ${path}` : "photo mode: not saved"));
});

bigShot.pressed.on(() => {
  if (!on || on.tiles || !has("gfx.screenshot") || !has("camera.override.lens"))
    return;
  const left = [{ col: 0, row: 0 }, { col: 1, row: 0 }, { col: 0, row: 1 }, { col: 1, row: 1 }];
  on.tiles = { left, wait: SETTLE, name: named(), taking: false };
  on.view.setLens({ tile: { grid: 2, ...left[0]! } });
});

/** A big shot's step: once its tile has settled, its picture asked for; once that is taken, the next tile set (none
 *  left: the lens taken away). The lens stays until the picture is written: the frame it is of comes after the ask. */
function tileStep(state: PhotoMode) {
  const t = state.tiles!;
  if (t.taking || --t.wait > 0)
    return;
  const { col, row } = t.left.shift()!;
  t.taking = true;
  gfx.screenshot({ name: `${t.name}-r${row}c${col}` }).then((path) => {
    log.info(`photo mode: tile r${row}c${col} ${path ?? "not saved"}`);
    t.taking = false;
    const next = t.left[0];
    if (next) {
      state.view.setLens({ tile: { grid: 2, ...next } });
      t.wait = SETTLE;
    } else {
      state.view.setLens({});
      state.tiles = null;
    }
  });
}

update.on((f) => {
  if (!on)
    return;
  const s = on.stick;
  on.yaw -= s.rx * TURN * f.dt;
  on.pitch = Math.max(-1.5, Math.min(1.5, on.pitch + s.ry * TURN * f.dt));
  const fx = -Math.sin(on.yaw), fz = -Math.cos(on.yaw);   // (forward on the ground)
  on.eye.x += (fx * s.ly - fz * s.lx) * SPEED * f.dt;
  on.eye.z += (fz * s.ly + fx * s.lx) * SPEED * f.dt;
  if (s.up || s.down)
    on.view.setFov(on.fov = Math.max(5, Math.min(140, on.fov + (s.up ? -30 : 30) * f.dt)));
  if ((s.left || s.right) && has("camera.override.roll"))
    on.view.setRoll(on.roll = Math.max(-180, Math.min(180, on.roll + (s.right ? ROLL : -ROLL) * f.dt)));
  if (on.tiles)
    tileStep(on);
  on.view.setPosition(on.eye);
  on.view.setTarget(lookFrom(on.eye, on.yaw, on.pitch));
});
