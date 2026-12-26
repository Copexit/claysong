# A library and a mod that depends on it

Two mods, and the manifests around them that the resolver has to refuse or reorder:

| Folder | Mod | What it is |
|---|---|---|
| [`lib/`](lib) | `local/example-lib` 1.2.0 | A small library: one export, `count` (`exports = ["count"]`), and an event, `counted`. Needs no permission |
| [`dependent/`](dependent) | `local/example-dependent` 1.0.0 | Logs the rupees Hero gains and spends, with the library's `count`. Depends on `"local/example-lib >= 1.1.0"` |
| [`variants/`](variants) | (not mods) | The same manifests changed, for the resolver's cases below |

What it shows:

- **A library and its caller** ([Mods together](../../mods-together.md)). The library's `mod.toml` lists
  its `exports`; the dependent imports one with `import { count } from "mod:local/example-lib"`. The call goes through
  the host, copies its arguments and its answer, and is asynchronous for the caller: `count(...)` returns a Promise,
  answered at the frame's serial phase, so the dependent logs its line when the answer comes. A call the library does
  not answer (it stopped) rejects with `ModCallError`, which the dependent logs as a warning. Only a required (or `~`)
  dependency is imported; an optional one would be `load()`ed.
- **A shared event.** The library emits `counted` (`event("counted")` of `claysong/mods`) each time it counts for
  another mod, with the total; the dependent hears it as `"local/example-lib:counted"` and says so every tenth count.
  `caller()` tells the library a call is another mod's.
- **Published declarations.** The library's [`mod.d.ts`](lib/mod.d.ts), beside its `mod.toml`, declares
  `"mod:local/example-lib"` with each export returning a Promise; it is written by hand (or from tsc's declaration
  output) and committed. The dependent's `tsconfig.json` includes it, so its `count` is typed. `pack` puts it in the package and the portal publishes it with the release.
- **The dependency decides what loads.** Before anything runs, it decides whether the dependent loads and that it
  loads after the library.
- **A version bound.** A dependency takes one operator: `>= 1.1.0` is a lower bound. There is no upper bound in the same
  entry, and an id may not be listed twice, so "1.1 up to but not 2.0" cannot be written yet.
- **What the resolver does with them**, as cases of `game/crates/api/vectors/resolve.json` named
  `example lib-and-dependent: ...`, each built from these files:

  | Case | Files | Result |
  |---|---|---|
  | the list names the dependent first | `lib`, `dependent` | the library loads first, then the dependent |
  | a library older than the range | [`lib-1.0.0`](variants/lib-1.0.0.json), `dependent` | the dependent is off: `dependency-version` |
  | the list pins the library to 1.0.0 | `lib`, `lib-1.0.0`, `dependent` | the same: a pin is kept |
  | no library installed / the library off | `dependent` | off: `dependency-missing` / `dependency-disabled` |
  | an optional dependency | [`dependent-optional`](variants/dependent-optional.json) (`? local/example-lib >= 1.1.0`) | loads without the library; with it, after it; with 1.0.0, off (`dependency-version`) |
  | an incompatible pair | [`rival`](variants/rival.json) (`! local/example-lib`), `lib`, `dependent` | the rival is off (`incompatible`); the other two load |
  | a cycle | [`lib-cyclic`](variants/lib-cyclic.json) (needs the dependent), `dependent` | both off: `cycle` |
  | the cycle broken with `~` | [`lib-unordered`](variants/lib-unordered.json) (`~ local/example-dependent`), `dependent` | both load, the library first |

- **Two TypeScript modules, one import.** The library's entry imports `./format.js`, which the game (and the fake
  game) finds as `src/format.ts`: a `.js` name that is not there is its `.ts`. Its tests import the helper the same way
  (`../src/format.js`).
- **Packing.** `Longshot.exe mod pack` packs `lib/` and `dependent/` into `.lsmod` archives (`mod.toml`, `src/`, the
  library's `mod.d.ts`, the README; not tests or the TypeScript settings), as
  [packages.md](../../packages.md#making-a-package) shows. The resolve cases above copy these files' manifests by hand:
  change both together.

The tests in the fake game: the library says it is ready, needs no permission, `count` picks the word, and with the
dependent beside it (`game.addMod("../dependent")`) it counts each call and a listening stand-in (`game.fakeMod`)
hears `counted` with the totals. The dependent runs with the library beside it (`game.addMod("../lib")`; the fake game
loads it first, as the resolver does, but checks no version), logs each gain and spend once in the frame of the change,
says so at the tenth count, calls a stand-in for the library with the copied arguments, logs the refusal when the
library has stopped, starts again after the title screen, shows why it `requires` `player.state.rupees` (without it the
rupees read null), and leaves the wallet out of its line on a build without `player.state.maxRupees`.

The variant [`dependent-optional`](variants/dependent-optional.json) is for the resolver only: with an optional
dependency the dependent's `import "mod:local/example-lib"` would be refused, as an optional dependency may not be
running; such a mod calls `load("local/example-lib")` instead, which gives null without it.

Both mods are TypeScript (`src/`, `test/*.test.ts`, `tsconfig.json`), with nothing to build: the game compiles `src/`
as it loads it. After changing the library's exports, update its `mod.d.ts` to match and commit it.

Run the tests with `Longshot.exe mod test` in each mod's folder (`Longshot.exe mod check --types` for the types), or
from the root of a Claysong checkout, one mod at a time; they run headless on the game's own engine over a fake game, no
game needed:

```sh
Longshot.exe mod test docs/modding/examples/lib-and-dependent/lib
Longshot.exe mod test docs/modding/examples/lib-and-dependent/dependent
```

and the manifest and package checks (they need a C compiler):

```sh
python -I tests/test_mod_manifest.py --cc gcc
python -I tests/test_mod_examples.py --cc gcc
```
