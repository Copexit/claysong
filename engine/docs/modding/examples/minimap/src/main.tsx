// Minimap: a small map on the HUD, drawn on a Canvas: Hero in the middle, the enemies around him as red dots and the other
// actors as grey ones, north up. Under it a badge (an Image of the mod's own PNG, images/badge.png) with the number of
// enemies near, and an Icon. TSX, compiled by the game as it loads it.
//
// The map is drawn again only when what it shows moved by a pixel or more: useGame's selector returns the dots already
// placed, and its equality compares them, so a still scene costs nothing a frame.

import { list } from "claysong/actors";
import player from "claysong/player";
import { Canvas, Icon, Image, Text, mount, styles, useGame } from "claysong/ui";
import { Column, Row } from "claysong/ui/kit";

const SIZE = 200;              // the map's side, virtual px
const RANGE = 30;              // metres from Hero to the map's edge
const SCALE = (SIZE / 2 - 8) / RANGE;
const ENEMY = /^Enemy_/;

const s = styles({
  map: { size: { width: SIZE, height: SIZE } },
  badge: { size: { width: 32, height: 32 } },
  danger: { color: "$danger" },
  muted: { color: "$muted" },
  icon: { fontSize: 24 },
});

/** A dot: [x, y, kind] in the map's px (kind 0 an enemy, 1 another actor). */
type Dot = [x: number, y: number, kind: 0 | 1];

/** The dots to draw this frame, within range; null with no Hero */
function dots(): Dot[] | null {
  const hero = player.state();
  if (!hero || !hero.position)
    return null;
  const out: Dot[] = [];
  for (const a of list()) {
    if (!a.position || a.type === "Player")
      continue;
    const dx = a.position.x - hero.position.x, dz = a.position.z - hero.position.z;
    if (dx * dx + dz * dz > RANGE * RANGE)
      continue;
    // (north up: the game's -z; rounded to the pixel, so a dot that did not move a pixel draws nothing again)
    out.push([Math.round(SIZE / 2 + dx * SCALE), Math.round(SIZE / 2 + dz * SCALE), ENEMY.test(a.type) ? 0 : 1]);
  }
  return out;
}
const sameDots = (a: Dot[] | null, b: Dot[] | null) => a === b || (a !== null && b !== null && a.length === b.length &&
  a.every((d, i) => d[0] === b[i][0] && d[1] === b[i][1] && d[2] === b[i][2]));

function Minimap() {
  const shown = useGame(dots, sameDots);
  if (!shown)
    return null;
  const enemies = shown.filter((d) => d[2] === 0).length;
  return (
    <Column gap={8} align="center">
      <Canvas
        style={s.map}
        onDraw={(d) => {
          d.circle({ x: SIZE / 2, y: SIZE / 2, r: SIZE / 2 - 2, fill: "#000000a0", stroke: "$accent", lineWidth: 2 });
          d.line({ x1: SIZE / 2, y1: 8, x2: SIZE / 2, y2: 20, color: "$muted" });   // (north)
          d.text("N", { x: SIZE / 2, y: 20, size: "small", align: "center", color: "$muted" });
          for (const [x, y, kind] of shown)
            d.circle({ x, y, r: kind === 0 ? 5 : 3, fill: kind === 0 ? "$danger" : "#c0c0c0" });
          d.path({ points: [[SIZE / 2, SIZE / 2 - 8], [SIZE / 2 + 6, SIZE / 2 + 6], [SIZE / 2 - 6, SIZE / 2 + 6]],
            closed: true, fill: "$accent" });   // (Hero)
        }}
      />
      <Row gap={8} align="center">
        <Image src="images/badge.png" style={s.badge} />
        <Text style={enemies ? s.danger : s.muted}>{`${enemies} near`}</Text>
        <Icon name={enemies ? "warning" : "check"} tint={enemies ? "$danger" : "$accent"} style={s.icon} />
      </Row>
    </Column>
  );
}

mount(<Minimap />, { surface: "hud", region: "bottom-right", margin: 24 });
