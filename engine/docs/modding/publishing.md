# Publishing a mod: repos, sources and trust

Players get mods from **sources** they add, in the launcher or with `Longshot.exe mod source add`, and from
ClaysongDev's own repo, which every player has from the start ([below](#the-default-repo)). There is no central
store: anyone can host a source, and a player can add as many as they like. This page is how a source works, for an
author publishing one and for anyone reading what the builder checks. The commands are in [the tools](tools.md#publish);
the store a player's mods are installed into is in [the mod
store](https://git.upstream.invalid/ClaysongDev/Claysong/src/branch/main/docs/dev/reference/mod-store.md).

## The kinds of source

| Source | What it is | Its releases |
|---|---|---|
| **A repo** | an index of many mods, `claysong-repo.json`, signed: at the root of a git repository, or at an HTTPS URL (a static site) | the index's entries |
| **A single mod in git** | a git repository with `mod.toml` at its root, or at a folder (`--path DIR`, or `?path=sub/dir` in the URL) | its tags: a tag named as a version (`v1.2.0`, `1.2.0`) is that version, any other tag the version its `mod.toml` has there (the newest 32 tags); with "follow the branch" (`--follow-branch`) the default branch's newest commit too, as a pre-release |
| **A single `.lsmod`** | an HTTPS URL to a package | one release, a new one when the file at the URL changes |

A git URL is `https://...`, a forge's repository page, `ssh://...` or `git@host:path`; it is fetched shallow, with the
PC's `git` program (without one, use the index's HTTPS URL). A
single-mod source is shown as "not from a repo": it has no signature, and what it offers is only what its files say.
The builder computes each of its releases' content hash when it lists them, so what is installed later is checked
against what was listed.

A player may add up to 200 sources. `source add` shows what a URL is (its kind, name, key and mods) before anything is
added; the player confirms (`--yes`).

## Source order and clashes

The sources are in the **player's order** (`source order`). Two sources may offer the same mod id: the first in the
order is the one used, and the others are shown as a clash beside the mod (`search`'s `clash`, the launcher's list).
Releases of two sources are never mixed: an installed mod remembers its source, and updates come from it alone.

## A repo: `claysong-repo.json` v1

```json
{
  "v": 1,
  "name": "Mooki's mods",
  "key": "<the repo's Ed25519 public key, base64>",
  "mods": [
    {
      "id": "mooki/heart-tracker",
      "name": "Heart Tracker",
      "summary": "Your hearts on the HUD.",
      "description": "Draws Hero's hearts in a corner of the screen, and how many he lost since the game started.",
      "source_code": "https://git.example.org/mooki/heart-tracker",
      "tags": ["hud"],
      "icon": "https://example.org/mods/heart-tracker.png",
      "screenshots": ["https://example.org/mods/heart-tracker-1.png"],
      "updated": "2026-11-24T10:00:00Z",
      "releases": [
        {
          "version": "1.2.0",
          "api": 0,
          "sha256": "<the mod's content hash: 64 lower-case hex digits>",
          "size": 12345,
          "permissions": ["state.read", "ui.hud"],
          "files": [{"url": "https://example.org/mods/mooki.heart-tracker_1.2.0.lsmod"},
                    {"url": "https://mirror.example.net/mooki.heart-tracker_1.2.0.lsmod"}]
        },
        {
          "version": "1.1.0",
          "api": 0,
          "sha256": "...",
          "size": 11002,
          "permissions": ["state.read", "ui.hud"],
          "git": {"url": "https://git.example.org/mooki/heart-tracker.git", "commit": "<the full commit id>",
                  "path": "mod"}
        }
      ]
    }
  ]
}
```

- `v` is 1. The file is read strictly: **an unknown key anywhere is refused** (a newer format is a new `v`).
- A mod's `id` is its manifest's; `name`, `summary`, `description`, `source_code`, `tags`, `icon`, `screenshots` and
  `updated` are optional: what a list shows before the mod is installed (the builder downloads the pictures, capped in
  size, and the game never fetches anything itself). `description` and `source_code` (an `https://` page where the
  mod's source can be read) are its newest release's manifest's `description` and `sourceCode`: `mod publish` copies
  them. An index with either is refused by a builder older than these two fields.
- A release has `version` (a manifest version), `api` (the major of the manifest's `api`), `sha256`, `size` (its files'
  bytes), `permissions` (the manifest's), and its files one of two ways (or both):
  - **`files`**: release files, `.lsmod` packages at HTTPS URLs, each holding the same files (mirrors);
  - **`git`**: a commit of a git repository (`url`, the full `commit` id, and `path`, the mod's folder in it).
- Refused too: a release with neither `git` nor `files`, a URL that is not HTTPS (git's may also be `ssh://` or
  `user@host:path`), a hash that is not 64 lower-case hex digits, an id or a version the manifest reader would refuse,
  and an id, or a mod's version, twice.

`Longshot.exe mod publish` makes the entry: a package release by default, a git pin with `--git` ([the
tools](tools.md#publish)).

### The signature

Beside the index, `claysong-repo.json.sig` is the Ed25519 signature of the index's bytes exactly as served, in base64
(spaces and line ends around it are ignored): at the same URL with `.sig` added, or beside it at the git repository's
root. It is verified with the key the player accepted, never with the key the file names, and that key must be the
accepted one.

For a static repo, `mod publish --repo DIR --key FILE` adds the release, copies the package beside the index and signs
it. For a repo kept in git, the maintainer signs: `mod publish` without `--repo` prints the entry for a pull request.
`mod publish --new-key FILE` makes a key pair.

## Accepting a key

A repo's key is accepted **when the player adds the repo**: `source add` shows the key the index names, and adding it
(`--yes`, or the launcher's Add) accepts that key. From then on every fetch of the index must be signed by it.

When a repo's index names another key, or its signature does not verify, the fetch is refused (`key_changed`,
`signature`) and the source keeps what it listed before. The player accepts a new key only on purpose: `source add <url>
--accept-key <key> --yes` again, after checking with the repo's author that the key changed. The default repo's key is
built into the builder: it is never asked for, and no other key is accepted for it.

## The default repo

[ClaysongDev/ClaysongMods](https://git.upstream.invalid/ClaysongDev/ClaysongMods) is in every player's sources without
being added: the builder's mod tools add it, so the launcher's Repositories and the game's Mods tab both have it. It is
added once, at the end of the sources, and fetched the first time the sources or their mods are listed. Its key,
`/2K8LBF+S7sVughrFqXczP4V4mjrL0HWrbEm++dKliU=`, is built in. Only the key is special: its mods are installed through
the same review and permission prompts as any source's.

The player may remove it like any source (`source remove`, the launcher's Remove); the builder remembers that it was
added (`<cache>/mods/defaults.json`), so it does not come back. `source add
https://git.upstream.invalid/ClaysongDev/ClaysongMods/raw/branch/main/claysong-repo.json --yes` adds it again, with its built-in key. A builder older
than the default repo does not add it; one that shares a cache with a newer builder lists it as an ordinary repo whose
key was accepted.

## The content hash

A release's `sha256` is the mod's **content hash**: SHA-256 over `"<path>\n<the file's SHA-256>\n"` for each file the
mod ships, in the order of the paths' bytes, the files being what `mod pack` puts in a package. It is the same hash for
the mod's folder, its package and its git commit, and the same one a mod's trust and the store are keyed by. So where
the bytes came from does not matter: **git's SHA-1 is never what is trusted**, nor a package's own bytes. The builder
checks every install against the hash the source listed, and refuses one that differs.

## Vendored npm packages

A mod ships no `node_modules/` and installs never contact npm. A mod that uses npm packages ships them in `vendor/`
([`mod vendor`](packages.md#npm-packages-in-a-mod)), recorded in `vendor/claysong-vendor.json`: each package's name,
version, licence and content hash. A mod's details (`Longshot.exe mod details <id>`, the launcher's page) list them,
with the mod's own licence, so a player sees what code it carries.

## Set up your own repository

A repository of your own, step by step: this is how
[ClaysongDev/ClaysongMods](https://git.upstream.invalid/ClaysongDev/ClaysongMods) was made. `Longshot.exe` below is the
builder (`Longshot.exe` on Windows, the builder's binary of the same name elsewhere; [the tools](tools.md)).

1. **The folder.** One folder, kept in git: each mod's source in `mods/<name>/`, and at the root the index
   `claysong-repo.json`, its signature `claysong-repo.json.sig` and the packages (`<owner>.<name>_<version>.lsmod`),
   which `mod publish` writes. Add a README and the licence. Put `*.pem` and `*.key` in `.gitignore`.
2. **A key.** `Longshot.exe mod publish --new-key <file>` writes a new private key to `<file>` (readable only by you;
   it never writes over a file) and prints the public key. Keep the file out of the repository, secret and backed up:
   the players' builders accept only this key for your repository.
3. **Publish a mod.** Give its `mod.toml` an `id` of your own owner (`you/name`; `claysong/` and `system/` are
   reserved, and `local/` is for mods kept on one PC), a `license` and a `sourceCode` pointing at its folder. Then,
   at the root:

   ```sh
   Longshot.exe mod publish mods/<name> --repo . --key <file> --name "<the repository's name>" \
     --url <where the packages are served>/
   ```

   It checks and packs the mod, adds the release to `claysong-repo.json` (made the first time, named `--name`),
   copies the package beside it and signs the index. `--url` is the folder the packages are downloaded from: for a
   git repository on a forge, its raw files' address (on Forgejo or Gitea
   `https://<forge>/<owner>/<repo>/raw/branch/main/`).
4. **Host it.** Commit the source, the package, `claysong-repo.json` and `claysong-repo.json.sig` together and push
   them: a git repository is a repository as it is. Or copy the index, its `.sig` and the packages to any HTTPS
   static site, side by side.
5. **The URL players add.** Give them the index's own HTTPS URL: on a static site
   `https://<site>/<folder>/claysong-repo.json`, on Forgejo or Gitea
   `https://<forge>/<owner>/<repo>/raw/branch/main/claysong-repo.json`. A git address
   (`https://<forge>/<owner>/<repo>.git`) works too, but only on a PC that has `git` installed, which most Windows PCs
   do not. Players add it in the launcher's
   **Repositories** (paste it, **Add**) or with `Longshot.exe mod source add <url>`, then `--yes` once the name, key
   and mods it shows are right. The game's Mods tab cannot add a source: once added in the launcher, its mods show
   there too. Tell players your public key, so they can check it when they add.
6. **An update.** Raise the mod's `version` in `mod.toml` (three numbers, `1.2.0`, higher than the last), run the same
   `mod publish`, then commit and push (or upload) again. A version can never be published twice; a bad release is
   marked `"withdrawn": true` in the index rather than removed, then the index signed again by publishing the fix.
   Players get the update when their sources are refreshed.
7. **A lost or changed key.** Without the private key you cannot sign the index again, and a new key makes every
   player's refresh fail (`key_changed`) until they accept it on purpose: `Longshot.exe mod source add <url>
   --accept-key <new public key> --yes`. Tell them first, and how to check the new key.

**Never put game files in it**: nothing from the game, its keys, or anything made from them (dumps, extracted
assets, generated `*.skeleton.gltf`). Mods ship only their own source and assets.
