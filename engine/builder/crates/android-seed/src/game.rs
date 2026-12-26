//! STAGE B of the on-device prepare: the game library made on the phone from
//! the player's .nup, no PC. Six steps, each resumable:
//!
//! 1. `exefs`: the .nup's exefs to `<work>/exefs` (extracted beside it, renamed into place: there means whole);
//! 2. `image`: `<work>/image/image.bin` + `image.json` (written only when changed);
//! 3. `lift`: `<work>/gen/` (the 4 generated C files, `rt/`, `units.txt`): the units' IR texts are NOT written, each
//!    is made when its compile starts and piped to the compiler's stdin (gen/ stays ~30 MB instead of 5.8 GB). An
//!    unchanged lift is skipped by its key;
//! 4. `compile`: each lifted unit `clang -x ir -` into `<work>/obj/<unit>.<unit key>.<flags key>.o`, the costliest
//!    first, `jobs` = min(asked, MemAvailable / 1 GiB) side by side, each beside the first starting only with
//!    1.5 GB free (an adaptive pool). The object's name is the unit's marker: it is
//!    renamed into place only when whole, so a stopped build compiles only what is missing. A unit that fails beside
//!    others is compiled again alone (a compiler the kernel stopped for memory);
//! 5. `c`: the generated C (`table.c`, `imports.c`, `image.c`, `locations.c`) and the lift runtime (`rt/*.c`);
//! 6. `linking`: `<out>/libclaysong.so`, the whole library (the game-module split is not ported to Android yet), with the
//!    game-independent parts shipped in the APK under `<toolchain>/runtime/`: `libclaysong_host.a` and
//!    `libclaysong_tp.a` (taken whole), `libclaysong_rs.a`, and `lifted_order.txt` if there.
//!
//! The toolchain folder holds `clang` (and `ld.lld`) and, on the phone, `sysroot/` and `lib/clang/<ver>/`, which are
//! passed when there; `tree/` holds the tree data the lift reads (`host/*.c`, `game/*.c`, `game/sites/`) unless
//! another tree is given; `pgo/` the measured profile ([`Optimize`]). A file `<work>/cancel` stops the build between
//! units.
//!
//! "Optimize for this phone" ([`Ask::optimize`]; a file `<work>/optimize` asks for it through the JNI): the code for the
//! phone's own fastest core ([`this_cpu`]) instead of generic ARMv8.2, and the laptop's measured profile, as
//! compile_lifted.sh `LIFTED_MODE=pgo_use` (the hot units of `pgo/hot_units.txt` at -O2, the others at -O1,
//! `-fprofile-use=pgo/lifted.profdata -fsplit-machine-functions`) with the linking order of `pgo/lifted_order.txt`. Its
//! flags and the profile's content are in each object's flags key: a toggle compiles every unit again.

use build_core::key::Key;
use build_core::report::{Event, Format, Reporter};
use build_core::{Error, IoContext, Result, fsx};
use lift::whole::{self, LiftOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

// ponytail: the build-driver's file itself (build-driver is too heavy for the phone); move it to a light crate if a
// third user comes.
#[path = "../../build-driver/src/hle.rs"]
#[allow(dead_code)]
mod hle;

/// The steps, in order.
pub const STEPS: [&str; 6] = ["exefs", "image", "lift", "compile", "c", "linking"];
/// The library made, in `out`.
pub const LIBRARY: &str = "libclaysong.so";
/// The build was stopped by `<work>/cancel`.
pub const RC_CANCEL: i32 = -6;
/// A step failed (the result's `error` and `code` say which and why).
pub const RC_BUILD: i32 = -7;

/// The flags of every Android compile (rebuild_all_apk.sh's and compile_lifted.sh's).
const TARGET: [&str; 2] = ["--target=aarch64-linux-android30", "-march=armv8.2-a+lse+rcpc+dotprod"];
/// A lifted unit's (compile_lifted.sh, base_fsec at -O1).
const LIFTED: &[&str] = &[
    "-fPIC",
    "-g0",
    "-Wno-everything",
    "-ffunction-sections",
    "-O1",
    "-mllvm",
    "-rotation-max-header-size=0",
    "-mllvm",
    "-capture-tracking-max-uses-to-explore=5000",
    "-mllvm",
    "-cgpp-huge-func=1000",
    "-mllvm",
    "-grow-region-complexity-budget=1000",
];
/// A generated C file's (rebuild_all_apk.sh's CF; `-DA64_RUNTIME` for `a64_rt.c` only, the others are the game's side:
/// a64_module.c does not compile with it; `table.c`, 25 MB of data, at -O0). These give the PC build's objects byte
/// for byte.
const C: &[&str] = &["-fPIC", "-D_GNU_SOURCE", "-Wno-everything"];
/// The linking's (build_apk.sh's, with the debug info stripped as the APK's copy is).
const LINKING: &[&str] = &[
    "-shared",
    "-fuse-ld=lld",
    "-Wl,-z,max-page-size=16384",
    "-Wl,--no-undefined",
    "-Wl,--gc-sections",
    "-Wl,--export-dynamic",
    // (guest calls bind inside the library, no PLT/GOT hop: game CPU -5.6% still / -4.1% panning, W258, 2026-12-12)
    "-Wl,-Bsymbolic-non-weak-functions",
    "-Wl,--strip-debug",
    "-static-libstdc++",
];
const LINKING_LIBS: &[&str] = &["-landroid", "-laaudio", "-lmediandk", "-llog", "-ldl", "-lm", "-lz"];

/// What to build.
#[derive(Clone, Debug)]
pub struct Ask {
    /// The player's .nup; None: `exefs` is an exefs already there.
    pub nup: Option<PathBuf>,
    /// The exefs to take when there is no .nup.
    pub exefs: Option<PathBuf>,
    /// The work folder (exefs, image, gen, obj): kept between runs, so a build goes on where it stopped.
    pub work: PathBuf,
    /// Where the library goes.
    pub out: PathBuf,
    /// The compiles side by side asked for (fewer when memory is short).
    pub jobs: usize,
    /// The toolchain folder (the module's docs).
    pub toolchain: PathBuf,
    /// The tree data the lift reads (`host/`, `game/`): `<toolchain>/tree` by default.
    pub tree: PathBuf,
    /// Optimize for this phone (the module's docs).
    pub optimize: bool,
}

/// The optimized build's choices (the module's docs).
pub struct Optimize {
    /// `-mcpu`'s value (None: the phone's fastest core is not known here, the generic target stays).
    pub cpu: Option<&'static str>,
    profile: PathBuf,
    /// The profile's content key (sha1).
    profile_key: String,
    hot: std::collections::BTreeSet<String>,
    order: PathBuf,
}

impl Optimize {
    /// From `<toolchain>/pgo/` and the phone's core; refused when the profile is not shipped.
    pub fn new(toolchain: &Path, cpu: Option<&'static str>) -> Result<Optimize> {
        let pgo = toolchain.join("pgo");
        let (profile, order, hot) =
            (pgo.join("lifted.profdata"), pgo.join("lifted_order.txt"), pgo.join("hot_units.txt"));
        if ![&profile, &order, &hot].iter().all(|f| f.is_file()) {
            return Err(Error::player(
                "no_profile",
                format!("the measured profile is not in this app ({})", pgo.display()),
            ));
        }
        let hot = std::fs::read_to_string(&hot).at(&hot)?;
        Ok(Optimize {
            cpu,
            profile_key: build_core::key::file_sha1(&profile)?,
            profile,
            hot: hot.lines().map(|l| l.trim().trim_end_matches(".ll").to_string()).filter(|l| !l.is_empty()).collect(),
            order,
        })
    }

    /// A lifted unit's flags in place of the base's `-O1` (compile_lifted.sh pgo_use).
    fn unit_flags(&self, unit: &str) -> Vec<String> {
        let opt = if self.hot.contains(unit) { "-O2" } else { "-O1" };
        [opt, format!("-fprofile-use={}", self.profile.display()).as_str(), "-fsplit-machine-functions"]
            .map(String::from)
            .to_vec()
    }
}

/// The compile's target flags: generic ARMv8.2, or `-mcpu=<the phone's core>+nosve+nosve2`.
fn target(opt: Option<&Optimize>) -> Vec<String> {
    let arch = match opt.and_then(|o| o.cpu) {
        // (never SVE: Qualcomm firmware disables it for apps on the Snapdragon 8 Gen 3 although its cores have it, so
        // code the compiler auto-vectorized with SVE dies with SIGILL there (test phone, 2026-12-12: addvl in a lifted unit))
        Some(cpu) => format!("-mcpu={cpu}+nosve+nosve2"),
        None => TARGET[1].to_string(),
    };
    vec![TARGET[0].to_string(), arch]
}

/// The phone's fastest core as clang names it for `-mcpu`: the online core with the highest `cpuinfo_max_freq` (the
/// last one listed on a tie), its `CPU part` from `/proc/cpuinfo`. None when it cannot be read or is not an ARM core
/// of ARMv8.2 or later that clang 19 knows. (clang's own `-mcpu=native` (LLVM 19 Host.cpp getHostCPUNameForARM)
/// takes the LAST `CPU part` line: a parked prime core is not listed and gives the next cluster's, and a part it does
/// not know (Oryon, Exynos) gives "generic", which would drop the +lse+rcpc+dotprod the generic build has.)
pub fn this_cpu() -> Option<&'static str> {
    let info = std::fs::read_to_string("/proc/cpuinfo").ok()?;
    cpu_of(&info, |n| {
        std::fs::read_to_string(format!("/sys/devices/system/cpu/cpu{n}/cpufreq/cpuinfo_max_freq"))
            .ok()?
            .trim()
            .parse()
            .ok()
    })
}

/// [`this_cpu`] from `/proc/cpuinfo`'s text and each core's top frequency (kHz).
fn cpu_of(cpuinfo: &str, max_khz: impl Fn(u32) -> Option<u64>) -> Option<&'static str> {
    let (mut n, mut implementer) = (0u32, "");
    let mut best: Option<(u64, u32, &str, &str)> = None;
    for line in cpuinfo.lines() {
        let Some((k, v)) = line.split_once(':') else { continue };
        match k.trim() {
            "processor" => n = v.trim().parse().unwrap_or(n),
            "CPU implementer" => implementer = v.trim(),
            "CPU part" => {
                let core = (max_khz(n).unwrap_or(0), n, implementer, v.trim());
                if best.is_none_or(|b| (core.0, core.1) >= (b.0, b.1)) {
                    best = Some(core);
                }
            }
            _ => {}
        }
    }
    let (_, _, implementer, part) = best?;
    if implementer != "0x41" {
        return None;
    }
    // (LLVM 19 Host.cpp's names of ARM's cores from ARMv8.2 on, the phones' big and middle ones)
    Some(match part {
        "0xd0b" => "cortex-a76",
        "0xd0d" => "cortex-a77",
        "0xd41" => "cortex-a78",
        "0xd4b" => "cortex-a78c",
        "0xd44" => "cortex-x1",
        "0xd4c" => "cortex-x1c",
        "0xd47" => "cortex-a710",
        "0xd48" => "cortex-x2",
        "0xd4d" => "cortex-a715",
        "0xd4e" => "cortex-x3",
        "0xd81" => "cortex-a720",
        "0xd82" => "cortex-x4",
        "0xd87" => "cortex-a725",
        "0xd85" => "cortex-x925",
        _ => return None,
    })
}

/// Where the build is: each change goes to the progress file (at most every 300 ms, and always at a step's start and
/// end) and to stdout as `@@STEP i/n name` and `@@PROGRESS done/total name` lines.
pub struct Progress {
    path: String,
    started: Instant,
    state: Mutex<(usize, u64, u64, Instant)>,
}

impl Progress {
    /// Progress written to the file at `path` (empty: none).
    pub fn new(path: &str) -> Progress {
        Progress { path: path.to_string(), started: Instant::now(), state: Mutex::new((0, 0, 0, Instant::now())) }
    }

    fn step(&self, i: usize) {
        println!("@@STEP {}/{} {}", i + 1, STEPS.len(), STEPS[i]);
        *self.state.lock().unwrap_or_else(|p| p.into_inner()) = (i, 0, 1, Instant::now());
        self.write();
    }

    fn set(&self, done: u64, total: u64) {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let shown = s.3.elapsed().as_millis() >= 300 || done >= total;
        (s.1, s.2) = (done, total);
        if shown {
            s.3 = Instant::now();
            drop(s);
            self.write();
        }
    }

    fn write(&self) {
        let (i, done, total, _) = *self.state.lock().unwrap_or_else(|p| p.into_inner());
        println!("@@PROGRESS {done}/{total} {}", STEPS[i]);
        let line = serde_json::json!({
            "phase": STEPS[i], "step": i + 1, "steps": STEPS.len(), "done": done, "total": total,
            "seconds": self.seconds(),
        });
        crate::write_small(&self.path, &line.to_string());
    }

    /// Since the build started.
    pub fn seconds(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }
}

/// The memory free now in MB (`MemAvailable`), if it can be read.
fn free_mb() -> Option<u64> {
    let t = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kb: u64 = t.lines().find_map(|l| l.strip_prefix("MemAvailable:"))?.trim().trim_end_matches("kB").trim().parse().ok()?;
    Some(kb >> 10)
}

/// The memory (MB) that must be free for a compiler beside the first to start: the largest unit's clang peaks at ~0.75 GB.
const GATE_MB: u64 = 1536;

/// The jobs to run: those asked, at most one per GiB free.
pub fn jobs_for(asked: usize) -> usize {
    let by_memory = free_mb().map_or(asked, |mb| (mb >> 10) as usize);
    asked.min(by_memory).max(1)
}

fn cancelled(work: &Path) -> Result<()> {
    if work.join("cancel").exists() {
        return Err(Error::player("cancelled", "the build was cancelled (it goes on from here when started again)"));
    }
    Ok(())
}

/// The toolchain's own flags: the sysroot and clang's resource folder when shipped beside it (the phone's), the linker.
fn toolchain_flags(tc: &Path) -> Vec<String> {
    let mut f = Vec::new();
    let sysroot = tc.join("sysroot");
    if sysroot.is_dir() {
        f.push(format!("--sysroot={}", sysroot.display()));
    }
    let resources = tc.join("lib/clang");
    if let Some(dir) = std::fs::read_dir(&resources).ok().and_then(|mut d| d.next()).and_then(|e| e.ok()) {
        f.push("-resource-dir".into());
        f.push(dir.path().display().to_string());
    }
    if tc.join("ld.lld").exists() {
        f.push(format!("--ld-path={}", tc.join("ld.lld").display()));
    }
    f
}

/// A short key of a compile's flags.
fn flags_key(flags: &[String]) -> String {
    Key::new().text("flags", &flags.join(" ")).hex()[..8].to_string()
}

/// `clang <flags> -o <obj>` run with `stdin` fed to it, into a file beside `obj` renamed over it when whole.
fn compile(clang: &Path, flags: &[String], stdin: Option<&[u8]>, obj: &Path) -> Result<()> {
    let tmp = obj.with_extension("o.tmp");
    let mut cmd = build_core::child::command(clang);
    cmd.args(flags).arg("-o").arg(&tmp).stdout(Stdio::null()).stderr(Stdio::piped());
    cmd.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() });
    let mut child = build_core::child::spawn(&mut cmd).at(clang)?;
    if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
        // (clang reads all of its input before it writes anything: no deadlock with stderr)
        let _ = pipe.write_all(text);
    }
    let out = child.wait_with_output().at(clang)?;
    if !out.status.success() {
        let _ = std::fs::remove_file(&tmp);
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: String = err.lines().rev().take(8).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
        return Err(Error::player(
            "compile_failed",
            format!("{} failed ({}): {tail}", obj.file_name().unwrap_or_default().to_string_lossy(), out.status),
        ));
    }
    std::fs::File::open(&tmp).and_then(|f| f.sync_all()).at(&tmp)?;
    std::fs::rename(&tmp, obj).at(obj)
}

/// Steps 1 and 2: the exefs and the image.
fn exefs_and_image(a: &Ask, p: &Progress) -> Result<PathBuf> {
    let exefs = a.work.join("exefs");
    p.step(0);
    let exefs = match (&a.nup, &a.exefs) {
        (Some(nup), _) => {
            if !exefs.is_dir() {
                // (moved, deleted, on a card taken out, access taken back, or damaged: the app asks for the file again)
                let n = game_files::nup::Nup::open(nup).map_err(|e| match crate::for_player(e) {
                    e @ Error::Player { code: "disk_full", .. } => e,
                    e => Error::player("dump_unreadable", format!("the game file could not be read: {e}")),
                })?;
                let t = n.pick_title(None)?;
                let part = a.work.join("exefs.part");
                fsx::remove_tree(&part)?;
                game_files::nup::extract(&n, t, &part, Some(game_files::nup::Part::Exefs), &mut |_| {})?;
                std::fs::rename(part.join(game_files::nup::Part::Exefs.name()), &exefs).at(&exefs)?;
                fsx::remove_tree(&part)?;
            }
            exefs
        }
        (None, Some(e)) => e.clone(),
        (None, None) => return Err(Error::player("bad_args", "a .nup or an exefs folder must be given")),
    };
    p.set(1, 1);
    p.step(1);
    let modules = game_files::nso::load_exefs(&exefs)?;
    let host = lift::whole::host::Host::read(&a.tree.join("host"))?;
    let opts = image::build::Options { hle: hle::hle_set(&modules, &host).symbols, ..Default::default() };
    image::build::Image::build(modules, &[], &opts)?.write(&a.work.join("image"))?;
    p.set(1, 1);
    Ok(exefs)
}

/// Step 3: the lift, its texts left unwritten. The texts to compile from, and the units.
fn lift(a: &Ask, exefs: &Path, jobs: usize, p: &Arc<Progress>) -> Result<(whole::Texts, Vec<whole::units::Listed>)> {
    p.step(2);
    let mut o = LiftOptions::new(a.work.join("image"), a.work.join("gen"));
    o.host = Some(a.tree.join("host"));
    o.tables = Some(a.tree.join("game"));
    o.npdm = Some(exefs.join("main.npdm"));
    o.jobs = jobs;
    o.keep_text = false;
    // (the build's default, CLAYSONG_HOT_SPLIT unset: on, nothing left out; no profile, so no hot units for it to touch)
    o.hot_split = Some(Default::default());
    let seen = Arc::clone(p);
    let r = Reporter::to(Format::Text, Box::new(std::io::sink())).observed(Some(Arc::new(move |e: &Event| {
        if let Event::Progress { fraction, .. } = e {
            seen.set((fraction * 1000.0) as u64, 1000);
        }
    })));
    let (outcome, session) = whole::run_with(&o, &r)?;
    p.set(1000, 1000);
    Ok((whole::Texts::new(o, session), outcome.units))
}

/// One compile to do: its object, its flags, and the unit whose text is its input (None: a C file in the flags).
struct Job {
    obj: PathBuf,
    flags: Vec<String>,
    unit: Option<String>,
}

/// Steps 4 and 5: every object, `jobs` compiles side by side; the objects in linking order.
fn compile_all(
    a: &Ask,
    opt: Option<&Optimize>,
    texts: &whole::Texts,
    units: &[whole::units::Listed],
    jobs: usize,
    p: &Progress,
) -> Result<Vec<PathBuf>> {
    let obj_dir = a.work.join("obj");
    std::fs::create_dir_all(&obj_dir).at(&obj_dir)?;
    let tc = toolchain_flags(&a.toolchain);
    let gen_dir = a.work.join("gen");

    let target = target(opt);
    // (a unit's flags and their key: the profile's content in the key when optimized)
    let unit_flags = |unit: &str| -> (Vec<String>, String) {
        let mut f: Vec<String> = target.iter().cloned().chain(LIFTED.iter().map(|s| s.to_string())).collect();
        f.extend(tc.iter().cloned());
        let mut keyed = f.clone();
        if let Some(o) = opt {
            f.retain(|x| x != "-O1");
            f.extend(o.unit_flags(unit));
            keyed = f.clone();
            keyed.push(o.profile_key.clone());
        }
        f.extend(["-c", "-x", "ir", "-"].map(String::from));
        (f, flags_key(&keyed))
    };
    let mut sorted: Vec<&whole::units::Listed> = units.iter().collect();
    sorted.sort_by_key(|u| std::cmp::Reverse(u.cost)); // (the costliest first: it sets the critical path)
    let lifted: Vec<Job> = sorted
        .iter()
        .map(|u| {
            let (flags, fk) = unit_flags(&u.name);
            Job {
                obj: obj_dir.join(format!("{}.{}.{fk}.o", u.name, &u.key[..u.key.len().min(16)])),
                flags,
                unit: Some(format!("{}.ll", u.name)),
            }
        })
        .collect();

    let mut c_jobs = Vec::new();
    let rt = gen_dir.join("rt");
    // (in build_apk.sh's linking order, obj_gen/*.o by name: image, imports, locations, rt_a64_*, table)
    let mut sources: Vec<PathBuf> = ["image.c", "imports.c", "locations.c"].iter().map(|f| gen_dir.join(f)).collect();
    sources.extend(["a64_fp.c", "a64_module.c", "a64_rt.c"].iter().map(|f| rt.join(f)));
    sources.push(gen_dir.join("table.c"));
    for src in sources {
        if !src.is_file() {
            continue; // (image.c without a main.npdm)
        }
        let mut flags: Vec<String> = target.iter().cloned().chain(C.iter().map(|s| s.to_string())).collect();
        flags.extend(tc.iter().cloned());
        flags.push(format!("-I{}", rt.display()));
        flags.push(if src.ends_with("table.c") { "-O0" } else { "-O2" }.into());
        if src.ends_with("a64_rt.c") {
            flags.push("-DA64_RUNTIME".into());
        }
        let mut k = Key::new();
        k.text("flags", &flags.join(" "));
        k.file(&gen_dir, &src)?;
        let stem = src.file_stem().unwrap_or_default().to_string_lossy();
        flags.extend(["-c".into(), src.display().to_string()]);
        c_jobs.push(Job { obj: obj_dir.join(format!("c_{stem}.{}.o", &k.hex()[..16])), flags, unit: None });
    }

    // (objects of earlier lifts or flags: never linked, their room freed)
    let wanted: std::collections::BTreeSet<&Path> = lifted.iter().chain(&c_jobs).map(|j| j.obj.as_path()).collect();
    for e in std::fs::read_dir(&obj_dir).at(&obj_dir)?.flatten() {
        if !wanted.contains(e.path().as_path()) {
            let _ = std::fs::remove_file(e.path());
        }
    }

    p.step(3);
    // (the units made are noted in units.txt even when the compile stopped: their content keys)
    let compiled = run_jobs(a, texts, &lifted, jobs, p);
    texts.finish()?;
    compiled?;
    p.step(4);
    run_jobs(a, texts, &c_jobs, jobs, p)?;
    // (linking order as build_apk.sh's: the generated C, then the lifted units by name)
    let mut lifted_objs: Vec<PathBuf> = lifted.into_iter().map(|j| j.obj).collect();
    lifted_objs.sort();
    Ok(c_jobs.into_iter().map(|j| j.obj).chain(lifted_objs).collect())
}

/// `todo` compiled, `jobs` at once; the failed ones once more, alone.
fn run_jobs(a: &Ask, texts: &whole::Texts, todo: &[Job], jobs: usize, p: &Progress) -> Result<()> {
    let total = todo.len() as u64;
    let done = AtomicUsize::new(todo.iter().filter(|j| j.obj.is_file()).count());
    p.set(done.load(Ordering::Relaxed) as u64, total);
    let next = AtomicUsize::new(0);
    let failed = Mutex::new(Vec::new());
    let stop = Mutex::new(None::<Error>);
    let one = |j: &Job| -> Result<()> {
        cancelled(&a.work)?;
        let text = match &j.unit {
            Some(name) => Some(texts.text(name)?),
            None => None,
        };
        compile(&a.toolchain.join("clang"), &j.flags, text.as_deref().map(str::as_bytes), &j.obj)
    };
    std::thread::scope(|s| {
        for w in 0..jobs.max(1) {
            let (next, failed, stop, done, one) = (&next, &failed, &stop, &done, &one);
            s.spawn(move || {
                loop {
                    if stop.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
                        return;
                    }
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(j) = todo.get(i) else { return };
                    if j.obj.is_file() {
                        continue;
                    }
                    // (the adaptive pool: a compiler beside the first starts only with room for it)
                    while w > 0 && free_mb().is_some_and(|mb| mb < GATE_MB) && !a.work.join("cancel").exists() {
                        std::thread::sleep(std::time::Duration::from_millis(500));
                    }
                    match one(j) {
                        Ok(()) => p.set(done.fetch_add(1, Ordering::Relaxed) as u64 + 1, total),
                        Err(e) if e.code() == "compile_failed" => failed.lock().unwrap_or_else(|e| e.into_inner()).push(i),
                        Err(e) => *stop.lock().unwrap_or_else(|e| e.into_inner()) = Some(e),
                    }
                }
            });
        }
    });
    if let Some(e) = stop.into_inner().unwrap_or_else(|e| e.into_inner()) {
        return Err(e);
    }
    for i in failed.into_inner().unwrap_or_else(|e| e.into_inner()) {
        one(&todo[i])?;
        p.set(done.fetch_add(1, Ordering::Relaxed) as u64 + 1, total);
    }
    Ok(())
}

/// Step 6: the library, linked beside its place, renamed into place.
fn linking(a: &Ask, opt: Option<&Optimize>, objs: &[PathBuf], p: &Progress) -> Result<PathBuf> {
    p.step(5);
    let rt = a.toolchain.join("runtime");
    for need in ["libclaysong_host.a", "libclaysong_tp.a", "libclaysong_rs.a"] {
        if !rt.join(need).is_file() {
            return Err(Error::player("no_runtime", format!("{} is missing", rt.join(need).display())));
        }
    }
    std::fs::create_dir_all(&a.out).at(&a.out)?;
    let lib = a.out.join(LIBRARY);
    let tmp = a.out.join(format!("{LIBRARY}.tmp"));
    let rsp = a.work.join("objs.rsp");
    let list: String = objs.iter().map(|o| format!("{}\n", o.display())).collect();
    fsx::write_atomic(&rsp, list.as_bytes())?;
    let mut cmd = build_core::child::command(a.toolchain.join("clang"));
    cmd.arg("--driver-mode=g++").arg(TARGET[0]).args(LINKING).args(toolchain_flags(&a.toolchain));
    cmd.arg("-Wl,--whole-archive").arg(rt.join("libclaysong_host.a")).arg(rt.join("libclaysong_tp.a"));
    cmd.arg("-Wl,--no-whole-archive").arg(format!("@{}", rsp.display())).arg(rt.join("libclaysong_rs.a"));
    let order = opt.map_or_else(|| rt.join("lifted_order.txt"), |o| o.order.clone());
    if order.is_file() {
        cmd.arg(format!("-Wl,--symbol-ordering-file={}", order.display()));
        cmd.arg("-Wl,--no-warn-symbol-ordering");
    }
    cmd.args(LINKING_LIBS).arg("-o").arg(&tmp);
    let out = build_core::child::output(&mut cmd).at(&a.toolchain)?;
    if !out.status.success() {
        let _ = std::fs::remove_file(&tmp);
        let err = String::from_utf8_lossy(&out.stderr);
        let head: String = err.lines().take(12).collect::<Vec<_>>().join("\n");
        return Err(Error::player("linking_failed", format!("the linking failed ({}): {head}", out.status)));
    }
    std::fs::File::open(&tmp).and_then(|f| f.sync_all()).at(&tmp)?;
    std::fs::rename(&tmp, &lib).at(&lib)?;
    p.set(1, 1);
    Ok(lib)
}

/// What a game build made.
#[derive(Debug)]
pub struct Made {
    /// The library.
    pub library: PathBuf,
    /// The lifted units in it.
    pub units: usize,
    /// The compiles run side by side.
    pub jobs: usize,
    /// Optimized for this phone: `-mcpu`'s value, or "generic" when the core is not known (the profile still used).
    pub optimized_for: Option<String>,
}

/// The whole build (the module's docs).
pub fn build(a: &Ask, p: &Arc<Progress>) -> Result<Made> {
    let _ = std::fs::remove_file(a.work.join("cancel"));
    std::fs::create_dir_all(&a.work).at(&a.work)?;
    if !a.toolchain.join("clang").exists() {
        return Err(Error::player(
            "no_toolchain",
            format!("the compiler is missing ({})", a.toolchain.join("clang").display()),
        ));
    }
    let opt = if a.optimize { Some(Optimize::new(&a.toolchain, this_cpu())?) } else { None };
    let jobs = jobs_for(a.jobs);
    let exefs = exefs_and_image(a, p)?;
    cancelled(&a.work)?;
    let (texts, units) = lift(a, &exefs, jobs, p)?;
    // (the lift's own peak is gone: the memory free said again for the compilers)
    let jobs = jobs_for(a.jobs);
    let objs = compile_all(a, opt.as_ref(), &texts, &units, jobs, p)?;
    cancelled(&a.work)?;
    let library = linking(a, opt.as_ref(), &objs, p)?;
    let optimized_for = opt.map(|o| o.cpu.unwrap_or("generic").to_string());
    Ok(Made { library, units: units.len(), jobs, optimized_for })
}

/// [`build`] with the result written to the progress file at the end, as [`crate::run`] does: the return code (0:
/// made; [`RC_CANCEL`], [`crate::RC_PANIC`], or [`RC_BUILD`]) and the result's JSON. `@@DONE <library>` or
/// `@@ERROR <text>` ends stdout.
pub fn run(a: &Ask, progress_path: &str) -> (i32, String) {
    let p = Arc::new(Progress::new(progress_path));
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| build(a, &p)))
        .unwrap_or_else(|panic| Err(Error::player("panic", format!("internal error: {}", crate::panic_text(&*panic)))))
        .map_err(crate::for_player);
    let (rc, json) = match r {
        Ok(m) => {
            println!("@@DONE {}", m.library.display());
            (0, serde_json::json!({"phase": "done", "rc": 0, "library": m.library, "units": m.units, "jobs": m.jobs,
                "optimized_for": m.optimized_for, "seconds": p.seconds(), "error": null}))
        }
        Err(e) => {
            println!("@@ERROR {e}");
            let rc = match e.code() {
                "cancelled" => RC_CANCEL,
                "panic" => crate::RC_PANIC,
                _ => RC_BUILD,
            };
            (rc, serde_json::json!({"phase": "done", "rc": rc, "library": null, "seconds": p.seconds(),
                "error": e.to_string(), "code": e.code()}))
        }
    };
    let json = json.to_string();
    crate::write_small(progress_path, &json);
    let _ = std::io::stdout().flush();
    (rc, json)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Snapdragon 8 Gen 3's /proc/cpuinfo: 2x A520, 5x A720, the X4 last.
    fn gen3(cores: &[u32]) -> String {
        cores
            .iter()
            .map(|&n| {
                let part = match n {
                    0..=1 => "0xd80",
                    2..=6 => "0xd81",
                    _ => "0xd82",
                };
                format!("processor\t: {n}\nBogoMIPS\t: 38.40\nCPU implementer\t: 0x41\nCPU part\t: {part}\n\n")
            })
            .collect()
    }
    fn khz(n: u32) -> Option<u64> {
        Some(match n {
            0..=1 => 2_265_600,
            2..=6 => 3_150_000,
            _ => 3_302_400,
        })
    }

    #[test]
    fn the_fastest_core_is_picked_wherever_it_is_listed() {
        assert_eq!(cpu_of(&gen3(&[0, 1, 2, 3, 4, 5, 6, 7]), khz), Some("cortex-x4"));
        assert_eq!(cpu_of(&gen3(&[7, 0, 1, 2]), khz), Some("cortex-x4"), "the prime core listed first");
        assert_eq!(cpu_of(&gen3(&[0, 1, 2, 3]), khz), Some("cortex-a720"), "the prime core parked: the fastest online");
        assert_eq!(cpu_of(&gen3(&[0, 1, 2, 7]), |_| None), Some("cortex-x4"), "no frequencies: the last listed");
    }

    #[test]
    fn a_game_file_that_is_gone_is_said_as_such_and_a_full_drive_as_disk_full() {
        let root = std::env::temp_dir().join(format!("claysong-gone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("tc")).unwrap();
        std::fs::write(root.join("tc/clang"), b"").unwrap();
        let ask = Ask {
            nup: Some(root.join("moved.nup")),
            exefs: None,
            work: root.join("work"),
            out: root.join("out"),
            jobs: 1,
            toolchain: root.join("tc"),
            tree: root.join("tc/tree"),
            optimize: false,
        };
        let progress = root.join("progress.json");
        let (rc, json) = run(&ask, progress.to_str().unwrap());
        assert_eq!(rc, RC_BUILD);
        assert!(json.contains("\"code\":\"dump_unreadable\""), "{json}");
        let full = Error::io("/data/x.o", std::io::Error::from_raw_os_error(28));
        assert_eq!(crate::for_player(full).code(), "disk_full");
        assert_eq!(crate::for_player(Error::io("/x", std::io::Error::from_raw_os_error(2))).code(), "io");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_unknown_core_keeps_the_generic_target() {
        let oryon = "processor\t: 0\nCPU implementer\t: 0x51\nCPU part\t: 0x001\n";
        assert_eq!(cpu_of(oryon, |_| Some(4_320_000)), None);
        assert_eq!(cpu_of("processor\t: 0\nCPU implementer\t: 0x41\nCPU part\t: 0xd03\n", |_| None), None, "A53: v8.0");
        assert_eq!(cpu_of("", |_| None), None);
        assert_eq!(target(None), TARGET.map(String::from).to_vec());
    }

    #[test]
    fn the_optimized_build_needs_the_profile_and_puts_hot_units_at_o2() {
        let tc = std::env::temp_dir().join(format!("claysong-opt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tc);
        assert_eq!(Optimize::new(&tc, None).err().map(|e| e.code()), Some("no_profile"));
        std::fs::create_dir_all(tc.join("pgo")).unwrap();
        std::fs::write(tc.join("pgo/lifted.profdata"), b"p").unwrap();
        std::fs::write(tc.join("pgo/lifted_order.txt"), b"f_80000000\n").unwrap();
        std::fs::write(tc.join("pgo/hot_units.txt"), b"lifted_80000000.ll\n").unwrap();
        let o = Optimize::new(&tc, Some("cortex-x4")).unwrap();
        assert_eq!(o.unit_flags("lifted_80000000")[0], "-O2");
        assert_eq!(o.unit_flags("lifted_81000000")[0], "-O1");
        assert!(o.unit_flags("lifted_81000000").iter().any(|f| f.starts_with("-fprofile-use=")));
        assert_eq!(target(Some(&o))[1], "-mcpu=cortex-x4+nosve+nosve2", "never SVE (SIGILL on the test phone)");
        let key = o.profile_key.clone();
        std::fs::write(tc.join("pgo/lifted.profdata"), b"q").unwrap();
        assert_ne!(Optimize::new(&tc, None).unwrap().profile_key, key, "a new profile, new objects");
        let _ = std::fs::remove_dir_all(&tc);
    }
}
