//! Claysong's own shaders, compiled with glslang: nothing compiled is checked in (.gitignore), every output is made here.
//!
//! Every path that builds Claysong runs this before it compiles: a developer's build (`mise run shaders`, dev.py's
//! builder), the `api` crate's build script, CI's checks, the release, whose pack carries the outputs to players
//! (build-driver's `generated_shaders`), and a build from source. The builder refuses a tree whose `gen/shaders/STAMP`
//! is missing or older than its sources (build-compile's `gen_shaders`).
//!
//! `STAMP` is glslang's version, each input's SHA-256 (`<sha256>  <path>`) and each output (`out  <path>`). What is
//! compiled is [`RECIPES`]; it and this file are among the inputs. glslang is the one `tools.lock` pins ([`pinned`]):
//! another version may emit different but equivalent SPIR-V.

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// What is compiled, and with which options, from a tree's root.
pub const RECIPES: &str = "gpu/vk/shaders/recipes.toml";
/// This file: how it is compiled.
const CODE: &str = "builder/crates/gen-shaders/src/lib.rs";
/// The generated shaders' folder: `STAMP` and the built-in mods' effects.
const OUT: &str = "gen/shaders";
/// The FidelityFX SDK's GPU headers.
const FFX_GPU: &str = "third_party/fidelityfx-sdk/include/FidelityFX/gpu";
/// The upscaler's option that is 0 in each variant that does not set it.
const SHARPENS: &str = "FFX_FSR3UPSCALER_OPTION_APPLY_SHARPENING";
/// The folders whose generated files a full run owns, and how their names end: one no set makes any more is removed.
const OWNED: [(&str, &str); 3] =
    [("gpu/vk/shaders", "_spv.h"), ("gpu/vk/host_shaders", "_spv.h"), ("gen/shaders/mods", "")];
/// glslang's program, by either of its names.
const GLSLANG: [&str; 2] = ["glslangValidator", "glslang"];

/// A set of shaders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Set {
    /// AMD's FSR 3.1 upscaler, frame interpolation and optical flow passes from third_party/fidelityfx-sdk (frame
    /// interpolation's GPU headers patched on a copy): `gpu/vk/shaders/fsr3_*_comp_spv.h`.
    Fsr3,
    /// The renderer's texture shaders (Eglantine's, nx2): `gpu/vk/host_shaders/*_comp_spv.h`, each opening with its
    /// `<name>.notice` (the shader's authors and licenses).
    Host,
    /// The renderer's own passes (from gpu/vk/shaders): `gpu/vk/shaders/*_spv.h`, whose first line names the source's
    /// SHA-256 and glslang's options.
    Builtin,
    /// Every built-in mod's screen effect (`game/mods/<name>/**/*.glsl`): `gen/shaders/mods/<name>/<rel>.spv`, as
    /// `mod shaders` compiles a mod's (a fragment shader for Vulkan 1.0 keeping its source, -g): the files the system
    /// mods' trust hash covers (`schema::system_mods::shipped`).
    Mods,
}

impl Set {
    /// Every set.
    pub const ALL: [Set; 4] = [Set::Fsr3, Set::Host, Set::Builtin, Set::Mods];

    /// Its name.
    pub fn name(self) -> &'static str {
        match self {
            Set::Fsr3 => "fsr3",
            Set::Host => "host",
            Set::Builtin => "builtin",
            Set::Mods => "mods",
        }
    }
}

/// The shaders of `sets` compiled with `glslang` (the program's path) and written into the tree at `root`: how many. With
/// [`Set::ALL`], `STAMP` too, and an output no set makes any more is removed; nothing is done (0) when `STAMP` says the
/// outputs are current. Safe beside another run on the same tree: one compiles at a time (`gen/shaders.lock`), the next
/// finds its work done, and each file is put in place whole.
pub fn make(root: &Path, glslang: &Path, sets: &[Set]) -> Result<usize, String> {
    let root = &absolute(root)?;
    let all = sets == Set::ALL;
    let version = version_line(glslang)?;
    if all && current(root, &version) {
        return Ok(0);
    }
    let lock = at(root, "gen/shaders.lock");
    fs::create_dir_all(at(root, "gen")).map_err(|e| said(&lock, e))?;
    let lock_file = fs::File::create(&lock).map_err(|e| said(&lock, e))?;
    lock_file.lock().map_err(|e| said(&lock, e))?;
    if all && current(root, &version) {
        return Ok(0);
    }
    let c = compile(root, glslang, sets, None)?;
    for (rel, bytes) in &c.outputs {
        put(&at(root, rel), bytes)?;
    }
    if all {
        for (folder, end) in OWNED {
            for file in files_under(&at(root, folder), |_| true)? {
                if file.to_string_lossy().ends_with(end) && !c.outputs.contains_key(&rel_of(root, &file)?) {
                    fs::remove_file(&file).map_err(|e| said(&file, e))?;
                }
            }
        }
        let mut stamp = format!("glslang {version}\n");
        stamp.extend(c.inputs.iter().map(|(rel, sha)| format!("{sha}  {rel}\n")));
        stamp.extend(c.outputs.keys().map(|rel| format!("out  {rel}\n")));
        put(&at(root, OUT).join("STAMP"), stamp.as_bytes())?;
    }
    Ok(c.outputs.len())
}

/// The shaders of `sets` compiled twice, to the same bytes, nothing written: how many. Each FSR 3.1 module passes
/// `spirv_val` when it is given.
pub fn check(root: &Path, glslang: &Path, sets: &[Set], spirv_val: Option<&Path>) -> Result<usize, String> {
    let root = &absolute(root)?;
    let (a, b) = (compile(root, glslang, sets, spirv_val)?, compile(root, glslang, sets, None)?);
    let differ: Vec<&str> = a
        .outputs
        .iter()
        .filter(|(rel, bytes)| b.outputs.get(*rel) != Some(bytes))
        .map(|(rel, _)| rel.as_str())
        .collect();
    if !differ.is_empty() {
        return Err(format!("two compiles differ: {}", differ.join(", ")));
    }
    Ok(a.outputs.len())
}

/// Whether `STAMP` names this glslang, inputs that all still have its SHA-256, and outputs that are there.
fn current(root: &Path, version: &str) -> bool {
    let Ok(text) = fs::read_to_string(at(root, OUT).join("STAMP")) else { return false };
    text.lines().next().is_some_and(|l| l.strip_prefix("glslang ") == Some(version))
        && text.lines().skip(1).all(|line| match line.split_once("  ") {
            Some(("out", rel)) => at(root, rel).is_file(),
            Some((digest, rel)) => sha256(&at(root, rel)).is_ok_and(|now| now == digest),
            None => false,
        })
}

// ---- glslang ----

/// The version of glslang `root`'s tools.lock pins (`tool glslang <version> ...`).
pub fn pinned_version(root: &Path) -> Option<String> {
    let lock = fs::read_to_string(root.join("tools.lock")).ok()?;
    lock.lines().find_map(|l| l.strip_prefix("tool glslang ")?.split(' ').next().map(String::from))
}

/// The pinned glslang, or `None`: `CLAYSONG_GLSLANG`'s, the tree's (`toolchain/glslang`: `mise run tools`), then the
/// PATH's, each only when its version is [`pinned_version`]. `CLAYSONG_GLSLANG=none`: none (a PC without it, for the
/// checks).
pub fn pinned(root: &Path) -> Option<PathBuf> {
    pinned_of(root, std::env::var_os("CLAYSONG_GLSLANG"), on_path)
}

fn pinned_of(root: &Path, named: Option<OsString>, on_path: impl Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    if named.as_deref() == Some("none".as_ref()) {
        return None;
    }
    let end = format!(":{}", pinned_version(root)?);
    let bin = at(root, "toolchain/glslang/bin");
    let tree = GLSLANG.map(|n| bin.join(format!("{n}{}", std::env::consts::EXE_SUFFIX)));
    let candidates = named.map(PathBuf::from).into_iter().chain(tree).chain(GLSLANG.into_iter().filter_map(on_path));
    candidates.filter(|c| c.is_file()).find(|c| version_line(c).is_ok_and(|v| v.ends_with(&end)))
}

/// The PATH's glslang, whatever its version.
pub fn any_glslang() -> Option<PathBuf> {
    GLSLANG.into_iter().find_map(on_path)
}

/// The program `name`: a path as it is when it is a file, a bare name looked for on the PATH.
pub fn on_path(name: &str) -> Option<PathBuf> {
    if Path::new(name).components().count() > 1 {
        return Some(PathBuf::from(name)).filter(|p| p.is_file());
    }
    let exe = std::env::consts::EXE_SUFFIX;
    let file = if name.ends_with(exe) { name.to_string() } else { format!("{name}{exe}") };
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(&file)).find(|p| p.is_file())
}

/// The first line `glslang --version` prints.
fn version_line(glslang: &Path) -> Result<String, String> {
    let out = run(Command::new(glslang).arg("--version"), "glslang --version")?;
    Ok(String::from_utf8_lossy(&out).lines().next().unwrap_or_default().trim().to_string())
}

// ---- the recipes ----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recipes {
    host: Vec<HostShader>,
    builtin: Vec<Builtin>,
    fsr3: Fsr3,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HostShader {
    name: String,
    /// The shader it is built from, when not its own.
    source: Option<String>,
    #[serde(default)]
    defines: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Builtin {
    name: String,
    source: String,
    target: String,
    #[serde(default)]
    defines: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fsr3 {
    upscaler: Family,
    interpolation: Family,
    optical_flow: Family,
    patches: Vec<Patch>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Family {
    passes: String,
    options: Vec<String>,
    variants: Vec<Variant>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Variant {
    name: String,
    source: String,
    #[serde(default)]
    defines: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Patch {
    file: String,
    old: String,
    new: String,
    #[serde(default = "one")]
    count: usize,
}

fn one() -> usize {
    1
}

fn recipes(root: &Path) -> Result<Recipes, String> {
    toml::from_str(&read_text(&at(root, RECIPES))?).map_err(|e| format!("{RECIPES}: {e}"))
}

/// Frame interpolation's GPU headers with `patches` applied, in `dst`: the folder goes ahead of the SDK's on the include
/// path, so "frameinterpolation/..." and the headers' own includes of each other find these.
fn patch_headers(src: &Path, dst: &Path, patches: &[Patch]) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| said(dst, e))?;
    let mut texts = BTreeMap::new();
    for file in files_under(src, |_| true)? {
        texts.insert(rel_of(src, &file)?, read_text(&file)?);
    }
    for p in patches {
        let text = texts.get_mut(&p.file).ok_or_else(|| format!("fsr3: {} is not in {}", p.file, src.display()))?;
        let found = text.matches(&p.old).count();
        if found != p.count {
            return Err(format!(
                "fsr3: {}: expected {} of {:.70?}, found {found} (the SDK changed: write the patch again)",
                p.file,
                p.count,
                p.old.trim()
            ));
        }
        *text = text.replace(&p.old, &p.new);
    }
    texts.iter().try_for_each(|(rel, text)| put(&at(dst, rel), text.as_bytes()))
}

// ---- the compiles ----

/// One shader to compile.
struct Job {
    set: Set,
    /// glslang's arguments, but the output's.
    args: Vec<OsString>,
    /// A C header of an array of this name, its line ends `\n`; else the SPIR-V itself.
    array: Option<String>,
    /// The header's text before glslang's.
    head: String,
    /// Where glslang runs.
    cwd: PathBuf,
    /// The output, from the root.
    out: String,
}

/// The jobs of `sets`, and the files they read, from the root; what a job needs made first is made in `scratch`.
fn jobs(root: &Path, sets: &[Set], scratch: &Path) -> Result<(Vec<Job>, BTreeSet<String>), String> {
    let r = recipes(root)?;
    let mut jobs = Vec::new();
    let mut inputs = BTreeSet::from([RECIPES.to_string(), CODE.to_string()]);
    for set in sets {
        match set {
            Set::Fsr3 => {
                let gpu = at(root, FFX_GPU);
                let patched = scratch.join("patched-gpu");
                let headers = patched.join("frameinterpolation");
                patch_headers(&gpu.join("frameinterpolation"), &headers, &r.fsr3.patches)?;
                let (upscaler, flow) = (gpu.join("fsr3upscaler"), gpu.join("opticalflow"));
                for (family, includes, default) in [
                    (&r.fsr3.upscaler, vec![&gpu, &upscaler], SHARPENS),
                    (&r.fsr3.interpolation, vec![&patched, &gpu, &headers, &flow], ""),
                    (&r.fsr3.optical_flow, vec![&gpu, &flow], ""),
                ] {
                    let includes: Vec<OsString> = includes.iter().map(|d| joined("-I", d)).collect();
                    for v in &family.variants {
                        let rel = format!("{}/{}", family.passes, v.source);
                        let mut args: Vec<OsString> = vec!["-S".into(), "comp".into()];
                        args.extend(includes.iter().cloned());
                        args.extend(defines(&family.options));
                        args.extend(defines(&v.defines));
                        if !default.is_empty() && !v.defines.iter().any(|d| d.starts_with(default)) {
                            args.push(format!("-D{default}=0").into());
                        }
                        args.extend(["--target-env".into(), "spirv1.3".into(), at(root, &rel).into()]);
                        inputs.insert(rel);
                        jobs.push(Job {
                            set: *set,
                            args,
                            array: Some(format!("FSR3_{}_COMP_SPV", v.name.to_uppercase())),
                            head: String::new(),
                            cwd: root.to_path_buf(),
                            out: format!("gpu/vk/shaders/fsr3_{}_comp_spv.h", v.name),
                        });
                    }
                }
                for file in files_under(&gpu, |_| true)? {
                    inputs.insert(rel_of(root, &file)?);
                }
            }
            Set::Host => {
                for HostShader { name, source, defines } in &r.host {
                    let source = source.as_ref().unwrap_or(name);
                    let (comp, notice) =
                        (format!("gpu/vk/host_shaders/{source}.comp"), format!("gpu/vk/host_shaders/{name}.notice"));
                    let mut args: Vec<OsString> = vec!["--target-env".into(), "vulkan1.1".into()];
                    args.extend(defines.iter().map(|d| format!("-D{d}").into()));
                    args.push(at(root, &comp).into());
                    jobs.push(Job {
                        set: *set,
                        // (the target as Eden builds them)
                        args,
                        array: Some(format!("{}_COMP_SPV", name.to_uppercase())),
                        head: read_text(&at(root, &notice))?,
                        cwd: root.to_path_buf(),
                        out: format!("gpu/vk/host_shaders/{name}_comp_spv.h"),
                    });
                    inputs.extend([comp, notice]);
                }
            }
            Set::Builtin => {
                for b in &r.builtin {
                    let rel = format!("gpu/vk/shaders/{}", b.source);
                    let array = format!("{}_SPV", b.name.to_uppercase());
                    let mut words = vec![format!("glslangValidator -V --target-env {}", b.target)];
                    words.extend(b.defines.iter().map(|d| format!("-D{d}")));
                    words.push(format!("--vn {array}"));
                    let mut args: Vec<OsString> = vec!["--target-env".into(), b.target.clone().into()];
                    args.extend(defines(&b.defines));
                    args.push(at(root, &rel).into());
                    jobs.push(Job {
                        set: *set,
                        args,
                        array: Some(array),
                        head: format!(
                            "// {} sha256 {} (gen-shaders builtin: {})\n",
                            b.source,
                            sha256(&at(root, &rel))?,
                            words.join(" ")
                        ),
                        cwd: root.to_path_buf(),
                        out: format!("gpu/vk/shaders/{}_spv.h", b.name),
                    });
                    inputs.insert(rel);
                }
            }
            Set::Mods => {
                let mods = at(root, "game/mods");
                // (outside dot folders, node_modules and dist, as `mod shaders` looks)
                let looked = |name: &str| !name.starts_with('.') && name != "node_modules" && name != "dist";
                for file in files_under(&mods, looked)? {
                    let in_mods = rel_of(&mods, &file)?;
                    if !in_mods.ends_with(".glsl") || !in_mods.contains('/') {
                        continue;
                    }
                    let (Some(dir), Some(name)) = (file.parent(), file.file_name()) else { continue };
                    jobs.push(Job {
                        set: *set,
                        args: vec![
                            "-g".into(),
                            "-S".into(),
                            "frag".into(),
                            "--target-env".into(),
                            "vulkan1.0".into(),
                            name.into(),
                        ],
                        array: None,
                        head: String::new(),
                        // (run beside the file, named alone: -g keeps its name and source in the module, never this
                        // PC's path)
                        cwd: dir.to_path_buf(),
                        out: format!("gen/shaders/mods/{in_mods}.spv"),
                    });
                    inputs.insert(rel_of(root, &file)?);
                }
            }
        }
    }
    Ok((jobs, inputs))
}

/// What [`compile`] made.
struct Compiled {
    /// Each output, from the root, and its bytes.
    outputs: BTreeMap<String, Vec<u8>>,
    /// Each input, from the root, and its SHA-256 (as it was before the compile: one changed during it is out of date).
    inputs: BTreeMap<String, String>,
}

/// The shaders of `sets` compiled, as many at once as the PC has threads.
fn compile(root: &Path, glslang: &Path, sets: &[Set], spirv_val: Option<&Path>) -> Result<Compiled, String> {
    let glslang = &absolute(glslang)?;
    let scratch = Scratch::new()?;
    let (jobs, read) = jobs(root, sets, &scratch.0)?;
    let mut inputs = BTreeMap::new();
    for rel in read {
        let sha = sha256(&at(root, &rel))?;
        inputs.insert(rel, sha);
    }
    let next = AtomicUsize::new(0);
    let made = Mutex::new(BTreeMap::new());
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism().map_or(1, usize::from).min(jobs.len()) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = jobs.get(i) else { break };
                    let result = compile_one(job, glslang, &scratch.0.join(format!("{i}.spv")), spirv_val);
                    made.lock().unwrap_or_else(|p| p.into_inner()).insert(i, result);
                }
            });
        }
    });
    let mut outputs = BTreeMap::new();
    for (i, result) in made.into_inner().unwrap_or_else(|p| p.into_inner()) {
        if outputs.insert(jobs[i].out.clone(), result?).is_some() {
            return Err(format!("{} is made twice", jobs[i].out));
        }
    }
    Ok(Compiled { outputs, inputs })
}

/// One shader's output; `to`, glslang's file. An FSR 3.1 pass is compiled to SPIR-V too for `spirv_val`.
fn compile_one(job: &Job, glslang: &Path, to: &Path, spirv_val: Option<&Path>) -> Result<Vec<u8>, String> {
    let glslang_to = |array: Option<&String>, to: &Path| -> Result<Vec<u8>, String> {
        let mut cmd = Command::new(glslang);
        cmd.current_dir(&job.cwd).args(["-V", "--quiet"]);
        if let Some(array) = array {
            cmd.args(["--vn", array]);
        }
        run(cmd.arg("-o").arg(to).args(&job.args), &format!("{}: glslang", job.out))?;
        fs::read(to).map_err(|e| said(to, e))
    };
    let bytes = glslang_to(job.array.as_ref(), to)?;
    if job.array.is_none() {
        return Ok(bytes);
    }
    if let (Set::Fsr3, Some(val)) = (job.set, spirv_val) {
        let module = to.with_extension("module.spv");
        glslang_to(None, &module)?;
        run(Command::new(val).arg(&module), &format!("{}: spirv-val", job.out))?;
    }
    let text = String::from_utf8(bytes).map_err(|e| said(to, e))?;
    Ok(format!("{}{}", job.head, text.replace("\r\n", "\n")).into_bytes())
}

fn defines(names: &[String]) -> impl Iterator<Item = OsString> {
    names.iter().map(|d| format!("-D{d}").into())
}

fn joined(option: &str, path: &Path) -> OsString {
    let mut s = OsString::from(option);
    s.push(path);
    s
}

/// The command's standard output; what it said when it fails.
fn run(cmd: &mut Command, what: &str) -> Result<Vec<u8>, String> {
    let out = cmd.output().map_err(|e| format!("{what}: {e}"))?;
    if !out.status.success() {
        let text = [out.stdout, out.stderr].concat();
        return Err(format!("{what} failed ({})\n{}", out.status, String::from_utf8_lossy(&text)));
    }
    Ok(out.stdout)
}

// ---- files ----

/// A folder for glslang's files, removed when done.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Scratch, String> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("claysong-shaders-{}-{n}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => return Ok(Scratch(dir)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(said(&dir, e)),
            }
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn said(path: &Path, e: impl std::fmt::Display) -> String {
    format!("{}: {e}", path.display())
}

/// `rel` (with `/`) under `root`.
fn at(root: &Path, rel: &str) -> PathBuf {
    rel.split('/').fold(root.to_path_buf(), |p, part| p.join(part))
}

fn absolute(path: &Path) -> Result<PathBuf, String> {
    std::path::absolute(path).map_err(|e| said(path, e))
}

/// `file`'s path from `root`, with `/`.
fn rel_of(root: &Path, file: &Path) -> Result<String, String> {
    let rel = file.strip_prefix(root).map_err(|e| said(file, e))?;
    Ok(rel.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>().join("/"))
}

/// The files under `dir` (none when it is not there), in folders whose name `enter` takes, sorted.
fn files_under(dir: &Path, enter: impl Fn(&str) -> bool + Copy) -> Result<Vec<PathBuf>, String> {
    let mut found = Vec::new();
    let entries = match fs::read_dir(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(found),
        entries => entries.map_err(|e| said(dir, e))?,
    };
    for entry in entries {
        let entry = entry.map_err(|e| said(dir, e))?;
        if entry.file_type().map_err(|e| said(dir, e))?.is_dir() {
            if enter(&entry.file_name().to_string_lossy()) {
                found.extend(files_under(&entry.path(), enter)?);
            }
        } else {
            found.push(entry.path());
        }
    }
    found.sort();
    Ok(found)
}

/// A text file, its line ends `\n`.
fn read_text(path: &Path) -> Result<String, String> {
    Ok(fs::read_to_string(path).map_err(|e| said(path, e))?.replace("\r\n", "\n"))
}

fn sha256(path: &Path) -> Result<String, String> {
    Ok(format!("{:x}", Sha256::digest(fs::read(path).map_err(|e| said(path, e))?)))
}

/// `bytes` at `path`, through `<path>.part` (never a half-written file); a file that has them is left alone.
fn put(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if fs::read(path).is_ok_and(|now| now == bytes) {
        return Ok(());
    }
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    let dir = path.parent().unwrap_or(path);
    fs::create_dir_all(dir)
        .and_then(|()| fs::write(&part, bytes))
        .and_then(|()| fs::rename(&part, path))
        .map_err(|e| said(path, e))
}

#[cfg(test)]
mod tests;
