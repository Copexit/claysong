//! `longshot-builder from-source`: a version folder made on this PC from any commit's source (a pull request's head,
//! main's newest commit), as a release's is made in CI (docs/dev/reference/build.md, "A builder from source"). What gets
//! the source, the tools and the commit's builder is the build-tools crate, which the Claysong Launcher uses too:
//!
//! 1. **The source**: Forgejo's archive of the commit, by its full hash (`--commit`), or a file (`--archive`), checked
//!    and unpacked into the cache.
//! 2. **Rust and the build tools**: the source's own tools.lock's for this system, each checked by its size and SHA-256,
//!    kept by its hash.
//! 3. **The crates**: `cargo fetch --locked`, its Cargo.lock's.
//! 4. **The commit's own builder**, compiled as the release compiles one, once. The launcher does this itself and asks
//!    the builder it made for the rest (`--self`); otherwise this program does, and runs that builder with `--self`: the
//!    version is always made with the commit's own plan, compile steps and third-party list.
//! 5. **What the builder carries** (`--self`): RenHDrum's library, the third-party objects, the game's Rust for this
//!    system, and the pack (build_driver::sources' writer).
//! 6. **The version folder**: this program with the pack appended, checked to read it; then `<out>/Claysong`
//!    (`Longshot.exe`) and `<out>/source.json`, which says the commit and that it is unsigned.
//!
//! Every step says itself as build events (`stage`, `progress`, `log`), the last two `from_source` and `done`, or an
//! `error`. Nothing of it needs a tool of the PC's, but a shell for the Linux compiler's scripts and curl (a zstd program, when
//! there is one, compresses the pack; the builder itself otherwise).

pub mod cargo;

use build_core::report::{Event, Reporter, Stage};
use build_core::{Error, Result};
use build_tools::cargo::Toolchain;
use build_tools::{cache, install, lock, source};
use std::path::{Path, PathBuf};

/// What `from-source` was asked.
#[derive(Clone, Debug, Default)]
pub struct Asked {
    /// `--archive <file>`: the commit's archive, given.
    pub archive: Option<PathBuf>,
    /// `--commit <40 hex>`: the commit, downloaded (with `--archive`: the commit it must be).
    pub commit: Option<String>,
    /// `--url <base>`: the repository whose archive is downloaded ([`source::REPOSITORY`]).
    pub url: Option<String>,
    /// `--out <folder>`: the version folder.
    pub out: PathBuf,
    /// `--self`: this program is that commit's builder, compiled already: packed as it is, not compiled again.
    pub this: bool,
    /// `--name <version>`: the name it carries (`source-<commit's first 8>`).
    pub name: Option<String>,
    /// `--jobs N`.
    pub jobs: Option<usize>,
    /// `--output json`: its events, which the commit's builder says too.
    pub json: bool,
}

/// The program players start in a version folder, on this system (play.rs's NAMES).
pub fn program_name() -> &'static str {
    if cfg!(windows) { "Longshot.exe" } else { "Claysong" }
}

/// The version folder's note of where its program came from.
pub const NOTE: &str = "source.json";
/// Whether `name` may be a version's name: 1 to 64 of `[A-Za-z0-9._-]`, a letter or digit first.
pub fn name_ok(name: &str) -> bool {
    let b = name.as_bytes();
    (1..=64).contains(&b.len())
        && b[0].is_ascii_alphanumeric()
        && b.iter().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(c))
}

/// The network and the bar, for build-tools.
struct Net<'a>(&'a Reporter);

impl build_tools::Host for Net<'_> {
    fn get(&self, url: &str, to: &Path, most: u64, _: &dyn Fn(u64)) -> std::result::Result<(), String> {
        build_driver::tools::store::download(url, to, most)
    }

    fn say(&self, _: &str, done: f64) {
        self.0.progress(done);
    }
}

/// The steps' times, in the log: the docs' measures.
struct Laps<'a>(&'a Reporter, std::time::Instant);

impl Laps<'_> {
    fn took(&mut self, what: &str) {
        self.0.log(format!("time: {what}: {:.1} s", self.1.elapsed().as_secs_f64()));
        self.1 = std::time::Instant::now();
    }
}

/// The source, its tools and its crates, ready: what both halves start with.
struct Ready {
    src: PathBuf,
    commit: String,
    archive: PathBuf,
    archive_sha256: String,
    /// Where the archive came from: its URL, or `archive`.
    from: String,
    toolchain: Toolchain,
    rust: String,
    downloaded: u64,
}

/// `from-source` as `asked`, said to `r`: the version folder, or why not.
pub fn run(asked: &Asked, r: &Reporter) -> Result<()> {
    let started = std::time::Instant::now();
    build_core::lower_priority();
    build_core::stay_awake();
    if !cfg!(target_arch = "x86_64") {
        return Err(Error::player("source_unreadable", "A builder is built from source on x86-64 PCs only."));
    }
    if asked.this && !build_driver::sources::embedded().is_empty() {
        return Err(Error::player("usage", "--self is for a builder just compiled: this one carries a pack already."));
    }
    let cache = build_driver::layout::cache_root(build_driver::env_os);
    // (absolute: cargo and the compile run in other folders)
    let cache = std::path::absolute(&cache).map_err(|e| Error::io(&cache, e))?;
    let fs = cache.join("from-source");
    let lock = hold(&fs, asked.this)?;
    let out = std::path::absolute(&asked.out).map_err(|e| Error::io(&asked.out, e))?;
    let mut laps = Laps(r, std::time::Instant::now());

    r.stage(Stage::Source, "Getting the commit's source");
    let (archive, from, n) = archive(asked, &fs, r)?;
    r.progress(0.5);
    let src = fs.join("src");
    let archive_sha256 = build_driver::sha256_file(&archive).map_err(unreadable)?.0;
    let commit =
        source::place(&archive, &archive_sha256, asked.commit.as_deref(), &src, &Net(r)).map_err(unreadable)?;
    let version = asked.name.clone().unwrap_or_else(|| format!("source-{}", &commit[..8]));
    r.progress(1.0);
    laps.took("the source");
    if let Some(why) = source::too_old(&src) {
        return Err(Error::player(
            "no_builder_in_source",
            format!(
                "Commit {} is too old to build: {why}. Only commits whose own builder builds from source can be.",
                &commit[..8]
            ),
        ));
    }
    let program = out.join(program_name());
    if built_already(&out, &commit, &archive_sha256, &version) {
        r.log(format!("{} is built from commit {} already: nothing to do", program.display(), &commit[..8]));
        return finish(r, &out, &program, &commit, &version, 0, started, 0.0);
    }

    let mut ready = ready(&fs, src, commit, archive, archive_sha256, from, r, &mut laps)?;
    ready.downloaded += n;
    let jobs = build_core::jobs::chosen(asked.jobs, build_driver::env("CLAYSONG_JOBS").as_deref())?;
    let cargo_jobs = build_core::memory::Gate::from_env().expected(jobs, build_tools::cargo::COMPILER_MB);
    r.log(format!("jobs: {jobs}, {cargo_jobs} for cargo (as many compilers as the memory free holds)"));
    if !asked.this {
        let builder = compile(&ready, &fs, cargo_jobs, r)?;
        laps.took("the builder's compile");
        drop(lock);
        // (where its archive came from, which the child, given the file, can't know)
        let url = asked.archive.is_none().then(|| asked.url.as_deref().unwrap_or(source::REPOSITORY));
        hand_over(&builder, &ready, &out, &version, url, asked.jobs, asked.json);
    }

    // ---- what the builder carries ----
    r.stage(Stage::Pack, "Making what the builder carries");
    let Ready { src, toolchain: tc, .. } = &ready;
    // (first: the third-party objects read gen/shaders/STAMP, and the game's Rust its compiled effects)
    gen_shaders::make(src, &tc.glslang, &gen_shaders::Set::ALL).map_err(|e| {
        Error::player("shaders_not_generated", format!("The source's shaders could not be compiled: {e}"))
    })?;
    let (renhdrum, n) = renhdrum(src, &fs, tc, cargo_jobs, r)?;
    r.progress(0.2);
    laps.took("RenHDrum");
    // (a CPU without x86-64-v3 never takes the set: its builds from source compile their third-party code for it)
    let objects = if build_compile::toolchain::this_cpu_has_v3() {
        Some(third_party_objects(src, &fs, &cache, jobs, r)?)
    } else {
        r.log("third-party objects: none made (this CPU lacks x86-64-v3, so its builds compile that code for it)");
        None
    };
    laps.took("the third-party objects");
    let (game_rust, seconds) = game_rust(src, tc, &fs.join("target"), cargo_jobs, r)?;
    laps.took("the game's Rust");
    let pack = fs.join("sources.pack");
    let w = make_pack(src, &version, objects.as_deref(), renhdrum.as_deref(), &game_rust, &pack)?;
    laps.took("the pack");
    r.log(format!(
        "pack: {} members, {} files, {} MB, {} MB compressed",
        w.members,
        w.files,
        w.raw >> 20,
        w.size >> 20
    ));
    r.progress(1.0);

    // ---- the version folder ----
    r.stage(Stage::Builder, "Putting the builder together");
    let this = std::env::current_exe().map_err(|e| Error::io("longshot-builder", e))?;
    let with = fs.join(if cfg!(windows) { "longshot-builder-with-pack.exe" } else { "longshot-builder-with-pack" });
    attach(&this, &pack, &with)?;
    r.progress(0.5);
    check_reads_its_pack(&with, &version)?;
    let program_sha256 = put(&with, &program)?;
    for done in [&with, &pack] {
        let _ = std::fs::remove_file(done);
    }
    let note = serde_json::json!({
        "v": 1,
        "commit": ready.commit,
        "version": version,
        "signed": false,
        "from": ready.from,
        "archive_sha256": ready.archive_sha256,
        "rust": ready.rust,
        "built_by": crate::version_line(build_driver::sources::embedded()),
        "program": program_name(),
        "program_sha256": program_sha256,
        "made": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()),
    });
    let text = serde_json::to_string_pretty(&note).unwrap_or_default() + "\n";
    build_core::fsx::write_atomic(&out.join(NOTE), text.as_bytes())?;
    r.progress(1.0);
    let mut keep = in_use(&fs, &ready);
    keep.push(fs.join("target"));
    prune(&fs, &keep, r);
    finish(r, &out, &program, &ready.commit, &version, ready.downloaded + n, started, seconds)
}

/// The cache folder held by this build. The builder another one started (`--self`) has its starter's lock to come, let
/// go as it starts: waited for a moment, so it is never the one refused.
fn hold(fs: &Path, started_by_another: bool) -> Result<build_core::lock::WorkLock> {
    for _ in 0..if started_by_another { 300 } else { 0 } {
        if let Ok(lock) = build_core::lock::WorkLock::take(fs) {
            return Ok(lock);
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    build_core::lock::WorkLock::take(fs)
}

fn unreadable(text: String) -> Error {
    Error::player("source_unreadable", text)
}

/// The commit's archive, downloaded (kept) or the one given: the file, where it came from, the bytes downloaded now.
fn archive(asked: &Asked, fs: &Path, r: &Reporter) -> Result<(PathBuf, String, u64)> {
    let c = match (&asked.archive, &asked.commit) {
        (Some(a), c) => {
            let file = std::path::absolute(a).map_err(|e| Error::io(a, e))?;
            let from = match (&asked.url, c) {
                (Some(u), Some(c)) if asked.this => {
                    source::archive_url(u, c).map_err(|e| Error::player("usage", format!("--url {e}")))?
                }
                _ => "archive".into(),
            };
            return Ok((file, from, 0));
        }
        (None, Some(c)) => c.to_ascii_lowercase(),
        (None, None) => return Err(Error::player("usage", "from-source needs --archive <file> or --commit <40 hex>.")),
    };
    let url = source::archive_url(asked.url.as_deref().unwrap_or(source::REPOSITORY), &c)
        .map_err(|e| Error::player("usage", format!("--url {e}")))?;
    // (kept by the commit and where it came from: an archive another --url served, whatever commit its comment names, is
    // never taken for the forge's)
    let origin = &build_driver::sha256_text(&url)[..16];
    let to = fs.join("archives").join(format!("{c}-{origin}.tar.gz"));
    if to.is_file() {
        cache::mark_used(&to);
        r.log(format!("source: {url}, kept from before"));
        return Ok((to, url, 0));
    }
    std::fs::create_dir_all(fs.join("archives")).map_err(|e| Error::io(&to, e))?;
    let part = PathBuf::from(format!("{}.part", to.display()));
    if let Err(e) = build_driver::tools::store::download(&url, &part, source::MAX_ARCHIVE) {
        let _ = std::fs::remove_file(&part);
        return Err(Error::player(
            "source_download_failed",
            format!("The commit's source could not be downloaded ({e}). Check the connection and try again."),
        ));
    }
    std::fs::rename(&part, &to).map_err(|e| Error::io(&to, e))?;
    let n = std::fs::metadata(&to).map_or(0, |m| m.len());
    r.log(format!("source: {url}, {} KB", n >> 10));
    Ok((to, url, n))
}

/// The tools the source at `src` pins installed, the game's placed in its tree, and its crates fetched.
#[allow(clippy::too_many_arguments, reason = "what the source is, and how it is said")]
fn ready(
    fs: &Path,
    src: PathBuf,
    commit: String,
    archive: PathBuf,
    archive_sha256: String,
    from: String,
    r: &Reporter,
    laps: &mut Laps<'_>,
) -> Result<Ready> {
    let retry = |e: String| format!("{e}. Check the connection and try again.");
    let all = lock::load(&src.join("tools.lock")).map_err(|e| unreadable(format!("The source's {e}")))?;
    let mine: Vec<&lock::Tool> = all.iter().filter(|t| t.system == build_tools::SYSTEM).collect();
    let (rust, others): (Vec<_>, Vec<_>) = mine.iter().copied().partition(|t| t.name == "rust");
    let version = rust.first().map(|t| t.version.clone()).unwrap_or_default();
    let store = fs.join("tools");
    r.stage(Stage::Rust, &format!("Getting Rust {version}"));
    let mut tools =
        install::ensure(&store, &rust, &Net(r)).map_err(|e| Error::player("toolchain_download_failed", retry(e)))?;
    laps.took("Rust");
    // (before the crates: the linker is theirs)
    r.stage(Stage::SourceTools, "Getting the build tools");
    let more =
        install::ensure(&store, &others, &Net(r)).map_err(|e| Error::player("tools_download_failed", retry(e)))?;
    tools.downloaded += more.downloaded;
    tools.dirs.extend(more.dirs);
    for t in mine.iter().filter(|t| t.carried()) {
        let (dir, dest) = (&tools.dirs[&t.name], src.join(&t.dest));
        build_core::fsx::remove_tree(&dest)?;
        build_driver::sources::hardlink_dir(dir, &dest)?;
    }
    let toolchain = Toolchain::of(&tools, fs).map_err(|e| Error::player("tools_download_failed", e))?;
    r.log(format!("tools: {} MB downloaded now", tools.downloaded >> 20));
    laps.took("the build tools");
    r.stage(Stage::Crates, "Getting the crates");
    let n = cargo::fetch(&toolchain, &src)?;
    r.log(format!("crates: {} MB downloaded now", n >> 20));
    r.progress(1.0);
    laps.took("the crates");
    let downloaded = tools.downloaded + n;
    let ready = Ready { src, commit, archive, archive_sha256, from, toolchain, rust: version, downloaded };
    for used in ["target", "store"] {
        cache::mark_used(&fs.join(used));
    }
    prune(fs, &in_use(fs, &ready), r);
    Ok(ready)
}

/// What this build uses of the cache folder `fs`.
fn in_use(fs: &Path, ready: &Ready) -> Vec<PathBuf> {
    let t = &ready.toolchain;
    let tools = [&t.rust, &t.shaderc, &t.glslang, &t.ar].map(PathBuf::clone);
    let builder = fs.join("builders").join(&ready.commit);
    let mut v = vec![ready.src.clone(), t.home.clone(), ready.archive.clone(), builder];
    v.extend(tools);
    let lock = lock::load(&ready.src.join("tools.lock")).unwrap_or_default();
    v.extend(lock.iter().filter(|t| t.system == build_tools::SYSTEM).map(|t| install::folder(&fs.join("tools"), t)));
    v
}

/// The cache folder kept to its cap, `keep` in use.
fn prune(fs: &Path, keep: &[PathBuf], r: &Reporter) {
    let keep: Vec<&Path> = keep.iter().map(PathBuf::as_path).collect();
    for (p, bytes) in cache::prune(fs, cache::CAP, &keep) {
        r.log(format!("cache: {} let go ({} MB)", p.display(), bytes >> 20));
    }
}

/// The commit's own builder, compiled (or kept from an earlier run).
fn compile(ready: &Ready, fs: &Path, jobs: usize, r: &Reporter) -> Result<PathBuf> {
    let tc = &ready.toolchain;
    if let Some(exe) = build_tools::cargo::kept(fs, &ready.commit, &ready.archive_sha256, &tc.key) {
        r.log(format!("builder: {} kept from before", exe.display()));
        return Ok(exe);
    }
    r.stage(Stage::Builder, "Compiling the builder");
    let (command, program) = tc.builder(&ready.src, jobs, &fs.join("target"));
    let whole = cargo::whole(tc, &ready.src);
    let (made, seconds) = cargo::build(command, &program, whole, "The source's longshot-builder", r)?;
    r.log(format!("builder: compiled in {seconds:.0} s"));
    build_tools::cargo::keep(fs, &ready.commit, &ready.archive_sha256, &tc.key, &made)
        .map_err(|e| Error::player("builder_compile_failed", e))
}

/// The rest handed to the commit's own `builder`, which says its events itself, and its exit status this process's.
fn hand_over(
    builder: &Path,
    ready: &Ready,
    out: &Path,
    version: &str,
    url: Option<&str>,
    jobs: Option<usize>,
    json: bool,
) -> ! {
    let mut c = build_core::child::command(builder);
    c.args(["from-source", "--self", "--archive"]).arg(&ready.archive);
    c.args(["--commit", &ready.commit, "--name", version, "--out"]).arg(out);
    if let Some(url) = url {
        c.args(["--url", url]);
    }
    if let Some(n) = jobs {
        c.args(["--jobs", &n.to_string()]);
    }
    c.args(["--output", if json { "json" } else { "text" }]);
    let code = match build_core::child::status(&mut c) {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            build_core::report::console::error(format_args!("longshot-builder: {}: {e}", builder.display()));
            1
        }
    };
    std::process::exit(code)
}

#[allow(clippy::too_many_arguments, reason = "the two last events' fields")]
fn finish(
    r: &Reporter,
    out: &Path,
    program: &Path,
    commit: &str,
    version: &str,
    downloaded: u64,
    started: std::time::Instant,
    compile_seconds: f64,
) -> Result<()> {
    r.send(Event::FromSource {
        folder: out.display().to_string(),
        program: program.display().to_string(),
        commit: commit.to_string(),
        version: version.to_string(),
        signed: false,
        downloaded,
    });
    r.send(Event::Done {
        folder: out.display().to_string(),
        seconds: started.elapsed().as_secs_f64(),
        compile_seconds,
        previous_seconds: None,
    });
    Ok(())
}

/// Whether the version folder's program is built from `commit` (its archive of this SHA-256) as `version` already and is
/// still the bytes its note names.
fn built_already(out: &Path, commit: &str, archive_sha256: &str, version: &str) -> bool {
    let read = || -> Option<bool> {
        let note: serde_json::Value = serde_json::from_slice(&std::fs::read(out.join(NOTE)).ok()?).ok()?;
        let same = note["commit"] == commit
            && note["archive_sha256"] == archive_sha256
            && note["version"] == version
            && note["program"] == program_name();
        let sha = note["program_sha256"].as_str()?;
        Some(same && build_driver::sha256_file(&out.join(program_name())).ok()?.0 == sha)
    };
    read().unwrap_or(false)
}

/// The cc crate's `CFLAGS_<under>`, naming `work`'s files by `to` (`-ffile-prefix-map`), and what goes beside it. cc
/// splits its CFLAGS at every space unless `CC_SHELL_ESCAPED_FLAGS` is set: a folder with a space in its name goes
/// quoted as a shell would quote it, with that set; any other as it is.
fn prefix_map_cflags(under: &str, work: &Path, to: &str) -> Vec<(String, String)> {
    let key = format!("CFLAGS_{under}");
    let flag = format!("-ffile-prefix-map={}={to}", work.display());
    if !flag.chars().any(|c| c.is_ascii_whitespace()) {
        return vec![(key, flag)];
    }
    vec![(key, format!("'{}'", flag.replace('\'', r"'\''"))), ("CC_SHELL_ESCAPED_FLAGS".into(), "1".into())]
}

/// RenHDrum's library (renhdrum.so, renhdrum.dll), compiled from the source's third_party/renhdrum and libopus
/// (scripts/renhdrum.py's build, ported: its tracked files copied out of the tree, libopus from third_party/opus as
/// its vendor/opus), kept by the hash of what it is made from. The bytes downloaded.
fn renhdrum(src: &Path, fs: &Path, tc: &Toolchain, jobs: usize, r: &Reporter) -> Result<(Option<PathBuf>, u64)> {
    let name = if cfg!(windows) { "renhdrum.dll" } else { "renhdrum.so" };
    let crate_src = src.join("third_party").join("renhdrum");
    if !crate_src.join("Cargo.toml").is_file() {
        r.log("renhdrum: not in this source");
        return Ok((None, 0));
    }
    // (what it is made from: its files, libopus's, the Rust and the C compiler)
    let opus = src.join("third_party").join("opus");
    let mut inputs: Vec<PathBuf> = ["Cargo.toml", "Cargo.lock", "build.rs"].iter().map(|f| crate_src.join(f)).collect();
    for (dir, sub) in [(&crate_src, "src"), (&opus, "celt"), (&opus, "silk"), (&opus, "src"), (&opus, "include")] {
        inputs.extend(build_core::fsx::files_under(&dir.join(sub))?.into_iter().map(|f| dir.join(sub).join(f)));
    }
    inputs.push(opus.join("COPYING"));
    let mut h = <sha2::Sha256 as sha2::Digest>::new();
    for f in &inputs {
        sha2::Digest::update(&mut h, f.strip_prefix(src).unwrap_or(f).to_string_lossy().as_bytes());
        sha2::Digest::update(&mut h, std::fs::read(f).map_err(|e| Error::io(f, e))?);
    }
    sha2::Digest::update(&mut h, tc.key.as_bytes());
    let key = build_core::key::to_hex(&sha2::Digest::finalize(h));
    let kept = fs.join("renhdrum").join(&key[..16]).join(name);
    if kept.is_file() {
        cache::mark_used(kept.parent().unwrap_or(fs));
        r.log(format!("renhdrum: {name} kept from before ({})", &key[..12]));
        return Ok((Some(kept), 0));
    }
    let work = fs.join("renhdrum").join("work");
    let _ = build_core::fsx::remove_tree(&work);
    let krate = work.join("renhdrum");
    for f in ["Cargo.toml", "Cargo.lock", "build.rs"] {
        build_core::fsx::hardlink_or_copy(&crate_src.join(f), &krate.join(f))?;
    }
    build_core::fsx::copy_tree(&crate_src.join("src"), &krate.join("src"))?;
    let vendor = krate.join("vendor").join("opus");
    for sub in ["celt", "silk", "src", "include"] {
        build_core::fsx::copy_tree(&opus.join(sub), &vendor.join(sub))?;
    }
    // (a program of its own, with a main: RenHDrum's vendor/opus has none of it, build.rs compiles every .c of celt/)
    let _ = std::fs::remove_file(vendor.join("celt").join("opus_custom_demo.c"));
    build_core::fsx::hardlink_or_copy(&opus.join("COPYING"), &vendor.join("COPYING"))?;
    let downloaded = cargo::fetch(tc, &krate)?;
    let under = build_tools::TRIPLE.replace('-', "_");
    let mut flags = vec![build_tools::cargo::remap(&krate, "renhdrum")];
    flags.extend(build_tools::cargo::target_flags());
    let target = work.join("target");
    let mut command = tc.build(&krate, &["--release", "--lib"], &flags, jobs, &target);
    command.envs(prefix_map_cflags(&under, &work, "renhdrum"));
    let built = if cfg!(windows) { "renhdrum.dll" } else { "librenhdrum.so" };
    let artifact = build_tools::cargo::out_dir(&target, "release").join(built);
    let (made, seconds) = cargo::build(command, &artifact, 0, "RenHDrum", r)?;
    build_core::fsx::hardlink_or_copy(&made, &kept)?;
    let _ = build_core::fsx::remove_tree(&work);
    r.log(format!("renhdrum: {name} compiled in {seconds:.0} s"));
    Ok((Some(kept), downloaded))
}

/// The third-party objects (`dev compile --third-party-objects`) compiled by this builder from the source's tree and
/// with its tools, into a store kept for the next run: a set a player's build takes its objects from by their keys (the
/// compiler, the flags, the sources), so any the source's own compile would key otherwise it compiles itself.
fn third_party_objects(src: &Path, fs: &Path, cache: &Path, jobs: usize, r: &Reporter) -> Result<PathBuf> {
    let set = fs.join("third-party-objects");
    let _ = build_core::fsx::remove_tree(&set);
    let exe = std::env::current_exe().map_err(|e| Error::io("longshot-builder", e))?;
    let mut c = build_core::child::command(&exe);
    c.args(third_party_args(src, fs, cache, jobs, &set))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    for (k, _) in std::env::vars_os() {
        let k = k.to_string_lossy();
        if k.starts_with("RX_")
            || k.starts_with("A64_")
            || (k.starts_with("CLAYSONG_") && !k.starts_with("CLAYSONG_MEM_"))
        {
            c.env_remove(&*k);
        }
    }
    let mut child = build_core::child::spawn(&mut c).map_err(|e| Error::io(&exe, e))?;
    let (stdout, stderr) = (child.stdout.take().expect("piped"), child.stderr.take().expect("piped"));
    let (why, said) = drain(stdout, stderr, r);
    let status = child.wait().map_err(|e| Error::io(&exe, e))?;
    if !status.success() || !set.join("set.json").is_file() {
        return Err(Error::player("pack_failed", not_compiled(&status.to_string(), &why, &said.text())));
    }
    Ok(set)
}

/// [`third_party_objects`]' builder heard to its end: its events on `stdout` passed on through `r` (its progress, its
/// log), its `stderr` traced, both read at once. Its `error` event's text, and the end of what it said ([`Tail`]: its
/// stderr, its log's text and any line that is not an event).
fn drain(stdout: impl std::io::Read + Send, stderr: impl std::io::Read + Send, r: &Reporter) -> (String, Tail) {
    let mut why = String::new();
    let said = std::sync::Mutex::new(Tail::default());
    let say = |text: &str| said.lock().unwrap_or_else(|p| p.into_inner()).push(text);
    std::thread::scope(|s| {
        s.spawn(|| {
            each_line(stderr, |line| {
                r.trace(|| tracing::info!(source = "tool", tool = "builder", stream = "stderr", "{line}"));
                say(line);
            })
        });
        each_line(stdout, |line| {
            let Ok(e) = serde_json::from_str::<serde_json::Value>(line) else {
                say(line);
                return;
            };
            match e["type"].as_str() {
                Some("progress") => r.progress(0.2 + 0.7 * e["fraction"].as_f64().unwrap_or(0.0)),
                Some("log" | "warning") => {
                    // The nested builder already encoded the diagnostic. Preserve its severity and fields.
                    let level = match (e["type"].as_str(), e["level"].as_str()) {
                        (Some("warning"), _) | (_, Some("WARN")) => "WARN",
                        (_, Some("ERROR")) => "ERROR",
                        (_, Some("DEBUG")) => "DEBUG",
                        (_, Some("TRACE")) => "TRACE",
                        _ => "INFO",
                    };
                    say(e["text"].as_str().unwrap_or_default());
                    r.send(build_core::report::Event::Log {
                        text: e["text"].as_str().unwrap_or_default().into(),
                        level,
                        target: e["target"].as_str().unwrap_or("longshot_builder").into(),
                        source: e["source"].as_str().unwrap_or("builder").into(),
                        code: e["code"].as_str().map(str::to_owned),
                        stream: e["stream"].as_str().map(str::to_owned),
                        fields: e["fields"].as_object().cloned().unwrap_or_default(),
                    });
                }
                Some("error") => why = e["text"].as_str().unwrap_or_default().to_string(),
                _ => {}
            }
        });
    });
    (why, said.into_inner().unwrap_or_else(|p| p.into_inner()))
}

/// Each line `from` says, to its end: bytes that are not UTF-8 read as U+FFFD (a tool's legacy code page stops
/// nothing), a line longer than [`LINE_READ`] in pieces of it, the line's end taken off.
fn each_line(from: impl std::io::Read, mut each: impl FnMut(&str)) {
    use std::io::{BufRead, Read};
    let mut from = std::io::BufReader::new(from);
    let mut line = Vec::new();
    loop {
        line.clear();
        match (&mut from).take(LINE_READ).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => each(String::from_utf8_lossy(&line).trim_end_matches(['\n', '\r'])),
        }
    }
}

/// The most of one line [`each_line`] reads at once (an event of the nested builder is far less).
const LINE_READ: u64 = 1 << 20;

/// The end of what a program said, kept as it says it: its last [`Tail::LINES`] lines that are not blank, each cut to
/// [`Tail::LINE_BYTES`], at most [`Tail::BYTES`] in all; the oldest go first.
#[derive(Debug, Default)]
struct Tail {
    lines: std::collections::VecDeque<String>,
    bytes: usize,
}

impl Tail {
    const LINES: usize = 20;
    const LINE_BYTES: usize = 1 << 10;
    const BYTES: usize = 8 << 10;

    /// `text`'s lines (a log event's text may hold several) after those kept.
    fn push(&mut self, text: &str) {
        for line in text.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()) {
            let line = if line.len() > Self::LINE_BYTES {
                let mut cut = Self::LINE_BYTES;
                while !line.is_char_boundary(cut) {
                    cut -= 1;
                }
                format!("{}…", &line[..cut])
            } else {
                line.to_string()
            };
            self.bytes += line.len();
            self.lines.push_back(line);
            while self.lines.len() > Self::LINES || self.bytes > Self::BYTES {
                self.bytes -= self.lines.pop_front().map_or(0, |l| l.len());
            }
        }
    }

    /// The lines kept, one a line.
    fn text(&self) -> String {
        self.lines.iter().map(String::as_str).collect::<Vec<_>>().join("\n")
    }
}

/// The command line of [`third_party_objects`]'s builder, this program again: the set compiled from `src` into `set`,
/// with `fs`'s work folder and store and `cache`, its events as JSON. `dev compile`: a developer's command, so under a
/// play name (a launcher's `Longshot.exe`) it is run and never taken as the game's arguments (play::wanted).
pub(crate) fn third_party_args(
    src: &Path,
    fs: &Path,
    cache: &Path,
    jobs: usize,
    set: &Path,
) -> Vec<std::ffi::OsString> {
    let mut a: Vec<std::ffi::OsString> =
        vec!["dev".into(), "compile".into(), "--work".into(), fs.join("third-party-work").into()];
    a.extend(["--root".into(), src.into(), "--store".into(), fs.join("store").into()]);
    a.extend(["--jobs", &jobs.to_string(), "--output", "json", "--cache"].map(Into::into));
    a.extend([cache.into(), "--third-party-objects".into(), set.into()]);
    a
}

/// [`third_party_objects`]' error when its builder failed (`status`): its `error` event's text (`why`), and the end of
/// what it said (`end`, [`Tail::text`]).
fn not_compiled(status: &str, why: &str, end: &str) -> String {
    let mut text = format!("The third-party objects could not be compiled from the source ({status})");
    if !why.is_empty() {
        text += &format!(": {why}");
    }
    if !end.is_empty() {
        text += &format!(". The end of what the builder said:\n{end}");
    }
    text
}

/// The game's Rust compiled from the source, for this system (the new builder's pack carries it in its tree, and a build
/// of that tree links it: build_driver::sources::carried_rust), and the seconds it took.
fn game_rust(src: &Path, tc: &Toolchain, target: &Path, jobs: usize, r: &Reporter) -> Result<(PathBuf, f64)> {
    let archive =
        build_tools::cargo::out_dir(target, "game").join(build_compile::rust::Target::this_system().library());
    let flags = [build_tools::cargo::remap(src, "claysong")];
    let command = tc.build(src, &["--profile", "game", "-p", "longshot-rs", "--lib"], &flags, jobs, target);
    let (made, seconds) = cargo::build(command, &archive, 0, "The game's Rust", r)?;
    r.log(format!("the game's Rust compiled in {seconds:.1} s"));
    Ok((made, seconds))
}

/// The `--add` that puts `lib`, the game's Rust built for this system, where the carried tree holds it.
fn game_rust_add(lib: &Path) -> String {
    let at = build_driver::sources::carried_rust_path(build_compile::rust::Target::this_system());
    format!("{}={}", at.to_string_lossy().replace('\\', "/"), lib.display())
}

/// The pack the builder carries, written to `pack`: its own tree, from the source it is compiled from
/// (build_driver::sources' `TREE` and `LEFT_OUT`), `VERSION`, the third-party objects, RenHDrum's library and the game's
/// Rust for this system, plus the source's tools. Each member is compressed quickly (a pack for this PC:
/// build_driver::sources::compress_fast).
fn make_pack(
    src: &Path,
    version: &str,
    objects: Option<&Path>,
    renhdrum: Option<&Path>,
    game_rust: &Path,
    pack: &Path,
) -> Result<build_driver::sources::Written> {
    use build_driver::sources;
    let fail = |e: String| Error::player("pack_failed", format!("What the builder carries could not be made: {e}"));
    let present: Vec<&str> = sources::TREE.into_iter().filter(|p| src.join(p).exists()).collect();
    let listed = sources::listed(src, &present).map_err(fail)?;
    let name = if cfg!(windows) { "renhdrum.dll" } else { "renhdrum.so" };
    let mut add = vec![game_rust_add(game_rust)];
    if let Some(f) = renhdrum {
        add.push(format!("third_party/renhdrum/{name}={}", f.display()));
    }
    let entries = sources::tree_entries_leaving(src, &listed, version, "source", objects, &add, &sources::LEFT_OUT)
        .map_err(fail)?;
    let mut tools: Vec<(String, PathBuf)> = std::fs::read_dir(src.join("tools"))
        .map_err(|e| Error::io(src.join("tools"), e))?
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .collect();
    tools.sort();
    sources::write(pack, &entries, &tools, &sources::compress_fast).map_err(fail)
}

/// The new builder asked its version (`--version`): it must read the pack it carries as the release `version`, so a
/// source whose pack has another format than this builder writes is said, not installed.
fn check_reads_its_pack(program: &Path, version: &str) -> Result<()> {
    let out = build_core::child::output(build_core::child::command(program).arg("--version"))
        .map_err(|e| Error::io(program, e))?;
    let line = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if out.status.success() && line.starts_with(&format!("longshot-builder {version} (source ")) {
        return Ok(());
    }
    Err(Error::player(
        "pack_failed",
        format!("The builder compiled from this source does not read the pack it made ({line:?})."),
    ))
}

/// The compiled builder `built` with the pack at `pack` appended (build_driver::sources::attach), written to `to`
/// (executable).
fn attach(built: &Path, pack: &Path, to: &Path) -> Result<()> {
    let program = std::fs::read(built).map_err(|e| Error::io(built, e))?;
    let pack = std::fs::read(pack).map_err(|e| Error::io(pack, e))?;
    let bytes = build_driver::sources::attach(&program, &pack).map_err(|e| Error::player("pack_failed", e))?;
    std::fs::write(to, bytes).map_err(|e| Error::io(to, e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o755)).map_err(|e| Error::io(to, e))?;
    }
    Ok(())
}

/// The compiled builder put at `program` (Windows: made a windowed program, as a release's version folder has it),
/// through `<program>.new`: its SHA-256.
fn put(built: &Path, program: &Path) -> Result<String> {
    let bytes = std::fs::read(built).map_err(|e| Error::io(built, e))?;
    let bytes = if cfg!(windows) {
        release::swap::windowed(bytes).map_err(|e| Error::player("pack_failed", e))?
    } else {
        bytes
    };
    if let Some(dir) = program.parent() {
        std::fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
    }
    let new = PathBuf::from(format!("{}.new", program.display()));
    std::fs::write(&new, &bytes).map_err(|e| Error::io(&new, e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).map_err(|e| Error::io(&new, e))?;
    }
    build_core::fsx::rename(&new, program).map_err(|e| Error::io(program, e))?;
    Ok(build_core::key::to_hex(&<sha2::Sha256 as sha2::Digest>::digest(&bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A builder that failed with no `error` event (one that, say, took the command line for something else) is
    /// said with the end of what it printed, so a player sees why; its `error` event's text comes first when it sent one.
    #[test]
    fn a_failed_third_party_compile_says_the_end_of_what_the_builder_said() {
        let errored = not_compiled("exit code: 2", "longshot-builder: no --work", "line 1");
        assert!(errored.contains("exit code: 2): longshot-builder: no --work"), "{errored}");
        assert!(errored.ends_with("The end of what the builder said:\nline 1"), "{errored}");
        let silent = not_compiled("exit code: 1", "", "line 1\nline 2");
        assert_eq!(
            silent,
            "The third-party objects could not be compiled from the source (exit code: 1). The end of what the builder said:\nline 1\nline 2"
        );
        assert!(!not_compiled("exit code: 1", "no --work", "").contains("The end of"), "nothing said: nothing added");
    }

    fn scratch(name: &str) -> PathBuf {
        let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../target/test-scratch");
        let d = d.join(format!("from-source-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn quiet() -> Reporter {
        Reporter::to(build_core::report::Format::Json, Box::new(std::io::sink()))
    }

    /// What the nested builder says on both pipes, read as [`third_party_objects`] reads it: its events, its stderr,
    /// a log event of several lines and a line that is no event, all in the end it keeps; a byte that is not UTF-8
    /// stops neither pipe; its `error` event is the why.
    #[test]
    fn the_builder_s_output_is_read_to_its_end_on_both_pipes() {
        let mut stdout = Vec::new();
        stdout.extend_from_slice(b"{\"v\":1,\"type\":\"progress\",\"fraction\":0.5}\n");
        stdout.extend_from_slice(b"{\"v\":1,\"type\":\"log\",\"text\":\"log one\\nlog two\",\"level\":\"ERROR\"}\n");
        stdout.extend_from_slice(b"not an event \xff\xfe\r\n");
        stdout.extend_from_slice(b"{\"v\":1,\"type\":\"error\",\"text\":\"the error event\"}\n");
        let mut stderr = b"stderr one\n\n   \nstderr \x81\x8d two\r\n".to_vec();
        stderr.extend_from_slice(b"stderr three, after the bytes and no line end");
        let (why, said) = drain(&stdout[..], &stderr[..], &quiet());
        assert_eq!(why, "the error event");
        let mut lines: Vec<&str> = said.lines.iter().map(String::as_str).collect();
        lines.sort_unstable();
        assert_eq!(
            lines,
            [
                "log one",
                "log two",
                "not an event \u{fffd}\u{fffd}",
                "stderr one",
                "stderr three, after the bytes and no line end",
                "stderr \u{fffd}\u{fffd} two",
            ]
        );
    }

    /// The end is kept while the builder speaks, not all it said: the last 20 lines, each cut to 1 KiB, 8 KiB in all.
    #[test]
    fn the_end_kept_is_bounded_while_the_builder_speaks() {
        let stderr: String = (1..=5000).map(|n| format!("stderr line {n}\n")).collect();
        let (why, said) = drain(&b""[..], stderr.as_bytes(), &quiet());
        assert_eq!(why, "");
        assert_eq!(said.lines.len(), Tail::LINES);
        assert_eq!(said.lines.front().map(String::as_str), Some("stderr line 4981"));
        assert!(said.text().ends_with("stderr line 5000"));

        let long = format!("{}\n", "é".repeat(4000));
        let (_, said) = drain(&b""[..], long.repeat(30).as_bytes(), &quiet());
        assert!(said.bytes <= Tail::BYTES && said.text().len() <= Tail::BYTES + Tail::LINES, "{}", said.bytes);
        assert!(said.lines.iter().all(|l| l.len() <= Tail::LINE_BYTES + '…'.len_utf8() && l.ends_with('…')));
        assert_eq!(said.bytes, said.lines.iter().map(String::len).sum::<usize>());

        let mut t = Tail::default();
        t.push(&(1..=30).map(|n| format!("event line {n}")).collect::<Vec<_>>().join("\n"));
        assert_eq!((t.lines.len(), t.lines.front().map(String::as_str)), (20, Some("event line 11")));
    }

    #[test]
    fn a_version_s_name() {
        for ok in ["pr-2286-72beb786", "source-72beb786", "main-1.2", "v3.1.0"] {
            assert!(name_ok(ok), "{ok}");
        }
        for bad in ["", "-x", "a b", "a/b", "../x", &"a".repeat(65)] {
            assert!(!name_ok(bad), "{bad}");
        }
    }

    #[test]
    fn a_folder_built_from_the_commit_already_is_kept() {
        let d = scratch("built-already");
        let c = "72beb786419f0123456789abcdef0123456789ab";
        assert!(!built_already(&d, c, "f", "v"), "no note");
        std::fs::write(d.join(program_name()), b"program").unwrap();
        let sha = build_driver::sha256_file(&d.join(program_name())).unwrap().0;
        let note = |commit: &str, sha: &str| {
            serde_json::json!({"commit": commit, "archive_sha256": "f", "version": "v", "program": program_name(), "program_sha256": sha})
                .to_string()
        };
        std::fs::write(d.join(NOTE), note(c, &sha)).unwrap();
        assert!(built_already(&d, c, "f", "v"));
        assert!(!built_already(&d, c, "f", "w"), "another name");
        assert!(!built_already(&d, c, "elsewhere", "v"), "another archive that says it is of the commit");
        std::fs::write(d.join(NOTE), note(&"0".repeat(40), &sha)).unwrap();
        assert!(!built_already(&d, c, "f", "v"), "another commit");
        std::fs::write(d.join(NOTE), note(c, &"0".repeat(64))).unwrap();
        assert!(!built_already(&d, c, "f", "v"), "the program changed");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_new_builder_carries_its_game_rust_in_its_pack() {
        let add = game_rust_add(Path::new("liblongshot_rs.a"));
        let platform = build_compile::rust::Target::this_system().platform();
        assert_eq!(add, format!("longshot-rs/prebuilt/{platform}/liblongshot_rs.a=liblongshot_rs.a"));
    }

    #[test]
    fn a_folder_with_a_space_is_quoted_for_cc() {
        let plain = prefix_map_cflags("x86_64_unknown_linux_gnu", Path::new("/w/it's"), "renhdrum");
        assert_eq!(plain, [("CFLAGS_x86_64_unknown_linux_gnu".into(), "-ffile-prefix-map=/w/it's=renhdrum".into())]);
        let spaced = prefix_map_cflags("t", Path::new("/w/Jane's work"), "renhdrum");
        assert_eq!(
            spaced,
            [
                ("CFLAGS_t".to_string(), r"'-ffile-prefix-map=/w/Jane'\''s work=renhdrum'".to_string()),
                ("CC_SHELL_ESCAPED_FLAGS".into(), "1".into())
            ]
        );
    }
}
