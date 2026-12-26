# System mods

A **system mod** is a script mod that ships with Claysong. It is in the repository under
[`game/mods/<name>/`](../../game/mods), and every build installs it into the game folder. A new Claysong release
brings its new version. Its id is `system/<name>`. It is written against the same API as every other mod and tested
the same way, in the fake game.

The first one is [`system/mod-inspector`](#the-mod-inspector), a debugger and profiler of the mods that run. The second is
[`system/discord`](#the-discord-status), the player's Discord status. The Insert menu (`system/menu`) and its Mods tab
(`system/mods-tab`) are system mods too, over `claysong/settings-host` and `claysong/mods-host`
(docs/dev/reference/settings-declarations.md): plain UI code that reads the game with `useHost` (`claysong/ui`), again
when the engine says something it shows changed; the engine compares, caches and slices the rendering, so a system mod
never polls or counts frames. So are the CRT filter (`system/crt`) and Colour vision
(`system/colour-vision`), each an output effect of `claysong/gfx` with its shaders in `effects/`, and Area names
(`system/area-names`), a HUD banner over `claysong/game`'s state: their settings keep the Insert menu's keys and rows
(`store = "options"` and a `"place"`, as any mod's may: [settings](settings.md#the-options-file)). A built-in mod is
TypeScript unless it truly needs native code ([Built-in Rust mods](#built-in-rust-mods) says which do, and why).

**Contents:** [What is different](#what-is-different) · [Trust](#trust-in-the-program-not-the-manifest) ·
[System-only permissions](#system-only-permissions) · [System mods only for now](#system-mods-only-for-now) · [On, off and required](#on-off-and-required) ·
[The claysong/mods API for system mods](#the-claysongmods-api-for-system-mods) · [System mods as libraries](#system-mods-as-libraries) ·
[The mod inspector](#the-mod-inspector) · [The Discord status](#the-discord-status) ·
[Other mods and the Discord status](#other-mods-and-the-discord-status) ·
[Settings and switches that were the engine's](#settings-and-switches-that-were-the-engines) ·
[Built-in Rust mods](#built-in-rust-mods) · [Making one](#making-a-system-mod) · [For contributors](#for-contributors)

## What is different

| | A mod the player installs | A system mod |
|---|---|---|
| Where it comes from | the portal, a file, a folder in `mods/` | Claysong's own build |
| Where it is | the profile's `mods/` (a folder or a package), or the builder's mod store | in the program itself, read at `<game folder>/system_mods/<name>/`, a folder in no disk; never `mods/` |
| Id | `owner/name`, `local/...` | `system/<name>`. A mod the player installs that names a `system/` id is refused |
| The profile's `profile.json` | its entry: order, switch, version, grants | its switch only, and only once the player changes it. Its files are never named there |
| Permissions | asked for at the prompt | granted without a prompt: everything its manifest lists |
| System-only permissions | never | `mods.inspect`, `mods.control`, `ipc` |
| Order | the player's | first, before every mod of the player's. It cannot be moved |
| Uninstalling | the player's | not possible. It can be switched off unless it is `required` |
| Budgets, faults, sandbox | [the same](scripting.md#the-limits) | the same. A fault is logged as an error that names it as a bug in Claysong |
| Hot reload | reloaded when its files change | never reloaded or watched: its files are the program's |

## Trust: in the program, not the manifest

The game never takes a mod's word that it is a system mod. A script system mod's files are compiled into the program:

1. **The build embeds them.** The `api` crate's build script makes the table (`api::system::built`, by the `schema`
   crate's `system_mods_rust`) from the checkout's script system mods in `game/mods/`: each one's name, the hash of its
   shipped files, its `system` defaults, and the shipped files themselves (`SYSTEM_FILES`, `include_bytes!` of each).
   The shipped files are the folder's and, for each screen effect's `.glsl`, the `.glsl.spv` the build compiled from
   it (the `gen-shaders` crate, into `gen/shaders/mods/<name>/`: nothing compiled is checked in;
   `system_mods::shipped`). The same build script compiles each one's TypeScript to JavaScript with the game's own
   compile (the `ts-transform` crate, as `script::ts` runs it for a player's mod: the same JavaScript and source map)
   and embeds that too (`api::system::precompiled`): the game loads a system mod's JavaScript, with no compile at the
   start. A player's mod's TypeScript is still compiled as it loads (and cached); with `HOS_SYSTEM_MODS_DIR`, a source
   changed since the build is compiled as it loads too.
2. **The game reads only those.** The loader reads a system mod at `<game folder>/system_mods/<name>/` through
   `api::system_disk::SystemDisk`, which serves that folder from the embedded files and never from the disk: whatever
   the game folder holds there is not looked at, so no file can stand in for Claysong's own mods, and nothing is
   hashed when the game starts. The builder installs no `system_mods/` folder (an older build's is taken out), and the
   broker reads a system mod's `"ipc"` bound from the same embedded manifest (`game_system_manifest`).

The table is also in the game folder's `claysong_version.txt`, as a line
`system_mods=<name>:<sha256>:<flags>,...` (`<flags>`: 1 on, 2 always, 4 required; 8 is reserved, never reused: it was
the Discord status's "with-presence" until 2026-11-20): the hash is the system mod's version
([the line](../dev/reference/mods.md#what-the-build-stamps-for-the-launcher)).

Its `mod.toml` is read by the one reader that accepts a `system/` id (`MOD_MANIFEST_SYSTEM`), and its id must be
`system/<name>`.

What is refused, and how it shows:

| What | What happens |
|---|---|
| A folder put in the game folder's `system_mods/` (by hand) | never read: that folder is the program's |
| A mod in `mods/` whose id is `system/...` | refused by the manifest reader: it is `local/<its path>`, and never loads |
| A mod in `mods/` that lists `mods.inspect` or `mods.control` | never starts, granted or not. Its row says "it asks for mods.inspect, which only Claysong's built-in mods may hold" |
| A mod in `mods/` that names `ipc`, or `"ipc"` endpoints | refused by the manifest reader: it never loads |

Whoever can write the game folder can also change the game itself, so this cannot stop that. What it stops is a mod
the player installs, or copies in, passing for one of Claysong's own.

## System-only permissions

| Permission | The player would be told | What needs it |
|---|---|---|
| `mods.inspect` | Can see how your other mods run: their time, memory, faults and log | `inspect()`, `logs()` of `claysong/mods` |
| `mods.control` | Can restart your other mods and switch them on and off | `restart()`, `setEnabled()`, `reload()` of `claysong/mods` |
| `ipc` | Can talk to other programs on this PC through the local sockets or pipes it names | [`claysong/ipc`](ipc.md)'s `connect()`, to the endpoints its manifest's `"ipc"` declares |
| `settings.host` | Can change every setting of the Insert menu | every member of `claysong/settings-host` (the menu, `system/menu`) |
| `mods.host` | Can switch your mods on and off, change their settings and permissions, and restart the game | every member of `claysong/mods-host` (the Mods tab, `system/mods-tab`) |

They are in the [permission table](permissions.md), marked *system mods only*. A system mod is never asked about them:
it holds what its manifest lists. The game checks each call: `api::services::net` for `ipc`, and the inspector's
members for the other two (`api::services::inspect`).
The check needs both a system mod and the grant, so a mod that is not a system mod cannot call them, whatever it holds.

## System mods only for now

These powers are Claysong's own system mods' alone in this API. Opening one to a player's mod needs a permission for
it and a design for the trust prompt that grants it, so they stay closed until both exist. Some may open later.

| Power | Where the code gates it |
|---|---|
| `mods.inspect`, `mods.control`, `ipc`, `settings.host`, `mods.host` | the [system-only permissions](#system-only-permissions): a player's mod that lists one never starts (`ipc` and the manifest's `"ipc"` are refused by its reader) |
| The manifest's `system` (how it starts: `always`, `required`) | read for a system mod only |
| A setting's `legacyId`, a `"button"`, a binding's `toggle` column, and the native-use fields (`abi`, `needs`, `shownIn`, `wraps`, ...) | the manifest reader refuses them in a player's mod |
| Another system mod's settings read from a system mod | `check_other` (`api::services`) |
| Handlers on the game's hook sites, run in place on the hit, worker sites included, and engine callbacks that answer an outcome site | [built-in Rust mods](#built-in-rust-mods) only (`ModApi::site_handler`); a script's worker-site listener is told at the next frame and never answers ([hook sites](unsafe.md)) |
| A synchronous pad filter on the input thread, and mod-declared input actions over it | built-in Rust mods only (Sprint and walk); a script's [filter](input.md#changing-what-the-game-reads-a-filter) runs once a frame |
| A per-present tick on the presenting thread | built-in Rust mods only (Scene, Widescreen UI) |
| Calling and wrapping the game's functions, and the start-time picture size | built-in Rust mods only (Widescreen UI) |
| Memory written and read at once, the memory's bases, the raw pad (`pad_hid`), other mods' cheats files | `ModApi::system_only` (`api::services::native`; the Cheats mod) |
| Named game locations and in-place writes of a game resource, a host event per memory pool and GPU writes | built-in Rust mods only (Grass, Prompts) |
| Prebuilt SPIR-V for its screen effects | read for a system mod only (`claysong/gfx`); a player's mod's shaders are compiled at the start |

A field-of-view factor is not one of them: `camera.setFovScale` is any mod's, with `camera.write`. What would move each
Rust mod's power into the public API is in [game/DESIGN.md](../../game/DESIGN.md#the-mod-trait).

## On, off and required

A system mod's `mod.toml` says when it is on, in a `system` object (only a system mod's is read):

```toml
system = { enabled = "with-mods", required = false }
```

A run turns a system mod off with `HOS_SYSTEM_MODS_OFF` and sets any mod's
setting with `LONGSHOT_SET` ([below](#a-setting-for-one-run-claysong_set)).

| `enabled` | Means |
|---|---|
| `"with-mods"` (the default) | on when the player has at least one mod of their own. In a game with no mods it is not even read, so a game without mods still starts nothing of the mod system ([gate 5](../dev/reference/parity-gates.md#gate-5-nothing-started)) |
| `"always"` | on in every game, with mods or without: the script runtime runs that mod in a game with no mods too. For a system mod every player has, such as the [Discord status](#the-discord-status) (the first, which changed gate 5: [what it costs](#what-it-costs)) |
| `"off"` | off until the player switches it on |

`required: true` means the player cannot switch it off: the Mods tab's switch, `mod disable` and the launcher refuse
(`system_required`), and an `"on": false` in `profile.json` is not taken. Only the mods the game needs to be set up
and played are required:

| Required | Why: what breaks without it |
|---|---|
| `system/graphics`, `system/audio`, `system/controls`, `system/interface`, `system/gameplay`, `system/developer` | each declares one of the menu's settings areas, the engine's own settings the renderer and host read from it (`api::settings::AREA_MODS`): without it those settings have no rows and no declared values |
| `system/prompts` | the button prompts' textures the host builds for the player's controller: it alone writes them where the game keeps them while it runs, so without it the prompts show the wrong buttons |
| `system/menu` | the Insert menu itself: without it there is no menu, so no way back to switch anything on again in the game |
| `system/mods-tab` | the Mods tab, where the player switches mods and answers permission prompts: without it a mod switched off could only come back through the launcher |

Every other system mod is optional (Widescreen UI, Shadows, Grass, HDR, Scene, Camera centering, Controller speaker,
Sprint and walk, Cheats, Area names, the text mods, the Discord status, the mod inspector and the rest): off, it does
not start, and its settings' rows leave the menu (their values are kept for when it is on again). Scene is optional
though Widescreen UI reads it: with Scene off the world counts as drawn, so the output effects run as in play and the
Ultrawide menus row's sides do not show; the picture, the HUD and the game play as before. An optional mod's settings that the
renderer or the host reads (`"abi"`, fields of the settings snapshot) take their declared defaults while it is off:
HDR off is HDR off. The player switches a system mod
in the Mods tab's **Built in** group, which comes before their own mods (under **Your mods**). The switch takes effect
at once, as for any script mod with nothing a start makes ([lifecycle](scripting.md#when-the-player-turns-your-mod-off)). The profile's `profile.json` gets the
mod's entry (`{ "id": "system/mod-inspector", "on": false }`) only once the player changes the switch. Until then the manifest's
default holds, including a later release's.

A system mod's switch is `profile.json`'s entry in every game with a profile, with mods of the player's or none: a
game with none reads `profile.json` for the system mods' entries alone (2026-11-20; before, it took the defaults, so a
player who switched the Discord status off in a game with no mods had it on again at the next start). A game started
without a profile (no `LONGSHOT_PROFILE`) has the system mods alone, as their defaults say, and writes nothing.

Safe start (`HOS_NO_MODS=1`) is a game with no mods: it loads the `"always"` system mods, and no other and none of the
player's (today that is `system/discord`, which kept the Discord status there as it was before it was a mod).
The profile's `profile.json` is read for their switches only, so a status the player switched off stays off there, and it is never
written. A safe start for one start comes from the builder: `CLAYSONG_SAFE_START=1` (`Longshot.exe play --safe-start`,
the launcher's Safe start) starts no player mods that run, system mods still start, and the Mods tab's **Safe start**
line says "Started without mods (safe start)"; otherwise the line says how to ask for one
(`game/crates/longshot-game/src/safe_start.rs`).

`HOS_SYSTEM_MODS_OFF=<name>[,<name>...]` (or `*`, every one) keeps those system mods from being looked at in this run
([switches](../dev/reference/switches.md)). The parity gates set `*`; the Discord status's old `HOS_DISCORD=0` is
`HOS_SYSTEM_MODS_OFF=discord`.

### Working on a system mod: HOS_SYSTEM_MODS_DIR

`HOS_SYSTEM_MODS_DIR=<dir>` (development only) reads the script system mods from `<dir>/<name>/`, a checkout's
`game/mods`, instead of the copies embedded in the program. Their sources are run as they are (the table still says
which names are system mods, so a folder there that is no system mod is not loaded), and the log says so at the start. They then reload as a folder mod does ([hot reload](dev.md)): a saved
change reloads the mod, and so do the inspector's **Reload** and <kbd>Shift</kbd>+<kbd>F8</kbd>; what needs a restart
(its `mod.toml`, sites, permissions) still waits for one. A game with no profile watches the folder too (its notices cover it). The built-in Rust mods are compiled into the game and are not
changed by it. It is read from the environment only (`claysong_env.txt` sets no `_DIR` switch):

```sh
HOS_SYSTEM_MODS_DIR=$PWD/game/mods ./Claysong ...
```

### A setting for one run: LONGSHOT_SET

`LONGSHOT_SET="<mod id>:<key>=<value>[,...]"` sets any mod's settings for one run, over the player's, and never writes
them (not to `longshot_options.ini`, not to the mod's storage): `longshot-builder play --set <mod id>:<key>=<value>`
(repeated for each) passes it. A value is written as the options file writes it (a toggle `1` or `0`, a choice's
index, a number, a text; `\,` is a comma in it); one the setting does not take is said in the log and the player's value
kept, a malformed entry said and left out (`game/crates/longshot-game/src/run_set.rs`). A test run's switches that set one
setting each are these now: `system/cheats:debug_tools=1` (was `HOS_GAME_CHEATS=1`),
`system/cheats:heart_protection=1` (`HOS_GAME_PROTECT_HEARTS=1`), `system/skip-title:skip_opening=1`
(`HOS_SKIP_OPENING=1`) and `system/discord:appId=<id>` (`HOS_DISCORD_APP_ID`).

## The claysong/mods API for system mods

```ts
import { inspect, logs, restart, setEnabled, reload } from "claysong/mods";
```

| Member | Permission | Gives |
|---|---|---|
| `inspect()` | `mods.inspect` | A frozen `ModsSnapshot`: every mod the game has a row of (system mods first), each with its state, its script's time (the last frame, over a second, the most, the budget used, its last 120 frames), faults and warnings, the last fault and where its time went, `lastSlow` (its last frame over the 2 ms warning, warned or faulted, as numbers: `frame`, `faulted`, `cpuMs`, `wallMs`, `apiMs`, `apiCpuMs` (the API's own CPU on the mod's thread, which its budget counts), `kernelMs` (the kernel's time for the thread: page faults, swapping; never counted; about 0 on Windows, which does not tell it apart), `apiCalls`, `calls` (the costliest 8 of the API's calls by name: `{ name, ms, cpuMs, count }`), `gcMs`, `gcRuns`, `ownMs`, `pageFaults` (null where not counted); null before one), heap and collector, subscriptions, its UI's nodes and ops, and its claims; and `native`, a native mod's time (its main-thread callbacks' CPU time in the last frame, over a second and the most, its hook sites' time and count, all of it since the start; `null` without native code), with the snapshot's `nativeMs`, every native mod's last frame together. There is one snapshot per frame: the same object for the rest of that frame |
| `logs(id)` | `mods.inspect` | That mod's last 50 lines: its log, its faults, its stop (`{ frame, level, text }`) |
| `restart(id)` | `mods.control` | Starts again a mod that was stopped by its faults, or whose entry failed (true), at the next frame |
| `setEnabled(id, on)` | `mods.control` | The Mods tab's switch, kept in the profile's `profile.json`. It returns false for a required system mod switched off, and for a mod whose code waits for the player's acceptance. A mod that lacks a grant gets the prompt first, as from the tab |
| `reload(id)` | `mods.control` | A reload of a folder mod, dev mode or not (true when there is one to make) |

An id that is no mod's is `ArgumentError`. A call without the permission is `PermissionError`. The types are in
the API's `claysong.d.ts` (`InspectedMod`, `ModsSnapshot`, `ModLogLine`, `SlowFrame`).

**What it costs.** The numbers are counters the script runtime keeps anyway at each frame's end (`script::budget`):
a ring of the last 120 frames' times (`History`), the frames over the warning, the collector's time, and the last
fault's breakdown. `lastSlow` is that frame's cost counters (`Cost`, which the budget keeps to say where a slow
moment's time went), kept as a `Slow` at the frame's end only when the frame was over the warning. Nothing more is
measured. (The service that hands them to `inspect()` is `api::services::inspect`.) `inspect()`
builds its snapshot only when it is called, at most once per frame. The log lines
are copied as they are written, at most 100 a second per mod.

**A mod's own time, for any mod.** `stats.modTime()` of `claysong/stats` gives a mod its own script time, with no
permission: `{ id, frameMs, averageMs, maxMs }`, the same numbers as its row here (the last frame, over a second, the
most), or null while it is not measured. A read has the view made for a second after it (60 frames), so the first read
(and the first after a second with none) finds null and the next frame's has the numbers; read it a few times a
second, not every frame. `stats.mods()` gives every running mod's, in the rows' order, and
needs `mods.inspect`. In the fake game, `game.modStats(id, { frameMs, averageMs, maxMs })` sets what they read.

## System mods as libraries

A system mod may list `exports` and be called by any mod, as any library is
([mods together](mods-together.md#system-mods-as-libraries)): a mod names it in its `dependencies`
(`"system/discord"`, or `"? system/discord"` to run without it), imports it (`import { setActivity } from
"mod:system/discord"`, an optional dependency on a system mod included), and each call runs in the system mod with the
system mod's own permissions. The caller never holds `ipc`, `mods.inspect` or `mods.control` by calling one: it holds
what its own manifest was granted. What a system mod exports is its API to other mods, so it guards what needs a
permission of the caller's (`guard`), keys what it keeps by `caller()`, and limits each caller.

- The resolver takes the build's system mods as installed (`api::system` found them in the game folder and trusts
  them by the build's table): nothing is fetched. A range is against the system mod's own `version`.
- Switched off by the player, a system mod is a mod that is off: a required dependent does not load
  (`dependency-disabled`), an optional one runs and its calls are refused (`ModCallError`, `not-running`).
- Its types are its `mod.d.ts` beside `mod.toml` (committed; written by `Longshot.exe mod types --lib`), and the `api`
  crate's build (its `build.rs`, at each build: the declarations are not checked in) puts them into the API's
  `claysong.d.ts`: a dependent's `types/` (`Longshot.exe mod types`) has `"mod:system/<name>"` with no portal and no
  path. A change of its exports is a `Longshot.exe mod types --lib`; the next build of the game's Rust takes it.
- The fake game runs this checkout's system mod beside a mod that depends on it (`game.systemMod(name)`; `{ off: true }`
  switched off), as the game runs its build's ([tools.md](tools.md)).

## The mod inspector

`system/mod-inspector` is on whenever the player has a mod. Its key opens it: **F8** until the player binds another in
its page of the Mods tab. Shift+F8 is the game's, not the inspector's: it reloads every folder mod
([hot reload](dev.md)), and holds no action on F8. It is a [fullscreen window](ui.md#windows-and-the-games-input) that takes the
input as it opens: the player opened it on purpose to read it, so the game gets no input while it is open, the arrows or
the D-pad move between its controls, the shoulder buttons (Home and End) between its tabs, Enter or A presses, and
Esc, B or its close box closes it ([the player closing a window](ui.md#windows-and-the-games-input)); its key's action
does not fire while the window has the input. It fills the screen, an ultrawide's too: the game lays its table, graphs
and lists out in the room there is (UI's layout), and each graph is drawn at the size its Canvas was laid out at.

It is laid out as a desktop tool, every part in a box of its own and nothing over another (its tests lay it out with the
game's own layout, as `mod test` does): a **header bar**, then the **tabs**,
then their content. The header bar has its name and whether it is reading (four times a second) or paused, **Pause**,
which holds the numbers still to read a spike, and the summary: the mods' scripts' time this frame (green, amber past half
the 4 ms all of them may take, red past it) and over a second with a mod's most in a frame, a native mod's time (with
one), the mods running and those stopped, the faults and the frames over the 2 ms warning, and the mods' heap together.
Every label is one line, cut with an ellipsis where its column is narrower; the table's numbers are right-aligned in
columns of their own. The focus runs from the header to the tabs, the table and the mod beside it, and the table has it as
the window opens. Three tabs:

| Tab | Shows |
|---|---|
| **Mods** | every mod in a table: its name, its state (running, starting, waiting for permissions, stopped by faults, did not start, off, not loaded), its script's time this frame, over a second and the most, a bar of the frame's budget it used, its faults / frames over the 2 ms warning, its heap; a totals row (the mods' time against the 4 ms all of them may take). A column's header sorts by it, the most first (a name: A first), an arrow beside its title saying which way; again turns the order round; again is the load order. Beside the table, the mod chosen in it (moving the table's selection with the arrows or the D-pad shows each in turn): its state and why, **Restart** for a mod stopped by its faults, **Turn off** or **Turn on** (not the inspector's own, nor a required system mod off), **Reload** for a folder mod; its last fault; its numbers as tiles (this frame, over a second, the most, the budget used, heap, collector, faults, slow frames: over the warning); a graph of its last 120 frames, a bar each, amber past the 2 ms warning and red past the 5 ms a callback may, with the warning, the callback's and the 8 ms fault's lines; a click on the graph marks the frame under it; for the keyboard and the controller, **Frames ago** (a slider), **Slowest** and **Newest** mark a frame and say its time; its subscriptions, UI nodes and ops, claims and switch; its native code's time (a native mod); its last slow frame (`lastSlow`: over the warning or a fault for time) as bars: each of the API's costliest calls by name, the API's other calls, the collector, its own JavaScript, with its CPU and wall-clock time and major page faults; its log, level-coloured, with **Show** (everything, info and up, warnings and errors, errors) |
| **Log** | every mod's last lines together by frame (the newest 200; each mod keeps its last 50), with **Mod** and **Show** filters |
| **Frame** | every mod's last 120 frames stacked across the screen, the six of the most time over a second by name and the rest together, with the 4 ms all-mods warning; a click or **Frames ago** marks a frame, and beside the graph the marked frame's total and each mod's time in it |

It remembers its tab, sort, the mod chosen and the filters, in its own `storage.global` (the key `view`).

Its setting **Mod inspector corner line** (the Debug tab's Developer rows, and its page on the Mods tab) shows `mods: 1.2 ms, 0 faults` in the screen's top right corner, always.

**What it costs.** With the window closed it costs next to nothing: it is unmounted, nothing of it is fetched or sent,
and only its key's action runs. While it is open it reads `inspect()` four times a second (the corner line twice a
second), and `logs()` only for what shows them; only the tab shown has its content, and nothing of it runs a frame
between those reads but a click on a graph. The graphs are draw lists made from the snapshot's history at each read,
a command a frame and a mod at most (some 140 for a mod's, under 860 for the Frame tab's seven series), sent only when
they changed. Sizes are virtual px (1080 high, wider on an ultrawide screen), scaled to the picture, so it reads the same
on a 4K screen. Its source is
[`game/mods/mod-inspector/src/main.tsx`](../../game/mods/mod-inspector/src/main.tsx), TSX on
[`claysong/ui`](ui.md) that the game compiles as it loads it, as any mod's (the game build installs `src/` itself, with no Node), and its tests are in
`test/`, against the fake game.

## The Discord status

`system/discord` is the player's Discord status (Rich Presence): "Playing Claysong" and the time played, and under it
where Hero is and his age over his hearts, Gold Spider tokens and pieces of heart ("Hill Village - Adult" over
"❤️ 2.75/3 · 🕷️ 12 · 💗 2"), or the version on the title screen ("v3.0.0 RC7"). It was the engine's own C until
2026-11-20, and says the same texts: its tests hold a table of what that C said for 270 states and 500-odd templates
(`game/mods/discord/test/golden.json`, made from the C before it was deleted, its maps made up). The place
is the name the player's game shows for it, in the game's language: the mod reads it from the player's own game with
[`read.mapName`](content.md#reading-the-games-data) (`content.read`), once a map. A boss's room reads as the place it
is in. A map the game names no place for, or one whose name is still being read, shows the map's own name
(`SomePlace_Adult`). The mod keeps no list of the game's maps or places.

It is the whole of the status: the engine has no Discord client of its own. The mod talks to the Discord client on
the PC itself, over [`claysong/ipc`](ipc.md):

| | Where | What |
|---|---|---|
| What the status says | `src/status.ts` | the place: `game.state().map`'s name as the player's game names it (`src/main.ts` reads it with `read.mapName`, the map's own name until then), the age, `player.state()`'s `life`, `maxLife`, `rupees`, `skulltulas` and `heartPieces`, `claysong.version.claysong`, the player's templates (its settings); Hero "in a map" while he was seen in the last 90 s (the pause menu, a cutscene and a load keep him out a while) |
| Discord's protocol | `src/discord.ts`, `src/main.ts` | frames of `<op u32 LE><length u32 LE><JSON>`; the handshake `{"v":1,"client_id":<appId>}` answered by a frame (Ready) within 2 s; `SET_ACTIVITY` with a nonce and the game's process id (`ipc.pid`); a Ping answered by a Pong of its payload; a Close ends it. Discord's rules: a line cut to 128 bytes at a whole letter and left out under 2, a picture that is an art asset's key, never a URL (else `claysong`), the JSON made by `JSON.stringify` |
| Where Discord is | `src/main.ts`, mod.toml's `"ipc"` | `discord-ipc-0` to `9` (and Flatpak's `app/com.discordapp.Discord/`, Snap's `snap.discord/`) in the first of `$XDG_RUNTIME_DIR`, `$TMPDIR` and `/tmp` that is set, as the engine's C chose; `pipe:discord-ipc-0` to `9` on Windows. The broker opens them when the game is confined |
| The rate | `src/main.ts` | a change sent at once, but never sooner than 15 s after the last send (then when those 15 s are up); the last again every 60 s (the keep-alive). A send that fails, or Discord closing, ends the connection |
| Reconnecting | `src/main.ts` | a sweep of the endpoints every 15 s while none answers; while disconnected it does nothing else |

**Its switch** is its switch in the Mods tab (Built in > Discord status), the one every mod has, kept in the profile's `profile.json`:
off, the mod does not run at all, and tries no connection. It was the Insert menu's Gameplay > Discord status and its
line `discord_status=`; that line is not read any more.

**Its settings** are its page in the Mods tab, scope global:

| Setting | Default | Was |
|---|---|---|
| `text`, Status text | the place and age over the hearts; the version on the title | `discord_text=` |
| `image`, Picture | `claysong` (the application's art): an art asset's key; a URL is not taken (`claysong` is sent instead) | `discord_image=` |
| `imageText`, Picture's text | `Claysong {version} {build}` | `discord_image_text=` |
| `appId`, Discord application id | Claysong's application, `1570559772111933578` | `discord_app_id=` |
| `modsMaySet`, Let mods set my Discord status | off | (new: [other mods](#other-mods-and-the-discord-status)) |

The old lines are not read: a player's texts from before the mod start again at their defaults. The Insert menu's row
is gone: its key `discord_status` is retired, never reused (`tests/test_menu_ini_keys.py`'s `RETIRED`). It has no menu
row and no place:
the Mods tab switches the mod (`game/mods/discord/README.md`). `HOS_SYSTEM_MODS_OFF=discord` keeps the mod off for the run, and
`LONGSHOT_SET=system/discord:appId=<id>` sets the application id for the run, over the `appId` setting.

### What it costs

It is `"always"`: every game runs the script runtime with this one mod, mods or none, and Safe start too (as the status
ran there before). It is kept to almost nothing while Discord is not running:

- one timer: every 15 s a sweep of Discord's endpoints, an attempt after another (up to 30 on Linux, 10 on Windows), each
  made by the engine of mods' network on a thread of its own that ends with it, beside the engine's own thread (each
  512 KiB, no name: [gate 5](../dev/reference/parity-gates.md#gate-5-nothing-started) lists them); no look at the game,
  no event but its settings' `changed`;
- measured in the C runtime's game-free harness (2026-11-20, before the game side moved to Rust): its heap 625 KB after the
  first sweep and 629 KB after the second; a frame with nothing due costs it 0 ns of script CPU, and the runtime's frame
  step about 0.4 µs against 2 ns with no mod at all; the frames of a sweep about 2.6 µs each;
- switched off in the Mods tab: it does not run at all;
- Discord running: a look every 2 s and at each map loaded, and a send at most every 15 s.

The texts are English, as the engine's were: the places' usual names, "Child" and "Adult". The player's templates are
theirs to translate (the `text` setting).

## Other mods and the Discord status

`system/discord` (version 0.3.0) exports `setActivity` and `clearActivity`, so another mod can put its own lines in the
player's status: a fishing tally, a speedrun's split. Its types are in the API's `claysong.d.ts`; the
[discord-status example](examples/discord-status) is one such mod.

```ts
import { setActivity, clearActivity } from "mod:system/discord";   // "? system/discord >= 0.3.0" in dependencies

await setActivity({ details: "Fishing: 12 caught", state: "GreatLake", smallImage: "fish", smallText: "Fishing",
  priority: 60 });   // { shown: true }, or { shown: false, reason }
await clearActivity();   // { shown: false }: Claysong's own status (or the next mod's) shows again
```

- **A slot each.** Each calling mod has one status, keyed by `caller()`; a call replaces that mod's last.
- **Which shows.** The slot with the highest `priority` (a whole number 0 to 100, 50 when not given), the latest set on a
  tie. With none, the status is its own: the place and the hearts (the player's Status text).
- **What a mod sets**: `details` and `state` (the two lines, which replace the player's lines while its slot shows),
  `smallImage` (an art asset's key of the Discord application, never a connection) and `smallText`, and
  `startTimestamp` (whole Unix seconds, years 2001 to 2286: the time Discord counts from, a split's start; else the
  game's start). The large picture, its text and the application stay the player's: they say which game and which
  build this is, so a mod never passes for another game or hides the version a bug report needs, and the application
  is the player's choice. Any other field, or a field of the wrong type, is `ArgumentError`.
- **Discord's rules**: a line cut to 128 bytes at a whole letter and left out under 2 bytes, as the status's own; a
  small picture that is not an art asset's key is `ArgumentError`, a URL (`https://`, `http://`, any `:` or `/`)
  included.
- **No links.** Discord's media proxy fetches a picture's hero itself, so a connection would carry what a mod read off the PC
  with no `net:` grant, and tell a server when the player plays. So every picture is an art asset's key of the
  application, the player's own too: a Picture setting that is a connection (one a player set while links were taken) sends
  `claysong` instead.
- **The rate.** One send queue for everything, as before: a change at once, never sooner than 15 s after the last send.
  And each mod calls `setActivity` and `clearActivity` at most 10 times in 10 s together (`LimitError` past that, its own
  count: another mod's calls are not counted against it).
- **The answer**, `{ shown, reason? }`: `shown` true when its slot is what Discord shows (or will, at the next send);
  else `reason`: `"disabled-by-player"` (the player's Let mods set my Discord status is off), `"off"` (the status sends
  nothing: its application id is not one), `"discord-not-running"` (no Discord client is connected: the slot is kept,
  and shows when one is), `"lower-priority"` (another mod's slot shows). `clearActivity` answers `{ shown: false }`.
- **A mod that stops** (turned off, its faults, its dependency gone) loses its slot: the status looks at `running()` of
  each slot's mod whenever it is made again (every 2 s while connected, and at each call). There is no stop notice to
  other mods, and a mod's own `stopping` cannot clear it (a call made as it stops is never made: its caller is
  gone), so nothing is asked of the mod.
- **The player's control**: the setting Let mods set my Discord status, off until the player turns it on. Off, no
  mod's slot shows (the slots are kept), and each call answers `disabled-by-player`. Which mod sets the status now is said in the game's log, at each change (`Discord: the status is
  mooki/fishing's now (priority 60)`, `Discord: the status is its own again`); a setting cannot be read-only text yet, so
  the Mods tab's page does not show it.
- **Permissions.** The calling mod needs `discord.status` ("Can change your Discord status, which your Discord friends
  see", medium), asked for at its prompt like any permission: what it sets is on the player's Discord profile, under
  their name. Without it, `setActivity` and `clearActivity` throw `PermissionError` (`permission` is
  `"discord.status"`; a `guard` of [claysong/mods](mods-together.md#who-is-calling-and-guarded-exports)). The call runs
  in `system/discord`, with its `ipc` and `state.read`: the calling mod gets neither.
- **Game data stays on the PC** (spec 12.5). What Discord shows leaves the PC, so `discord.status` and `ipc` count as a
  way off it: a manifest that holds `discord.status` with raw game data (`romfs.read`, `memory.read`) is refused, and a
  mod with raw game data that calls `setActivity` is refused before the call runs (`ModCallError`, `refused`), since
  `system/discord` holds `ipc` ([mods together](mods-together.md#game-data-stays-on-the-pc)).
- **Off.** The Discord status switched off by the player: a mod that needs it (`"system/discord"`) does not load; one
  that names it optional runs, and its calls are refused (`ModCallError`, `not-running`).

## Settings and switches that were the engine's

A system mod's settings and switch are its own, in its store and in `profile.json`, from their defaults: the engine's
old `longshot_options.ini` lines for them (`discord_*=`, `discord_status=`) and an older list's `"cheats"` are not
read. (They were carried over once before the mod API's clean break.)

## Built-in Rust mods

Some of Claysong's built-in mods are Rust: cheats, Camera centering, Scene, Settings, shadows, Grass, HDR,
Sprint and walk, Voice language and Widescreen UI. Each is Rust because it
needs what the public API does not give a script yet, or native code on the same hit (each one's reason:
[game/DESIGN.md](../../game/DESIGN.md#the-mod-trait)); the rest are TypeScript. The game is built with them (each folder of `game/mods/` with a `Cargo.toml` is one, a crate the
game's registry of native mods lists), so nothing of theirs is in `SYSTEM_FILES`. Each is one folder of `game/mods/<name>/`, laid out as a mod is, and reads as an example of one:

| File | What it is |
|---|---|
| `mod.toml` | Its manifest, in the [player's format](manifest.md): `id` (`system/<name>`), `name`, `version`, `description`, `permissions`, `sites` (the game's hook sites its handlers use), `settings` (each with its `place` in the Insert menu) and `system`. It names no code: the folder's `Cargo.toml` makes it a Rust mod. The game's build reads it with the game's own reader, and a bad one fails the build, naming the mod and the error |
| `sites.toml` | The hook sites the mod alone handles, in the one format of every owner's sites ([hooks](../dev/reference/hooks.md#the-format)), read with the core's by the same reader: each site's definition and where it is in each supported game build (its `builds.<id>` entry; `Longshot.exe mod sites port` writes a new build's). A build with no place for one of its required sites leaves the mod out, and the game holds it back, "not available for your game version", saying which. A mod uses only the core's sites and its own (a test reads its `mod.toml` and sources). A mod that handles only the core's sites has none. Text speed and size (`game/mods/text`, TypeScript) is the whole example: its site's row and its `rules.toml` over it, named nowhere else |
| `src/hooks.rs` | Its sites' callbacks: what runs at each site, over the site's registers. On an outcome site (one that changes the game's outcome on a worker thread, which takes no handler at run time: Voice language's `options.voiceWritten`) it is an engine callback, listed in the crate's `ENGINE_CALLBACKS` and installed at start by `longshot-game` (its registry's `NATIVE_ENGINE`) whether the mod runs or not; it reads a value the mod sets while it runs |
| `src/lib.rs` | The mod (`api::Mod`) and its one entry point, `api::native_mod!(<the mod>, keys: [<the setting keys its code reads>]);`: the `pub fn new()` the game's registry calls when the mod starts, and a compile-time check that each key is in its `mod.toml`. The mod reads its manifest, if it needs it, from `cx.manifest()` |
| `effects/*.glsl` | Its screen effects' shaders, carried in its code (`include_bytes!`) and compiled when it makes the effect and run through `claysong/gfx` as a script mod's are (`ModApi::gfx`; [Output effects](gfx.md#output-effects)) |
| `Cargo.toml` | Its crate, `sysmod-<name>` |

The sites a built-in mod uses stay the core's (in `game/sites/sites.toml`, not the mod's `sites.toml`) when something
other than that mod uses them too: a public API, the core's own features, or several mods. Its handler then goes on the
core's site through its manifest's `sites`, and the shared game access stays in the core (`game_core::heart_protection`, `game_core::state`):

| Site | Used by | Why it stays the core's |
|---|---|---|
| `camera.lens` | the camera API (Field of view, TypeScript, is its `setFovScale`) | The core's engine callback there is the camera API's lens (`game_core::camera::lens`): it applies every mod's field-of-view factor, tells a mod's camera the angle and puts an override's in place. No mod has a handler there |
| `player.lifeHit`, `player.lifeWrite` | heart protection (the Cheats mod's Debug row, input movies, the test runs' switch); the mods' last damage rules (Damage taken, TypeScript, is one) | The core's engine callbacks there are heart protection, and at `player.lifeWrite` Hero's last rules (`rules.damageTaken`'s `last`). `rules.lifeHit`, the mods' damage rules at the same instruction, is the core's too. No mod has a handler there |

A built-in mod may declare as many settings as it has (a player's mod at most 64). A built-in mod's settings are any mod's ([settings](settings.md)): `store` (`"options"`: kept in the player's `settings.toml`
under its id, which never changes; `"run"`: never kept), `place`, `presetExempt`, `shownIf`, `lockedBy`, `defaultText` and `hints`
are fields every mod's setting may have, and a script mod's and a Rust mod's are read and kept by the same code. What a
built-in mod's alone may have is a `"button"`, `hidden = true` (no row anywhere, neither in the Insert menu nor on the
mod's page: a value the game keeps for itself, such as Auto (this PC)'s fingerprint, or a developer's choice that was
an environment switch; kept, listed by `claysong --list-settings` and set for a run with `LONGSHOT_SET` like any other),
`switch = "RX_VK_..."` (the environment switch that sets it for a run, as `LONGSHOT_SET` would: read from the game's process
environment, which the builder makes with `claysong_env.txt` resolved, by `longshot-game` `run_set.rs` `switches`; with
`switchValues`, a choice's switch value per option, `switchScale`, a slider's multiplier, and `switchAdd`, added to it; [switches](../dev/reference/switches.md#switches-that-set-a-setting)),
and, until input movies name settings by key, a `legacyId` (its old option number).

**The registry.** `longshot-game`'s `build.rs` walks `game/mods/*/` and makes the registry of the native mods
(`longshot-game/src/registry.rs`): for each folder with a `Cargo.toml` or a manifest with no `runtime`, its `mod.toml` checked by the game's reader
(`api::manifest::native`) as the game is built, embedded, and parsed once into the manifest the loader, the Insert
menu's start-up rows and the input movies read, and its constructor, which runs only when the loader starts the mod.
Its test checks every built-in mod's manifest; `api::native_mod!` checks each crate's setting keys at compile time.

**Adding a built-in Rust mod:**

1. Its folder, `game/mods/<name>/`: `mod.toml` (`id = "system/<name>"`), `Cargo.toml` (`name = "sysmod-<name>"`,
   `api` among its dependencies), and `src/lib.rs` with the mod and its `api::native_mod!` line.
2. Its crate in the three lists cargo needs and a build script cannot write: the root `Cargo.toml`'s workspace
   `members` and `[workspace.dependencies]` (`sysmod-<name> = { path = "game/mods/<name>" }`), and
   `game/crates/longshot-game/Cargo.toml`'s `[dependencies]` (`sysmod-<name>.workspace = true`).
   `longshot-game/tests/registry.rs` fails while one of them is missing.

**A mod of settings alone** (Audio, Controls, Developer, Gameplay, Graphics and Interface: the declarations of the
engine's own settings, whose effects are the renderer's and the host's) is its folder's `mod.toml` and README alone: no
crate and no `runtime`. The registry lists it as a native mod that does nothing itself (`api::mods::Declarations`), and
its test holds each of its settings to `store = "options"` or `"run"`.

Nothing else names it: the registry finds it by its folder. The game's own code names a mod's crate only for a bridge
to the host (the controllers' reads, the widescreen picture), each listed in that test.

`Longshot.exe mod check` reads a folder as a player's mod, so it refuses a built-in one's `system/` id.
The built-in mods are checked as the build takes them instead (`modtool`'s `check_built_in`, run over every
`game/mods/*` by its test `every_built_in_mod_passes`): a script one by the system mods' reader and every rule of
`mod check`, a Rust one's `mod.toml` by `api::manifest::native` and its `sites.toml` by the tables' reader.

## Making a system mod

1. Put it in `game/mods/<name>/`, laid out as `Longshot.exe mod init` lays out a mod: `mod.toml` with
   `id = "system/<name>"` and its `system` object, its TypeScript in `src/`, a `tsconfig.json` that extends
   `game/mods/tsconfig.base.json` (the other mods' four lines; `game/mods/.gitignore` is every mod's), the API's types
   in `types/` (written by `Longshot.exe mod types`, not committed), and `test/`. There is no `package.json`: nothing
   needs npm. `src/` is what ships and what the game runs (it compiles it as it loads it): `mod.toml`'s `entry` is
   `src/main.ts`. Everything is shipped but the top-level `test/`, `types/`,
   `node_modules/`, `package.json`, `package-lock.json`, `tsconfig.json`, `claysong-env.d.ts` and names starting with
   `.`; so the embedded files are the sources the game runs.
2. Test it with `Longshot.exe mod test` in its folder. The fake game trusts a mod as a system mod by its folder
   (`game/mods/<name>` of a checkout). It gives `inspect()` the numbers a test sets (`game.modStats(id, {...})`,
   a stand-in's log lines for `logs()`: `{ logs: [{ frame, level, text }] }`, and its `lastSlow`, what is left out
   worked out as the host does).
   It records what `mods.control` asked (`game.controls`) without switching anything.
3. After a change, run `cargo run -p schema-gen` (and `Longshot.exe mod check --types` for the types). Every change to a system
   mod's files changes the files embedded in the game side (`liblongshot_rs.a`), which `api`'s build script makes again
   at its next build, so testing a change in the game takes that build, or `HOS_SYSTEM_MODS_DIR` without one.
4. A menu row of its own is not needed: its declared settings are its page in the Mods tab.

## For contributors

- **Embedding.** `api`'s build script writes `SYSTEM_FILES` (`schema::emit::system_mods_rust`): `include_bytes!` of
  each shipped file, so they are in the game side's library and nothing is installed. The builder takes out an older
  build's `system_mods/` folder.
- **Loader.** `api::system` scans the folder (`embedded_dir`) through `api::system_disk::SystemDisk`, which the game's
  disk lays over it (`longshot-game` `runtime::disk`). `api::loader`
  (`scan_systems`) makes the row: its grants, its required flag, the system-only refusal for every other row, no dev
  watch; native system mods come from the compile-time list in `longshot-game`. The loader puts system mods first,
  keeps them from being moved, and writes their switch only once changed (`put_systems`); it reads `profile.json` for their switches with no mod of the player's and in Safe start too (Safe start
  never writing). The Mods tab (the mods-tab system mod, `game/mods/mods-tab`) groups them under **Built-in**, by their `system/`
  id: only the loader gives one.
- **The Discord status.** All of it is `game/mods/discord` (TypeScript: `src/` ships as it is, and the game compiles it); its
  tests, in the fake game against a fake Discord (`game.ipc`), are `test/`. The engine's part is generic:
  [`claysong/ipc`](ipc.md) (`api::services::net`, the engine `host/net_engine.c`), the `"always"` start
  (`api::system`, `api::loader`), a system mod as a library (`api::services::together`: the exports of the build's system mods are
  known while they are off) and `time.gameStarted()` (`api::services::time`). Its API to
  other mods is `src/mods.ts` (the slots) and `src/main.ts`'s exports; its tests' callers are `test/callers/`, and
  `test/fake-discord.js` the fake Discord client a dependent's tests use too.
- **Tests.** `api::system`'s: the embedded files are the shipped ones and hash to the table; `api::system_disk`'s: the
  embedded files are read and the game folder's never. `game/crates/api/src/loader/tests.rs`: the switch from `profile.json`. `game/crates/api/vectors/resolve.json`'s "system mods:" cases. `game/mods/mods-tab/test/tab.test.ts`: the Built-in group. `game/crates/api/src/manifest/schema/tests.rs`: a
  `system/` id refused by the manifest reader. The inspector's own tests: `game/mods/mod-inspector/test/`.
