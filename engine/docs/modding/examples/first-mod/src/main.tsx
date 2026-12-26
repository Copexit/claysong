// First Mod: the mod that docs/modding/getting-started.md builds step by step. It writes Hero's hearts to the log when
// they change, and shows them on the HUD, in red at the number of hearts the player chooses in its settings.
// TypeScript with a TSX HUD, compiled by the game as it loads it.

import { update } from "claysong/game";
import player from "claysong/player";
import log from "claysong/log";
import { Text, mount, styles, useGame, useSetting } from "claysong/ui";

// The HUD's looks, made once: a style is a set of properties with a name (docs/modding/ui.md, Styles).
const s = styles({
  hearts: { color: "$ink" },
  low: { color: "$danger", fontWeight: "bold" },
});

// The log. `update` fires once per game frame, where the game's state is read consistently.
let last: number | null = null;

update.on(() => {
  const p = player.state();
  if (!p) {                // no Hero: the title screen, loading
    last = null;
    return;
  }
  if (p.life !== last) {
    log.info(`hearts: ${p.life / 4} / ${p.maxLife / 4}`);   // life is in quarter hearts
    last = p.life;
  }
});

// The HUD, and the setting "warn_at" of mod.toml that turns it red.
function Hearts() {
  // read at each `update`; the component renders again only when the value changes
  const hearts = useGame(() => {
    const p = player.state();
    return p ? { life: p.life, maxLife: p.maxLife } : null;
  });
  const [warnAt] = useSetting("warn_at");   // in hearts: the player changes it in the mod's page of the Mods tab
  if (!hearts)
    return null;   // (nothing shown)
  const low = hearts.life <= warnAt * 4;
  return (
    <Text style={low ? s.low : s.hearts}>
      {hearts.life / 4} / {hearts.maxLife / 4} hearts
    </Text>
  );
}

// On the HUD, in the screen's top-left cell, 24 virtual px from its edges.
mount(<Hearts />, { surface: "hud", region: "top-left", margin: 24 });
