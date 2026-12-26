# The tools: Longshot.exe mod

Every mod tool is the builder's: the program the launcher runs to build your game (`Longshot.exe` on Windows, the
builder's binary of the same name elsewhere) answers `Longshot.exe mod <command>`. It makes, checks, tests, packs and
publishes a mod, and installs mods from sources, on the game's own crates: the same manifest reader, TypeScript
compiler (oxc), script engine and package reader the game uses. Nothing needs Node, npm, Python or a Claysong checkout.
`Longshot.exe mod help` lists every command and its options.

```text
Longshot.exe [--profile DIR] [--output text|json] mod <command> [options]
```

- `--profile DIR` is the launcher profile a command works on (`run`, `install`, `installed`, `add`...); the builder's
  default profile otherwise. The builder's flags go before `mod` or right after it, never after the command. The
  commands that only read (`installed`, `resolve`, `source list`, `search`, `tags`, `emulators`, `permissions`...)
  answer for a profile not set up yet, one whose `profile.json` names no game files: a launcher shows mods and sources
  before the player has chosen the game ([What the game will do](#what-the-game-will-do)).
- The builder's cache, where the mod store and the sources' listings are, is `CLAYSONG_CACHE`'s ([the mod
  store](https://git.upstream.invalid/ClaysongDev/Claysong/src/branch/main/docs/dev/reference/mod-store.md)).
- `--output json` prints one JSON document and nothing else on stdout, for a launcher or an agent:

  ```json
  {"ok": true, "command": "pack", "result": {}, "notes": ["the lines a person would have read"]}
  {"ok": false, "command": "pack", "error": {"code": "failed", "text": "..."}, "result": null, "notes": []}
  ```

  `result` is the command's own (each is below; `null` when it has none). On a failure what it found is kept in
  `result` (`check`'s problems are the failure's reason).

The exit status is 0, 1 (a failure: a problem found, a test failed), 2 (a usage error) or 77 (a tool it needs is not
installed: `check --types` without tsgo). `run`'s is the game's.

A command that takes a mod's folder takes it as its first argument: the folder with `mod.toml` ([the manifest](manifest.md#modtoml); default: the one you
are in).

| Command | What it does |
|---|---|
| [`init`](#init) | A new mod: its manifest, `src/main.ts`, `tsconfig.json`, the API's types |
| [`types`](#types) | The API's types in `types/` written again |
| [`check`](#check) | The mod as the game would take it; with `--types`, TypeScript's type check too |
| [`format`](#format) | Its sources formatted |
| [`test`](#test) | Its tests, headless, on the game's engine over a fake game; or in the real game |
| [`run`](#run) (`dev`) | The game played with the mod linked in, in dev mode, the control bridge on |
| [`vendor`](#vendor) | The npm packages it imports copied into `vendor/` |
| [`pack`](#pack) | Its `.lsmod` |
| [`anim`](#anim) | A glTF's animations as a file the game plays |
| [`publish`](#publish) | A release and its repo entry, signed |
| [`data`](#data) | Your own game's names, on your PC alone |
| [`source`, `search`, `tags`, `details`, `install`, `update`, `pin`, `enable`, `remove`, `installed`, `show`, `add`, `import`, `emulators`, `gc`](#sources-and-the-store) | Mod sources, the store and the profile's mods |
| [`permissions`](#permissions) | The API's permissions as the game asks for them |
| [`installed`, `resolve`, `build-state`, `settings`](#what-the-game-will-do) | What the game's next start makes of the profile's mods, and a mod's settings |
| [`serve`](#serve) | The mod operations as JSON lines, for a launcher |
| [`where`, `doctor`](#where-and-doctor) | Where everything is, and what is missing |
| [`status`, `log`, `reload`, `restart`, `relaunch`, `eval`, `shot`, `press`, `stick`, `sequence`, `release`, `wait`, `teleport`, `age`, `option`, `saves`, `slots`, `watch`, `mem`, `quit`, `raw`](#the-running-game) | The running game, over its control bridge |
| [`allow`](#allow) | A mod of the profile trusted, in the builder's own window |

## What the tools run on your PC

`check`, `pack` and `publish` read the mod's files and compile its modules without running any of them. **`test` runs
the mod's code and its test files** on the game's engine, outside the game's sandbox; **`run` plays the game with the mod in it**, under the game's own sandbox and with the permissions you granted.
`check --types` runs tsgo, the mod's own when its `node_modules/.bin` has one. So run `test` and `check --types` only on
mods you trust, as you would `npm test` on a project you cloned. `vendor` copies files and never runs a package's code
or contacts npm; `install` never runs a mod's code either.

## Making a mod

### init

```text
Longshot.exe mod init [folder] [--id OWNER/NAME] [--test]
```

A new mod in the folder (made when it is not there): `mod.toml` (its first line, `#:schema <url>`, naming the
manifest's [schema](#schema) for taplo and Even Better TOML), `src/main.ts` (it logs Hero's hearts: change it into yours), `tsconfig.json` for TypeScript 7,
`types/` (as [`types`](#types) writes it), a `.gitignore` and a README. With `--test` it writes a starter test too,
`test/main.test.ts` (two tests of the hearts it logs, which [`test`](#test) runs and passes); without it, no test. The
id is `--id`'s (`owner/name`; `owner.name` is taken too), else `local/<the folder's name>`: the owner `local` is for a
mod never published, and `claysong` and `system` are Claysong's own. A folder that has a `mod.toml` already is refused;
a file of the others that is there already is kept.

Result: `{"id", "dir", "written": [...], "kept": [...]}`.

The `tsconfig.json` is the one every example uses: `target` and `lib` ES2023, the language the game runs; `module`
ESNext with `moduleResolution` Bundler, so an import names a `.js` file the game finds as its `.ts`; TSX through
`claysong/ui`; `strict`, `isolatedModules`, `verbatimModuleSyntax` and `noEmit`; `include` `src`, `test` and `types`.

### types

```text
Longshot.exe mod types [folder] [--game] [--lib]
```

Writes the API's TypeScript types into the mod's `types/`, for your editor and tsgo (the game never reads them: it
strips types as it compiles):

- `types/claysong.d.ts`: the API's declarations (`claysong`, `claysong/game`, ...), those of the builder that wrote
  them: run `types` again after a Claysong update;
- `types/claysong-testing.d.ts`: the test API (`claysong/testing`: `Tests`, `FakeGame`, `Assert`; [testing](testing.md));
- `types/claysong-env.d.ts`: the mod's own, from `mod.toml`: its required features (the API's types give a field a
  build can lack as `T | null`; a required one is `T`) and its declared settings (`settings.get` and `set` take only
  their ids, each with its value's type). Run `types` again after changing `requires` or `settings`;
- `types/mod.schema.json`: `mod.toml`'s JSON Schema, a copy of what [`schema`](#schema) prints, for an editor with no
  network.

A `mod.toml` whose first line names no schema is given the `#:schema` line, and a `mod.toml` that names no
`"$schema"` is given one as its first field, the schema's URL (the rest of the file is kept as it is). A file that already says the same is left alone. None of them ships: `types/` is yours, and the `.gitignore` leaves
them out. Result: `{"api": "<API version>", "files": [{"file", "written"}]}`.

`--game` also writes the types made from **your own copy of the game**, read where the builder has your game's files
(the game it built, as [`data`](#data) reads them), beside mod.toml:

- `claysong-components.d.ts`: a type for each actor component type with its paths (through the files it names:
  `LifeParameters/MaxLife`) and their types, and `ContentComponents` augmented with each component reference, so an
  actor's `components` ([content](content.md#component-types)) is typed;
- `claysong-components.json`: the same as data (`{"written", "refs", "types"}`);
- `claysong-ainb-schema.txt`: the node classes a behaviour tree's [new nodes](behaviour.md#new-nodes) may be, the
  schema the game makes of your game's trees.

They are made of the game's files: **never commit or ship them** (the mod's `.gitignore` lists them, and
[`pack`](#pack) leaves them out); write them again after a game update. With them in the folder, [`test`](#test)'s fake
game checks your content's components and a tree's new nodes against them (`game.content`'s `problems`). With `--game` the result also has `"game":
{"actors", "types", "trees"}`.

`--lib` also writes a library's published declarations, `mod.d.ts` beside mod.toml ([mods
together](mods-together.md)): `declare module "mod:<id>"` with each name of `"exports"` as the entry module exports it
(through `export ... from` and `export *`), each return type `R` as `Promise<Awaited<R>>`, its JSDoc kept, and the
imports of other packages its types need. The types come from oxc's isolated declarations, what a declaration file
can say of a module from its text alone, without TypeScript: write each export's parameter types, and its return type
unless it returns a literal. An export whose types cannot be said, a name the entry does not export or one that is not
a function is listed (`not ok - ...`), nothing is written and the command fails; the result has `"problems"`. Commit
`mod.d.ts`: it ships. [`check`](#check) says when it is stale (not what `--lib` makes now; its first comment lines
aside).

### schema

```text
Longshot.exe mod schema
```

Prints `mod.toml`'s JSON Schema (draft 2020-12): every field with its description, the permissions, the patterns of
ids and versions, and the rules between fields ([the manifest](manifest.md#every-field)). It is made from the game's
own reader of manifests, so it is this Claysong's. A mod's `mod.toml` names the served copy,
`"$schema": "https://claysong.upstream.invalid/schemas/mod.schema.json"`, and [`init`](#init) and [`types`](#types) write a copy into `types/mod.schema.json`.
Claysong's own built-in mods' fields are in it too (`rust`, a setting's `native` and `place`, `ipc`,
`system`), each said to be theirs alone. Result: `{"url", "schema"}`.

### permissions

```text
Longshot.exe mod permissions
```

Lists the Mod API's permissions as this Claysong's game asks the player for them: each one's name, risk and the words
of its prompt, and whether only Claysong's own built-in mods may hold it. The table is the API schema's, made into the
game at its build, so this command is the stable way to read it: a launcher or a tool asks here, keeps no copy of its
own, and never reads the schema's files (whose folder may move). Result: `{"format": 1, "permissions": [...]}`, in the
schema's order; within a format, keys are only ever added. Each permission: `{"name", "risk", "told", "system",
"off_pc", "raw", "pattern", "held_by"}`: `risk` `low`, `medium`, `high` or `unsafe` (the [tier](permissions.md) the prompt
puts it in), `told` what the player is told at the grant, `system` held by built-in mods alone (a player's mod that
asks for it is refused), `off_pc` a way off the PC (never held with raw data), `raw` raw data that stays on the PC (`romfs.read`,
`memory.read`, `stats.system`: never held with a way off it), `pattern` a name a mod fills in
(`net:<origin>`, asked for as `net:wss://example.org`), `held_by` the permissions whose grant gives it (itself, and for
a hooks tier each tier above it).

### check

```text
Longshot.exe mod check [folder] [--types]
```

The mod as the game would take it, without running it:

- its manifest, by the game's own reader, and the lint rules: permissions declared and used, imports, data reads, the
  package's files, budgets, its `api` against this Claysong's;
- every module it ships compiled as the game compiles it (TypeScript by oxc; JavaScript parsed) and linked from its
  entry and its content module as the game links them: each import an API module this version has (the content
  module's only those it may), a `mod:` dependency, or a file of the mod that ships;
- its images (PNG, as the game decodes them), its glTF models, and its animation files, each made again from the glTF
  beside it so it is the mod's own ([assets](assets.md));
- its own hook sites (`sites.toml`), by the builder's reader of them;
- that it holds no [`data`](#data) output;
- with `--types`: the API's types written (as `types` writes them) and TypeScript 7's `tsgo --noEmit -p <folder>` run,
  the mod's own (`node_modules/.bin`) else the PATH's. Without tsgo it says so and exits 77.

A folder of a checkout's `game/mods/` is a built-in mod, checked as the game takes its own: its `system/` id
allowed, a Rust one's `mod.toml` by the native reader and its `sites.toml` as the core's. Anywhere else a `system/` id is
refused, as the game refuses a player's mod claiming one.

Errors fail it; warnings and hints do not. Result: `{"id", "version", "problems": [{"file", "line", "col", "severity",
"code", "text"}], "errors", "warnings", "types": "checked" | "not installed" | null}` (`line` and `col` when the
problem has a place).

### format

```text
Longshot.exe mod format [folder] [--check]
```

The mod's JavaScript and TypeScript (`.ts`, `.tsx`, `.mts`, `.cts`, `.js`, `.mjs`, `.cjs`, `.jsx`) formatted with oxc's
formatter, the engine of oxfmt: 120 wide by default, or a `.oxfmtrc.json`'s `printWidth`, `useTabs`, `tabWidth`,
`semi`, `singleQuote`, `jsxSingleQuote`, `trailingComma`, `arrowParens` and `bracketSpacing`. Left out:
`node_modules/`, `dist/`, `vendor/`, dot folders, and the declarations the tools make (`types/`'s, a library's
`mod.d.ts`). A file that does not parse is named, not rewritten. With `--check` nothing is written and the command fails
naming each file that is not formatted. JSON is left as it is.

Result: `{"files", "changed": [...], "failed": [...]}`.

### test

```text
Longshot.exe mod test [folder] [--filter TEXT] [--echo]
```

The mod's tests, headless, in the game's own script engine over the API's own services, with the game under them faked
in Rust: no game, no window, nothing of the game's files. `--filter` runs the tests whose name has the text; `--echo`
prints the mod's log lines as they come. [Testing](testing.md) is the guide.

Result: `{"mod", "tests": [{"name", "file", "ok", "status", "ms", "frames", "error"}], "passed", "failed",
"skipped"}` (`error` null when it passed, why it was skipped when it was).

```text
Longshot.exe mod test [folder] --game [--save NAME] [--window] [--timeout S]
Longshot.exe mod test [folder] --live [--filter TEXT] [--socket ADDR] [--timeout S]
```

The same test files in the real game ([testing](testing.md#in-the-game)):

- `--game` plays the profile in the game's **test mode**: the mod (or every mod of a folder of mods) loads alone, in
  dev mode; its tests run once a save is loaded, then the game quits. Headless and muted unless `--window`. `--save`
  names the save the run says it started from (`HOS_MOD_TESTS_SAVE`, what `game.loadSave` checks); `--timeout` is the
  game's own limit (1800 s; at least 30). The game writes `results.json` and `junit.xml` into a new folder of the
  cache's `mod-tests/`, named in the first line; they are taken only whole and when the game's exit code is the one
  they say.
- `--live` runs them now in the game [`run`](#run) started (dev mode), over the control bridge, beside your play.

Each test's line is printed as above, then `N passed, N failed (in the game)`. Result: the game's `results.json`:
`{"passed", "failed", "skipped", "exit", "mods": [{"mod", "tests": [{"file", "name", "status", "message", "stack",
"frames", "ms"}]}]}`.

### run

```text
Longshot.exe mod run [folder] [--eval] [-- game arguments]
```

The dev loop. The mod is checked as `check` checks it (without `--types`), then the profile is played through the
builder's own play (a build first when it needs one) with the mod's folder **linked in, not copied**: the game reads the
folder where it is, in place of a mod of the same id in the profile, on with no list entry; its sandbox reads it too.
The game starts in **dev mode** (`--mod-dev`: `dev.enabled()`, `log.debug` lines, the control bridge's dev-only
requests; [dev](dev.md)). What follows `--` is passed to the game as it is.

Reloading is the game's own: the loader watches every running folder mod where its folder is, and a folder outside the
profile's `mods/` is walked **every 2 seconds**, so saving a file reloads the mod with nothing more from you. A change
of `mod.toml`, its sites or its `exefs/` waits for the next start, as for any mod. `HOS_MODS_WATCH=0` turns the watch
off.

The game's [control bridge](#the-running-game) is on, at an address of the profile's own (a socket in a private
folder of `$XDG_RUNTIME_DIR` on Linux, a named pipe on Windows; the second line says it), so the commands below find
this game without being told. `--eval` lets [`eval`](#the-running-game) run code in the game (`HOS_CONTROL_EVAL=1`).
`mod dev` is the same command, by its old name.

The command ends when the game does: **its exit status is the game's**. Result: `{"id", "folder", "bridge"}`.

### vendor

```text
Longshot.exe mod vendor [folder] [--condition NAME]...
```

The npm packages the mod imports, copied into `vendor/` with its imports rewritten to them, so the game loads them as
the mod's own files ([packages](packages.md#npm-packages-in-a-mod)). Install them first with the package manager you
like (`npm install left-pad`); `vendor` reads `node_modules/` and never contacts npm or runs a package's code.

- It reads the mod's scripts in `src/`, `test/` and `tests/`, and resolves each import of an npm package in
  `node_modules/` as Node and the bundlers do (package.json's `exports` with the conditions `import`, `module` and
  `default`, and each `--condition` you add; then `module` and `main`). An import used only for its types is left.
- It copies only the files reached, into `vendor/<name>@<version>/`, with each package's licence files and each
  module's TypeScript declarations.
- It rewrites each import into the relative path of the vendored file (`../vendor/left-pad@1.3.0/index.js`).
- It records `vendor/claysong-vendor.json` (it ships): each package's name, version, licence, content hash and files,
  and what each rewritten import was, so the next run updates them and removes a package no longer imported. A folder
  of `vendor/` it did not make is never touched.
- It refuses Node's built-in modules (`node:fs`), native addons, a package exported only for `require`, files the game
  cannot load, and CommonJS that calls `require()`. CommonJS that requires nothing (`module.exports = ...`, UMD) is
  made a module.

Nothing is written unless all of it can be done. Result: `{"packages": [{"name", "version", "license", "sha256",
"files"}], "rewritten": [{"file", "from", "to"}], "removed": ["<name>@<version>"], "record":
"vendor/claysong-vendor.json"}`.

### pack

```text
Longshot.exe mod pack [folder] [--out FILE]
```

The mod's package, `<owner>.<name>_<version>.lsmod` in its folder (or `--out`): its shipped files in a zip. The mod is
checked first, as `check` checks it without `--types`, and a mod with a problem is not packed; then the package is read
back with the game's own archive reader, so a name or a size the game would refuse fails here. What ships: `mod.toml`,
`src/`, `vendor/`, a library's `mod.d.ts`, the mod's assets, data, README and licences; never tests (`test/`, `tests/`,
`*.test.ts`), `types/`, `node_modules/`, the npm and TypeScript project files or dot files ([packages](packages.md)).

Result: `{"id", "version", "file", "size", "sha256", "files": [...]}`; `sha256` is the mod's [content
hash](publishing.md#the-content-hash), the same for the folder and the package.

### anim

```text
Longshot.exe mod anim <file.gltf|.glb> [--out FILE] [--fps 30] [--loop] [--name NAME]
```

A glTF's named animations written as an animation file the game plays (`.anim.bfres`; [assets](assets.md)): `--out`
defaults to the glTF's name with `.anim.bfres`, `--name` (the name in the file's header) to that file's name, `--fps`
to 30. Keep the glTF beside the file under the same name: `check` makes the file again from it to see it is your own.

Result: `{"file", "size", "animations": [{"name", "frames", "bones"}]}`.

### skeleton

```text
Longshot.exe mod skeleton --model <ModelProjectName>.<FmdbName> [--out FILE.skeleton.gltf]
```

A model's skeleton from **your own copy of the game**, as a glTF to animate against ([assets](assets.md)): a node a
bone, with its name, its children and its rest pose (translation, rotation, scale), and no mesh. The model is the
copied actor's ModelInfo's `<ModelProjectName>.<FmdbName>` (`Model/<that>.bfres.zs` of your game), read where the
builder has your game's files (as [`data`](#data) reads them). `--out` defaults to `<model>.skeleton.gltf` here, and
must end in `.skeleton.gltf`: the file is made of your game's model, so **never commit or ship it**, and
[`pack`](#pack) leaves such files out.

Result: `{"file", "bones"}`.

### sites port

```text
Longshot.exe mod sites port [folder] --to IMAGE [--from IMAGE] [--write] [--json]
```

A mod's own hook sites (`sites.toml`: an [unsafe mod](unsafe.md)'s, or a built-in mod's in `game/mods/<name>`) found in
another game build, and with `--write` each found one's entry for that build added to its row (`builds.<build> = { fn =
"f_..." }`, after the row's last key). IMAGE is what a lift made of that build on this PC from your own dump: a folder
with `image.json` and `image.bin`, or the lift's work folder (`<work>/sa/image`). The table is read by the builder's own
reader, and each site is looked for in the build's code as the build looks for it, so a site found here is one the
build will find:

- **there**: its row has an entry for the build already;
- **found**: a signature finds it there once and its guards hold: its own, else another build's entry's (the `--from`
  build's first), whose offset, signature and guards the new entry then carries;
- **found with a longer signature**: with `--from` (the image of a build the site has an entry for), its code there,
  its signature's words then the words after them, up to 16, finds it once: written as the new entry's signature;
- **needs a person**: not there, or there several times.

A row that names one of the game's own sites is the game's table's to find, and left out. Nothing is sent anywhere;
the suggestion's words are your build's, so check them before you publish them. `--json` prints the result; the
command fails when a site is not found. Result: `{"build", "sites": [{"name", "ok", "function", "why", "suggest":
{"signature", "function"} | null}]}`.

### Screen effects: glslang

A screen effect's shader ([gfx](gfx.md)) is a `.glsl` file, and the game compiles it when the mod makes the effect
(keeping the result in its cache until the file changes): a mod ships the `.glsl` alone. `shaders` is the same compile
here, to see the errors before a start:

```sh
Longshot.exe mod shaders [folder] [--check]
```

`shaders` compiles every `.glsl` in the mod's folder (outside dot folders, `node_modules` and `dist`) as a fragment
shader into SPIR-V 1.0, with the compiler the game has inside (shaderc, glslang inside: nothing to install), and checks
each against the effect template as the game does. An error names the file and line. It writes the `.glsl.spv` beside
each (a look at the SPIR-V; `mod pack` leaves them out, and the game does not read them); `--check` writes nothing and
fails when a `.spv` there is not what its `.glsl` compiles to now.

Result: `{"files", "ok", "failed"}` (the `.glsl` files, `/`-separated, relative to the folder).

## publish

```text
Longshot.exe mod publish [folder] [--git] [--url URL] [--repo DIR --key FILE [--name NAME]]
Longshot.exe mod publish --new-key FILE
```

A release of the mod and its entry in a repo's index (`claysong-repo.json` v1: [publishing](publishing.md)). The mod is
checked first, as `check` checks it.

The release is one of two kinds:

- **A package release** (the default): the mod packed as `pack` packs it. The entry's `files` is the package's URL:
  `--url`, the file's own URL, or the folder it is served from when it does not end in `.lsmod`; with `--repo` and no
  `--url`, the folder the repo's other packages are served from.
- **A git pin** (`--git`): the mod's folder is in a git checkout, its work tree clean, and the entry pins the checkout's
  `HEAD`. The commit is fetched back from the checkout's `origin`, so it must have been pushed, and its files must be
  the folder's. The entry's `git` is that URL, the full commit id and the folder's place in the repository.

Either way the entry's `sha256` is the mod's content hash, `size` the package's bytes (a git release's: its shipped
files' bytes), and `api` and `permissions` the manifest's.

- **With `--repo DIR`** (a static repo's folder, served as it is): the release is added to the mod in the folder's
  `claysong-repo.json` (made when missing, named `--name` or the folder's name, its key yours), the package copied
  beside it, and the file signed with your key (`--key FILE`) into `claysong-repo.json.sig`. **A version can't be
  published twice**: one the repo has already is refused, as is a key that is not the repo's.
- **Without `--repo`**, the entry is printed: put it in a pull request to a git-based repo (one that keeps its
  `claysong-repo.json` in git, signed by its maintainer).

**Keys.** `--new-key FILE` writes a new Ed25519 key pair for your repo: the private key to `FILE` (a PKCS#8 PEM; keep
it private and backed up) and the public key, in base64, printed: the key players accept when they add your repo.
`--key` takes that PEM, one `openssl genpkey -algorithm ed25519` makes, or the 32-byte seed, raw or in base64. A lost
key means a new key, which every player must accept again.

Result: `{"id", "entry", "repo", "file"}` (`entry` a repo mod with this one release; `repo` and `file` the index and
the package written, `null` when none); with `--new-key`, `{"key", "file"}`.

## data

```text
Longshot.exe mod data [--out FILE] [--json] [--lists a,b] [--language L]
```

The game data reference, from **your own game**: the names of its actors, maps, items, flags, songs, sounds, messages,
models, textures and tables, which these docs never list (they are the game's data). It reads the game where the
builder has it: the version folder's RomFS index (a game built from a `.nup`), else its `romfs/` folder, else the game
input's when it is a dump's folder; with the game's own readers. It fetches nothing and writes nowhere but `--out`.

- Without `--json` or `--out` it says each list's count; `--json` prints the document; `--out FILE` writes it.
- `--lists actors,flags` takes only those lists (default: all ten). `--language` is the texts' language (an archive's
  code such as `USen`, or a language such as `en-US`; default: the game's).
- The document: `{"data": 1, "notice", "claysong", "made", "game": {"language", "languages"}, "lists": {name:
  [rows]}}`, each row an object with a `"name"`, each list sorted, so two runs on one game give the same lists.

**Never share it.** It carries a notice near its start: *"claysong mod data: made on this PC from the player's own game
(its names and texts). Keep it on this PC: never put it in a mod, a package, a repository, an issue or a chat."*
**`--out` inside a mod's folder is refused**, and `check`, `pack` and `publish` refuse a mod folder that holds a file
with the notice. With `--output json` the result is the document when `--json` is given, else `{"file", "counts"}`.

## Sources and the store

A player's mods come from **sources**: a repo (an index of many mods, signed), or a single mod (a git repository, or an
`.lsmod` at an HTTPS URL). What they are and how they are trusted is in [publishing](publishing.md); where installed
mods are kept is the [mod
store](https://git.upstream.invalid/ClaysongDev/Claysong/src/branch/main/docs/dev/reference/mod-store.md). These commands
are the operations the launcher and the game's Mods tab use ([the mod
operations](https://git.upstream.invalid/ClaysongDev/Claysong/src/branch/main/docs/dev/reference/mod-ops.md)): with
`--output json`, each result is the operation's.

| Command | What it does |
|---|---|
| `source add <url> [--path DIR] [--follow-branch] [--accept-key KEY] [--yes]` | Shows what the URL is (a repo or a single mod, its name, its key, its mods); with `--yes` adds it. `--path`: a single mod in a sub-folder of a git repository. `--follow-branch`: a single git mod's default branch offered too, as a pre-release. `--accept-key`: a repo's new key accepted |
| `source list [--refresh]` | The sources in your order (refreshed: fetched again), the [default repo](publishing.md#the-default-repo) among them unless you removed it; a source never fetched yet is fetched first |
| `source refresh [url]` | One source fetched again, or every one: the sources list (only the one named) |
| `source remove <url>` | A source removed (its installed mods stay); the default repo, once removed, stays removed until added again |
| `source order <url>...` | Your order of the sources, every one once: the first that offers an id is the one used |
| `search [words] [--tag T]... [--sort relevance\|name\|updated] [--page N] [--per-page N] [--source URL] [--unsafe] [--fits]` | The mods the sources offer. Mods of the unsafe tier are left out unless `--unsafe`; `--fits`: only those whose newest release fits this game's API |
| `tags [--source URL]` | The tags and categories the sources' mods have, each with how many mods |
| `details <id> [--source URL]` | A mod's releases (each with its tier, fit, licence, dependencies, withdrawn), readme, licences and vendored packages |
| `install <id> [--version V] [--source URL] [--sha256 HASH] [--plan]` | A mod into the store and the profile (newest by default), with every required dependency the profile lacks. `--plan`: only what it would fetch |
| `update [id] [--refresh]` | One mod, or every one with an update (a pinned mod stays) |
| `pin <id> <version>`, `unpin <id>` | A mod kept at a version (installed at it first), or let move again |
| `enable <id>`, `disable <id>` | A mod of the profile switched on or off (`profile.json`, in place, under its lock), by the Mods tab's rules |
| `order <id> --up\|--down\|--to N` | A mod moved in the profile's load order (system mods stay first) |
| `remove <id \| mods/folder> [--all-profiles] [--keep-files]` | A mod out of the profile (or of every profile); a mod of your own has its files in `mods/` deleted unless `--keep-files` (a folder that the game lists under another id, or that holds another mod, is kept). A folder of `mods/` that no entry names is deleted the same way |
| `installed` | Every mod the next start sees, as the game reads it, with its updates and pins ([below](#what-the-game-will-do)) |
| `show <id>[@version]` | A version in the store: its files, source, hash and dates, and its other versions |
| `add <file.lsmod \| file.zip \| folder> [--plan] [--replace]` | A mod of your own copied into the profile's `mods/`. Over a mod of the same id it is refused without `--replace`, and a replace with other files drops the old mod's grants. `--plan`: only what it would add |
| `import <folder \| file.zip> [--name NAME]` | Emulator mods (bare `romfs/`, `exefs/`, up to four folders deep) converted once into mods in the profile's `mods/`. `--name`: the one mod's name |
| `emulators` | The emulators on this PC (Eden and its forks, yuzu, suyu, sudachi, citron, torzu, Ryujinx) and their mods for this game, for `import` |
| `gc [--dry-run]` | The store's versions no profile uses removed (each mod's previous version kept 14 days) |

A `.zip` is read by the game's own archive rules: no entry out of its folder, no symlink, the size caps.

Trusting a mod's permissions always goes through the builder's own confirmation window, whoever asks. `show`'s result is
`{"id", "version", "hash", "source", "installed", "last_used", "keep", "size", "files": [{"path", "size", "blob"}],
"missing", "versions"}`.

### The results a launcher reads

With `--output json` these are stable: keys are only ever added. `null` is a value not known.

- A release's **tier**: `risk` (`low`, `medium`, `high`, `unsafe`: its riskiest permission; one the schema does not
  have counts as `unsafe`), `unsafe` (bool), `replaces_game_files` (bool: it ships `romfs/`). Its **fit**: `fits`
  (bool, or `null` for a 0.x API release that gives no `api_minor`), by the loader's rule against `game_api`.
- `search`: `{"mods": [{"id", "name", "summary", "description", "source_code", "tags", "categories", "icon", "source", "from_repo", "latest": {"version",
  "api", "sha256"}, "installed", "clash", "risk", "unsafe", "replaces_game_files", "fits", "licence"}], "total", ...}`, the
  tier, fit and licence the newest release's.
- `details`: the mod's `id`, `name`, `summary`, `description`, `source_code`, `manifest`, `readme`, `icon`, `screenshots`, `source`, `from_repo`,
  `licences`, `vendored`, `clash`, `categories`, `game_api`, the newest release's `risk`, `unsafe`,
  `replaces_game_files`, `fits`; and `versions`: `[{"version", "api", "api_minor", "sha256", "size", "permissions",
  "git", "files", "prerelease", "dependencies", "licence", "withdrawn", "risk", "unsafe", "replaces_game_files",
  "fits"}]`. A withdrawn release is never the newest, an update or a dependency.
- `tags`: `{"tags": [{"name", "mods"}], "categories": [{"name", "mods"}]}`, by name, lower case.
- `install --plan`: `{"plan": [{"id", "version", "sha256", "source", "needed_by"}], "missing": [{"id", "needs", "range",
  "why"}]}`, what is needed first; `needed_by` is `null` for the mod asked for. `install`: `{"id", "version", "sha256",
  "code", "dependencies": [plan entries]}`; a missing dependency stops it before anything is fetched (`not_found`).
- `installed`: [what the game will do](#what-the-game-will-do), below. `pin`: `{"id", "pinned", "moved"}` (`moved`: the update
  it made, or `null`); `unpin`: `{"id", "was_pinned"}`.
- `enable`, `disable`: `{"id", "on", "changed", "code", "restart"}`. Refused, with these codes (`set_mods` too):
  `system_required` (a required system mod switched off), `system_not_loaded` (a system mod this build lacks),
  `not_found`, `needs_trust` (switched on while its code or unsafe permissions wait for the player's acceptance).
- `order`: `{"id", "from", "to", "order"}`, places from 1, `order` the ids as they now are; `system_mod` for a
  system mod.
- `allow <id> --yes --sha256 HASH [--permissions a,b]` (a launcher that showed its own prompt): `{"accepted": true}`,
  written as the window's Accept writes it; `content_changed` when the files are not `HASH` now.
- `add --plan`: `{"id", "version", "sha256", "replaces", "same_content", "code", "permissions"}`. `add`: `{"id",
  "version", "sha256", "replaced", "grants_dropped", "code", "restart"}`.
- `import`: `[{"id", "sha256", "left_out", "code", "restart"}]`.
- `remove`: `{"id", "profiles", "deleted"}`; for a folder no entry names, `{"id": null, "path", "profiles": [],
  "deleted"}`.
- `emulators`: `{"emulators": [{"name", "data_folder", "mod_folders", "problem"}], "mods": [{"emulator", "name",
  "folder", "source", "enabled", "code", "romfs_files", "romfs_bytes", "patches", "modules", "cheats", "already"}],
  "looked"}`; `enabled` is the emulator's own switch, `already` the profile's `mods/` folder with the same files, or
  `null`.
- `source refresh`: the `source list` array.

A repo's `claysong-repo.json` may give a release `dependencies` (as `mod.toml` writes them), `licence`, `withdrawn`,
`api_minor` and `replaces_game_files`, and a mod `categories`.

### What the game will do

`installed`, `resolve`, `build-state`, `settings` and `languages` say what the profile's next start makes of its mods, read by the
game's own loader (its manifest reader, resolver, trust and the build's lists) without the game, and they write nothing
but what `settings --set` and `--reset` change. A launcher shows them and keeps no copy of the game's rules.

| Command | What it does |
|---|---|
| `installed` | Every mod the next start sees: the profile's (its `mods/` and the store's), Claysong's built-in ones, then the profile's entries whose files are not there |
| `resolve [--on ID]... [--off ID]...` | The load order at the next start, why each mod that is on does not load, and where each one's dependencies stand; with `--on` and `--off`, as if those mods were switched so (a preview: nothing is written) |
| `build-state` | The code and ExeFS patches the last build put into the game, against what the mods have now |
| `settings <id> [--set KEY=VALUE]... [--reset [KEY]...] [--user DIR]` | A mod's declared settings with their values; `--set` and `--reset` (every key, or those named) change them as the Mods tab does |
| `languages` | The Game language row's choices at the next start: `{format, game, chosen, languages, left_out}`, `languages` the game's 16 then each [game language](i18n.md#game-languages) a mod that is on adds, each `{id, name, base, mod}` (`mod` null for the game's; `id` is what the settings' `game_language` holds), `chosen` that line as written (null for none), `left_out` each mod's language the game leaves out with why. A launcher's own Game language lists these rather than a list of its own |

They read the game folder the profile's next play uses: `builds/<stamp>` of the version folder for the profile's code
mods, else `builds/default` (`game.built` is `false` when the code mods have no build yet: everything with code waits
for one). What the game knows only while it runs is not decided: the API features its build has (`requires`), its game
build (`game.builds`), and its release when the version folder has no `claysong_version.txt`.

Each result is a document with `"format": 1`; within a format, keys are only ever added. `game` is `{"profile",
"version_dir", "folder", "stamp", "built"}`, or `null` while the profile is not set up: its `profile.json` names no game
files yet (no `"game"`). The commands answer all the same, for what they can without the game: `installed` lists the
profile's mods and Claysong's built-in ones, `resolve` the load order of those. While no game folder is built for the
profile's next start, each built-in mod (from the build's own table: no folder of the game is read) is `installed`'s
state `not-built` ("not built yet": it comes with the game's build at the next Play), with no `load_order`; a built-in
script mod's `version` and `manifest` are then `null`. Only `build-state` needs the game: on a profile not set up it
fails with the code `no_game` (exit status 1).

- `installed`: `{"format", "game", "list", "skipped", "mods": [...]}` (the mod operations' `installed` too: the
  game's Mods tab, `serve` and the command line read the same document), `mods` in the list's order (the system mods
  first). `list` is the list file's own state, `{"state", "path", "old_lists"}`: `state` `profile` (the profile's
  `profile.json`, the one list the game reads), `none` (no profile, or no `profile.json` yet) or `not-a-list` (one the
  game cannot read as a list: every mod is on); `old_lists` the lists from before profiles the game folder still holds
  (`mods.json`, `claysong_mods.txt`), which neither the game nor the build reads. `skipped`: the entries of `mods/` left
  out by name (a `-` or `_` first), `[{"path", "why"}]`. Each mod: `{"id", "name", "version", "kind", "system",
  "native", "required", "on", "live", "folder", "state", "why", "load_order", "manifest", "manifest_problem",
  "code_hash", "trust", "warning", "build", "content", "in_profile", "sha256", "source", "pinned", "update", "path"}`.
  - `system`: one of Claysong's built-in mods. `required`: a built-in mod the player cannot switch off (a launcher
    shows its switch on and locked; switching it off answers `system_required`). Every other built-in mod switches as
    the player's own do, its switch kept in `profile.json`, and `on` is that switch.
  - `in_profile`: `profile.json` has an entry for it. `content`: what it brings, `{"romfs_files", "romfs_more",
    "cheats", "exefs_patches", "modules"}` (`romfs_more`: past 100000 files, not all counted; `cheats` the headers of
    its `cheats/` files, a mod of the emulators' layout).
  - `kind`: `system`, `dev`, `files` (the emulators' layout), `source` (from the store) or `manual` (the profile's
    `mods/`). `state`: `off`, `broken`, `not-loaded`, `held`, `loads` (its files alone), `starts` (its script), or
    `missing` (an entry whose files are not there) or `not-built` (a built-in mod, while the game is not built). `why`: the Mods tab's reason. `load_order`: its place among the
    mods that load (from 0), else `null`.
  - `manifest`: the game's reading of its `mod.toml`, every default filled in: `{"id", "name", "version", "author",
    "licence", "runtime", "entry", "content", "api", "builds", "permissions": {"required", "optional"}, "net", "ipc",
    "exports", "dependencies": [{"kind", "id", "range"}], "requires", "claims", "reads", "replaces", "multiplayer",
    "saves", "saveFlags": [{"id", "kind", "default", "min", "max"}], "defaultLanguage", "sites", "settings", "switch"}`.
    `reads`: the other mods' settings it reads, `"<mod>:<id>"` (with the permission `settings.read`). A dependency's `kind` is `required`, `optional`, `hidden`, `incompatible` or `unordered`, its `range` `>= 1.2.0` or
    `*`. `switch` is how the player switches it: `{"system", "enabled", "required"}`, `enabled`
    `always` or `with-mods` (a system mod) or `player`. `settings` are as `settings` gives them, without values. It is
    `null` when its `mod.toml` is refused, and `manifest_problem` is then `{"field", "text"}`, `field` the top-level key
    at fault (`""` the file itself).
  - `code_hash`: the hash of its own code (its `sites.toml`, and with `exefs` its ExeFS patches), `null` without.
    `trust`: `{"accepted", "asks", "observe_only", "unsafe": {"required", "granted", "missing"}}`: `accepted` its code
    is what the player accepted (or it has none, or needs no acceptance); `asks` the game holds it until the player
    accepts `warning`, the text the Mods tab shows (`null` when it asks nothing); `observe_only` its code is its
    `sites.toml` alone under `hooks.observe` alone, taken with no acceptance and no warning
    ([observe-only](unsafe.md)). A system mod is accepted and granted what it lists.
  - `build`: as `build-state` gives it.
  - `sha256`, `source`, `pinned`, `update`, `path`: the profile's entry, as the mod operations' `installed` has them
    (`null` for a mod the profile has no entry of). `pinned` is the version it is pinned at, and a pinned mod's
    `update` is `null`.
- `resolve`: `{"format", "game", "switched", "order", "off", "needs"}`. `switched`: `--on` and `--off` as
  `[{"id", "on"}]` (`[]` without them); a mod the profile has no entry of is read as if it had `{"id", "on"}`. `order`: the ids that load, in load order. `off`: each mod
  that is on and does not load, `{"id", "reason", "other", "text"}`: the resolver's reason (`not-installed`,
  `version-not-installed`, `api`, `claysong`, `dependency-missing`, `dependency-disabled`, `dependency-failed`,
  `dependency-version`, `incompatible`, `claim`, `cycle`) or the loader's own (`broken`: its `mod.toml` is refused or
  two copies claim its id; `held`: its code waits for its warning or a build); `other` the mod, feature or claim it
  names; `text` the Mods tab's words. `needs`: by id, for each mod that is on, its dependencies on other mods,
  `[{"dep": {"kind", "id", "range"}, "state", "have"}]`, `state` `loads`, `wrong-version`, `missing`, `off` or
  `wont-load` (on, and does not load itself), `have` the version that loads, else the newest there.
- `build-state`: `{"format", "game", "rebuild", "mods"}`. `rebuild`: the mods that are on whose code waits for a build
  (the Mods tab's Restart to apply). `mods`: each mod with code, ExeFS patches or code modules, `{"id", "on", "code",
  "held", "needs_build", "exefs", "modules"}`: `code` `none`, `system`, `asks`, `waits` (accepted, not in the build as
  it is now), `left` (the build left it out: `held` says why) or `built`; `exefs` `{"files", "built", "waiting",
  "other", "bad", "note"}` or `null`; `modules` `[{"file", "state", "note"}]`, `state` `built`, `waits` or `left`;
  `needs_build` a build would change what it has in the game.
- `settings`: `{"format", "id", "version", "settings", "changed"}`, `changed` the keys `--set` and `--reset` gave. Each
  setting: `{"id", "type", "label", "help", "default", "store", "scope", "restart", "place", "presetExempt",
  "shownIf", "lockedBy", "hints", "defaultText", "secret", "value", "text", "is_default", "editable"}` and its type's own (`options`;
  `min`, `max`, `step`, `unit`; `maxLength`). `store` is `options` (a line of the player's settings file: the profile's
  `settings/settings.toml`, under the mod's id), `run`, or its scope's (`global`, `profile`, `save`: the mod's settings store in the game's user
  folder); `place` is `{"tab", "section", "after", "before", "order"}` or `null`. A choice setting's `value` is
  the index of its option (0 for the first), and `text` is that option's label, read-only; every setting's `text` is
  its value as the menu shows it. A `--set` value is JSON (`true`, `3`, `"#ff0000"`, `{"key": "F1", "pad": null}`),
  else text; a choice takes the same form as its `value`, the option's index (`--set mode=1`), never its label. Refused: `bad_args` (not one of its values), `not_found`,
  `refused` (a setting of scope `save` follows the save slot; one of `store` `run` lives for a run alone), and
  `game_running` while the game plays the profile: the game's own Mods tab and Insert menu edit its settings live,
  holding them in memory and writing them over a change made beside it, so a running game's settings are changed
  there. `--user DIR`: the game's user folder (default the one the game chooses: `%APPDATA%\Claysong`,
  `$XDG_DATA_HOME/claysong` or `~/.local/share/claysong`).

## serve

```text
Longshot.exe mod serve
```

The mod operations as JSON lines on stdin and stdout, for a launcher that keeps one builder open: `{"id": N, "op":
"...", "args": {...}}` in, `{"id": N, "ok": true, "result": ...}` or `{"id": N, "ok": false, "code", "text"}` out, and
the events (`progress`, `done`, `profile_changed`) as they come. The protocol is [the mod
operations](https://git.upstream.invalid/ClaysongDev/Claysong/src/branch/main/docs/dev/reference/mod-ops.md).

## where and doctor

```text
Longshot.exe mod where [--socket ADDR]
Longshot.exe mod doctor [--socket ADDR]
```

`where` says where the builder keeps what a mod author looks for: the profile and its `mods/`, the game input, the
built game, its program and its log (`logs/claysong_log.txt`), the cache and the store, the control bridge's address,
and whether a game answers there. Result: `{"profile", "profile_mods", "game_input", "game", "exe", "log", "cache",
"store", "bridge", "running"}` (`running`: the bridge's `status`, or `null`).

`doctor` says the same as checks, each with what to do: the built game and a profile are needed (exit 1 when one is
missing); a running game is a note. Its result adds `"checks": [{"what", "ok", "fix"}]`.

## The running game

<!-- the running game's commands -->
```text
Longshot.exe mod status
Longshot.exe mod log [id] [--lines N] [--follow]
Longshot.exe mod reload [id]
Longshot.exe mod restart [id] [--timeout S]
Longshot.exe mod relaunch [--timeout S]
Longshot.exe mod eval <code> | -f FILE [--id ID] [--timeout S]
Longshot.exe mod shot [PATH] [--after FRAME] [--timeout S]
Longshot.exe mod press <BUTTONS> [--frames N] [--at N] [--exclusive | --no-exclusive] [--no-wait] [--timeout S]
Longshot.exe mod stick <L|R> <X> <Y> [the same options]
Longshot.exe mod sequence <SCRIPT|FILE> [--units frames|hos] [the same options]
Longshot.exe mod release [--all]
Longshot.exe mod wait <EVENT> [--frames N] [--frame N] [--state S] [--map NAME] [--timeout S]
Longshot.exe mod teleport [INDEX|MAP] [--arrive S] [--no-wait] [--timeout S]
Longshot.exe mod age [child|adult] [--arrive S] [--no-wait] [--timeout S]
Longshot.exe mod option get [NAME] | option set NAME VALUE
Longshot.exe mod saves
Longshot.exe mod slots [--thumbs DIR]
Longshot.exe mod watch [--events LIST] [--every N] [--log TEXT] [--flags LIST] [--changes] [--count N]
Longshot.exe mod mem read ADDR SIZE [--format hex|base64|u8|u16|u32|u64|f32] | mem write ADDR HEX
Longshot.exe mod quit
Longshot.exe mod raw <JSON> [--timeout S]
```

These talk to the game [`run`](#run) started, over its control bridge (a local socket the builder listens on for the
game; [the protocol](https://git.upstream.invalid/ClaysongDev/Claysong/src/branch/main/docs/dev/reference/control-bridge.md)).
They are the bridge's one command line: the developers' `scripts/longshot_ctl.py` hands its commands to these (the
builder of its run, else on Linux the one listening at the socket, else `CLAYSONG_BUILD`'s, else `longshot-builder` on
`PATH`). Each takes
`--socket ADDR` for another game's bridge (default `HOS_CONTROL`, else `run`'s own). A mod's `id` is the one given, else
the `mod.toml` of `--mod DIR`, else of the folder you are in. With nothing answering they fail with `no_game`; a refusal
of the game keeps its code (`refused`, `busy`, `timeout`...) as `--output json`'s `error.code`. `mod help` lists them.

| Command | What it does |
|---|---|
| `status` | The game (frame, frame rate, state, window, map, version, its snapshot) and each mod's state, faults and last fault, and a question of a mod's that waits for the player |
| `log` | A mod's last lines (50, `--lines`); `--follow` prints the new ones as they come until the game closes |
| `reload` | A folder mod loaded again, at the game's next frame (the game does it by itself when a file changes); it keeps its `dev.keep` values |
| `restart` | A folder mod started again from its entry, in a new runtime (its `dev.keep` values gone) |
| `relaunch` | The game itself started again by its builder (it reads `mod.toml` again); waits until the game started again answers (`--timeout`, 120 s) |
| `eval` | Code run in the mod's own runtime, with its grants and budgets, as a module whose imports are the mod's; its default export printed as JSON, then its log lines and its error. Only with `run --eval`, for a folder mod that is no system mod and is granted nothing of the unsafe tier |
| `shot` | A PNG of the next present (or the first after `--after`): at `PATH`, else in `shots/` beside the socket. The game writes it in its own `temp/` under a name of the command's, which moves it |
| `press`, `stick`, `sequence` | Buttons (`"A"`, `"A+B"`, `"ZL+LUP"`) or a stick (x and y from -1 to 1) held for N frames (8), from `--at` frames on; or steps: `HOS_INPUT_SCRIPT`'s text (`0:A/8,60:A/8`, in seconds and milliseconds with `--units hos`), or a file of it or of JSON steps (`[{"buttons": "A", "at": 0, "frames": 8}]`). `--exclusive` leaves the player's own devices out meanwhile; `--no-wait` answers once queued |
| `release` | This client's queued inputs let go; `--all`, everyone's |
| `wait` | Until an event: `in_play`, `present` (`--frames`), `frame` (`--frame`), `state` (`--state boot\|intro\|menu\|loading\|play`), `loading_start`, `loading_end`, `change`, `map` (`--map`); `--timeout` 60 s |
| `teleport`, `age` | The debug teleport to a destination's index or map (none: the destinations), the Debug tab's Switch age (none: the other age); `--arrive S` then waits for the map (`age`: the reload's end) |
| `option` | The Insert menu's settings: all, one, or one set (`VALUE` a number, `on` or `off`) |
| `saves`, `slots` | The save folder the game uses; its slots (`*` the newest, Continue's), `--thumbs` writing their pictures as `slot_NN.jpg` |
| `watch` | Events as they come (`present`, `state`, `log` with `--log TEXT`, `map`, `game` with `--flags` and `--changes`), every `--every` presents, `--count` of them; with `--output json` one JSON line each |
| `mem` | Guest memory read or written (the game started with `HOS_CONTROL_MEM=ro` or `rw`) |
| `quit` | The game closed |
| `raw` | One request of the bridge's protocol (`'{"cmd": "status"}'`), its reply printed |

Result: the bridge's reply (`status`: its reply with `mods`, the mods' reply, beside its own fields; `shot`: `path` is
where the picture is, `game_path` where the game wrote it; `slots`: the slots).

## allow

```text
Longshot.exe mod allow [id] [--grant PERMISSION]...
```

A mod of the profile trusted as the game's Mods tab asks it: the builder's own window shows the mod (its version,
source, content and code hashes, code files and permissions), and **only the player's Accept** writes anything. Its
code is accepted and the unsafe tier its `mod.toml` requires granted; each `--grant` is one more permission it
declares, granted on Accept too. A coding agent cannot answer the window. Exit 1 when the player declines. Result:
`{"accepted"}`.

## What the builder's tools do not do yet

The game binary's old `claysong mod` (and Node's `claysong-mod` before it) had commands the builder has not taken over:
`lint` (part of `check`). `claysong mod ...` on the game's exe now says to use `Longshot.exe mod`.
