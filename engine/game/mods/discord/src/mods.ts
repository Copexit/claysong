// What other mods set in the Discord status (system/discord's exports, docs/modding/system-mods.md#other-mods-and-the-
// status): each calling mod has one slot, keyed by caller(); the slot of the highest priority shows, the latest set on a
// tie; with none, the status is the mod's own (the place and the hearts). Plain functions, no API: main.ts keeps the
// slots and asks these what a request is and which slot wins.
//
// A caller sets the two lines and the small picture with its text, and may set the time the status counts from (a
// timer's split). The large picture, its text and the application stay the player's (the mod's settings): they say
// which game and build this is, so another mod never passes for a different game or hides the version.

import { line, imageOk } from "./discord.ts";
import { utf8 } from "./status.ts";

/** A slot's priority when the call gives none */
export const PRIORITY_DEFAULT = 50;
/** Calls of setActivity and clearActivity one mod makes in a window, at most (the next is LimitError) */
export const CALLS_PER_WINDOW = 10;
/** The window those calls are counted in, seconds */
export const CALL_WINDOW_S = 10;
/** The fields a request may have */
export const FIELDS = ["details", "state", "smallImage", "smallText", "startTimestamp", "priority"] as const;

/** What a mod asks for: setActivity's argument */
export interface Request {
  details?: string;
  state?: string;
  smallImage?: string;
  smallText?: string;
  startTimestamp?: number;
  priority?: number;
}

/** One mod's slot: its request with Discord's rules applied, and when it was set (seq: later is larger) */
export interface Slot {
  readonly mod: string;
  readonly details: string;
  readonly state: string;
  readonly smallImage: string;
  readonly smallText: string;
  readonly startTimestamp: number | null;
  readonly priority: number;
  readonly seq: number;
}

/** Why a mod's status is not the one shown: setActivity's and clearActivity's answer */
export type Reason = "discord-not-running" | "off" | "lower-priority" | "disabled-by-player";
export interface Result {
  shown: boolean;
  reason?: Reason;
}

/** A line as Discord takes it: cut to 128 bytes at a whole letter, "" when under 2 bytes (left out) */
const kept = (s: string): string => {
  const cut = line(s);
  return utf8(cut).length >= 2 ? cut : "";
};

/**
 * A request as a slot, or the problem with it (ArgumentError's text): a plain object of FIELDS only; texts are strings
 * (cut to Discord's 128 bytes, a line under 2 bytes left out); smallImage an art asset's key, never a url;
 * startTimestamp whole Unix seconds (2001 to 2286); priority a whole number 0 to 100.
 */
export function slotOf(mod: string, req: unknown, seq: number): Slot | string {
  if (req === null || typeof req !== "object" || Array.isArray(req))
    return "setActivity takes an object: { details, state, smallImage, smallText, startTimestamp, priority }";
  const r = req as Record<string, unknown>;
  for (const k of Object.keys(r))
    if (!(FIELDS as readonly string[]).includes(k))
      return `setActivity: "${k}" is not a field (${FIELDS.join(", ")})`;
  for (const k of ["details", "state", "smallImage", "smallText"])
    if (r[k] !== undefined && typeof r[k] !== "string")
      return `setActivity: ${k} is a string`;
  const smallImage = (r.smallImage as string | undefined) ?? "";
  if (smallImage !== "" && !imageOk(smallImage))
    return "setActivity: smallImage is an art asset's key of the Discord application (1 to 32 of letters, digits, _ and "
      + "-), never a url";
  const start = r.startTimestamp;
  if (start !== undefined && !(typeof start === "number" && Number.isInteger(start) && start >= 1e9 && start < 1e10))
    return "setActivity: startTimestamp is whole Unix seconds (from 1000000000 to 9999999999)";
  const priority = r.priority ?? PRIORITY_DEFAULT;
  if (!(typeof priority === "number" && Number.isInteger(priority) && priority >= 0 && priority <= 100))
    return "setActivity: priority is a whole number from 0 to 100";
  return {
    mod, details: kept((r.details as string | undefined) ?? ""), state: kept((r.state as string | undefined) ?? ""),
    smallImage, smallText: smallImage ? kept((r.smallText as string | undefined) ?? "") : "",
    startTimestamp: typeof start === "number" ? start : null, priority, seq,
  };
}

/** The slot that shows: the highest priority, the latest set on a tie; null with none */
export function winner(slots: Iterable<Slot>): Slot | null {
  let best: Slot | null = null;
  for (const s of slots)
    if (!best || s.priority > best.priority || (s.priority === best.priority && s.seq > best.seq))
      best = s;
  return best;
}
