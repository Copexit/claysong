//! A commit's `longshot-builder` compiled as the release compiles one (scripts/longshot_builder.py's `build`), with what
//! the commit pins alone: tools.lock's Rust, the crates its Cargo.lock pins (cargo checks each against the lock's
//! SHA-256) in a cargo home of the cache's, and tools.lock's C and C++ compiler, linker and archiver (Linux: clang and
//! lld against the sysroot, glibc 2.35, libstdc++ linked in; Windows: llvm-mingw, the C runtime and libc++ linked in).
//! Nothing of the environment's Rust, Cargo or C settings is passed on. The caller runs the commands made here.

use crate::archive::{sha256_file, sha256_text};
use crate::cache::mark_used;
use crate::install::{Tools, remove_tree};
use crate::{SYSTEM, TRIPLE};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The profile a builder is compiled in: the release's.
pub const PROFILE: &str = "dist";
/// The memory one of cargo's compilers takes, about: cargo's jobs are as many as the memory free holds of these.
pub const COMPILER_MB: u64 = 1024;

fn exe(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
}

/// The toolchain a source pins, as cargo is given it.
#[derive(Clone, Debug)]
pub struct Toolchain {
    /// tools.lock's `rust` (its `bin/cargo`, `bin/rustc`).
    pub rust: PathBuf,
    /// The cargo home: the crates' registry and its downloads, kept.
    pub home: PathBuf,
    /// The C compiler, which links too (Linux: a small script running the tools' clang with their sysroot and lld).
    pub cc: PathBuf,
    /// The C++ compiler.
    pub cxx: PathBuf,
    /// The archiver.
    pub ar: PathBuf,
    /// tools.lock's `shaderc`'s library folder.
    pub shaderc: PathBuf,
    /// tools.lock's `glslang`'s program, which compiles the tree's own shaders.
    pub glslang: PathBuf,
    /// Folders put on the PATH after the Rust's (Windows: llvm-mingw's `bin/`).
    pub path: Vec<PathBuf>,
    /// What all of it is, in one hash.
    pub key: String,
}

impl Toolchain {
    /// The toolchain of `tools` (a source's, installed), its scripts and cargo home in the cache folder `fs`.
    pub fn of(tools: &Tools, fs: &Path) -> Result<Toolchain, String> {
        let there = |p: PathBuf| {
            if p.exists() { Ok(p) } else { Err(format!("the source's build tools have no {}", p.display())) }
        };
        let glslang = tools.dir("glslang")?.join("bin");
        let glslang = there(glslang.join(exe("glslangValidator"))).or_else(|_| there(glslang.join(exe("glslang"))))?;
        let (cc, cxx, ar, path) = if cfg!(windows) {
            let bin = tools.dir("llvm-mingw")?.join("bin");
            let of = |n: &str| there(bin.join(exe(n)));
            (of("x86_64-w64-mingw32-clang")?, of("x86_64-w64-mingw32-clang++")?, of("llvm-ar")?, vec![bin.clone()])
        } else {
            let clang = there(tools.dir("llvm")?.join("bin/clang"))?;
            let sysroot = tools.dir("sysroot")?;
            there(sysroot.join("usr/lib"))?;
            let ar = there(tools.dir("llvm-ar")?.join("bin/llvm-ar"))?;
            let bin = fs.join("bin");
            (script(&bin, "cc", &clang, sysroot)?, script(&bin, "c++", &clang, sysroot)?, ar, vec![bin])
        };
        let dirs: String = tools.dirs.values().map(|d| format!("{}\n", d.display())).collect();
        Ok(Toolchain {
            rust: tools.dir("rust")?.to_path_buf(),
            home: fs.join("cargo"),
            cc,
            cxx,
            ar,
            shaderc: there(tools.dir("shaderc")?.join("lib"))?,
            glslang,
            path,
            key: sha256_text(&format!("{SYSTEM} {PROFILE}\n{dirs}")),
        })
    }

    /// `cargo <its arguments to be added>` in `dir` with this toolchain's environment and none of the PC's settings;
    /// `flags` rustc's flags for the target (build scripts and proc macros get none, as `--target` is always given),
    /// each one whole: `CARGO_ENCODED_RUSTFLAGS`, not `RUSTFLAGS`, which cargo splits at every space.
    pub fn cargo(&self, dir: &Path, flags: &[String]) -> Command {
        let mut c = Command::new(self.rust.join("bin").join(exe("cargo")));
        c.current_dir(dir);
        for (k, _) in std::env::vars_os() {
            if not_passed_on(&k.to_string_lossy()) {
                c.env_remove(&k);
            }
        }
        let mut dirs = vec![self.rust.join("bin")];
        dirs.extend(self.path.iter().cloned());
        dirs.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()));
        if let Ok(p) = std::env::join_paths(dirs) {
            c.env("PATH", p);
        }
        let under = TRIPLE.replace('-', "_");
        c.env("RUSTC", self.rust.join("bin").join(exe("rustc")))
            .env("CARGO_HOME", &self.home)
            .env(format!("CARGO_TARGET_{}_LINKER", under.to_uppercase()), &self.cc)
            .env("CARGO_ENCODED_RUSTFLAGS", flags.join("\x1f"))
            // (a wrapper in a config file of the PC's, ~/.cargo/config.toml, set to none)
            .env("RUSTC_WRAPPER", "")
            .env("CARGO_BUILD_RUSTC_WRAPPER", "")
            .env("RUSTC_WORKSPACE_WRAPPER", "")
            .env("CARGO_TERM_COLOR", "never")
            // (a whole path each, a space in it or not)
            .env(format!("CC_{under}"), &self.cc)
            .env(format!("CXX_{under}"), &self.cxx)
            .env(format!("AR_{under}"), &self.ar)
            // (the C++ runtime is linked in by name, flags(): the cc crate's own -lstdc++ or -lc++ is turned off)
            .env(format!("CXXSTDLIB_{under}"), "")
            .env("SHADERC_LIB_DIR", &self.shaderc)
            .env("CLAYSONG_GLSLANG", &self.glslang);
        c
    }

    /// `cargo fetch` of the crates the Cargo.lock at `dir` pins.
    pub fn fetch(&self, dir: &Path) -> Command {
        let mut c = self.cargo(dir, &[]);
        c.args(["fetch", "--locked", "--target", TRIPLE]);
        c
    }

    /// `cargo tree`, whose output [`units`] counts: what a build of `longshot-builder` compiles.
    pub fn tree(&self, dir: &Path) -> Command {
        let mut c = self.cargo(dir, &[]);
        c.args(["tree", "--locked", "--offline", "-p", "longshot-builder", "-e", "normal,build", "--prefix", "none"])
            .args(["--target", TRIPLE]);
        c
    }

    /// `cargo build <args>` in `dir` with `flags`, `jobs` at once, into `target`; its messages JSON on stdout
    /// ([`compiled`]).
    pub fn build(&self, dir: &Path, args: &[&str], flags: &[String], jobs: usize, target: &Path) -> Command {
        let mut c = self.cargo(dir, flags);
        c.args(["build", "--locked", "--offline", "--target", TRIPLE, "--jobs", &jobs.max(1).to_string()])
            .args(["--message-format", "json-render-diagnostics"])
            .args(args)
            .env("CARGO_TARGET_DIR", target);
        c
    }

    /// The `cargo build` of the source at `src`'s `longshot-builder`, the release's, and the program it makes.
    pub fn builder(&self, src: &Path, jobs: usize, target: &Path) -> (Command, PathBuf) {
        let args = ["--profile", PROFILE, "-p", "longshot-builder", "--bin", "longshot-builder"];
        let program = out_dir(target, PROFILE).join(program_name());
        (self.build(src, &args, &builder_flags(src, &self.home), jobs, target), program)
    }
}

/// Whether the environment's variable `k` is kept from cargo: its Rust, Cargo and C settings.
fn not_passed_on(k: &str) -> bool {
    // (Windows' variables have no case)
    let k = &k.to_uppercase()[..];
    let whole = ["CC", "CXX", "AR", "CFLAGS", "CXXFLAGS", "LDFLAGS", "CRATE_CC_NO_DEFAULTS", "SHADERC_LIB_DIR"];
    // (clang's own: headers, libraries and programs of the PC's)
    let clang =
        ["CPATH", "C_INCLUDE_PATH", "CPLUS_INCLUDE_PATH", "LIBRARY_PATH", "COMPILER_PATH", "CCC_OVERRIDE_OPTIONS"];
    // (the cc crate's per-target and host variables: CC_<target>, TARGET_CC, HOST_CC, ...)
    let parts = ["CARGO_", "RUST", "CC_", "CXX_", "AR_", "CFLAGS_", "CXXFLAGS_", "CXXSTDLIB_", "TARGET_", "HOST_"];
    whole.contains(&k) || clang.contains(&k) || parts.iter().any(|p| k.starts_with(p))
}

/// The program cargo makes.
pub fn program_name() -> &'static str {
    if cfg!(windows) { "longshot-builder.exe" } else { "longshot-builder" }
}

/// `--remap-path-prefix=<from>=<to>`: one flag, whatever `from` holds.
pub fn remap(from: &Path, to: &str) -> String {
    format!("--remap-path-prefix={}={to}", from.display())
}

/// The release's flags for the target: Windows, the C runtime linked in and no time stamp; Linux, no build id.
pub fn target_flags() -> Vec<String> {
    let f: &[&str] = if cfg!(windows) {
        &["-C", "target-feature=+crt-static", "-C", "link-arg=-Wl,--no-insert-timestamp"]
    } else {
        &["-C", "link-arg=-Wl,--build-id=none"]
    };
    f.iter().map(|s| s.to_string()).collect()
}

/// The release's flags for the builder of the tree at `src`: the tree's and the crates' paths by names of their own (no
/// path of this PC in it), [`target_flags`], and the C++ runtime linked in by name, so it loads none a PC may lack.
pub fn builder_flags(src: &Path, home: &Path) -> Vec<String> {
    let mut f = vec![
        remap(src, "claysong"),
        remap(&src.join("builder"), "rust"),
        remap(&home.join("registry").join("src"), "crates"),
    ];
    f.extend(target_flags());
    let runtime: &[&str] = if cfg!(windows) { &["libc++.a", "libc++abi.a"] } else { &["libstdc++.a"] };
    for lib in runtime {
        f.extend(["-C".to_string(), format!("link-arg=-l:{lib}")]);
    }
    f
}

/// The folder cargo puts `--target`'s `profile` in, under `target`.
pub fn out_dir(target: &Path, profile: &str) -> PathBuf {
    target.join(TRIPLE).join(profile)
}

/// Linux: `<dir>/<name>` (`cc`, `c++`), a script that runs `clang` against `sysroot` with lld, as the release links;
/// written when it is not that already.
fn script(dir: &Path, name: &str, clang: &Path, sysroot: &Path) -> Result<PathBuf, String> {
    let q = |p: &Path| format!("'{}'", p.display().to_string().replace('\'', "'\\''"));
    let mode = if name == "c++" { " --driver-mode=g++" } else { "" };
    let text = format!(
        "#!/bin/sh\n# a source build's {name}: tools.lock's clang, its sysroot (glibc 2.35), lld\nexec {}{mode} \
         --sysroot={} -fuse-ld=lld -Qunused-arguments \"$@\"\n",
        q(clang),
        q(sysroot)
    );
    let path = dir.join(name);
    if std::fs::read_to_string(&path).ok().as_deref() != Some(&text) {
        let at = |e: std::io::Error| format!("{}: {e}", path.display());
        std::fs::create_dir_all(dir).map_err(at)?;
        let new = dir.join(format!("{name}.new"));
        std::fs::write(&new, &text).map_err(at)?;
        crate::archive::executable(&new, true)?;
        std::fs::rename(&new, &path).map_err(at)?;
    }
    Ok(path)
}

/// The packages `cargo tree`'s output names, each once: what a build compiles, a bar's whole.
pub fn units(tree: &str) -> usize {
    let names: std::collections::BTreeSet<String> =
        tree.lines().map(|l| l.split_whitespace().take(2).collect::<Vec<_>>().join(" ")).collect();
    names.into_iter().filter(|n| !n.is_empty()).count()
}

/// Whether a line of cargo's JSON messages says a crate is compiled (a build script's own compile left out).
pub fn compiled(line: &str) -> bool {
    line.starts_with("{\"reason\":\"compiler-artifact\"") && !line.contains("\"kind\":[\"custom-build\"]")
}

/// How far a build is: `done` crates of `whole` (each crate once; the build also compiles the host's copies).
pub fn progress(done: usize, whole: usize) -> f64 {
    if whole == 0 { 0.0 } else { (done as f64 / (whole as f64 * 1.25)).min(0.97) }
}

/// The compiled builder of `commit` kept in the cache folder `fs`, when it is the bytes its record names, made with the
/// toolchain `key` of the source whose archive has this SHA-256 (an archive only says which commit it is of).
pub fn kept(fs: &Path, commit: &str, archive: &str, key: &str) -> Option<PathBuf> {
    let exe = fs.join("builders").join(commit).join(program_name());
    let record = std::fs::read_to_string(exe.with_file_name("record")).ok()?;
    let sha = sha256_file(&exe).ok()?.0;
    (record == format!("{key} {archive} {sha}\n")).then(|| {
        mark_used(exe.parent().unwrap_or(fs));
        exe
    })
}

/// The libraries a program's headers say it loads: a PE's imports, an ELF's `DT_NEEDED`. None for what is neither.
fn loads(b: &[u8]) -> Option<Vec<String>> {
    let le = |at: usize, n: usize| -> Option<usize> {
        Some(b.get(at..at.checked_add(n)?)?.iter().rev().fold(0usize, |v, x| (v << 8) | usize::from(*x)))
    };
    let text = |at: usize| -> Option<String> {
        let s = b.get(at..)?;
        Some(String::from_utf8_lossy(&s[..s.iter().position(|c| *c == 0)?]).into_owned())
    };
    let mut out = Vec::new();
    if b.starts_with(b"MZ") {
        let pe = le(0x3c, 4)?;
        let (sections, opt) = (le(pe + 6, 2)?, pe + 24);
        let table = opt + le(pe + 20, 2)?;
        // (a PE32+'s import directory, the second; where an address is in the file, by its section)
        let mut rva = le(opt + 112 + 8, 4)?;
        let file = |rva: usize| {
            (0..sections).find_map(|i| {
                let s = table + i * 40;
                let (size, at, raw) = (le(s + 8, 4)?, le(s + 12, 4)?, le(s + 20, 4)?);
                (at..at + size).contains(&rva).then(|| raw + rva - at)
            })
        };
        while rva != 0 {
            let name = le(file(rva)? + 12, 4)?;
            if name == 0 {
                break;
            }
            out.push(text(file(name)?)?);
            rva += 20;
        }
        return Some(out);
    }
    if !b.starts_with(b"\x7fELF\x02\x01") {
        return None;
    }
    let (headers, size, count) = (le(40, 8)?, le(58, 2)?, le(60, 2)?);
    let section = |i: usize| headers + i * size;
    for s in (0..count).map(section).filter(|s| le(s + 4, 4) == Some(6)) {
        let (at, len, strings) = (le(s + 24, 8)?, le(s + 32, 8)?, le(section(le(s + 40, 4)?) + 24, 8)?);
        for d in (at..at + len).step_by(16) {
            match le(d, 8)? {
                0 => break,
                1 => out.push(text(strings + le(d + 8, 8)?)?),
                _ => {}
            }
        }
    }
    Some(out)
}

/// What the program loads that a player's PC need not have: a C++ runtime, or one of the compiler's own libraries.
fn foreign(program: &[u8]) -> Vec<String> {
    let of = ["libc++", "libstdc++", "libunwind", "libwinpthread", "libgcc_s_", "libshaderc"];
    let loads = loads(program).unwrap_or_else(|| vec!["(no program's headers)".into()]);
    loads.into_iter().filter(|l| l.starts_with('(') || of.iter().any(|f| l.to_lowercase().starts_with(f))).collect()
}

/// The builder `program` of `commit`, compiled with the toolchain `key`, kept in the cache folder `fs`: its path there.
/// Refused when it loads a library no player's PC has ([`foreign`]).
pub fn keep(fs: &Path, commit: &str, archive: &str, key: &str, program: &Path) -> Result<PathBuf, String> {
    let foreign = foreign(&std::fs::read(program).map_err(|e| format!("{}: {e}", program.display()))?);
    if !foreign.is_empty() {
        return Err(format!(
            "the builder loads {}, which a PC need not have: it must be linked in",
            foreign.join(", ")
        ));
    }
    let dir = fs.join("builders").join(commit);
    let exe = dir.join(program_name());
    let at = |e: std::io::Error| format!("{}: {e}", exe.display());
    remove_tree(&dir)?;
    std::fs::create_dir_all(&dir).map_err(at)?;
    std::fs::copy(program, &exe).map_err(at)?;
    std::fs::write(dir.join("record"), format!("{key} {archive} {}\n", sha256_file(&exe)?.0)).map_err(at)?;
    mark_used(&dir);
    Ok(exe)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::tests::scratch;

    /// A toolchain of made-up tools, and the folder they are in.
    fn toolchain(d: &Path) -> Toolchain {
        let mut tools = Tools::default();
        let files: &[(&str, &[&str])] = &[
            ("rust", &["bin/rustc"]),
            ("glslang", &["bin/glslangValidator", "bin/glslang.exe"]),
            ("shaderc", &["lib/libshaderc_combined.a"]),
            ("llvm", &["bin/clang"]),
            ("llvm-ar", &["bin/llvm-ar"]),
            ("sysroot", &["usr/lib/x"]),
            (
                "llvm-mingw",
                &["bin/x86_64-w64-mingw32-clang.exe", "bin/x86_64-w64-mingw32-clang++.exe", "bin/llvm-ar.exe"],
            ),
        ];
        for (tool, names) in files {
            for n in *names {
                let p = d.join(tool).join(n);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, b"").unwrap();
            }
            tools.dirs.insert(tool.to_string(), d.join(tool));
        }
        Toolchain::of(&tools, &d.join("fs")).unwrap()
    }

    #[test]
    fn cargo_gets_the_toolchain_and_none_of_the_pc_s_settings() {
        let d = scratch("toolchain it's");
        let t = toolchain(&d);
        let c = t.cargo(Path::new("/src"), &["-C".into(), "x y".into()]);
        let env: std::collections::HashMap<String, Option<String>> = c
            .get_envs()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_string_lossy().into_owned())))
            .collect();
        let under = TRIPLE.replace('-', "_");
        let is = |k: &str, v: &Path| assert_eq!(env[k].as_deref().map(Path::new), Some(v), "{k}");
        is(&format!("CARGO_TARGET_{}_LINKER", under.to_uppercase()), &t.cc);
        is(&format!("AR_{under}"), &t.ar);
        is(&format!("CXX_{under}"), &t.cxx);
        is("SHADERC_LIB_DIR", &d.join("shaderc/lib"));
        is("CARGO_HOME", &d.join("fs/cargo"));
        assert_eq!(env["CARGO_ENCODED_RUSTFLAGS"].as_deref(), Some("-C\x1fx y"));
        assert_eq!(env[&format!("CXXSTDLIB_{under}")].as_deref(), Some(""));
        let first = std::env::split_paths(env["PATH"].as_deref().unwrap()).next().unwrap();
        assert_eq!(first, d.join("rust/bin"));
        for k in ["RUSTFLAGS", "CARGO_BUILD_TARGET", "CC", "HOST_CC", "CFLAGS_x", "SHADERC_LIB_DIR", "RUSTUP_TOOLCHAIN"]
        {
            assert!(not_passed_on(k), "{k}");
        }
        assert!(!not_passed_on("PATH") && !not_passed_on("HOME") && !not_passed_on("CLAYSONG_CACHE"));
        #[cfg(unix)]
        {
            let text = std::fs::read_to_string(&t.cxx).unwrap();
            assert!(text.contains("it'\\''s") && text.contains("--driver-mode=g++ --sysroot="), "{text}");
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&t.cc).unwrap().permissions().mode() & 0o777, 0o755);
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_builder_is_the_release_s_and_names_no_path_of_this_pc() {
        let d = scratch("flags");
        let t = toolchain(&d);
        let (src, home) = (Path::new("/c/fs/src"), Path::new("/c/cargo"));
        let f = builder_flags(src, home);
        let has = |s: &str| f.iter().any(|x| x == s);
        assert!(has(&format!("--remap-path-prefix={}=claysong", src.display())), "{f:?}");
        assert!(has(&format!("--remap-path-prefix={}=crates", home.join("registry").join("src").display())), "{f:?}");
        assert!(has(if cfg!(windows) { "target-feature=+crt-static" } else { "link-arg=-l:libstdc++.a" }), "{f:?}");
        let (c, program) = t.builder(src, 3, &d.join("target"));
        let args: Vec<_> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert!(args.join(" ").contains("--locked --offline --target") && args.join(" ").contains("--profile dist"));
        assert_eq!(program, d.join("target").join(TRIPLE).join("dist").join(program_name()));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The release's flags reach rustc whole, each path in one flag, whatever its folder's name holds (a space, `&`,
    /// `(`, `'`, non-ASCII). A real cargo, the one running this test, building a library of no dependencies in such a
    /// folder with them; its object names no path of the folder, the remap having held.
    #[test]
    fn the_flags_hold_in_a_folder_with_a_space_in_its_name() {
        let Some(rust) = std::env::var_os("CARGO").and_then(|c| Some(Path::new(&c).parent()?.parent()?.to_path_buf()))
        else {
            return;
        };
        let d = scratch("awkward-path");
        // (the folder as rustc records it, no `..` in it)
        let d = PathBuf::from(std::fs::canonicalize(&d).unwrap().to_str().unwrap().trim_start_matches(r"\\?\"));
        let name = "Portable Programs & (Jane's) ünï";
        let tree = d.join(name);
        std::fs::create_dir_all(tree.join("src")).unwrap();
        std::fs::write(
            tree.join("Cargo.toml"),
            "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
        )
        .unwrap();
        std::fs::write(tree.join("src/lib.rs"), "pub fn here() -> &'static str { file!() }\n").unwrap();
        let mut t = toolchain(&d.join("tools"));
        (t.rust, t.home) = (rust, tree.join("cargo"));
        let out = t
            .cargo(&tree, &builder_flags(&tree, &t.home))
            .args(["build", "--offline", "--lib"])
            .env("CARGO_TARGET_DIR", tree.join("target"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let rlib = std::fs::read(tree.join("target/debug/libprobe.rlib")).unwrap();
        assert!(!rlib.windows(name.len()).any(|w| w == name.as_bytes()), "the library names the folder");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_kept_builder_is_taken_only_whole_and_for_the_same_toolchain() {
        let d = scratch("kept");
        let commit = "a".repeat(40);
        assert!(kept(&d, &commit, "a1", "k").is_none());
        // (what it loads is read of its headers: this test's own program, then a text, no program at all)
        std::fs::write(d.join("made"), b"a builder").unwrap();
        assert!(keep(&d, &commit, "a1", "k", &d.join("made")).unwrap_err().contains("no program"));
        // (built without the builder's flags, as `cargo test` by itself does, this one may load libunwind: refused, rightly)
        let own = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        let own = if foreign(&own).is_empty() { own } else { pe(&["KERNEL32.dll"]) };
        std::fs::write(d.join("made"), own).unwrap();
        let exe = keep(&d, &commit, "a1", "k", &d.join("made")).unwrap();
        assert_eq!(kept(&d, &commit, "a1", "k"), Some(exe.clone()));
        assert!(kept(&d, &commit, "a1", "other").is_none(), "another toolchain");
        assert!(kept(&d, &commit, "a2", "k").is_none(), "another archive that says it is of this commit");
        std::fs::write(&exe, b"changed").unwrap();
        assert!(kept(&d, &commit, "a1", "k").is_none(), "other bytes");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A PE that imports these DLLs, its headers alone: one section at 0x1000, in the file at 0x400.
    fn pe(dlls: &[&str]) -> Vec<u8> {
        let mut b = vec![0u8; 0x400];
        let put = |b: &mut Vec<u8>, at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        b[..2].copy_from_slice(b"MZ");
        put(&mut b, 0x3c, 0x80);
        b[0x86] = 1;
        b[0x94] = 240;
        put(&mut b, 0x98 + 120, 0x1000);
        let s = 0x98 + 240;
        put(&mut b, s + 8, 0x1000);
        put(&mut b, s + 12, 0x1000);
        put(&mut b, s + 20, 0x400);
        b.resize(0x1400, 0);
        let mut name = 0x200;
        for (i, dll) in dlls.iter().enumerate() {
            put(&mut b, 0x400 + i * 20 + 12, 0x1000 + name as u32);
            b[0x400 + name..0x400 + name + dll.len()].copy_from_slice(dll.as_bytes());
            name += dll.len() + 1;
        }
        b
    }

    #[test]
    fn a_program_that_loads_a_c_plus_plus_runtime_is_refused() {
        assert_eq!(loads(&pe(&["KERNEL32.dll", "libc++.dll"])).unwrap(), ["KERNEL32.dll", "libc++.dll"]);
        assert_eq!(foreign(&pe(&["KERNEL32.dll", "libc++.dll"])), ["libc++.dll"]);
        assert!(foreign(&pe(&["KERNEL32.dll", "api-ms-win-crt-heap-l1-1-0.dll"])).is_empty());
        assert!(!foreign(b"text").is_empty());
        let own = loads(&std::fs::read(std::env::current_exe().unwrap()).unwrap()).unwrap();
        assert!(own.iter().any(|l| l.starts_with("libc.so") || l.eq_ignore_ascii_case("kernel32.dll")), "{own:?}");
    }

    #[test]
    fn cargo_s_output_is_counted() {
        assert_eq!(units("a v1 (proc-macro)\nb v2\n\na v1\n"), 2);
        let msg = |kind: &str| format!("{{\"reason\":\"compiler-artifact\",\"target\":{{\"kind\":[\"{kind}\"]}}}}");
        assert!(compiled(&msg("lib")) && !compiled(&msg("custom-build")) && !compiled("{\"reason\":\"x\"}"));
        assert!(progress(1, 0) == 0.0 && progress(1000, 10) < 1.0);
    }
}
