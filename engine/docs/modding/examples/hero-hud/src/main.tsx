// Hero HUD: Hero's hearts and rupees on the HUD, his rupees again over his head in the world, and a window that lists
// each change of rupees, with a button that clears it, shown and hidden by a key the player binds (F7 at first). The
// example of docs/modding/ui.md, in TSX: src/main.tsx is the file the game runs: it compiles the TSX itself as it
// loads it.

import { List, Text, Window, World, mount, styles, useEffect, useGame, useRef, useState } from "claysong/ui";
import { Badge, Button, Column, Row } from "claysong/ui/kit";
import { action } from "claysong/input";
import player from "claysong/player";
import log from "claysong/log";

const s = styles({
  ink: { color: "$ink" },
  low: { color: "$danger", fontWeight: "bold" },
  muted: { color: "$muted" },
  grow: { flexGrow: 1 },
  // (the log's list: its height is the rows it shows at once, the rest scrolled)
  list: { size: { height: 200 } },
  // (the label over Hero: small, on a dark plate, so it reads over any ground)
  over: { color: "$ink", fontSize: 18, background: "#000000a0", borderRadius: 6,
    padding: { left: 8, right: 8, top: 2, bottom: 2 } },
});

interface Hero {
  life: number;
  maxLife: number;
  rupees: number;
}
const sameHero = (a: Hero | null, b: Hero | null) => a === b || (a !== null && b !== null && a.life === b.life
  && a.maxLife === b.maxLife && a.rupees === b.rupees);

/** Hero's hearts and rupees, or null when there is no Hero (the title screen, loading). */
function useHero() {
  // read at each `update`; the components that use it render again only when one of the three changes
  return useGame((): Hero | null => {
    const p = player.state();
    return p ? { life: p.life, maxLife: p.maxLife, rupees: p.rupees } : null;
  }, sameHero);
}

function Hearts({ life, maxLife }: { life: number; maxLife: number }) {
  const low = life <= 4;   // (quarter hearts: one heart or less)
  return <Text style={low ? s.low : s.ink}>{`${life / 4} / ${maxLife / 4} hearts`}</Text>;
}

function HeroHud() {
  const hero = useHero();
  if (!hero)
    return null;
  return (
    <Row gap={12} align="center">
      <Hearts life={hero.life} maxLife={hero.maxLife} />
      <Badge tone="accent">{`${hero.rupees} rupees`}</Badge>
    </Row>
  );
}

/** Hero's rupees over his head: a World root at his point, moved when he moves a tenth of a metre or more. */
function OverHero() {
  const hero = useHero();
  const at = useGame(() => {
    const p = player.state()?.position;
    return p ? { x: Math.round(p.x * 10) / 10, y: Math.round(p.y * 10) / 10, z: Math.round(p.z * 10) / 10 } : null;
  }, (a, b) => a === b || (a !== null && b !== null && a.x === b.x && a.y === b.y && a.z === b.z));
  if (!hero || !at)
    return null;
  return (
    <World at={at} offset={{ x: 0, y: 2, z: 0 }} maxDistance={40} occlude="fade">
      <Text style={s.over}>{`${hero.rupees}`}</Text>
    </World>
  );
}

interface Change {
  id: number;
  delta: number;
  total: number;
}

function RupeeLog() {
  const hero = useHero();
  const rupees = hero ? hero.rupees : null;
  const [changes, setChanges] = useState<Change[]>([]);
  const last = useRef<number | null>(null);
  const nextId = useRef(1);
  // after each frame's batch: a change of rupees becomes an entry (the first value seen is not a change)
  useEffect(() => {
    if (rupees !== null && last.current !== null && rupees !== last.current) {
      const entry = { id: nextId.current++, delta: rupees - last.current, total: rupees };
      setChanges((list) => [entry, ...list].slice(0, 50));
    }
    last.current = rupees;
  }, [rupees]);
  const summary = changes.length === 0 ? "No change yet" : changes.length === 1 ? "1 change"
    : `${changes.length} changes`;
  return (
    <Window title="Rupees" width={420} onClose={() => log.info("rupee log closed")}>
      <Column gap={8}>
        <Text style={s.muted}>{summary}</Text>
        <List
          items={changes}
          itemSize={40}
          style={s.list}
          keyOf={(c) => c.id}
          render={(c) => (
            <Row gap={8} align="center">
              <Text style={s.grow}>{`${c.delta > 0 ? "+" : ""}${c.delta}`}</Text>
              <Badge tone={c.delta > 0 ? "accent" : "danger"}>{`${c.total}`}</Badge>
            </Row>
          )}
          onPress={(c) => log.info(`change ${c.id}: ${c.delta}`)}
        />
        <Button label="Clear" disabled={changes.length === 0} onPress={() => setChanges([])}>
          <Text>Clear</Text>
        </Button>
      </Column>
    </Window>
  );
}

mount(<HeroHud />, { surface: "hud", region: "top-left", margin: 24 });
mount(<OverHero />, { surface: "world" });

// The rupee log starts closed. Its key (the keybind setting "rupee_log": F7 until the player picks another in the mod's
// settings) shows it and hides it. Opened, it leaves the game its input (no focus: true): the player clicks it to use it,
// and clicks outside it to play on with it open. When the player closes it (its close box, Esc), it is closed already:
// onClose only hears it, and isOpen is false, so the key opens it again.
export const rupeeLog = mount(<RupeeLog />, { open: false });
action("rupee_log").pressed.on(() => {
  if (rupeeLog.isOpen)
    rupeeLog.close();
  else
    rupeeLog.open();
});
