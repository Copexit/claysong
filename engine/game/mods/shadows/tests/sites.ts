// Steady sun shadows as handlers in the site runtime (docs/dev/reference/hooks.md#the-site-runtime): the port of
// src/hooks.rs's SteadyFit (fit_basis and square) that measures the site runtime against the native handlers. Its
// state is the thread's scratch: the game fits cascade 0's basis and box one after the other, and a box fitted on a
// thread that did not fit the basis keeps the game's (its rows are not the ones stored there).
//
// The snapshot gives the map's size (`size`, texels a side: 0 keeps the game's fit); the native mod reads it from the
// sun's shadow object at each hit. Fields are guest memory through `fields` (hooks.unsafe): the cascade at x19
// (fitBasis) or x20 (fitBox).
import { fields as maybeFields, handle } from "claysong/sites";

// (the mod holds hooks.unsafe: its handlers have the guest's fields)
const fields = maybeFields!;

type V3 = [number, number, number];

interface Fit {
  held: number;
  under: number;
  anchor: V3;
  axes: [V3, V3];
  sunWas: V3;
  carried: boolean;
  stored: number[] | null;
  sizeWas: number;
}

const BASIS = 0x158;
const NEAR = 0x144;
const FAR = 0x154;
const P00 = 0x318;
const P11 = 0x318 + 0x14;
const VIEW = 0x2e8;
const RESET = 0.99985;

const dot = (a: V3, b: V3): number => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
const cross = (a: V3, b: V3): V3 => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
const f32 = Math.fround;

function floats(base: number, off: number, n: number): number[] | null {
  const out: number[] = [];
  for (let i = 0; i < n; i++) {
    const v = fields.get(base + off + 4 * i, "f32");
    if (v === undefined) return null;
    out.push(v);
  }
  return out;
}

function state(scratch: { fit?: Fit }, size: number): Fit {
  let s = scratch.fit;
  if (!s) {
    s = { held: 0, under: 0, anchor: [0, 0, 0], axes: [[0, 0, 0], [0, 0, 0]], sunWas: [0, 0, 0], carried: false, stored: null, sizeWas: 0 };
    scratch.fit = s;
  }
  if (size !== s.sizeWas) {
    s.held = 0;
    s.under = 0;
    s.carried = false;
    s.stored = null;
    s.sizeWas = size;
  }
  return s;
}

handle("shadow.fitBasis", (a: { cascade: number }, snap: { size: number }, scratch: { fit?: Fit }) => {
  const size = snap.size;
  if (!(size > 0) || a.cascade === 0) return;
  const s = state(scratch, size);
  const row2 = floats(a.cascade, BASIS + 0x20, 3);
  if (!row2) return;
  let z: V3 = [row2[0], row2[1], row2[2]];
  const zl = dot(z, z);
  if (Number.isNaN(zl) || Math.abs(zl - 1) > 1e-3) return;
  const zn = Math.sqrt(zl);
  z = [z[0] / zn, z[1] / zn, z[2] / zn];
  const nr = fields.get(a.cascade + NEAR, "f32");
  const fr = fields.get(a.cascade + FAR, "f32");
  if (nr === undefined || fr === undefined || !(fr > nr && nr >= 0 && fr < 1e4)) return;
  const v = floats(a.cascade, VIEW, 12);
  if (!v) return;
  const target: V3 = [0, 0, 0];
  for (let j = 0; j < 3; j++) {
    target[j] = -(v[j] * v[3] + v[4 + j] * v[7] + v[8 + j] * v[11]) - v[8 + j] * 0.5 * (nr + fr);
    if (Number.isNaN(target[j]) || Math.abs(target[j]) >= 1e6) return;
  }
  const turn = dot(s.sunWas, z);
  const fresh = !s.carried || Number.isNaN(turn) || turn < RESET;
  let x: V3;
  if (fresh) {
    const h = z[0] * z[0] + z[2] * z[2];
    if (Number.isNaN(h) || h <= 1e-4) {
      s.carried = false;
      return;
    }
    x = [z[2] / Math.sqrt(h), 0, -z[0] / Math.sqrt(h)];
  } else {
    let k = cross(s.sunWas, z);
    const sn = Math.sqrt(dot(k, k));
    x = [s.axes[0][0], s.axes[0][1], s.axes[0][2]];
    if (sn > 1e-12) {
      k = [k[0] / sn, k[1] / sn, k[2] / sn];
      const kx = cross(k, x);
      const kd = dot(k, x);
      for (let j = 0; j < 3; j++) x[j] = x[j] * turn + kx[j] * sn + k[j] * kd * (1 - turn);
    }
    const xz = dot(x, z);
    for (let j = 0; j < 3; j++) x[j] -= xz * z[j];
    const xl = Math.sqrt(dot(x, x));
    if (Number.isNaN(xl) || xl <= 0.5) {
      s.carried = false;
      return;
    }
    x = [x[0] / xl, x[1] / xl, x[2] / xl];
  }
  const y = cross(z, x);
  const rows: [V3, V3] = [[f32(x[0]), f32(x[1]), f32(x[2])], [f32(y[0]), f32(y[1]), f32(y[2])]];
  s.axes = [x, y];
  s.sunWas = z;
  if (fresh || s.held <= 0) {
    s.anchor = [target[0], target[1], target[2]];
  } else {
    const d: V3 = [target[0] - s.anchor[0], target[1] - s.anchor[1], target[2] - s.anchor[2]];
    const texel = (2 * s.held) / size;
    for (const r of rows) {
      const step = Math.floor(dot(r, d) / texel + 0.5) * texel;
      for (let j = 0; j < 3; j++) s.anchor[j] += step * r[j];
    }
    const along = dot(z, d);
    for (let j = 0; j < 3; j++) s.anchor[j] += along * z[j];
  }
  s.carried = true;
  const stored: number[] = [];
  for (let k = 0; k < 2; k++) {
    let t = 0;
    for (let j = 0; j < 3; j++) {
      stored.push(rows[k][j]);
      t -= rows[k][j] * s.anchor[j];
    }
    stored.push(f32(t));
  }
  for (let i = 0; i < 8; i++) fields.set(a.cascade + BASIS + 4 * i, "f32", stored[i]);
  s.stored = stored;
});

handle(
  "shadow.fitBox",
  (a: { cascade: number; minX: number; maxX: number; minY: number; maxY: number }, snap: { size: number }, scratch: { fit?: Fit }) => {
    const size = snap.size;
    if (!(size > 0) || a.cascade === 0) return;
    const s = state(scratch, size);
    if (!s.stored) return;
    const now = floats(a.cascade, BASIS, 8);
    if (!now || now.some((v, i) => v !== s.stored![i])) return;
    const near = fields.get(a.cascade + NEAR, "f32");
    const far = fields.get(a.cascade + FAR, "f32");
    const p00 = fields.get(a.cascade + P00, "f32");
    const p11 = fields.get(a.cascade + P11, "f32");
    if (near === undefined || far === undefined || p00 === undefined || p11 === undefined) return;
    if (!(far > near && near >= 0 && far < 1e4 && p00 > 1e-3 && p11 > 1e-3)) return;
    const k2 = 1 / (p00 * p00) + 1 / (p11 * p11);
    const mid = 0.5 * (near + far) * (1 + k2);
    const r = mid >= far ? far * Math.sqrt(k2) : Math.sqrt((far - mid) * (far - mid) + far * far * k2);
    if (!(a.maxX >= a.minX && a.maxY >= a.minY)) return;
    // (the bounds' sums and differences in f32, as the native fit's)
    const need = Math.max(r, f32(a.maxX - a.minX) * 0.5, f32(a.maxY - a.minY) * 0.5);
    const q = Math.ceil((need * 1.01) / 0.5) * 0.5;
    if (!(q > 0 && q < 1e4)) return;
    if (q > s.held) {
      s.held = q;
      s.under = 0;
    } else if (q <= s.held * 0.8) {
      s.under += 1;
      if (s.under >= 90) {
        s.held = q;
        s.under = 0;
      }
    } else {
      s.under = 0;
    }
    const texel = (2 * s.held) / size;
    const cx = Math.floor((0.5 * f32(a.minX + a.maxX)) / texel + 0.5) * texel;
    const cy = Math.floor((0.5 * f32(a.minY + a.maxY)) / texel + 0.5) * texel;
    a.minX = cx - s.held;
    a.maxX = cx + s.held;
    a.minY = cy - s.held;
    a.maxY = cy + s.held;
  },
);
