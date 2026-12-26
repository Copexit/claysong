# Mods

The player page is [using mods](../../user/using-mods.md). This page is the loader's contract: what counts as a mod,
which file wins, and what the loader does not do.

## One mod format

A Claysong mod is a **manifest mod**: a folder with `mod.toml` in a profile's `mods/` (the Mod API's; the
[profile](profiles.md) the game plays). A mod made for emulators, in their layout (bare `romfs/`, `exefs/` and
`cheats/` folders, `local/<name>/`, `contents/<title id>/<name>/`, IPS files in `exefs/`), is converted **once, at
import**, into a manifest mod in `<profile>/mods/`: `Longshot.exe mod import <folder>` (the Mod API's modtool `import`).
Nothing else reads that layout from a profile:

- **The builder** builds in the ExeFS patches of the profile's manifest mods alone (the Mod API's layer gives them to
  the read stage: `build_driver::read::manifest_mods`, `game_files::patches::collect`). A folder in an emulator's layout
  in `<profile>/mods/`, up to four deep, with no `mod.toml` (`game_files::mod_layout::needing_import`) is never read:
  a build or an update of the profile says it with the warning `mod_needs_import`, and so does play at each start
  (an event with `--output json`, a line on stderr, a message that does not wait with `--output user`), naming the
  folders and `Longshot.exe mod import` ([events](build-events.md#codes)).
- **The game's loader** below (`api::loader`) also takes a folder of the emulators' layout (`romfs`, `exefs`, `cheats`)
  for its RomFS files and cheats; such a mod's ExeFS patches are not built in, and the Mods tab says they are not in
  the game.

| Code | What it does |
|---|---|
| [`game/crates/api/src/loader`](../../../game/crates/api/src/loader) | Finds mods (the profile's `mods/`, its source mods, `CLAYSONG_DEV_MODS`) and reads their order and switches from the profile's `profile.json` at `game_init` (`Loader::scan`), with the ExeFS patches' state; `source.rs` says where an entry's files are (a manual mod's folder, the mod store); `trust.rs` reads the profile's `trust.json`; publishes the start's RomFS layers (`Loader::publish_layers`); gives the Mods tab its rows (`tab`) and takes its edits; `list.rs` reads and writes `profile.json`'s `"mods"` |
| [`game/crates/content/src/layers.rs`](../../../game/crates/content/src/layers.rs) | The RomFS layers: which mod's file each RomFS path is served, through `hos_mods_romfs` (`game/crates/longshot-game/src/romfs.rs`) |
| [`host/nn_fs.c`](../../../host/nn_fs.c) | Asks `hos_mods_romfs` for every RomFS open, and lists mod-only entries in a folder (`hos_mods_dir_extras`) |
| [`host/prompts.c`](../../../host/prompts.c) | Merges the button prompts' entries into the last mod's own size table when no merged table is served |
| [`game/mods/cheats`](../../../game/mods/cheats) | The cheats system mod: runs the mods' Atmosphere cheats |
| [`builder/crates/game-files/src/patches.rs`](../../../builder/crates/game-files/src/patches.rs) | Reads the manifest mods' ExeFS patches at build time (build-driver's `clashes.rs` refuses those that would stop a hook site); the image (`builder/crates/image`'s `build`) writes them into `main` before it is relocated and lifted |
| [`builder/crates/game-files/src/mod_layout.rs`](../../../builder/crates/game-files/src/mod_layout.rs) | Finds the mods left in an emulator's layout in a profile's `mods/`, for the `mod_needs_import` warning |
| `game/mods/mods-tab` | The Insert menu's Mods tab, a TypeScript system mod over `claysong/mods-host` (`game/crates/longshot-game/src/mods_host.rs`): the loader's rows, its edits by id |

## What a mod is (the game's loader, the emulators' layout)

For the game's loader, a folder holding a `romfs`, `exefs` or `cheats` folder. Files under `romfs` replace or add to
the game's RomFS; the game still has to understand them. The loader reads no manifest and checks no format or file
type, and no host code runs from a mod.

- **ExeFS patches** (`exefs/*.ips`, IPS32, `exefs/*.pchtxt`) are applied when the game is built, since its code is
  compiled ahead of time, and only a manifest mod's ([one mod format](#one-mod-format)): a mod in this layout has
  them built in once it is imported. The build's read stage reads the patches of the mods that are on (and of mods off,
  behind a switch the game sets at its start: `exefs_switch.txt`, `game_files::switches`; a function a switched mod's
  code changes is translated for each state of its switches, [switching a code mod](builder.md#switching-a-code-mod))
  and writes them into `main` before it relocates it, the lift translates the patched code, and `exefs_patches.txt` in the game folder lists what
  was applied. A file is for the game when its build id (an IPS file's name, a pchtxt's `@nsobid`) is `main`'s. A new
  or changed patch file, or a mod switched on or off, applies at the next build (play's, or `longshot-builder build --profile`); the Mods tab
  and the log say which files wait. A patch changes only the functions it writes, so the next build lifts and compiles
  only their units ([the builder](builder.md#the-lifts-cache)). A write outside `main`'s image or into the dynamic
  linker's tables makes the whole file unsupported; bytes into a relocated word are left out and counted in the file's
  line. Where two files write the same byte, the later one in the list wins.
- **Cheats** (`cheats/<build id>.txt`, the first 8 bytes of the code's build id in hex, any case) are listed on their
  mod's page in the Mods tab and switched there. Data cheats run every presented frame in a VM after Atmosphere's (opcodes 0 to
  A and C0 to C3); `{Master}` cheats are always on. A cheat that writes the game's code is listed as not supported.
  Their switches are the cheats mod's own (its global storage, a key a cheat); a list's older `"cheats"` is not read
  (a key of the file kept as it is).

## Discovery and order

- **Root.** The profile's `mods/` (`LONGSHOT_PROFILE`: [profiles](profiles.md)), the folder that holds its manual
  mods. A run without a profile has no player's mods: the system mods alone, and nothing is written (the log says
  `mods: no profile (LONGSHOT_PROFILE): ...`). `CLAYSONG_DEV_MODS` (mod folders joined by the OS's path separator; set
  by `longshot-builder mod run` (`Longshot.exe mod run` in a version folder) and the game's test mode) adds development mods: loaded beside the
  profile's, on, never written into its list. The game folder's `mods/` is not read by the loader.
- **Depth.** A mod sits one to four levels below the root, e.g. `mods/<name>/romfs` or
  `mods/contents/<title id>/<name>/romfs`. The search does not go below a folder it took as a mod.
- **Off.** A folder whose name starts with `-` or `_` is skipped with everything below it (logged as off); one starting
  with `.` is skipped silently. Prefixes inside a mod's `romfs` mean nothing. The Mods tab switches a mod off too.
- **Order.** The order is the list's: the Mods tab's, the last to supply a path wins. A mod the list does not name
  goes after the named ones, by its path below the root, ignoring case, and is written into the list (a manual mod
  with `"path": "mods/<its folder>"`). With an empty list the order is the paths', so numbering mods (`01-...`,
  `02-...`) at one level still sets it.
- **The list.** The profile's `profile.json` is the only list: its `"mods"`, each entry's switch under `"on"`
  ([profiles](profiles.md#mods)). An entry is a manual mod, `{ "id", "path": "mods/<name>", "on" }`, the folder
  `<profile>/mods/<name>`, or a source mod, `{ "id", "version", "hash", "on" }`, a version the builder installed in
  its mod store, read in place through the store's record (`store_disk.rs`'s `StoreDisk`, at the folder `pin_dir`
  names) when the builder names the store (`CLAYSONG_MOD_STORE`); a pin the store does not hold whole with that hash
  is said and left out. Without the store there are no source mods: one log line (`mods: no mod store
  (CLAYSONG_MOD_STORE): the profile's <n> source mods are left out, their entries kept`). The game writes only what the tab changed, onto the file as it is
  then, written in place; the profile's other keys, keys of an entry it doesn't know and entries of mods that aren't
  there are kept, in their places, and the file is never put aside. Files of 1 MB or more are refused. No `mods.json`
  (nor `claysong_mods.txt`, the list of builds before it) is read, and the builder reads the profile it was given.
- **The trust file.** The profile's `trust.json` is the only one ([the sandbox](sandbox.md#the-trust-file)): the code
  a player accepted and the unsafe tier's grants, each entry counting only for the copy of the mod its `"from"` names
  ([the trust file](sandbox.md#the-trust-file)). A run without a profile has none.
- **Lookup.** Paths are matched with `/` and lower case. Two files in one mod that differ only by case: which wins is
  not defined.
- **Links.** Inside a mod, links to folders (including a linked `romfs`) are not followed; links to files are. Finding
  the mods does not check for links: a mod folder, or a folder above it, that is a symlink is followed.
- **Limits.** At most 32 folder levels inside a `romfs`; a RomFS path is bounded by `HOS_ROMFS_PATH` (1024 bytes,
  `host/romfs.h`), and a mod's file whose host path does not fit `MAX_PATH` is left out, with a log line.
- **Once.** Mods are indexed at start. A mod added or removed, on disk or in `profile.json`, applies at the next start;
  a switch `profile.json` changed while the game runs is applied then ([hot reload](../../modding/dev.md)).

A path no mod supplies falls back to the game's file; a folder cannot replace a file. `HOS_FS_OVERLAY` (a test switch)
is looked at after mods and wins over them. Last, a texture an incomplete dump damages (zeros where its zstd frame
starts) is read as the stand-in the builder would have put there (`game_core::fixes::damaged_files`, `game/crates/game-core`), whether a mod, the
overlay or the game's romfs supplied it.

## Resource size table

The game sets aside a fixed size per file in its `System/Resource/ResourceSizeTable.*.rsizetable.zs`
(`ResourceSizeTable.Product.111.Nin_Ounce_NVN2.rsizetable.zs` in the current version). At a start with mod files,
Claysong serves one table made from the game's own, with the button prompts' font entry raised in it, every enabled mod's
own table merged in (the larger entry wins) and the entry of every file a mod serves raised to what its size needs; a
file the game doesn't have gets an estimate unless a mod's table gives it. Two mods that each grow files load together.
The table is written to `modcache/rsizetable.zs` in the game folder. A mod file whose path is in another case than the
game's takes the game's entry. A mod's table for another game version only raises the entries of its own mod's files.

If the table can't be made, the last enabled mod's own table is served, with `host/prompts.c` merging the button
prompts' entries into it (the larger size of each), keyed by the game's own table name; a table it cannot merge is
served as it is, and the game's own button icons are used.

Without mods, `host/prompts.c` serves the table the game opens as the RomFS's own table of that name with the font's
entry raised, written to `cache/prompts/rsizetable.zs` at the start. No table is made at the build: the RomFS can hold
another version's tables beside the game's (a base dump with an update over it), or be another dump than the one the
build read, and a table that isn't the game's own makes it drop files it needs at the start (a crash reading guest
`0x1030`, #1109). When the RomFS has no table of the name the game opens, or no font entry in it, the game gets its own
table and its own icons. The prompts' copies of the textures and layouts are left out the same way when they are not the
size of the RomFS's files.

`content::texts` (`game/crates/content`) rewords one of the game's texts for PC; a mod with its own copy of that file wins.

## Log lines

`mods: <n> mods from <root>: <n> RomFS entries`, `mods: <mod>: <n> RomFS files (<n> replace the game's, <n> added)`
(with `, ExeFS patches` and `, cheats` when it has them), `mods: <path> <- <file>` (the first 200 files read from mods),
`mods: none in <root>`, `mods: ... is off`, `mods: <mod>: off (the Mods tab)`, `mods: the list (the order and the
switches) is <file>`, `mods: <mod>: ExeFS <file>: <state>`, `mods: resource size table: ...`,
`mods: <path> is a symlink to a folder: left out`.

## The checked example

The files below show the order the mods' files are served in (`content::layers`, through `hos_mods_romfs`). A test
built them and ran the old `game/mods.c` and `host/prompts.c` against them; that C's RomFS part is the Rust now and the
block is no longer read by a test (the layers' own tests are `game/crates/content/src/layers.rs`'s). Its markers are
kept for one that reads it again. The paths are invented; this is test input, not a format Claysong reads. There is no list, so
the order is the paths'.

<!-- romfs-example -->
```json
{
  "mods/01-example/romfs/Example/message.txt": "first mod\n",
  "mods/01-example/romfs/Example/only-first.txt": "kept from the first mod\n",
  "mods/02-override/romfs/Example/message.txt": "second mod\n",
  "mods/_disabled/romfs/Example/off.txt": "not enabled\n",
  "mods/contents/demo-title/00-nested/romfs/Example/nested.txt": "nested mod\n",
  "mods/contents/demo-title/00-nested/romfs/Example/message.txt": "nested mod wins by its full path\n",
  "mods/03-code-only/exefs/ignored.txt": "not a real patch; not loaded\n"
}
```
<!-- /romfs-example -->

| Open | Result |
|---|---|
| `Example/message.txt`, `example\MESSAGE.TXT` | The nested mod's: `contents/...` sorts after `02-override` |
| `Example/only-first.txt` | The first mod's |
| `Example/off.txt`, `ignored.txt`, `Example`, `Example/missing.txt` | No replacement |

The old test also disabled mods one by one, ran with and without a mods folder, and checked that a mods folder
pointed at one mod loaded nothing. On Windows and macOS the file-system part is skipped.

## What the build stamps for the launcher

A build writes the table of its system mods into the game folder's `claysong_version.txt`, as one line
`system_mods=<name>:<sha256>:<flags>,...` (`<flags>`: 1 on, 2 always, 4 required; 8 is reserved, never reused): which
system mods the program embeds, at which version ([system mods](../../modding/system-mods.md)).

## Not part of the contract

No version field, dependencies, catalog or per-mod save folders. Code modules (`exefs/subsdk0` .. `subsdk9`) are
built in after the game's modules when their mod is on (`builder/crates/game-files/src/modules.rs`, listed in
`exefs_modules.txt`); one that makes code memory at its start-up is left out. Removing a mod does
not undo what was saved with it, and an ExeFS patch stays in the game until it is built again.
