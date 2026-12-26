// Enemy Names: each enemy's name over its head in the world, with its health, for the enemies within 25 m of Hero.
// Built on <World>, claysong/ui's labels over the world: a World follows an actor itself, every frame, with no script
// running, so this mod only says which enemies have a label. TSX, compiled by the game as it loads it.
//
// And a debug page (a Window mounted on "debug"): Mods > Enemy Names > Open debug page, or its key once the player sets one, shows a table of the
// enemies the mod sees, and with a toggle those it gives no label (too far from Hero, or defeated). It renders only while
// it is open: closed, it costs nothing.

import type { ActorInfo, QuarterHearts } from "claysong";
import { list } from "claysong/actors";
import game from "claysong/game";
import log from "claysong/log";
import player from "claysong/player";
import { Text, Window, World, mount, styles, useGame, useState } from "claysong/ui";
import { Column, Grid, Progress, Row, Toggle } from "claysong/ui/kit";
import type { Mounted } from "claysong/ui";

const ENEMY = /^Enemy_/;

const s = styles({
  // (a label over the world: small, bold, on a dark plate so it reads over any ground)
  name: { fontSize: 18, fontWeight: "bold", color: "$inkBright", background: "#00000099", borderRadius: 4,
    padding: { left: 6, right: 6, top: 1, bottom: 1 } },
  bar: { size: { width: 120, height: 8 } },
  head: { fontWeight: "bold" },
  muted: { color: "$muted" },
});   // (the game names its enemies' actors Enemy_<name>)
const RANGE = 25;          // metres from Hero
const MOST = 32;           // labels at once (a mod may have 64 World roots)
const HEAD = { x: 0, y: 1.5, z: 0 };   // (over an enemy's feet, where its position is)

// A few names read better spelt otherwise than the type's parts; every other type is cut into its words
const NICER: { readonly [part: string]: string } = { ReDead: "ReDead", BigOcto: "Big Octo" };

/** "Enemy_Peahat_Larva" -> "Peahat Larva", "Enemy_DekuBaba" -> "GreatTree Baba" */
function nameOf(type: string): string {
  const bare = type.replace(ENEMY, "");
  if (Object.hasOwn(NICER, bare))
    return NICER[bare];
  return bare.split("_").filter((part) => part !== "")
    .map((part) => Object.hasOwn(NICER, part) ? NICER[part]
      : part.replace(/([a-z])([A-Z0-9])/g, "$1 $2").replace(/([A-Z]+)([A-Z][a-z])/g, "$1 $2").replace(/([0-9])([A-Za-z])/g, "$1 $2"))
    .join(" ");
}

/** The live enemies within RANGE of Hero, nearest first (at most MOST): this frame's snapshots. The host chooses them
    (type, distance, order, count) before any object is made, so the hundreds of other actors in a map cost nothing;
    and whether Hero was there to measure from (for the log's line) */
function nearby() {
  const position = player.state()?.position;
  if (!position)
    return { near: [], hero: false };
  const near = list({ typePrefix: "Enemy_", near: { position, within: RANGE }, nearest: true, limit: MOST })
    .filter((a) => a.life === null || a.life > 0);
  return { near, hero: true };
}

function Label({ enemy }: { enemy: ActorInfo }) {
  const life = enemy.life !== null && enemy.maxLife
    ? <Progress value={enemy.life} max={enemy.maxLife} style={s.bar} tone={enemy.life * 4 <= enemy.maxLife ? "danger" : "accent"} />
    : null;
  return (
    // (occlude "depth": drawn in the scene, so a tree or a pillar in front of the enemy cuts its label at the edge, and a
    // label over an enemy behind a low wall shows above the wall)
    <World at={enemy.actor} offset={HEAD} maxDistance={40} fade={8} occlude="depth">
      <Column gap={4} align="center">
        <Text style={s.name}>{nameOf(enemy.type)}</Text>
        {life}
      </Column>
    </World>
  );
}

// key -> { handle, life, maxLife }: one World root each, mounted when the enemy comes near and unmounted when it goes.
// Each frame costs one list() of at most MOST; a root is sent again only when its enemy's health changes (its place is the host's)
const shown = new Map<string, { handle: Mounted; life: QuarterHearts | null; maxLife: QuarterHearts | null }>();

// ---- the debug page: every enemy the list has, nearest first, and whether it has a label ----

const TABLE_MOST = 64;   // rows at once

/** One line of the table, as text: the selector's value compares them, so a frame where nothing changed renders nothing */
function rowsNow(withHidden: boolean): string[] {
  // (no Hero, as while the game is paused or a map loads: every enemy, distance "?", since none can be labelled then)
  const position = player.state()?.position ?? null;
  const all = list({ typePrefix: "Enemy_", limit: TABLE_MOST }).map((a) => {
    const p = a.position;
    return { a, metres: p && position ? Math.hypot(p.x - position.x, p.y - position.y, p.z - position.z) : Infinity };
  }).sort((x, y) => x.metres - y.metres);
  const rows: string[] = [];
  for (const { a, metres } of all) {
    const labelled = shown.has(a.key);
    if (!labelled && !withHidden && position)
      continue;
    const life = a.life === null ? "?" : `${a.life}/${a.maxLife ?? "?"}`;
    rows.push([nameOf(a.type), metres === Infinity ? "?" : metres.toFixed(1), life, labelled ? "yes" : "no"].join("\t"));
  }
  return rows;
}

function Table({ withHidden }: { withHidden: boolean }) {
  const rows = useGame(() => rowsNow(withHidden));
  const noHero = useGame(() => !player.state());
  const cells = ["Enemy", "Metres", "Health", "Label"].map((h) => <Text key={"h" + h} style={s.head}>{h}</Text>);
  rows.forEach((r, i) => r.split("\t").forEach((c, k) => cells.push(<Text key={i + ":" + k}>{c}</Text>)));
  return (
    <Column gap={12}>
      <Text style={s.muted}>{(rows.length ? `${rows.length} shown` : "None to show.") + (noHero ? " Hero is not in play (paused, or a map loading): distances unknown, no labels." : "")}</Text>
      <Grid columns={4} gap={8}>{cells}</Grid>
    </Column>
  );
}

function Debug() {
  const [open, setOpen] = useState(false);
  const [withHidden, setWithHidden] = useState(false);
  return (
    <Window title="Enemies" onOpen={() => setOpen(true)} onClose={() => setOpen(false)}>
      {open ? (
        <Column gap={16}>
          <Row>
            <Toggle label="Show the enemies without a label" value={withHidden} onChange={setWithHidden}
              help="Those more than 25 m from Hero, or defeated: the labels leave them out." />
          </Row>
          <Table withHidden={withHidden} />
        </Column>
      ) : null}
    </Window>
  );
}
mount(<Debug />, { surface: "debug" });

// What the mod sees, in the log when it changes (looked at once a second): the enemies listed, those near Hero, the labels
// mounted (the host's "mods: world:" line says which of those are drawn, and why the others are not). log.info, so it
// shows outside dev mode too; said only when it changes, so the same line every second never fills the log
const SAY_EVERY = 1;   // seconds
let since = SAY_EVERY;
let said = "";

game.update.on((f) => {
  const { near: now, hero } = nearby();
  const keep = new Set(now.map((a) => a.key));
  for (const [key, label] of shown)
    if (!keep.has(key)) {
      label.handle.unmount();
      shown.delete(key);
    }
  for (const a of now) {
    const was = shown.get(a.key);
    if (!was)
      shown.set(a.key, { handle: mount(<Label enemy={a} />), life: a.life, maxLife: a.maxLife });
    else if (was.life !== a.life || was.maxLife !== a.maxLife) {
      was.handle.update(<Label enemy={a} />);
      was.life = a.life, was.maxLife = a.maxLife;
    }
  }
  since += f && f.dt > 0 ? f.dt : 0;
  if (since >= SAY_EVERY) {
    since = 0;
    const listed = list({ typePrefix: "Enemy_" }).length;   // (every enemy the list has: once a second, not a frame)
    const line = `enemies: listed ${listed}, near ${now.length}, labels ${shown.size}${hero ? "" : " (Hero is not in play)"}`;
    if (line !== said)
      log.info(line), said = line;
  }
});
