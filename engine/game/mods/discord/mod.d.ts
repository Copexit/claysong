// The published declarations of system/discord 0.4.0, written by claysong-mod types (typescript 7.0.2) from its manifest's "exports".
// A call to another mod is asynchronous: each export returns a Promise (docs/modding/mods-together.md).
declare module "mod:system/discord" {
  /** Sets the calling mod's Discord status: its two lines (details over state), a small picture with its text, and the
   *  time it counts from. One status a mod: a call replaces the last. Of the mods that set one, the highest priority
   *  (0 to 100, 50 when not given) shows, the latest set on a tie; with none, Claysong's own status (the place and the
   *  hearts). A line is cut to Discord's 128 bytes and left out under 2. The small picture is an art asset's key of the
   *  application, never a url. The large picture and its text and the application stay the player's. Needs the caller's
   *  discord.status (PermissionError without it), and shows only while the player lets mods set the status. At most 10
   *  calls in 10 s a mod (LimitError past that); Discord shows a change every 15 s at most. The answer says whether this
   *  status is the one shown, and why not. */
  export function setActivity(activity: { details?: string; state?: string; smallImage?: string; smallText?: string; startTimestamp?: number; priority?: number; }): Promise<Awaited<{ shown: boolean; reason?: "discord-not-running" | "off" | "lower-priority" | "disabled-by-player"; }>>;
  /** Clears the calling mod's Discord status: the next slot, or Claysong's own status, shows. Counted as setActivity is */
  export function clearActivity(): Promise<Awaited<{ shown: boolean; reason?: "discord-not-running" | "off" | "lower-priority" | "disabled-by-player"; }>>;
}
