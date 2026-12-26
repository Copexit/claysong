// Enemy HUD: the enemies around Hero with their health, on the HUD, and a count of those defeated. Built on claysong/actors:
// a frozen list of the live actors each frame, filtered events, and handles. (Labels over each enemy in the world are
// docs/modding/examples/enemy-names: this is the HUD's version.) TSX, compiled by the game as it loads it.

import { died, list, spawned } from "claysong/actors";
import { Text, mount, styles, useGame } from "claysong/ui";
import { Badge, Column, Row } from "claysong/ui/kit";
import log from "claysong/log";

const ENEMY = /^Enemy_/;   // (the game names its enemies' actors Enemy_<name>)
const SHOWN = 8;

const s = styles({
  name: { flexGrow: 1 },
  muted: { color: "$muted" },
});

let defeated = 0;
died.on((e) => {
  if (!ENEMY.test(e.type))
    return;
  defeated++;
  log.info(`defeated ${e.type} (${defeated} so far)`);
});

// one event with a filter: the game tells the mod only of this type
spawned.on((e) => log.info(`a Big Octo appeared (${e.key})`), { type: "Enemy_BigOcto" });

/** An enemy as the HUD shows it: its key, its type's name without "Enemy_", its life and maximum. */
interface Enemy {
  key: string;
  type: string;
  life: number;
  maxLife: number | null;
}

/** The enemies with health, as this frame's snapshots: what the HUD shows, compared by value between frames. */
function enemies(): Enemy[] {
  // (the host keeps the enemies only, before any object is made; health is the script's to look at)
  const shown: Enemy[] = [];
  for (const a of list({ typePrefix: "Enemy_" }))
    if (a.life !== null && a.life > 0 && shown.length < SHOWN)
      shown.push({ key: a.key, type: a.type.slice(6), life: a.life, maxLife: a.maxLife });
  return shown;
}
const sameList = (a: Enemy[], b: Enemy[]) =>
  a.length === b.length && a.every((x, i) => x.key === b[i].key && x.life === b[i].life);

function EnemyRow({ enemy }: { enemy: Enemy }) {
  const low = enemy.maxLife && enemy.life * 4 <= enemy.maxLife;
  return (
    <Row gap={8}>
      <Text style={s.name}>{enemy.type}</Text>
      <Badge tone={low ? "danger" : "accent"}>{enemy.maxLife ? `${enemy.life} / ${enemy.maxLife}` : `${enemy.life}`}</Badge>
    </Row>
  );
}

function EnemyHud() {
  const shown = useGame(enemies, sameList);
  const count = useGame(() => defeated);
  return (
    <Column gap={4}>
      {shown.map((enemy) => <EnemyRow key={enemy.key} enemy={enemy} />)}
      <Text style={s.muted}>{`${count} defeated`}</Text>
    </Column>
  );
}

mount(<EnemyHud />, { surface: "hud", region: "top-right", margin: 24 });
