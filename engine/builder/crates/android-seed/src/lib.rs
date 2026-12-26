//! STAGE A of the on-device prepare: the player's .nup to
//! `<out>/longshot_romfs.idx` (the romfs index the game reads its files through) and `<out>/claysong_shaders.bin` (the
//! shader seed, HKSEED01: build-assets' census over the romfs, read through that index).
//!
//! Progress goes to a small JSON file, replaced whole at least every 500 ms:
//! `{"phase":"index"|"seed"|"write","done":N,"total":1000,"unit":"permille","seconds":S}`; at the end it is replaced by
//! the result: `{"phase":"done","rc":0,"programs":P,"stages":S,"bytes":B,"seconds":T,"error":null}`.

pub mod game;

use build_core::{Error, Result};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The seed, in the game's data folder (the engine also takes the older `longshot_shaders.bin`).
pub const SEED_FILE: &str = "claysong_shaders.bin";

/// The arguments were unusable (an empty path, an output folder that can't be made).
pub const RC_ARGS: i32 = -1;
/// The .nup could not be opened or indexed.
pub const RC_INDEX: i32 = -2;
/// The census failed.
pub const RC_SEED: i32 = -3;
/// The seed could not be written.
pub const RC_WRITE: i32 = -4;
/// A panic (a bug), caught.
pub const RC_PANIC: i32 = -5;

/// What a build made.
#[derive(Debug, Default)]
pub struct Made {
    /// Programs and stages in the seed, and its size in bytes.
    pub programs: usize,
    /// (see programs)
    pub stages: usize,
    /// (see programs)
    pub bytes: u64,
    /// Files of the romfs indexed, and the damaged ones read through a stand-in.
    pub files: usize,
    /// (see files)
    pub stand_ins: usize,
    /// Files and containers the census skipped.
    pub skipped: usize,
}

/// Where the build is, written to the progress file by a ticker.
struct Progress {
    path: String,
    state: Mutex<(&'static str, f64)>,
    started: Instant,
}

impl Progress {
    fn set(&self, phase: &'static str, fraction: f64) {
        *self.state.lock().unwrap_or_else(|p| p.into_inner()) = (phase, fraction.clamp(0.0, 1.0));
    }

    fn write_now(&self) {
        let (phase, f) = *self.state.lock().unwrap_or_else(|p| p.into_inner());
        let line = serde_json::json!({
            "phase": phase, "done": (f * 1000.0).round() as u32, "total": 1000, "unit": "permille",
            "seconds": self.started.elapsed().as_secs_f64(),
        });
        write_small(&self.path, &line.to_string());
    }
}

/// The error as the app shows it: a full drive (ENOSPC, EDQUOT) from any file is `disk_full`, which the app says in its
/// own words ("free some space"); else the error as it is.
pub(crate) fn for_player(e: Error) -> Error {
    match &e {
        Error::Io { path, source } if build_core::is_disk_full(source) => build_core::disk_full(path),
        _ => e,
    }
}

/// A small file replaced whole (a reader never sees half of it). Best effort: progress is never worth failing for.
pub(crate) fn write_small(path: &str, text: &str) {
    if path.is_empty() {
        return;
    }
    let tmp = format!("{path}.tmp");
    if std::fs::write(&tmp, format!("{text}\n")).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// The build: index the .nup into `out`, census its romfs, write the seed. `jobs` census workers (1 or 2 on a phone:
/// each may hold up to 1 GiB of one file unpacked).
pub fn build(
    nup: &Path,
    out: &Path,
    jobs: usize,
    progress: &(dyn Fn(&'static str, f64) + Sync),
) -> std::result::Result<Made, (i32, Error)> {
    let mut made = Made::default();
    std::fs::create_dir_all(out).map_err(|e| (RC_ARGS, Error::io(out, e)))?;
    progress("index", 0.0);
    let index = (|| -> Result<_> {
        let n = game_files::nup::Nup::open(nup)?;
        let t = n.pick_title(None)?;
        // (kept when it is of this very .nup, made by these rules: a second run indexes nothing)
        let (done, _kept) = game_files::romfs::index_or_keep(&n, t, out, &mut |f| progress("index", f))?;
        made.files = done.entries;
        made.stand_ins = done.stand_ins.len();
        build_assets::romfs::Indexed::open(&out.join(game_files::romfs::INDEX_FILE))
    })()
    .map_err(|e| (RC_INDEX, e))?;
    progress("seed", 0.0);
    let census =
        build_assets::census::census(&index, jobs.max(1), &|f| progress("seed", f)).map_err(|e| (RC_SEED, e))?;
    progress("write", 0.0);
    let seed = out.join(SEED_FILE);
    made.bytes = write_seed(&seed, &census).map_err(|e| (RC_WRITE, Error::io(&seed, e)))?;
    made.programs = census.programs.len();
    made.stages = census.stages.len();
    made.skipped = census.skipped.len();
    Ok(made)
}

/// The census streamed to a file beside `path`, flushed, then renamed over it; its size.
fn write_seed(path: &Path, c: &build_assets::census::Census) -> std::io::Result<u64> {
    let tmp = path.with_extension("bin.tmp");
    let written = (|| {
        let mut w = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&tmp)?);
        c.write_to(&mut w)?;
        let f = w.into_inner().map_err(|e| e.into_error())?;
        f.sync_all()?;
        Ok(f.metadata()?.len())
    })();
    match written {
        Ok(n) => std::fs::rename(&tmp, path).map(|()| n),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// [`build`] with the progress file ticking every 400 ms and the result written to it at the end; the return code (0:
/// done) and the result's JSON. A panic is caught and returned as [`RC_PANIC`].
pub fn run(nup: &str, out: &str, jobs: usize, progress_path: &str) -> (i32, String) {
    let p = Progress { path: progress_path.to_string(), state: Mutex::new(("index", 0.0)), started: Instant::now() };
    let stop = AtomicBool::new(false);
    let result = std::thread::scope(|s| {
        s.spawn(|| {
            while !stop.load(Ordering::Relaxed) {
                p.write_now();
                std::thread::sleep(Duration::from_millis(400));
            }
        });
        let r = if nup.is_empty() || out.is_empty() {
            Err((RC_ARGS, Error::player("bad_args", "the .nup path and the output folder must be given")))
        } else {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                build(Path::new(nup), Path::new(out), jobs, &|phase, f| p.set(phase, f))
            }))
            .unwrap_or_else(|panic| {
                Err((RC_PANIC, Error::player("panic", format!("internal error: {}", panic_text(&*panic)))))
            })
        };
        stop.store(true, Ordering::Relaxed);
        r.map_err(|(rc, e)| (rc, for_player(e)))
    });
    let seconds = p.started.elapsed().as_secs_f64();
    let (rc, json) = match result {
        Ok(m) => (
            0,
            serde_json::json!({
                "phase": "done", "rc": 0, "programs": m.programs, "stages": m.stages, "bytes": m.bytes,
                "seconds": seconds, "files": m.files, "stand_ins": m.stand_ins, "skipped": m.skipped, "error": null,
            }),
        ),
        Err((rc, e)) => (
            rc,
            serde_json::json!({
                "phase": "done", "rc": rc, "programs": 0, "stages": 0, "bytes": 0, "seconds": seconds,
                "error": e.to_string(), "code": e.code(),
            }),
        ),
    };
    let json = json.to_string();
    write_small(progress_path, &json);
    let _ = std::io::stderr().flush();
    (rc, json)
}

/// A caught panic's message.
pub(crate) fn panic_text(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_default()
}

/// A JNI string's text (empty for null).
///
/// # Safety
/// `env` is the calling thread's JNIEnv, `s` one of the call's own local references (null allowed).
#[allow(unsafe_code)]
unsafe fn jni_text(env: *mut jni_sys::JNIEnv, s: jni_sys::jstring) -> String {
    // SAFETY: as the caller promises.
    unsafe {
        if s.is_null() {
            return String::new();
        }
        let f = &**env;
        let (Some(get), Some(release)) = (f.GetStringUTFChars, f.ReleaseStringUTFChars) else {
            return String::new();
        };
        let p = get(env, s, std::ptr::null_mut());
        if p.is_null() {
            return String::new();
        }
        let t = std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned();
        release(env, s, p);
        t
    }
}

/// `io.github.claysong.android.prepare.NativeBuilderBridge.nativeBuildSeed(nupPath: String, outDir: String, jobs: Int,
/// progressPath: String): Int`. Blocking: call it off the main thread.
///
/// # Safety
/// Called by the JVM only: `env` is the calling thread's JNIEnv, the strings its local references.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_io_github_claysong_android_prepare_NativeBuilderBridge_nativeBuildSeed(
    env: *mut jni_sys::JNIEnv,
    _this: jni_sys::jobject,
    nup: jni_sys::jstring,
    out: jni_sys::jstring,
    jobs: jni_sys::jint,
    progress: jni_sys::jstring,
) -> jni_sys::jint {
    // SAFETY: env is the calling thread's JNIEnv, the strings are the call's own local references (null allowed).
    let text = |s| unsafe { jni_text(env, s) };
    let (nup, out, progress) = (text(nup), text(out), text(progress));
    run(&nup, &out, jobs.clamp(1, 8) as usize, &progress).0
}

/// `io.github.claysong.android.prepare.NativeBuilderBridge.nativeBuildGame(nupPath: String, workDir: String, outDir:
/// String, jobs: Int, progressPath: String, toolchainDir: String): Int`: the game library from the .nup
/// ([`game`]; the lift's tree data in `<toolchainDir>/tree`; a file `<workDir>/optimize`: optimized for this phone).
/// 0: made (`<outDir>/libclaysong.so`), else [`game::RC_CANCEL`], [`game::RC_BUILD`], [`RC_PANIC`] or [`RC_ARGS`]; the
/// progress file ends with the result's JSON.
/// Blocking, tens of minutes: call it off the main thread, in a foreground service.
///
/// # Safety
/// Called by the JVM only: `env` is the calling thread's JNIEnv, the strings its local references.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_io_github_claysong_android_prepare_NativeBuilderBridge_nativeBuildGame(
    env: *mut jni_sys::JNIEnv,
    _this: jni_sys::jobject,
    nup: jni_sys::jstring,
    work: jni_sys::jstring,
    out: jni_sys::jstring,
    jobs: jni_sys::jint,
    progress: jni_sys::jstring,
    toolchain: jni_sys::jstring,
) -> jni_sys::jint {
    // SAFETY: env is the calling thread's JNIEnv, the strings are the call's own local references (null allowed).
    let text = |s| unsafe { jni_text(env, s) };
    let (nup, work, out, progress, toolchain) = (text(nup), text(work), text(out), text(progress), text(toolchain));
    if [&nup, &work, &out, &toolchain].iter().any(|s| s.is_empty()) {
        let why = "the .nup, work, out and toolchain paths must be given";
        write_small(&progress, &serde_json::json!({"phase": "done", "rc": RC_ARGS, "error": why}).to_string());
        return RC_ARGS;
    }
    let toolchain = std::path::PathBuf::from(toolchain);
    // (the app's "Optimize for this phone": kept in the work folder, so a resumed build goes on as it started)
    let optimize = std::path::Path::new(&work).join("optimize").exists();
    let a = game::Ask {
        nup: Some(nup.into()),
        exefs: None,
        work: work.into(),
        out: out.into(),
        jobs: jobs.clamp(1, 8) as usize,
        tree: toolchain.join("tree"),
        toolchain,
        optimize,
    };
    game::run(&a, &progress).0
}
