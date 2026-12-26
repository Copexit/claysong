//! The checks on a linked image: the 2 GB limit its RIP-relative code can address (PE and ELF, each side of it, and a
//! file that is neither), and the renderer module's unresolved symbols with the C and C++ runtimes' versioned imports
//! left out; and a game module's imports, which the runtime's executable must export.

use build_compile::linking::{IMAGE_LIMIT, image_span, image_too_big};
use std::path::{Path, PathBuf};

fn dir(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("linking_guards").join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A PE32+ header whose OptionalHeader.SizeOfImage is `size`.
fn pe(size: u32) -> Vec<u8> {
    let mut d = vec![0u8; 0x200];
    d[..2].copy_from_slice(b"MZ");
    d[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    d[0x80..0x84].copy_from_slice(b"PE\0\0");
    d[0x80 + 24..0x80 + 26].copy_from_slice(&0x20Bu16.to_le_bytes());
    d[0x80 + 24 + 56..0x80 + 24 + 60].copy_from_slice(&size.to_le_bytes());
    d
}

/// A 64-bit little-endian ELF with these PT_LOAD segments (vaddr, memsz) and a PT_NOTE that would reach further.
fn elf(loads: &[(u64, u64)]) -> Vec<u8> {
    let (phoff, phentsize) = (0x40usize, 0x38usize);
    let phnum = loads.len() + 1;
    let mut d = vec![0u8; phoff + phentsize * phnum];
    d[..4].copy_from_slice(b"\x7fELF");
    d[4] = 2;
    d[5] = 1;
    d[0x20..0x28].copy_from_slice(&(phoff as u64).to_le_bytes());
    d[0x36..0x38].copy_from_slice(&(phentsize as u16).to_le_bytes());
    d[0x38..0x3A].copy_from_slice(&(phnum as u16).to_le_bytes());
    let entries = loads.iter().map(|&(v, m)| (1u32, v, m)).chain([(4u32, 0, u64::MAX / 2)]);
    for (i, (kind, vaddr, memsz)) in entries.enumerate() {
        let e = phoff + i * phentsize;
        d[e..e + 4].copy_from_slice(&kind.to_le_bytes());
        d[e + 0x10..e + 0x18].copy_from_slice(&vaddr.to_le_bytes());
        d[e + 0x28..e + 0x30].copy_from_slice(&memsz.to_le_bytes());
    }
    d
}

#[test]
fn a_pe_image_each_side_of_the_limit() {
    let d = dir("pe");
    let limit = IMAGE_LIMIT as u32;
    for (size, big) in [(limit - 0x1000, false), (limit, true), (limit + 0x1000, true)] {
        let exe = d.join("game.exe");
        std::fs::write(&exe, pe(size)).unwrap();
        assert_eq!(image_span(&exe), Some(u64::from(size)));
        let said = image_too_big(&exe);
        assert_eq!(said.is_some(), big, "{size:#x}");
        assert_eq!(exe.exists(), !big, "an image past the limit is deleted, so nothing starts it");
        if let Some(s) = said {
            assert!(s.starts_with("linking FAILED: the game's image is 2048 MB, past the 2048 MB"), "{s}");
        }
    }
}

#[test]
fn an_elf_image_spans_its_loads_only() {
    let d = dir("elf");
    let exe = d.join("game");
    let base = 0x40_0000u64;
    for (loads, span) in [
        (vec![(base, 0x1000), (base + 0x10_0000, IMAGE_LIMIT - 0x10_0000 - 1)], IMAGE_LIMIT - 1),
        (vec![(base + 0x10_0000, IMAGE_LIMIT - 0x10_0000), (base, 0x1000)], IMAGE_LIMIT),
    ] {
        std::fs::write(&exe, elf(&loads)).unwrap();
        assert_eq!(image_span(&exe), Some(span), "from the lowest load to the highest end, the note aside");
        assert_eq!(image_too_big(&exe).is_some(), span >= IMAGE_LIMIT);
    }
    std::fs::write(&exe, elf(&[(u64::MAX - 0x10, 0x1000)])).unwrap();
    assert_eq!(image_span(&exe), Some(0x10), "a segment's end past 2^64 does not wrap");
}

#[test]
fn a_file_that_is_neither_is_left_alone() {
    let d = dir("neither");
    let f = d.join("x");
    let mut not_pe = pe(u32::MAX);
    not_pe[0x80..0x84].copy_from_slice(b"NE\0\0");
    let mut elf32 = elf(&[(0, IMAGE_LIMIT * 2)]);
    elf32[4] = 1;
    for data in [b"#!/bin/sh\n".to_vec(), Vec::new(), b"MZ".to_vec(), not_pe, elf32] {
        std::fs::write(&f, &data).unwrap();
        assert_eq!(image_span(&f), None);
        assert_eq!(image_too_big(&f), None);
        assert!(f.exists());
    }
    assert_eq!(image_span(&d.join("missing")), None);
}

#[cfg(unix)]
#[test]
fn only_the_runtimes_versioned_imports_are_resolved() {
    use build_compile::linking::vk_unresolved;
    use std::os::unix::fs::PermissionsExt;
    let d = dir("nm");
    // (what `nm -D --undefined-only` prints of the renderer's module: llvm-nm keeps the versions)
    let listing = "                 w __cxa_finalize@GLIBC_2.2.5\n\
                   \x20                U memcpy@GLIBC_2.14\n\
                   \x20                U __cxa_begin_catch@CXXABI_1.3\n\
                   \x20                U _ZNSt6vectorIiSaIiEE17_M_realloc_insertEv@GLIBCXX_3.4.21\n\
                   \x20                U _Unwind_Resume@GCC_3.0\n\
                   \x20                U ___tracy_emit_zone_begin\n\
                   \x20                U hos_frame_ready\n\
                   \x20                U _ZN12_GLOBAL__N_15g_cfgE\n";
    std::fs::write(d.join("listing.txt"), listing).unwrap();
    let nm = d.join("nm");
    std::fs::write(
        &nm,
        format!(
            "#!/bin/sh\n[ \"$1 $2\" = \"-D --undefined-only\" ] || exit 2\ncat '{}'\n",
            d.join("listing.txt").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&nm, std::fs::Permissions::from_mode(0o755)).unwrap();
    let module = d.join("liblongshot_vk.so");
    let bad = vk_unresolved(Some(&nm), &module, false).unwrap().unwrap();
    assert_eq!(bad, ["___tracy_emit_zone_begin", "hos_frame_ready", "_ZN12_GLOBAL__N_15g_cfgE"]);
    let bad = vk_unresolved(Some(&nm), &module, true).unwrap().unwrap();
    assert_eq!(bad, ["hos_frame_ready", "_ZN12_GLOBAL__N_15g_cfgE"], "a Tracy build has Tracy's C API");
    std::fs::write(d.join("listing.txt"), "                 U memcpy@GLIBC_2.14\n").unwrap();
    assert_eq!(vk_unresolved(Some(&nm), &module, false).unwrap(), None);
    assert_eq!(vk_unresolved(None, &module, false).unwrap(), None, "no nm: a guard, not a dependency");
    std::fs::write(&nm, "#!/bin/sh\nexit 1\n").unwrap();
    assert_eq!(vk_unresolved(Some(&nm), &module, false).unwrap(), None, "an nm that fails says nothing");
}

/// clang and lld from the PATH; a test fails without them unless `CLAYSONG_NO_CLANG=1` (as compile_linking's).
#[cfg(target_os = "linux")]
fn clang_and_lld() -> Option<PathBuf> {
    let found =
        build_compile::toolchain::which("clang").filter(|_| build_compile::toolchain::which("ld.lld").is_some());
    if found.is_none() && std::env::var("CLAYSONG_NO_CLANG").as_deref() != Ok("1") {
        panic!("no clang and ld.lld to linking the tests' modules with (CLAYSONG_NO_CLANG=1 passes over these checks)");
    }
    found
}

#[cfg(target_os = "linux")]
fn cc(clang: &Path, args: &[&str]) {
    let st = std::process::Command::new(clang).arg("-fuse-ld=lld").args(args).status().unwrap();
    assert!(st.success(), "clang {args:?}");
}

/// The export-list check (the runtime design's): a game module's imports are read from its dynamic table (the C
/// runtime's versioned ones left to libc, strong and weak apart), and an executable linked with the import lists
/// exports every one, while one linked without them is said to miss them.
#[cfg(target_os = "linux")]
#[test]
fn a_game_module_s_imports_are_the_executable_s_exports() {
    use build_compile::linking::{Imports, MODULE_VERSION_SCRIPT, missing_exports, module_imports, write_import_lists};
    let Some(clang) = clang_and_lld() else { return };
    let d = dir("imports");
    let p = |n: &str| d.join(n).display().to_string();
    std::fs::write(
        d.join("module.c"),
        "#include <string.h>\n\
         void runtime_call(int);\n\
         extern int runtime_data;\n\
         __attribute__((weak)) void runtime_maybe(void);\n\
         static int own(int x) { return x * 3; }\n\
         int inside(int x) { return own(x) + 1; }\n\
         __attribute__((visibility(\"default\"))) int ls_game_module(char *d, const char *s, int n) {\n\
         \x20   memcpy(d, s, (size_t)n); runtime_call(inside(runtime_data)); if (runtime_maybe) runtime_maybe(); return 0;\n\
         }\n",
    )
    .unwrap();
    std::fs::write(d.join("game.ver"), MODULE_VERSION_SCRIPT).unwrap();
    cc(&clang, &["-fPIC", "-fvisibility=hidden", "-c", &p("module.c"), "-o", &p("module.o")]);
    cc(&clang, &["-shared", &format!("-Wl,--version-script={}", p("game.ver")), &p("module.o"), "-o", &p("game.so")]);
    let imports = module_imports(&d.join("game.so")).unwrap();
    assert_eq!(
        imports,
        Imports { strong: vec!["runtime_call".into(), "runtime_data".into()], weak: vec!["runtime_maybe".into()] },
        "memcpy is libc's (versioned), inside and own are the module's own (local)"
    );
    // (the runtime: its functions in an archive, which nothing of the executable names, as the game's Rust is)
    std::fs::write(d.join("lib.c"), "int runtime_data = 7;\nvoid runtime_call(int x) { (void)x; }\n").unwrap();
    std::fs::write(d.join("main.c"), "int main(void) { return 0; }\n").unwrap();
    cc(&clang, &["-c", &p("lib.c"), "-o", &p("lib.o")]);
    let ar = build_compile::toolchain::which("llvm-ar").or_else(|| build_compile::toolchain::which("ar")).unwrap();
    assert!(std::process::Command::new(ar).args(["rcs", &p("libruntime.a"), &p("lib.o")]).status().unwrap().success());
    cc(&clang, &[&p("main.c"), &p("libruntime.a"), "-o", &p("bare")]);
    assert_eq!(missing_exports(&d.join("bare"), &imports).unwrap(), ["runtime_call", "runtime_data"]);
    write_import_lists(&d.join("game_imports.ld"), &d.join("game_imports.list"), &imports).unwrap();
    cc(
        &clang,
        &[
            &p("main.c"),
            &p("game_imports.ld"),
            &format!("-Wl,--export-dynamic-symbol-list={}", p("game_imports.list")),
            &p("libruntime.a"),
            "-o",
            &p("runtime"),
        ],
    );
    assert_eq!(missing_exports(&d.join("runtime"), &imports).unwrap(), Vec::<String>::new());
    assert!(module_imports(&d.join("main.c")).is_err(), "not an ELF");
}
