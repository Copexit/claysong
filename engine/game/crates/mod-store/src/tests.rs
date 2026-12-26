use std::time::{Duration, SystemTime};

use super::*;
use crate::testing::Scratch;

const DAY: Duration = Duration::from_secs(86_400);

/// The tests' start: now, once (the collection compares blobs' real write times with the clock it is given).
fn t0() -> SystemTime {
    static T0: std::sync::OnceLock<SystemTime> = std::sync::OnceLock::new();
    *T0.get_or_init(SystemTime::now)
}

fn meta(id: &str, version: &str) -> Meta {
    Meta {
        id: id.into(),
        version: version.into(),
        source: Source { url: "https://example.invalid/repo".into(), kind: Some("repo".into()), ..Source::default() },
        expected: None,
    }
}

fn bytes(files: &[(&str, &str)]) -> Vec<Input> {
    files.iter().map(|(p, d)| Input { path: (*p).into(), data: Data::Bytes(d.as_bytes().to_vec()) }).collect()
}

fn hash_of(files: &[(&str, &str)]) -> String {
    mods_stamp::tree_hash(files.iter().map(|(p, d)| (*p, d.as_bytes())))
}

#[test]
fn put_then_read_through_the_record() {
    let s = Scratch::new("roundtrip");
    let store = Store::in_cache(s.path());
    let files = [("mod.toml", "{\"id\":\"a.b\"}"), ("src/main.ts", "export {}\n")];
    let r = store.put(&meta("a.b", "1.0.0"), bytes(&files), t0()).unwrap();
    assert_eq!(r.hash, hash_of(&files), "the content hash is the trust hash");
    assert_eq!(r.installed_at, unix_secs(t0()));
    assert!(s.path().join("mods/versions/a.b/1.0.0.json").is_file());
    assert_eq!(store.record("a.b", "1.0.0").unwrap().unwrap(), r);

    let m = store.open("a.b", "1.0.0").unwrap();
    assert_eq!(m.hash(), r.hash);
    assert_eq!(m.files().iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["mod.toml", "src/main.ts"]);
    assert_eq!(m.read("src/main.ts", 100).unwrap(), b"export {}\n");
    assert!(m.read("src/main.ts", 3).is_err(), "the size cap");
    let blob = m.disk_path("mod.toml").unwrap();
    assert!(blob.starts_with(s.path().join("mods/blobs")));
    assert_eq!(std::fs::read(blob).unwrap(), files[0].1.as_bytes());
    assert_eq!(m.read_verified("mod.toml", 100).unwrap(), files[0].1.as_bytes());
    assert!(m.verify().is_empty());
    for bad in ["../x", "/etc/passwd", "src\\main.ts", "src/./main.ts", "C:/x", "nope.ts"] {
        assert!(m.read(bad, 100).is_err(), "{bad}");
        assert!(m.disk_path(bad).is_err(), "{bad}");
    }
    assert!(matches!(store.check_pin("a.b", "1.0.0", &r.hash).unwrap(), PinState::Ready(_)));
}

#[test]
fn files_are_stored_once_across_versions_and_mods() {
    let s = Scratch::new("dedup");
    let store = Store::in_cache(s.path());
    store.put(&meta("a.b", "1.0.0"), bytes(&[("mod.toml", "same"), ("a.txt", "one")]), t0()).unwrap();
    store.put(&meta("a.b", "1.1.0"), bytes(&[("mod.toml", "same"), ("a.txt", "two")]), t0()).unwrap();
    store.put(&meta("c.d", "1.0.0"), bytes(&[("mod.toml", "same")]), t0()).unwrap();
    assert_eq!(store.blobs().list().unwrap().len(), 3, "same, one, two");
    assert_eq!(store.versions("a.b").unwrap().len(), 2);
    assert_eq!(store.records().unwrap().len(), 3);
}

#[test]
fn a_file_on_the_disk_is_put_as_read() {
    let s = Scratch::new("from-file");
    let src = s.write("checkout/mod.toml", "api = \"0.1\"\n");
    let store = Store::in_cache(&s.path().join("cache"));
    let r = store.put(&meta("a.b", "1"), vec![Input { path: "mod.toml".into(), data: Data::File(src) }], t0()).unwrap();
    assert_eq!(r.hash, hash_of(&[("mod.toml", "api = \"0.1\"\n")]));
}

#[test]
fn another_content_hash_records_nothing() {
    let s = Scratch::new("mismatch");
    let store = Store::in_cache(s.path());
    let mut m = meta("a.b", "1.0.0");
    m.expected = Some(hash_of(&[("mod.toml", "other")]));
    let e = store.put(&m, bytes(&[("mod.toml", "api = \"0.1\"\n")]), t0()).unwrap_err();
    assert!(matches!(e, Error::HashMismatch { .. }));
    assert_eq!(e.code(), "hash_mismatch");
    assert!(store.record("a.b", "1.0.0").unwrap().is_none());
    m.expected = Some(hash_of(&[("mod.toml", "api = \"0.1\"\n")]));
    assert!(store.put(&m, bytes(&[("mod.toml", "api = \"0.1\"\n")]), t0()).is_ok());
}

#[test]
fn bad_paths_and_duplicates_are_refused() {
    let s = Scratch::new("paths");
    let store = Store::in_cache(s.path());
    for bad in ["../x", "/x", "a\\b", "a//b", "con.txt", "a/.", "x:y"] {
        assert!(store.put(&meta("a.b", "1"), bytes(&[(bad, "x")]), t0()).is_err(), "{bad}");
    }
    let dup = store.put(&meta("a.b", "1"), bytes(&[("A.txt", "x"), ("a.txt", "y")]), t0());
    assert!(matches!(dup, Err(Error::Duplicate(_))));
    assert!(store.put(&meta("", "1"), bytes(&[("a", "x")]), t0()).is_err());
    assert!(store.put(&meta("a.b", "1"), Vec::new(), t0()).is_err());
}

#[test]
fn ids_and_versions_are_safe_names() {
    assert_eq!(safe_name("owner.name").unwrap(), "owner.name");
    assert_eq!(safe_name("local/My Mod").unwrap(), "local%2f%4dy%20%4dod");
    assert_eq!(safe_name("..").unwrap(), "%2e%2e");
    assert_eq!(safe_name("1.0.0+build").unwrap(), "1.0.0%2bbuild");
    assert!(safe_name("a\nb").is_err());
    assert!(safe_name(&"x".repeat(200)).unwrap().starts_with('~'));
    let s = Scratch::new("names");
    let store = Store::in_cache(s.path());
    store.put(&meta("local/x", "1"), bytes(&[("a", "x")]), t0()).unwrap();
    assert_eq!(store.versions("local/x").unwrap()[0].id, "local/x");
    assert!(s.path().join("mods/versions/local%2fx/1.json").is_file());
}

#[test]
fn a_pin_says_what_is_missing() {
    let s = Scratch::new("pin");
    let store = Store::in_cache(s.path());
    let r = store.put(&meta("a.b", "1"), bytes(&[("a", "x"), ("b", "y")]), t0()).unwrap();
    assert_eq!(store.check_pin("a.b", "2", &r.hash).unwrap(), PinState::NoRecord);
    assert!(matches!(store.check_pin("a.b", "1", &"0".repeat(64)).unwrap(), PinState::OtherHash(_)));
    store.blobs().remove(&r.files[1].blob).unwrap();
    match store.check_pin("a.b", "1", &r.hash).unwrap() {
        PinState::MissingBlobs { missing, .. } => assert_eq!(missing[0].path, "b"),
        other => panic!("{other:?}"),
    }
    assert_eq!(store.open("a.b", "1").unwrap().verify(), ["b"]);
}

#[test]
fn touch_keep_and_remove() {
    let s = Scratch::new("touch");
    let store = Store::in_cache(s.path());
    store.put(&meta("a.b", "1"), bytes(&[("a", "x")]), t0()).unwrap();
    assert_eq!(store.touch("a.b", "1", t0() + DAY).unwrap().last_used, unix_secs(t0() + DAY));
    assert!(store.set_keep("a.b", "1", true).unwrap().keep);
    assert!(store.remove("a.b", "1").unwrap());
    assert!(!store.remove("a.b", "1").unwrap());
    assert!(matches!(store.touch("a.b", "1", t0()), Err(Error::NotFound(_))));
}

#[test]
fn a_folder_is_read_in_place() {
    let s = Scratch::new("folder");
    s.write("m/mod.toml", "api = \"0.1\"\n");
    s.write("m/src/main.ts", "x");
    s.write("m/node_modules/p/index.js", "y");
    let m = FolderFiles::open(&s.path().join("m")).unwrap();
    assert_eq!(m.files().len(), 3);
    let m = FolderFiles::open_with(&s.path().join("m"), |p| !p.starts_with("node_modules")).unwrap();
    assert_eq!(m.hash(), hash_of(&[("mod.toml", "api = \"0.1\"\n"), ("src/main.ts", "x")]));
    assert_eq!(m.read("src/main.ts", 10).unwrap(), b"x");
    assert_eq!(m.disk_path("mod.toml").unwrap(), s.path().join("m/mod.toml"));
    for bad in ["../m/mod.toml", "/mod.toml", "src/../mod.toml", "node_modules/p/index.js", "src\\main.ts"] {
        assert!(m.read(bad, 10).is_err(), "{bad}");
    }
    #[cfg(unix)]
    {
        s.write("outside.txt", "secret");
        std::os::unix::fs::symlink(s.path().join("outside.txt"), s.path().join("m/symlink.txt")).unwrap();
        assert!(FolderFiles::open(&s.path().join("m")).is_err(), "a symlink refuses the folder");
    }
}

#[test]
fn gc_keeps_pins_the_previous_version_for_a_while_and_kept_versions() {
    let s = Scratch::new("gc");
    let store = Store::in_cache(s.path());
    // (a.b: 1 then 2, the profile moved to 2; c.d nobody uses for long; e.f kept by the player)
    let v1 = store.put(&meta("a.b", "1"), bytes(&[("mod.toml", "1"), ("shared", "s")]), t0()).unwrap();
    store.put(&meta("a.b", "2"), bytes(&[("mod.toml", "2"), ("shared", "s")]), t0() + DAY).unwrap();
    let old = store.put(&meta("a.b", "0"), bytes(&[("mod.toml", "0")]), t0() - DAY).unwrap();
    store.put(&meta("c.d", "1"), bytes(&[("only-c", "c")]), t0() - 30 * DAY).unwrap();
    store.put(&meta("e.f", "1"), bytes(&[("only-e", "e")]), t0() - 30 * DAY).unwrap();
    store.set_keep("e.f", "1", true).unwrap();
    let pins = [Ref { id: "a.b".into(), version: Some("2".into()), hash: None }];

    // a day later: a.b 1 (used last of the loose ones) is in its grace; a.b 0 and c.d go
    let now = t0() + 2 * DAY;
    let dry = store.gc(&pins, now, true).unwrap();
    let names = |v: &[Removed]| v.iter().map(|r| format!("{} {}", r.id, r.version)).collect::<Vec<_>>();
    assert_eq!(names(&dry.removed), ["a.b 0", "c.d 1"]);
    assert_eq!(names(&dry.in_grace), ["a.b 1"]);
    assert_eq!(dry.blobs.len(), 2, "mod.toml 0 and only-c");
    assert_eq!(dry.freed, 2);
    assert!(store.record("a.b", "0").unwrap().is_some(), "a dry run changes nothing");
    assert_eq!(store.blobs().list().unwrap().len(), 6);

    let done = store.gc(&pins, now, false).unwrap();
    assert_eq!(done, dry);
    assert!(store.record("a.b", "0").unwrap().is_none());
    assert!(store.record("c.d", "1").unwrap().is_none());
    assert!(store.record("e.f", "1").unwrap().is_some());
    assert!(!store.blobs().has(&old.files[0].blob));
    assert_eq!(store.record("a.b", "2").unwrap().unwrap().last_used, unix_secs(now), "a pin is a use");

    // fifteen days after a.b 1's last use it goes, but not the blob a.b 2 shares
    let later = t0() + 16 * DAY;
    let r = store.gc(&pins, later, false).unwrap();
    assert_eq!(names(&r.removed), ["a.b 1"]);
    assert!(store.blobs().has(&v1.files.iter().find(|f| f.path == "shared").unwrap().blob));
    assert!(!store.blobs().has(&v1.files.iter().find(|f| f.path == "mod.toml").unwrap().blob));

    // a pin by content hash keeps a version too
    let by_hash =
        [Ref { id: "a.b".into(), version: None, hash: Some(store.record("a.b", "2").unwrap().unwrap().hash) }];
    assert!(store.gc(&by_hash, later + 30 * DAY, false).unwrap().removed.is_empty());
}

#[test]
fn gc_leaves_fresh_blobs_and_removes_damaged_records() {
    let s = Scratch::new("gc-fresh");
    let store = Store::in_cache(s.path());
    store.blobs().put(b"an install's blob, its record not written yet").unwrap();
    s.write("mods/versions/x/1.json", "not json");
    let r = store.gc(&[], SystemTime::now(), false).unwrap();
    assert!(r.blobs.is_empty());
    assert_eq!(r.damaged, 1);
    assert_eq!(store.blobs().list().unwrap().len(), 1);
}

#[test]
fn a_package_is_read_from_the_package_and_put_whole() {
    let s = Scratch::new("package");
    let files: [(&str, &[u8]); 2] = [("mod.toml", b"api = \"0.1\"\n"), ("src/main.ts", b"export {}\n")];
    let lsmod = s.write("profile/mods/a.b_1.0.0.lsmod", crate::testing::zip_stored(&files));
    let m = PackageFiles::open(&lsmod, Some(s.path().join("unpack"))).unwrap();
    assert_eq!(m.hash(), mods_stamp::tree_hash(files));
    assert_eq!(m.read("src/main.ts", 100).unwrap(), b"export {}\n");
    assert!(m.read("../mod.toml", 100).is_err());
    let on_disk = m.disk_path("src/main.ts").unwrap();
    assert_eq!(std::fs::read(on_disk).unwrap(), b"export {}\n");
    assert!(PackageFiles::open(&lsmod, None).unwrap().disk_path("mod.toml").is_err(), "no folder to unpack into");

    let store = Store::in_cache(&s.path().join("cache"));
    let archive = content::archive::Archive::open(&lsmod, None).unwrap();
    let r = store.put_package(&meta("a.b", "1.0.0"), &archive, t0()).unwrap();
    assert_eq!(r.hash, m.hash(), "the same hash from the package and from the store");
}
