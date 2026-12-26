# The mod store

Where installed mods are kept, how a version is recorded, how the game and the builder read a mod's files, and what
the collection removes. The code is the crate [`mod-store`](../../../game/crates/mod-store), over the blob layer
[`blobstore`](../../../builder/crates/blobstore); the operations that use it are in [the mod operations](mod-ops.md).

There are two kinds of mod, kept in two places:

| Kind | Where | Read through | Collected |
|---|---|---|---|
| A **source's mod** (installed from a repo or a single-mod source) | the store, in the builder's cache | its version's record ([`RecordFiles`](#modfiles)) | yes, when no profile pins it |
| A **manual mod** (a folder or an `.lsmod` the player put there, "Add a folder", an emulator-layout import) | the profile's own `mods/` | the folder or the package itself ([`FolderFiles`, `PackageFiles`](#modfiles)) | never: it is the player's data |

A profile only references mods (mt-profile's `profile.json`): a source's mod as `{"id", "version", "hash", "on"}`, a
manual one as `{"id", "path": "mods/<name>", "on"}`, other keys kept. The same mod can be on at one version in one
profile and off, or at another version, in another. An update moves the pin; a rollback points it back while the old
version is still in the store.

## The layout

The store is `<cache>/mods/`, `<cache>` the builder's cache folder (`CLAYSONG_CACHE`; else
`%LOCALAPPDATA%\Claysong\Builder` on Windows, `$XDG_CACHE_HOME/longshot-builder` or `~/.cache/longshot-builder`
elsewhere; `BuilderCx::cache_dir`), beside the lift's and the compile's stores:

```text
<cache>/mods/
  blobs/<h[..2]>/<h>               each file's bytes once, h their SHA-256 (lower-case hex)
  blobs/incoming.<pid>-<n>.tmp     a put in progress (a stopped one's goes with the collection, after a day)
  versions/<id>/<version>.json     one record per installed version
```

- **Blobs** are stored once across versions and mods: two versions that share a file, or two mods that ship the same
  library, have one blob. A blob is written to a temporary file beside the blobs, hashed while it is written, flushed,
  checked against the hash expected when there is one, then renamed to its place: it is whole or not there. A blob is
  never changed, only made or removed. Readers hash it again only when they ask to verify.
- **No hard links and no unpacked folders.** Every reader goes through the record, which maps each path in the mod to
  its blob.
- **`<id>` and `<version>`** are made safe names: each byte other than `a`-`z`, `0`-`9`, `.`, `_` and `-` is written
  `%XX` (lower-case hex), as is a `.` that starts or ends the name. So `owner.name` stays `owner.name`, `1.0.0+build`
  is `1.0.0%2bbuild`, and upper case is escaped, so no two names differ only by case on a disk that folds it. A name
  longer than 120 bytes is `~` and the SHA-256 of the real one; the record inside holds the real id and version.
- **The cache may be cleared.** A version whose record or blobs are missing is fetched again by its hash from its
  source when it is installed, checked before a play, or played ([`Store::check_pin`](#what-a-pin-lacks)). When the
  source no longer has that version, the player is told and offered the newest one; nothing in the profile is
  deleted.

## The record

`versions/<id>/<version>.json`, written last (after every blob it names) and whole (a temporary file renamed over it):

```json
{
  "v": 1,
  "id": "owner.name",
  "version": "1.2.0",
  "hash": "9c1e…(64 hex)",
  "source": {
    "url": "https://example.org/mods/claysong-repo.json",
    "kind": "repo",
    "git": {"url": "https://example.org/owner/name.git", "commit": "4b8f…(40 hex)", "path": "mod"}
  },
  "files": [
    {"path": "mod.toml", "size": 412, "blob": "e3b0…(64 hex)"},
    {"path": "src/main.ts", "size": 2310, "blob": "7d86…(64 hex)"}
  ],
  "installed_at": 1795521600,
  "last_used": 1795608000
}
```

| Key | What |
|---|---|
| `v` | The format: 1. A record of another is not read |
| `id`, `version` | The mod and the version |
| `hash` | The content hash: SHA-256 over `"<path>\n<the file's SHA-256>\n"` for each file in the order of the paths' bytes (`mods_stamp::tree_hash`, modtool's `hash::of_files`). The same as the trust hash and a release's `sha256` |
| `source` | Where it came from: `url` the source as the player added it, `kind` `"repo"` or `"mod"`, `git` (`url`, `commit`, `path`) or `file` (the release file's URL) for the release the files were taken from; other keys the installer adds are kept |
| `files` | Every file: its path in the mod (`/` between parts), its size, its blob. In the order of the paths' bytes |
| `installed_at` | When it was installed, seconds since 1970 (UTC) |
| `last_used` | When a profile last used it (an install, a play, a collection that found it pinned): the grace period counts from it |
| `keep` | `true`: the player keeps this version; the collection leaves it. Left out when false |

A put of a version already recorded records it again (its install time kept when its hash is the same). A put with an
expected content hash (a release's `sha256`) whose files hash to another records nothing (`hash_mismatch`); the blobs
it already wrote stay until the collection.

## ModFiles

A small read-only view of one mod's files, the same over every place a mod can be. The game's readers (the loader,
the script file API, the content stage's RomFS overlay, texture packs, audio) and the builder's reads of a mod's sites
and ExeFS take it, so none of them knows where the files are.

| Method | What |
|---|---|
| `hash()` | The content hash: a record's; a folder's or a package's as it was when opened |
| `files()` | Every file, `{path, size}`, in the order of the paths' bytes |
| `read(path, max)` | A file's bytes, at most `max` of them (more: refused) |
| `disk_path(path)` | The file on the disk that holds the bytes, for a reader that maps rather than reads (the RomFS overlay, a streamed sound): a blob, the folder's file, or the package's unpacked file. Never written to |
| `has(path)` | Whether the mod has that file |

Every path asked for is checked by the archives' rules (`content::archive::check_file_name`: `/` between parts, no
absolute path, no `.` or `..` part, no `\`, `:`, Windows device or short name, control or combining character, no
nested archive's name) and must be one of the mod's files: nothing outside the mod can be named. Two files whose paths
differ only by case are refused.

| Implementation | Over | Notes |
|---|---|---|
| `RecordFiles` (`Store::open(id, version)`) | a version's record and its blobs | `read_verified` and `verify()` hash the blobs again (a damaged disk) |
| `FolderFiles::open(dir)`, `open_with(dir, keep)` | a folder, read in place: a dev mod, a manual mod's folder | Listed and hashed when opened; a symlink or special file anywhere refuses it; `keep` leaves paths out (modtool passes its shipped-files rule so `node_modules` and tests are not walked). Each read checks again that no part of the path became a symlink |
| `PackageFiles::open(lsmod, unpack_cache)` | a manual mod's `.lsmod` (or an emulator mod's `.zip`) | Checked whole and hashed when opened, read from the package; unpacked once into `unpack_cache` (`content::archive`'s cache, by the package's SHA-256) only when a reader needs `disk_path` |

## What a pin lacks

`Store::check_pin(id, version, hash)` says what the store has for a profile's pin, so modtool knows what to fetch:

| State | Means |
|---|---|
| `Ready(record)` | Whole: it may be read |
| `NoRecord` | Not in the store (never installed, or the cache was cleared): fetch the version |
| `OtherHash(record)` | A version of that name with another content hash (the source re-released it): fetch the pinned one by its hash |
| `MissingBlobs {record, missing}` | The record is there, these files' blobs are not: fetch the version again |

## Writes

All made by modtool (install, update, `add_file` of a source's mod), under the profile's edit lock when they change a
profile:

- `Store::put(meta, files, now)`: files given as bytes (a fetch) or as files on the disk (a git checkout), read as
  they are put; `Store::put_package(meta, archive, now)` from an opened `.lsmod`. `meta` holds the id, the version, the
  source and the expected content hash.
- `Store::remove(id, version)`: the record (its blobs stay for the collection).
- `Store::touch(id, version, now)`: the last use. An update touches the version it moves away from, so its grace
  period starts then.
- `Store::set_keep(id, version, keep)`: the player's pin of a version.

## The collection (`store_gc`)

`Store::gc(pinned, now, dry_run)`; modtool calls it after updates and for `store_gc`, giving every profile's pins of
sources' mods (`{id, version, hash}`); the crate reads no profile. Manual mods are never collected: they are not in
the store. A version is kept when:

1. a profile pins it, by id and version or by id and content hash; its last use is set to now;
2. the player keeps it (`keep`);
3. it is its mod's previous version: of one mod's versions no profile pins, the one used last, for **14 days** after
   that use, so an update can be rolled back and a removal undone.

Every other version's record is removed, then every blob no kept record names, except blobs written in the last hour
(an install between writing its blobs and its record: a put of a blob that is already there makes its date new for
the same reason). A record that cannot be read is removed (it names no blob anyone can read through it). A stopped
put's temporary files go after a day. With `dry_run` nothing changes and the report says what would go:
`{removed: [{id, version, hash}], in_grace: [...], blobs: [sha256], freed}`, `freed` the blobs' bytes.

## The game's reads

The builder starts the game with `CLAYSONG_MOD_STORE=<cache>/mods`. The game lays the store over its files
([`api::store_disk`](../../../game/crates/api/src/store_disk.rs)): a profile entry `{"id", "version", "hash"}` is read
at `<store>/@pin/<hex id>/<hex version>/<hash>/`, a folder in no disk, through `Store::check_pin` and the record's
`RecordFiles` (`read` for the loader and the scripts, `disk_path` for the RomFS layers, which serve the blob itself).
A pin the store does not hold whole with that content hash is no folder: the loader says so and leaves it out (the
builder fetches it again at Play). The trust hash the loader computes over those files is the record's content hash.
Manual mods are found in the profile's `mods/` (and a development run's `CLAYSONG_DEV_MODS`) by the folders' scan, as
before.

## The game's sandbox

The game reads sources' mods from the store, so the sandbox's rules add, read only: `<cache>/mods/blobs/` and
`<cache>/mods/versions/` (Linux: Landlock read, `host/sandbox_linux.c` `mod_store_dirs`; Windows: the AppContainer's
read ACL on both folders, `host/sandbox_win_plan.h`'s `mod_store`), when `CLAYSONG_MOD_STORE` names them. Nothing in the
store is written by the game: installs, touches and the collection are the builder's. A manual mod is read in the
profile's `mods/`, which the rules must also give read only (if the profile's folder is not already readable); a
manual `.lsmod` read through `disk_path` unpacks into the game folder's `modcache/`, which the rules already write.
