# Unsafe mods

> **Preview (API 0.1, milestone M11 of the [Plan](https://git.upstream.invalid/ClaysongDev/Claysong/wiki/Modding-API-Plan)).**
> Built and checked without the game; not yet played. The design is the
> [Modding API Spec](https://git.upstream.invalid/ClaysongDev/Claysong/wiki/Modding-API-Spec), sections 8.3 to 8.5, 12.4,
> 12.5 and 15.4.

Most of what a mod wants, the named API gives safely: facts about play, writes inside a deny list and ranges, data rules,
named hooks. The **unsafe tier** is for what it cannot reach yet: the game's memory by address, the game's own files, and
hooks at places in the game's code the team never named. These give a mod the run of the game, so they are marked
**Unsafe** in the same words everywhere, asked about in the game's own prompt, and reviewed by a person for every
release on the portal.

## For players

A mod marked **Unsafe** in the Mods tab ("Unsafe: full access to the running game, only for mods you trust") holds at least
one of these:

| Permission | What the game tells you | Risk |
|---|---|---|
| `memory.read` | Can read all of the running game's memory. Full access to the running game: only for mods you trust | unsafe |
| `memory.write` | Can change the running game's memory directly, which can run any code on your PC, as you, with full access to your files: only for mods whose source you trust | unsafe (see below) |
| `hooks.unsafe` | Hooks the game's own code where Claysong never named a place. Full access to the running game: only for mods you trust | unsafe |
| `romfs.read` | Can read the game's own files on this PC (never with the network) | high |

What that means, plainly:

- **It can crash the game or damage a save.** Claysong checks every address and every write against the game's memory map,
  so a mistake is refused rather than a crash, but a mod that writes the wrong value in the right place can break your
  game. Keep a copy of your saves.
- **`memory.write` is as much as running native code.** The game follows its own pointers without a check (the game's
  code was compiled for the Switch, where the hardware kept it in its memory), so a mod that writes a pointer the game
  then uses makes the game read and write anywhere in its process, and so run any code, as you. Grant it only to a
  mod whose source you trust. Unlike a mod's hook sites, it has no code of its own to accept: the prompt is the only
  question.
- **Your game data stays on your PC.** A mod that reads the game's memory or files (`memory.read`, `romfs.read`) cannot
  also hold the network, a co-op room or your Discord status (`net:...`, `net.lan`, `session`, `discord.status`): the
  game refuses such a mod before it loads.
- **The process sandbox is what bounds it.** Claysong confines the game at every start (Landlock and seccomp on Linux,
  an AppContainer on Windows; [the sandbox](../dev/reference/sandbox.md)): its own folders, and no network of its own.
  A player's script mod runs only in a confined game, so an unsafe mod can do what the game can and no more. With the
  sandbox turned off (`HOS_SANDBOX=0`, for debugging) it can do what you can.
- **A yes to the unsafe tier lasts the run.** The grants are kept in the profile's `trust.json`, which the confined game may read
  and never write: the game cannot grant itself the unsafe tier for a later start. A grant you take back is kept (the
  builder writes it); one you give lasts until the game closes, and you are asked again at the next start.
- **A yes is for the copy you said it to.** A mod from a mod source is the source's and its id's; a mod you added by
  hand is its `mod.toml`, its scripts and its `sites.toml` as they were. Another mod installed with the same id, the
  same mod from another source, or a change to those files is asked about again.

A mod with **its own hook sites** (a `sites.toml` in its folder) changes the game's code, like an ExeFS patch:

1. It is off until you accept its warning: turn it on in the Mods tab and read it. You are asked again whenever its sites
   change.
2. Its sites go into the game at the next build: **Restart to apply** in the Mods tab (the builder builds and starts it again, a few minutes). Until then
   the Mods tab says "Waits for a build", and none of the mod loads (a mod with its script and without its hooks is a
   broken mod).
3. If the build cannot find one of its sites in your game version, the Mods tab says "Not available for your game
   version" with the reason, and the mod stays off. A hook is never placed by guess.

An **observe-only** mod is the exception to step 1: its `sites.toml` names only the game's own sites, it asks for
`hooks.observe` and neither `hooks.change` nor `hooks.unsafe` (nor `exefs`), so it can only hear those sites' events and
their arguments, never change the game. It has no code warning and nothing to accept, and is not asked again when it
is updated: you see its low-risk permission when it is installed, as any mod's. Its sites still go into the game at the
next build (step 2). A mod asking for `hooks.change` or `hooks.unsafe` has the warning.

A mod with **ExeFS patches** (`exefs/*.ips`, `*.pchtxt`) or a **code module** (`exefs/subsdk*`) is the same trust
level and follows the same steps: [Using mods](../user/using-mods.md) has them.

## For authors

### The game's memory: `claysong/memory`

```js
import memory from "claysong/memory";
import { MemoryError } from "claysong";

const parts = memory.regions();                 // [{ start, size, kind, writable }]: code, readOnly, data, heap, region
const bytes = new Uint8Array(memory.read(0x85001000, 16));   // a frozen ArrayBuffer copy, 1 to 65,536 bytes
memory.write(0x85001000, new Uint8Array([1, 0, 0, 0]));       // queued: made after this frame's update listeners
```

- **Addresses are guest addresses**, as the game's code and a debugger see them. Every range is checked against the game's
  memory map at the call: it must lie wholly in one part (`regions()`), and never in Claysong's own objects. A range
  outside is refused with `MemoryError` (`reason`: `unmapped` or `system`; `address`: where, in hex), never a crash.
- **A read is a copy made at the call**: a frozen `ArrayBuffer` of your own (read it through a view; changing it changes
  nothing in the game). The game's threads may be writing the same bytes as you read them. A part can have pages with
  no memory behind them at the moment (the game has not used them yet, or gave them back): a read there is refused
  with `MemoryError` (`reason` `unmapped`), and a write there is dropped and logged when it is made.
- **A write is queued and made at the frame's serial point, after the `update` listeners and the flags' writes**, in the
  order of the calls: a later write of a byte wins, and every read within the frame sees the frame's state. It is
  checked at the call and again when it is made: a region the game unmapped since is dropped and logged.
- **Never into the game's code or its read-only data** (`MemoryError`, `reason` `code` or `readOnly`). The game is compiled
  ahead of time: its instructions in memory are not what runs, so writing them would change nothing. To change code, use
  a site of your own (below) or an ExeFS patch.
- At most 64 writes and 256 KB a frame (`LimitError` past them); a write takes a `Uint8Array` or an `ArrayBuffer` of 1 to
  65,536 bytes.

The named API is still the better way where it reaches: `game.flags`, `player.set` and the data rules keep their own rules
and survive game updates; an address belongs to one game build.

### The game's files: `claysong/romfs`

```js
import romfs from "claysong/romfs";

const size = romfs.size("UI/LayoutArchive/Common.Product.110.sarc.zs");   // null when the game is served no such file
const head = romfs.read("UI/LayoutArchive/Common.Product.110.sarc.zs", { offset: 0, length: 64 });
```

The file the game is served for the path: the dump's RomFS with the mods' layers above it, so a file a mod lower in the
list replaces reads as that mod's. Paths are the game's, `/` between folders, with no leading `/`, `.` or `..`. A read
takes at most 4 MiB (`LimitError`); read a larger file in parts. A path with no file is `UnknownNameError` (list
`romfs`). The read is made at the call on the game's main thread: read what you need once, not every frame.

A file read whole, off the game's main thread, is `load`: it settles at a later frame. Most of the game's files are
zstd frames (`.zs`); `zstd: true` gives what one decodes to, with the game's own dictionaries (`Pack/ZsDic.pack.zs`).
A frame that names its dictionary is decoded with that one; some of the game's files leave the name out, and
`dictionary` says which to use then (a map file's is `bcett.byml.zsdic`). At most 64 MiB a file, and 8 loads of a
mod waiting at once.

```js
const map = new Uint8Array(await romfs.load("Banc/WaterTemple/WaterTemple_Static.bcett.byml.zs",
  { zstd: true, dictionary: "bcett.byml.zsdic" }));   // the map's BYML
```

The system mod Heart containers ([game/mods/heart-containers](../../game/mods/heart-containers)) reads the eight
dungeons' map files so, and their placements' flags with `game.flags.placement`.

### Raw game data stays on the PC

`memory.read` and `romfs.read` give raw game data (and `stats.system`, not of the unsafe tier, the names of the PC's
hardware, which are kept on the PC alike). A manifest that holds any of them (in `permissions` or
`optionalPermissions`) together with any `net:` permission, `net.lan`, `session`, `ipc` or `discord.status` is refused
by the game, the launcher and the fake game alike. And nothing of a mod holding raw data reaches a mod granted any of
those (the Discord status holds `ipc`, so a raw-data mod never sets it): its exports' answers,
its events and its registry entries are refused there ([mods together](mods-together.md)). The portal flags a raw-data
mod that exports or emits for its reviewer.

### Your own hook sites: `sites.toml` and `claysong/hooks`

A mod that needs a function the team has not named declares its own sites, in a `sites.toml` beside its `mod.toml`, and
holds `hooks.unsafe`. It is in the one format of every owner's sites, the game's own and the built-in mods' alike,
read by the same reader ([hooks.md](../dev/reference/hooks.md#the-format)): a row a site, with what finds it in any game
build (its signature) and, for each build you know, where it is there (a `builds.<build>` entry). A mod whose rows only
hook the game's own sites by name (`site = "items.pouchAdd"`) is not of the unsafe tier: it needs `hooks.observe` to hear
them and `hooks.change` for a filter that changes them ([hooks.md](../dev/reference/hooks.md#permissions)).

```toml
format = 1

[[site]]
name = "letterStep"
doc = "A text pane's letter animation is about to step (its function's entry)"
at = "entry"
signature_offset = 0x28
signature = "1a2b3c4d 5e6f7a8b"      # (instruction words, made up here: the build looks for them in the player's game)
shape = "event"
thread = "worker"
args = ["x0:ptr:anim"]
builds.01234567 = { fn = "f_80012340" }   # (made up: the function in build 0123456789abcdef...)
```

```js
import { listen, sites } from "claysong/hooks";

listen("letterStep", ({ anim }) => { /* at the next frame, once for each time a text pane stepped */ });
```

**Where it is, in each game version.** Where a `builds` entry names the player's build (its key the build id's first 8
or more hex digits), the site is at that function, and its signature (when it has one) must be there: a mismatch is
the mod's failure, said with the site. In any other build the signature finds it: found exactly once, it is used. Found
nowhere, or several times, and **the whole mod is left out**: "not available for your game version". So one release
works on game versions you never saw, and never hooks a guess. An entry may give the site's arguments in other
registers for that build (`builds.01234567 = { fn = "f_...", args = ["x1:ptr:anim"] }`): the same names and types in
the same order, so your listener never sees a difference. The build checks your table and finds each site in the
player's game: its log says, a line a mod, whether the sites were placed or why not, and the game folder's
`mod_sites.txt` keeps the same with a line a site (the Mods tab shows the reason). `Longshot.exe mod check` reads a
table without a build, with the builder's reader of it, and `Longshot.exe mod sites port` finds your sites in a new
game version and adds each one's entry for it ([tools](tools.md#sites-port)).

**What a table may hold** is what the repository's tables hold: names, offsets and a few instruction words, most with
their operands masked. Never more of the game's code than the signature needs, nor any other bytes of your dump.

**The mods' rules**, on top of the format's (the build refuses a table that breaks one, naming the site):

| Rule | Why |
|---|---|
| No `value`, `kind` or `module`; a build's function only in its entry (`builds.<build> = { fn = ... }`), which holds only `fn`, `offset`, `signature`, `signature_offset`, `guards` and `args` | A mod names no host value, and a function only for the build it is that build's |
| No `engine`, and no `[[value]]` or `[[table]]` | An engine callback (`engine`) and the values and tables the game's rules read are the game's own tables' (the core's and the built-in mods'): your site's listener is your script, and its data rule's value is its own |
| No `point`, `within`, `fingerprint` or `require` | A site is found by its signature or its entry, and its instruction by its `offset` from its function's entry: the anchors and fingerprints of the game's tables are not a mod's yet |
| `at` is `entry`, `return`, `after`, `before`, `branch` or `allow` | `replace` does an instruction's work in C, and `jump` needs the lift's flags kept: the engine's |
| A `worker` site is an `event`, or a `data` rule | On the game's threads nothing can ask your script in order: what a worker site saw is recorded and told at the next frame. It never answers (no `branch`, `allow` or `can_return`). A handler in place on a worker site is [system mods only for now](system-mods.md#system-mods-only-for-now) |
| A `filter` is `serial` | Only on the game's main thread does your listener run there and then |
| A `data` rule is `mul_f32` or `scale_f32` | Its value is the site's own, set by `hooks.setValue`, applied in C on any thread |
| Arguments are named, at most 8; at most 32 sites a mod | They are your listener's fields |
| A row naming one of the game's sites (`site = "..."`) holds only `site`, `name` and `doc` | Its form, thread and arguments are that site's |

**What a listener gets.** The site's named arguments, read from the registers: pointers as numbers, 64-bit integers as
their decimal digits in a string (`BigInt(x)` makes one a `BigInt`; a filter gives one back as such a string, in its
type's range), the rest as numbers and booleans.

- An **event** gets them frozen. A `serial` event runs there and then, inside the game's code, under the callback budget
  (5 ms); a `worker` one is told at the next frame's serial point, after the actors' events (at most 256 visits a frame;
  the rest are counted and dropped).
- A **filter** (serial only) gets a sealed draft: change its fields and they are written back into the registers when it
  returns (a value of the wrong type is a fault, and nothing is written). Its answer, `true` or `false`, is the site's
  for the forms that ask one: `can_return` returns from the function, `branch` takes the branch, `allow` lets it be taken.
- A serial site reached while a script is running (a host call of yours that reached the game's code) is not told: the
  site answers 0 and changes nothing.
- Several listeners a site (at most 8), called in the order they listened; `off()` stops one. A filter's listener gets
  the answer so far as its second argument (`false` when none has answered yet), and returns `true` or `false`, or
  nothing to pass that answer on: the last answer given is the site's. A **data rule** has no listener:
  `hooks.setValue(site, factor)` sets what the game applies from then on (0 is off), and your mod's stop sets it back to 0.

**Several mods at one place.** Where two mods' sites are found at the same point (the same function, form and offset,
one thread, neither a data rule, their arguments' registers read the same way), the build gives them one slot and one
hook: one chain, the mods' listeners in load order, each filter seeing the arguments as the one before it left them and
the answer so far. Sites at one point that differ otherwise are two hooks, as before. The later mod's answer is the
site's, and a mod's answer is used over the game's own. Two mods that both answer in one chain, or a mod whose answer
replaces the game's, are a clash: the log says once whose answer is used, and each mod's Mods tab row names the site and
the other mod, or the game ("Both A and B answer at the site gate: B's answer is used"), as two mods' files' conflicts are
named.

**One of the game's own sites, by name.** A row may name a site of the game's table instead of a signature:

```toml
[[site]]
site = "items.pouchAdd"   # (game/sites/sites.toml names them; their form, thread and arguments are that site's)
name = "pouch"            # (optional: its name in your calls; the game's name when left out)
```

Your listener is then added to that site's own chain, after the engine's and the services' and in the mods' load order,
by the same rules: on a `worker` site what it saw is recorded and told at the next frame; at a `serial` filter it runs
there, and its answer is passed on to the next mod's. The build takes such a row where the player's build has that site
(else the mod is "not available for your game version", as for a signature not found); a data rule of the game's has no
callback to chain, and is refused; so is a site that changes the game's outcome on a worker thread (only the game's own
callback answers there): the row says why, and the mod is "not available for your game version".

`hooks.sites()` says which of your sites this game was built with, why the others were not, which of the game's sites a
row hooks (`engine`), and each one's place in its chain (`place` of `chain`, 1 of 1 when it is alone there).

**The life of such a mod.** Your sites are your mod's code: hashed (the SHA-256 of `sites.toml`; with ExeFS patches as
well, of every code file, below), off until the player accepts the warning, built in by Restart to apply, held back
whole while the game's build of them is not the `sites.toml` as it is now. The build takes a mod's sites only when its
`mod.toml` asks for the tier its rows need (`hooks.unsafe` for a site of its own) and the player accepted it, or with no
acceptance when the mod is observe-only (its `sites.toml` alone, every row one of the game's sites, `hooks.observe` and
no higher hooks tier nor `exefs`: `mods_stamp::observe_only`, the builder's and the game's one rule); it takes every such mod, on or off, so switching it
needs no build (a site nobody listens to costs one byte load). The build reads the same mods as the game (one rule, the
`code-mods` crate): folders in the profile's `mods/`, packages there (`.lsmod`, `.zip`, its `sites.toml` read from the
package itself) and mods installed from a source (read from the mod store). A package's code is its `sites.toml` alone
(its ExeFS patches are never read); its hash is the folder's, so a mod accepted as a folder stays accepted packed (a
folder of the same id wins over its package). The lift's key holds the taken mods' ids, hashes and tables, so a mod accepted, edited or
moved lifts again. The licence: a mod built into the game carries a GPL-compatible one (the spec's 15.4).

A site several mods need is a candidate to become a named hook: open an issue with yours.

### ExeFS patches and code modules

The other unsafe code route is the one emulator mods already use, and it needs no API: **ExeFS patches** (`.ips`,
`.pchtxt`), written into the game's code before the build translates it.

- **An emulator mod's** `exefs/` folder (no `mod.toml`) is read as emulators read it.
- **A manifest mod's** `exefs/` folder is its code under the permission `exefs`: the build applies it only when its
  `mod.toml` asks for `exefs` and the player accepted its warning for the mod's code as it is now. Its hash is then
  over every code file: its `sites.toml` (if any) and its patch files, each as its name from the mod's folder
  (`exefs/<file>`), a 0 byte, its size (8 bytes, little-endian) and its bytes, in the order of the names' bytes, all
  through one SHA-256. Without the permission its `exefs/` is not read. `exefs_patches.txt` lists its files under its id.
- **Switching without a build.** A mod's patches are built in behind a switch, whether it is on or off: the game sets
  its bytes at each start as the mod is then (`exefs_switch.txt` in the game folder). Where they write code, the build
  translates each function they change once for every state of the switches that change it, and the function picks
  its version at its entry from the switches' bytes, so turning such a mod on or off needs only a restart. At most
  eight mods with code are switches (the first in the list: each costs the build its functions once more); a mod
  with a code module, one that writes an import stub, or one sharing a byte with a mod that is no switch is translated
  as the build found it, and switching it needs a build.
- **Two mods writing the same bytes**: the one lower in the list wins each byte. Two patch mods that put their new code
  in the same free space after the game's code cannot both be had: the later wins (placing each mod's new code itself
  is not built).
- **Code modules** (`exefs/subsdk0` .. `subsdk9`, a compiled module beside the patches) are built in with the game
  when their mod is on (a manifest mod's under `exefs` with its code accepted: they are in its code's hash): placed
  after the game's last module (no address of the game moves), relocated and bound as the game's, translated, and
  started after the game's modules. A module is **left out**, with why, when it is not a module the loader reads, is
  larger than 64 MB, or makes or maps code memory at its start-up (exlaunch and the like write branches into the game's
  code then, and translated code has none to write into). Running such a start-up at build time is deferred: the
  module is left out with that reason, in the build's log and on the Mods tab. A replacement `main`, `sdk` or `rtld`
  is never loaded. The mod's page in the Mods tab says for each module, on its Code modules line, "built in", "waits
  for a build" or "left out" (`exefs_modules.txt` in the game folder).

The game presents them as it presents a mod's own sites: the same warning, the same acceptance by hash, the same
"Waits for a build" and Restart to apply ([the loader's contract](../dev/reference/mods.md)). A mod that
needs both a script and code may hold `hooks.unsafe` and `exefs` together: its sites and its patches are one code,
accepted once.

### Testing in the fake game

The fake game has the unsafe tier too (`game/crates/modtool/src/testing_game/`): nothing in it is the game's.

```js
game.memory.map(0x84000000, 256, { kind: "data" });      // a part of memory: code, readOnly, data, heap, region, system
game.memory.poke(0x84000000, [1, 2, 3]);                // what the game writes; peek(address, n) what is there
game.romfs.add("UI/a.txt", "hello");                     // a file the game is served (a .zs one's decoded bytes);
                                                          // romfs.remove(path) takes it away
game.sites.reach("letterStep", { anim: 0x85001000 });    // the game reaches your site: { answer, args } of a serial one
game.sites.notBuilt("letterStep", "not found");          // the build did not take it (before the first frame)
game.sites.define("items.pouchAdd", { thread: "worker", shape: "event", args: ["w3:i32:count"] });   // a game's site by
                                                          // name, where the fake game has no Claysong checkout to read
```

The examples: [memory-viewer](examples/memory-viewer) (a window that shows memory as hex) and
[site-event](examples/site-event) (a mod's own worker event site).

## For contributors

| Part | Where |
|---|---|
| The schema | `game/modapi/schema/memory.toml`, `romfs.toml`, `hooks.toml`; the permissions and `MemoryError` in `api.toml`; the generator's `bytes` parameters and results (a frozen `ArrayBuffer` out, a `Uint8Array` or `ArrayBuffer` in) |
| The services | `api::services::memory` (memory over the host's map, `longshot-game::hosts::Memory`: `host/hos_mem.c`'s `hos_mem_region` and the main module's image; the RomFS over the files the game is served, `longshot-game::hosts::Served` over `content::layers`), `api::services::hooks` (`mod_sites.txt`, the listeners, the handler) |
| The slots the lifted code reads | `game_sites::modsite` (`game/crates/game-sites/src/modsite.rs`): slot `k`'s `hos_site_on_modsite_s<k>`, `hos_site_fn_modsite_s<k>` (its trampoline into `hos_modsite_call`), `hos_modsite_value_<k>` |
| The build | `build-driver`'s `modsites.rs` (which mods' sites are taken: `game_files::code_mods`, their permission, hash and acceptance), `sites::modsites` (the mods' rules, resolve, place each mod whole, `mod_sites.txt`), called by the lift (`lift::whole::mod_sites`, in its key); a manifest mod's `exefs/`: `game_files::code_mods::with_manifest_exefs`; the switches: `game_files::switches`, the functions their code changes lifted for each state (`lift::whole::switches`, `lift::switch`) |
| The Mods tab | `api::loader` (a manifest mod's code, its `sites.toml` and with `exefs` its patch files, hashed (`code_hash`), accepted and held back until the build has it, or held with the build's reason; the "Unsafe" line); the switches set at the start: `api::loader::switch`, `longshot-game`'s `switches.rs` |
| The fake game | `game/crates/modtool/src/testing_game/`: `memory.rs` (`game.memory`), `own_sites.rs` (a mod's own sites) |
| The checks | the crates' own tests (`sites` (`modsites`, `src/tests/modsites.rs`), `lift` (`whole`), `game-files` (`code_mods`, `switches`), `build-driver` (`modsites`), `api::loader`, `api::services::memory`, `api::services::hooks`, `game_sites::modsite`), the examples' tests |

Not built yet: placing a patch's code by Claysong's own pchtxt words (`@cave`, `@label`): a patch names its addresses.
