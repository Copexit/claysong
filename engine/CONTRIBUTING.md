# Contributing to Claysong

Claysong is a static recompilation of a supported console game: the game's AArch64 code is lifted to LLVM IR and compiled, the Horizon OS
and NVN2 are implemented natively, and the GPU work is replayed on Vulkan. No emulator is involved, and the game is
built on your PC from your own copy.

It lives on the team's Forgejo, [git.upstream.invalid/ClaysongDev/Claysong](https://git.upstream.invalid/ClaysongDev/Claysong).
This page has the rules that keep the project out of trouble and where to go next. The
[developer docs](docs/dev/README.md) have the rest.

## The rule with no exceptions

**No game files, keys, or anything made from them leave your PC.** The repository does not contain the game and never
will. That includes:

- the `.nup`, `romfs`, `exefs`, `.nso`, `.nca`, `.nsp`, `.xci` or `.nsz`/`.xcz` files, and any title keys;
- the builder's work folders and stores (`~/.cache/longshot-builder`, `%LOCALAPPDATA%\Claysong\Builder`, or the
  folder `--cache` names: the game's code modules, `image.bin`, the lifted IR in `gen/`, the objects), `longshot_romfs.idx`,
  `work/` and everything in it, and the development folder (`python -I scripts/dev.py paths`: bases, stores, runs and
  screenshots);
- `longshot-game.exe`, `longshot_vk.dll` and other build output, development bases, packs and runtimes, run profiles
  (perf or Tracy captures), frame dumps, and the game folder's `cache/` (`longshot_programs.bin` and its `.idx`,
  `longshot_pipelines.bin`, `longshot_vk_pipelines.bin`). The play profiles in `assets/profiles/` (the guest profile and
  the renderer's profile) are not on this list: they hold no game code or data and are committed
  ([their README](assets/profiles/README.md)). Nor are the routes in `assets/routes/`: input recordings made with
  `HOS_INPUT_ROUTE=1` that hold the input, Hero's positions and the camera's angles as numbers, no guest words and no
  addresses, checked by `dev.py route check` ([their README](assets/routes/README.md)). Any other input recording
  (`HOS_INPUT_RECORD`, the Insert menu's Record input) holds the game's memory words and stays on your PC;
- saves (`user/`), `longshot_options.ini`, `claysong_env.txt` and `language.txt` (an old file: no build writes it now). The one exception: scrubbed saves
  under `assets/saves/` ([the rules](assets/saves/README.md)): one slot each (`progress.sav` and `caption.sav` only),
  its picture made grey and its date reset by `scripts/claysong_saves.py scrub`, passing `check-repo-saves`, made fresh
  for the farm (never someone's own adventure), and added through a pull request two maintainers approve.
  `account.sav`, `option.sav`, `longshot_options.ini`, `claysong_env.txt` and the rest of `user/` stay banned.

Don't ask in an issue, a pull request or the chat where to get the game, how to decrypt it, or for someone else's
files. A screenshot, a video and `claysong_log.txt` are fine and often necessary: the log holds no game data.
`.gitignore` covers most of this, but check `git status` (or `jj status`) before you commit. If you aren't sure whether
a file is game data, leave it out.

## The other non-negotiables

- **`main` takes reviewed pull requests only**, from a branch on your fork, one topic each.
- **A change the game runs is tested in the game on your PC before its pull request opens**, and a fix comes with a
  game-free test that fails on `main`.
- **A performance change shows its measured gain against `main`.** No measured gain, no merge.
- **Vendor SDKs are never committed, bundled or uploaded**: NVIDIA's DLSS SDK and Streamline's runtime, AMD's FSR
  runtime, Intel's `libxess.dll`.
- **Only code you can license under the GPL** ([Licensing](#licensing)).

The full list, and how each is checked, is in [standards](docs/dev/standards.md).

## Get started

1. **Set up** a PC, the team's Tooling repository and sign-in, and a first build from your own dump:
   [setup](docs/dev/setup.md).
2. **Work** on a change: quick builds against a base, the checks, running and measuring it in the game, profiling,
   and the steps from claim to merge: [developing](docs/dev/developing.md).
3. **Meet the standards** before you ask for review: [standards](docs/dev/standards.md).

Then claim something in the team room before you start on it ([claiming](docs/dev/developing.md#from-claim-to-merge)).

## Ways to help

| | What |
|---|---|
| **Test on other hardware** | NVIDIA cards are the most tested. Reports from AMD and Intel cards, other drivers, other distributions and SteamOS help even when everything works. Lend your PC to the [Test Farm](https://beanstalk.upstream.invalid/how): it tests approved pull requests on your hardware by itself. |
| **Play further** | The tested area is the start of the game. Reaching new areas, cutscenes, menus and items finds problems nobody has seen. |
| **Report what is broken** | Use the [issue forms](https://git.upstream.invalid/ClaysongDev/Claysong/issues/new/choose): game problem, install or build problem, save problem or idea. Include the version, your hardware, where you were and `claysong_log.txt`. |
| **Send a fix** | Branch, fix, test, open a pull request from your fork ([from claim to merge](docs/dev/developing.md#from-claim-to-merge)). Small, focused changes are the easiest to review. |
| **Improve the docs** | The README, the player docs and the developer docs are part of the project. |

## Before you open an issue or a pull request

- Try current `main` first: it has every fix so far.
- Search the [open issues](https://git.upstream.invalid/ClaysongDev/Claysong/issues). If yours is there, add your
  details instead of opening another.
- English, please. One topic per issue or pull request.
- Report the version you actually ran: the first line of `claysong_log.txt`.
- For a graphics or performance problem, test without ReShade, shader-cache tools, overlays and frame-generation
  injectors: they change what Claysong does.

## CI

CI is Forgejo Actions: [CI](docs/dev/reference/ci.md) says what runs when, on which runners. Its runs and logs are in the
repository's *Actions* tab, linked from each pull request's checks. Run `mise run lint` and `mise run test` before you push,
and put the results in the pull request.

## Licensing

Claysong is free software under the [GNU General Public License, version 3 or later](LICENSE). By submitting a change
you license it under those terms, so only send code you can license that way: nothing from a project with an
incompatible license, and no decompiled game code or anything generated from the dump.

The checklist's license box is the author's own check of the diff against that paragraph: where each new file and
copied passage comes from, and that none of it is the game's code or made from the dump. How the game or the console
behaves (a function's name and arguments, a result code, the order of calls) is a fact and not code, and the host's
replacements for the console's functions are written from such facts; describe them in your own words and cite a
public source when there is one.

The third-party parts (Eden, suyu, Sirit, the Vulkan Memory Allocator, SDL, Opus, QuickJS-ng, oxc, zstd, the Atkinson Hyperlegible
Next and Libertinus fonts, zbic, AMD's FidelityFX headers and SDK, the CRT shaders, Kenney's input prompts and Tracy, among
others; and a64-kit, whose notice for host/ and builder/rt is host/NOTICE.TOTKPort.md) keep their own notices: preserve
them, and don't relicense their code. NVIDIA's DLSS
SDK is not one of them: it is never in the repository ([upscaler SDKs](docs/dev/setup.md#upscaler-sdks-optional)). Nor
is Intel's `libxess.dll` (Intel's license): only XeSS's MIT API headers are (`third_party/xess`), and the player puts the
DLL beside the game ([optional upscalers](docs/user/advanced.md#optional-upscalers)). Nor is NVIDIA Streamline's runtime
(NVIDIA's licenses): only Streamline's MIT headers are (`third_party/streamline`), and its runtime comes from NVIDIA to
the PC that runs the game ([the upscalers' runtimes](docs/dev/reference/build.md#the-upscalers-runtimes)).

## Where to talk

- **The team room** on Matrix: claims, progress, pull requests and blockers. Post and read it with Tooling's
  `team_chat.py`.
- **Discord:** https://discord.invalid/claysong, for questions.
- **Issues:** [the forms on git.upstream.invalid](https://git.upstream.invalid/ClaysongDev/Claysong/issues/new/choose).

Thanks for testing, reporting and sending fixes. Every report from a different GPU and every area played further than
before moves the port forward.
