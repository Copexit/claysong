// Sparkline: the frame time of the last 4 s as bars and a line that slide by real time. React-like rendering builds
// the box once; the plot is a Canvas the script draws itself (useCanvas: redraw, one call, no render) from typed
// arrays (bars, polyline: handed to the game whole), only when a new column comes. The game slides it every present
// by its drift, so it moves smoothly at any frame rate with no script a frame.

import stats from "claysong/stats";
import { every } from "claysong/time";
import { Box, Canvas, mount, useCanvas } from "claysong/ui";
import type { StatsHistory } from "claysong";
import type { CanvasHandle } from "claysong/ui";

const W = 256, H = 48, COLS = 64, CW = W / COLS, TOP_MS = 50;
// (the 64 shown, one sliding out at the left and one waiting past the right edge: drawn a column past each side)
const KEEP = COLS + 2;

const at = new Float64Array(KEEP), ms = new Float32Array(KEEP);
// (the bars' heights and the line's ys: read when the drawing is sent, after redraw's function returns)
const hs = new Float32Array(KEEP), ys = new Float32Array(KEEP);
let n = 0, since = 0, slot = 62.5, newest = 0;
let canvas: CanvasHandle | null = null;

/** The read's columns merged by their slots' starts: the newest replaced as it filled, new ones after, the oldest
 *  let go past KEEP. True when any changed. */
function merge(h: StatsHistory): boolean {
  const hAt = new Float64Array(h.at), hMs = new Float32Array(h.ms);
  let changed = false;
  for (let k = 0; k < h.count; k++) {
    if (n && at[n - 1] === hAt[k]) {
      changed ||= ms[n - 1] !== hMs[k];
      ms[n - 1] = hMs[k];
    } else if (!n || hAt[k] > at[n - 1]) {
      if (n === KEEP) {
        at.copyWithin(0, 1), ms.copyWithin(0, 1), n--;
      }
      at[n] = hAt[k], ms[n] = hMs[k], n++;
      changed = true;
    }
  }
  return changed;
}

/** The strip's columns before it is anchored again: one drift from its origin slides it this many columns, the redraws
 *  between drawing further along it (no render a column, as a browser's canvas scrolled by a transform). */
const SPAN = 1000;

function Plot({ origin, slot }: { origin: number; slot: number }) {
  canvas = useCanvas();
  // (a strip SPAN + 3 columns wide from a column left of the box, sliding left a column a slot from its origin's slot)
  return <Box style={{ size: { width: W, height: H }, overflow: "clip", borderRadius: 6, background: "#00000060" }}>
    <Box style={{ position: "absolute", inset: { left: -CW, top: 0 },
      ...(origin ? { drift: { x: -CW / slot * 1000, since: origin } } : {}) }}>
      <Canvas canvas={canvas} style={{ size: { width: W + (SPAN + 3) * CW, height: H } }} />
    </Box>
  </Box>;
}

let origin = 0;
const root = mount(<Plot origin={0} slot={62.5} />, { surface: "hud", region: "top-left", margin: 16 });

every(0.05, () => {
  stats.frame("graph", false);   // (the renderer measures the columns while a read asks)
  const h = stats.history(since, false);
  if (!h || !h.count || !merge(h))
    return;
  since = h.next, slot = h.slotMs, newest = at[n - 1];
  const done = n - 1;   // (the newest still fills: not drawn)
  for (let i = 0; i < done; i++) {
    hs[i] = Math.min(ms[i], TOP_MS) / TOP_MS * H;
    ys[i] = H - hs[i];
  }
  // (anchored again only when the strip is used up: one render in SPAN columns)
  if (!origin || (newest - origin) / slot > SPAN - KEEP) {
    origin = newest;
    root.update(<Plot origin={origin} slot={slot} />);   // (the new drift first: the redraw goes in the same batch)
  }
  // (the last complete column one past the box's right edge at the filling one's start: further along the strip by
  //  the columns since the origin)
  const x0 = (KEEP - done) * CW + Math.round((newest - origin) / slot) * CW;
  canvas!.redraw((d) => {
    d.bars([hs], { n: done, x0, w: CW, floor: H, scale: 1, colors: ["#4a7fd9a0"] });
    d.polyline(null, ys, { n: done, x0: x0 + CW / 2, dx: CW, color: "#82f096", lineWidth: 2 });
  });
});
