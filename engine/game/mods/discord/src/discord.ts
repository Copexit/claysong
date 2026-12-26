// Discord's side of the status (system/discord, docs/modding/system-mods.md#the-discord-status): the local RPC's frames
// and the SET_ACTIVITY Discord takes. Plain functions, no API: main.ts sends what these make over claysong/ipc. This
// was the engine's own C (host/discord_rpc.c's frames, host/discord_activity.c's rules) until the status became wholly
// this mod; the rules are the same.
//
// The protocol is Discord's documented IPC (discord-rpc's rpc_connection.h): a frame is <opcode u32 LE><length u32 LE>
// <JSON, UTF-8>, Handshake 0, Frame 1, Close 2, Ping 3, Pong 4. The handshake {"v":1,"client_id":...} is answered by a
// Ready frame; a SET_ACTIVITY frame by a frame; a Ping is echoed as a Pong; a Close ends it.

import { text, utf8 } from "./status.ts";
import type { Activity } from "./status.ts";

export const OP_HANDSHAKE = 0, OP_FRAME = 1, OP_CLOSE = 2, OP_PING = 3, OP_PONG = 4;
/** Discord's: a line's bytes at most (details, state, the hover text) */
export const LINE_MAX = 128;
/** A frame from Discord is at most this long; one longer ends the connection (the old C engine's limit) */
export const FRAME_MAX = 64 << 10;

/** One frame: its header and its JSON's UTF-8 */
export function frame(op: number, json: string): Uint8Array {
  const body = utf8(json);
  const out = new Uint8Array(8 + body.length);
  const put = (at: number, v: number) => {
    out[at] = v & 255, out[at + 1] = (v >>> 8) & 255, out[at + 2] = (v >>> 16) & 255, out[at + 3] = (v >>> 24) & 255;
  };
  put(0, op);
  put(4, body.length);
  out.set(body, 8);
  return out;
}

/** A frame as it came: its opcode and its JSON's text */
export interface Frame {
  readonly op: number;
  readonly json: string;
}

/** Frames out of a stream: bytes go in as they come (push), whole frames come out. null from push: the stream broke
 *  the framing (a frame past FRAME_MAX), and the connection is to be closed */
export class Frames {
  private buf: number[] = [];

  push(bytes: Uint8Array): Frame[] | null {
    for (let i = 0; i < bytes.length; i++) this.buf.push(bytes[i]);
    const out: Frame[] = [];
    for (;;) {
      if (this.buf.length < 8) return out;
      const b = this.buf;
      const op = (b[0] | b[1] << 8 | b[2] << 16 | b[3] << 24) >>> 0;
      const len = (b[4] | b[5] << 8 | b[6] << 16 | b[7] << 24) >>> 0;
      if (len > FRAME_MAX) return null;
      if (b.length < 8 + len) return out;
      out.push({ op, json: text(b.slice(8, 8 + len)) });
      this.buf = b.slice(8 + len);
    }
  }
}

/** The handshake's JSON: Discord's v1 and the application's id */
export function handshake(appId: string): string {
  return JSON.stringify({ v: 1, client_id: appId });
}

/** An application id Discord has: 1 to 20 digits */
export function appIdOk(s: string): boolean {
  return /^[0-9]{1,20}$/.test(s);
}

/** s cut to Discord's 128 bytes at a whole UTF-8 letter */
export function line(s: string): string {
  const b = utf8(s);
  if (b.length <= LINE_MAX) return s;
  let n = LINE_MAX;
  while (n && (b[n] & 0xc0) === 0x80) n--;
  return text(b.slice(0, n));
}

/** A picture Discord takes from Claysong: an art asset's key of the application (1 to 32 letters, digits, _ and -).
 *  Never a url: Discord's media proxy fetches a url itself, so a url would be a way off the PC that no net: grant
 *  covers, and a mod's data could ride in it (the large picture's setting, the player's own, holds to the same rule) */
export function imageOk(s: string): boolean {
  const n = utf8(s).length;
  return n >= 1 && n <= 32 && /^[A-Za-z0-9_-]+$/.test(s);
}

/** What Discord shows: the activity with Discord's rules applied (each line cut to 128 bytes and left out under 2, a
 *  picture Discord takes or "claysong"), as SET_ACTIVITY's args.activity */
export interface DiscordActivity {
  details?: string;
  state?: string;
  timestamps?: { start: number };
  assets: { large_image: string; large_text?: string; small_image?: string; small_text?: string };
}

export function discordActivity(a: Activity): DiscordActivity {
  const out: DiscordActivity = { assets: { large_image: "claysong" } };
  const details = line(a.details), state = line(a.state), largeText = line(a.largeText);
  if (utf8(details).length >= 2) out.details = details;
  if (utf8(state).length >= 2) out.state = state;
  if (Number.isFinite(a.startTimestamp)) out.timestamps = { start: a.startTimestamp };
  out.assets = { large_image: imageOk(a.largeImage) ? a.largeImage : "claysong" };
  if (utf8(largeText).length >= 2) out.assets.large_text = largeText;
  if (a.smallImage && imageOk(a.smallImage)) {   // (another mod's slot: its small picture, and its text with it)
    out.assets.small_image = a.smallImage;
    const smallText = line(a.smallText ?? "");
    if (utf8(smallText).length >= 2) out.assets.small_text = smallText;
  }
  return out;
}

/** The SET_ACTIVITY frame's JSON for an activity (null: none, the status cleared), with its nonce and the game's pid */
export function setActivity(a: Activity | null, nonce: number, pid: number): string {
  const args: { pid: number; activity?: DiscordActivity } = { pid };
  if (a) args.activity = discordActivity(a);
  return JSON.stringify({ cmd: "SET_ACTIVITY", nonce: String(nonce), args });
}
