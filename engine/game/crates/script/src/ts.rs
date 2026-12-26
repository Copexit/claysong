//! TypeScript in the game (Modding API spec 7.2): a script mod ships its sources, and each `.ts`, `.tsx` or `.mts`
//! module is compiled to JavaScript as it loads, so a mod needs no build step. oxc 0.157.0 is an ordinary dependency of
//! this crate, called from Rust here (no library of its own, no C ABI): types stripped, JSX for the automatic runtime
//! of `claysong/ui/jsx-runtime`, what is newer than ES2023 lowered, and a source map, which crate::sourcemap is given
//! for the module's stack lines. A feature lowered with one of oxc's runtime helpers imports it (`using`'s
//! `@oxc-project/runtime/helpers/usingCtx`): the game serves the helpers of [`HELPERS`] (third_party/oxc-runtime,
//! embedded) and refuses a module that needs another, naming it.
//!
//! The builder's `mod test` compiles with this same module, so a mod's tests run the JavaScript the game runs. Change
//! [`VERSION`] with [`options`]: the cache is keyed by it.
//!
//! **The cache**, `modcache/js/<key>` in the game folder: the key the SHA-256 of the version line, the module's path in
//! the mod's folder and its source. A record is `LSTS2 <key> <code bytes> <map bytes> <sha256 of code and map>\n`, the
//! code and the map; one that does not read as one is compiled again and written over (beside itself, then moved, so
//! no thread sees half of one). A system mod's modules never come from the cache: the build compiled the embedded ones
//! ([`api::system::precompiled`], the same compile), and any other (`HOS_SYSTEM_MODS_DIR`'s live sources) is compiled
//! at each start, or found as [`Compiler::prepare`] compiled it ahead, in memory.
//!
//! An error is the module's: `src/main.ts:3:7: <message>`, thrown as a `SyntaxError`. A panic inside oxc is caught
//! (`catch_unwind`): with the game's `panic = "abort"` it ends the game instead, but a switch to `unwind` is then one
//! line of the profile, and the module's fault is what a player sees.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::qjs::{JsResult, Val};
use crate::runtime::ModState;

pub use ts_transform::{HELPERS, VERSION, helper, options, source_type, syntax_error, transform, transform_caught};

const RECORD: &str = "LSTS2 ";
/// A record's bytes at most (a module and its map).
const CACHE_MAX: usize = 64 << 20;
/// System mods' modules compiled ahead, kept for the run.
const PREPARED_MAX: usize = 512;

/// The cache's key of a module (nx2/mod_ts.py's `cache_key` makes the same).
#[must_use]
pub fn key_of(rel: &str, tsx: bool, src: &str) -> String {
    let head = format!("claysong-ts\0{VERSION}\0{rel}\0{}\0", if tsx { '1' } else { '0' });
    crate::sha256::hex(&[head.as_bytes(), src.as_bytes()])
}

/// A record of the cache as written.
#[must_use]
pub fn record(key: &str, code: &str, map: &str) -> Vec<u8> {
    let sum = crate::sha256::hex(&[code.as_bytes(), map.as_bytes()]);
    let mut out = format!("{RECORD}{key} {} {} {sum}\n", code.len(), map.len()).into_bytes();
    out.extend_from_slice(code.as_bytes());
    out.extend_from_slice(map.as_bytes());
    out
}

/// A record read back: its code and map when it is one of `key`, whole.
#[must_use]
pub fn read_record(bytes: &[u8], key: &str) -> Option<(String, String)> {
    let nl = bytes.iter().position(|&b| b == b'\n')?;
    let head = std::str::from_utf8(&bytes[..nl]).ok()?.strip_prefix(RECORD)?;
    let mut it = head.split(' ');
    let k = it.next()?;
    let cl = it.next()?.parse::<usize>().ok()?;
    let ml = it.next()?.parse::<usize>().ok()?;
    let sum = it.next()?;
    if k != key || cl > CACHE_MAX || ml > CACHE_MAX || it.next().is_some() {
        return None;
    }
    let body = &bytes[nl + 1..];
    if body.len() != cl + ml {
        return None;
    }
    let code = std::str::from_utf8(&body[..cl]).ok()?;
    let map = std::str::from_utf8(&body[cl..]).ok()?;
    (crate::sha256::hex(&[code.as_bytes(), map.as_bytes()]) == sum).then(|| (code.to_string(), map.to_string()))
}

/// A module compiled: its JavaScript, its map, and the CPU time the compile took (0 from the cache).
#[derive(Debug, Clone)]
pub struct Compiled {
    /// The JavaScript.
    pub code: String,
    /// The source map's JSON.
    pub map: String,
    /// CPU ns of the compile.
    pub compile_ns: i64,
}

/// The game's compiler: its cache's folder, and the system mods' modules compiled ahead. Shared by the main thread,
/// the workers and the loader's thread (`Arc`).
#[derive(Debug, Default)]
pub struct Compiler {
    cache: Option<PathBuf>,
    prepared: Mutex<HashMap<String, (String, String)>>,
    seq: AtomicU32,
}

impl Compiler {
    /// A compiler whose cache is `modcache/js/` of the game folder (none when this run has no game folder).
    #[must_use]
    pub fn for_game() -> Self {
        let cache = host_sys::paths::dir(host_sys::paths::Dir::Game).map(|g| g.join("modcache").join("js"));
        Self { cache, ..Self::default() }
    }

    /// A compiler with its cache in `dir` (`None`: no cache).
    #[must_use]
    pub fn with_cache(dir: Option<PathBuf>) -> Self {
        Self { cache: dir, ..Self::default() }
    }

    /// A system mod's module `rel` compiled now from bytes its folder's verified hash covers, kept in memory for the
    /// run: a trusted compile of the same path and bytes finds it. Any thread.
    pub fn prepare(&self, rel: &str, src: &str) {
        if !crate::modules::is_ts(rel) {
            return;
        }
        let tsx = rel.ends_with(".tsx");
        let key = key_of(rel, tsx, src);
        {
            let p = self.prepared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if p.contains_key(&key) || p.len() >= PREPARED_MAX {
                return;
            }
        }
        // (a module that does not compile is compiled again at its start, which says why)
        if let Ok((code, map)) = transform_caught(src, rel, tsx) {
            let mut p = self.prepared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if p.len() < PREPARED_MAX {
                p.entry(key).or_insert((code, map));
            }
        }
    }

    /// The module `rel` compiled from `src`, from the cache when it was before (never for `trusted`, a system mod's);
    /// why not ("src/main.ts:3:7: <message>").
    pub fn compile(&self, rel: &str, src: &str, trusted: bool) -> Result<Compiled, String> {
        // (a system mod's module the build compiled: its JavaScript as it is, no compile and no key to hash)
        if trusted && let Some((code, map)) = api::system::precompiled(rel, src) {
            return Ok(Compiled { code: code.to_owned(), map: map.to_owned(), compile_ns: 0 });
        }
        let tsx = rel.ends_with(".tsx");
        let key = key_of(rel, tsx, src);
        if trusted {
            let p = self.prepared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some((code, map)) = p.get(&key) {
                return Ok(Compiled { code: code.clone(), map: map.clone(), compile_ns: 0 });
            }
        }
        let path = self.cache.as_ref().filter(|_| !trusted).map(|d| d.join(&key));
        if let Some(p) = &path
            && let Some((code, map)) = std::fs::read(p).ok().and_then(|b| read_record(&b, &key))
        {
            return Ok(Compiled { code, map, compile_ns: 0 });
        }
        let t0 = host_sys::time::thread_user_ns();
        let (code, map) = transform_caught(src, rel, tsx)?;
        let compile_ns = host_sys::time::thread_user_ns() - t0;
        if let Some(p) = &path {
            self.write(p, &key, &code, &map);
        }
        Ok(Compiled { code, map, compile_ns })
    }

    /// The record written beside itself and moved over `path`: a reader sees the old one or this one.
    fn write(&self, path: &Path, key: &str, code: &str, map: &str) {
        let Some(dir) = path.parent() else { return };
        let _ = std::fs::create_dir_all(dir);
        let n = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let tmp = dir.join(format!("{key}.{:x}-{n:x}.new", std::process::id()));
        if std::fs::write(&tmp, record(key, code, map)).is_err() || std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

/// Files a reload's check looks at, at most, and how many folders deep.
const CHECK_FILES: usize = 4096;
const CHECK_DEPTH: usize = 8;

/// Each TypeScript module of a mod's folder `root` compiled (a reload's check, before the running instance stops):
/// not its `test/`, `node_modules`, `.` names or links; a file too big or not UTF-8 is left to the start. The first
/// error, as a module's compile gives it ("src/main.ts:3:7: <message>").
pub fn check_folder(compiler: &Compiler, root: &Path, trusted: bool) -> Result<(), String> {
    let mut stack = vec![(root.to_path_buf(), String::new(), 0usize)];
    let mut seen = 0usize;
    while let Some((dir, rel, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for e in entries {
            let Ok(name) = e.file_name().into_string() else { continue };
            if name.starts_with('.') || name == "node_modules" || (rel.is_empty() && name == "test") {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            let sub = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            if ft.is_dir() {
                if depth < CHECK_DEPTH {
                    stack.push((e.path(), sub, depth + 1));
                }
                continue;
            }
            if !ft.is_file() || !crate::modules::is_ts(&sub) {
                continue;
            }
            seen += 1;
            if seen > CHECK_FILES {
                return Ok(());
            }
            let Ok(bytes) = std::fs::read(e.path()) else { continue };
            if bytes.len() > CACHE_MAX {
                continue;
            }
            let Ok(src) = String::from_utf8(bytes) else { continue };
            compiler.compile(&sub, &src, trusted)?;
        }
    }
    Ok(())
}

/// A TypeScript module of mod `m` (`name`: "/src/main.ts") compiled, then compiled again as a module: the time it took
/// counts in no budget (its deadline moved on by it), and its map kept for its stack lines.
pub(crate) fn compile_for(m: &ModState, name: &str, src: &str) -> JsResult<Val> {
    let rel = &name[1..];
    let w0 = host_sys::time::now_ns();
    let compiler = std::sync::Arc::clone(&m.shared.ts);
    match compiler.compile(rel, src, m.system) {
        Err(why) => Err(m.cx.throw_syntax(&why)),
        Ok(c) => {
            if c.compile_ns > 0 {
                m.ts_ns.set(m.ts_ns.get() + c.compile_ns);
                m.deadline_push(c.compile_ns, host_sys::time::now_ns() - w0);
            }
            if !c.map.is_empty() {
                m.srcmaps.borrow_mut().put(&m.label, rel, &c.map);
            }
            m.cx.compile_module(&c.code, name)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folders_check_finds_a_module_that_does_not_compile() {
        let dir = std::env::temp_dir().join(format!("claysong-ts-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("test")).unwrap();
        std::fs::write(dir.join("src/main.ts"), "export const x: number = 1;\n").unwrap();
        std::fs::write(dir.join("test/a.test.ts"), "this is not ( typescript").unwrap();
        let c = Compiler::with_cache(None);
        assert_eq!(check_folder(&c, &dir, false), Ok(()), "test/ is not the mod's code");
        std::fs::write(dir.join("src/ui.tsx"), "export const v = <box;\n").unwrap();
        let err = check_folder(&c, &dir, false).unwrap_err();
        assert!(err.starts_with("src/ui.tsx:"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn types_are_stripped_and_jsx_imports_the_ui_runtime() {
        let (code, map) = transform("const x: number = 1;\nexport default x;\n", "a.ts", false, true).unwrap();
        assert!(code.contains("const x = 1"));
        assert!(map.is_some());
        let (code, _) = transform("export const v = <box />;\n", "a.tsx", false, false).unwrap();
        assert!(code.contains("claysong/ui/jsx-runtime"));
    }

    #[test]
    fn an_error_names_the_file_line_and_column() {
        let e = transform("let a = ;\n", "src/main.ts", false, false).unwrap_err();
        assert!(e.starts_with("src/main.ts:1:9: "), "{e}");
    }

    #[test]
    fn a_record_reads_back_only_whole_and_of_its_key() {
        let key = key_of("src/a.ts", false, "let a = 1");
        let r = record(&key, "code", "map");
        assert_eq!(read_record(&r, &key), Some(("code".into(), "map".into())));
        assert_eq!(read_record(&r, "other"), None);
        assert_eq!(read_record(&r[..r.len() - 1], &key), None);
        let mut bad = r.clone();
        *bad.last_mut().unwrap() = b'X';
        assert_eq!(read_record(&bad, &key), None);
        assert_ne!(key, key_of("src/a.tsx", true, "let a = 1"));
    }

    #[test]
    fn the_helper_is_served_and_the_version_names_oxc() {
        assert!(helper("@oxc-project/runtime/helpers/usingCtx").is_some());
        assert!(helper("@oxc-project/runtime/helpers/other").is_none());
        assert!(VERSION.contains("oxc 0.157.0"));
    }
}
