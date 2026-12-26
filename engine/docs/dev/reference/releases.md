# Releases

How Claysong is versioned, released and delivered to players. A release is made by pushing a tag: CI checks the
number, builds `longshot-builder` for each platform, signs and publishes. There are no release pull requests, no release branches and no
changelog file.

The Claysong Launcher is released the same way from its own repository,
[ClaysongDev/ClaysongLauncher](https://git.upstream.invalid/ClaysongDev/ClaysongLauncher), with its own numbers (from
`v1.0.0`) and the same `release.py`. This page covers Claysong.

`release.py` is Tooling's ([scripts/release.py](https://git.upstream.invalid/ClaysongDev/Tooling/src/branch/main/scripts/release.py)):
run it from this repository's root as `python -I ../Tooling/scripts/release.py`. CI clones Tooling at the commit
[`.tooling-rev`](../../../.tooling-rev) names, `main`'s for a tag's checks: a change to the release is a Tooling pull
request, then one here that moves `.tooling-rev` to its commit.

## What a release is

One Forgejo release of ClaysongDev/Claysong: a tag, a page with the notes, and these files.

| File | What it is |
|---|---|
| `longshot-builder-<v>-linux-x64`, `longshot-builder-<v>-windows-x64.exe` | the builder, one self-contained program per platform (about 162 MB and 99 MB): the sources it builds the game from (`host/`, `gpu/`, the `third_party/` and assets the build reads, `VERSION`), the prebuilt third-party objects and the build tools, in one pack appended to the program after it is linked ([what it carries](builder.md#what-a-release-carries)) |
| `longshot-builder-<from>-to-<v>-<platform>.zst-patch` | a delta to it from each of the channel's last 5 releases, and a nightly's from the latest stable with the platform's file too (a player on a stable who switches to nightlies): `zstd --patch-from=<that release's file> --long=30`, about 760 KB for a one-file change |
| `longshot-builder-<v>-<platform>.json` | the manifest: the full file's name, size and SHA-256, and each delta's, with the file it applies to |
| `longshot-builder-<v>-<platform>-recomplauncher.zip` | for [RecompLauncher](#recomplauncher): the same program, as `Longshot.exe` (made a windowed program) or `Claysong`, and `recomplauncher.json`, stored |
| `SHA256SUMS`, `SHA256SUMS.sig` | each file's SHA-256 (`sha256sum` format), and its signature by the release key |

A release carries no game and no Vulkan back end: the player's own build compiles the back end from the sources for
their PC. A release's files never change: a fix is the next version. Never put game files, keys, builds or anything
made from a dump in a release ([CONTRIBUTING.md](../../../CONTRIBUTING.md#the-rule-with-no-exceptions)).

Players build through the Claysong Launcher only. It follows a channel and installs a new `longshot-builder` by asking
the builder it has: [`longshot-builder fetch`](build.md#fetch-a-version) checks the signature, then applies a delta from
a version the launcher keeps when the manifest lists one (or a chain of them, below), checking the result against the
full file's SHA-256, or else downloads the full file. The launcher updates itself. Claysong's release pages therefore open with links to the launcher of the same channel and tell players
not to download the files below.

## Versions

Claysong follows [Semantic Versioning](https://semver.org/) from `v3.0.0` (earlier numbers are Upstream's). One
version covers the game, the Vulkan back end and `longshot-builder`: they are built from one commit.

| Channel | Tag | Made by |
|---|---|---|
| `stable` | `vX.Y.Z` | a maintainer's tag on a tested nightly's commit of `main` |
| `nightly` | `nightly-<count>-<8 hex>` | every push to `main` that brings something for the notes |

A nightly's count is the number of commits since the fork (`e2a4d45`, "Rename the project to Claysong"). A build from a
checkout is named by `git describe --tags --always --dirty` (or `unknown`). It is on no channel, and never offered as
an update.

### The number a tag must have

Pull requests are squash-merged with Conventional Commit titles, so the commits on `main` say what changed.
`release.py check-tag` (CI's first step) refuses a tag lower than they call for:

| Since the last stable, a title with | The next version is at least |
|---|---|
| `!` after the type or scope, or a `BREAKING CHANGE:` footer | the next major: `v4.0.0` after `v3.2.1` |
| `feat` | the next minor: `v3.3.0` |
| `fix`, `perf` or any other type | the next patch: `v3.2.2` |

It also refuses a tag that isn't `vX.Y.Z`, isn't on `main`, or isn't above every release there is. An old release
candidate tag (`vX.Y.Z-rc.N`) is on no channel.

### What the version protects

The public surface is the command line of `longshot-builder`, `longshot-builder --output json`'s events and
error codes ([builder events](build-events.md)), the `RX_` and `HOS_` switches, `longshot_options.ini`,
`claysong_env.txt`, the files a build writes into a game folder (`claysong_version.txt`,
`claysong_build.json`, `longshot_romfs.idx`), the version folder's layout (`builds/`, `cache/`, `profile/`), the keys of
`profile.json` the builder reads (`game`, `upscalers`), the game's channel to its builder (`CLAYSONG_BUILDER_CHANNEL`), saves, the release files' names, the manifest's format, `SHA256SUMS` and the format of
`claysong_log.txt`. C sources and internal headers are not an API.

### Where the version shows

| Place | Comes from |
|---|---|
| `claysong_log.txt`'s first line and the Insert menu | the compile (`builder/crates/build-compile/src/generated/version.rs`): `CLAYSONG_VERSION`, then a `VERSION` or `version.txt` file, then `git describe --tags --always --dirty --match "v[0-9]*"`, else `unknown` |
| `longshot-builder` and its files | the release workflow's version name (`VERSION` in the pack it carries, and the files' names) |
| `claysong_version.txt` in a game folder | the same release name, written by the build's finish |

The compile also appends a fingerprint of the sources (`host/`, `gpu/`, `builder/crates/`), `(source 1a2b3c4d)`, which
tells two builds of one version apart.

## The release workflow

[ClaysongAdmin/Release](https://git.upstream.invalid/ClaysongAdmin/Release)'s [`claysong.yml`](https://git.upstream.invalid/ClaysongAdmin/Release/src/branch/main/.forgejo/workflows/claysong.yml) makes the releases. Every 5 minutes it looks for a nightly of
`main` to make (5 minutes after the last of a few merges, hourly while they keep coming); a stable is tagged here, then
run there by hand with its tag and **publish** on:

| Job | What it does | Run by |
|---|---|---|
| The version | names the version: a tag is checked; a push gets the nightly name, after waiting for more merges and only when it brings something for the notes | `release.py check-tag`, `nightly-age`, `nightly-news`, `nightly-name` |
| longshot-builder (Linux) | builds [`longshot-packager`](../../../builder/crates/claysong-packager/README.md), the job's tool, for itself (`scripts/longshot_builder.py packager`: the release profile, never shipped); checks `tools.lock` has every tool the packs carry and every line's archive is in Claysong's store with its size and SHA-256 (a release uploads no tool, and stops on a line whose archive isn't there: [bumping a tool](#bumping-a-tool)); compiles the program it ships once (the dist profile, linked by tools.lock's clang against its sysroot, glibc 2.35, the game's floor; `scripts/longshot_builder.py url-tools` fetches both first, each checked by its size and SHA-256), which carries nothing yet; installs `tools.lock`'s linux-x64 tools, builds the third-party objects, builds the game's Rust from the same tree with the pinned Rust (`scripts/longshot_builder.py game-rust`), packs the sources, objects, RenHDrum, that library (at `longshot-rs/prebuilt/linux-x64/`, which a build of the carried tree alone links) and tools (`release sources`, taking each member that did not change from the last release's pack), and appends the pack to a copy of the program, the release's file (`release attach`, read back; its headers then checked); then starts a player's build's dry run from that file, makes the stamps, the deltas from the channel's last 5 releases and a nightly's from the latest stable (their full files through the server's LAN address; fewer than 5 while more releases have the platform's files is a warning, and so is the latest stable's file that could not be had, though no stable with it yet is not) and the manifest, zips RecompLauncher's file and uploads all of it. Only the release's own caches are restored ([ci](ci.md#the-releases-cache)) | *Linux*: `scripts/longshot_builder.py packager`, `build`; `longshot-packager tools check`, `tools check --require`, `tools install`, `release last-objects`, `compile --third-party-objects`, `scripts/longshot_builder.py game-rust`, `release sources`, `release attach`, `scripts/longshot_builder.py check`, `longshot-packager release dry-run`, `release files` (which runs `fetch-bases`, then `deltas`), `release recomplauncher` |
| longshot-builder (Windows) | the same for windows-x64, beside the Linux job, not after it: it builds its own `longshot-packager` for its Linux runner, cross-builds the program it ships once, on Linux with llvm-mingw's Linux build, attaches its pack and checks it under Wine. The dry run of a player's Windows build is the packager's own `compile --dry-run` (the builder's code, from the same commit) over the pack's tree, unpacked | *Windows*: `scripts/longshot_builder.py llvm-mingw`, `packager`, `build`, `check`; `longshot-packager tools`, `release last-objects`, `compile`, `scripts/longshot_builder.py game-rust`, `release sources`, `attach`, `unpack`, `dry-run`, `files`, `recomplauncher` |
| Sign and publish | compiling nothing: checks every platform's files are there (RecompLauncher's zips too), writes and signs `SHA256SUMS`, checks the signature with the key the launcher trusts, writes the notes, uploads everything to a draft and publishes it; a nightly also deletes the nightlies past the newest 20 that are 5 days old or more | `release.py sums`, `sign`, `verify`, `notes`, `publish`, `prune` |

- **The two build jobs depend on the version alone**, and each runs on whichever release runner is free
  (`trusted-build`), with that runner's own cache.
- **Drafts make a release appear at once.** Until the last step no launcher sees it; a failed run leaves a draft, which
  a run of the same tag by hand reuses.
- **A release builds only what it ships, and its packager.** Every file carries its version, so a tag always builds again. The Vulkan
  back end's build checks (Linux and Windows, without and with AMD FSR 4), which ship no file, are `ci.yml`'s
  `renderer` job on the pull requests that touch the renderer and on every push to `main`
  ([ci](ci.md#what-a-pull-request-runs)).
- **Every job runs on Linux.** The Windows files are cross-built; what only Windows can check is a
  [Windows tester's](#windows-tester).
- **The third-party objects come from the last release where they can.** Before compiling them, each build job runs
  `longshot-packager release last-objects`: the channel's newest release with the platform's file (up to 3 tried,
  newest first) has its `SHA256SUMS` checked against `SHA256SUMS.sig` with the keys the builder trusts, as a player's
  update checks it, then its full file by the SHA-256 the signed sums give, and only then is its pack read (appended,
  or compiled in by a release from before) and its `tree/third_party_objects` member written out, each file checked.
  `compile --third-party-objects` takes from that set (`CLAYSONG_THIRD_PARTY_OBJECTS`) each object whose key is this
  build's: the compiler's identity, the flags, the source and every header it read, the same key a player's build takes
  a prebuilt object by. Those objects are the last release's bytes, so the pack's member, and the deltas, stay as they
  were; any object whose inputs changed is compiled. Nothing to be had (no such release yet, a list that doesn't
  answer, a signature that doesn't check) is said (a warning when something is refused), and every object is compiled.
  This keeps the rule that nothing a release ships comes from a cache: the objects taken are a published release's own,
  signed with the release key and checked before a byte of them is used, never a runner's cache that anyone could
  have written.
- **The pack's members that did not change come from the last release too.** `last-objects` keeps that release's whole
  pack (`<out>/sources.pack`), read from the file its signed sums named, and `release sources --reuse` takes from it
  each member whose key is this build's: every member of a release's pack ends with a zstd skippable frame holding the
  SHA-256 of its raw bytes and of what compressed them (the zstd program's `-V` and its arguments, `MEMBER_ZSTD`), and
  one is taken only when that key is this member's and its frame, decompressed, is this member's raw bytes, compared
  whole. Those are the bytes compressing it again would give, so the pack is the same either way; the tools (llvm,
  the sysroot, headers, ffmpeg, SDL), most of its bytes, change only with `tools.lock`. The rest are compressed several at
  once, one single-threaded zstd each, as many as the runner's threads, and put in the pack in their order, so the
  bytes are those of one after another. The first release after the key frames came has none to take from (its last
  release's members carry no key) and compresses all of them, about 8 minutes on the release runner; after it, a
  release that changes no tool compresses its source members alone. Nothing to be had (no pack kept, one that can't be
  read) is said, and every member is compressed.
- **The program ships without debug info.** The dist profile (`Cargo.toml`: thin LTO, 16 codegen units) generates
  none (`debug = false`) and strips what the standard library brings (`strip = "debuginfo"`); the symbols stay, so a
  panic's backtrace names its functions, without files or lines.
- **The build jobs' artifacts are zipped stored** (`compression-level: 0`): what `dist/` holds is compressed already.

## Making a release

You need maintainer rights to push tags, the remote `forge` (set up by Tooling's `forge.py login`), and the full
history (`git fetch --unshallow --tags` in a shallow clone). Tooling's release script
(`/claysong:release stable`) does these steps and writes the page's "What's new".

```sh
export GIT_CLIFF=$(python -I ../Tooling/scripts/release.py git-cliff "$(python -I scripts/dev.py paths tools)/git-cliff")   # the pinned git-cliff
python -I ../Tooling/scripts/release.py next       # the number the commits call for, the next stable's tag, its notes
python -I ../Tooling/scripts/release.py channels   # what each channel offers now
```

### A nightly

Nothing to do. A merge to `main` makes one, about 5 minutes after the last of several merges in a row (at least once
an hour while merges keep coming). When the newest nightly is an hour old or more, a merge's nightly starts at once,
with no wait. A push whose commits since the last nightly are only `ci:` or `chore:` makes none
(`release.py nightly-news`). If a nightly fails, read the failed step on the run (*Actions* > *Release*): fix code in a
pull request, or *Re-run* for a runner or network failure. Players keep the last good nightly meanwhile.

### A stable

A stable is a tag on a commit of `main` that testers played: normally a nightly's commit (the nightly channel is where
the next version is tried). There are no release candidates.

1. **Before a minor's stable**, if the renderer changed much, record the renderer's play profile again and merge it
   first, so the nightly testers play has it ([recording it](../developing.md#record-the-renderers-play-profile)). An
   old profile still builds.
2. **Preview** on an up-to-date `main`: `release.py next`. Read the notes: a wrong title is a wrong line, and the commit
   on `main` keeps the title it was merged with.
3. **Get it tested:** testers on the nightly channel, and a [Windows tester](#windows-tester) on the nightly to be
   tagged.
4. **Tag** the tested nightly's commit (`nightly-<count>-<commit>` names it; jj doesn't push tags, so tag with git in
   the colocated clone):

   ```sh
   git tag -a v3.1.0 -m "Claysong v3.1.0" nightly-412-1a2b3c4d^{}
   python -I ../Tooling/scripts/release.py check-tag v3.1.0   # optional: the same check CI runs
   git push forge v3.1.0
   ```

   Or in the web UI: *Releases* > *New release*, type the tag, target the commit, **Create tag** only. Never *Publish
   release* or *Save draft*: CI makes the release, and one made by hand has no files.
5. **Check it:** the run is green; the page has every file, `SHA256SUMS` and `SHA256SUMS.sig`; `release.py channels`
   shows the tag on `stable`; downloaded files pass `release.py verify SHA256SUMS --files <folder>`; a launcher on the
   stable channel offers it.

CI rebuilds it from that commit and publishes it on `stable`. Its notes cover everything since the previous stable.
Tagging a later commit works, but then it isn't what testers tried.

### A hotfix

Fix it on `main` in a `fix:` pull request. `release.py next` gives the patch (or the minor if a `feat` merged since).
Let its nightly be played quickly (on Windows too), then tag the stable on its commit; in an emergency, tag it
without waiting. Releases come only from `main`: revert anything on `main` not ready to ship, in a pull request, first.

### Pulling a bad release

1. On its release page, **Edit** and tick *This is a draft*, or **Delete** it. Its channel falls back to the version
   before at once.
2. Launchers that installed it keep it (they never downgrade by themselves). Tell players in an issue and the chat to
   build the previous version, or for the launcher, run `--rollback`.
3. Release the fix as the next number. Never move or reuse a tag: launchers that installed it wouldn't see the fixed
   files as an update.

### When CI refuses a tag

The *version* job says why, and nothing was built. Delete the tag (`git push forge :refs/tags/<tag>` and
`git tag -d <tag>`, or *Tags* in the web UI), then:

| The error says | Do |
|---|---|
| `is not vX.Y.Z` | a typo, or a number below `v3`: tag the right name |
| `is not on main` | tag a commit of `forge/main` |
| `is not above every release there is` | the number is taken or lower: `release.py next` gives the next one |
| `is lower than the commits since vX call for: at least vY` | a `feat` or breaking change came in: tag `vY` |
| `no tag ... here` | the tag isn't in this clone: `git fetch --tags`, or make the tag before checking it |

### Windows tester

CI only shows that the Windows files load. Before each stable, someone on Windows 10 or 11 tests the nightly to be
tagged:

- **Build and play:** with the launcher, build that nightly from their own copy and play to the title screen; then
  update to it from the nightly before, so the launcher installs it by its delta.
- **Note what Windows says:** nothing is signed, so record what SmartScreen and the antivirus do.
- **Run the Windows-only checks:** `python -I -B tests/run_all.py --strict` on Windows' Python (the checks Linux skips
  name why in their `RUN_ALL_SKIP`), and from a Visual Studio 2022 developer prompt
  `cl /nologo /std:c++17 /W4 /WX /EHsc gpu\vk\tests\present_rect_test.cpp && present_rect_test.exe` and
  `python -I -B tests/test_invalidate_vcore.py --cxx cl`.

A failure is an issue and blocks the stable.

## Release notes

git-cliff writes them at release time from the commit titles since the previous tag, with [cliff.toml](../../../cliff.toml)
(`release.py notes`). Headings: Features, Fixes, Performance, Reverted, Documentation, Code, Build, Tests; `ci` and
`chore` are left out. A stable's notes cover everything since the previous stable. A nightly after the first lists what
is new since the nightly before, then *Earlier changes*, everything since the last stable. The notes go on the release
page only.

## Signing

CI signs `SHA256SUMS` with the release key (ECDSA P-256, a secret of ClaysongAdmin/Release: [CI](ci.md#secrets)), then checks
the signature against the public keys the launcher trusts (Claysong's [release_keys.json](../../../scripts/release_keys.json),
the launcher's `Core/ReleaseTrust.cs`): a key the launcher doesn't trust stops the release in CI. The launcher checks
the signature, then each file it downloads against `SHA256SUMS`, and a file it made from a delta against the
manifest's SHA-256 of the full file. `longshot-builder` checks every file of its pack against its SHA-256 as it unpacks it.
`CLAYSONG_LAUNCHER_TRUST=<public .pem>` makes a launcher trust one more key, for trying a test release; `longshot-builder`'s `fetch` reads it too, and `CLAYSONG_TRUST` for the builder alone (`release::trust::TRUST_VARIABLES`). Never set either for players.

Who can sign: whoever can push to [ClaysongAdmin/Release](https://git.upstream.invalid/ClaysongAdmin/Release), which holds the release key as an ordinary secret, and
whoever can push to `main` or a `v*` tag here, since that is what gets built and signed.

Releases are uploaded over Release's runners' own network, past Cloudflare, which cuts uploads at 100 MB (its
README), as are the [CI images](ci.md#the-ci-images) and the [tools' archives](#bumping-a-tool).

## tools.lock

[tools.lock](../../../tools.lock) is the one list of what builds the game and the builder: the compilers, the libraries,
Rust, glslang and shaderc. The [build-tools](../../../builder/crates/build-tools/README.md) crate reads and installs it, for
`longshot-builder`, the Claysong Launcher (a copy of the crate) and developers (`mise run tools`, `dev.py`). mise keeps
developers' own tools and tasks; its Rust is this list's version (`tests/test_mise_build.py`).

```text
tool <name> <version> <system> <sha256> <size> <dest> <prefix> <url> [<url> ...]
```

A line is one archive, `.tar.zst`, `.tar.xz`, `.tar.gz` or `.zip` by its URL; a tool of several archives (Rust's rustc,
cargo and standard library) has a line for each, one after another. `system` is `windows-x64` or `linux-x64`; `prefix`
is the archive's folder that is the tool (`-`: the whole archive); `dest` is where it goes:

- `tools/<name>`: the game's build. A release's `longshot-builder` carries these; a player downloads none of them.
- `toolchain/<name>`: compiles a builder from a commit's source, or a checkout's. Never in a release.

**What each may be downloaded from** (build-tools' `lock.rs` `hosts`; another URL is refused when the list is read):
Claysong's package store (`git-cdn.upstream.invalid`, Cloudflare's edge, then `git.upstream.invalid`) for every tool, the
project's own releases for two: `rust` from `https://static.rust-lang.org/dist/`, `glslang` from
`https://github.com/KhronosGroup/glslang/releases/download/`. The first URL that gives the line's bytes is taken, so a
copy in the store can follow an upstream URL. https only; GitHub redirects a release's file to its storage host, which
is followed over https. **What this changes about trust:** nothing a host sends is used unless it is the line's size and
SHA-256, so an upstream host can make a download fail but cannot change a tool; it does see the address of a PC that
builds from source, and a file it removes is a build that stops until the line has another URL.

| System | Carried (`tools/`) | Download (zstd), unpacked | Only to build a builder (`toolchain/`) |
|---|---|---|---|
| Linux | `llvm` (clang and lld for x86-64, clang's headers, the builtins and profile runtimes), `sysroot` (glibc 2.35, GCC 13's runtime), `ffmpeg` (static, with dav1d), `sdl`, `headers` (Vulkan, SPIR-V and VMA) | 113.5 MB, 520 MB (`llvm` 96.3 MB, 407 MB) | `rust`, `glslang`, `shaderc`, `llvm-ar` |
| Windows | `llvm-mingw` (clang and lld for x86_64-w64-mingw32, its llvm-ar, its MinGW-w64 headers and libraries, clang's headers and runtimes), `ffmpeg` (with dav1d, built with llvm-mingw), `headers` (the same archive), `sdl` (`SDL2.dll`, `SDL3.dll`) | 58 MB, 410 MB (upstream's llvm-mingw zip is 191 MB, 750 MB) | `rust`, `glslang`, `shaderc` |

Our own archives are in the store as a file `<sha256>-<name>.tar.zst` of the organization's generic package
`<name>-<system>`, version `<version>` (`headers` and Linux's `sdl` keep the packages they were first uploaded as,
`cpm-linux-x64` and `sdl2-linux-x64`: the same bytes). A package version's files never change and are never pruned.

**shaderc** (the mods' shader compiler, linked into the builder and the game) is a static library made once, from the C++
of the very `shaderc-sys` Cargo.lock pins, by the compiler the builder is linked with. Building it on each PC was what
needed CMake, Ninja and Python. The alternatives each change the compiler the mods' effects go through (glslang built
by `cc`, naga, whose GLSL has no combined samplers), and no upstream ships a static build for these targets.

Each archive is made from pinned sources and releases, and comes out the same every time. Everything that makes them
is in [builder/tools/](../../../builder/tools/make.sh), apart from what uses them: `pins.sh` holds every upstream pin (a
version and its SHA-256), one recipe per tool makes its folder (`linux-x64/llvm.sh`: LLVM 23.1.5's release trimmed by
its `trim_llvm`; `linux-x64/ffmpeg.sh`, `sdl.sh`, `headers.sh`, `sysroot.sh`, `shaderc.sh`, `llvm-ar.sh`; `windows-x64/llvm-mingw.sh`:
llvm-mingw's release trimmed by `trim_llvm_mingw`; `windows-x64/ffmpeg.sh` with `dav1d.sh`, `sdl.sh`, `shaderc.sh`), and
`make.sh` runs them and packs each with `build-tools make`: sorted, every time and owner fixed, zstd 1.5.7 at `-19 --long=27`. `lib.sh`
builds that zstd and the nasm FFmpeg and dav1d are assembled with (2.16.03) from their pins, so a PC's own changes
nothing. `docker.sh` runs `make.sh` in `builder/tools/Dockerfile`'s Ubuntu 22.04 on any distribution.
The sysroot is the build system's files of the day: its version carries the date, and it comes out the same twice only
within a day on one system, which is what making each archive twice checks.

**The compiler is LLVM's own release, trimmed.** Linux's `llvm` is 96.3 MB compressed and 407 MB unpacked: its
`clang-23` is LLVM's static build, which carries every LLVM target. A clang and lld of our own, built from the pinned
LLVM source with only the targets the build needs (X86, plus AArch64 for the synthetic-game test) as LLVM's single
multi-call driver, would be about half that: an estimated 40-50 MB compressed and 170-190 MB unpacked. It is planned
as a recipe of `builder/tools/` that builds it the same
every time, made and uploaded like the other tools, `tools.lock` then naming
it. Its cost: an LLVM build of 1.5 to 3 hours in CI on each LLVM bump. Not done yet.

The release puts every carried tool in its `longshot-builder` (`longshot-packager tools install <bundle> --system <s>` unpacks each at its dest,
`tools/<name>`; `longshot-packager release sources --tools <bundle>/tools` packs them in), each a member of the pack of
its own. At the first use each is unpacked once into `<cache>/tools/<name>-<hash>/` and linked into the unpacked tree as
`tools/<name>` (build-driver's `sources.rs`), so a release with the same tool unpacks nothing of it, and its delta
carries nothing of it. The compile takes them from there (build-driver's `tools/`; [build.md](build.md#the-build-tools)):
nothing of the player's PC stands in for them, not even its own `CLAYSONG_HEADERS` or `CLAYSONG_MINGW`. A developer installs them
once per PC into `dev.py`'s `tools-store/`, shared by every checkout: `mise run tools` (`dev.py tools`) links a
checkout's `tools/` and `toolchain/` to them (git-ignored), and `dev.py`'s builds name them with `CLAYSONG_OWN_TOOLS=1`. `longshot-builder dev stamps
[--output json]` prints the compiler's stamp (of the compiler, sysroot and headers lines) and the shader translator's, which a
launcher keys shader caches by (the [`stamps` event](build-events.md#the-events)); a build writes both into the game
folder's `claysong_version.txt`.

### Bumping a tool

Using the tools needs none of this: `tools.lock` and `build-tools install` (`mise run tools`, `dev.py`) are all CI
and developers run. Making them is for whoever bumps a pin. A bump is two pull requests:

1. **The pin.** Change it (the version and its SHA-256) in `builder/tools/pins.sh`, and its recipe if what it keeps
   changes, with its `LLVM_TRIM` or `LLVM_MINGW_TRIM` for a trimmed toolchain. For llvm-mingw, also
   `LLVM_MINGW_LINUX_SHA256` there, the same release's Linux build CI cross-builds with (`scripts/longshot_builder.py
   llvm-mingw` reads both; `tests/test_windows_on_linux.py` checks tools.lock's line is that release). Try it locally
   with `builder/tools/docker.sh --check <system>/<name>` (Ubuntu 22.04 in a container; `builder/tools/make.sh` on an
   Ubuntu 22.04 PC), and on the pull request's branch with the Check tools workflow (`tools-check.yml`), which makes it
   twice and uploads nothing. Check nothing made from the game is in it, and build the game with it: `make.sh` writes the
   `longshot-builder dev tools add ... --no-upload` lines that put it in a checkout's `tools.lock` to `add.sh` beside
   the archives (`build-linux/tools-made/`), then `mise run tools` and a build.
2. **The archive.** Once the pin is on `main`, someone with access to
   [ClaysongAdmin/Release](https://git.upstream.invalid/ClaysongAdmin/Release) starts its *Claysong tools* workflow
   ([`claysong-tools.yml`](https://git.upstream.invalid/ClaysongAdmin/Release/src/branch/main/.forgejo/workflows/claysong-tools.yml):
   *Actions* > *Claysong tools* > *Run workflow*, **tools** `<system>/<name> ...` or `all`, **publish** on; off is a dry
   run that uploads nothing). Its make job makes each archive of `main` with its recipe in Ubuntu 22.04, makes it again from
   nothing but the downloads and stops unless the two are the same bytes; its publish job, which runs nothing of this
   repository's, refuses a version `tools.lock` names with other bytes, uploads the archives as BeanTools with Release's
   `PACKAGES_TOKEN` (its `scripts/claysong-tools-publish.py`, Python's standard library), checks each is in the store,
   and gives `tools.lock` with their lines in the run's summary and as the artifact `tools-lock`.
3. **The line.** Commit that `tools.lock` in a pull request (`build(windows): llvm-mingw 20261201`). The next release
   carries the new tool.

A package version's files never change, and are never pruned: an archive whose version `tools.lock` names already must
be that line's bytes (`make.sh` and Release's upload refuse another), so a recipe that keeps other files takes a
new version (its `*_TRIM`). Each of our own archives has the store's two URLs first, and
each of the release's build jobs checks before it builds the program it ships that every one of those is there with
its size and SHA-256 (`longshot-packager tools check --require`): a release only downloads tools. A line whose archive
is not there stops it with "a tools.lock line's archive is not in Claysong's store": run Release's *Claysong tools*
workflow for it. Installing is the build-tools crate's; adding, uploading and checking build-driver's `tools/`, over it, run as
`longshot-builder dev tools` (developers) or `longshot-packager tools` (the release); each job that runs one builds
its program first, which needs none of the tools to be built. In an emergency an archive can be
uploaded by hand: `dev tools add` without `--no-upload`, with `RELEASE_TOKEN` (`write:package`) and, past 100 MB,
`FORGEJO_UPLOAD_API`. Play profiles are not tools: they are committed in `assets/profiles/`.

RenHDrum isn't a tool either. The release builds `renhdrum.dll` and `renhdrum.so` from `third_party/renhdrum`
(`scripts/renhdrum.py build` in Release's `claysong.yml`, with a pinned Rust, its build crate by its
`Cargo.lock` SHA-256 and libopus from `third_party/opus`) and packs them into `longshot-builder`'s tree
(`longshot-packager release sources --add`), where a player's build finds them. A newer RenHDrum: its `PROVENANCE.md` says how. **A newer Rust, or glslang:**
their lines in `tools.lock` (no archive to make), and `mise.toml`'s Rust, the same version. **A newer shaderc:** the crate
in `Cargo.toml` and `Cargo.lock`, `SHADERC_SYS_VER` and its SHA-256 in `pins.sh` (`tests/test_tools_pins.py` holds them
to Cargo.lock's), then the two archives as any other. cargo does not notice another archive of the same crate version: `cargo clean -p
shaderc-sys` in a target folder kept from before.

## Update channels

The launcher reads the channels from the repository's list of published releases, by the same rules as
`release.py channels`:

| Channel | Offers |
|---|---|
| `stable` | the newest published `vX.Y.Z` |
| `nightly` | the newest published `nightly-*`, by its count |

A draft is on no channel, and so is an old `vX.Y.Z-rc.N`. Each build in the launcher follows its own channel, and the
launcher updates itself from a channel of its own (*Settings*). It never moves a build or itself to a lower version;
going down is the player's choice. The launcher installs each `longshot-builder` with
[`longshot-builder fetch`](build.md#fetch-a-version) and refuses one whose `info` names another `protocol`; how it updates itself is
documented in [ClaysongLauncher](https://git.upstream.invalid/ClaysongDev/ClaysongLauncher). A `longshot-builder` does
not update itself: a copy no launcher manages (RecompLauncher's zip, a version folder of its own) is replaced by hand
or with `fetch`. The game doesn't look for updates.

### Deltas, applied

The builder applies them (the release crate, `builder/crates/release`; the launcher's C# did before):

- **One delta**: the first the manifest lists whose `from_sha256` is the SHA-256 of a program the launcher keeps
  (`fetch --from <version folder>`, each folder's `claysong_release.json` naming the full file it is; a folder without
  one has its program hashed, a windowed Windows program read as the console one it was made from).
- **A chain**, when none fits: up to 5 deltas one after another, through the releases between, each intermediate file
  checked against its own release's manifest (signed in its own `SHA256SUMS`) and deleted once the next is made. It
  passes only through the channel's 20 releases before the target (5 deltas back from each, 4 releases passed
  through), and for a nightly the latest stable; the fewest hops win, then the smallest download, and a chain not
  smaller than the full file is never taken.
- **Applied** as `zstd -d --long=30 --patch-from=<base>` does it, by ruzstd (no zstd program needed); a delta whose
  window is past 2^30 is refused.
- **Anything that fails** (a download, a delta that doesn't apply, a result of another SHA-256) falls back to the full
  file; a full file that fails is the error.

A release of the earlier kind (make_game.py's: no `longshot-builder-<v>-<platform>.json`) is refused by `fetch` with
`no_builder_in_release`.

**Download links.** `https://claysong.upstream.invalid/download` (served by `website/worker/index.ts`) points to the newest
launcher: `/download/launcher/<os>` for the best channel there is (stable, else nightly),
`/download/launcher/<channel>` for a channel's release page, `/download/launcher/<channel>/<os>` for its file.
`<channel>` is `stable` or `nightly` (an old `rc` url goes to `stable`); `<os>` is `windows`, `windows-portable` or
`linux`. There are no links to `longshot-builder`'s files: only the launcher downloads them.

### Installing the launcher

The Rust launcher ships one program per platform. Download `ClaysongLauncher-<v>-windows-x64.exe` on Windows or
`ClaysongLauncher-<v>-linux-x64.AppImage` on Linux. On first launch, choose where the program and its data should live.

| Choice | Where files go |
| --- | --- |
| Install on Windows | The program goes in `%LOCALAPPDATA%\Programs\ClaysongLauncher`, with a Start menu shortcut and an Apps & features entry. |
| Install on Linux | The AppImage goes in `$XDG_DATA_HOME/claysong`, normally `~/.local/share/claysong/ClaysongLauncher.AppImage`. The installer adds an applications menu entry. |
| Use the download portably | A `Claysong` folder beside the program contains `.portable`, `data/` for profiles, saves, mods and versions, and `cache/` for generated build files. Move the program and this folder together. |

Existing portable installations keep their data location. Windows recognizes the `portable` file beside the executable
and its `ClaysongLauncher-data` folder. Linux recognizes an existing `<AppImage>.home` folder. Package-managed copies
receive launcher updates through their package manager.

**Compatibility downloads.** Releases also publish the Windows executable under its old `-windows-x64-setup.exe`
name, a `-windows-x64-portable.zip` containing that same executable, and the AppImage under its old `-x86_64.AppImage`
name. Older launchers and permanent download links can continue using these assets. Extracting the ZIP into a fresh
folder opens the same install choice.

**Switching tracks.** Choose Stable or Nightly in Settings → Launcher to check that channel. When a compatible version
is available, choose **Install and restart**. An installed copy or a legacy portable copy can switch to an older release
using its original asset name. A new portable copy checks whether the target release understands its data layout. When a
stable release predates that layout, Settings explains the limitation and directs the player to an installed copy.

## Pull requests' and main's builds

A pull request's head, or main's newest commit, has no release, and no CI builds one for it: the Claysong
Launcher builds it on the player's PC, by that commit's own builder, so the version is always made by that commit's own
plan, compile steps and third-party list, never the nightly's (a nightly's `from-source` knows the nightly's plan: a
pull request that adds or drops a third-party library failed with `No such file or directory`).
The launcher (its `src/game/local_builder/`, its docs/pull-requests.md) does the one part no builder can, getting the
first copy of it, with the `build-tools` crate `longshot-builder from-source` uses too (a copy of it in the launcher's
repository, checked against this one: a git dependency would clone all of Claysong at a commit a rebase rewrites):

1. **The source:** the commit's archive from the forge's API, or one it was given (a merge of several pull requests),
   checked and unpacked. A commit too old to build is refused, saying why: no Rust builder, or a `tools.lock` that does
   not name every tool (`source::too_old`). So is one whose `PROTOCOL` (`info.rs`) is not 2.
2. **The tools its tools.lock names** for this system, Rust among them, each checked by its size and SHA-256.
3. **That source's own builder, compiled once**, as the release compiles one (profile `dist`, its flags; Linux: glibc 2.35
   and GCC 13's libstdc++ linked in; Windows: the C runtime and libc++ linked in). A builder that imports a C++ runtime
   a player's PC need not have is refused. It is kept by the commit.
4. **That builder's `from-source --self --archive`:** it makes the version folder of itself.

The PC needs nothing else: no compiler, CMake, Ninja, Python, git, zstd, xz or archiver. The first build downloads about
0.3 GB. Everything is kept in `<cache>/from-source/` ([what it keeps](build.md#what-it-keeps)), 8 GB at most.

Nothing is signed: this compiles and runs code nobody reviewed with the player's rights (its `build.rs` files and proc
macros run while it compiles), so the launcher says so and asks for the pull request's number before it builds one.
Every pin it takes (Rust, the tools, the crates) is the source's own; where a tool may come from is the launcher's.

## RecompLauncher

[RecompLauncher](https://recomplauncher.com) can install and build Claysong through `recomplauncher.json`
(`tests/test_recomplauncher_json.py`). A release carries it in `longshot-builder-<v>-<platform>-recomplauncher.zip`, made
by each platform's build job (`longshot-packager release recomplauncher`, right after
`release files`) from the platform's full file, and uploaded with it: `SHA256SUMS` names both. RecompLauncher only finds releases on GitHub, so a
player adds the zip to it by hand.

RecompLauncher's [Recomp Standards](https://github.com/elripalda/RecompLauncher/blob/main/docs/DEVELOPERS.md#recomp-standards)
ask for one program, the one players start, that builds the game when it must and then runs it, and that is not named
a builder: with Easy Setup off, and from a shortcut or a Steam entry, RecompLauncher starts the release's program with
its `start` arguments. So the zip holds longshot-builder once, as `Longshot.exe` on Windows and `Claysong` on
Linux, and `start` and `prepare` both run it. The install folder is a version folder
([play](build.md#play-the-version-folder-and-the-profile)), and the player's profile is `{config}/Claysong`
(`%APPDATA%\Claysong` on Windows, where the game kept its saves before; `~/.config/Claysong` on Linux):

| Where | What it is |
|---|---|
| `{install}/Longshot.exe` / `Claysong` | longshot-builder: the program players start, and the build step (an install from before names the Linux one `Claysong.x86_64`: found and played by that name too, `play::OLD_LINUX_NAME`) |
| `{install}/recomplauncher.json` | this profile of RecompLauncher's |
| `{install}/builds/default/` | the game folder the build makes: the game (`longshot-game`, `longshot-game.exe`), its record, `logs/` |
| `{install}/cache/` | the builder's cache (tools, work folders, stores), the version folder's own |
| `{config}/Claysong/profile.json` | the player's profile: the copy (`game`) and the upscalers, beside the Mod API's keys |
| `{config}/Claysong/settings/settings.toml` | the game's settings (from `LONGSHOT_PROFILE`), written by the game alone |
| `{config}/Claysong/settings/launcher.ini` | RecompLauncher's `config`: its settings rows' lines, which the game reads over `settings.toml` ([below](#recomplauncher-settings)) |
| `{config}/Claysong/saves/` | the game's saves (from `LONGSHOT_PROFILE`): `save/`, `save-work/` |

- **Play** (`start`: `Longshot.exe --profile {config}/Claysong`): longshot-builder plays (`src/play.rs`,
  `build_driver::play`): the fast check, a rebuild only when it says so (the log in
  `builds/default/logs/claysong_update.log`), then `builds/default/longshot-game` with every other argument and
  `LONGSHOT_PROFILE` in its environment (the game's saves are the profile's `saves/`, its settings its `settings/settings.toml`). It waits for the game and its exit status is the game's; a game that asked to be built again over its channel and exited 0 is a rebuild and a new start. A profile with no copy and none chosen exits 120; a build or a
  start that failed exits 121; a second start of a profile whose game runs (or is being built) exits 123 with
  `--output text` (the profile's lock, [one copy per profile](build.md#one-copy-per-profile)). A rebuild that failed of a folder that has its game says why and then starts the game it
  had (the swap puts in all of a build or none, so that game is whole). Both are said in a message box (Windows; zenity
  or kdialog on Linux, when there) when the output is `user` (never in RecompLauncher's Big Picture mode:
  [output](build.md#output)), and `exit_codes` explain them; `folders.logs` is the game folder's `logs/`.
  RecompLauncher's placeholders are taken in `start.args` as in `prepare.args`; should a
  RecompLauncher take none there, `start` with no arguments still plays, with `profile/` beside the program.
- **No console on Windows**: the zip's `Longshot.exe` is the full file with its PE subsystem made a windowed one's (2,
  not 3: `windowed` in the release crate's `swap.rs`), so nothing opens a console when it starts, and it gives what it starts (the
  compilers, the shader preparation) a hidden console of its own (build-core's `hidden_console`). Started from a
  console (a developer's terminal), it joins that one instead (`AttachConsole(ATTACH_PARENT_PROCESS)`), so what it says
  shows there. Its standard handles stay the ones it was given, so `prepare`'s lines still reach RecompLauncher and the
  game, given none, writes its log file. That one field is all that differs from the full file. The release's main
  file (`longshot-builder-<v>-windows-x64.exe`) stays a console program: developers, CI and a launcher reading `--output json`
  run it as one, and a console program's start waits in a terminal while a windowed one's returns at once. A launcher
  that makes a version folder players start puts the windowed `Longshot.exe` there: the RecompLauncher zip's, or the
  main file with that one field (2 bytes at the PE header's offset + 92) set to 2.
- **The game files** are its input `game`: the .nup (or a dump's folder), checked by its build ID. The game reads the
  .nup where it is, so it must stay there; nothing of it is copied, and there is no `keeps_copy`.
- **The build** (`prepare`) is `Longshot.exe build --game <copy> --profile {config}/Claysong --output recomplauncher` (a builder
  command, so by that name too it builds): the profile's `profile.json` written (its copy and upscalers), then
  `{install}/builds/default` made current (built, built again, or nothing) with the stamp the fast check compares.
  RecompLauncher reads `progress <0..1> <the step>` and `error <text>` lines on stdout (`--output recomplauncher`, build-core's
  `Format::Lines`; the build to 0.9 of the bar, the shader preparation the rest), and every other line is the log's.
  The work folder and the stores are in the version folder's `cache/` (the program carries its pack: [where things
  are](build.md#where-things-are)). A build of a folder it built before keeps what did
  not change. The ticks add `--upscaler dlss` with `--accept-licenses nvidia`, and `--upscaler xess`
  with `--accept-licenses intel` on Windows: longshot-builder fetches those files itself. Compile shaders is the
  build's, not a setting: prepare's line says `--compile-shaders most`, and the Compile all shaders tick (off at
  first) adds `--compile-shaders all` after it, the last one taken. The build is finished when
  the folder has its record, `builds/default/claysong_build.json` (`done`).
- <a id="recomplauncher-settings"></a>**Settings.** RecompLauncher edits ini and TOML files line by line and takes a
  key's table as the text before its first `/`, written bare; `settings.toml`'s tables are mod ids
  (`["system/graphics"]`, [the settings file](profiles.md#the-settings-file)), which it cannot address. So its rows
  write `key=value` lines in the older files' form (a choice's index, a toggle's 0 or 1, a size as `WxH`; the keys are
  the settings' ids) into `settings/launcher.ini`, which the game alone reads: at each start, each line whose value
  differs from the one it read there last time is set over `settings.toml` (`settings_now.rs` `read_launcher`, the
  last read kept as `[lines]`' `launcher_read`), so a row changed in RecompLauncher applies at the next start, and a
  choice made in the game stays until the player changes that row in RecompLauncher (which writes every row before
  each start). A line of no setting is left out. `build --profile` makes `settings/` so the file can be written
  before the first start. An older release RecompLauncher installs has its own `recomplauncher.json`, which writes
  that release's `{config}/Claysong/settings.ini`; this release reads that file once, when the profile has no
  `settings.toml` yet ([the settings file](profiles.md#the-settings-file)).
- **Saves** are the save folders only: the profile's `saves/save`, and the save folders and mouse sensitivity of the
  per-user place, where the game kept its saves before and keeps the mouse's sensitivity still (`{local}/claysong`,
  `{config}/Claysong`), never the whole data folder: on Linux, `~/.local/share/claysong` also holds the NFC tags, NVIDIA's files and the save backups.
- RecompLauncher builds the game again whenever the release it installed changes, so the file ships as it is, with
  nothing stamped per release. It needs RecompLauncher 0.90 Beta 68 or newer (an input's `check`).

What its format cannot say: where the program comes from (RecompLauncher installs the zip it was given: there is no
download of a release's program by its checksum, nor a delta), and a structured event stream (it reads the lines above,
not `--output json`'s events).

## One-time setup

What a repository needs before its first release (the organization's secret is shared by Claysong and the launcher):

1. **The key.** On a PC you trust, `python -I ../Tooling/scripts/release.py keygen <safe folder>`. Put the printed line in the
   launcher's `Core/ReleaseTrust.cs` and in [`scripts/release_keys.json`](../../../scripts/release_keys.json), a pull
   request to each. Keep `release.pem` backed up offline: losing it means a launcher with a new key that every player
   downloads by hand.
2. **The secrets**, in [ClaysongAdmin/Release](https://git.upstream.invalid/ClaysongAdmin/Release): `RELEASE_SIGNING_KEY`, `release.pem` as it is, and
   `PUBLISH_TOKEN`, a token that writes this repository. Don't protect `nightly-*` tags here, or the prune can't delete
   them. `longshot-builder dev tools` and `release.py` run by hand (`add`, `publish`, `prune`) take your own token as
   `RELEASE_TOKEN`.
   `PACKAGES_TOKEN`, for the CI images and the tools: the token of BeanTools (an account in a team with
   *Packages: Write* alone, `write:package`).
3. **The release runners' LAN address** for uploads past Cloudflare's 100 MB limit: Release's README.
4. **The attachment limits** in Forgejo's `app.ini`: `[attachment] MAX_SIZE` at least the largest file, and
   `[repository.release] ALLOWED_TYPES` empty, so `.exe`, `.zst-patch`, `.json`, files without an extension and
   `SHA256SUMS` are accepted.
5. **Actions and runners:** Actions enabled on the repository, and Linux runners registered (the Windows files are
   cross-built on Linux; the runners are in [CI](ci.md#runners)).
6. **The tools' packages:** every line's archive in the store (Release's *Claysong tools* workflow uploads them), so that
   `longshot-builder dev tools check --require` passes.
7. **Try it** on a fork, or with a throwaway key: `CLAYSONG_LAUNCHER_TRUST=<test .pub.pem>` makes a launcher accept a
   release signed with it.

## Troubleshooting

| Symptom | Fix |
|---|---|
| *SHA256SUMS, signed*: "no RELEASE_SIGNING_KEY secret" | add it in ClaysongAdmin/Release ([one-time setup](#one-time-setup), step 2) |
| *Publish*: HTTP 413 or a cut connection | the upload went through Cloudflare (100 MB): the runner must reach the server's LAN address (Release's README) |
| `verify`: "not signed by a trusted key" | the secret's key isn't in `release_keys.json`: set the matching key, or rotate |
| *Publish*: "upload N of 4 failed", HTTP 5xx | `release.py` tries each upload four times; if all fail, check Forgejo's log and run the release again by hand (the draft is reused) |
| *Publish*: HTTP 400/422 | Forgejo's attachment size or type limits (`[attachment] MAX_SIZE`, `[repository.release] ALLOWED_TYPES` empty) |
| *Publish*: HTTP 401/403 | the run isn't a push to this repository: release from a tag or push here only |
| "is already published" | a re-run of a released version: nothing to do |
| *The version*: "tools.lock is missing" | [bump the tool](#bumping-a-tool) |
| *The version*: "a tools.lock line's archive is not in Claysong's store" | run Release's *Claysong tools* workflow for that tool, or fix the line ([bumping a tool](#bumping-a-tool)) |
| *Claysong tools*: "is not made the same twice" or "A package version's files never change" | the recipe's output depends on something unpinned (a time stamp, a path, the system's own tool), or its files changed under a version already in the store: fix the recipe, or give it a new version (its `*_TRIM`) |
| Too many nightlies | the prune failed on a protected `nightly-*` tag: unprotect it, or `RELEASE_TOKEN=<token> release.py prune` |
| `next` or `notes`: "git-cliff is needed" | `export GIT_CLIFF=$(python -I ../Tooling/scripts/release.py git-cliff <folder>)` |
| A launcher offers nothing on a channel | `release.py channels`, then check that release's files and signature |
| A draft is left after a failed run | re-run it (the draft is reused), or delete the draft |
| The launcher: "not signed by a key this launcher trusts" | a release signed with a key the launcher lacks: release the launcher with the key first ([rotating the key](#rotating-the-key)) |
| A launcher doesn't see a new release | it checks at start and on Retry, and never sees a draft: check the publish finished |
| A launcher's update falls back to the full file | the delta did not apply or its result's SHA-256 was not the manifest's (`fetch`'s `log` events say which); the full file is the answer, nothing to fix unless it happens to every player |
| `fetch`: `no_builder_in_release` | the release has no manifest for the platform: a make_game.py release, which `fetch` doesn't install |

## Tools

| Tool | What it does |
|---|---|
| `python -I ../Tooling/scripts/release.py` | versions (`next`, `check-tag`, `nightly-name`), notes, sums and signatures (`sums`, `sign`, `verify`, `keygen`), publishing (`publish`, `prune`, `released-as`, `channels`); `--help` lists all |
| `longshot-builder dev tools` | `tools.lock`: `check`, `install`, `add`, `make` (`cargo run --release -p longshot-builder -- dev tools ...`; `mise run tools` installs this system's into the PC's shared tools-store and links the checkout's `tools/` to it) |
| `python -I scripts/longshot_builder.py` | what builds the release's programs with the pinned Rust: `longshot-builder` per platform (`build`), its headers checked (`check`), `longshot-packager` for the Linux system that runs it (`packager`), the pinned llvm-mingw that links the Windows builder (`llvm-mingw`) |
| `longshot-packager release` | the release's packaging, never shipped ([longshot-packager](../../../builder/crates/claysong-packager/README.md)): the last release's third-party objects (`last-objects`), the pack the program carries (`sources`, `unpack`: build-driver's `sources.rs` writes and reads it; `attach`, which appends it to a linked program and reads it back), a player's build's dry run (`dry-run`), the earlier releases' files (`fetch-bases`), the deltas and the manifest (`deltas`; `files`: the stamps, `fetch-bases` and `deltas` together), RecompLauncher's zip (`recomplauncher`); `longshot-packager release --help`. Beside it `longshot-packager compile` (the third-party objects, a dry run) |
| `builder/tools/make.sh`, `docker.sh` | the build tools' archives, each made from its pins by its recipe (`make.sh linux-x64/sdl2 ...`, `all`; `--check` makes each twice); `docker.sh` in an Ubuntu 22.04 container |
| [cliff.toml](../../../cliff.toml) | git-cliff's settings for the release notes |
