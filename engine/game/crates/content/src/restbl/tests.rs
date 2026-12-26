//! The size table read, changed and written; and the fit over a made-up game and mods.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::*;
use crate::layers::Layers;

/// A decoded RESTBL of hashed entries (sorted here) and named ones, with a name field of `name_len` bytes.
pub(crate) fn table(hashed: &[(&str, u32)], named: &[(&str, u32)], name_len: u32) -> Vec<u8> {
    let mut h: Vec<(u32, u32)> = hashed.iter().map(|&(k, s)| (crc32(k), s)).collect();
    h.sort_unstable();
    let mut out = b"RESTBL".to_vec();
    for v in [1, name_len, h.len() as u32, named.len() as u32] {
        out.extend_from_slice(&u32::to_le_bytes(v));
    }
    for (hash, size) in h {
        out.extend_from_slice(&hash.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
    }
    for &(k, size) in named {
        let mut field = k.as_bytes().to_vec();
        field.resize(name_len as usize, 0);
        out.extend_from_slice(&field);
        out.extend_from_slice(&size.to_le_bytes());
    }
    out
}

/// The game's RomFS, the mods' files and the cache, in memory. A `.zs` file is kept decoded: its bytes are what it
/// decodes to.
#[derive(Default)]
pub(crate) struct FakeSizes {
    /// The game's table's path.
    pub table: Option<String>,
    /// The game's files by their RomFS spelling.
    pub game: HashMap<String, Vec<u8>>,
    /// The mods' files.
    pub host: HashMap<PathBuf, Vec<u8>>,
    /// The prompts' font entry, or none (the entry as it is).
    pub font: Option<u32>,
    /// What was written.
    pub written: RefCell<Vec<(PathBuf, Vec<u8>)>>,
}

impl SizeHost for FakeSizes {
    fn game_table(&self) -> Option<String> {
        self.table.clone()
    }
    fn game_zs(&self, rel: &str) -> Option<Vec<u8>> {
        self.game.get(rel).cloned()
    }
    fn game_file(&self, rel: &str) -> Option<(String, u64)> {
        self.game.iter().find(|(k, _)| k.eq_ignore_ascii_case(rel)).map(|(k, v)| (k.clone(), v.len() as u64))
    }
    fn game_zs_size(&self, rel: &str) -> u64 {
        self.game.get(rel).map_or(0, |v| v.len() as u64)
    }
    fn host_zs(&self, path: &Path) -> Option<Vec<u8>> {
        self.host.get(path).cloned()
    }
    fn host_zs_size(&self, path: &Path) -> u64 {
        self.host.get(path).map_or(0, |v| v.len() as u64)
    }
    fn host_size(&self, path: &Path) -> Option<u64> {
        self.host.get(path).map(|v| v.len() as u64)
    }
    fn prompts_font_entry(&self, entry: u32) -> u32 {
        self.font.unwrap_or(entry)
    }
    fn write_zs(&self, path: &Path, data: &[u8]) -> bool {
        self.written.borrow_mut().push((path.to_owned(), data.to_vec()));
        true
    }
}

pub(crate) const GAME_TABLE: &str = "System/Resource/ResourceSizeTable.Product.111.Nin_Ounce_NVN2.rsizetable.zs";

#[test]
fn the_crc_is_ieee() {
    assert_eq!(crc32("123456789"), 0xCBF4_3926);
}

#[test]
fn keys_drop_zs_and_mc() {
    assert_eq!(key("UI/A.bntx.zs"), "UI/A.bntx");
    assert_eq!(key("Shader/B.bfsha.mc"), "Shader/B.bfsha");
    assert_eq!(key("Sound/C.bars"), "Sound/C.bars");
    assert!(is_size_table("system/resource/resourcesizetable.product.111.rsizetable.zs"));
    assert!(!is_size_table("system/resource/other.rsizetable.zs"));
}

#[test]
fn reads_and_writes_a_table_as_it_was() {
    let bytes = table(&[("A/b.bfres", 10), ("C/d.byml", 20)], &[("E/f.bars", 30)], 160);
    let t = Restbl::parse(&bytes).unwrap();
    assert_eq!(t.len(), 3);
    assert_eq!(t.get("A/b.bfres"), Some(10));
    assert_eq!(t.get("E/f.bars"), Some(30), "a named entry");
    assert_eq!(t.get("X/y"), None);
    assert_eq!(t.to_bytes(), bytes);
}

#[test]
fn refuses_what_is_not_a_table() {
    assert_eq!(Restbl::parse(b"RESTB"), Err(RestblError::NotATable));
    assert_eq!(Restbl::parse(&[0u8; 30]), Err(RestblError::NotATable));
    let mut bad = table(&[("A", 1)], &[], 160);
    bad.push(0);
    assert_eq!(Restbl::parse(&bad), Err(RestblError::BadLength));
    let zero = table(&[], &[], 0);
    assert_eq!(Restbl::parse(&zero), Err(RestblError::BadNameLength(0)));
    assert_eq!(RestblError::BadLength.code(), "restbl.bad_length");
}

#[test]
fn raises_never_lowers_and_keeps_the_hashes_sorted() {
    let mut t = Restbl::parse(&table(&[("A", 100)], &[("N", 5)], 160)).unwrap();
    assert!(!t.raise("A", 50), "never lowered");
    assert!(t.raise("A", 200));
    assert!(t.raise("N", 6), "the named entry");
    for k in ["Z", "B", "M"] {
        assert!(t.raise(k, 1), "{k} added");
    }
    assert_eq!((t.get("A"), t.get("N"), t.get("Z")), (Some(200), Some(6), Some(1)));
    let back = Restbl::parse(&t.to_bytes()).unwrap();
    assert!(back.hashed.windows(2).all(|w| w[0].0 < w[1].0), "sorted by hash");
    assert_eq!(back.named.len(), 1, "the named entry stays named");
}

#[test]
fn merges_only_what_a_mod_raises_over_the_game() {
    let base = Restbl::parse(&table(&[("A", 100), ("B", 100)], &[("N", 10)], 160)).unwrap();
    let mut out = base.clone();
    out.raise("B", 300); // (another mod's raise, already in)
    let shipped = Restbl::parse(&table(&[("A", 150), ("B", 200), ("C", 50)], &[("N", 20), ("M", 7)], 160)).unwrap();
    // (A raised, B's 200 under the 300 already there, C added; N raised, M added)
    assert_eq!(out.merge(&base, &shipped, &mut 0), 4);
    assert_eq!((out.get("A"), out.get("B"), out.get("C")), (Some(150), Some(300), Some(50)));
    assert_eq!((out.get("N"), out.get("M")), (Some(20), Some(7)));
    // (a table of another name length gives its hashed entries alone)
    let other = Restbl::parse(&table(&[("D", 9)], &[("O", 9)], 64)).unwrap();
    assert_eq!(out.merge(&base, &other, &mut 0), 1);
    assert_eq!(out.get("O"), None);
}

#[test]
fn a_mods_entry_is_held_to_the_bound() {
    let base = Restbl::parse(&table(&[("A", 100)], &[("N", 10)], 160)).unwrap();
    let mut out = base.clone();
    let shipped = Restbl::parse(&table(&[("A", 0xFFFF_FFF0)], &[("N", 0xFFFF_FFF0)], 160)).unwrap();
    let mut clamped = 0;
    assert_eq!(out.merge(&base, &shipped, &mut clamped), 2);
    assert_eq!((out.get("A"), out.get("N"), clamped), (Some(MOD_ENTRY_MAX), Some(MOD_ENTRY_MAX), 2));
}

#[test]
fn estimates_and_growth() {
    // (bfres: 10.7 times its size and 8 KiB, rounded up to 4 KiB)
    assert_eq!(estimate("Model/A.bfres", 100), 12288);
    assert_eq!(estimate("Sound/A.bwav", 100), 0, "streamed: never listed");
    assert_eq!(estimate("x.unknown", 0), 8192, "1.5 times nothing, and 8 KiB");
    assert_eq!(estimate("x.child.bake_ao.extm", 4096), 12288, "the last extension");
    assert_eq!(estimate("Model/A.bfres", u64::MAX), ENTRY_MAX);
    // (in proportion, at least the growth itself, rounded up to 32)
    assert_eq!(grow("A.bfres", 3000, 1000, 2000), 6016);
    assert_eq!(grow("A.bfres", 1000, 1000, 1100), 1120, "the growth: 1000 + 100");
    // (a BYML file: at least 8 bytes a byte grown and 4 KiB on top)
    assert_eq!(grow("A.bgyml", 1000, 1000, 1100), 5920, "1000 + 8 * 100 + 4096");
    assert_eq!(grow("A.byml", 1000, 1000, 1100), 5920);
    assert_eq!(grow("A.bgyml", 100_000, 1000, 2000), 200_000, "in proportion, when that is more");
    assert_eq!(grow("A.bfres", 3000, 1000, 900), 3000, "never lowered");
    assert_eq!(grow("A.bfres", 100, 0, 100), 12288, "no size known: the estimate");
}

/// A layers table of mods' files: (rel, host, layer, bytes) each, the host files given to the fake.
fn layered(host: &mut FakeSizes, files: &[(&str, &str, usize, Vec<u8>)]) -> crate::layers::Table {
    let layers = Box::new(Layers::new());
    let mut b = layers.builder();
    for (rel, path, layer, bytes) in files {
        host.host.insert(PathBuf::from(path), bytes.clone());
        b.add(&crate::layers::key(rel), Path::new(path), rel, bytes.len() as u64, 0, false, *layer);
    }
    b.table().clone()
}

fn game(host: &mut FakeSizes, entries: &[(&str, u32)]) {
    host.table = Some(GAME_TABLE.to_owned());
    host.game.insert(GAME_TABLE.to_owned(), table(entries, &[], 160));
}

#[test]
fn a_grown_file_and_an_added_one_get_their_entries() {
    let mut h = FakeSizes::default();
    game(&mut h, &[("Model/A.bfres", 3000), ("Model/B.bfres", 900)]);
    h.game.insert("Model/A.bfres.zs".into(), vec![0; 1000]);
    h.game.insert("Model/B.bfres.zs".into(), vec![0; 800]);
    let t = layered(
        &mut h,
        &[
            ("Model/A.bfres.zs", "/m0/romfs/Model/A.bfres.zs", 0, vec![0; 2000]),
            ("model/b.bfres.zs", "/m0/romfs/model/b.bfres.zs", 0, vec![0; 700]),
            ("Model/New.bfres.zs", "/m1/romfs/Model/New.bfres.zs", 1, vec![0; 100]),
        ],
    );
    let fit = fit(&t, &h).unwrap().unwrap();
    assert_eq!((fit.merged, fit.raised, fit.estimated), (0, 2, 1), "B shrank: its entry stays");
    let out = Restbl::parse(&fit.table.unwrap()).unwrap();
    assert_eq!(out.get("Model/A.bfres"), Some(6016));
    assert_eq!(out.get("Model/B.bfres"), Some(900));
    assert_eq!(out.get("model/b.bfres"), None, "the game's case, not the mod's");
    assert_eq!(out.get("Model/New.bfres"), Some(12288));
}

#[test]
fn a_file_in_another_case_raises_the_games_entry() {
    let mut h = FakeSizes::default();
    game(&mut h, &[("UI/Tex/A.bntx", 1000)]);
    h.game.insert("UI/Tex/A.bntx.zs".into(), vec![0; 500]);
    let t = layered(&mut h, &[("ui/tex/a.bntx.zs", "/m0/romfs/ui/tex/a.bntx.zs", 0, vec![0; 1000])]);
    let out = Restbl::parse(&fit(&t, &h).unwrap().unwrap().table.unwrap()).unwrap();
    assert_eq!(out.get("UI/Tex/A.bntx"), Some(2016));
}

#[test]
fn a_game_file_with_no_entry_is_left_alone() {
    let mut h = FakeSizes::default();
    game(&mut h, &[]);
    h.game.insert("Sound/Stream/A.bwav".into(), vec![0; 10]);
    let t = layered(&mut h, &[("Sound/Stream/A.bwav", "/m0/romfs/Sound/Stream/A.bwav", 0, vec![0; 99])]);
    let fit = fit(&t, &h).unwrap().unwrap();
    assert_eq!(fit.table, None, "the game's table fits as it is");
}

#[test]
fn the_mods_tables_merge_and_another_versions_gives_its_own_files() {
    let mut h = FakeSizes::default();
    game(&mut h, &[("Sound/A.bars", 4000)]);
    let t = layered(
        &mut h,
        &[
            (GAME_TABLE, "/m0/romfs/sizes.zs", 0, table(&[("Sound/A.bars", 5000), ("Pack/P.pack", 70)], &[], 160)),
            (GAME_TABLE, "/m1/romfs/sizes.zs", 1, table(&[("Sound/A.bars", 4500), ("Pack/Q.pack", 80)], &[], 160)),
            (
                "System/Resource/ResourceSizeTable.Product.100.rsizetable.zs",
                "/m2/romfs/old.zs",
                2,
                table(&[("Model/M.bfres", 777), ("Model/Other.bfres", 999)], &[], 160),
            ),
            ("Model/M.bfres.zs", "/m2/romfs/Model/M.bfres.zs", 2, vec![0; 10]),
            ("Model/Other.bfres.zs", "/m3/romfs/Model/Other.bfres.zs", 3, vec![0; 10]),
        ],
    );
    let fit = fit(&t, &h).unwrap().unwrap();
    assert_eq!(fit.tables, 3, "each layer's copy of the game's table, and the old one");
    let out = Restbl::parse(&fit.table.unwrap()).unwrap();
    assert_eq!(out.get("Sound/A.bars"), Some(5000), "the larger of the two mods'");
    assert_eq!((out.get("Pack/P.pack"), out.get("Pack/Q.pack")), (Some(70), Some(80)));
    assert_eq!(out.get("Model/M.bfres"), Some(777), "the old table's entry for its own mod's file");
    assert_eq!(out.get("Model/Other.bfres"), Some(estimate("Model/Other.bfres", 10)), "not another mod's: estimated");
}

#[test]
fn a_table_that_is_not_one_is_left_out() {
    host_sys::fake::reset();
    let mut h = FakeSizes::default();
    game(&mut h, &[]);
    let t = layered(&mut h, &[(GAME_TABLE, "/m0/romfs/sizes.zs", 0, b"not a table".to_vec())]);
    let fit = fit(&t, &h).unwrap().unwrap();
    assert_eq!((fit.tables, fit.table), (0, None));
    assert!(host_sys::fake::log_lines().iter().any(|(_, l)| l.contains("is not a resource size table")));
}

#[test]
fn the_prompts_font_entry_is_raised_first() {
    let mut h = FakeSizes::default();
    game(&mut h, &[(key(PROMPTS_FONT), 100)]);
    h.font = Some(500);
    let t = layered(&mut h, &[("Model/New.bfres.zs", "/m0/romfs/Model/New.bfres.zs", 0, vec![0; 1])]);
    let out = Restbl::parse(&fit(&t, &h).unwrap().unwrap().table.unwrap()).unwrap();
    assert_eq!(out.get(key(PROMPTS_FONT)), Some(500));
}

#[test]
fn nothing_to_fit_and_no_game_table() {
    let mut h = FakeSizes::default();
    let empty = layered(&mut h, &[]);
    assert_eq!(fit(&empty, &h), Ok(None));
    let t = layered(&mut h, &[("A.bfres.zs", "/m0/A.bfres.zs", 0, vec![0; 1])]);
    assert_eq!(fit(&t, &h), Err(FitError::NoGameTable));
    h.table = Some(GAME_TABLE.to_owned());
    assert_eq!(fit(&t, &h), Err(FitError::GameTableUnread(GAME_TABLE.to_owned())));
}

#[test]
fn a_new_files_crc_clash_with_a_game_entry_gets_a_named_entry() {
    let mut t = Restbl { version: 1, name_len: 160, hashed: vec![(crc32("a/x.bin"), 100)], named: Vec::new() };
    assert!(t.has_hash_of("a/x.bin"));
    assert!(t.raise_named("b/y.bin", 50));
    assert_eq!(t.get("b/y.bin"), Some(50));
    assert_eq!(t.get("a/x.bin"), Some(100), "the other file's entry is left");
    assert!(!t.raise_named("b/y.bin", 40));
}
