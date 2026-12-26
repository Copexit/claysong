//! Compiles the vendored QuickJS-ng (`third_party/quickjs-ng`) and the crate's shim (`shim/qjs_shim.c`) into one static
//! library, `claysong_quickjs`, with the `cc` crate: the compiler and flags right for each target, MinGW's
//! `x86_64-pc-windows-gnullvm` included.
//!
//! The sources and defines are those `nx2/build.py` built the interpreter with (`QUICKJS_SOURCES`, `QUICKJS_FLAGS`, at
//! the mod API's Phase 5 tip): `claysong_quickjs.c` (upstream's `quickjs.c` included whole, and Claysong's
//! `claysong_qjs_poll_soon` after it, which needs the context's layout), `libregexp.c`, `libunicode.c` and `dtoa.c`;
//! `_GNU_SOURCE`, `QUICKJS_NG_BUILD`, `char` unsigned, `-O2`, `NDEBUG`, and on Windows `WIN32_LEAN_AND_MEAN` and
//! `_WIN32_WINNT=0x0601`. Upstream's own warnings are not ours to fix, so they are off for its files.

use std::path::PathBuf;

fn main() {
    refuse_msvc();
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"));
    let qjs = manifest.join("../../../third_party/quickjs-ng");
    let shim = manifest.join("shim/qjs_shim.c");
    println!("cargo::rerun-if-changed={}", qjs.display());
    println!("cargo::rerun-if-changed={}", shim.display());

    let target = std::env::var("TARGET").unwrap_or_default();
    let windows = target.contains("windows");

    let mut build = cc::Build::new();
    build.include(&qjs).opt_level(2).warnings(false).extra_warnings(false);
    build.define("_GNU_SOURCE", None).define("QUICKJS_NG_BUILD", None).define("NDEBUG", None);
    if windows {
        build.define("WIN32_LEAN_AND_MEAN", None).define("_WIN32_WINNT", "0x0601");
    }
    // (`char` unsigned: GCC and Clang spell it -funsigned-char, MSVC /J)
    build.flag_if_supported("-funsigned-char").flag_if_supported("/J");
    build.flag_if_supported("-Wno-everything");
    for file in ["claysong_quickjs.c", "libregexp.c", "libunicode.c", "dtoa.c"] {
        build.file(qjs.join(file));
    }
    build.file(&shim);
    build.compile("claysong_quickjs");
}

/// No build for MSVC: the builder and the game are built for `x86_64-pc-windows-gnullvm` with llvm-mingw, on Windows too.
fn refuse_msvc() {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        panic!(
            "QuickJS-ng is compiled with clang or GCC, not MSVC's compiler: Claysong is built for x86_64-pc-windows-gnullvm with tools.lock's \
             llvm-mingw, which `python -I scripts/dev.py cargo -- ...` gives cargo (docs/dev/setup.md, \"Windows\")"
        );
    }
}
