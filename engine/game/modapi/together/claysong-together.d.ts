// The types of "claysong/mods", "claysong/net", "claysong/ipc", "claysong/worker" and "claysong/sites", written by hand: the modules are JavaScript Claysong
// ships (modapi/together/runtime.js) over the host's own checks, not schema functions. modapi/generate.py includes this
// file in the API's claysong.d.ts. The guides are docs/modding/mods-together.md, net.md and workers.md.

declare module "claysong/mods" {
  import type { Event, Value, Permission } from "claysong";

  /** This mod's id, as its manifest says. */
  export const self: string;

  /** Whether a mod is running now: it loaded, its script started, and it has not stopped. */
  export function running(id: string): boolean;

  /**
   * The mod whose call into one of this mod's exports is running now, or null outside such a call. Set while the
   * export's function runs (its synchronous part: read it before the first `await`).
   */
  export function caller(): string | null;

  /**
   * The exports of a mod named in this mod's `dependencies` (an optional one, above all), each an async function, or
   * null when that mod is not running (not installed, off, failed, stopped). Resolved at the next serial phase.
   * A required dependency is imported instead: `import { f } from "mod:owner/name"`.
   */
  export function load<T extends object = ModExports>(id: string): Promise<Promised<T> | null>;

  /**
   * An export that needs a permission of its caller: the host checks that the calling mod holds it (and throws
   * PermissionError to the caller when not). Called from this mod itself, it runs as it is.
   */
  export function guard<A extends Value[], R>(permission: Permission, fn: (...args: A) => R): (...args: A) => R;

  /**
   * A mod's event. A short name (`"changed"`) is this mod's own, which it emits and any mod hears as
   * `"<this mod's id>:changed"`; a full name (`"owner/name:changed"`) is another mod's, which this mod only hears.
   * Listeners are called at the next serial phase, in the mods' load order, each with its own copy of the data.
   */
  export function event<T extends Value = Value>(name: string): ModEvent<T>;

  /** This mod's event emitted: `emit("changed", data)` is `event("changed").emit(data)`. */
  export function emit(name: string, data: Value): void;

  /**
   * A registry: a named list several mods add to, listed in the mods' load order (then the order each added). One of
   * Claysong's (`"keybinds"`, `"hud"`, `"markers"`, `"commands"`, `"items"`, `"locations"`, `"actors"`), this mod's own
   * (`"targets"`, which others name `"<this mod's id>:targets"`), or another mod's (`"owner/name:targets"`).
   */
  export function registry<T extends Value = Value>(name: string): Registry<T>;

  /**
   * A command of the game's command palette (the Mods tab's Commands page): its entry added to Claysong's registry
   * `"commands"`, and `run` called with its arguments (each one the player chose, or its default) when the player runs
   * it, at the next serial phase. `remove()` (or `using`) takes it out; a stopped mod's commands go with it. An entry the
   * game cannot read (a field it does not know, an argument of no kind it has) stays in the registry but is not in the
   * palette.
   */
  export function command<A extends Record<string, Value> = Record<string, Value>>(
    entry: CommandEntry,
    run: (args: A) => void,
  ): { remove(): void; [Symbol.dispose](): void };

  /**
   * A command of the palette, as `command()` adds it to `"commands"`: its `id` (a letter, then letters and digits,
   * unique among this mod's), its `label` (1 to 64 bytes), its `help` (up to 256) and up to 8 arguments.
   */
  export interface CommandEntry {
    readonly id: string;
    readonly label: string;
    readonly help?: string;
    readonly args?: readonly CommandArg[];
  }

  /**
   * One argument of a command: a `toggle` (boolean), a `choice` of up to 16 `options` (its value the option's text),
   * a `number` from `min` (0) to `max` (100) in steps of `step` (1; 0 any), or `text` (up to 256 bytes). `default` is
   * its value until the player picks another (false, the first option, `min`, `""`).
   */
  export interface CommandArg {
    readonly name: string;
    readonly label?: string;
    readonly type: "toggle" | "choice" | "number" | "text";
    readonly options?: readonly string[];
    readonly min?: number;
    readonly max?: number;
    readonly step?: number;
    readonly default?: boolean | string | number;
  }

  /**
   * An entry of Claysong's `"keybinds"`: a key or a controller chord a mod binds another way than a keybind setting
   * (whose keys the game lists itself), shown with the others on the Mods tab's Keybinds page, where two that share
   * a key or a chord are a conflict.
   */
  export interface KeybindEntry {
    readonly id: string;
    readonly label: string;
    readonly key?: string | null;
    readonly pad?: string | null;
  }

  /** An entry of Claysong's `"hud"`: what the Mods tab's HUD page calls one of this mod's HUD roots (its `<Hud id>`). */
  export interface HudEntry {
    readonly id: string;
    readonly label: string;
  }

  /**
   * An entry of Claysong's `"markers"`: a point of the marker layer (metres of the game's world; `map` the map it is on,
   * every map when left out), drawn by the world layer as a ring and its label, and read by any minimap or compass.
   */
  export interface MarkerEntry {
    readonly x: number;
    readonly y?: number;
    readonly z: number;
    readonly map?: string;
    readonly label?: string;
    readonly color?: `#${string}`;
  }

  /** The running mod that holds a claim (its manifest's `claims`), or null when none does. */
  export function claimant(claim: string): string | null;

  /** The claims this mod holds. */
  export function claims(): readonly string[];

  // ---- system mods only (docs/modding/system-mods.md): a mod the player installs never holds these permissions ----

  /** A mod's state, as the Mods tab says it. */
  export type ModState = "running" | "starting" | "waiting" | "stopped" | "failed" | "off" | "not-loaded" | "cannot" | "files";

  /** One mod in a snapshot of `inspect()`. Times are milliseconds of CPU time of the mod's script. */
  export interface InspectedMod {
    readonly id: string;
    readonly name: string;
    readonly version: string;
    /** One of Claysong's own system mods. */
    readonly system: boolean;
    /** A system mod the player cannot switch off. */
    readonly required: boolean;
    readonly state: ModState;
    /** What keeps it off, or why it stopped; "" none. */
    readonly why: string;
    /** Its switch takes effect at once (else at the next start). */
    readonly live: boolean;
    /** `restart(id)` starts it again (stopped by its faults, or its entry failed). */
    readonly canRestart: boolean;
    /** `reload(id)` reloads it (a folder mod, not a system mod). */
    readonly canReload: boolean;
    /** The last frame. */
    readonly frameMs: number;
    /** Over the last second of frames. */
    readonly averageMs: number;
    /** The most in one frame since it started. */
    readonly maxMs: number;
    /** The last frame's time over the frame's fault budget (`budget.frameFaultMs`): 1 is the budget used up. */
    readonly budgetUsed: number;
    /** Its time in each of its last frames (up to 120), oldest first. */
    readonly history: readonly number[];
    /** Faults since it started (or before it stopped). */
    readonly faults: number;
    /** Frames over `budget.frameWarnMs` since it started. */
    readonly warnings: number;
    /** Its last fault, "" none. */
    readonly lastFault: string;
    /** Where the time of its last fault for time went (the API's calls, the collector, its own JavaScript); "" none. */
    readonly lastBreakdown: string;
    /** Where the time of its last frame over `budget.frameWarnMs` went, warned or faulted, as numbers; null before one. */
    readonly lastSlow: SlowFrame | null;
    readonly heapBytes: number;
    readonly heapLimit: number;
    /** The garbage collector's time in the last frame, and its runs since it started. */
    readonly gcMs: number;
    readonly gcRuns: number;
    /** Live subscriptions and callbacks. */
    readonly subscriptions: number;
    /** Its UI: live nodes, and ops sent since it started. */
    readonly ui: { readonly nodes: number; readonly ops: number };
    /** The claims it holds now (`camera`, `input.pad`). */
    readonly claims: readonly string[];
    /** Its hook sites (its `sites.toml`'s rows, then the sites its rules use) in the last frame: `at` the game's site it
     *  is at ("" for one of its own), its hits, its time (one hit in 16 a thread is timed), and whether it has been over
     *  its budget (0.5 ms a frame) for 30 frames in a row. */
    readonly sites: readonly {
      readonly name: string;
      readonly at: string;
      readonly hits: number;
      readonly timeMs: number;
      readonly overBudget: boolean;
    }[];
    /** Its native code's time (a native source mod whose library started), else null. Native code is never stopped for its
     * time: this is what it took. */
    readonly native: NativeTime | null;
  }

  /** One slow frame of a mod's script (over the warning): its time, and where it went. The counters the budget keeps
   * anyway (the API's calls by name, the collector, the rest its own JavaScript), kept at that frame's end. */
  export interface SlowFrame {
    /** The game frame it was (a snapshot's `frame`). */
    readonly frame: number;
    /** It was a fault for time (a callback past its budget, or the frame past `budget.frameFaultMs`), else only warned. */
    readonly faulted: boolean;
    /** Its script's CPU time (user time on its thread, what the budget counts), and the time on the wall clock its
     * callbacks took. */
    readonly cpuMs: number;
    readonly wallMs: number;
    /** The kernel's time for its thread meanwhile (page faults, swapping): shown, never counted. */
    readonly kernelMs: number;
    /** The API's calls together (wall clock), their own CPU on the mod's thread (in `cpuMs`, the budget's), and how many. */
    readonly apiMs: number;
    readonly apiCpuMs: number;
    readonly apiCalls: number;
    /** The costliest of the API's calls by name, the most first (8 at most): its time, its own CPU on the mod's thread and
     * how many there were. */
    readonly calls: readonly { readonly name: string; readonly ms: number; readonly cpuMs: number; readonly count: number }[];
    /** The collector's time in it, and its runs. */
    readonly gcMs: number;
    readonly gcRuns: number;
    /** The rest: its own JavaScript (the wall clock less the API's calls and the collector). */
    readonly ownMs: number;
    /** Major page faults while its callbacks ran (swapping), null where they are not counted. */
    readonly pageFaults: number | null;
  }

  /** A native mod's time: its frame, update and exported-function callbacks on the game's main thread (CPU time, as the
   * scripts' budgets count), and its hook-site callbacks on every thread (the clock on the wall of the thread that ran them). */
  export interface NativeTime {
    /** Its main-thread callbacks in the last frame. */
    readonly frameMs: number;
    /** That over the last second of frames. */
    readonly averageMs: number;
    /** The most in one frame since it started. */
    readonly maxMs: number;
    /** Its site callbacks in the last frame, every thread together, and how many there were. */
    readonly sitesMs: number;
    readonly siteCalls: number;
    /** All of it since it started. */
    readonly totalMs: number;
    /** Its switch: off, it is not called. */
    readonly on: boolean;
  }

  /** What `inspect()` gives: frozen, one a frame. */
  export interface ModsSnapshot {
    /** The game frame whose end it was taken after. */
    readonly frame: number;
    readonly budget: { readonly callbackMs: number; readonly frameWarnMs: number; readonly frameFaultMs: number;
      readonly allWarnMs: number; readonly heapBytes: number };
    /** Every mod the game has a row of, the system mods first, then the player's in their order. */
    readonly mods: readonly InspectedMod[];
    /** The running mods' time together: the last frame, and over the last second. */
    readonly totalMs: number;
    readonly averageMs: number;
    /** The native mods' time together in the last frame (main thread and sites). */
    readonly nativeMs: number;
    readonly faults: number;
    readonly running: number;
  }

  /** A line of a mod's log, its faults and its stop. */
  export interface ModLogLine {
    readonly frame: number;
    readonly level: "error" | "warn" | "info" | "debug";
    readonly text: string;
  }

  /** (mods.inspect) Every mod's state and costs, from the counters the game keeps anyway. The same frozen object for
   *  the rest of a frame. */
  export function inspect(): ModsSnapshot;
  /** (mods.inspect) A mod's last 50 lines. */
  export function logs(id: string): readonly ModLogLine[];
  /** (mods.control) A mod stopped by its faults, or whose entry failed, started again at the next frame: false when it
   *  is neither. */
  export function restart(id: string): boolean;
  /** (mods.control) A mod switched as the Mods tab switches it (kept in the profile's profile.json): false when it cannot be (a required
   *  system mod off, a mod whose code waits for the player's acceptance). */
  export function setEnabled(id: string, on: boolean): boolean;
  /** (mods.control) A reload of a folder mod, dev mode or not: false when there is none to make. */
  export function reload(id: string): boolean;

  /** Another mod's exports, as `load()` gives them: whatever each function returned, as a Promise. */
  export type ModExports = { readonly [name: string]: (...args: any[]) => Promise<Value> };

  /** A library's export types with every function made async, as calls across mods are. */
  export type Promised<T> = {
    readonly [K in keyof T]: T[K] extends (...args: infer A) => infer R ? (...args: A) => Promise<Awaited<R>> : never;
  };

  export interface ModEvent<T extends Value = Value> extends Event<T> {
    /** The full name: "owner/name:event". */
    readonly name: string;
    /** Emits it (this mod's own events only; ContextError for another mod's). The data is copied at the call. */
    emit(data: T): void;
  }

  export interface RegistryEntry<T extends Value = Value> {
    /** The mod that added it. */
    readonly mod: string;
    readonly entry: T;
  }

  export interface Registry<T extends Value = Value> {
    readonly name: string;
    /** Adds an entry (copied); `remove()` (or `using`) takes it out. A stopped mod's entries go with it. */
    add(entry: T): { remove(): void; [Symbol.dispose](): void };
    /** Every entry, in the mods' load order, then the order each mod added them. */
    list(): readonly RegistryEntry<T>[];
    /** Something was added or removed (heard at the next serial phase). */
    readonly changed: Event<void>;
  }

  const namespace: {
    readonly self: typeof self; readonly running: typeof running; readonly caller: typeof caller;
    readonly load: typeof load; readonly guard: typeof guard; readonly event: typeof event; readonly emit: typeof emit;
    readonly registry: typeof registry; readonly command: typeof command; readonly claimant: typeof claimant;
    readonly claims: typeof claims;
  };
  export default namespace;
}

declare module "claysong/net" {
  import type { Event } from "claysong";

  /**
   * A WebSocket to a `wss://` origin the mod declared in its manifest's `net` and the player granted
   * (`net:<origin>`). Resolves once it is open; rejects with NetError (refused, unreachable, the handshake failed) or
   * PermissionError (the origin is not granted).
   */
  export function connect(url: string, options?: ConnectOptions): Promise<Socket>;

  /** An HTTPS request to a granted `https://` origin; each redirect is checked against the grant again. */
  export function fetch(url: string, options?: FetchOptions): Promise<FetchResponse>;

  /** The limits a mod's network has (Modding API spec 9.4). */
  export const limits: NetLimits;

  export interface NetLimits {
    /** Open sockets and requests in flight, together. */
    readonly connections: number;
    /** Bytes of one message (sent or received) or one body. */
    readonly messageBytes: number;
    /** Bytes a second, each way. Past it a send throws LimitError, and receiving waits. */
    readonly bytesPerSecond: number;
  }

  export interface ConnectOptions {
    /** Sec-WebSocket-Protocol values to offer. */
    readonly protocols?: readonly string[];
  }

  export interface SocketMessage {
    /** A text message's text, or null for a binary one. */
    readonly text: string | null;
    /** A binary message's bytes, or null for a text one. */
    readonly bytes: Uint8Array | null;
  }

  export interface SocketClose {
    readonly code: number;
    readonly reason: string;
    /** Why it closed when it was not closed cleanly (the network, a limit, the mod stopped), else null. */
    readonly error: string | null;
  }

  export interface Socket {
    /** The URL it is connected to. */
    readonly url: string;
    /** The protocol the server chose, or "". */
    readonly protocol: string;
    readonly open: boolean;
    /** A message: a string as text, a Uint8Array as binary. Sent in order, from the builder. */
    send(data: string | Uint8Array): void;
    /** Closes it (1000, or 3000 to 4999). `closed` fires when it has. */
    close(code?: number, reason?: string): void;
    readonly message: Event<SocketMessage>;
    readonly closed: Event<SocketClose>;
  }

  export interface FetchOptions {
    readonly method?: "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE";
    readonly headers?: { readonly [name: string]: string };
    readonly body?: string | Uint8Array | null;
    /** Seconds, at most 120; 30 when left out. */
    readonly timeout?: number;
  }

  export interface FetchResponse {
    readonly status: number;
    /** 200 to 299. */
    readonly ok: boolean;
    /** The URL that answered (after redirects). */
    readonly url: string;
    /** Header names in lower case. */
    readonly headers: { readonly [name: string]: string };
    bytes(): Uint8Array;
    /** The body as UTF-8 text (NetError when it is not). */
    text(): string;
    json(): unknown;
  }

  const namespace: { readonly connect: typeof connect; readonly fetch: typeof fetch; readonly limits: typeof limits };
  export default namespace;
}

declare module "claysong/ipc" {
  import type { Event } from "claysong";

  /**
   * A connection to a local endpoint (a Unix socket, a Windows named pipe) the mod's manifest declares in `ipc`
   * (docs/modding/ipc.md): `"unix:$XDG_RUNTIME_DIR/app-ipc-0"`, `"pipe:app-ipc-0"`, a number in place of each of the
   * pattern's ranges and its variable left as it is. Had at once: `connected()` says when the other end is reached, and
   * `closed` when it ends (or was never reached). Throws PermissionError (not declared, or no `ipc`), ArgumentError (not
   * an endpoint) and LimitError (`limits.connections` open, or `limits.connectsPer10s` attempts). For Claysong's own
   * system mods only, for now.
   */
  export function connect(endpoint: string): Connection;

  /** The limits a mod's local IPC has. */
  export const limits: IpcLimits;
  /** The game's process id: what some peers ask for (Discord's SET_ACTIVITY). */
  export const pid: number;

  export interface IpcLimits {
    /** Connections open at once. */
    readonly connections: number;
    /** Bytes of one send. */
    readonly messageBytes: number;
    /** Bytes a second, each way. Past it a send throws LimitError, and receiving waits. */
    readonly bytesPerSecond: number;
    /** Connect attempts in 10 seconds. */
    readonly connectsPer10s: number;
  }

  export interface IpcClosed {
    /** What ended it, for the log. */
    readonly reason: string;
    /** null when the other end closed it; else "failed" (nothing there, or it broke), "unavailable" (not on this
     * system: its variable is not set, a pipe on Linux), "refused" or "limit". */
    readonly error: string | null;
  }

  /** A mod's resource: `close()` (or leaving a `using` block) releases it; after that every member throws
   * StaleHandleError and no event comes. */
  export interface Connection {
    readonly endpoint: string;
    /** Queues bytes, in order (before it is connected too): true; false once it has closed. LimitError past
     * `limits.messageBytes` or `limits.bytesPerSecond`. */
    send(bytes: Uint8Array): boolean;
    /** True from the moment the other end is reached until it closes. */
    connected(): boolean;
    close(): void;
    [Symbol.dispose](): void;
    /** Bytes as they came: a stream, with no message bounds. */
    readonly data: Event<Uint8Array>;
    /** Once, when it ends (not after the mod's own close()). */
    readonly closed: Event<IpcClosed>;
  }

  const namespace: { readonly connect: typeof connect; readonly limits: typeof limits; readonly pid: typeof pid };
  export default namespace;
}

declare module "claysong/worker" {
  import type { Event, Value } from "claysong";

  /**
   * (mod) Starts a worker: the module at `path` (in this mod's folder) runs in an interpreter of its own on a host
   * thread, with no game API (only "claysong", "claysong/log" and this module). A mod may run two at once.
   */
  export function start(path: string): Worker;

  /** (worker) The mod that started this worker. */
  export const parent: Parent;

  export const limits: WorkerLimits;

  export interface WorkerLimits {
    /** Workers a mod may run at once. */
    readonly workers: number;
    /** Bytes of one message, as JSON. */
    readonly messageBytes: number;
    /** Messages waiting each way; past it a post throws LimitError. */
    readonly queue: number;
    /** Milliseconds one message's handling may take in a worker. */
    readonly callMs: number;
  }

  export interface WorkerFault {
    readonly message: string;
    /** It faulted too often, or could not start: it is gone. */
    readonly stopped: boolean;
  }

  export interface Worker {
    readonly running: boolean;
    /** A message to the worker (copied). */
    post(value: Value): void;
    /** Stops it at once; what it had not handled is dropped. */
    terminate(): void;
    /** A message from the worker, heard at a serial phase. */
    readonly message: Event<Value>;
    readonly error: Event<WorkerFault>;
  }

  export interface Parent {
    /** A message to the mod (copied), heard at the next serial phase. */
    post(value: Value): void;
    /** A message from the mod. */
    readonly message: Event<Value>;
  }

  const namespace: { readonly start: typeof start; readonly parent: typeof parent; readonly limits: typeof limits };
  export default namespace;
}

// The site runtime's one module, for a mod's src/sites.ts (docs/dev/reference/hooks.md#the-site-runtime): run at the
// hit, on the game thread that reached the site, in an interpreter of the mod's own on that thread. Nothing else of the
// API is there.
declare module "claysong/sites" {
  /** The site's named arguments, as a draft: what the handler sets is written back when it returns in its budget. */
  export type Draft = Record<string, number>;
  /** Handles one site (at most one handler a site): `a` its arguments' draft, `snap` the mod's published snapshot
   *  (frozen), `scratch` an object of this thread's kept between its hits. What it returns is not read. */
  export function handle(
    site: string,
    fn: (a: Draft, snap: Readonly<Record<string, number | boolean | readonly (number | boolean)[]>>, scratch: Record<string, unknown>) => void,
  ): void;
  /** (a mod holding hooks.unsafe; undefined otherwise) The guest's fields: `get` a value now (undefined when it cannot
   *  be read), `set` a write drafted with the arguments' (applied when the handler returns in its budget). Types: f32,
   *  f64, u8, i8, u16, i16, u32, i32, u64, i64, ptr, bool. */
  export const fields:
    | {
        get(address: number, type: string): number | undefined;
        set(address: number, type: string, value: number): void;
      }
    | undefined;
}
