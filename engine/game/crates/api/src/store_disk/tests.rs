use std::sync::OnceLock;

use game_sites::MainThread;
use mod_store::{Data, Input, Meta, Source};

use super::*;
use crate::disk::MemDisk;
use crate::loader::{Loader, LoaderConfig, NoPackages, RowKind};
use crate::manifest::Version;
use crate::services::Services;
use crate::system::SystemTable;

/// A scratch folder on the disk (the store is a real one), under the target folder, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../target/tmp")
            .join(format!("api-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch folder");
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const MANIFEST: &str = "id = \"owner/pinned\"\nname = \"Pinned\"\nversion = \"1.2.0\"\napi = \"0.3\"\n\
                        runtime = \"js\"\nentry = \"main.js\"\npermissions = []\n";

/// A store with `owner/pinned` 1.2.0 in it (a manifest, a script, a RomFS file): its content hash.
fn put(store: &Path) -> String {
    let files: [(&str, &[u8]); 3] =
        [("mod.toml", MANIFEST.as_bytes()), ("main.js", b"// pinned\n"), ("romfs/a/b.bin", b"RomFS bytes")];
    let meta = Meta {
        id: "owner/pinned".into(),
        version: "1.2.0".into(),
        source: Source { url: "https://example.invalid/claysong-repo.json".into(), ..Source::default() },
        expected: None,
    };
    let inputs = files.iter().map(|(p, d)| Input { path: (*p).into(), data: Data::Bytes(d.to_vec()) }).collect();
    Store::at(store).put(&meta, inputs, std::time::SystemTime::now()).expect("put").hash
}

#[test]
fn a_pin_is_read_through_its_record_and_nothing_else_of_the_store() {
    let s = Scratch::new("disk");
    let store = s.0.join("mods");
    let hash = put(&store);
    let mem = Arc::new(MemDisk::new());
    mem.put("/g/other.txt", "the disk's");
    let disk = StoreDisk::new(Arc::clone(&mem) as Arc<dyn Disk>, &store);
    let dir = pin_dir(&store, "owner/pinned", "1.2.0", &hash);

    assert_eq!(disk.kind(&dir), Some(EntryKind::Dir));
    assert_eq!(disk.kind(&dir.join("romfs/a")), Some(EntryKind::Dir));
    assert_eq!(disk.kind(&dir.join("main.js")), Some(EntryKind::File));
    assert_eq!(disk.kind(&dir.join("nope.js")), None);
    let mut names: Vec<_> = disk.list(&dir).unwrap().into_iter().map(|e| (e.name.unwrap(), e.kind)).collect();
    names.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        names,
        [
            ("main.js".to_owned(), EntryKind::File),
            ("mod.toml".to_owned(), EntryKind::File),
            ("romfs".to_owned(), EntryKind::Dir)
        ]
    );
    assert_eq!(disk.read_inside(&dir, "main.js", 100).unwrap(), b"// pinned\n");
    assert_eq!(disk.read(&dir.join("romfs/a/b.bin"), 100).unwrap(), b"RomFS bytes");
    assert_eq!(disk.read(&dir.join("main.js"), 3), Err(DiskError::TooLarge(3)), "the reader's cap");
    assert!(disk.read_inside(&dir, "../mod.toml", 100).is_err(), "nothing outside the mod");
    assert_eq!(disk.read(&dir.join("romfs"), 100), Err(DiskError::NotAFile));
    assert_eq!(disk.meta(&dir.join("main.js")).map(|m| m.0), Some(10));

    // (a RomFS layer serves the blob itself)
    let blob = disk.host_path(&dir.join("romfs/a/b.bin"));
    assert!(blob.starts_with(store.join("blobs")), "{}", blob.display());
    assert_eq!(std::fs::read(&blob).unwrap(), b"RomFS bytes");

    // (another hash, another version: no folder)
    assert_eq!(disk.kind(&pin_dir(&store, "owner/pinned", "1.2.0", &"0".repeat(64))), None);
    assert_eq!(disk.kind(&pin_dir(&store, "owner/pinned", "9.9.9", &hash)), None);
    // (the store is only read; the rest is the disk's)
    assert!(!disk.write_atomic(&dir.join("main.js"), b"x"));
    assert!(!disk.remove_file(&dir.join("main.js")));
    assert_eq!(disk.read(Path::new("/g/other.txt"), 100).unwrap(), b"the disk's");
    assert!(disk.write_atomic(Path::new("/g/new.txt"), b"y"));
}

static STORE: OnceLock<String> = OnceLock::new();

fn store_switch(name: &str) -> Option<String> {
    (name == SWITCH).then(|| STORE.get().cloned()).flatten()
}

/// A launcher profile with a mod from a source (`{"id", "version", "hash"}`, in the store) and a manual one (in its
/// `mods/`, by path): the loader finds both, the source's through its record, and serves its RomFS from the blob.
#[test]
fn the_loader_reads_a_pinned_mod_from_the_store_and_a_manual_one_by_path() {
    let s = Scratch::new("loader");
    let store = s.0.join("mods");
    let hash = put(&store);
    STORE.set(store.to_string_lossy().into_owned()).expect("once");
    let mem = Arc::new(MemDisk::new());
    mem.put(
        "/p/mods/owner/manual/mod.toml",
        "id = \"owner/manual\"\nname = \"Manual\"\nversion = \"0.1.0\"\napi = \"0.3\"\nruntime = \"js\"\n\
         entry = \"main.js\"\npermissions = []\n",
    );
    mem.put("/p/mods/owner/manual/main.js", "");
    mem.put(
        "/p/profile.json",
        format!(
            "{{\"v\": 1, \"mods\": [{{\"id\": \"owner/pinned\", \"version\": \"1.2.0\", \"hash\": \"{hash}\", \"on\": true}}, \
             {{\"id\": \"owner/manual\", \"path\": \"mods/owner/manual\", \"on\": true}}, \
             {{\"id\": \"owner/gone\", \"version\": \"1.0.0\", \"hash\": \"{hash}\", \"on\": true}}]}}"
        ),
    );
    let disk: Arc<dyn Disk> = Arc::new(StoreDisk::new(Arc::clone(&mem) as Arc<dyn Disk>, &store));
    let cfg = LoaderConfig {
        disk: Arc::clone(&disk),
        packages: Arc::new(NoPackages),
        game_dir: "/g".into(),
        profile: Some("/p".into()),
        dev_mods: Vec::new(),
        cache_dir: "/g/modcache".into(),
        claysong: Some(Version::new(0, 9, 0)),
        api: (0, 3),
        game_build: None,
        features: Vec::new(),
        system_table: SystemTable::default(),
        native: &[],
        safe_start: false,
        switch: store_switch,
        confined: || true,
        held_why: String::new,
        sandboxed: || false,
        trust_request: None,
        systems_off: Vec::new(),
    };
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk));
    let mut l = Loader::new(cfg);
    l.start(&main, &mut services);
    let rows: Vec<(&str, &Path)> = l.rows().iter().map(|r| (r.id.as_str(), r.path.as_path())).collect();
    let pinned = pin_dir(&store, "owner/pinned", "1.2.0", &hash);
    assert!(rows.contains(&("owner/pinned", pinned.as_path())), "{rows:?}");
    assert!(rows.contains(&("owner/manual", Path::new("/p/mods/owner/manual"))), "{rows:?}");
    assert!(!rows.iter().any(|r| r.0 == "owner/gone"), "a pin the store lacks is left out: {rows:?}");
    let row = l.rows().iter().find(|r| r.id == "owner/pinned").unwrap();
    assert_eq!(row.kind, RowKind::Manifest { package: false });
    assert!(row.enabled, "its switch is the profile's");
    assert_eq!(row.version.as_deref(), Some("1.2.0"));
}
