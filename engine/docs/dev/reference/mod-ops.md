# The mod operations

Everything that manages mods (sources, browsing, the store, installs, a profile's mods, trust) is in the builder, in
the crate [`modtool`](../../../game/crates/modtool), so the game, the launcher and a person at a terminal all use one
implementation. This page is the contract between them: every operation, its arguments, its result and its errors.

> Status: a draft. The ops are being built in the `modtool` crate; names and shapes here are the agreed ones, details
> may still move until the pull request lands. Each change to this page goes with the code that makes it true.

## Three front ends, one dispatcher

| Front end | Transport | Who it is |
|---|---|---|
| The game | The builder's channel: an inherited pipe named in `CLAYSONG_BUILDER_CHANNEL` | Untrusted ([the game's limits](#what-the-game-may-not-do)) |
| The launcher | `Longshot.exe mod serve`: the same JSON lines over stdin and stdout, one long-lived process | The player's |
| A person, a script | `Longshot.exe mod <command> ... [--output json]`: one operation per run | The player's |

All three reach the same dispatcher (`modtool::modhook::perform`). A command line is parsed into the same operation;
with `--output json` it prints one document, `{"ok": true, "command": ..., "result": ..., "notes": [...]}` or
`{"ok": false, "command": ..., "error": {"code": ..., "text": ...}, "notes": [...]}`, whose `result` is the
operation's result below.

## The protocol (the channel and `mod serve`)

JSON lines, UTF-8, one object per line:

- a request: `{"id": N, "op": "<name>", "args": {...}}`;
- its answer: `{"id": N, "ok": true, "result": ...}` or `{"id": N, "ok": false, "code": "<code>", "text": "..."}`;
- events, while a request runs or when something changed: `{"event": "<name>", ...}`.

The channel starts with `{"op": "hello", "v": 1}`. A line over 1 MiB closes the transport; past the pending requests'
cap the answer is `busy`. An op nobody knows is `unknown_op`; arguments an op does not take are `bad_args`.

The builder (#2286) answers `hello`, `profile`, `restart` (`args.build`: [build.md](build.md#building-again-for-the-game)), `cancel` and what it does for the confined game (`open`, `trust`, `perf_send`, `save_download`, `bug_report`, `mods_watch`, `net_channel`, `reconnect`, `settings_write`, `message_box`, `clip_cursor`: [sandbox.md](sandbox.md#what-the-builder-does-for-the-game)) itself, and holds the profile's edit
lock (`<profile>/.claysong-edit.lock`): every write below is made under it.

### Events

| Event | Fields | When |
|---|---|---|
| `progress` | `id`, `text`, `done`, `total` (0: not known) | A long request's steps and downloads |
| `done` | `id` | A request finished; its answer follows |
| `profile_changed` | `code_changed` (bool) | The profile's mods changed (installed, removed, switched, trusted). With `code_changed`, the game offers Restart to apply |

## The operations

Arguments in *italics* are optional. "Game" says whether the game may send the op over its channel.

### Sources

| Op | Args | Result | Game |
|---|---|---|---|
| `sources` | *`refresh`* (bool) | `[{url, kind, name, key, mods, fetched, error}]`: each configured source in the player's order; `kind` `"repo"` or `"mod"`; `key` the repo's Ed25519 key (base64) or null; `fetched` the last fetch's time (RFC 3339) | yes |
| `source_add` | `url`, *`path`*, *`accept_key`*, *`yes`* (bool) | `{url, kind, name, key, mods}`: what was found. Without `yes`, nothing is added (the person confirms the kind, then sends it again with `yes`) | no |
| `source_remove` | `url` | `{}` | no |
| `source_order` | `urls` (every source once) | the new `sources` list | no |
| `source_refresh` | *`url`* (none: every source) | the `sources` list (only the one named) | no |

A source is a git URL (a repo with `claysong-repo.json` at its root, or a single mod with `mod.toml` at its root or at
`path`) or an HTTPS URL (a `claysong-repo.json`, or an `.lsmod`). A repo's file is signed
(`claysong-repo.json.sig`, Ed25519 over its bytes); a changed key is refused (`key_changed`) until `source_add` is sent
again with `accept_key`. The repo format is in the modding spec's chapter 15.

### Browsing

| Op | Args | Result | Game |
|---|---|---|---|
| `search` | *`text`*, *`tags`* (all of them), *`sort`* (`"relevance"`, `"name"`, `"updated"`), *`page`* (from 0), *`per_page`* (≤ 100), *`source`*, *`unsafe`* (bool: unsafe-tier mods too), *`fits`* (bool: only what fits this game's API) | `{total, page, mods: [Summary]}` | yes |
| `tags` | *`source`* | `{tags: [{name, mods}], categories: [{name, mods}]}` | yes |
| `details` | `id`, *`source`* | `Details` | yes |
| `installed` | *`profile`* | `{format: 1, game, mods: [...]}`, every mod the profile's next start sees as the game's loader reads it (its manifest, state, trust, warning, build), each with its entry's `sha256`, `source`, `pinned` (the version it is pinned at, or null) and `update` (the newest release the mod's source has, `{version, sha256}`, or null; a pinned mod: null): `docs/modding/tools.md`, "What the game will do" | yes |
| `check_updates` | *`refresh`* (bool) | `[{id, from, to: {version, sha256}, source}]` | yes |
| `resolve` | `mods`: `[{id, version?}]` | `{order: [id], missing: [{id, needs, range}], conflicts: [{a, b, why}], api: [{id, wants}]}`: the load order and what keeps a set from loading (the loader's own rules) | yes |

`Summary`: `{id, name, summary, description, source_code, tags, categories, icon, source, from_repo, latest: {version, api, sha256}, installed,
clash, risk, unsafe, replaces_game_files, fits, licence}`. `icon` is a local file (below) or null; `from_repo` false for
a single-mod source ("not from a repo"); `clash` lists the other sources offering the same id (the player's source order
decides which one is used). The tier (`risk`: `low`, `medium`, `high` or `unsafe`, the riskiest permission's, one the
schema lacks counting as `unsafe`; `unsafe`; `replaces_game_files`, a `romfs/`), `fits` (this game's API takes it, by
the loader's rule; null when a 0.x release gives no minor) and `licence` are the newest release's.

`Details`: `{id, name, summary, description, source_code, manifest, readme, icon, screenshots, source, from_repo, licences, vendored, versions,
clash, categories, game_api, risk, unsafe, replaces_game_files, fits}`: `readme` the text, `screenshots` local files,
`licences` the mod's, its newest release's and its vendored packages', `vendored` each `{name, version, licence,
sha256}`, `versions` each `{version, api, api_minor, sha256, size, permissions, git, files, prerelease, dependencies,
licence, withdrawn, risk, unsafe, replaces_game_files, fits}`. A withdrawn release is never the newest, an update or a
dependency.

**Media:** the builder downloads icons and screenshots into its cache, capped in size and pixels, and answers with
local paths. The game draws them as opaque images and never fetches anything itself.

### The store and the profile

| Op | Args | Result | Game |
|---|---|---|---|
| `install` | `id`, `source`, `version`, `sha256` (the game: all four; the CLI: `id`, the rest optional, newest by default), *`plan`* (bool) | `{id, version, sha256, code, dependencies}`, the required dependencies installed with it first; with `plan`, only `{plan: [{id, version, sha256, source, needed_by}], missing: [{id, needs, range, why}]}` | yes |
| `update` | `id`, `source`, `version`, `sha256` (as `install`) | `{id, from, to, code}` (a pinned mod: `refused`) | yes |
| `pin` | `id`, `version` | `{id, pinned, moved}`: installed at `version` first when it is at another | no |
| `unpin` | `id` | `{id, was_pinned}` | no |
| `enable`, `disable` | `id` | `{id, on, changed, code, restart}`: its switch in `profile.json`, in place; refused as `set_mods` is (below) | no |
| `order` | `id`, one of *`up`*, *`down`*, *`to`* (a place from 1) | `{id, from, to, order}`; a system mod: `system_mod` | no |
| `remove` | `id` (or a folder of `mods/` no entry names), *`all_profiles`* (bool; not from the game), *`keep_files`* (bool) | `{id, profiles, deleted}`: a mod of the profile's own folder has its files deleted unless `keep_files`; a folder: `{id: null, path, profiles: [], deleted}` | yes |
| `set_mods` | `mods`: `[{id, on}]`, the profile's mods in their new order | the profile's mods | yes |
| `request_trust` | `id`, *`permissions`* (names to grant), *`confirmed`* (bool: the asker's own prompt was accepted; never the game's), *`sha256`* (the content hash shown; needed with `confirmed`) | `{accepted}`; `content_changed` when the files are not `sha256` | yes |
| `add_file` | `path`: a local `.lsmod`, `.zip` or mod folder, *`plan`*, *`replace`* (bool) | `{id, version, sha256, replaced, grants_dropped, code, restart}`: copied into the profile's `mods/`; over a mod of the same id `refused` without `replace`, and a replace with other content drops its grants (`profile.json`'s `granted`, `trust.json`'s entry). With `plan`, only `{id, version, sha256, replaces, same_content, code, permissions}` | no |
| `import` | `path`: a folder (emulator mods up to four folders deep) or a `.zip`, *`name`* (the one mod's name) | `[{id, sha256, left_out, code, restart}]`: each converted once into a manifest mod `local/<name>` in the profile's `mods/` | no |
| `store_gc` | *`dry_run`* (bool) | `{removed: [{id, version, hash}], in_grace: [{id, version, hash}], blobs: [sha256], freed}`: versions no profile pins and the blobs only they named ([the collection's rules](mod-store.md#the-collection-store_gc)); `freed` in bytes | no |

`mod show <id>[@version]` (the command line) lists a stored version's files, its source, hash and dates: the store's
blobs have no names.

### Where mods live

- **Mods from sources** are in the builder's cache, like the lift store: `<cache>/mods/blobs/<h[..2]>/<sha256>` (each
  file once, across versions and mods) and one record per version, `<cache>/mods/versions/<id>/<version>.json` (its
  source, its content hash, each path's blob, installed and last used). Nothing is materialised as a folder: every
  reader goes through the record. A cleared cache or a missing blob is fetched again by hash from the mod's source at
  install, the fast check or Play; when the source no longer has that version, the player is told and offered the
  newest, and nothing in the profile is deleted. The layout is in [the mod store](mod-store.md).
- **Manual mods** are the profile's own: `<profile>/mods/<folder or .lsmod>`, edited by hand, read by path, hashed at
  load for trust, never in the cache and never collected. `add_file` and `import` copy into it; a dev folder is
  linked for a run by `mod run` (the play's `extra_mod_dirs`, the game's `CLAYSONG_DEV_MODS`), not copied: the loader
  reads it where it is, on, in place of a mod of the same id, its scripts watched there for hot reload; the sandbox
  reads it too.
- **A profile only points.** `profile.json`'s `mods` entries are `{"id", "version", "hash", "on"}` for a mod from a
  source and `{"id", "path": "mods/<name>", "on"}` for a manual one, every other key kept. The same mod may be on at
  one version in one profile and off, or at another, in the next; an update moves the pin, a rollback points back.
- **`store_gc`** sweeps the cache alone: it keeps every version some profile pins, and each mod's previous version for
  14 days after it was last pinned, then the blobs no kept record uses. It runs after updates.

There is one mod format: an emulator mod is converted once by `import`; the loader, the stamp and the builder read
manifest mods only.

A mod's content hash is SHA-256 over `"<path>\n<the file's SHA-256>\n"` for each shipped file in the order of the
paths' bytes (the system mods' tree hash). A release's `sha256` is that hash, so the bytes may come from git or a
release file; git's SHA-1 is never what is trusted. The rebuild stamp is over content hashes too, so a pin moving
rebuilds exactly what changed. Installs never run package code and never contact npm.

`code` (bool) says whether the change touches a code mod (sites, ExeFS), which needs a build: the game offers Restart
to apply.

### Trust

`request_trust` opens the builder's confirmation window (#2286's: title, body, facts, Accept and Decline, an input
guard) with the mod's id and name, its source, its content hash and its permissions; on Accept the builder records the
trust, on Decline nothing. Every front end asks this way: the game, the launcher and the command line never record
trust themselves, and `set_mods` never changes a mod's `granted` list or the trust file.

`permissions` names what to grant on Accept (the Mods tab's permission page). The game is untrusted, so before
anything is shown: at most as many names as the schema has permissions (`TRUST_PERMISSIONS_MAX`), each a permission
the schema knows (else `bad_args`) and one the mod's `mod.toml` declares, in `permissions` or `optionalPermissions`
(else `refused`): nothing it did not declare is ever granted. Each grant is a fact of the window ("Granted on
Accept"); only Accept writes it, an unsafe one into `trust.json`'s `granted`, a safe one into the profile entry's
`granted`. What it writes into `trust.json` is bound to the copy of the mod the player was shown (the entry's `"from"`,
[the trust file](sandbox.md#the-trust-file)), checked again under the lock; another copy of the id holds none of it.

## The game's side

The game holds its channel for the whole run ([`builder_connection`](../../../game/crates/claysong-game/src/builder_connection.rs)):
the host claims the ends at the start (`bc_claim`) and hands them to that one client (`bc_take`), which says `hello`
and sends every op below, the builder's `restart` included. It keeps the game's limits itself first, so a
refusal is shown at once: only the ops marked "Game", never a URL, and `install`/`update` only of a release (`id`,
`source`, `version`, `sha256`) a `search` or `details` answer listed.

- **The Mods tab** sends `set_mods` for its switches and order (the loader's writer of the profile, with the channel),
  and `request_trust` when the player accepts a mod's code warning or switches a permission on (with `permissions`):
  the builder's window asks, the game never records
  trust.
- **Get mods** ([`mods_store`](../../../game/crates/claysong-game/src/mods_store.rs)): the page's model, its view to
  come on the mods' UI. `search` lists what the sources offer; install or update by the listed release; remove. On
  `profile_changed` it asks again and offers Restart to apply: a build first (`restart` with `build`) when `code_changed`
  or a result's `code` says so. A refusal's text is its status. Icons are the builder's local files; the game fetches
  nothing.
- **When the channel is closed** (the builder ended, or did not answer its `hello`) Get mods is read only and nothing
  installs. Every game has a channel: only the builder starts it ([build](build.md#only-the-builder-starts-the-game)).

The builder sends `profile_changed` with `code_changed` when a mod op made the change, without it when it only saw the
file change.

## What the game may not do

The game is untrusted on its channel. Its requests are refused (`refused`) when they:

- name a URL, or a source that is not configured (`install`, `update`, `search`, `details`);
- leave out, or do not match, the release's `version` and `sha256` as the source lists them;
- add, remove or reorder sources, `import`, `add_file`, `store_gc`, or remove from other profiles;
- carry keys an op does not take (`set_mods` with `granted`, for one).

Mods' own network is the builder's engine on a channel of its own ([the network engine](net-engine.md)); it is not an op here.

## Errors

| Code | Meaning |
|---|---|
| `system_required` | A required system mod switched off |
| `system_not_loaded` | A system mod this build does not have, switched |
| `needs_trust` | A mod switched on while its code or unsafe permissions wait for the player's acceptance |
| `system_mod` | A system mod moved |
| `content_changed` | A mod's files are not the ones the player was shown |
| `unknown_op` | No such op |
| `bad_args` | Arguments the op does not take |
| `refused` | Not allowed for this caller |
| `not_found` | No such mod, release or source |
| `hash_mismatch` | Fetched content does not have the release's `sha256` |
| `signature` | A repo file whose signature does not verify |
| `key_changed` | A repo whose key changed; not used until accepted |
| `network` | A fetch failed |
| `cancelled` | Cancelled by `cancel` |
| `busy` | Too many requests pending (the builder's) |
| `mod_tooling_missing` | The op is not built in this builder |
| `failed` | Anything else, with its text |
