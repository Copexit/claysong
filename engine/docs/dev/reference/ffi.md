# The C–Rust line

The game side is Rust (`game/`); the host and the renderer are C and C++ (`host/`, `gpu/`). They meet at two headers,
and each side's declarations are generated from the other's, so a function is written down once and the two languages
cannot disagree on its signature ([architecture](architecture.md#the-game-side) says what belongs on which side).

| File | What it is | Made from | By |
|---|---|---|---|
| [`game/game.h`](../../../game/game.h) | What the game gives the host and the renderer | `game/crates/longshot-game`'s exports | cbindgen, in `ffi-gen` |
| [`game/crates/host-sys/src/ffi.rs`](../../../game/crates/host-sys/src/ffi.rs) | What the host gives the game, as Rust | [`host/game_host.h`](../../../host/game_host.h)'s declarations below its "ffi-gen" line | `ffi-gen` |

Both are checked in, so neither a player's build nor the game's build runs the generator: it is a developer's tool,
[`game/tools/ffi-gen`](../../../game/tools/ffi-gen). After a change to either source:

```
cargo run -p ffi-gen            # writes both files
cargo run -p ffi-gen -- --check # writes nothing; exit 1 naming each file that is stale
```

CI's `rust` job runs the `--check` beside `schema-gen`'s (and `ffi-gen`'s own test compares the files too), so a pull
request whose generated files are stale fails.

## game.h, from the Rust

cbindgen reads `longshot-game`'s source (no compiler, no libclang) and writes, in the crate's module order:

- every `#[unsafe(no_mangle)] extern "C"` function, with its Rust doc comment;
- the `#[repr(C)]` types those functions name (`GamePass`, `GameSettingRow`, ...), field for field;
- every `pub const GAME_*` of the crate, as a `#define` (the crate's other `pub const`s are its own and left out).

So a new export is a Rust function and nothing else; a constant the C needs is a `pub const GAME_*` beside the code that
uses its value. A value owned by another crate is a `GAME_*` with a compile-time check that the two agree
(`const _: () = assert!(GAME_PAD_ROUTES == ROUTES);`), or a test where only a test can see both.

What C declares elsewhere is named, not defined, in game.h: `HosControlGameWatch` (`host/control.h`), the UI's
`MkwUiFrame`, `MkwUiInput` and `MkwUiOutput` (`gpu/vk/ui_draw.h`) and `Ctx` (the lift's `a64.h`). `ffi-gen`'s
`game_h.rs` lists them, and the headers game.h includes (`phases.h`, `settings_abi.h`,
`settings_caps.h`).

## ffi.rs, from game_host.h

`ffi-gen` reads the part of `host/game_host.h` below its `/* ==== ffi-gen:` comment, to the end of its `extern "C"`
block. That part is plain C, one declaration at a time:

- each function or `extern` global the game's Rust calls, once, as the host defines it (a declaration of the same
  function in another host header must agree with it, and the compiler holds the host's definition to it);
- a comment just above a declaration is its doc (none is an error; a comment after it on its line is too);
- a `/* ---- title */` comment starts a section; `#ifdef _WIN32` ... `#endif` makes `#[cfg(windows)]` items.

The C types are mapped as C's ABI says (`int` `c_int`, `size_t` `usize`, `const T *` `*const T`, an array parameter a
pointer, a pointer to a function an `unsafe extern "C" fn`); a named type (a record, `Ctx`, a settings snapshot) must be
in `host_rs.rs`'s `NAMED`, which says its Rust. An `extern` global of an integer type that is not `const` is bound as
the atomic of its size, since the host writes it while the game side reads it; a float or a pointer as itself; an array
as its first element.

The records the declarations take (`GameCallMore`, `MovieCam`, `HosPad`, `HosNetEvent`, `ModWatchStats`, ...) are
written by hand in [`host-sys/src/ffi_types.rs`](../../../game/crates/host-sys/src/ffi_types.rs), laid out as the header
that defines each says (`MovieMenu` and `HosPad` with a compile-time check of their size and places); `ffi.rs`
re-exports them.

The declarations above the line are the host's own, which host files share through the header and the game does not
bind.
