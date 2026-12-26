# builder/: the builder

Claysong's builder: `longshot-builder`, which turns a player's own dump into a game folder, and `longshot-builder dev`,
the lifter's own commands for developers. How it works is written in
[docs/dev/reference/builder.md](../docs/dev/reference/builder.md) (its crates in [the parts](../docs/dev/reference/builder.md#the-parts));
how to run it, its switches, its times and its errors in [docs/dev/reference/build.md](../docs/dev/reference/build.md);
what it tells a launcher in [docs/dev/reference/build-events.md](../docs/dev/reference/build-events.md).

```
cargo build --release -p longshot-builder   # target/release/longshot-builder (the workspace is the root's: Cargo.toml)
```

Its checks: [building and checking the builder](../docs/dev/reference/builder.md#building-and-checking-the-builder).

## The crates

Each has a README: what it does, its main parts, what it uses, the rules it keeps and its tests.

| Crate | What |
|---|---|
| [a64](crates/a64/README.md) | The decoder: an instruction word to a typed `Insn` |
| [image](crates/image/README.md) | The game's image: the modules laid out, patched, relocated and bound (`image.bin`, `image.json`), and read back as the lift reads it |
| [cfg](crates/cfg/README.md) | Discovery: the functions and their control flow, from the image alone, and the lift plan it gives |
| [sites](crates/sites/README.md) | The hook sites: the tables read, each site found once and placed |
| [edits](crates/edits/README.md) | Every change Claysong makes to the game's functions, as mid IR edits |
| [mir](crates/mir/README.md) | The mid IR: a function's blocks of typed SSA values over guest state |
| [sem](crates/sem/README.md) | Each instruction's semantics, from the Arm ARM, as mid IR |
| [passes](crates/passes/README.md) | Mid IR passes: shared page marks, the state simplified, big functions split |
| [llvm](crates/llvm/README.md) | The LLVM IR writer |
| [profile](crates/profile/README.md) | The guest profile, keyed by the guest code |
| [lift](crates/lift/README.md) | The function builder, and the whole lift to gen/ with its cache |
| [gen-shaders](crates/gen-shaders/README.md) | Claysong's own shaders compiled with the pinned glslang, before every build |
| [game-files](crates/game-files/README.md) | The read stage: the .nup, the romfs index, the code modules, the checks, the mods' ExeFS patches |
| [build-core](crates/build-core/README.md) | What every stage shares: the events, errors, jobs, the memory gate, files, keys, the lock |
| [build-compile](crates/build-compile/README.md) | The compile: units, keys, the object store, the scheduler, the links |
| [build-assets](crates/build-assets/README.md) | The finish's assets: texts, button prompts, shader list, pipeline lists, icons |
| [build-driver](crates/build-driver/README.md) | The driver: the stages in order, the work folder, the stores, the game folder |
| [build-tools](crates/build-tools/README.md) | `tools.lock` read, its tools downloaded, checked and unpacked: everything that builds Claysong and its builder |
| [blobstore](crates/blobstore/README.md) | Files kept once by their content (a blob a file's bytes, by their SHA-256) |
| [launcher-profile](crates/launcher-profile/README.md) | A launcher profile's folder (`profile.json`, `settings.ini`, `saves/`, `mods/`), given to the builder and the game |
| [crash](crates/crash/README.md) | After the game ends: whether it crashed, the crash window's decisions, the crash and build reports, the diagnostics bundle |
| [ui](crates/ui/README.md) | The builder's windows under `--output user` (Slint, software rendering) |
| [net-broker](crates/net-broker/README.md) | Mods' network engine, run in the builder as the game's broker |
| [release](crates/release/README.md) | Claysong's releases as a player's builder installs them: `fetch` |
| [longshot-builder](crates/claysong-builder/README.md) | The command the launcher runs, and `dev`: the lifter's own commands, for developers |
| [longshot-packager](crates/claysong-packager/README.md) | What packages a release of longshot-builder, run by the release's jobs, never shipped |
| [synthetic-game](crates/synthetic-game/README.md) | The builder end to end on a synthetic game |
| [rt](rt/README.md) | The runtime (C) the lifted code and the host share |

How they depend on each other, from the Cargo.toml files: an arrow goes from a crate to one it uses. An edge that a
longer path already gives is left out (each README lists every direct dependency); the dashed edges are a test's.

```mermaid
graph TD
    subgraph commands
        longshot_builder[longshot-builder]
        longshot_packager[longshot-packager]
    end
    subgraph tests
        synthetic_game[synthetic-game]
    end
    subgraph builder
        build_driver[build-driver]
        build_compile[build-compile]
        build_assets[build-assets]
        game_files[game-files]
        crash
        ui
        release
        net_broker[net-broker]
        build_core[build-core]
        build_tools[build-tools]
        launcher_profile[launcher-profile]
        blobstore
        gen_shaders[gen-shaders]
    end
    subgraph lifter
        lift
        edits
        sites
        cfg
        sem
        passes
        llvm
        mir
        profile
        image
        a64
    end

    longshot_builder --> build_driver
    longshot_builder --> gen_shaders
    longshot_builder --> release
    longshot_builder --> ui
    longshot_packager --> build_driver
    longshot_packager --> release
    synthetic_game -.-> build_driver
    synthetic_game -.->|testkit| game_files

    build_driver --> build_assets
    build_driver --> build_compile
    build_driver --> crash
    build_driver --> net_broker
    build_driver --> lift
    build_assets --> game_files
    build_compile --> build_core
    crash --> build_core
    ui --> crash
    release --> build_core
    game_files --> build_core
    blobstore --> build_core
    build_core --> build_tools
    build_core --> launcher_profile

    lift --> edits
    lift --> sem
    lift --> passes
    lift --> llvm
    edits --> sites
    edits --> mir
    sites --> cfg
    cfg --> a64
    cfg --> image
    image --> game_files
    sem --> a64
    sem --> mir
    passes --> mir
    passes -.-> sem
    llvm --> mir
    llvm --> profile
```

Nothing in `builder/` holds or is made from the game.
