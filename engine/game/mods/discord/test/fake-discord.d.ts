// The types of fake-discord.js, for a TypeScript test that imports it (docs/modding/examples/discord-status)
import type { FakeGame } from "claysong/testing";

/** One frame the mod sent, with the game's time (s) it came at */
export interface Sent {
  readonly time: number;
  readonly json: any;
}
export interface FakeDiscord {
  readonly handshakes: Sent[];
  readonly activities: Sent[];
  readonly pongs: string[];
  readonly conns: { readonly closed: boolean; send(bytes: Uint8Array): void; close(): void }[];
  /** The activity Discord shows now (SET_ACTIVITY's args.activity), or null */
  last(): any;
  /** Discord quits */
  stop(): void;
}
export declare const APP: string;
export declare const FIRST: string;
export declare function fakeDiscord(game: FakeGame, endpoint?: string, options?: { ready?: boolean }): FakeDiscord;
