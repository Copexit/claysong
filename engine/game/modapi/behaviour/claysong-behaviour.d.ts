// The types of "claysong/behaviour", written by hand: the module is JavaScript Claysong ships (modapi/behaviour/runtime.js)
// over claysong/actors and claysong/game, not schema functions. modapi/generate.py includes this file in the API's
// claysong.d.ts. The guide is docs/modding/behaviour.md.

declare module "claysong/behaviour" {
  import type { Actor, ActorInfo, ActorDamage, ActorEvent, ActorLiftEvent } from "claysong";

  /** What a component's callbacks are given as the actor: its snapshot this frame (`onSpawn`, `onUpdate`), or the event
   *  that called it (`onDamaged`, `onDied`, `onLifted`, `onRemoved`). Both have `actor`, `key` and `type`. */
  export type ComponentActor = ActorInfo | ActorEvent | ActorDamage | ActorLiftEvent;

  /** A scripted component: the callbacks it runs for each actor it is attached to, and that actor's own state. */
  export interface ComponentDef<S = Record<string, unknown>> {
    /** Each actor's state when the component first runs for it: kept by the mod's runtime, by the actor's key, and dropped
     *  when the actor is removed. Left out: `{}`. */
    state?(): S;
    /** How often `onUpdate` runs for each actor: `"frame"` (every game frame) or a number of times a second, above 0 and
     *  up to 60. Left out: 10. */
    rate?: "frame" | number;
    /** The actor appeared (or was there when the component was attached). */
    onSpawn?(a: ActorInfo, s: S): void;
    /** At the component's rate: `dt` the seconds since this actor's last `onUpdate` (or its spawn). At most 512 calls a
   *  frame for a mod, the actors that waited longest first. */
    onUpdate?(a: ActorInfo, s: S, dt: number): void;
    /** It was hit: `hit` has the amount, after the mods' damage rules, and the life it left. */
    onDamaged?(a: ActorDamage, s: S, hit: ActorDamage): void;
    /** Its life went to 0. */
    onDied?(a: ActorEvent, s: S): void;
    /** It was picked up (a liftable thing). */
    onLifted?(a: ActorLiftEvent, s: S): void;
    /** It is gone: the last call with its state, which is dropped after. */
    onRemoved?(a: ActorEvent, s: S): void;
  }

  /** What `component()` returns: to give `attach()`. */
  export interface Component {
    readonly name: string;
  }

  /**
   * Declares a scripted component of this mod (once, by its name: `"mymod.Flee"`, parts between '.'). It runs for the
   * actor types it is attached to: a new actor's (`content.actor({ ..., scripts: ["mymod.Flee"] })`, attached when it is
   * declared) or a game's (`attach(type, component)`). At most 64 components a mod. Needs `actors.read` once attached;
   * its writes are `actors.write`'s (`a.actor.setLife(...)`).
   */
  export function component<S = Record<string, unknown>>(name: string, def: ComponentDef<S>): Component;

  /** Attaches a component to every actor of a type (`Enemy_Octorok`, or one of the mod's): the actors there now and those
   *  that appear. At most 64 types, 16 components a type, and 256 actors with components a mod (stats().dropped counts
   *  the others). `off()` detaches it and drops its states. */
  export function attach(type: string, component: Component | string): { off(): void };

  /**
   * Calls `fn` when one of the game's behaviour trees sets one of this mod's flags (a `bool` or `int` flag of
   * `content.flag`, by its game name: `"M1a2b3c4d.Ping"`): a tree's `OneShotSetNonStructGameDataBool` (or `...Int`) node
   * naming the flag sets it, and `fn(value)` runs at the next frame's serial point, then the flag is set back to 0 so the
   * next set is heard too. The sets of one frame are one call. No actor is passed: the flag is the game's, not the actor's.
   * Needs `state.read` and `state.write` (it listens to `flagChanged` and writes the flag). At most 32 calls a mod.
   * **Preview**: a tree's set heard is not shown by a game run yet.
   */
  export function call(flag: string, fn: (value: number) => void): { off(): void };

  /**
   * Answers a tree's question with this mod's script: once a frame, at the serial point, `fn()` gives true, false or a
   * whole number, which is written to one of this mod's flags (`content.flag`, by its game name) when the flag holds
   * another; a tree's `QueryGetNonStructGameDataBool` (or `...Int`) node pointed at the flag (`content.tree`'s `patch`)
   * reads it, a frame late. One answer for every actor: an answer for each actor is not yet. Needs `state.write`. At
   * most 32 queries a mod. **Preview**: a query answered so is not shown by a game run yet.
   */
  export function query(flag: string, fn: () => boolean | number): { off(): void };

  /** What the module holds now. */
  export function stats(): {
    readonly components: number;
    readonly types: number;
    readonly actors: number;
    readonly states: number;
    readonly dropped: number;
    /** onUpdate calls made so far, every component's. */
    readonly updates: number;
    readonly listening: boolean;
    /** The calls and queries this mod has, and how often a tree's set called one and the queries were answered. */
    readonly calls: number;
    readonly queries: number;
    readonly called: number;
    readonly answered: number;
  };

  /** An actor's state of a component, by the actor's key (`ActorInfo.key`): undefined when it has none. */
  export function stateFor(key: string, component: string): unknown;

  export type { Actor };
}
