//! Find a shared pipeline cache after its SPIR-V store moves. Older builders included
//! the store's pathname in the driver fingerprint; leave their folders in place.
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// The shared shader cache folder's hint of the SPIR-V store an older builder keyed it by (a folder's own: never
/// copied into another).
pub const LEGACY_STORE: &str = "claysong_legacy_shader_store.txt";

fn opened(path: &Path, magic: &[u8; 4]) -> Option<(File, [u8; 16])> {
    if !path.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = [0; 16];
    let mut file = File::open(path).ok()?;
    file.read_exact(&mut bytes).ok()?;
    (&bytes[..4] == magic).then_some((file, bytes))
}

/// The SPIR-V store the game is given (shaders.rs's `shader_store`, as `configure_store` passes it): the same one when
/// LONGSHOT_SHADER_STORE is unset, so a direct start and a launcher's (its cache's `shader-store`) read one receipt.
/// None: the store is off.
fn store_dir(get: &impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let selected = super::shader_store(cfg!(windows), |k| get(k).map(std::ffi::OsString::from));
    (selected != Path::new("0")).then(|| std::path::absolute(&selected).unwrap_or(selected))
}

/// The per-user store of builders before the store followed the cache: a place an older preparation may name.
fn old_store_dir(get: &impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    if cfg!(windows) {
        return get("LOCALAPPDATA").filter(|v| !v.is_empty()).map(|p| Path::new(&p).join("Claysong/shaders"));
    }
    get("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| get("HOME").map(PathBuf::from).filter(|p| p.is_absolute()).map(|p| p.join(".cache")))
        .map(|p| p.join("claysong/shaders"))
}

/// The store's format, as gpu/vk/spirv_pack.h `kVersion`.
const STORE_VERSION: u32 = 2;

pub(super) struct StoreBounds {
    pub(super) pack: u64,
    pub(super) index: u64,
    pub(super) revision: u32,
}

/// Minimum lengths and compaction revision a preparation saw. Restoring shorter files
/// or replacing a pack with compacted offsets must invalidate its receipt.
pub(super) fn store_bounds(cache: &Path, get: impl Fn(&str) -> Option<String>) -> Option<StoreBounds> {
    let (programs, head) = opened(&cache.join("longshot_programs.bin"), b"HSP1")?;
    if programs.metadata().ok()?.len() <= 16 {
        return None;
    }
    let id = &head[4..8];
    if id == [0; 4] {
        return Some(StoreBounds { pack: 0, index: 0, revision: 0 });
    } // SPIR-V embedded in each program.
    let dir = store_dir(&get)?;
    let store = |name: &str, magic| {
        let (file, h) = opened(&dir.join(name), magic)?;
        (h[4..8] == STORE_VERSION.to_le_bytes() && &h[8..12] == id)
            .then(|| (file, u32::from_le_bytes(h[12..16].try_into().unwrap())))
    };
    let (mut pack, revision) = store("spirv.zpack", b"LSPK")?;
    let (mut index, index_revision) = store("spirv.zidx", b"LSPI")?;
    if revision != index_revision {
        return None;
    }
    let index_len = index.metadata().ok()?.len();
    let pack_len = pack.metadata().ok()?.len();
    if index_len < 48 || !(index_len - 16).is_multiple_of(32) || pack_len < 41 {
        return None;
    }
    // Each index entry points past its 24-byte blob header. Check the last
    // complete append, including its recorded hashes and sizes (the SPIR-V word
    // count in the low half, the bytes stored in the high half).
    let mut entry = [0u8; 32];
    index.seek(SeekFrom::Start(index_len - 32)).ok()?;
    index.read_exact(&mut entry).ok()?;
    let offset = u64::from_le_bytes(entry[16..24].try_into().ok()?);
    let sizes = u64::from_le_bytes(entry[24..32].try_into().ok()?);
    let (words, stored) = (sizes & u64::from(u32::MAX), sizes >> 32);
    if offset < 40 || words == 0 || stored == 0 || stored > words * 4 || offset.checked_add(stored)? > pack_len {
        return None;
    }
    let mut blob = [0u8; 24];
    pack.seek(SeekFrom::Start(offset - 24)).ok()?;
    pack.read_exact(&mut blob).ok()?;
    (blob[..16] == entry[..16] && blob[16..] == entry[24..]).then_some(StoreBounds {
        pack: pack_len,
        index: index_len,
        revision,
    })
}

pub(super) fn store_matches(cache: &Path, get: impl Fn(&str) -> Option<String>) -> bool {
    store_bounds(cache, get).is_some()
}

// The provenance file is only a hint. It never supplies a path to open: recompute the
// old builder's hash for the actual GPU/driver and compare it to the candidate's name.
fn old_driver(cache: &Path, driver: &str, store: &str) -> Option<String> {
    let legacy = format!("{driver}LONGSHOT_SHADER_STORE={store}\n");
    (cache.file_name()?.to_str()? == &build_core::key::sha1_hex(legacy.as_bytes())[..16]).then_some(legacy)
}

fn recorded_store(cache: &Path) -> Option<String> {
    let marker = cache.join(LEGACY_STORE);
    let meta = marker.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 32768 {
        return None;
    }
    let mut old = String::new();
    File::open(marker).ok()?.take(32769).read_to_string(&mut old).ok()?;
    (old.len() <= 32768).then_some(old)
}

fn legacy_store(cache: &Path, driver: &str, get: &impl Fn(&str) -> Option<String>) -> Option<String> {
    let matches = |s: &String| s != "0" && !s.is_empty() && old_driver(cache, driver, s).is_some();
    get("LONGSHOT_SHADER_STORE")
        .filter(matches)
        .or_else(|| recorded_store(cache).filter(matches))
        // Older builders only kept a hash of the original path and driver. Hash candidate
        // locations; never open the old path or accept a matching SPIR-V generation alone.
        .or_else(|| get("CLAYSONG_PREVIOUS_SHADER_STORE").filter(matches))
        .or_else(|| old_store_dir(get)?.to_str().map(str::to_owned).filter(matches))
}

pub(super) fn legacy_driver(cache: &Path, driver: &str, get: impl Fn(&str) -> Option<String>) -> Option<String> {
    let store = legacy_store(cache, driver, &get)?;
    old_driver(cache, driver, &store)
}

pub(super) fn remember_legacy(cache: &Path, driver: &str, get: impl Fn(&str) -> Option<String>) {
    if let Some(store) = legacy_store(cache, driver, &get)
        && store_matches(cache, &get)
    {
        let _ = build_core::fsx::write_if_changed(&cache.join(LEGACY_STORE), store.as_bytes());
    }
}

/// The shared shader cache for this translator and GPU, including a compatible
/// cache created by a builder that included the store location in its key.
pub fn cache_for(cache: &Path, translator: &str, get: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    resolve(cache, translator, &super::driver_id(&get)?, &get)
}

fn resolve(cache: &Path, translator: &str, driver: &str, get: &impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let canonical = super::cache_dir(cache, translator, driver)?;
    let parent = canonical.parent()?;
    let legacy = get("LONGSHOT_SHADER_STORE")
        .filter(|s| s != "0")
        .and_then(|store| super::cache_dir(cache, translator, &format!("{driver}LONGSHOT_SHADER_STORE={store}\n")));
    if let Some(old) = &legacy
        && old.symlink_metadata().is_ok_and(|m| m.is_dir())
        && store_matches(old, get)
    {
        return legacy;
    }
    if store_matches(&canonical, get) {
        return Some(canonical);
    }
    if let Ok(entries) = fs::read_dir(parent) {
        for entry in entries.flatten() {
            let dir = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir())
                && legacy_driver(&dir, driver, get).is_some()
                && store_matches(&dir, get)
            {
                return Some(dir);
            }
        }
    }
    // A different, populated store can still be in use by another installation.
    if canonical.join("longshot_programs.bin").exists() && legacy.is_some() {
        return legacy;
    }
    Some(canonical)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With LONGSHOT_SHADER_STORE unset, the receipt is looked for in the store the game is given: the cache's
    /// `shader-store`, as the launcher sets it, not the older per-user folder.
    #[test]
    fn the_receipt_s_store_is_the_game_s_when_none_is_named() {
        let cache = std::env::temp_dir().join("claysong-store-default");
        let get = |k: &str| (k == "CLAYSONG_CACHE").then(|| cache.display().to_string());
        assert_eq!(store_dir(&get), Some(cache.join("shader-store")));
        let off = |k: &str| (k == "LONGSHOT_SHADER_STORE").then(|| "0".to_string());
        assert_eq!(store_dir(&off), None);
    }

    fn file(dir: &Path, name: &str, magic: &[u8; 4], a: u32, b: u32) {
        fs::create_dir_all(dir).unwrap();
        let mut head = magic.to_vec();
        head.extend(a.to_le_bytes());
        head.extend(b.to_le_bytes());
        head.extend([0; 4]);
        match name {
            "spirv.zpack" | "spirv.zidx" => {
                head.extend([0xaa; 16]);
                if name == "spirv.zidx" {
                    head.extend(40u64.to_le_bytes());
                }
                head.extend((1u64 | 4 << 32).to_le_bytes());
                if name == "spirv.zpack" {
                    head.extend(7u32.to_le_bytes());
                }
            }
            _ => head.push(1),
        }
        fs::write(dir.join(name), head).unwrap();
    }

    fn store(dir: &Path, id: u32) {
        file(dir, "spirv.zpack", b"LSPK", 2, id);
        file(dir, "spirv.zidx", b"LSPI", 2, id);
    }

    #[test]
    fn moved_store_keeps_a_verified_legacy_driver_cache() {
        let root = crate::scratch("shader-cache-store-relocation");
        let cache = root.join("builder");
        let original = root.join("original-store");
        let moved = root.join("moved-store");
        let get = |p: &Path, k: &str| (k == "LONGSHOT_SHADER_STORE").then(|| p.display().to_string());
        let old = super::super::cache_dir(
            &cache,
            "translator",
            &format!("gpu\nCLAYSONG_SHADER_STORE={}\n", original.display()),
        )
        .unwrap();
        let canonical = super::super::cache_dir(&cache, "translator", "gpu\n").unwrap();
        store(&original, 42);
        file(&old, "longshot_programs.bin", b"HSP1", 42, 1);
        let env = |k: &str| get(&original, k);
        assert_eq!(resolve(&cache, "translator", "gpu\n", &env), Some(old.clone()));
        remember_legacy(&old, "gpu\n", env);
        fs::rename(&original, &moved).unwrap();
        let env = |k: &str| get(&moved, k);
        assert_eq!(resolve(&cache, "translator", "gpu\n", &env), Some(old.clone()));
        assert!(legacy_driver(&old, "gpu\n", env).is_some());
        assert!(legacy_driver(&old, "other GPU\n", env).is_none());
        file(&moved, "spirv.zidx", b"LSPI", 2, 77);
        assert_eq!(resolve(&cache, "translator", "gpu\n", &env), Some(canonical.clone()));
        store(&moved, 77);
        assert!(!store_matches(&old, env));
        store(&moved, 42);
        fs::write(old.join(LEGACY_STORE), b"unrelated-location").unwrap();
        assert_eq!(resolve(&cache, "translator", "gpu\n", &env), Some(canonical));
    }

    #[test]
    fn move_before_upgrading_can_reuse_an_unmarked_custom_store_cache() {
        let root = crate::scratch("shader-cache-pre-upgrade-move");
        let cache = root.join("builder");
        let original = root.join("custom-store");
        let moved = root.join("relocated");
        let driver = "gpu and driver\n";
        let legacy = format!("{driver}LONGSHOT_SHADER_STORE={}\n", original.display());
        let old = super::super::cache_dir(&cache, "translator", &legacy).unwrap();
        let env = |k: &str| (k == "LONGSHOT_SHADER_STORE").then(|| moved.display().to_string());
        let hint = |k: &str| match k {
            "CLAYSONG_PREVIOUS_SHADER_STORE" => Some(original.display().to_string()),
            _ => env(k),
        };
        store(&original, 42);
        file(&old, "longshot_programs.bin", b"HSP1", 42, 1);
        fs::rename(&original, &moved).unwrap(); // The old builder has never written a marker.
        assert!(!old.join(LEGACY_STORE).exists());
        assert_ne!(resolve(&cache, "translator", driver, &env), Some(old.clone()));
        assert_ne!(resolve(&cache, "translator", "another GPU\n", &hint), Some(old.clone()));
        store(&moved, 7);
        assert_ne!(resolve(&cache, "translator", driver, &hint), Some(old.clone()));
        store(&moved, 42);
        assert_eq!(resolve(&cache, "translator", driver, &hint), Some(old.clone()));
        assert_eq!(legacy_driver(&old, driver, hint), Some(legacy));
        remember_legacy(&old, driver, hint);
        assert_eq!(resolve(&cache, "translator", driver, &env), Some(old));
    }

    #[test]
    fn truncated_or_inconsistent_store_does_not_validate_the_program_cache() {
        let root = crate::scratch("shader-store-bounds");
        let dir = root.join("pack");
        let get = |k: &str| (k == "LONGSHOT_SHADER_STORE").then(|| dir.display().to_string());
        file(&root, "longshot_programs.bin", b"HSP1", 7, 0);
        for (name, len) in [("spirv.zpack", 16), ("spirv.zidx", 16), ("spirv.zidx", 47), ("spirv.zpack", 40)] {
            store(&dir, 7);
            let current = store_bounds(&root, get).unwrap();
            assert_eq!((current.pack, current.index, current.revision), (44, 48, 0));
            fs::OpenOptions::new().write(true).open(dir.join(name)).unwrap().set_len(len).unwrap();
            assert!(store_bounds(&root, get).is_none());
        }
        store(&dir, 7);
        let idx = dir.join("spirv.zidx");
        let mut entry = fs::read(&idx).unwrap();
        entry[32..40].copy_from_slice(&u64::MAX.to_le_bytes());
        fs::write(&idx, entry).unwrap();
        assert!(store_bounds(&root, get).is_none());
        store(&dir, 7);
        let mut entry = fs::read(&idx).unwrap();
        entry[16] ^= 8;
        fs::write(idx, entry).unwrap();
        assert!(store_bounds(&root, get).is_none());

        store(&dir, 7);
        let pack = dir.join("spirv.zpack");
        let mut bytes = fs::read(&pack).unwrap();
        bytes[12..16].copy_from_slice(&2u32.to_le_bytes());
        fs::write(pack, bytes).unwrap();
        assert!(store_bounds(&root, get).is_none());
        let index = dir.join("spirv.zidx");
        let mut bytes = fs::read(&index).unwrap();
        bytes[12..16].copy_from_slice(&2u32.to_le_bytes());
        fs::write(index, bytes).unwrap();
        assert_eq!(store_bounds(&root, get).unwrap().revision, 2);
    }

    #[test]
    fn inline_programs_need_no_external_store() {
        let cache = crate::scratch("shader-cache-inline");
        file(&cache, "longshot_programs.bin", b"HSP1", 0, 1);
        assert!(store_matches(&cache, |_| None));
        file(&cache, "longshot_programs.bin", b"bad!", 0, 1);
        assert!(!store_matches(&cache, |_| None));
    }
}
