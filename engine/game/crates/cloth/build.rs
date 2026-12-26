//! The cloth kernels (`kernels/*.cpp`, C++ written from the specs in docs/dev/reference/native-cloth/) compiled into
//! this crate, so they reach the game inside `liblongshot_rs.a` with the Rust that calls them.
//!
//! C++ that needs nothing of the C++ runtime: no exceptions, no RTTI, no standard library linked (the game is linked by
//! the C driver). No contraction of products into sums (the kernels' pragmas say so too: `-ffp-contract=fast` would
//! override them). x86-64 at the level the rest of the game is built for ([`target_cpu`]: x86-64-v3 for a release,
//! this CPU's for a build from source, builder/crates/build-compile/src/toolchain.rs), the kernels' SSE4.1, FMA and AVX2
//! forms where it has them. The compiler is the one the builder hands cargo for the game's
//! target (`CXX_<target>`, `build-compile`'s `cc_env`), else cc's default.

const KERNELS: [&str; 13] = [
    "cloth_aabb",
    "cloth_anchor",
    "cloth_bend",
    "cloth_bend_connection",
    "cloth_bones",
    "cloth_capsule",
    "cloth_cull",
    "cloth_connection",
    "cloth_matrices",
    "cloth_skin",
    "cloth_sphere",
    "cloth_tether",
    "cloth_verlet",
];

fn main() {
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() != Ok("x86_64") {
        return;
    }
    refuse_msvc();
    let mut b = cc::Build::new();
    b.cpp(true)
        .cpp_link_stdlib(None)
        .std("c++17")
        .flag("-fno-exceptions")
        .flag("-fno-rtti")
        .flag("-ffp-contract=off")
        .opt_level(2)
        .warnings(false)
        // (GCC, where it is the C++ compiler: its note on the kernels' always_inline helpers)
        .flag_if_supported("-Wno-attributes");
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64") {
        b.flag(format!("-march={}", target_cpu()));
    }
    for k in KERNELS {
        b.file(format!("kernels/{k}.cpp"));
    }
    // (the interfaces' sizes and offsets, which the Rust side's structs are checked against: src/ffi.rs)
    b.file("kernels/layout.cpp");
    println!("cargo:rerun-if-changed=kernels");
    b.compile("cloth_kernels");
}

/// The CPU level the Rust of the game is built for (its `-Ctarget-cpu`, which build-compile takes from the C's
/// `-march`: `x86-64-v3` for a release, `native` for a build from source, `RX_MARCH`'s level), so the kernels run on
/// every CPU the rest of the game does; `x86-64-v3` when cargo is run without one.
fn target_cpu() -> String {
    println!("cargo:rerun-if-env-changed=CARGO_ENCODED_RUSTFLAGS");
    let flags = std::env::var("CARGO_ENCODED_RUSTFLAGS").unwrap_or_default();
    let mut words = flags.split('\x1f');
    let mut cpu = None;
    while let Some(w) = words.next() {
        if let Some(v) = w.strip_prefix("-Ctarget-cpu=") {
            cpu = Some(v.to_string());
        } else if w == "-C"
            && let Some(v) = words.next().and_then(|n| n.strip_prefix("target-cpu="))
        {
            cpu = Some(v.to_string());
        }
    }
    cpu.unwrap_or_else(|| "x86-64-v3".to_string())
}

/// No build for MSVC: the builder and the game are built for `x86_64-pc-windows-gnullvm` with llvm-mingw, on Windows too.
fn refuse_msvc() {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        panic!(
            "the cloth's kernels need clang or GCC, not MSVC's compiler: Claysong is built for x86_64-pc-windows-gnullvm with tools.lock's \
             llvm-mingw, which `python -I scripts/dev.py cargo -- ...` gives cargo (docs/dev/setup.md, \"Windows\")"
        );
    }
}
