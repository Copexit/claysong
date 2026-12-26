//! The shared behaviour vectors of the content stage (`game/crates/content/vectors/content.json`, made-up names only): each
//! case's declarations give the vectors' results (a result the same; an error holding the vector's text), its outputs
//! the vectors' files (each JSON file compared as JSON, a pack spec as text, a copied file by its "from"), and its
//! plan read back declares the same. The C (`tests/test_mod_content.py`) and the fake game pass the same file.
//!
//! Every case here needs no pack builder and no game file but its models' names, which the case gives; a case with a
//! pause-menu table (`game.pouch`, a BYML file made by the test harness) would be skipped, and the file has none.

use super::{Content, Game, GameFiles, GameModel, GameSchedule, OutputFile};
use crate::json::{self, Json};

const VECTORS: &str = include_str!("../../vectors/content.json");

/// The case's game models by name, and no other game file.
struct Models<'a>(&'a [(String, Json)]);

impl GameFiles for Models<'_> {
    fn model_of(&self, name: &str) -> Result<GameModel, String> {
        if let Some((_, v)) = self.0.iter().find(|(k, _)| k == name) {
            let pair = v.as_array().unwrap_or_default();
            let at = |i: usize| pair.get(i).and_then(Json::as_str).unwrap_or_default().to_owned();
            return Ok(GameModel { project: at(0), fmdb: at(1) });
        }
        let (a, b) = name.split_once('.').unwrap_or((name, name));
        Err(format!("the game has no actor {name} and no model Model/{a}.{b}.bfres.zs"))
    }
    fn file(&self, _path: &str) -> Option<Vec<u8>> {
        None
    }
    fn reads_files(&self) -> bool {
        false
    }
    fn schedule_of(&self, actor: &str) -> Result<GameSchedule, String> {
        Ok(GameSchedule::named(actor))
    }
    fn runs(&self, _actor: &str) -> Result<bool, String> {
        Ok(true)
    }
}

/// JSON values the same, an object's members in any order (as Python's dict compares them).
fn same(a: &Json, b: &Json) -> bool {
    match (a, b) {
        (Json::Object(x), Json::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.iter().any(|(k2, v2)| k == k2 && same(v, v2)))
        }
        (Json::Array(x), Json::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same(p, q)),
        _ => a == b,
    }
}

#[test]
fn the_vectors() {
    let root = json::parse(VECTORS.as_bytes()).expect("the vectors are JSON");
    let cases = root.get("cases").and_then(Json::as_array).expect("the vectors have cases");
    assert!(!cases.is_empty());
    let mut wrong = Vec::new();
    for case in cases {
        let name = case.get("name").and_then(Json::as_str).unwrap_or_default();
        let game = case.get("game").expect("a case has its game");
        if game.get("pouch").is_some() {
            continue;
        }
        let mod_id = case.get("mod").and_then(Json::as_str).unwrap_or_default();
        let lang = case.get("defaultLanguage").and_then(Json::as_str).unwrap_or_default();
        let mut c = Content::new(mod_id, lang);
        c.allow_saved(case.get("noSaved").and_then(Json::as_bool) != Some(true));
        let want = case.get("results").and_then(Json::as_array).unwrap_or_default();
        let decls = case.get("decls").and_then(Json::as_array).unwrap_or_default();
        assert_eq!(want.len(), decls.len(), "{name}: a result for each declaration");
        let mut ok = 0;
        for (i, (d, w)) in decls.iter().zip(want).enumerate() {
            let kind = d.get("kind").and_then(Json::as_str).unwrap_or_default();
            let def = d.get("def").map(Json::to_text).unwrap_or_default();
            let got = c.declare(kind, def.as_bytes());
            match (&got, w.get("result").and_then(Json::as_str), w.get("error").and_then(Json::as_str)) {
                (Ok(r), Some(want), _) if r == want => ok += 1,
                (Err(e), _, Some(want)) if e.to_string().contains(want) => {}
                _ => wrong.push(format!("{name}: declaration {i} gave {got:?}, not {w}")),
            }
        }
        let tables = game.get("tables");
        let table = |t: &str| tables.and_then(|x| x.get(t)).and_then(Json::as_str);
        let mals: Vec<&str> =
            game.get("mals").and_then(Json::as_array).unwrap_or_default().iter().filter_map(Json::as_str).collect();
        let models = Models(game.get("models").and_then(Json::as_object).unwrap_or_default());
        let g = Game {
            mals: &mals,
            actor_info: table("ActorInfo"),
            game_actor_info: table("GameActorInfo"),
            pouch_actor_info: table("PouchActorInfo"),
            game_data_list: game.get("flags").and_then(Json::as_str),
            pouch_table: None,
            files: Some(&models),
        };
        let want_error = case.get("outputsError").and_then(Json::as_str);
        let mut got = Vec::new();
        match c.outputs(&g) {
            Err(e) if want_error == Some(e.to_string().as_str()) => {}
            Err(e) => wrong.push(format!("{name}: the outputs failed: {e}")),
            Ok(_) if want_error.is_some() => wrong.push(format!("{name}: the outputs did not fail")),
            Ok(files) => {
                for f in files {
                    let value = match &f.file {
                        OutputFile::Copy { from } => {
                            Json::Object(vec![("from".to_owned(), Json::String(from.clone()))])
                        }
                        OutputFile::Bytes(b) if f.path.ends_with(".txt") => {
                            Json::String(String::from_utf8_lossy(b).into_owned())
                        }
                        OutputFile::Bytes(b) => match json::parse(b) {
                            Ok(v) => v,
                            Err(e) => {
                                wrong.push(format!("{name}: {} is not JSON: {e}", f.path));
                                Json::Null
                            }
                        },
                    };
                    got.push((f.path, value));
                }
            }
        }
        let want_out = case.get("outputs").cloned().unwrap_or(Json::Object(Vec::new()));
        if !same(&Json::Object(got.clone()), &want_out) {
            wrong.push(format!("{name}: the outputs differ:\n{}\nnot\n{want_out}", Json::Object(got)));
        }
        let plan = c.plan();
        match Content::from_plan(mod_id, lang, plan.as_bytes()) {
            Ok(back) if back.len() == ok => {}
            Ok(back) => wrong.push(format!("{name}: the plan read back has {} declarations, not {ok}", back.len())),
            Err(e) => wrong.push(format!("{name}: the plan is not read back: {e}")),
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}
