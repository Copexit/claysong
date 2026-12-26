//! `mod shaders [folder] [--check]`: a mod's screen effects compiled, each `.glsl` in the mod's folder (outside
//! dot folders, `node_modules` and `dist`) into a `.glsl.spv` beside it, with the game's own compiler (the
//! `effect-compiler` crate: shaderc, glslang inside): the GLSL as a fragment shader, SPIR-V for Vulkan 1.0, keeping
//! its source (glslang's `-g`). (naga's GLSL reader takes no combined `sampler2D`, the template's picture.)
//!
//! The game compiles a mod's `.glsl` itself when the mod asks for the effect, so a mod needs no `.spv` and its package
//! carries none (docs/modding/gfx.md): this command is the author's quick check that each shader compiles and that the
//! effect template takes it (`api::spirv::check`, with the game's reason), and a look at the SPIR-V. `--check`
//! compares each `.spv` with a fresh compile instead of writing it.

use std::ffi::OsString;
use std::path::Path;

use serde_json::json;

use crate::args::Args;
use crate::cx::BuilderCx;
use crate::error::{Error, Result};
use crate::out::Out;

/// Runs `mod shaders`.
pub(crate) fn run(args: &[OsString], _cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("shaders", args, &["--check"], &[])?;
    let dir = Path::new(a.at_most("shaders", 1)?.first().map_or(".", String::as_str));
    let check = a.has("--check");
    let files = shader_files(dir)?;
    if files.is_empty() {
        out.line(format!("{}: no .glsl files: nothing to compile", dir.display()));
    }
    let mut failed: Vec<String> = Vec::new();
    let mut done: Vec<&str> = Vec::new();
    for rel in &files {
        let src_path = dir.join(rel);
        let spv_path = dir.join(format!("{rel}.spv"));
        let source = std::fs::read_to_string(&src_path).map_err(|e| Error::io(&src_path, e))?;
        let name = rel.rsplit('/').next().unwrap_or(rel);
        let bytes = match compile(&source, name) {
            Ok(words) => to_bytes(&words),
            Err(why) => {
                for line in why.lines() {
                    out.line(format!("{rel}:{line}"));
                }
                failed.push(rel.clone());
                continue;
            }
        };
        if check {
            if std::fs::read(&spv_path).ok().as_deref() != Some(&bytes[..]) {
                out.line(format!("{rel}: its .spv is not what it compiles to now: run Longshot.exe mod shaders"));
                failed.push(rel.clone());
                continue;
            }
            out.line(format!("{rel}: up to date"));
        } else {
            std::fs::write(&spv_path, &bytes).map_err(|e| Error::io(&spv_path, e))?;
            out.line(format!("{rel} -> {rel}.spv"));
        }
        done.push(rel);
    }
    out.result(json!({ "files": files, "ok": done, "failed": failed }));
    if failed.is_empty() {
        Ok(())
    } else if check {
        Err(Error::Failed(format!("{} shaders did not compile or are not up to date", failed.len())))
    } else {
        Err(Error::Failed(format!("{} shaders did not compile", failed.len())))
    }
}

/// The mod's GLSL files, `/`-separated paths relative to `dir`, sorted.
fn shader_files(dir: &Path) -> Result<Vec<String>> {
    fn walk(dir: &Path, rel: &str, out: &mut Vec<String>) -> Result<()> {
        for e in std::fs::read_dir(dir).map_err(|e| Error::io(dir, e))? {
            let e = e.map_err(|e| Error::io(dir, e))?;
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name == "node_modules" || name == "dist" {
                continue;
            }
            let r = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            let kind = e.file_type().map_err(|err| Error::io(e.path(), err))?;
            if kind.is_dir() {
                walk(&e.path(), &r, out)?;
            } else if kind.is_file() && name.ends_with(".glsl") {
                out.push(r);
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, "", &mut out)?;
    out.sort();
    Ok(out)
}

/// One screen effect's GLSL as SPIR-V, keeping its source under `file_name` (the file's own name, never this PC's
/// path), and checked against the effect template. The error is one line per error, each `line: error: why` or
/// ` why` when it has no place in the source.
pub(crate) fn compile(source: &str, file_name: &str) -> Result<Vec<u32>, String> {
    let words = effect_compiler::compile(source, file_name)?;
    api::spirv::check(&words).map_err(|why| format!(" the effect template refuses it: {why}"))?;
    Ok(words)
}

/// SPIR-V words as the file has them: little-endian.
fn to_bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{FakeBuilder, Scratch};

    fn examples() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/modding/examples")
    }

    fn words(bytes: &[u8]) -> Vec<u32> {
        bytes.as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes(*c)).collect()
    }

    #[test]
    fn every_examples_shader_compiles_and_the_template_takes_it() {
        let mut n = 0;
        for e in std::fs::read_dir(examples()).expect("examples") {
            let dir = e.expect("entry").path();
            if !dir.is_dir() {
                continue;
            }
            for rel in shader_files(&dir).expect("walk") {
                let source = std::fs::read_to_string(dir.join(&rel)).expect("read");
                let name = rel.rsplit('/').next().expect("a name");
                let w = compile(&source, name).unwrap_or_else(|e| panic!("{}/{rel}:{e}", dir.display()));
                let info = api::spirv::check(&w).expect("the template takes it");
                // (the source kept, as the game compares it with the .glsl)
                assert_eq!(info.source.as_deref(), Some(source.as_str()), "{rel}");
                n += 1;
            }
        }
        assert!(n > 0, "the examples have shaders");
    }

    #[test]
    fn sepia_photo_s_params_are_named() {
        let source = std::fs::read_to_string(examples().join("sepia-photo/effects/sepia.glsl")).expect("read");
        let info = api::spirv::check(&compile(&source, "sepia.glsl").expect("compiles")).expect("checks");
        let names: Vec<&str> = info.params.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["amount", "vignette", "tint"]);
    }

    #[test]
    fn check_passes_on_a_fresh_compile_and_fails_after_an_edit() {
        let s = Scratch::new("shaders-check");
        let sepia = std::fs::read_to_string(examples().join("sepia-photo/effects/sepia.glsl")).expect("read");
        let glsl = s.write("effects/tone.glsl", &sepia);
        s.write("node_modules/x/skip.glsl", "not a shader");
        let d = s.path().to_string_lossy().into_owned();
        let b = FakeBuilder::new("shaders-check");

        let (r, text) = b.run(&["shaders", &d, "--check"]);
        assert!(r.is_err(), "no .spv yet: {text}");

        let (r, text) = b.run(&["shaders", &d]);
        r.expect("compiles");
        assert!(text.contains("effects/tone.glsl -> effects/tone.glsl.spv"), "{text}");
        let spv = std::fs::read(s.path().join("effects/tone.glsl.spv")).expect("the .spv");
        api::spirv::check(&words(&spv)).expect("the template takes it");

        let (r, text) = b.run(&["shaders", &d, "--check"]);
        r.expect("up to date");
        assert!(text.contains("effects/tone.glsl: up to date"), "{text}");

        std::fs::write(&glsl, sepia.replace("1.0 - params.vignette", "0.9 - params.vignette")).expect("edit");
        let (r, text) = b.run(&["shaders", &d, "--check"]);
        assert!(r.is_err(), "{text}");
        assert!(text.contains("effects/tone.glsl: its .spv is not what it compiles to now"), "{text}");
        // (--check writes nothing)
        assert_eq!(std::fs::read(s.path().join("effects/tone.glsl.spv")).expect("the .spv"), spv);
    }

    #[test]
    fn a_shader_error_names_its_file_and_line() {
        let s = Scratch::new("shaders-error");
        s.write(
            "fx/bad.glsl",
            "#version 450\nlayout(location = 0) out vec4 color;\n\nvoid main() {\n    color = vec4(nope, 1.0);\n}\n",
        );
        let d = s.path().to_string_lossy().into_owned();
        let (r, text) = FakeBuilder::new("shaders-error").run(&["shaders", &d]);
        assert!(r.is_err(), "{text}");
        assert!(text.contains("fx/bad.glsl:5:"), "{text}");
        assert!(!s.path().join("fx/bad.glsl.spv").exists());
    }

    #[test]
    fn no_shaders_is_nothing_to_do() {
        let s = Scratch::new("shaders-none");
        let d = s.path().to_string_lossy().into_owned();
        let (r, text) = FakeBuilder::new("shaders-none").run(&["shaders", &d]);
        r.expect("nothing to do");
        assert!(text.contains("nothing to compile"), "{text}");
    }
}
