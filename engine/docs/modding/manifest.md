# `mod.toml`: the manifest, versions and dependencies

Every Claysong mod that is more than an emulator mod has a manifest at its root: `mod.toml`. It says who the mod is, which version it is, what it needs and what it asks for. Claysong and the launcher read it
**before anything of the mod runs**, and decide from it alone whether the mod can load and in which order. Nothing in it
is executed.

This page is for mod authors. It covers every field, the version and dependency rules, and how Claysong decides what
loads, with worked examples. How to pack a mod into a `.lsmod` file, and every reason an archive can be refused, is in
[packages.md](packages.md).

> **Where this stands.** The reader and the resolver described here are Claysong's own, and the game's loader applies
> them at every start and whenever the mod list changes. The
> launcher applies the same rules with its own resolver ([below](#for-the-launcher-one-set-of-rules-two-implementations)).

- [mod.toml](#modtoml)
- [Three examples](#three-examples)
- [Every field](#every-field)
- [Ids](#ids)
- [Versions](#versions)
- [Dependencies](#dependencies)
- [Permissions](#permissions)
- [When a manifest is refused](#when-a-manifest-is-refused)
- [How the resolver decides](#how-the-resolver-decides)
- [Worked examples](#worked-examples)
- [Why a mod is off: the reason codes](#why-a-mod-is-off-the-reason-codes)
- [For the launcher: one set of rules, two implementations](#for-the-launcher-one-set-of-rules-two-implementations)

## mod.toml

A mod's folder (or its `.lsmod`) holds its manifest in `mod.toml`, the file `Longshot.exe mod init` writes. A
`mod.json` is not read. The rest of a mod's files stay as they are: `profile.json`, translation strings,
`tsconfig.json` and a repository's `claysong-repo.json` are JSON.

Claysong reads a `mod.toml` into a JSON value, then checks that value, so every field on this page is a JSON key and
the same key in the TOML: a JSON object is a TOML table (`[game]`, or inline, `game = { builds = ["*"] }`), a list of objects is an
array of tables (`[[settings]]`). TOML has no `null`, and needs none: a field left out means the same as
`null` (a keybind's default `{ key = "F7" }` is `{"key": "F7", "pad": null}`). A TOML date or time is read as its text,
which no field takes either. A syntax error names the file and its line: `mod.toml:7: expected ...`.

**For your editor**, the first line of a `mod.toml` names the manifest's JSON Schema:

```toml
#:schema https://claysong.upstream.invalid/schemas/mod.schema.json
```

That is the directive [taplo](https://taplo.tamasfe.dev/) reads, and so does Even Better TOML in VS Code, which uses
taplo: it completes the fields and marks what the game would refuse. `mod init` writes the line, and `mod types` adds it
to a `mod.toml` whose first line names no schema.

## Three examples

**A file-only mod** (replacement textures, no code). Three fields are all it needs:

```toml
#:schema https://claysong.upstream.invalid/schemas/mod.schema.json
id = "mooki/hd-grass"
name = "HD Grass"
version = "1.0.0"
license = "CC-BY-4.0"
```

**A script mod** that draws on the HUD and keeps a little data:

```toml
#:schema https://claysong.upstream.invalid/schemas/mod.schema.json
id = "mooki/heart-tracker"
name = "Heart Tracker"
version = "1.2.0"
license = "MIT"
api = "0.1"
runtime = "js"
entry = "main.js"
permissions = ["state.read", "ui.hud", "ui.settings", "storage"]
optionalPermissions = ["net:wss://tracker.example.org"]
requires = ["player.state.life"]
defaultLanguage = "USen"
```

**A mod with dependencies**: it needs a library, works better with a minimap when there is one, cannot run beside an
old HUD mod, and needs Claysong 0.9 or newer:

```toml
#:schema https://claysong.upstream.invalid/schemas/mod.schema.json
id = "ana/item-randomizer"
name = "Item Randomizer"
version = "0.4.1"
license = "GPL-3.0-or-later"
api = "0.1"
runtime = "js"
entry = "src/main.ts"
permissions = ["state.read", "items.read", "items.grant", "ui.hud"]
dependencies = [
  "claysong >= 0.9.0",
  "mooki/item-names >= 2.0.0",
  "? ana/minimap >= 1.1.0",
  "! old/heart-hud",
]
claims = ["items.rewards"]
multiplayer = "all"
saves = "separate"
```

The rest of this page writes fields as JSON keys (`"id"`) and examples in TOML; each is the same key in a
`mod.toml`.

## Every field

A manifest is one TOML document, in UTF-8 (a byte order mark before it is fine). **Fields Claysong
does not know are ignored**, so a tool can keep its own data in the file. Everything else is checked as below.

**For your editor:** a `mod.toml`'s first line, `#:schema https://claysong.upstream.invalid/schemas/mod.schema.json`
([above](#modtoml)) names the manifest's
JSON Schema (draft 2020-12), so an editor completes the fields and marks what the game would refuse. `Longshot.exe mod
init` writes the line, `mod types` adds the line to a manifest without one, and both put a copy beside the types, `types/mod.schema.json`, for an editor with no
network; `Longshot.exe mod schema` prints it ([the tools](tools.md#schema)). The schema is made from the game's own
reader, so it says what this Claysong takes, but a few rules are the reader's alone: a value twice across two lists,
a mod naming itself, a default outside its own setting's bounds, and the reserved owners. `mod check` says those.

| Field | Type | Required | Default | What it is |
|---|---|---|---|---|
| `$schema` | string | no | none | The manifest's JSON Schema, for your editor (above). Claysong ignores it |
| `id` | string | yes | | The mod's id, `owner/name` ([Ids](#ids)) |
| `name` | string | yes | | The name players see: 1 to 128 bytes, no control characters. The Mods tab, its restart question, the permission prompt, your windows' title bars and the mod inspector show it; the id only where two mods have the same name, and beside the name on your mod's page |
| `author` | string | no | none | Who made it, as the Mods tab shows it: 1 to 128 bytes, no control characters |
| `version` | string | yes | | This release's version, `major.minor.patch` ([Versions](#versions)) |
| `license` | string | no | none | The licence, ideally an SPDX id (`MIT`, `GPL-3.0-or-later`). 1 to 128 bytes. The portal requires it |
| `api` | string | with `runtime` or `sites` | none | The Modding API version the mod was written for, `major.minor` (`"0.3"`) |
| `description` | string | no | none | What the mod does, a sentence or two (1 to 1024 bytes, no control characters): the launcher shows it when the mod is selected, and `mod publish` copies it into a repo's index. Claysong's built-in mods each have one |
| `sourceCode` | string | no | none | Where the mod's source can be read: an `https://` web address (its folder in a repository, or its own repository), at most 1024 bytes, no spaces. The launcher links to it beside the licence, and `mod publish` copies it into a repo's index |
| `runtime` | string | no | none: a content-only mod | `"js"` is the only runtime. Leave it out for a mod that runs no code |
| `entry` | string | with `runtime`, unless `content` | | The script that starts the mod, a path inside the mod: a TypeScript module (`"src/main.ts"`, `.tsx`, `.mts`), which the game compiles as it loads it, or a JavaScript one (`"main.js"`) |
| `content` | string | no | none | The mod's content module, a `.ts`, `.tsx`, `.mts`, `.js` or `.mjs` file inside the mod, run once while the game starts to declare what the mod adds ([Content](content.md)). Only with `runtime`, and with `content.add` in `permissions` (or `content.patch`, for a module of [typed patches](content.md#typed-patches) alone). A mod with `content` and no `entry` adds its content and runs no script |
| `game` | object | no | `{"builds": ["*"]}` | `builds`: `["*"]` for every game build (the stable API), or a list of game build ids (8 to 64 lower-case hex digits) for an unsafe mod tied to them. `"*"` cannot be mixed with ids |
| `permissions` | array of strings | no | `[]` | What the mod must be granted to be enabled ([Permissions](#permissions)) |
| `optionalPermissions` | array of strings | no | `[]` | What it may ask for while running. None may also be in `permissions` |
| `dependencies` | array of strings | no | `[]` | Other mods and the Claysong release ([Dependencies](#dependencies)) |
| `requires` | array of strings | no | `[]` | API features the mod cannot run without (`"player.state.life"`, the names `has()` takes: [the reference](reference.md#features)): parts joined by `.`, each a lower-case letter followed by letters, digits and `_` (`maxLife`). A game without one keeps the mod off and says which; `Longshot.exe mod types` turns them into the mod's TypeScript types (`types/claysong-env.d.ts`) |
| `exports` | array of strings | no | `[]` | The names of the entry module's functions other mods may call (`import { f } from "mod:<id>"`, [mods together](mods-together.md)): JavaScript names (letters, digits, `_`, `$`, not starting with a digit), not `default`, at most 256. Only with `runtime` |
| `net` | array of strings | no | `[]` | The servers the mod may reach ([the network](net.md)): `"wss://host[:port]"`, `"https://host[:port]"` (lower case, no path), or `"*"` for any. Each is also the permission `net:<origin>` (`net:*`), required unless `optionalPermissions` lists it. At most 64. Only with `runtime` |
| `reads` | array of strings | no | `[]` | Other mods' settings the mod reads, read only: `"<mod id>:<setting id>"`, at most 32 ([settings](settings.md#another-mods-setting-reads)). Needs the permission `settings.read`, which needs it; the prompt and the Mods tab name each one. Only with `runtime` |
| `ipc` | array of strings | no | `[]` | (Claysong's own system mods only, for now) the local endpoints the mod may connect to ([local IPC](ipc.md)): 1 to 32 patterns, `"unix:<path>"` or `"pipe:<name>"`, with `{a-b}` ranges and `$XDG_RUNTIME_DIR`, `$TMPDIR`, `$HOME`. Needs the permission `ipc`, which needs it. A player's mod naming either is refused. Only with `runtime` |
| `claims` | array of strings | no | `[]` | Things only one mod may own at a time (`"camera"`, `"input.pad"`, `"items.rewards"`, `"items.prices"`): lower case letters, digits and `_ . : / -`, up to 128 bytes. Two enabled mods with one claim are both kept off. At run time the call that needs a claim takes it (`camera.override`, an exclusive `input.pad.intercept`, the first `rules.rewards.add`, the first `rules.prices.add`): one the mod did not declare is taken while no other running mod holds or declares it, else `ClaimError` names the holder ([Camera](camera.md), [Input](input.md), [Rules](rules.md#rewards)) |
| `multiplayer` | string | no | `"local"` | Who in a room needs the mod: `"local"` (each player's choice), `"all"` (everyone, the same version), `"host"` (only the host). A mod with `state.write`, `items.grant`, `content.add`, `actors.spawn` or `actors.remove`, in either permission list, cannot be `"local"` |
| `saves` | string | no | `"shared"` | `"shared"` or `"separate"`: whether the mod's saves are the game's own slots or a set of their own |
| `settings` | array of objects | no | `[]` | Declared settings, at most 64: each an object with an `id`, a `type` (`toggle`, `choice`, `slider`, `number`, `text`, `keybind`, `color`), a `label` and its type's fields, checked as [the settings guide](settings.md#declaring-them) says. One that breaks a rule refuses the manifest, naming the setting |
| `saveFlags` | array of objects | no | `[]` | The mod's own save flags, at most 256: each an `id` (1 to 64 of letters, digits, `.`, `_`, `-`), a `kind` (`switch` or `counter`), and for a counter `min` and `max` (whole numbers of 32 bits; 0 and 2147483647 when not given); `default` within them. Needs `storage`. Kept with the save slot in `storage.save` and read with `save.flags` ([storage.md](storage.md#save-flags)). One that breaks a rule refuses the manifest (field `saveFlags`) |
| `defaultLanguage` | string | no | none | Which of the mod's languages fills in the others, a code like `"USen"` (two capitals, two lower-case letters) |
| `gameLanguages` | array of objects | no | `[]` | Game languages the mod adds, at most 8: each an `id` (a language code none of the game's 16 is, `"sv"`, `"en-US-x-retold"`), a `name` (the Game language row's, 1 to 64 bytes) and a `base` (the game's language it is played in, `"en-US"`). Its texts are the mod's `languages/<id>/` ([game languages](i18n.md#game-languages)). Needs no permission and no `runtime` |
| `snapshot` | object | no | none | The values the mod's rules and handlers read at a hit, by name and type: `"speed": "f32"`, one of `f32`, `i32`, `u32`, `bool`, or a table of 1 to 64 of one (`"heights": "f32[8]"`); at most 64 names and 256 values in all. Names are a lower-case letter then letters and digits. The script publishes them whole with `claysong/hooks`' `publish` ([hooks.md](../dev/reference/hooks.md#the-published-snapshot)) |
| `sites` | array | no | none | Kept for the spec's inline form of a mod's own sites; not read yet. A mod's own hook sites are its `sites.toml` beside the manifest, with the permission `hooks.unsafe` ([Unsafe mods](unsafe.md)) |
| `replaces` | string or array of strings | no | none | Ids this mod used to have (after a rename or a transfer), so settings and saves carry over. Not its own id |

Every list (`permissions`, `optionalPermissions`, `requires`, `claims`, `replaces`, `game.builds`) is refused if it holds
the same string twice. `entry` (and `content`) is a relative path with `/` between folders: no leading `/`, no `\`, no `:`, no empty,
`.` or `..` part, no control characters.

## Ids

An id is `owner/name`: `mooki/heart-tracker`. The owner is your account on the mod portal; a fork is `you/minimap`.
A mod you never publish can use any owner, by convention `local/`.

- Each half is 1 to 64 characters of `a-z`, `0-9`, `.`, `_` and `-`.
- Each half starts and ends with a letter or a digit, and no two of `.` `_` `-` stand together.
- Lower case only: `Mooki/HUD` is refused, so two mods can never differ only by case.
- `claysong/...` is reserved for Claysong's own content and is refused in a mod.
- `system/...` is reserved for the [system mods](system-mods.md) that ship with Claysong, and is refused in a mod the
  player installs, wherever it is put.

| Id | |
|---|---|
| `mooki/heart-tracker` | fine |
| `mooki.dev/hd_grass-2` | fine |
| `heart-tracker` | refused: no owner |
| `Mooki/heart-tracker` | refused: capitals |
| `a/-b`, `a/b..c`, `a/b/c` | refused |
| `claysong/hud` | refused: reserved |
| `system/mod-inspector` | refused: reserved (Claysong's own [system mods](system-mods.md)) |

**Where the folder goes.** A mod from the portal is a source mod: the builder keeps it in its mod store, and the
profile's list (`profile.json`) names it by its id, version and hash (`{"id", "version", "hash", "on"}`); the game reads
its files through the mod store, and no folder of it is in the profile. A mod you add by hand (a manual mod) is a
folder or package in the profile's `mods/`, one name deep (`mods/heart-tracker/`), and the list names it by its path
(`"path": "mods/heart-tracker"`). The scan of a profile's `mods/` still accepts the id's own path: a folder with a
manifest inside another folder of it must sit at `<owner>/<name>` of its id (`mods/mooki/heart-tracker/` for `mooki/heart-tracker`; deeper is fine as long as
it ends so); one that does not is refused, with the reason in the log and its Mods tab row (`its folder mods/... is
not where its id ... goes`), and nothing of it is served. A folder directly in `mods/` (`mods/heart-tracker/`) may hold
any id: that is how a mod you are making, or one you unpacked by hand, sits. A folder or file **without** a manifest
(an emulator mod) has no owner and is named `local/` and its path under the profile's `mods/`.

## Versions

A mod's `version` is exactly three whole numbers, `major.minor.patch`, each from 0 to 65535, with no leading zeros:
`1.2.0`, `0.10.3`. Not `1.2`, `01.2.0` or `1.2.0-beta`: there are no pre-release tags; a test build is a lower number
or a separate id.

Versions compare number by number: `1.10.0` is newer than `1.9.0`, and `2.0.0` is newer than `1.99.99`.

In a dependency the version may be shortened, and the missing parts are 0: `>= 2` means `>= 2.0.0`, `< 1.5` means
`< 1.5.0`.

**The API version** (`api`) is `major.minor`. Which API versions a Claysong runs:

- While the API is **0.x**, any minor may break things, so a mod runs only on **the same minor**: a mod for `0.3` runs
  on Claysong's API 0.3, not on 0.2 or 0.4.
- From **1.0**, minors only add: a mod runs on the **same major and the same or a newer minor**. A mod for `1.3` runs
  on 1.3 and 1.9, not on 1.2 or 2.0.
- A mod without `api` (content only) runs on every API version.

The resolver decides this from the manifest, before any of the mod's code is read: a mod for another API version is
off with the reason `api`, never a script whose `import { ... } from "claysong/game"` fails to hero because an export
changed.

## Dependencies

Each entry of `dependencies` is one string, in Factorio's notation:

```
[prefix] <id> [<operator> <version>]
```

| Prefix | Meaning |
|---|---|
| (none) | **Required.** The mod loads after it, and does not load without it |
| `?` | **Optional.** When it loads, the mod loads after it, and it must be at a version the mod takes. When it is not there or off, the mod loads anyway |
| `(?)` | **Hidden optional.** The same as `?`; the launcher does not show it to players |
| `!` | **Incompatible.** When that mod loads, this one does not. Takes no version |
| `~` | **Required, without ordering.** Needed like a plain dependency, but it does not decide which of the two loads first. Use it to break a cycle between two mods that need each other |

Operators: `<`, `<=`, `=`, `>=`, `>`. Without an operator any version will do. Spaces around the prefix and the
operator are optional: `? ana/minimap >= 1.1.0` and `?ana/minimap>=1.1` are the same.

`claysong` (without an owner) names the Claysong release: `claysong >= 0.9.0`. It takes no prefix.

Refused, with the field `dependencies`: an id that is not `owner/name`; the mod's own id; the same id twice;
a version on `!`; a prefix on `claysong`; `==` or any other operator; an operator without a version; a version of four
parts.

**Load order** is dependencies first; mods that do not depend on each other keep **the order of your mod list**
(the profile's `profile.json`, the list the launcher and the game's Mods tab show). A mod lower in that list wins a file two mods both
replace.

## Permissions

Permission names are the API's, each with what the player is told in the permission prompt and its risk ([the
permission table](permissions.md)); the game's manifest reader takes those and no other:

| Permission | |
|---|---|
| `state.read`, `actors.read`, `items.read`, `input.read`, `content.read` | read what happens in the game |
| `ui.hud`, `ui.window`, `ui.settings`, `gfx.world`, `gfx.textures`, `audio`, `storage`, `content.patch` | draw, play sounds, keep its own data, change game data in checked ways |
| `discord.status` | put its own lines in your Discord status, which your friends see (through Claysong's Discord status, [system mods](system-mods.md#other-mods-and-the-discord-status)) |
| `state.write`, `actors.write`, `actors.spawn`, `actors.remove`, `items.grant`, `input.write`, `camera.write`, `gfx.shader`, `content.add` | change the game |
| `net:<scheme>://<host>[:<port>]` | talk to one server. Written for each origin of `net` (or listed here directly, which declares it too). Scheme `wss` or `https` only: `ws:` and `http:` are refused. A lower-case host; no path |
| `romfs.read`, `save.flags` | read the game's files / change the save's format |
| `net:*`, `net.lan` | any server / your home network |
| `memory.read`, `memory.write`, `hooks.unsafe`, `exefs` | full access to the running game: **unsafe** |
| `mods.inspect`, `mods.control`, `ipc` | [system mods only](system-mods.md#system-only-permissions): a manifest may name them, and the loader keeps every other mod that does off |

An unknown permission refuses the manifest (`ui.windows` too: the `ui.` ones are the three above): a mod never silently
runs without something it asked for, and never asks for one the player is not told of. `exefs` lets the build apply the mod's own `exefs/`
patches (below) (`content.patch` is
[`patch`](content.md#typed-patches)'s; `save.flags` is a content module's [saved flags](content.md#saved-flags)').

Raw data stays on the PC (spec 12.5): `romfs.read`, `memory.read` (the game's own) or `stats.system` (the names of the
PC's hardware, which identify it) cannot be held, in either list, together with a way
off the PC (`net`'s origins, `net:...`, `net.lan`, `session`, `ipc`, `discord.status`); such a manifest is refused (field `permissions`). All the
origins together (`net` and the `net:` permissions of both lists) are at most 64.

`gfx.textures` with a `textures/` folder makes the mod a texture pack: [textures.md](textures.md) says how its images are
named and used. With a `recipe.json` beside the manifest it sizes some of the game's render targets
([recipes](textures.md#recipes)), with or without a `textures/` folder. `gfx.shader` is a script mod's screen effects
([gfx.md](gfx.md)).

**A folder with a manifest brings no code by the emulator path.** Its `cheats/` are not run, and its `exefs/` patches are
its own code, the unsafe tier's: the build applies them only when its manifest asks for `exefs` and the player
accepted its warning for its code as it is now ([Unsafe mods](unsafe.md#exefs-patches-and-code-modules)), as it builds
in its own hook sites (`sites.toml` and `hooks.unsafe`). Without `exefs` its `exefs/` is not read. Its `romfs/` is served
as an emulator mod's when the mod loads. A folder whose manifest cannot be read is not loaded, but if it has a
`romfs/` folder that folder is still served, as an emulator mod's would be. An emulator mod that should keep its patches must not carry a manifest.

## When a manifest is refused

A refused manifest keeps the mod off, and the reason names the field: `<field>: <what is wrong>`, for example

```
version: "1.2" is not major.minor.patch
dependencies: "! old/heart-hud >= 1.0.0": an incompatible mod takes no version
multiplayer: a mod with items.grant cannot be "local" (say "all" or "host")
permissions: "teleport" is not a permission
```

When the file is not valid JSON, the reason gives the place: `the key "name" twice in one object at line 4, column 9`.
The JSON rules are strict, so that every reader of your file sees the same thing:

- standard JSON only: no comments, no trailing commas, no single quotes;
- **no key twice** in one object (readers disagree on which one counts, so neither is taken);
- UTF-8, with escapes that make whole characters (no lone `\ud800`) and no `\u0000`;
- at most 1 MiB, nested at most 64 deep, and at most 4096 values in one object or array.

`game/crates/api/vectors/manifest.json` in Claysong's source lists more than sixty manifests and what is said of each.

## How the resolver decides

Before the game starts (and in the launcher, before it downloads anything), the resolver takes:

- **the installed mods**: every manifest found in the `mods` folder, possibly several versions of one mod;
- **the mod list**, the profile's `profile.json`: which mods are on, in which order, and optionally a pinned version for each;
- **this Claysong**: its release, its API version, the game's build id and the API features it has.

It answers with the mods that load, in load order, and every enabled mod that does not, with a
[reason code](#why-a-mod-is-off-the-reason-codes) and the mod, feature, build or claim the reason is about.

Each step decides for every mod at once, against the set of mods as it was when the step began. So the answer never
depends on the order the resolver happens to look at mods in, and the launcher's resolver gives the same answer.

1. **Pick each enabled mod's version.** Only the first entry of an id in the list counts. A pinned version
   (`"version": "1.0.0"` in the list) must be installed exactly (`version-not-installed`); otherwise the newest installed
   version is taken. No installed version at all: `not-installed`. A mod that is installed but off in the list, or
   not in the list, never loads and is not reported.
2. **Check each mod against this Claysong, alone.** `api` not runnable here (see [Versions](#versions)): `api`.
   A `claysong` dependency this release does not meet: `claysong`. `game.builds` without this game's build:
   `game-build`. A `requires` feature this game lacks: `feature`.
3. **Dependencies, in rounds.** In each round, every loading mod is checked against the mods loading at the start of
   the round, and all that fail go off together; rounds repeat until one takes no mod off. A mod fails when:
   - a required (or `~`) dependency is not installed: `dependency-missing`;
   - it is installed but off or not in the list: `dependency-disabled`;
   - it is on but does not load itself: `dependency-failed`;
   - it loads at a version the dependency does not take: `dependency-version`;
   - an optional (`?`, `(?)`) dependency loads at a version it does not take: `dependency-version`. (An optional one
     that is missing or off is fine.)
4. **Conflicts, once.** Among the mods still loading, all at once: a mod with `! other` where `other` loads goes off
   (`incompatible`; only the mod that declares it, or both when each names the other). Every mod sharing a claim with
   another loading mod goes off (`claim`; all of them, since there is no rule for which should win). Then step 3
   again, for what depended on them. **A mod that goes off for a conflict stays off**, even when the mod it conflicted
   with then goes off too (because something it needs went off for its own conflict): the resolver does not go back to
   try the other one. Turn one of the two off in your list.
5. **Cycles.** Ordering dependencies are the required, `?` and `(?)` ones between loading mods (not `~`, not `!`). Every
   mod in a cycle of them goes off (`cycle`, naming the next mod of the cycle it depends on), then step 3 again; until
   there is no cycle. **Optional dependencies order too**, so two mods that each name the other with `?` form a cycle
   and both go off, even though neither needs the other: one of them writes `~` (if it needs the other) or drops the
   dependency.
6. **Order.** Repeatedly, the first mod in the list whose ordering dependencies have all been placed is placed next.

## Worked examples

All of these are cases in `game/crates/api/vectors/resolve.json`. Versions are `1.0.0` unless written.

**Dependencies first, then the list.** Installed: `a/lib 2.0.0`, `a/hud` (needs `a/lib >= 2.0.0`), `b/other`. List:
`a/hud`, `b/other`, `a/lib`, all on. Load order: `b/other`, `a/lib`, `a/hud`. `a/hud` is first in the list but has to wait
for `a/lib`; `b/other` goes first because nothing holds it back and it comes before `a/lib` in the list.

**A dependency that is off.** Installed: `a/lib 2.0.0`, `a/hud`. List: `a/lib` off, `a/hud` on. `a/hud` is off:
`dependency-disabled`, `a/lib`. The resolver does not turn `a/lib` on for you; the launcher offers to.

**The wrong version.** Installed `a/lib 1.5.0`; `a/hud` needs `a/lib >= 2.0.0`. `a/lib` loads; `a/hud` is off,
`dependency-version`, `a/lib`. The same happens when the list pins `a/lib` to `1.0.0` while `2.0.0` is installed too:
a pin is respected, and what does not fit it is off.

**A chain.** `c/top` needs `a/hud`, which needs `a/lib`, which is not installed. Round 1: `a/hud` is off,
`dependency-missing`, `a/lib`. Round 2: `c/top` is off, `dependency-failed`, `a/hud`.

**Optional.** `x/opt` has `? a/lib >= 2.0.0`. With no `a/lib`, or with `a/lib` off, `x/opt` loads. With `a/lib 2.0.0`
on, `x/opt` loads after it. With `a/lib 1.0.0` on, `x/opt` is off, `dependency-version`, `a/lib`: an optional
dependency that is there has to be one the mod can work with.

**Incompatible.** `x/a` has `! x/b`. Both on: `x/a` is off, `incompatible`, `x/b`; `x/b` loads. If `x/b` is off, or off
for its own reason (a missing dependency), `x/a` loads: only mods that would really load conflict.

**Claims.** `x/a` and `x/b` both claim `camera`: both are off, `claim`, each naming the other. Turn one off.

**A cycle.** `x/a` needs `x/b` and `x/b` needs `x/a`: both are off, `cycle`, and a `x/c` that needs `x/a` is off with
`dependency-failed`. If they really need each other, one of them writes `~ x/a` instead: then both load, `x/b` first
(`x/a` needs it in order; `x/b`'s `~` does not order).

**Optional cycles.** `x/a` has `? x/b` and `x/b` has `? x/a`: both are off, `cycle`, though neither needs the other.
An optional dependency still says "after it", and two mods cannot each load after the other.

**A conflict is not undone.** `x/a` has `! x/b`, `x/b` has `! x/c`, all three on. Both conflicts are judged at once:
`x/a` is off (`incompatible`, `x/b`) and `x/b` is off (`incompatible`, `x/c`); only `x/c` loads. `x/a` is not brought
back although `x/b` ended up off. Likewise a mod that needs a mod off for a conflict is off, `dependency-failed`.

**API versions.** On Claysong's API 0.3: mods for `0.2` and `0.4` are off (`api`), mods for `0.3` and content-only mods
load. On API 1.3: `1.1` and `1.3` load; `1.4`, `0.9` and `2.0` are off.

**Pinned versions.** Installed `a/lib 1.0.0`, `1.2.0`, `1.10.0`. Not pinned: `1.10.0` loads (versions compare as
numbers). Pinned to `1.0.0`: `1.0.0` loads. Pinned to `3.0.0`: off, `version-not-installed`.

## Why a mod is off: the reason codes

| Code | Means | Names |
|---|---|---|
| `not-installed` | No mod with this id is installed | |
| `version-not-installed` | The list pins a version that is not installed | |
| `api` | Written for an API version this Claysong does not run | |
| `claysong` | Needs another Claysong release (`claysong >= ...`) | `claysong` |
| `game-build` | `game.builds` does not include this game's build | the build |
| `feature` | `requires` an API feature this game lacks | the feature |
| `dependency-missing` | A required mod is not installed | that mod |
| `dependency-disabled` | A required mod is installed and off, or not in the list | that mod |
| `dependency-failed` | A required mod is on and does not load itself | that mod |
| `dependency-version` | A required or optional mod loads at a version this mod does not take | that mod |
| `incompatible` | It names a loading mod incompatible (`!`) | that mod |
| `claim` | Another loading mod claims something it claims | that mod |
| `cycle` | Its dependencies order it after itself | the next mod in the cycle |

## For the launcher: one set of rules, two implementations

The launcher (C#) resolves too, to decide what to download. It does **not** call Claysong's C code; it implements the
steps above itself, and both implementations must pass the same files:

- `game/crates/api/vectors/manifest.json`: manifests, each valid or refused at a named field;
- `game/crates/api/vectors/resolve.json`: installed mods, a list and a Claysong, with the load order and every reason.

Why shared vectors and not one shared library: the launcher ships no native library of its own (its only native calls
are the operating system's), and one would mean building and signing a C library for each platform it runs on, in a
pipeline with no C compiler. The resolver is a few hundred lines over small data, with no system calls, so writing it
twice is cheap, and the vectors pin every rule both must agree on: the steps, the reason codes and the order. The
launcher also does more than the game (it picks versions to fetch from the portal), so its resolver is a superset run
over the same steps. The archive reader is the opposite case: it guards the file system, so it is meant to be one
implementation, the game's (`content::archive`, in Rust), shared with the launcher ([packages.md](packages.md) says
where that stands).

A change to a rule is a change to this page, to the vectors, and to both implementations, together.
