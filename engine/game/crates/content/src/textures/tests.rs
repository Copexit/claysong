//! Texture packs' and recipes' rules, game-free (ported from tests/test_texture_packs_host.py's and
//! tests/test_texture_pack.py's checks of the numbers, the index and the recipes): BNTX files made here by
//! [`crate::assets::bntx`], never the game's.

use super::recipe::{self, Recipes, Upscale};
use super::upscale::{self, Job};
use super::*;
use crate::assets::bntx;
use crate::json;

fn bntx_file(name: &str, w: u32, h: u32) -> Vec<u8> {
    let px: Vec<u8> = (0..w * h * 4).map(|i| (i * 7 % 251) as u8).collect();
    bntx::from_rgba(name, bntx::format::RGBA8_UNORM, [2, 3, 4, 5], &px, w, h).unwrap()
}

#[test]
fn xxh64_is_the_reference_hash() {
    assert_eq!(xxh64(b"", 0), 0xEF46_DB37_51D8_E999);
    assert_eq!(xxh64(b"abc", 0), 0x44BC_2CF5_AD77_0999);
    let long: Vec<u8> = (0..100u8).collect();
    assert_ne!(xxh64(&long, 0), xxh64(&long, 1), "the seed counts");
    assert_eq!(xxh64(&long, 5), xxh64(&long, 5));
}

#[test]
fn the_full_hash_is_the_renderers_hasher_and_never_0() {
    let d: Vec<u8> = (0..1000u32).map(|i| (i % 255) as u8).collect();
    assert_eq!(full_hash(&d), xxh64(&d, d.len() as u64) | 1, "one piece: seeded with its length, the low bit set");
    assert_eq!(full_hash(&[]), 1);
    assert_eq!(full_hash(&d) & 1, 1);
}

#[test]
fn the_signature_reads_its_size_and_eight_runs() {
    let mut d = vec![0u8; 4096];
    let s0 = signature(&d);
    d[100] = 1; // (not in a run: (4096 - 64) / 7 = 576, runs at 0, 576, ...)
    assert_eq!(signature(&d), s0, "a byte between the runs is not read");
    d[576] = 1;
    assert_ne!(signature(&d), s0, "a byte of a run is");
    assert_ne!(signature(&d[..4000]), signature(&d), "the size is in it");
    assert_ne!(signature(&[1, 2, 3]), 0);
}

#[test]
fn a_bntx_s_textures_are_walked_and_found() {
    let b = bntx_file("Grass_A_Alb", 16, 8);
    let all = brtis(&b, b.len() as u64).unwrap();
    assert_eq!(all.len(), 1);
    let t = &all[0];
    assert_eq!((t.name.as_str(), t.width, t.height, t.kind, t.format), ("Grass_A_Alb", 16, 8, Kind::Plain2d, 0x0B01));
    let info = bntx::info(&b).unwrap();
    assert_eq!(t.levels, info.levels);
    assert!(t.bytes(&b).is_some_and(|d| d.len() == t.size as usize));
    assert_eq!(find(&b, "Grass_A_Alb").as_ref(), Some(t));
    assert_eq!(find(&b, "grass_a_alb"), None, "a texture's own name, as stored");
    assert_eq!(brtis(&b[..0x40], b.len() as u64), None, "a header past what was read: read more");
    assert_eq!(brtis(b"not a bntx at all, and long enough for a header .....", 60), Some(vec![]));
    let mut cut = b.clone();
    cut.truncate(t.data as usize + 10);
    let n = cut.len() as u64;
    assert_eq!(brtis(&cut, n), Some(vec![]), "a texture whose data lies past the file is left out");
}

fn entry(file: &str, name: &str, kind: Kind) -> Entry {
    Entry { file: file.into(), name: name.into(), format: 0x2d06, width: 64, height: 32, levels: 7, kind }
}

#[test]
fn the_index_is_written_read_and_made_again_when_its_key_changes() {
    let files = vec![
        ("Tex/Grass_A_Alb/Grass_A_Alb.bntx.zs".to_owned(), brtis(&bntx_file("Grass_A_Alb", 4, 4), u64::MAX).unwrap()),
        ("UI/Other.bntx.zs".to_owned(), brtis(&bntx_file("Btn_A", 8, 4), u64::MAX).unwrap()),
    ];
    let key = index_key(&[("Tex/Grass_A_Alb/Grass_A_Alb.bntx.zs".into(), 10), ("UI/Other.bntx.zs".into(), 20)]);
    let text = index_text(&key, &files);
    assert!(text.starts_with(INDEX_HEAD));
    assert!(text.contains("never share it"), "the file says it stays on the PC");
    let ix = Index::parse(&text, &key).unwrap();
    assert_eq!(ix.entries().len(), 2);
    assert_eq!(ix.entries()[0].name, "Btn_A", "by name, any case");
    assert_eq!((ix.entries()[1].width, ix.entries()[1].kind), (4, Kind::Plain2d));
    let other = index_key(&[("Tex/Grass_A_Alb/Grass_A_Alb.bntx.zs".into(), 11), ("UI/Other.bntx.zs".into(), 20)]);
    assert_ne!(key, other, "a file's size changed: another key");
    assert_eq!(Index::parse(&text, &other), None, "made again");
    assert_eq!(Index::parse(&text.replace("index 3", "index 2"), &key), None, "another version: made again");
}

#[test]
fn a_pack_s_image_names_one_texture_by_its_short_or_long_form() {
    let ix = Index::new(vec![
        entry("Tex/Grass_A_Alb/Grass_A_Alb.bntx.zs", "Grass_A_Alb", Kind::Plain2d),
        entry("UI/A.bntx.zs", "Shared", Kind::Plain2d),
        entry("UI/B.bntx.zs", "Shared", Kind::Plain2d),
        entry("RBake/Sky.bntx.zs", "Sky_Cube", Kind::Cube),
    ]);
    let k = ix.resolve("grass_a_alb").unwrap();
    assert_eq!(ix.entries()[k].name, "Grass_A_Alb", "the short form, any case");
    assert_eq!(ix.resolve("Tex/Grass_A_Alb/Grass_A_Alb/Grass_A_Alb"), Ok(k), "the long form: <file>/<name>");
    assert!(ix.resolve("Tex/Grass_A_Alb/Grass_A_Alb").is_err(), "a folder of the file's is not its file");
    let why = ix.resolve("Shared").unwrap_err();
    assert!(why.starts_with("2 of the game's files have a texture named Shared: name the file"), "{why}");
    let b = ix.resolve("ui/b/shared").unwrap();
    assert_eq!(ix.entries()[b].file, "UI/B.bntx.zs");
    assert!(ix.resolve("Nothing").unwrap_err().starts_with("the game has no such texture"));
    assert!(ix.resolve("UI/C/Shared").unwrap_err().starts_with("the game has no such texture"));
    assert!(ix.resolve("Sky_Cube").unwrap_err().contains("only a plain 2D texture can be replaced"));
    assert_eq!(ix.entries()[k].label(), "Tex/Grass_A_Alb/Grass_A_Alb.bntx.zs:Grass_A_Alb");
}

#[test]
fn the_kept_hashes_read_back() {
    let k = vec![Known {
        source: "romfs:Tex/A.bntx.zs".into(),
        name: "A".into(),
        file_size: 123,
        mtime: 0,
        signature: 0xabc,
        hash: 0xdef1,
        size: 64,
    }];
    assert_eq!(known_parse(&known_text(&k)), k);
    assert!(known_parse("damaged\tline\n").is_empty());
}

// ---- recipes ----

fn read(r: &mut Recipes, id: &str, text: &str) -> Vec<String> {
    r.read(id, text.as_bytes()).into_iter().map(|(_, s)| s).collect()
}

#[test]
fn a_render_target_s_size_is_the_largest_not_more_than_asked() {
    let t = recipe::target("sunShadow").unwrap();
    assert_eq!(recipe::target("SunShadow"), None, "case matters");
    assert_eq!(recipe::level(t, 2.0), Some(2), "2 gives 3072 (5% over taken)");
    assert_eq!(recipe::level(t, 1.4), Some(1));
    assert_eq!(recipe::level(t, 1.0), Some(0));
    assert_eq!(recipe::level(t, 0.5), None);
    assert_eq!(recipe::level(t, 4.5), None);
    assert_eq!(recipe::level(t, f64::NAN), None);
}

#[test]
fn render_targets_the_later_mod_wins_and_each_refusal_is_said() {
    let mut r = Recipes::default();
    let log = read(&mut r, "a/one", r#"{ "renderTargets": { "sunShadow": 2 } }"#);
    assert_eq!(log, ["recipes: a/one: sunShadow at 3072 (scale 2 asked) where its setting is Auto"]);
    let log = read(&mut r, "b/two", r#"{ "renderTargets": { "sunShadow": 1.4, "moon": 2, "sunShadow2": 1 }, "x": 1 }"#);
    assert!(log.iter().any(|l| l.contains("has no field \"x\"")), "{log:?}");
    assert!(log.iter().any(|l| l.contains("the later in the list, b/two, wins over a/one")), "{log:?}");
    assert!(log.iter().any(|l| l.contains("\"moon\" is no render target the game can size (it can: sunShadow)")));
    let s = r.targets[recipe::SUN_SHADOW].as_ref().unwrap();
    assert_eq!((s.level, s.owner.as_str()), (1, "b/two"));
    let log = read(&mut r, "c/three", r#"{ "renderTargets": { "sunShadow": 9 } }"#);
    assert!(log[0].contains("scale is a number from 1 to 4: left out"));
    assert_eq!(r.targets[0].as_ref().unwrap().owner, "b/two", "a refused size changes nothing");
    assert!(read(&mut r, "d/four", "[1]")[0].contains("is not a JSON object"));
    assert!(read(&mut r, "d/four", "{}")[0].contains("neither renderTargets nor upscale"));
}

const UP: &str = r#"{ "upscale": { "model": { "url": "https://models.example.org/4x.onnx",
    "sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef", "format": "onnx" },
    "scale": 4, "textures": ["*_Alb", "Tex/Grass*"], "settings": { "tile": 128, "overlap": 8, "alpha": "keep" } } }"#;

fn upscale_of(text: &str) -> Result<Upscale, String> {
    recipe::read_upscale(json::parse(text.as_bytes()).unwrap().get("upscale").unwrap())
}

#[test]
fn an_upscale_recipe_is_checked_and_keyed() {
    let u = upscale_of(UP).unwrap();
    assert_eq!((u.scale, u.tile, u.overlap, u.alpha.as_str()), (4, 128, 8, "keep"));
    assert_eq!(upscale_of(UP).unwrap().key, u.key, "the same recipe, the same job");
    assert_ne!(upscale_of(&UP.replace("\"scale\": 4", "\"scale\": 2")).unwrap().key, u.key, "a changed one, another");
    let d = upscale_of(&UP.replace(r#", "settings": { "tile": 128, "overlap": 8, "alpha": "keep" }"#, "")).unwrap();
    assert_eq!((d.tile, d.overlap, d.alpha.as_str()), (256, 16, "separate"), "the settings' defaults");
    for (from, to, why) in [
        ("https://models", "http://models", "a https address"),
        ("https://models", "https://me:pw@models", "no user or password"),
        ("0123456789abcdef0123", "0123456789ABCDEF0123", "64 lowercase hex digits"),
        ("\"onnx\"", "\"pt\"", "never a format that can carry code"),
        ("\"scale\": 4", "\"scale\": 5", "2, 3 or 4"),
        ("[\"*_Alb\", \"Tex/Grass*\"]", "[]", "a list of 1 to 256 patterns"),
        ("\"Tex/Grass*\"", "\"Tex/../Grass\"", "is no pattern"),
        ("\"Tex/Grass*\"", "\"/Tex\"", "is no pattern"),
        ("\"overlap\": 8", "\"overlap\": 64", "under half a tile"),
        ("\"tile\": 128", "\"tile\": 32", "from 64 to 2048"),
        ("\"alpha\": \"keep\"", "\"alpha\": \"x\"", "\"model\", \"separate\" or \"keep\""),
        ("\"scale\": 4,", "\"scale\": 4, \"extra\": 1,", "upscale has no field \"extra\""),
    ] {
        let text = UP.replace(from, to);
        assert_ne!(text, UP, "{from}");
        let e = upscale_of(&text).unwrap_err();
        assert!(e.contains(why), "{to}: {e}");
    }
}

#[test]
fn one_upscale_a_mod_and_patterns_matched_by_glob() {
    let mut r = Recipes::default();
    let log = read(&mut r, "a/up", UP);
    assert!(log[0].starts_with("recipes: a/up: upscale 4x by the model 0123456789ab... (onnx), the textures of 2"));
    assert!(read(&mut r, "a/up", UP)[0].contains("a second upscale recipe of one mod"));
    let u = r.upscale("a/up").unwrap();
    assert!(u.matches("Tex/Rock/Rock.bntx.zs", "rock_alb"), "a name's pattern, any case");
    assert!(u.matches("Tex/Grass_B/Grass_B.bntx.zs", "Grass_B_Nrm"), "a path's pattern over <file>/<name>");
    assert!(!u.matches("Tex/Rock/Rock.bntx.zs", "Rock_Nrm"));
    assert!(recipe::glob("a*b?c", "AxxbYc"));
    assert!(!recipe::glob("a*b?c", "abc"));
    assert!(recipe::glob("*", ""));
    assert!(recipe::glob("**x", "yyx"));
}

#[test]
fn an_upscale_job_names_its_textures_and_leaves_out_what_does_not_fit() {
    let mut big = entry("Tex/Big_Alb/Big_Alb.bntx.zs", "Big_Alb", Kind::Plain2d);
    big.width = 4096;
    let ix = Index::new(vec![
        entry("Tex/Grass_A/Grass_A.bntx.zs", "Grass_A_Alb", Kind::Plain2d),
        entry("Tex/Rock/Rock.bntx.zs", "Rock_Alb", Kind::Plain2d),
        entry("Tex/Rock/Rock.bntx.zs", "Rock_Nrm", Kind::Plain2d),
        entry("RBake/Sky.bntx.zs", "Sky_Alb", Kind::Array),
        big,
    ]);
    let u = upscale_of(UP).unwrap();
    let mut job = upscale::collect(&ix, "a/up", &u);
    let names: Vec<&str> = job.textures.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["Grass_A_Alb", "Rock_Alb"], "plain 2D ones the patterns name, in the index's order");
    assert_eq!((job.over_side, job.over_most), (1, 0), "4096 x 4 is over 8192 a side");
    assert_eq!(upscale::job_dir("a/up", u.key), format!("upscale/a__up/{:016x}/", u.key));
    // (the pictures: none yet, so both are to make; then made)
    for t in &mut job.textures {
        t.source = format!("/g/romfs/{}\t10\t0", t.file);
    }
    assert_eq!(job.keep(&upscale::sources_read(""), |_| true), [0, 1]);
    job.textures[0].picture = Some(true);
    job.textures[1].picture = Some(false);
    let sources = job.sources_text();
    let read_back = upscale::sources_read(&sources);
    let mut again: Job = job.clone();
    for t in &mut again.textures {
        t.picture = None;
    }
    assert_eq!(again.keep(&read_back, |p| p == "in/Tex/Grass_A/Grass_A/Grass_A_Alb.png"), Vec::<usize>::new());
    assert_eq!(again.textures[0].picture, Some(true), "kept: the same file, its picture there");
    assert_eq!(again.textures[1].picture, Some(false), "a format not taken is not read again");
    assert_eq!(again.keep(&read_back, |_| false), [0], "a picture taken away is made again");
    let j = json::parse(job.json().as_bytes()).unwrap();
    assert_eq!(j.get("key").and_then(json::Json::as_str), Some(format!("{:016x}", u.key).as_str()));
    let ts = j.get("textures").and_then(json::Json::as_array).unwrap();
    assert_eq!(ts.len(), 1, "only the textures with a picture");
    assert_eq!(ts[0].get("in").and_then(json::Json::as_str), Some("in/Tex/Grass_A/Grass_A/Grass_A_Alb.png"));
    assert_eq!(ts[0].get("out").and_then(json::Json::as_str), Some("textures/Tex/Grass_A/Grass_A/Grass_A_Alb.png"));
    assert_eq!(j.get("pixels_out").and_then(json::Json::as_f64), Some(64.0 * 32.0 * 16.0));
    assert!(upscale::done(&format!("{{ \"key\": \"{:016x}\" }}", u.key), u.key));
    assert!(!upscale::done("{ \"key\": \"0000000000000001\" }", u.key), "another job's");
}
