// What the menu's parts share: their styles, a change's settling, the view's actions, and a row's value texts.

import { styles } from "claysong/ui";
import * as host from "claysong/settings-host";
import type { SettingsHostDecl } from "claysong/settings-host";
import log from "claysong/log";
import type { Asking } from "./view.ts";

export const st = styles({
  /** (as tall as the room left, and no taller: what scrolls inside it scrolls) */
  fill: { flexGrow: 1, flexDirection: "column", size: { width: "100%" }, minSize: { height: 0 } },
  /** A binding's label beside its inputs: its whole text first (up to half the row), the inputs the rest. */
  bindLabel: { flexGrow: 1, flexShrink: 0, maxSize: { width: "50%" } },
  /** A binding's Choice or Keybind: gives way to its label. */
  bindInput: { flexShrink: 1, minSize: { width: 0 } },
  /** A line of a page's own (a meter), from where the rows' labels start. */
  line: { padding: { left: 14, right: 14 } },
  muted: { color: "$muted" },
  danger: { color: "$danger" },
  meter: { size: { width: 540, height: 12 } },
});

/** A change refused: said once a kind in the log (the row then shows the game's answer). */
const told = new Set<string>();
export function settle(what: string, p: Promise<boolean>) {
  p.catch((e: unknown) => {
    if (!told.has(what)) {
      told.add(what);
      log.warn(`${what}: ${e instanceof Error ? e.message : String(e)}`);
    }
  });
}

/** What the player does to the view: a tab or page shown, Back, a question asked or answered. */
export type Go = (a: Act) => void;
export type Act = { kind: "tab"; tab: number } | { kind: "open"; id: string; label: string } | { kind: "back" }
  | { kind: "ask"; asking: Asking } | { kind: "answered" };

/** The texts of a row's values: its own choices (the text of `lo` onwards, by value: a value left out of the list,
 *  one not pickable, keeps the others' texts in place), else the game's. */
export function textsOf(d: SettingsHostDecl, values: readonly number[]): string[] {
  const own = (v: number) => d.choices[v - d.lo];
  const theirs = values.some((v) => own(v) === undefined) ? host.texts(d.key, values) : [];
  return values.map((v, i) => own(v) ?? theirs[i] ?? String(v));
}

/** A choice's text with its value's note after it (`50% (1920x1080)`: the row's `notes`, by value from `lo`). */
export function withNote(d: SettingsHostDecl, s: { readonly notes?: readonly string[] }, v: number, text: string): string {
  const note = s.notes?.[v - d.lo] ?? "";
  return note === "" ? text : `${text} (${note})`;
}

export const set = (d: SettingsHostDecl, v: number) => settle(d.key, host.set(d.key, v));
