//! A mod's screen effect compiled from its GLSL (docs/modding/gfx.md): a fragment shader for Vulkan 1.0, keeping its
//! source and names (glslang's `-g`), by shaderc (glslang inside, built from source, linked in: no tool on the player's
//! PC). The game compiles a mod's `.glsl` when the mod asks for the effect ([`Cached`], the services' host
//! `ShaderCompiler`), so a mod's package carries its GLSL alone; the mod tools compile with the same [`compile`]
//! (`mod shaders`, `mod test`'s fake game).
//!
//! Claysong's own mods are not compiled here: their effects come prebuilt in the build (the `gen-shaders` crate), and the
//! system mods' trust hash covers them.

use std::path::PathBuf;

use api::services::host::ShaderCompiler;
use sha2::Digest;

/// What a compile is made with, in each cached module's key: another compiler or other options is another key.
pub const COMPILER: &str = "shaderc 0.10.1, fragment, vulkan1.0, -g";

/// A source's bytes at most (the services refuse a larger `.glsl` before this).
const SOURCE_MAX: usize = 1 << 20;

/// `source` (named `file_name`, the file's own name, never this PC's path) as SPIR-V words. The error is one line per
/// error, each `line: error: why`, or ` why` when it has no place in the source. Not checked against the effects'
/// template: the caller does that ([`api::spirv::check`]).
pub fn compile(source: &str, file_name: &str) -> Result<Vec<u32>, String> {
    #[cfg(target_os = "android")]
    {
        let _ = (source, file_name);
        return Err(" runtime GLSL effect compiler disabled on Android".into());
    }
    #[cfg(not(target_os = "android"))]
    {
    if source.len() > SOURCE_MAX {
        return Err(format!(" larger than the {SOURCE_MAX} bytes a shader may be"));
    }
    // (shaderc takes C strings: a NUL would stop it short, and its binding panics on one)
    if source.contains('\0') || file_name.contains('\0') {
        return Err(" the file has a NUL byte: it is not GLSL".into());
    }
    let compiler = shaderc::Compiler::new().map_err(|e| format!(" {e}"))?;
    let mut options = shaderc::CompileOptions::new().map_err(|e| format!(" {e}"))?;
    options.set_source_language(shaderc::SourceLanguage::GLSL);
    options.set_target_env(shaderc::TargetEnv::Vulkan, shaderc::EnvVersion::Vulkan1_0 as u32);
    // (glslang's -g: the names, the params' member names among them, and the source the game compares)
    options.set_generate_debug_info();
    match compiler.compile_into_spirv(source, shaderc::ShaderKind::Fragment, file_name, "main", Some(&options)) {
        Ok(artifact) => Ok(artifact.as_binary().to_vec()),
        Err(shaderc::Error::CompilationError(_, log)) => {
            // (each `<file_name>:<line>: error: why`: the caller puts the mod's own path before it)
            let prefix = format!("{file_name}:");
            Err(log
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(|l| l.strip_prefix(&prefix).map_or_else(|| format!(" {l}"), str::to_owned))
                .collect::<Vec<_>>()
                .join("\n"))
        }
        Err(e) => Err(format!(" {e}")),
    }
    }
}

/// The key a compile is cached under: SHA-256 of [`COMPILER`], the file's name and its source, hex.
#[must_use]
pub fn key(source: &str, file_name: &str) -> String {
    let mut h = sha2::Sha256::new();
    for part in [COMPILER, file_name, source] {
        h.update((part.len() as u64).to_le_bytes());
        h.update(part.as_bytes());
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// [`compile`] with no cache: the mod tools' fake game.
#[derive(Debug, Default)]
pub struct Plain;

impl ShaderCompiler for Plain {
    fn compile(&self, source: &str, file_name: &str) -> Result<Vec<u32>, String> {
        compile(source, file_name)
    }
}

/// [`compile`], each module kept in a folder by [`key`] (`<key>.spv`), so only the first start after a shader changes
/// (or the compiler does) pays for it. A module that can't be read or kept is compiled again, never an error; one
/// whose bytes are not words is dropped.
#[derive(Debug)]
pub struct Cached {
    dir: Option<PathBuf>,
}

impl Cached {
    /// Kept in `dir` (made when first written); `None`: compiled every time.
    #[must_use]
    pub fn new(dir: Option<PathBuf>) -> Cached {
        Cached { dir }
    }
}

impl ShaderCompiler for Cached {
    fn compile(&self, source: &str, file_name: &str) -> Result<Vec<u32>, String> {
        let Some(dir) = &self.dir else { return compile(source, file_name) };
        let file = dir.join(format!("{}.spv", key(source, file_name)));
        if let Ok(bytes) = std::fs::read(&file) {
            let (words, rest) = bytes.as_chunks::<4>();
            if rest.is_empty() && !words.is_empty() {
                return Ok(words.iter().map(|w| u32::from_le_bytes(*w)).collect());
            }
            let _ = std::fs::remove_file(&file);
        }
        let words = compile(source, file_name)?;
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        // (through a name of its own, so a module half written is never read)
        let part = dir.join(format!("{}.{}.part", key(source, file_name), std::process::id()));
        if std::fs::create_dir_all(dir).is_ok()
            && std::fs::write(&part, &bytes).is_ok()
            && std::fs::rename(&part, &file).is_err()
        {
            let _ = std::fs::remove_file(&part);
        }
        Ok(words)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TONE: &str = "#version 450\nlayout(location = 0) out vec4 o;\nvoid main() { o = vec4(1.0); }\n";

    #[test]
    fn a_fragment_shader_compiles_keeping_its_source_and_an_error_names_its_line() {
        let w = compile(TONE, "tone.glsl").expect("compiles");
        assert_eq!(w[0], 0x0723_0203, "SPIR-V's magic");
        let text: Vec<u8> = w.iter().flat_map(|x| x.to_le_bytes()).collect();
        assert!(text.windows(10).any(|s| s == b"void main("), "the source is kept (-g)");
        let e = compile("#version 450\nvoid main() { nope; }\n", "bad.glsl").unwrap_err();
        assert!(e.starts_with("2: error"), "{e}");
        assert!(compile("a\0b", "x.glsl").is_err());
    }

    #[test]
    fn the_key_changes_with_the_source_and_the_name() {
        assert_eq!(key(TONE, "a.glsl"), key(TONE, "a.glsl"));
        assert_ne!(key(TONE, "a.glsl"), key(TONE, "b.glsl"));
        assert_ne!(key(TONE, "a.glsl"), key(&format!("{TONE} "), "a.glsl"));
    }

    #[test]
    fn a_cached_compile_is_kept_and_read_back_and_a_damaged_one_compiled_again() {
        let dir = std::env::temp_dir().join(format!("effect-compiler-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let c = Cached::new(Some(dir.clone()));
        let first = c.compile(TONE, "tone.glsl").unwrap();
        let file = dir.join(format!("{}.spv", key(TONE, "tone.glsl")));
        assert!(file.is_file(), "kept");
        assert_eq!(c.compile(TONE, "tone.glsl").unwrap(), first, "read back");
        std::fs::write(&file, b"abc").unwrap();
        assert_eq!(c.compile(TONE, "tone.glsl").unwrap(), first, "compiled again");
        assert!(c.compile("#version 450\nvoid main() { nope; }\n", "bad.glsl").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
