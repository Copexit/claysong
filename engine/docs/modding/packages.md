# Packing a mod: `.lsmod` and `.zip`

A mod can reach players as one file: a **package**, `<owner>.<name>_<version>.lsmod` (or a `.zip` with `mod.toml` at
its root, read the same way). It is an ordinary zip archive. A mod shared from a git repository needs none
([sources](publishing.md#the-kinds-of-source)). This page says how to make one that Claysong takes, every rule the
archive reader checks (with the exact message it gives when it refuses), and where an unpacked mod goes.

What goes in `mod.toml` is in [manifest.md](manifest.md).

- [What the mods folder can hold](#what-a-profiles-mods-folder-can-hold)
- [Making a package](#making-a-package)
- [What the reader checks](#what-the-reader-checks)
- [Every refusal, and what to do about it](#every-refusal-and-what-to-do-about-it)
- [Where unpacked mods go](#where-unpacked-mods-go)

> **Where this stands.** The archive reader is in Claysong's source, and the scan of the profile's `mods` folder reads packages
> with it. The launcher's **Add a .zip…** still checks a zip
> with its own first version of these rules, until this reader is shared with it.

## What a profile's mods folder can hold

| What | How Claysong recognises it | Its id |
|---|---|---|
| A **package** `something.lsmod` | a zip with `mod.toml` at its root | the manifest's |
| A **folder mod** | a folder with `mod.toml`: directly in `mods/`, or at `<owner>/<name>/` of its id as the launcher installs it ([Ids](manifest.md#ids)) | the manifest's. The folder at `<owner>/<name>/` of its id wins over every other copy of that id (a folder directly in `mods/`, a package) (while developing, `Longshot.exe mod run` links your folder in, in place of every copy). With none there, copies of one id in two places (two folders, or a folder and a package) load neither: the Mods tab names both, remove one. A mod's grants and storage are its id's, so no other copy can take them |
| An **emulator mod** | a folder with `romfs/`, `exefs/` or `cheats/` in it, one to four levels down, and no `mod.toml` | `local/<folder name>` |

A `.zip` with no `mod.toml` at its root is not read by the game: unpack an emulator mod's `.zip` into a folder of
`mods/` ([using mods](../user/using-mods.md#install-a-mod)).

While you develop, use a folder mod: nothing to pack, and the files are read where they are. Pack when you hand out
the mod as a file, or host release files for a source or a repo.

## Making a package

**With `Longshot.exe mod pack`** ([the tools](tools.md#pack)), in the mod's folder: it checks the mod as `mod check`
does, packs `mod.toml`, `src/`, `vendor/` and the mod's other files (not tests, `types/`, `node_modules/`, dot files or
the npm and TypeScript project files), reads the package back with the game's own reader (the rules below), and writes
`<owner>.<name>_<version>.lsmod`. By hand, or from another tool, as follows.

**`mod.toml` must be at the root of the archive**, not inside a folder. Zip the *contents* of your mod's folder, not
the folder itself.

```
heart-tracker/            <- your mod's folder (not in the archive)
  mod.toml                <- mod.toml
  main.js                 <- main.js
  assets/heart.png        <- assets/heart.png
```

A TypeScript mod's package holds what the game loads: its sources, `src/` (`src/main.ts`, named by `mod.toml`'s
`entry`), which the game compiles as it loads them. Nothing is built before packing.

Name it `<owner>.<name>_<version>.lsmod`: `mooki.heart-tracker_1.2.0.lsmod`. (Claysong reads the id and the version
from `mod.toml`, not from the name; the name is for people.)

**Linux and macOS**, from inside the folder:

```sh
cd heart-tracker
zip -r -X ../mooki.heart-tracker_1.2.0.lsmod .
```

`-X` leaves out extra file attributes. Do **not** use `-y` (it stores symbolic links as links, which are refused);
without it, zip stores the file a symlink points to. On macOS, prefer this over Finder's **Compress**, which adds a
`__MACOSX/` folder of `._` files to the archive (allowed, but useless to Claysong).

**Windows**: open the mod's folder, select everything in it, then **Send to > Compressed (zipped) folder**, and rename
the result to `.lsmod`. With 7-Zip, choose the **zip** format and the **Deflate** method (not Deflate64, BZip2, LZMA or
any other: see [methods](#compression-methods)). Avoid Windows PowerShell 5's `Compress-Archive`: it writes `\` between
folders, which is refused (PowerShell 7 writes `/`).

**From a build script**, Python's `zipfile` with `ZIP_DEFLATED` makes a good package:

```python
import os, zipfile
with zipfile.ZipFile("mooki.heart-tracker_1.2.0.lsmod", "w", zipfile.ZIP_DEFLATED) as z:
    for folder, _, files in os.walk("heart-tracker"):
        for f in files:
            path = os.path.join(folder, f)
            z.write(path, os.path.relpath(path, "heart-tracker").replace(os.sep, "/"))
```

## npm packages in a mod

The game loads only a mod's own files: it has no `node_modules/` and never fetches anything. To use a package from npm,
**vendor** it: copy the files the mod uses into the mod, where they ship with it.

```sh
npm install left-pad            # or pnpm, yarn, bun: anything that fills node_modules/
Longshot.exe mod vendor         # vendor/left-pad@1.3.0/..., the mod's imports rewritten to it
```

`mod vendor` ([the tools](tools.md#vendor)) reads `node_modules/` and changes the mod so it no longer needs it:

- each import of a package in `src/`, `test/` or `tests/` (`import pad from "left-pad"`) is resolved as Node and the
  bundlers resolve it (the package's `exports` with the conditions `import`, `module` and `default`, then `module` and
  `main`), and only the files it reaches are copied, into `vendor/<name>@<version>/`, with the package's licence files
  and its TypeScript declarations;
- the import is rewritten to the copied file (`../vendor/left-pad@1.3.0/index.js`), which the game loads as any file of
  the mod;
- `vendor/claysong-vendor.json` records each package (name, version, licence, content hash, files) and what each
  rewritten import was: run `mod vendor` again after an update in `node_modules/` and it updates `vendor/`, and removes a
  package no longer imported.

What can't be vendored is refused, with nothing written: Node's built-in modules (`node:fs`, `path`), native addons, a
package that offers only `require`, files the game cannot load, and CommonJS that calls `require()`. A package's code is
never run, and npm is never contacted. `vendor/` ships with the mod (`node_modules/` never does), and a mod's
[details](publishing.md#vendored-npm-packages) list its vendored packages and their licences for players.

## What the reader checks

The whole archive is checked **before anything is unpacked**. A single problem refuses the whole archive, with one
message naming the first problem found. Nothing is ever half-unpacked.

**The archive**

- It is a zip, on one disk (not a split or spanned archive). Zip64 (archives past 4 GiB or 65 535 entries) is fine.
- At most **50 000 entries** (files and folders).
- At most **16 GiB unpacked** in all, and **4 GiB for one file**.

**Each entry**

- Compressed with **stored** (method 0) or **deflate** (method 8). Not encrypted.
- Its name is **UTF-8**: either the archive marks it UTF-8 (every current zip tool does for a non-English name) or the
  name is plain ASCII. Info-ZIP's Unicode Path field is understood too.
- Its name is a **relative path that works on every system** (Windows, Linux, macOS), with `/` between folders:
  - no leading `/`, no drive letter, no `:` anywhere, no `\`;
  - no empty part (`a//b`), no `.` or `..` part;
  - no control characters (below U+0020, U+007F, U+0080 to U+009F);
  - none of `< > " | ? *`;
  - no part that ends with a dot or a space (`notes.`, `folder `);
  - no part that is a Windows device name, with or without an extension: `CON`, `PRN`, `AUX`, `NUL`, `COM0` to `COM9`,
    `LPT0` to `LPT9`, `CONIN$`, `CONOUT$` (`aux.txt` is refused too);
  - no part that looks like a Windows short (8.3) name, a stem ending in `~` and digits: `PROGRA~1`, `readme~2.txt`.
    On a Windows drive with short names, such a file can be another file of your mod under its second name. `a~b.txt`
    and `x~.txt` are fine;
  - no combining marks, zero-width or direction characters, or conjoining Hangul jamo. Write accented letters
    precomposed (`é`, U+00E9), not as `e` + U+0301: the two look the same and would be two different files on Linux
    and one on macOS;
  - at most 1024 bytes in all, 255 bytes for one part.
- **No two entries with the same name once case is ignored** (`Readme.txt` and `README.TXT`), since Windows and macOS
  would make them one file. Letters are compared without case for ASCII, Latin-1, Latin Extended-A, Greek, Cyrillic and
  full-width Latin; other scripts are compared exactly here. Windows and macOS fold more letters than that, so two
  names in another script that differ only by case may still be one file there: the unpack then finds the first one
  already made and refuses the archive (`<name> could not be made`), without overwriting anything.
- **No file with the name of a folder** another entry is in (a file `textures` and a file `textures/grass.png`).
- **Files and folders only**: no symbolic links, hard links, devices, pipes or Windows reparse points. A folder entry
  ends with `/` and holds no data.
- **No archive inside the archive**: by name (`.zip`, `.lsmod`, `.7z`, `.rar`, `.tar`, `.tgz`, `.tar.gz`, `.tar.xz`,
  `.tar.zst`, `.tar.bz2`, `.jar`, `.cab`, and the like) and, while unpacking, by content (a file that starts like a zip,
  7z, RAR or tar archive, whatever its name). Unpack it into your mod's folder instead. Single compressed files are
  fine: the game's own `.zs` (Zstandard) files, `.gz`, `.xz`.
- **Not compressed more than 200 to 1**, for a file larger than 1 MiB. Real files never come close (even textures with
  large empty areas); only a "zip bomb" does.

**The archive's structure** (what an ordinary tool always gets right, checked because a crafted archive can get it
wrong on purpose)

- One end of central directory record whose comment ends the file, with the central directory right before it, and
  the same central directory for every reader.
- Each entry's local header names the same file, with the same method, as the central directory.
- No entry claims more data than the file holds (a Zip64 size can claim up to 2^64 bytes).
- No two entries' data overlap, and none runs into the central directory.

### Compression methods

| Method | | |
|---|---|---|
| 0 | stored | taken |
| 8 | deflate | taken: the default of every zip tool |
| 9 | Deflate64 | refused (7-Zip's "Deflate64") |
| 12 | BZip2 | refused |
| 14 | LZMA | refused |
| 93 | Zstandard | refused: most tools cannot open it |
| 95 | XZ | refused |
| 99 | AES encryption | refused |

Most of a mod's files (PNG, the game's own compressed formats) are compressed already, so deflate costs little over
anything stronger.

## Every refusal, and what to do about it

A refused archive is reported with one of these messages. `<name>` is the entry's name as the archive has it.

| Message | What to do |
|---|---|
| `the archive could not be opened (...)` | The file is missing, unreadable, or not a file |
| `the archive could not be read` | A read failed part-way: copy the file again |
| `not a zip archive (no end of central directory)` | It is not a zip, or it is cut short (a download that did not finish) |
| `not a zip archive miniz can read (...)` | The zip is damaged; the part in brackets says how. A stored entry whose two sizes differ ends here too |
| `a Zip64 archive without its locator` / `a Zip64 archive without its end record` | The zip is damaged |
| `two end of central directory records` | The archive's comment holds a second end record: remove the comment, or repack |
| `something between the central directory and its end record` | Data was added to the archive after it was made (some installers and "self-extracting" tools do): repack |
| `the central directory is not where the end record says` | The archive's comment holds a fake end record: remove the comment, or repack |
| `an archive on several disks` | Make one archive, not a split one |
| `more than 50000 entries` | Too many files: a mod this large should be several mods |
| `unpacks to more than the limit for a mod` | More than 16 GiB unpacked |
| `entry <n> could not be read`, `entry <n>'s central header is damaged`, `entry <n>'s name could not be read`, `an entry's extra fields run past their end` | The zip is damaged |
| `a name that is not UTF-8` | Repack with a current tool, which writes names as UTF-8 |
| `a name that is not ASCII and not marked as UTF-8` | The tool wrote a non-English name in an old code page: repack with a current tool |
| `a NUL in a name`, `a control character in a name` | Rename the file |
| `an entry with no name`, `an entry named "/"` | The zip is damaged or crafted |
| `a name longer than 1024 bytes`, `a part longer than 255 bytes in <name>` | Shorten the path |
| `an absolute name: <name>` | Zip the folder's contents with relative paths |
| `an empty part in <name>` | A `//` in the path: repack |
| `a "." or ".." part in <name>` | Zip from inside the mod's folder, with no `..` in paths |
| `a backslash in <name>` | Your tool wrote Windows separators: use another tool (see [Making a package](#making-a-package)) |
| `a ':' (a drive or a stream) in <name>` | Rename the file: `:` is not allowed in names on Windows |
| `a character Windows refuses in <name>` | Rename the file: no `< > " \| ? *` |
| `a part that ends with a dot or a space in <name>` | Rename the file or folder |
| `a part like a Windows short name (~1) in <name>` | Rename it: no `~` followed only by digits before the extension |
| `a Windows device name in <name>` | Rename it: `con`, `aux`, `nul`, `com1`, `lpt1` and the like cannot be files on Windows |
| `a combining mark or an invisible character in <name>` | Write accented letters precomposed (NFC), and remove zero-width characters |
| `<name>: its local header is damaged`, `<name>: its local header names another file`, `<name>: its local header has another method` | The zip is damaged or crafted |
| `<name>: its data runs into the central directory` | The zip is damaged or crafted |
| `<name>: claims more data than the archive holds` | The zip is damaged or crafted |
| `<a> and <b> overlap` | Two entries share bytes: the zip is crafted |
| `<name>: on another disk` | Make one archive, not a split one |
| `<name>: encrypted or a patch` | Pack without a password |
| `<name>: compressed with method <n> (only stored and deflate)` | Choose deflate (or "normal" zip) in your tool |
| `<name>: stored, with two sizes` | The zip is damaged |
| `<name>: a hero or a special file` | Store the file itself, not a symlink (`zip` without `-y`) |
| `<name>: a reparse point (a hero)` | The same, from Windows: copy the file itself into the folder before packing |
| `<name>: a folder's attribute on a file` | The zip is damaged or crafted |
| `<name>: a folder with data` | The zip is damaged or crafted |
| `<name>: unpacks to more than the limit for one file` | One file larger than 4 GiB |
| `<name>: data from nothing` | The zip is damaged or crafted |
| `<name>: compressed more than 200 to 1` | Only a zip bomb does this: store the file uncompressed if it really is so regular |
| `two entries named <name>` | Two files differ only by case, or appear twice: rename or remove one |
| `<name> is a file and a folder` | A file and a folder share a name: rename one |
| `an archive inside the archive: <name>` | Unpack that archive into your mod's folder, then pack once |
| `<name> could not be unpacked (...)` | The data does not inflate, or its checksum does not match: the zip is damaged |

Unpacking can also stop for reasons on the player's PC, not in the archive: `no cache folder given`,
`the cache folder is not there`,
`no fresh folder could be made in the cache`, `<name> could not be made (...)`, `the folder for <name> could not be made`,
`<name> could not be written (...)`, `the unpacked folder could not be put in place (...)`. They mean a full or
read-only disk, or a cache folder something else has changed; nothing is left half-unpacked.

## Where unpacked mods go

The game reads a mod's files by offset, which a compressed zip entry does not allow, so a package is **unpacked once
into a cache** and read from there. The package itself is never changed.

- Each package gets a folder named by the **SHA-256 of the package file**: `<cache>/<64 hex digits>/`, holding the
  archive's files as they are in it. The cache is `modcache/packages/` in the game folder.
- A package is unpacked when the game first loads it (at a start, or when it is turned on while the game runs). A
  package with the same bytes is found there and never unpacked again; a new version is new bytes, so a new folder.
- Unpacking goes into a fresh folder in the cache first (`.unpack-...`), each file created new and never through a
  hero, and written to the disk. Only when every file is there is the folder renamed to its hash. A refused file or a
  full disk removes the fresh folder; one a crash leaves behind is never taken for the mod (its name is no hash). There
  is never a half-unpacked mod under a hash.
- Folder mods and emulator mod folders are not copied anywhere: they are read where they are.
