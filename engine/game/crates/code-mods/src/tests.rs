use super::*;

fn scratch(name: &str) -> PathBuf {
    let base = std::env::var_os("CARGO_TARGET_TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../target/tmp"));
    let d = base.join(format!("code-mods-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn put(d: &Path, rel: &str, bytes: &[u8]) {
    let p = d.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, bytes).unwrap();
}

#[test]
fn the_walk_finds_folders_packages_and_switched_off_names() {
    let d = scratch("walk");
    put(&d, "a/b/mod.toml", b"id = \"a/b\"\n");
    put(&d, "a/b/deeper/mod.toml", b"id = \"x/y\"\n");
    put(&d, "emu/romfs/x", b"x");
    put(&d, "exefs_patches/set/1.ips", b"P");
    put(&d, "p.lsmod", b"zip");
    put(&d, "notes.txt", b"x");
    put(&d, "-off/mod.toml", b"id = \"o/f\"\n");
    put(&d, ".hidden/mod.toml", b"id = \"h/h\"\n");
    let got: Vec<(String, What)> = walk(&Fs, &d, "", 0).into_iter().map(|s| (s.rel, s.what)).collect();
    let rels: Vec<&str> = got.iter().map(|(r, _)| r.as_str()).collect();
    assert_eq!(rels, ["-off", "a/b", "emu", "exefs_patches/set", "p.lsmod"], "{got:?}");
    assert_eq!(got[0].1, What::Off);
    assert!(matches!(got[1].1, What::Folder { manifest: true, .. }));
    assert!(matches!(got[2].1, What::Folder { manifest: false, romfs: true, .. }));
    assert!(matches!(got[3].1, What::Folder { patch_set: true, .. }));
    assert_eq!(got[4].1, What::Package);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_folders_and_a_pins_exefs_is_code_a_packages_is_not() {
    let d = scratch("code");
    put(&d, "m/sites.toml", b"format = 1\n");
    put(&d, "m/exefs/A.ips", b"PATCH");
    put(&d, "m/exefs/subsdk9", b"MOD");
    put(&d, "m/exefs/other.bin", b"no");
    let folder = code_files(&InTree { tree: &Fs, dir: &d.join("m") }, true);
    let names: Vec<&str> = folder.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["exefs/A.ips", "exefs/subsdk9", "sites.toml"]);
    assert!(exefs_read(Place::Folder) && exefs_read(Place::Pin) && !exefs_read(Place::Package));
    let zip =
        testkit::zip_stored(&[("mod.toml", b"id = \"a/p\"\n"), ("sites.toml", b"format = 1\n"), ("exefs/A.ips", b"P")]);
    put(&d, "p.lsmod", &zip);
    let p = mod_store::PackageFiles::open(&d.join("p.lsmod"), None).unwrap();
    let packed = code_files(&InFiles(&p), false);
    assert_eq!(packed, [(SITES.to_owned(), b"format = 1\n".to_vec())]);
    assert_eq!(code_hash(&packed), code_hash(&code_files(&InTree { tree: &Fs, dir: &d.join("m") }, false)));
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn find_reads_a_profiles_folders_packages_and_store_pins() {
    let d = scratch("find");
    let profile = d.join("profile");
    put(&profile, "mods/f/mod.toml", b"id = \"a/folder\"\npermissions = [\"hooks.unsafe\"]\n");
    put(&profile, "mods/f/sites.toml", b"format = 1\n# folder\n");
    let zip = testkit::zip_stored(&[("mod.toml", b"id = \"a/packed\"\n"), ("sites.toml", b"format = 1\n# packed\n")]);
    put(&profile, "mods/packed.lsmod", &zip);
    // (a package and a folder of one id: the folder wins whatever the order)
    let dup = testkit::zip_stored(&[("mod.toml", b"id = \"a/folder\"\n"), ("sites.toml", b"x")]);
    put(&profile, "mods/aaa.lsmod", &dup);
    let store_dir = d.join("store");
    let store = mod_store::Store::at(&store_dir);
    let meta = mod_store::Meta {
        id: "a/stored".into(),
        version: "1.0.0".into(),
        source: mod_store::Source::default(),
        expected: None,
    };
    let input = |p: &str, b: &[u8]| mod_store::Input { path: p.into(), data: mod_store::Data::Bytes(b.to_vec()) };
    let rec = store
        .put(
            &meta,
            vec![input("mod.toml", b"id = \"a/stored\"\n"), input("sites.toml", b"format = 1\n# stored\n")],
            std::time::SystemTime::UNIX_EPOCH,
        )
        .unwrap();
    put(
        &profile,
        "profile.json",
        format!(r#"{{"v":1,"mods":[{{"id":"a/stored","version":"1.0.0","hash":"{}","on":true}}]}}"#, rec.hash)
            .as_bytes(),
    );
    let found = find(&profile, Some(&store_dir));
    let got: Vec<(&str, Place, Vec<String>)> = found.iter().map(|m| (m.id.as_str(), m.place, m.names())).collect();
    assert_eq!(
        got,
        [
            ("a/folder", Place::Folder, vec![SITES.to_owned()]),
            ("a/packed", Place::Package, vec![SITES.to_owned()]),
            ("a/stored", Place::Pin, vec![SITES.to_owned()]),
        ]
    );
    assert_eq!(found[2].path, pin_dir(&store_dir, "a/stored", "1.0.0", &rec.hash));
    assert!(find(&profile, None).iter().all(|m| m.place != Place::Pin), "no store: no pins");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_pins_folder_names_its_pin() {
    let s = Path::new("/s");
    let p = pin_dir(s, "a/b", "1.0", "ABC").join("x/y");
    assert!(is_pin(s, &p));
    let (pin, rest) = pin_of(s, &p).unwrap();
    assert_eq!(pin, ("a/b".into(), "1.0".into(), "abc".into()));
    assert_eq!(rest, ["x", "y"]);
    assert_eq!(pin_wanted(false, Some("1"), Some("h")), Some(("1".into(), "h".into())));
    assert_eq!(pin_wanted(true, Some("1"), Some("h")), None);
    assert_eq!(pin_wanted(false, Some(""), Some("h")), None);
}
