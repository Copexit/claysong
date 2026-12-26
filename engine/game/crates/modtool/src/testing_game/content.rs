//! The fake game's content stage: a mod's content module (mod.toml's `"content"`) run once before its entry, as the
//! game's loader runs it (`api::loader::stage`): the same services (`content_begin`, `content_end`), the script
//! crate's content runtime, and the content crate's outputs. What is the fake game's own is the RomFS the outputs name
//! (the default one `mod test` has always had: [`ROMFS`]), and that nothing is written: a test reads the
//! outputs (`game.content`: `{ names, results, plan, outputs, problems, error }`).

use std::path::Path;

use api::ModId;
use api::script::{ContentModule, ContentRunner};
use api::services::Services;
use content::plan::{Content, Game, GameFiles, GameModel, GameSchedule, OutputFile};
use serde_json::{Map, Value as J, json};

/// The fake RomFS's files the outputs name (the old Node fake game's DEFAULT_ROMFS).
struct Romfs {
    mals: &'static [&'static str],
    actor_info: &'static str,
    game_actor_info: &'static str,
    pouch_actor_info: &'static str,
    flags: &'static str,
}

const ROMFS: Romfs = Romfs {
    mals: &["Mals/USen.Product.100.sarc.zs"],
    actor_info: "RSDB/ActorInfo.Product.100.rstbl.byml.zs",
    game_actor_info: "RSDB/GameActorInfo.Product.100.rstbl.byml.zs",
    pouch_actor_info: "RSDB/PouchActorInfo.Product.100.rstbl.byml.zs",
    flags: "GameData/GameDataList.Product.100.byml.zs",
};

const POUCH_TABLE: &str = "UI/Pouch/PouchTable/PouchTable.game__ui__PouchTable.bgyml";

/// The fake game's files: every actor and model has a model of its own name, and every actor a schedule file of its
/// own name; the files there to read are those a test serves the game (`game.romfs.add`).
struct FakeFiles;

impl GameFiles for FakeFiles {
    fn model_of(&self, name: &str) -> Result<GameModel, String> {
        let (project, fmdb) = name.split_once('.').unwrap_or((name, name));
        Ok(GameModel { project: project.to_owned(), fmdb: fmdb.to_owned() })
    }

    fn file(&self, path: &str) -> Option<Vec<u8>> {
        host_sys::romfs::read(path, usize::MAX)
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

/// The stage's result, as `game.content` gives it, with an error.
fn failed(why: &str) -> J {
    json!({ "names": {}, "results": [], "plan": null, "outputs": {}, "problems": [], "error": why })
}

/// One mod's content stage: its module run (its grants started by the caller, as the loader checks them), its
/// declarations kept in `services` for its scripts, and its outputs made.
pub fn stage(
    services: &Services,
    id: &ModId,
    root: &Path,
    module: &str,
    lang: &str,
    allow_saved: bool,
    actors: Option<&[String]>,
) -> J {
    services.content_begin(id, lang, allow_saved);
    let mut runner = script::ContentModules::new(script::NATIVES);
    if let Err(why) = runner.run(services, &ContentModule { id, root, module, system: false }) {
        services.content_abort();
        return failed(&why);
    }
    let Some(c) = services.content_end() else { return failed("the content stage ended with nothing") };
    let result = report(&c, id, root, actors);
    if result["error"].is_null() {
        services.content_added(id, c);
    }
    result
}

fn report(c: &Content, id: &ModId, root: &Path, actors: Option<&[String]>) -> J {
    let mut names = Map::new();
    let mut results = Vec::new();
    for e in c.entries() {
        if !e.id.is_empty() && matches!(e.kind.name(), "item" | "actor") {
            names.insert(e.id.to_owned(), J::String(e.name.to_owned()));
        }
        results.push(json!({ "kind": e.kind.name(), "id": e.id, "name": e.name }));
    }
    let plan = serde_json::from_str::<J>(&c.plan()).unwrap_or(J::Null);
    let game = Game {
        mals: ROMFS.mals,
        actor_info: Some(ROMFS.actor_info),
        game_actor_info: Some(ROMFS.game_actor_info),
        pouch_actor_info: Some(ROMFS.pouch_actor_info),
        game_data_list: Some(ROMFS.flags),
        pouch_table: Some(POUCH_TABLE),
        files: Some(&FakeFiles),
    };
    let (outputs, error) = match c.outputs(&game) {
        Ok(o) => (o, J::Null),
        Err(e) => (Vec::new(), J::String(e.to_string())),
    };
    let mut out = Map::new();
    let mut problems = Vec::new();
    for o in outputs {
        // (a new actor copies one the game has a pack of, else the game's merge leaves it out, in its words)
        if let (Some(have), OutputFile::Bytes(b)) = (actors, &o.file)
            && o.path.starts_with("packs/")
            && let Some((name, from)) = content::pack::names(b)
            && !have.contains(&from)
            && !names.values().any(|n| n.as_str() == Some(from.as_str()))
        {
            problems.push(J::String(format!("{}: {name} copies {from}, which the game has no pack of", id.as_str())));
        }
        let v = match o.file {
            OutputFile::Copy { from } => json!({ "from": from }),
            OutputFile::Bytes(b) => {
                let text = String::from_utf8_lossy(&b).into_owned();
                if o.path.ends_with(".json") {
                    serde_json::from_str(&text).unwrap_or(J::String(text))
                } else {
                    J::String(text)
                }
            }
        };
        out.insert(o.path, v);
    }
    // (against the player's own game's types, when mod types --game wrote them in the mod's folder)
    let defs = plan.get("decls").and_then(J::as_array).map(Vec::as_slice).unwrap_or_default();
    let decls: Vec<(&str, &str, &str, &J)> =
        c.entries().zip(defs).map(|(e, d)| (e.kind.name(), e.id, e.name, d.get("def").unwrap_or(&J::Null))).collect();
    problems.extend(super::game_types::problems(root, &decls).into_iter().map(J::String));
    json!({ "names": names, "results": results, "plan": plan, "outputs": out, "problems": problems, "error": error })
}
