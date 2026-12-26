// Area names, a system mod: a banner at the top of the screen with the name of the place, for a few seconds as Hero
// enters a new area (the names: places.ts). TypeScript, through the public API
// alone: the game's state (state.read), a HUD root (ui.hud) of a Box and its Text, and one setting.
//
// While its setting (area_name_banner, the Gameplay tab, off by default: "store": "options" keeps it in
// longshot_options.ini, its "place" puts its row where it was) is on, the mod reads the game's state each frame (off, it
// runs nothing a frame) and,
// when play begins on a map other than the last one it saw, mounts the map's name at the top centre for 3 seconds; its
// style's exit fades it out over 1 after (UI plays both: no script runs a frame of it). A load screen, a movie and the
// pause screen never show one; the title screen forgets the last map, so a save loaded shows its place. Turning the mod
// off takes the banner down with everything else it made.
//
// The Discord status's {location} names the place as the player's own game does (content.read.mapName, the discord
// system mod), so the English names here are the banner's.

import game, { update } from "claysong/game";
import settings, { changed } from "claysong/settings";
import { Box, Text, mount, styles } from "claysong/ui";
import type { Mounted } from "claysong/ui";
import { areaName } from "./places.ts";

/** Seconds the banner is shown whole, then faded out over. */
const SHOWN_S = 3, FADE_S = 1;

const s = styles({
  // (a dark box as wide as the name, at least 320 and at most 1200 virtual px)
  banner: {
    size: { height: 64 }, minSize: { width: 320 }, maxSize: { width: 1200 }, padding: { left: 48, right: 48 },
    flexDirection: "row", alignItems: "center", justifyContent: "center", borderRadius: 14, background: "#101010b0",
    exit: { opacity: 0, duration: FADE_S, easing: "linear" },
  },
  name: { fontSize: 34, fontWeight: "bold", color: "#ffffff", textWrapMode: "noWrap" },
});

const PLACE = { surface: "hud", id: "banner", title: "Area name", region: "top", anchor: "center", margin: 40 } as const;

let last: string | null = null;   // (the last map play was on; null: none since the title screen)
let shown: Mounted | null = null;

function hide() {
  shown?.unmount();
  shown = null;
}

/** A frame of play's state looked at: the banner for a map play begins on, other than the last. */
function look() {
  const { mode, map } = game.state();
  if (mode === "title")
    last = null;
  if (mode === "title" || mode === "loading")
    hide();
  else if (mode === "play" && map !== null && map !== last) {
    last = map;
    hide();
    const name = areaName(map);
    if (name !== null)
      shown = mount(<Box style={s.banner}><Text style={s.name} maxLines={1}>{name}</Text></Box>, { ...PLACE, for: SHOWN_S });
  }
}

// (the state read each frame only while the setting is on: off, the mod runs nothing a frame, and remembers no map:
// turned on in play, it shows the map play is on)
let watching: { off(): void } | null = null;
function arm() {
  const on = settings.get("area_name_banner") === true;
  if (on && !watching) {
    last = null;
    watching = update.on(look);
  } else if (!on && watching) {
    watching.off();
    watching = null;
    hide();
  }
}
arm();
changed.on("area_name_banner", arm);
