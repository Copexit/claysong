//! Successful shader preparations shared by installations using the same pipeline cache.
use super::shader_cache::StoreBounds;
use std::{
    fs,
    path::{Path, PathBuf},
};

const RECEIPTS: &str = "claysong_preparations";

fn receipt(cache: &Path, key: &str, revision: u32) -> PathBuf {
    let path = cache.join(RECEIPTS).join(key);
    if revision == 0 { path } else { path.with_added_extension(revision.to_string()) }
}

/// The receipt of the same preparation that lets the game grow its caches ([`grown`]): beside the exact one, which older
/// builders read and write as before.
fn grown_receipt(cache: &Path, key: &str, revision: u32) -> PathBuf {
    receipt(cache, key, revision).with_added_extension("grown")
}

/// The two expensive artifacts the game goes on writing in play: the program cache (it appends each program it
/// translates) and the Vulkan pipeline cache (written whole again from what it read and what play added: a save once it
/// has grown, and the play files merged in at a start).
const GROWING: [&str; 2] = ["longshot_programs.bin", "longshot_vk_pipelines.bin"];

/// Fingerprint the renderer's small completion record: its translator, seed hash and size, and driver warmup stamp.
/// prepare_check updates the seed file time and the recording time when an identical seed is copied; those are left out.
fn completion(cache: &Path) -> Option<build_core::key::Key> {
    let mut key = build_core::key::Key::new();
    let prepared = cache.join("longshot_prepared.bin");
    let meta = fs::metadata(&prepared).ok()?;
    if meta.len() != 48 {
        return None;
    }
    let prepared: [u8; 48] = fs::read(prepared).ok()?.try_into().ok()?;
    key.part("translator and seed", &prepared[..24]).part("warmup", &prepared[40..]);
    Some(key)
}

/// Each growing artifact's length, in [`GROWING`]'s order: None when one is missing or empty.
fn lengths(cache: &Path) -> Option<[u64; 2]> {
    let mut out = [0; 2];
    for (n, name) in out.iter_mut().zip(GROWING) {
        let meta = fs::metadata(cache.join(name)).ok()?;
        if !meta.is_file() || meta.len() == 0 {
            return None;
        }
        *n = meta.len();
    }
    Some(out)
}

/// Fingerprint the completion record, and the two expensive artifacts by length and write time: the receipts older
/// builders read. A partial run, a cleared cache or a replacement forces another preparation, and so does the game's
/// own growth of either file, which [`grown`] lets through. Avoid reading a gigabyte of Vulkan pipelines just to open
/// the launcher.
fn artifacts(cache: &Path) -> Option<String> {
    let mut key = completion(cache)?;
    for name in GROWING {
        let meta = fs::metadata(cache.join(name)).ok()?;
        if !meta.is_file() || meta.len() == 0 {
            return None;
        }
        let time = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
        key.part(name, &meta.len().to_le_bytes()).part("modified", &time.as_nanos().to_le_bytes());
    }
    Some(key.hex())
}

/// Whether the cache holds at least what a preparation left: the same completion record, and each growing artifact
/// no shorter than it was. The game only adds to them in play (a program cache record cut short is cut back to the
/// record before it, which the preparation had finished; a pipeline cache of another driver starts empty), so a cleared
/// or truncated cache, a cache of another driver and a new preparation's record still force another preparation, and
/// the first start's own pipeline save or a translated program does not.
fn grown(cache: &Path, receipt: &str, bounds: &StoreBounds) -> bool {
    let mut fields = receipt.split_whitespace();
    let (Some(proof), Some(pack), Some(index), Some(programs), Some(pipelines), None) =
        (fields.next(), fields.next(), fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return false;
    };
    let at_least = |text: &str, now: u64| text.parse::<u64>().is_ok_and(|prior| now >= prior);
    at_least(pack, bounds.pack)
        && at_least(index, bounds.index)
        && completion(cache).is_some_and(|now| now.hex() == proof)
        && lengths(cache).is_some_and(|[p, v]| at_least(programs, p) && at_least(pipelines, v))
}

/// Only the original installation can use an old local record, until shared receipts exist.
pub(super) fn can_adopt_legacy(cache: &Path) -> bool {
    matches!(cache.join(RECEIPTS).symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
        && artifacts(cache).is_some()
}

pub(super) fn matches(cache: &Path, key: &str, bounds: &StoreBounds) -> bool {
    if fs::read_to_string(grown_receipt(cache, key, bounds.revision)).is_ok_and(|found| grown(cache, &found, bounds)) {
        return true;
    }
    // (an older builder's receipt, or one this builder wrote beside it: the caches exactly as that preparation left them)
    let Some(found) = fs::read_to_string(receipt(cache, key, bounds.revision)).ok() else { return false };
    let mut fields = found.split_whitespace();
    let (Some(proof), Some(pack), Some(index), None) = (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return false;
    };
    pack.parse::<u64>().is_ok_and(|prior| bounds.pack >= prior)
        && index.parse::<u64>().is_ok_and(|prior| bounds.index >= prior)
        && artifacts(cache).is_some_and(|now| now == proof)
}

pub(super) fn publish(cache: &Path, key: &str, bounds: &StoreBounds) {
    if let Some(proof) = artifacts(cache) {
        let snapshot = format!("{proof} {} {}\n", bounds.pack, bounds.index);
        let _ = build_core::fsx::write_if_changed(&receipt(cache, key, bounds.revision), snapshot.as_bytes());
    }
    if let (Some(done), Some([programs, pipelines])) = (completion(cache), lengths(cache)) {
        let snapshot = format!("{} {} {} {programs} {pipelines}\n", done.hex(), bounds.pack, bounds.index);
        let _ = build_core::fsx::write_if_changed(&grown_receipt(cache, key, bounds.revision), snapshot.as_bytes());
    }
}

/// Serialize preparation and receipt publication across different instances. The early
/// worker yields to an existing preparer and retries through the ordinary post-build step.
pub(super) fn lock(cache: &Path, wait: bool) -> std::io::Result<fs::File> {
    let file = preparation_lease(cache, wait)?;
    fs::create_dir_all(cache)?;
    Ok(file)
}

// Eviction removes the driver directory. Its lock must survive that removal so a
// waiting preparer and the next preparer always acquire the same filesystem lock.
pub(crate) fn preparation_lock_path(cache: &Path) -> PathBuf {
    cache.with_added_extension("preparation.lock")
}

pub(crate) fn preparation_lease(cache: &Path, wait: bool) -> std::io::Result<fs::File> {
    if let Some(parent) = cache.parent() {
        fs::create_dir_all(parent)?;
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(preparation_lock_path(cache))?;
    if wait {
        file.lock()?;
    } else {
        file.try_lock()?;
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_regrown_compacted_store_needs_its_own_receipt() {
        let cache = crate::scratch("shader-receipt-revision");
        fs::create_dir_all(&cache).unwrap();
        fs::write(cache.join("longshot_prepared.bin"), [0; 48]).unwrap();
        fs::write(cache.join("longshot_programs.bin"), b"programs").unwrap();
        fs::write(cache.join("longshot_vk_pipelines.bin"), b"pipelines").unwrap();
        let original = StoreBounds { pack: 100, index: 100, revision: 0 };
        let regrown = StoreBounds { pack: 200, index: 200, revision: 1 };
        publish(&cache, "key", &original);
        assert!(matches(&cache, "key", &original));
        assert!(!matches(&cache, "key", &regrown));
        publish(&cache, "key", &regrown);
        assert!(matches(&cache, "key", &regrown));
        assert!(matches(&cache, "key", &original));
        fs::remove_dir_all(cache).unwrap();
    }
}
