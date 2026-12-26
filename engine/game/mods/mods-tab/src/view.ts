// The Mods tab's texts and rules, apart from the drawing: a mod's name, its switch's words, its help on the list and
// its page, the list's own lines (the reload of the map, Restart now, Safe start), About, the HUD page's places. Pure,
// so the drawing (main.tsx) and the tests read the same. The texts are the old drawing's (gpu/vk/vk_menu.cpp draw_mods)
// and the loader's (a row's detail, note, state, warning and changes). The tab's own words are in the menu's language
// (claysong/i18n: strings/<lang>.json, keyed by the English, `{name}` a part filled in); the loader's are as it says them.

import { t } from "claysong/i18n";
import type { ModsHostMod, ModsHostTab } from "claysong/mods-host";

/** A page of the tab. */
export type Page =
  | { readonly kind: "list" }
  | { readonly kind: "mod"; readonly id: string }
  | { readonly kind: "permissions"; readonly id: string }
  | { readonly kind: "keybinds" }
  | { readonly kind: "commands" }
  | { readonly kind: "command"; readonly index: number }
  | { readonly kind: "hud" };

export const LIST: Page = { kind: "list" };

/** The page Back goes up to; null from the list (the menu closes). */
export function up(p: Page): Page | null {
  switch (p.kind) {
    case "list": return null;
    case "permissions": return { kind: "mod", id: p.id };
    case "command": return { kind: "commands" };
    default: return LIST;
  }
}

/** A row's name: its page's, else its folder under the mods folder, else its id. */
export function modName(r: ModsHostMod): string {
  if (r.page && r.page.name)
    return r.page.name;
  return r.folder || r.id;
}

/** What a mod's switch line says: on or off, waiting for permissions, not loaded, faulted. */
export function statusText(r: ModsHostMod): string {
  if (!r.enabled)
    return t("Off");
  switch (r.page?.status) {
    case "waiting": return t("On, waits for permissions");
    case "stopped": return t("On, stopped");
    case "failed": return t("On, its start failed");
    case "notLoaded": case "cannot": return t("On, not loaded");
    default: return t("On");
  }
}

export const join = (...parts: string[]): string => parts.map((p) => p.trim()).filter((p) => p !== "").join("\n\n");

/** A mod's help on the list and its page's switch: what it is, by whom, and what its keys do. */
export function modHelp(listBad: boolean, r: ModsHostMod, offAsked: string | null, onPage: boolean): string {
  let help = r.detail;
  if (r.page && r.page.author)
    help += ` ${t("By {author}.", { author: r.page.author })}`;
  let hint = r.note ? `${r.note} ` : "";
  if (offAsked === r.id)
    hint = `${t("Turning it off stops {mods} too: they need it. Off again turns them all off.", { mods: r.dependents.join(", ") })} `;
  else if (r.asks && r.warning)
    hint += `${r.warning} ${onPage ? t("Accept turns it on.") : t("Its page's Accept accepts it.")} `;
  else if (r.build)
    hint += `${t("It waits for a build of the game (Claysong Builder).")} `;
  if (onPage)
    hint += r.live ? t("On and Off take effect at once, while you play.") : t("Its switch takes effect at the next start.");
  else if (r.system)
    hint += t("A mod of Claysong's own: it stays first.");
  else if (r.cheatsFolder)
    hint += t("Opens its page: its switch and its cheats.");
  else
    hint += t("Opens its page: its switch, permissions and settings.");
  if (listBad && !r.listNoted)
    hint = `${t("profile.json is not a list of mods, so every mod is on (the log says why).")} ${hint}`;
  return join(help, hint);
}

/** The list's Reload the map line: its value, its help, whether it is offered; null while none is offered or said. */
export function reloadLine(tab: ModsHostTab): { value: string; help: string; offered: boolean } | null {
  const o = tab.reload;
  if (o.paths === 0 && !o.busy && !o.why)
    return null;
  const offered = o.paths > 0 && !o.busy;
  const value = o.busy ? t("Reloading...") : offered ? t("Reload") : t("Not reloaded");
  let help = o.paths === 0 ? "" : o.paths === 1
    ? t("1 changed file was loaded by the map you are in: the game keeps the old bytes until it loads them again.")
    : t("{n} changed files were loaded by the map you are in: the game keeps the old bytes until it loads them again.", { n: o.paths });
  if (o.why)
    help += `${help ? " " : ""}${t("The last reload: {why}.", { why: o.why })}`;
  const hint = o.busy ? t("The map is being reloaded.")
    : o.paths > 0 ? t("Enter takes Hero back into this map through the game's own map change, then puts him back where he stood.")
    : t("The change shows when you next enter the map.");
  return { value, help: join(help, hint), offered };
}

/** The list's Restart now line: its value and its help. */
export function restartLine(tab: ModsHostTab): { value: string; help: string } {
  const n = tab.rebuild.length;
  let help = t("The mods' order or switches changed: they apply at the next start.");
  if (n > 0)
    help += ` ${tab.builder
      ? (n === 1 ? t("1 mod has code that waits for a build: Claysong Builder builds the game first, then starts it again.")
        : t("{n} mods have code that waits for a build: Claysong Builder builds the game first, then starts it again.", { n }))
      : (n === 1 ? t("1 mod has code that waits for a build, and only Claysong Builder can build it: this game was not started "
        + "by it, so the code applies once you start the game from Claysong Builder.")
        : t("{n} mods have code that waits for a build, and only Claysong Builder can build it: this game was not started by "
        + "it, so the code applies once you start the game from Claysong Builder.", { n }))}`;
  return {
    value: n > 0 && tab.builder ? t("Build, then start") : t("To apply"),
    help: join(help, t("Enter saves the settings and starts the game again now. Progress since your last save is lost.")),
  };
}

/** The list's Safe start line: nothing to press (a safe start is the builder's or the game's): its label, value, help. */
export function safeLine(safe: number): { label: string; value: string; help: string } {
  if (safe === 1)
    return { label: t("Started without mods (safe start)"), value: t("Set for this game"), help: join(
      t("This game was started with Safe start (HOS_NO_MODS, the launcher's Safe start): no mods but Claysong's own."),
      t("Start the game without it to have your mods again.")) };
  if (safe === 2)
    return { label: t("Started without mods (safe start)"), value: t("From the builder"), help: join(
      t("Started without mods (safe start): Claysong Builder started this game with no mods but Claysong's own, and the "
        + "list is kept as it was."),
      t("Start the game again from Claysong Builder or the launcher to have your mods again.")) };
  return { label: t("Safe start"), value: t("From the builder"), help: t("A start with no mods but Claysong's own, for a mod "
    + "that keeps the game from starting or playing: the launcher's Safe start, or Longshot.exe play --safe-start. The list "
    + "and your mods are kept.") };
}

/** A mod's state on the list: a fault, or an unsafe permission it holds or needs. */
/** A mod's state as its line in the list says it, in a word or two; `act`: the player has something to do (or to know:
 *  it runs code that is not sandboxed), drawn in the warning colour, the rest muted. */
export function listStatus(r: ModsHostMod): { text: string; act: boolean } {
  if (!r.enabled)
    return { text: t("Off"), act: false };
  if (r.asks && r.warning)
    return { text: t("Needs your OK"), act: true };
  if (r.build)
    return { text: t("Waits for a build"), act: false };
  const p = r.page;
  switch (p?.status) {
    case "starting": return { text: t("Starting"), act: false };
    case "waiting": return { text: t("Waits for permissions"), act: true };
    case "stopped": return { text: t("Stopped"), act: true };
    case "failed": return { text: t("Failed"), act: true };
    case "notLoaded": return { text: t("Not loaded"), act: true };
    case "cannot": return { text: t("Cannot run"), act: true };
    default: break;
  }
  if (p?.permissions.some((q) => q.risk === "unsafe" && (q.granted || !q.optional)))
    return { text: t("On, unsafe"), act: true };
  return { text: t("On"), act: false };
}

/** What a mod is, from the loader's line about it ("Unsafe: ... Has: a script. Permissions: ..."): its parts, without
 *  the label the page says beside them (its permissions are a page of their own), and its warning. */
function hasOf(detail: string): { has: string; unsafe: string } {
  const m = /^(?:Unsafe: (.*?)\. )?Has: (.*?)\.(?: Permissions: .*)?$/.exec(detail);
  const upper = (x: string) => x.charAt(0).toUpperCase() + x.slice(1);
  return m ? { has: `${upper(m[2] ?? "")}.`, unsafe: m[1] ? `${upper(m[1])}.` : "" } : { has: detail, unsafe: "" };
}

/** The loader's note about a mod, without the state it starts with when the page says that. */
function noteOf(r: ModsHostMod): string {
  const state = r.page?.state.trim() ?? "";
  const note = r.note.trim();
  return state && note.startsWith(state) ? note.slice(state.length).trim() : note;
}

/** The page's About lines: label and text, each said only when it has something, and once. */
export function about(r: ModsHostMod): [string, string][] {
  const out: [string, string][] = [];
  const p = r.page;
  if (modName(r) !== r.id)
    out.push([t("ID"), r.id]);
  if (p) {
    if (p.version)
      out.push([t("Version"), p.author ? t("{version}, by {author}", { version: p.version, author: p.author }) : p.version]);
    if (p.state)
      out.push([t("State"), p.state]);
    if (p.changes)
      out.push([t("Changes"), p.changes]);
  }
  const { has, unsafe } = hasOf(r.detail);
  out.push([t("Has"), has || t("Nothing Claysong uses.")]);
  if (unsafe)
    out.push([t("Unsafe"), unsafe]);
  if (r.modules)
    out.push([t("Code modules"), r.modules]);
  const note = noteOf(r);
  if (note)
    out.push([t("Notes"), note]);
  return out;
}

/** The HUD page's option of a place (`own`, a region, `hidden`). */
export function placeLabel(place: string): string {
  return place === "own" ? t("Its own place") : place === "hidden" ? t("Hidden") : place;
}

/** A permission's risk, as its line's help says it. */
/** A permission's risk as a short mark beside it ("" for a low one). */
export function riskMark(risk: string): string {
  switch (risk) {
    case "unsafe": return t("Unsafe");
    case "high": return t("High risk");
    default: return "";
  }
}

export function riskWords(risk: string): string {
  switch (risk) {
    case "unsafe": return `: ${t("unsafe, only for mods you trust")}`;
    case "high": return `: ${t("high")}`;
    case "medium": return `: ${t("medium")}`;
    default: return "";
  }
}

/** A mod's name by its manifest id (its row's, else the id). */
export function nameOf(tab: ModsHostTab, id: string): string {
  const r = tab.mods.find((m) => m.page?.id === id);
  return r ? modName(r) : id;
}

/** The row id of a manifest id (what an edit names). */
export function rowIdOf(tab: ModsHostTab, id: string): string {
  return tab.mods.find((m) => m.page?.id === id)?.id ?? id;
}
