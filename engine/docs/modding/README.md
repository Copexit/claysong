# Making mods for Claysong

> **Script mods are a preview (API 0.x): the game loads and runs them, but few have been played with yet.** File mods
> work today. While the API is 0.x, a new minor version may change anything in these pages.

Players install mods as [using mods](../user/using-mods.md) says. These pages are for making them.

## What kind of mod

| Kind | What it is | Start here |
|---|---|---|
| **File mod** | A folder whose `romfs` replaces or adds the game's files (textures, models, texts, sounds), as mods for emulators are made; no code, no build | [The file mod contract](../dev/reference/mods.md), [typed patches](files.md) (changing one row or text of a game file instead of replacing it) |
| **Texture pack** | PNG images named for the game's textures, swapped in by the renderer at any resolution | [Texture packs](textures.md) |
| **Script mod** | TypeScript (or plain JavaScript) that reads the game and reacts to it, through the `claysong` API and with the player's permission: HUDs, trackers, timers, new rules, a photo mode | [Your first mod](getting-started.md), then [using the API](api-guide.md) |
| **Content mod** | A script that adds to the game while it starts: items, actors, models, placements, texts | [Content](content.md) |
| **Unsafe mods** | The game's memory by address, its files, and hooks at places of the mod's own | [Unsafe mods](unsafe.md) |

Most mods are script mods, often with some files of their own.

## Where to start

1. **[Your first mod](getting-started.md)**: a tutorial, from `Longshot.exe mod init` to a mod ready to share:
   `mod.toml`, a script, the game's reload, tests, a HUD, a setting, a check and sharing it. It needs only the
   launcher's builder and a game it built: the builder's `Longshot.exe mod` commands make, check, test, run and publish
   a mod ([the tools](tools.md)). No Node, no checkout, no build step: the game compiles a mod's TypeScript itself. TypeScript 7 (tsgo), the type
   checker, is optional.
2. **[Using the Claysong API](api-guide.md)**: the modules, and the ideas they share: events, handles, features,
   filters, data rules, claims, the frame's order, budgets, permissions, multiplayer.
3. **[The example mods](examples.md)**: forty-eight small mods, nearly all with their tests, from
   [`first-mod`](examples/first-mod) (the tutorial's) and [`heart-log`](examples/heart-log) to a
   library and a mod that calls it, a WebSocket client, a worker, a chest randomizer, a photo mode, a new enemy, a skin,
   and test mods that break every rule.

With a coding agent: [making mods with a coding agent](agents.md). The builder's `Longshot.exe mod` commands make a
mod, check and type-check it, run its tests over the fake game, play the game with it linked in, and publish it.

## Guides

How to do one thing, each starting with an example:

- [Mods' UI](ui.md): components in TSX over primitives the game lays out and draws, interned styles with states and
  theme tokens, the kit, the HUD, windows, the settings page, labels over the world, slots, virtualised lists.
- [Settings](settings.md): declared in `mod.toml`, drawn by the game in the Mods tab, read with `claysong/settings`.
- [Translations](i18n.md): a mod's texts in the player's language, `strings/<lang>.json` and `claysong/i18n`.
- [Storage](storage.md): a mod's own data in three scopes (with the mod, with the mod list, with the save slot).
- [Input](input.md): actions the player binds, the controller, a filter on what the game reads, rumble, the mouse.
- [Camera](camera.md): the view each frame, an override, and the pause and HUD a photo mode asks for.
- [Actors](actors.md): the game's live actors, their handles and events, and changing them.
- [Behaviour](behaviour.md): scripted components (a behaviour of your own for a type of actor) and behaviour trees.
- [Items](items.md): checks, items reaching the inventory, and giving items.
- [Rules](rules.md): data rules for damage, an actor's life and rewards, applied by the game on its own threads.
- [Writes](writes.md): changing the game's flags and Hero's values, and what a write means for a save.
- [The game's moments](game-events.md): maps loading, saves, flags changing, the pause.
- [Content](content.md): adding items, actors (and their components), models, placements, texts and flags.
- [Assets](assets.md): skins (PNG images on a copied actor's model), models of your own and animations (glTF, through
  `Longshot.exe mod anim`).
- [Audio](audio.md): the mod's own sounds, played as they are or placed in the world.
- [A mod's own files](data-files.md): JSON modules (`import t from "./t.json" with { type: "json" }`) and
  `claysong/files`, its data read as text, bytes or JSON.
- [World drawing](world.md): lines, boxes, rings and billboards inside the 3D scene.
- [The navmesh](nav.md): the closest point a character could stand, from the game's own navmesh.
- [Screen effects](gfx.md): a GLSL shader over the picture.
- [Mods working together](mods-together.md): libraries, events between mods, registries and claims.
- [The network](net.md) and [workers](workers.md).
- [Local IPC](ipc.md): another program's Unix socket or Windows named pipe, ones the manifest declares (system mods
  only for now).
- [When the player turns your mod off](scripting.md#when-the-player-turns-your-mod-off): what runs, and what is kept.

## The tools and the details

- [The author's guide](scripting.md): the TypeScript setup (no build: the game compiles `src/`), the fake game, the dev loop, the API's
  conventions, permissions and the prompt, phases and threads, errors, and the limits.
- [Hot reload and dev mode](dev.md): reloads while the game runs, `dev.keep`, dev mode (`Longshot.exe mod run`), source
  maps, timers.
- [Testing your mod](testing.md): one test file for the fake game and the real game, the setup API (saves, teleports,
  presses, replays, waits), and the game's test mode (`--mod-tests`).
- [The tools](tools.md): every `Longshot.exe mod` command (`init`, `types`, `check`, `format`, `test`, `run`, `vendor`,
  `pack`, `anim`, `publish`, `data`: your own game's names, and the sources and store commands), and what the builder's
  tools do not do yet.
- [Publishing](publishing.md): releasing a mod with `mod publish`, repos and sources, how a player trusts them, and
  [setting up your own repository](publishing.md#set-up-your-own-repository) step by step.
- [The manifest](manifest.md): every field of `mod.toml`, versions, dependencies, and why a mod is off.
- [Packages](packages.md): `.lsmod` files, and every rule the archive reader checks.
- [System mods](system-mods.md): the mods that ship with Claysong, the mod inspector (F8), the Discord status (wholly a
  mod, over `claysong/ipc`) and the settings that were the engine's.

## Reference

- [The reference](reference.md): every module, function, event and type, generated from the API's schema.
- [Permissions](permissions.md): what each permission tells the player, and what needs it. Generated too.
- The API as TypeScript declarations, for your editor: `Longshot.exe mod types` writes them into a mod's `types/`
  (made from the API's schema when Claysong is built: [api-schema.md](api-schema.md)).

## Not built yet

- **The mod portal** (milestone M12 of the [plan](https://git.upstream.invalid/ClaysongDev/Claysong/wiki/Modding-API-Plan)):
  not built yet. A mod is published today with `Longshot.exe mod publish` into a repo, and players add repos and mods
  as sources ([publishing](publishing.md)).
- **Published packages**: there are no npm packages. `Longshot.exe mod init` is the project template, and `mod types`
  writes the API's types into the mod.
- **Co-op** ([#68](https://git.upstream.invalid/ClaysongDev/Claysong/pulls/68)), and with it the API for game modes in a
  room.

## For people working on Claysong

[The API schema](api-schema.md) explains how the API is defined, what is generated from it, and where the next
namespaces go. The mods' UI's wire format, threads and renderer contract are
[game/DESIGN.md](../../game/DESIGN.md)'s "The mods' UI in Rust".
[The hook sites](../dev/reference/hooks.md) are how the engine (and an unsafe mod) hooks a place in the game's code. The
design is the wiki's [Modding API Spec](https://git.upstream.invalid/ClaysongDev/Claysong/wiki/Modding-API-Spec), and the
order of work its [Plan](https://git.upstream.invalid/ClaysongDev/Claysong/wiki/Modding-API-Plan).
