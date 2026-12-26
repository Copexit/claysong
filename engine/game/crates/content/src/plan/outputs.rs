//! The files the content stage makes of a mod's declarations ([`Content::outputs`]), byte for byte the C's
//! (`mod_content_outputs` and its writers in `host/mod_content.c`): the fake game and the vectors expect them so.

use std::f64::consts::PI;

use super::curve;
use super::declare::{
    Action, TABLES, anim_file, anim_last, icon_file, model_texture_file, own_actor, own_place, path_closed, path_files,
    path_knots, path_stops, place_file, ref_stem, routine_actions, schedule_file, skin_file, skin_format,
    texture_name_of,
};
use super::raw::Src;
use super::{Content, Decl, Kind, WAIT_FRAMES, anchor_hash, count, path_hash, path_point_hash, place_hash, str_field};
use crate::byml::{Document, Node};
use crate::json::Json;

/// What the outputs read of the player's game: the files their patches target, as this game has them, and a reader
/// of its files.
#[derive(Clone, Copy, Default)]
pub struct Game<'a> {
    /// The text archives ("Mals/USen.Product.110.sarc.zs"), in the order the texts patches are made.
    pub mals: &'a [&'a str],
    /// The actor tables' paths (`None`: the game has none, and no rows patch is made for it).
    pub actor_info: Option<&'a str>,
    /// See `actor_info`.
    pub game_actor_info: Option<&'a str>,
    /// See `actor_info`.
    pub pouch_actor_info: Option<&'a str>,
    /// The flag list ("GameData/GameDataList.Product.110.byml.zs"); `None`: no flags patch is made.
    pub game_data_list: Option<&'a str>,
    /// The pause menu's table ("UI/Pouch/PouchTable/PouchTable.game__ui__PouchTable.bgyml"); `None` none.
    pub pouch_table: Option<&'a str>,
    /// The player's game files, `None` when there is no game to read: a modelOf declared is then the outputs' error,
    /// and so are an item's slot and a patrol.
    pub files: Option<&'a dyn GameFiles>,
}

/// The player's game, as the outputs read it.
pub trait GameFiles {
    /// A game model by the name content.modelOf was given (an actor's: its ModelInfo component's ModelProjectName and
    /// FmdbName; a model's: `"<project>.<fmdb>"`, or `"<project>"` for `<project>.<project>`), read from the player's
    /// copy; or why not (no such actor or model, an actor with no model).
    fn model_of(&self, name: &str) -> Result<GameModel, String>;
    /// A game file, decompressed, by its RomFS path; `None` when the game has none.
    fn file(&self, path: &str) -> Option<Vec<u8>>;
    /// Whether [`GameFiles::file`] reads a game's files. A stand-in without the game (the test vectors', `mod test`'s
    /// fake game) has none: a routine's placement is then taken as given, where the player's game checks it against
    /// the map's file and stops the content when the map is not there.
    fn reads_files(&self) -> bool {
        true
    }
    /// The schedule of one of the game's actors (its AISchedule component's file, found through its ActorParam's
    /// parents) as the player's copy has it; or why not (no such actor, an actor with no schedule).
    fn schedule_of(&self, actor: &str) -> Result<GameSchedule, String>;
    /// Whether one of the game's actors has a run: one of its animation files (its Animation component's
    /// `AnimationResources`) has the clip a schedule's `MovingAS: "Run"` plays ([`RUN_CLIPS`]); or why it cannot be
    /// told (no such actor).
    fn runs(&self, actor: &str) -> Result<bool, String>;
}

/// The clip a run plays: every one of the game's actors whose schedule asks for `MovingAS: "Run"` has one of these in
/// its animation files (its people `Def_Move_Run`, its animals `Move_Run`), and most of its people have neither.
pub const RUN_CLIPS: [&str; 2] = ["Def_Move_Run", "Move_Run"];

/// A game actor's schedule: its file, and what of a schedule the file has (a patch sets what is there and adds what
/// is not).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameSchedule {
    /// The file a patch targets: its RomFS path, or its path inside the actors' packs.
    pub file: String,
    /// Its `ConditionalSchedule`: the schedules the story's flags turn on, in the file's order, each by whether it
    /// has an `ActionSchedule`. Each has its own `EventEntry` too: what the character says in that state.
    pub conditional: Vec<bool>,
    /// It has a `DefaultSchedule`.
    pub default: bool,
    /// Its `DefaultSchedule` has an `ActionSchedule`.
    pub actions: bool,
}

impl GameSchedule {
    /// The schedule file an actor has when it has one of its own name, with a default schedule and none of the
    /// story's: what a game with no file to read (the fake game) takes an actor's for.
    #[must_use]
    pub fn named(actor: &str) -> GameSchedule {
        GameSchedule {
            file: format!("Component/AIScheduleParam/{actor}.game__component__AIScheduleParam.bgyml"),
            conditional: Vec::new(),
            default: true,
            actions: true,
        }
    }
}

/// A game model's names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameModel {
    /// Its ModelProjectName.
    pub project: String,
    /// Its FmdbName.
    pub fmdb: String,
}

/// One output file's content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputFile {
    /// Its bytes.
    Bytes(Vec<u8>),
    /// A file to copy or make: a path in the mod's folder, or a recipe the writer makes it by (`bntx:<format>:<png>`,
    /// `bwav:<loop>:<file>`, `zs:<file>`: host/modapi/content.c's).
    Copy {
        /// The path or recipe.
        from: String,
    },
}

/// One output: its path in the stage's folder and its content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    /// The path ("patches/rows-ActorInfo.json").
    pub path: String,
    /// What it holds.
    pub file: OutputFile,
}

/// Why the outputs could not be made (nothing is made then).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OutputError {
    /// An item has a slot, and the game has no pause-menu table this reads.
    #[error("the slot of {item}: this game has no pause-menu table this reads ({table})")]
    NoPouchTable {
        /// The item's game name.
        item: String,
        /// The table's path (or "UI/Pouch/PouchTable" when the game names none).
        table: String,
    },
    /// No slot of the pause menu holds the actor an item's slot names.
    #[error("the slot of {item}: no slot of the pause menu holds {with}")]
    NoSlot {
        /// The item's game name.
        item: String,
        /// The actor its slot names.
        with: String,
    },
    /// A modelOf names nothing the game has.
    #[error("content.modelOf(\"{of}\"): {why}")]
    ModelOf {
        /// The name it was given.
        of: String,
        /// Why (the reader's, or "this build reads no game models").
        why: String,
    },
    /// A patrol or a schedule names a placement or an actor the game does not have so.
    #[error("content.{kind} of the placement {placement}: {why}")]
    Patrol {
        /// The declaration's kind: "patrol" or "schedule".
        kind: &'static str,
        /// The placement's id.
        placement: String,
        /// Why (the map's file has no such placement, the placement is another actor's, the actor has no schedule).
        why: String,
    },
}

impl OutputError {
    /// A stable code for the kind of error, which never changes meaning.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            OutputError::NoPouchTable { .. } => "plan.no_pouch_table",
            OutputError::NoSlot { .. } => "plan.no_slot",
            OutputError::ModelOf { .. } => "plan.model_of",
            OutputError::Patrol { .. } => "plan.patrol",
        }
    }
}

// ---- text out

/// A file being written.
#[derive(Default)]
pub(super) struct Buf(pub(super) Vec<u8>);

impl Buf {
    pub(super) fn s(&mut self, s: &str) {
        self.0.extend_from_slice(s.as_bytes());
    }
    /// A JSON string, escaped as the C wrote them: `"` and `\` with a backslash, a line break `\n`, another control
    /// character `\u00XX`, every other byte as it is.
    pub(super) fn jstr(&mut self, s: &[u8]) {
        self.0.push(b'"');
        for &c in s {
            match c {
                b'"' | b'\\' => self.0.extend_from_slice(&[b'\\', c]),
                b'\n' => self.0.extend_from_slice(b"\\n"),
                c if c < 0x20 => self.s(&format!("\\u{c:04x}")),
                c => self.0.push(c),
            }
        }
        self.0.push(b'"');
    }
    fn js(&mut self, s: &str) {
        self.jstr(s.as_bytes());
    }
    /// The entries' separator: `"\n  "` before the first, `",\n  "` before the others.
    fn sep(&mut self, any: &mut usize, comma: &str) {
        self.s(if *any > 0 { comma } else { "" });
        *any += 1;
    }
}

/// A string as the C's JSON writer wrote it.
pub(super) fn json_str(s: &[u8]) -> String {
    let mut b = Buf::default();
    b.jstr(s);
    String::from_utf8_lossy(&b.0).into_owned()
}

/// A number as C's `%.9g` writes it: 9 significant digits, the shorter of the fixed and the exponent forms, trailing
/// zeros dropped.
fn fmt_g9(x: f64) -> String {
    if x == 0.0 {
        return if x.is_sign_negative() { "-0".to_owned() } else { "0".to_owned() };
    }
    let e = format!("{x:.8e}");
    let (mant, exp) = e.split_once('e').unwrap_or((&e, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let strip = |s: &str| -> String {
        if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s.to_owned() }
    };
    if !(-4..9).contains(&exp) {
        format!("{}e{}{:02}", strip(mant), if exp < 0 { '-' } else { '+' }, exp.unsigned_abs())
    } else {
        strip(&format!("{:.*}", (8 - exp) as usize, x))
    }
}

/// A flag's op of the flags patch: its name, kind and the declaration's default, values and reset as written.
pub(super) fn flag_op(b: &mut Buf, src: Src<'_>, name: &str) {
    let d = src.json;
    b.s("{\"op\": \"add\", \"name\": ");
    b.js(name);
    b.s(", \"kind\": ");
    b.s(d.get("kind").map_or("null", |k| src.raw(k)));
    for more in ["default", "values", "reset"] {
        if let Some(v) = d.get(more) {
            b.s(&format!(", \"{more}\": "));
            b.s(src.raw(v));
        }
    }
    // ("saved": false is the session's: left out)
    if d.get("saved") == Some(&Json::Bool(true)) {
        b.s(", \"saved\": true");
    }
    b.s("}");
}

/// A language code's language: "USen" en, "CNzh" zh-Hans, "TWzh" zh-Hant, another as it is ("" past 23 bytes).
fn lang_of(code: &str) -> String {
    match code {
        "CNzh" => "zh-Hans".to_owned(),
        "TWzh" => "zh-Hant".to_owned(),
        _ if code.len() == 4 && code.is_char_boundary(2) => code[2..].to_owned(),
        _ if code.len() < 24 => code.to_owned(),
        _ => String::new(),
    }
}

/// The keys a localized text may have for an archive ("Mals/USen.Product.110.sarc.zs"), best first: its code, its
/// language, the manifest's defaultLanguage ("USen") and its language, English.
fn lang_keys(archive: &str, dflt: &str) -> [String; 5] {
    let l = super::declare::leaf(archive);
    let code = super::cut(&l[..l.find('.').unwrap_or(l.len())], 23).to_owned();
    let dflt = if dflt.len() < 24 { dflt.to_owned() } else { String::new() };
    let (code_lang, dflt_lang) = (lang_of(&code), lang_of(&dflt));
    [code, code_lang, dflt, dflt_lang, "en".to_owned()]
}

/// The text of a localized value for an archive, `None` when it has none (an object without any of its keys: its
/// first text).
fn text_for<'a>(v: Option<&'a Json>, archive: &str, dflt: &str) -> Option<&'a str> {
    let v = v?;
    if let Some(s) = v.as_str() {
        return Some(s);
    }
    let keys = lang_keys(archive, dflt);
    keys.iter().filter(|k| !k.is_empty()).find_map(|k| str_field(v, k)).or_else(|| v.as_object()?.first()?.1.as_str())
}

/// The outputs being made, and the game models the modelOfs name (read before any output is made).
struct Out<'c> {
    models: Vec<(&'c str, GameModel)>,
    files: Vec<Output>,
}

impl Out<'_> {
    fn emit(&mut self, path: impl Into<String>, b: Buf) {
        self.files.push(Output { path: path.into(), file: OutputFile::Bytes(b.0) });
    }
    fn copy(&mut self, path: impl Into<String>, from: impl Into<String>) {
        self.files.push(Output { path: path.into(), file: OutputFile::Copy { from: from.into() } });
    }
}

impl Content {
    /// The files made of the declarations, in the order the C made them, `plan.json` last (its presence says the
    /// outputs are whole); or why none can be made (an item's slot, a modelOf or a patrol the game lacks).
    pub fn outputs(&self, g: &Game<'_>) -> Result<Vec<Output>, OutputError> {
        // (the pause menu's slots, the modelOfs and the patrols, read from the player's game first: one the game
        // lacks makes nothing)
        let pouch = self.pouch_patch(g)?;
        let routines = self.routines();
        let schedules = self.routine_schedules(g, &routines)?;
        let mut models = Vec::new();
        for e in self.decls.iter().filter(|e| e.kind == Kind::ModelOf) {
            let m = match g.files {
                Some(f) => f.model_of(&e.name),
                None => Err("this build reads no game models".to_owned()),
            };
            let m = m.map_err(|why| OutputError::ModelOf { of: e.name.clone(), why })?;
            models.push((e.name.as_str(), m));
        }
        let mut o = Out { models, files: Vec::new() };
        for (path, table) in [g.actor_info, g.game_actor_info, g.pouch_actor_info].into_iter().zip(TABLES) {
            if let Some(path) = path {
                self.rows_patch(&mut o, path, table);
            }
        }
        self.texts_patches(&mut o, g);
        for (k, e) in self.decls.iter().filter(|e| e.kind == Kind::Patch).enumerate() {
            o.files.push(Output {
                path: format!("patches/patch-{k}.json"),
                file: OutputFile::Bytes(e.def.clone().into()),
            });
        }
        self.place_patches(&mut o);
        self.change_patches(&mut o);
        self.rails_patches(&mut o);
        self.anchor_patches(&mut o, &routines);
        self.walk_patches(&mut o, &routines);
        self.schedule_patches(&mut o, &routines, &schedules);
        self.flags_patch(&mut o, g);
        self.pack_specs(&mut o, &routines, &schedules);
        self.tree_specs(&mut o);
        self.assets(&mut o);
        if let Some(p) = pouch {
            o.emit("patches/pouch.json", p);
        }
        let mut files = o.files;
        files.push(Output { path: "plan.json".to_owned(), file: OutputFile::Bytes(self.plan().into_bytes()) });
        Ok(files)
    }

    /// The game model a declaration's "model" names, if any: `(project, fmdb, a game model's)`.
    fn model_of_decl(&self, o: &Out<'_>, d: &Json) -> Option<(String, String, bool)> {
        let m = str_field(d, "model")?;
        Some(match o.models.iter().find(|(of, _)| *of == m) {
            Some((_, g)) => (g.project.clone(), g.fmdb.clone(), true),
            None => (m.to_owned(), m.to_owned(), false),
        })
    }

    /// The actor table's rows patch: each actor and item copying its row (and its overrides of it), each changed game
    /// actor's row's paths set.
    fn rows_patch(&self, o: &mut Out<'_>, target: &str, table: &str) {
        let mut b = Buf::default();
        let mut any = 0;
        b.s("{\"description\": \"the content stage: new actors' rows\", \"target\": ");
        b.js(target);
        b.s(", \"rows\": [");
        let actor_info = table == "ActorInfo";
        for e in &self.decls {
            let project = format!("{}_{}", self.word, e.id);
            let skin = e.json.get("skin").is_some();
            let model = self.model_of_decl(o, &e.json);
            if e.kind == Kind::ChangeActor {
                // (a changed game actor: its own row's paths set, its model's names first)
                let set = e.json.get("rows").and_then(|r| r.get(table));
                let model = model.filter(|_| actor_info);
                let skin = actor_info && skin;
                let project_name = match &model {
                    Some((p, _, _)) => Some(p.as_str()),
                    None if skin => Some(project.as_str()),
                    None => None,
                };
                let fixed = [("ModelProjectName", project_name), ("FmdbName", model.as_ref().map(|m| m.1.as_str()))];
                for (field, value) in fixed {
                    let Some(value) = value else { continue };
                    b.sep(&mut any, ",");
                    b.s("\n  {\"op\": \"set\", \"key\": ");
                    b.js(&e.name);
                    b.s(&format!(", \"path\": \"{field}\", \"value\": "));
                    b.js(value);
                    b.s("}");
                }
                for (k, v) in set.and_then(Json::as_object).unwrap_or_default() {
                    // (the model's names win)
                    if ((model.is_some() || skin) && k == "ModelProjectName") || (model.is_some() && k == "FmdbName") {
                        continue;
                    }
                    b.sep(&mut any, ",");
                    b.s("\n  {\"op\": \"set\", \"key\": ");
                    b.js(&e.name);
                    b.s(", \"path\": ");
                    b.js(k);
                    b.s(", \"value\": ");
                    b.s(e.raw(v));
                    b.s("}");
                }
                continue;
            }
            if !e.kind.is_actor() {
                continue;
            }
            let pouch = table == "PouchActorInfo";
            if pouch && e.kind != Kind::Item {
                continue;
            }
            let rows = e.json.get("rows");
            let set = match e.json.get("pouch") {
                Some(p) if pouch => Some(p),
                _ => rows.and_then(|r| r.get(table)),
            };
            b.sep(&mut any, ",");
            b.s("\n  {\"op\": \"add\", \"key\": ");
            b.js(&e.name);
            b.s(", \"from\": ");
            b.js(str_field(&e.json, "from").unwrap_or_default());
            if set.is_some() || ((model.is_some() || skin) && actor_info) {
                b.s(", \"set\": {");
                let mut n = 0;
                if let (Some((p, f, _)), true) = (&model, actor_info) {
                    // (the row says the model too: its project and file)
                    b.s("\"ModelProjectName\": ");
                    b.js(p);
                    b.s(", \"FmdbName\": ");
                    b.js(f);
                    n = 2;
                } else if skin && actor_info {
                    b.s("\"ModelProjectName\": ");
                    b.js(&project);
                    n = 1;
                }
                for (k, v) in set.and_then(Json::as_object).unwrap_or_default() {
                    if model.is_some() && actor_info && (k == "ModelProjectName" || k == "FmdbName") {
                        continue;
                    }
                    if skin && actor_info && k == "ModelProjectName" {
                        continue;
                    }
                    if n > 0 {
                        b.s(", ");
                    }
                    n += 1;
                    b.js(k);
                    b.s(": ");
                    b.s(e.raw(v));
                }
                b.s("}");
            }
            b.s("}");
        }
        b.s("\n]}\n");
        if any > 0 {
            o.emit(format!("patches/rows-{table}.json"), b);
        }
    }

    /// One texts patch for each archive and message file the texts name.
    fn texts_patches(&self, o: &mut Out<'_>, g: &Game<'_>) {
        const POUCH: &str = "ActorMsg/PouchContent.msbt";
        // (the message files the texts name, the items' first, each once)
        let mut files: Vec<&str> = Vec::new();
        for e in &self.decls {
            let f = match e.kind {
                Kind::Item => Some(POUCH),
                Kind::Text => str_field(&e.json, "file"),
                Kind::Messages => Some(e.name.as_str()),
                _ => None,
            };
            if let Some(f) = f
                && !files.contains(&f)
            {
                files.push(f);
            }
        }
        for archive in g.mals {
            for (fi, file) in files.iter().enumerate() {
                let mut b = Buf::default();
                let mut any = 0;
                b.s("{\"description\": \"the content stage: texts\", \"target\": ");
                b.js(archive);
                b.s(", \"file\": ");
                b.js(file);
                // (one of the mod's own message files: made in the archive)
                if self.decls.iter().any(|e| e.kind == Kind::Messages && e.name == *file) {
                    b.s(", \"create\": true");
                }
                b.s(", \"texts\": [");
                let mut op = |b: &mut Buf, label: &str, v: Option<&Json>| {
                    if let Some(t) = text_for(v, archive, &self.lang) {
                        b.sep(&mut any, ",");
                        b.s("\n  {\"op\": \"set\", \"label\": ");
                        b.js(label);
                        b.s(", \"text\": ");
                        b.js(t);
                        b.s("}");
                    }
                };
                for e in &self.decls {
                    if e.kind == Kind::Item && *file == POUCH {
                        let (name, desc) = (e.json.get("name"), e.json.get("description"));
                        let get = e.json.get("getMessage").or(name);
                        op(&mut b, &format!("{}_Name", e.name), name);
                        op(&mut b, &format!("{}_Caption", e.name), desc);
                        op(&mut b, &format!("{}_GetCaption", e.name), desc);
                        op(&mut b, &format!("{}_GetMessage", e.name), get);
                    } else if e.kind == Kind::Text && str_field(&e.json, "file") == Some(*file) {
                        op(&mut b, str_field(&e.json, "label").unwrap_or_default(), e.json.get("text"));
                    } else if e.kind == Kind::Messages && e.name == *file {
                        for (k, m) in e.json.get("labels").and_then(Json::as_object).unwrap_or_default() {
                            op(&mut b, k, Some(m));
                        }
                    }
                }
                b.s("\n]}\n");
                if any > 0 {
                    let code = &lang_keys(archive, "")[0];
                    o.emit(format!("patches/texts-{code}-{fi}.json"), b);
                }
            }
        }
    }

    /// The new placements: a patch of add ops for each map file they go into, in their order.
    fn place_patches(&self, o: &mut Out<'_>) {
        // (each map file the placements go into, once, in their order: a child's, then an adult's)
        let files_of = |e: &Decl| -> Vec<String> {
            let (age, layer) = (str_field(&e.json, "age"), str_field(&e.json, "layer"));
            let map = str_field(&e.json, "map").unwrap_or_default();
            let mut v = Vec::new();
            if age != Some("adult") {
                v.push(place_file(map, false, layer));
            }
            if age != Some("child") {
                v.push(place_file(map, true, layer));
            }
            v
        };
        let mut files: Vec<String> = Vec::new();
        for e in self.decls.iter().filter(|e| e.kind == Kind::Place) {
            for f in files_of(e) {
                if !files.contains(&f) {
                    files.push(f);
                }
            }
        }
        for (fi, file) in files.iter().enumerate() {
            let mut b = Buf::default();
            let mut any = 0;
            b.s("{\"description\": \"the content stage: placements\", \"target\": ");
            b.js(file);
            b.s(", \"placements\": [");
            for e in self.decls.iter().filter(|e| e.kind == Kind::Place && files_of(e).contains(file)) {
                let t = numbers(e.json.get("position"), 1.0, 0.0);
                let r = numbers(e.json.get("rotation"), PI / 180.0, 0.0);
                let s = numbers(e.json.get("scale"), 1.0, 1.0);
                let srt = [s[0], s[1], s[2], r[0], r[1], r[2], t[0], t[1], t[2]];
                b.sep(&mut any, ",");
                b.s(&format!(
                    "\n  {{\"op\": \"add\", \"hash\": \"0x{:016x}\", \"value\": {{\"Gyaml\": ",
                    place_hash(&self.mod_id, file, &e.id)
                ));
                b.js(str_field(&e.json, "actor").unwrap_or_default());
                b.s(&format!(", \"SRTHash\": {}, \"Translate\": {}", srt_hash(&srt), triple(&t)));
                if e.json.get("rotation").is_some() {
                    b.s(&format!(", \"Rotate\": {}", triple(&r)));
                }
                if e.json.get("scale").is_some() {
                    b.s(&format!(", \"Scale\": {}", triple(&s)));
                }
                if let Some(p) = e.json.get("params").filter(|p| count(p) > 0) {
                    b.s(", \"Dynamic\": ");
                    b.s(e.raw(p));
                }
                b.s("}}");
            }
            b.s("\n]}\n");
            if any > 0 {
                o.emit(format!("patches/place-{fi}.json"), b);
            }
        }
    }

    /// The changes of the game's placements: a patch of set ops for each map file they change, in their order.
    fn change_patches(&self, o: &mut Out<'_>) {
        let mut files: Vec<&str> = Vec::new();
        for e in self.decls.iter().filter(|e| e.kind == Kind::Change) {
            let f = str_field(&e.json, "file").unwrap_or_default();
            if !files.contains(&f) {
                files.push(f);
            }
        }
        for (fi, file) in files.iter().enumerate() {
            let mut b = Buf::default();
            let mut any = 0;
            b.s("{\"description\": \"the content stage: changed placements\", \"target\": ");
            b.js(file);
            b.s(", \"placements\": [");
            for e in self.decls.iter().filter(|e| e.kind == Kind::Change && str_field(&e.json, "file") == Some(*file)) {
                if let Some(actor) = e.json.get("actor") {
                    b.sep(&mut any, ",");
                    b.s(&format!("\n  {{\"op\": \"set\", \"hash\": \"{}\", \"path\": \"Gyaml\", \"value\": ", e.name));
                    b.s(e.raw(actor));
                    b.s("}");
                }
                for (k, v) in e.json.get("params").and_then(Json::as_object).unwrap_or_default() {
                    b.sep(&mut any, ",");
                    b.s(&format!(
                        "\n  {{\"op\": \"set\", \"hash\": \"{}\", \"path\": \"Dynamic/{k}\", \"value\": ",
                        e.name
                    ));
                    b.s(e.raw(v));
                    b.s("}");
                }
            }
            b.s("\n]}\n");
            if any > 0 {
                o.emit(format!("patches/change-{fi}.json"), b);
            }
        }
    }

    /// The mod's routines, in their order: each patrol and each schedule, with who walks it and what it does.
    fn routines(&self) -> Vec<Routine<'_>> {
        let mut out = Vec::new();
        for e in self.decls.iter().filter(|e| e.kind.is_routine()) {
            let actions = routine_actions(e.kind, &e.json);
            let rail = actions.iter().find_map(|a| a.walk);
            let file = if e.kind == Kind::Schedule {
                schedule_file(&e.json)
            } else {
                // (a patrol's: its path's, a path of one age)
                let path = rail.and_then(|r| self.decls.iter().find(|p| p.kind == Kind::Path && p.name == r));
                path.and_then(|p| path_files(&p.json).into_iter().next()).unwrap_or_default()
            };
            let placement = u64::from_str_radix(e.name.trim_start_matches("0x"), 16).unwrap_or(0);
            let actor = str_field(&e.json, "actor").unwrap_or_default();
            out.push(Routine { decl: e, actor, placement, file, rail, actions });
        }
        out
    }

    /// Each routine's actor's schedule as the player's game has it, once an actor (`(the routine's index, the
    /// schedule)`: a mod's own actor's is the game actor's it copies); and each routine's placement checked against
    /// the map's file where the game has it to read (a game's placement is there, and it is the actor's).
    fn routine_schedules(
        &self,
        g: &Game<'_>,
        routines: &[Routine<'_>],
    ) -> Result<Vec<(usize, GameSchedule)>, OutputError> {
        let mut out: Vec<(usize, GameSchedule)> = Vec::new();
        let mut maps: Vec<(&str, Result<Document, String>)> = Vec::new();
        for (i, r) in routines.iter().enumerate() {
            let fail =
                |why: String| OutputError::Patrol { kind: r.decl.kind.name(), placement: r.decl.name.clone(), why };
            let Some(files) = g.files else { return Err(fail("this build reads no game files".to_owned())) };
            let own = own_actor(self, r.actor);
            let place = own_place(self, &r.decl.name);
            let original = if let Some(place) = place {
                str_field(&place.json, "actor")
            } else if files.reads_files() {
                let at = maps.iter().position(|(f, _)| *f == r.file).unwrap_or_else(|| {
                    let read = match files.file(&r.file) {
                        None => Err(format!("the game has no map file {}", r.file)),
                        Some(b) => Document::read(&b).map_err(|e| format!("{} cannot be read: {e}", r.file)),
                    };
                    maps.push((&r.file, read));
                    maps.len() - 1
                });
                let map = maps[at].1.as_ref().map_err(|why| fail(why.clone()))?;
                let Some(actors) = map.root.as_ref().and_then(|r| r.get("Actors")).and_then(Node::as_array) else {
                    return Err(fail(format!("{} has no placements (no Actors list)", r.file)));
                };
                let placed = actors.iter().find(|a| match a.get("Hash") {
                    Some(&Node::UInt64(h)) => h == r.placement,
                    Some(&Node::Int64(h)) => h as u64 == r.placement,
                    _ => false,
                });
                let Some(placed) = placed else {
                    return Err(fail(format!("{} has no placement of that id", r.file)));
                };
                Some(placed.get("Gyaml").and_then(Node::text).unwrap_or_default())
            } else {
                None
            };
            if let Some(original) = original {
                // Changes apply after placements, in declaration order; parameter-only changes leave the actor alone.
                let is = self
                    .decls
                    .iter()
                    .rev()
                    .find_map(|e| {
                        (e.kind == Kind::Change
                            && str_field(&e.json, "file") == Some(r.file.as_str())
                            && e.name == r.decl.name)
                            .then(|| str_field(&e.json, "actor"))
                            .flatten()
                    })
                    .unwrap_or(original);
                if is != r.actor {
                    let how = if own.is_some() {
                        format!(": place {} with place(), or change this placement's actor to it", r.actor)
                    } else {
                        String::new()
                    };
                    return Err(fail(format!("the placement is {is}, not {}{how}", r.actor)));
                }
            }
            let game_actor = own.and_then(|a| str_field(&a.json, "from")).unwrap_or(r.actor);
            // (a run: the actor's own clip of it. A mod's actor with animations of its own may bring one)
            let own_clips = own.is_some_and(|a| a.json.get("animations").is_some());
            if r.actions.iter().any(|a| a.run) && !own_clips && !files.runs(game_actor).map_err(fail)? {
                return Err(fail(format!(
                    "{game_actor} has no run (its animations have no {} clip): leave gait out for its walk",
                    RUN_CLIPS[0]
                )));
            }
            if !out.iter().any(|(k, _)| routines[*k].actor == r.actor) {
                out.push((i, files.schedule_of(game_actor).map_err(fail)?));
            }
        }
        Ok(out)
    }

    /// The new rails: a patch of add ops for each map file the paths go into, each path the game's Guide rail through
    /// its points ([`curve::rail`]), a point's stop written as the game's rails have one (its wait in frames, its
    /// animation, and the way it faces as the point's rotation).
    fn rails_patches(&self, o: &mut Out<'_>) {
        let mut files: Vec<String> = Vec::new();
        for e in self.decls.iter().filter(|e| e.kind == Kind::Path) {
            for f in path_files(&e.json) {
                if !files.contains(&f) {
                    files.push(f);
                }
            }
        }
        for (fi, file) in files.iter().enumerate() {
            let mut b = Buf::default();
            let mut any = 0;
            b.s("{\"description\": \"the content stage: paths\", \"target\": ");
            b.js(file);
            b.s(", \"rails\": [");
            for e in self.decls.iter().filter(|e| e.kind == Kind::Path && path_files(&e.json).contains(file)) {
                let rail = path_hash(&self.mod_id, file, &e.id);
                let closed = path_closed(&e.json);
                let smooth = str_field(&e.json, "curve") != Some("straight");
                let stops = path_stops(&e.json);
                b.sep(&mut any, ",");
                b.s(&format!(
                    "\n  {{\"op\": \"add\", \"hash\": \"0x{rail:016x}\", \"value\": {{\"Gyaml\": \"Guide\", \"Name\": \
                     \"Guide\", \"IsClosed\": {closed}, \"Points\": ["
                ));
                for (i, p) in curve::rail(&path_knots(&e.json), closed, smooth).iter().enumerate() {
                    b.s(if i > 0 { "," } else { "" });
                    b.s(&format!(
                        "\n    {{\"Gyaml\": \"Guide\", \"Hash\": \"0x{:016x}\", \"Translate\": {}",
                        path_point_hash(rail, i),
                        triple(&p.at)
                    ));
                    for (key, c) in [("Control0", p.control0), ("Control1", p.control1)] {
                        if let Some(c) = c {
                            b.s(&format!(", \"{key}\": {}", triple(&c)));
                        }
                    }
                    for (key, d) in [("PrevDistance", p.prev), ("NextDistance", p.next)] {
                        if let Some(d) = d {
                            b.s(&format!(", \"{key}\": {}", fmt_g9(d)));
                        }
                    }
                    if let Some(stop) = stops.get(i).copied().flatten() {
                        if let Some(face) = stop.face {
                            b.s(&format!(", \"Rotate\": {}", triple(&[0.0, face * PI / 180.0, 0.0])));
                        }
                        b.s(", \"Dynamic\": {");
                        if stop.face.is_some() {
                            b.s("\"IsAdjustPosAndDirToPoint\": true, ");
                        }
                        if let Some(animation) = stop.animation {
                            b.s("\"WaitASKeyName\": ");
                            b.js(animation);
                            b.s(", ");
                        }
                        b.s(&format!("\"WaitFrame\": {}}}", fmt_g9(stop.wait * WAIT_FRAMES)));
                    }
                    b.s("}");
                }
                b.s("]}}");
            }
            b.s("\n]}\n");
            if any > 0 {
                o.emit(format!("patches/rails-{fi}.json"), b);
            }
        }
    }

    /// The map files the routines are in, each once, in the routines' order.
    fn routine_files<'r>(routines: &'r [Routine<'_>]) -> Vec<&'r str> {
        let mut files: Vec<&str> = Vec::new();
        for r in routines {
            if !files.contains(&r.file.as_str()) {
                files.push(&r.file);
            }
        }
        files
    }

    /// The places the schedules go to: a patch for each map file that adds each as a placement of the game's own kind
    /// for it (`AnchorAction<n>`, the place the schedule's `Action<n>` goes to), turned the way the walker stands.
    fn anchor_patches(&self, o: &mut Out<'_>, routines: &[Routine<'_>]) {
        for (fi, file) in Self::routine_files(routines).iter().enumerate() {
            let mut b = Buf::default();
            let mut any = 0;
            b.s("{\"description\": \"the content stage: the places schedules go to\", \"target\": ");
            b.js(file);
            b.s(", \"placements\": [");
            for r in routines.iter().filter(|r| r.file == *file) {
                for (n, a) in r.places() {
                    let Some(at) = a.go else { continue };
                    let turn = [0.0, a.face.unwrap_or(0.0) * PI / 180.0, 0.0];
                    let srt = [1.0, 1.0, 1.0, turn[0], turn[1], turn[2], at[0], at[1], at[2]];
                    b.sep(&mut any, ",");
                    b.s(&format!(
                        "\n  {{\"op\": \"add\", \"hash\": \"0x{:016x}\", \"value\": {{\"Gyaml\": \"AnchorAction{n}\", \
                         \"SRTHash\": {}, \"Translate\": {}",
                        anchor_hash(&self.mod_id, file, r.placement, n),
                        srt_hash(&srt),
                        triple(&at)
                    ));
                    if a.face.is_some() {
                        b.s(&format!(", \"Rotate\": {}", triple(&turn)));
                    }
                    b.s("}}");
                }
            }
            b.s("\n]}\n");
            if any > 0 {
                o.emit(format!("patches/anchors-{fi}.json"), b);
            }
        }
    }

    /// The routines' placements: a patch for each map file, each placement made to follow its path's rail and linked
    /// to each place it goes to (the patch applier writes its Rails, Links and MoveRadius from the file as it is).
    fn walk_patches(&self, o: &mut Out<'_>, routines: &[Routine<'_>]) {
        for (fi, file) in Self::routine_files(routines).iter().enumerate() {
            let mut b = Buf::default();
            let mut any = 0;
            b.s("{\"description\": \"the content stage: patrols and schedules\", \"target\": ");
            b.js(file);
            b.s(", \"placements\": [");
            for r in routines.iter().filter(|r| r.file == *file) {
                if let Some(rail) = r.rail {
                    b.sep(&mut any, ",");
                    b.s(&format!("\n  {{\"op\": \"set\", \"hash\": \"{}\", \"rail\": \"{rail}\"}}", r.decl.name));
                }
                for (n, _) in r.places() {
                    b.sep(&mut any, ",");
                    b.s(&format!(
                        "\n  {{\"op\": \"set\", \"hash\": \"{}\", \"connection\": \"0x{:016x}\"}}",
                        r.decl.name,
                        anchor_hash(&self.mod_id, file, r.placement, n)
                    ));
                }
            }
            b.s("\n]}\n");
            if any > 0 {
                o.emit(format!("patches/walk-{fi}.json"), b);
            }
        }
    }

    /// A routine as the ops of its actor's schedule file: its actions in place of the file's, each the game's own
    /// action of its kind (a walk along the rail the placement names: `Wander1`; a place gone to: `Action<n>`, to the
    /// anchor of that number the placement is linked to). One action holds at every hour (`Always`); several each
    /// start at their hour (`Free`, the game's own for a day of many). The names are written as the game's files
    /// have them: the 32-bit hash of each, a uint.
    ///
    /// The same actions go into the default schedule and into each schedule the story's flags turn on, and nothing
    /// else of them is touched: a schedule's `EventEntry` is what the character says when talked to in that state
    /// of the story, and the default's is often not one the player's save can play (a talk of a group that gathers
    /// only by the game's own actions), so a routine that left only the default made a character nobody can talk
    /// to.
    fn schedule_ops(r: &Routine<'_>, s: &GameSchedule) -> Vec<String> {
        let many = r.actions.len() > 1;
        let mut place = 0;
        let mut slots = Vec::new();
        let mut typed: Vec<(usize, &str, u32)> = Vec::new();
        for (i, a) in r.actions.iter().enumerate() {
            let run = if a.run { "\"MovingAS\": \"Run\", " } else { "" };
            let kind = if a.go.is_some() {
                place += 1;
                let mut b = Buf::default();
                b.s("{\"Setting\": {");
                if let Some(animation) = a.animation {
                    b.s("\"ArrivalAS\": ");
                    b.js(animation);
                    b.s(", ");
                }
                if a.face.is_some() {
                    b.s("\"IsAlignmentWaitPosition\": true, ");
                }
                b.s(&format!("{run}\"IsTurnToTargetFromVeryClose\": false}}}}"));
                slots.push(String::from_utf8_lossy(&b.0).into_owned());
                format!("Action{place}")
            } else {
                slots.push(format!(
                    "{{\"Setting\": {{\"IsTurnToTargetFromVeryClose\": false, {run}\"WaitMovePostTalkTime\": 0}}}}"
                ));
                SCHEDULE_WANDER.to_owned()
            };
            let division = if many { SCHEDULE_FREE } else { SCHEDULE_ALWAYS };
            typed.push((i, "ActionTimeDivision", crate::patch::flag_hash(division.as_bytes())));
            typed.push((i, "ActionType", crate::patch::flag_hash(kind.as_bytes())));
            if let Some((hour, minute)) = a.at.filter(|_| many) {
                typed.push((i, "StartTime", hour));
                typed.push((i, "StartTime_Minutes", minute));
            }
        }
        let slots = slots.join(", ");
        let mut ops: Vec<String> = Vec::new();
        // (each schedule of the file: the default, then the story's in their order; `Some(has actions)`, or `None`
        // for a default the file lacks)
        let mut each: Vec<(String, Option<bool>)> =
            vec![("DefaultSchedule".to_owned(), s.default.then_some(s.actions))];
        each.extend(s.conditional.iter().enumerate().map(|(n, has)| (format!("ConditionalSchedule/{n}"), Some(*has))));
        for (at, has) in each {
            let (op, path, value) = match has {
                None => ("add", at.clone(), format!("{{\"ActionSchedule\": [{slots}]}}")),
                Some(false) => ("add", format!("{at}/ActionSchedule"), format!("[{slots}]")),
                Some(true) => ("set", format!("{at}/ActionSchedule"), format!("[{slots}]")),
            };
            ops.push(format!("{{\"op\": \"{op}\", \"path\": \"{path}\", \"value\": {value}}}"));
            for (i, key, value) in &typed {
                ops.push(format!(
                    "{{\"op\": \"add\", \"path\": \"{at}/ActionSchedule/{i}/{key}\", \"value\": {value}, \
                     \"type\": \"uint\"}}"
                ));
            }
        }
        ops
    }

    /// Each of the game's actors with a routine: a keys patch of its schedule file ([`Content::schedule_ops`]). A
    /// mod's own actor's schedule is a component of its pack ([`Content::pack_specs`]).
    fn schedule_patches(&self, o: &mut Out<'_>, routines: &[Routine<'_>], schedules: &[(usize, GameSchedule)]) {
        let mut k = 0;
        for (i, s) in schedules {
            let r = &routines[*i];
            if own_actor(self, r.actor).is_some() {
                continue;
            }
            let mut b = Buf::default();
            b.s(&format!(
                "{{\"description\": \"the content stage: the {} of {}\", \"target\": ",
                r.decl.kind.name(),
                r.actor
            ));
            b.js(&s.file);
            b.s(", \"ops\": [");
            for (n, op) in Self::schedule_ops(r, s).iter().enumerate() {
                b.s(if n > 0 { ",\n  " } else { "\n  " });
                b.s(op);
            }
            b.s("\n]}\n");
            o.emit(format!("patches/schedule-{k}.json"), b);
            k += 1;
        }
    }

    /// The flag list's patch: each flag added.
    fn flags_patch(&self, o: &mut Out<'_>, g: &Game<'_>) {
        let Some(list) = g.game_data_list else { return };
        let mut b = Buf::default();
        let mut any = 0;
        b.s("{\"description\": \"the content stage: new flags\", \"target\": ");
        b.js(list);
        b.s(", \"flags\": [");
        for e in self.decls.iter().filter(|e| e.kind == Kind::Flag) {
            if str_field(&e.json, "kind") == Some("bool64") {
                // (a placement's done flag: a key for each map file it is placed in, as place_patches places it, a
                // child's and an adult's of age "both")
                let Some(pl) = self.decls.iter().find(|p| p.kind == Kind::Place && p.id == e.id) else { continue };
                let (age, layer) = (str_field(&pl.json, "age"), str_field(&pl.json, "layer"));
                let map = str_field(&pl.json, "map").unwrap_or_default();
                for adult in [false, true] {
                    if (adult && age == Some("child")) || (!adult && age == Some("adult")) {
                        continue;
                    }
                    let key = format!("0x{:016x}", place_hash(&self.mod_id, &place_file(map, adult, layer), &pl.id));
                    b.s(if any > 0 { ",\n  " } else { "\n  " });
                    any += 1;
                    flag_op(&mut b, e.src(), &key);
                }
                continue;
            }
            b.s(if any > 0 { ",\n  " } else { "\n  " });
            any += 1;
            flag_op(&mut b, e.src(), &e.name);
        }
        b.s("\n]}\n");
        if any > 0 {
            o.emit("patches/flags.json", b);
        }
    }

    /// A tree of the mod's whose name the value is (a component's value that names a tree: content.tree's result).
    fn tree_named(&self, v: &Json) -> Option<&Decl> {
        let s = v.as_str()?;
        self.decls.iter().find(|e| e.kind == Kind::Tree && e.name == s)
    }

    /// A component change's value: as written, a tree's name made the reference the game reads
    /// (`"Work/AI/Root/<name>.ain"`).
    fn put_value(&self, b: &mut Buf, e: &Decl, v: &Json) {
        match self.tree_named(v) {
            Some(t) => b.s(&format!("\"Work/AI/Root/{}.ain\"", t.name)),
            None => b.s(e.raw(v)),
        }
    }

    /// Each new or changed actor's pack spec (`packs/<name>.txt`) and its component patches.
    fn pack_specs(&self, o: &mut Out<'_>, routines: &[Routine<'_>], schedules: &[(usize, GameSchedule)]) {
        for e in self.decls.iter().filter(|e| e.kind.packed()) {
            self.pack_spec(o, e, routines, schedules);
        }
    }

    /// One new or changed actor's pack spec and its component patches, emitted in the spec's order.
    fn pack_spec(&self, o: &mut Out<'_>, e: &Decl, routines: &[Routine<'_>], schedules: &[(usize, GameSchedule)]) {
        // (a changed game actor: its name and from the same, the pack builder's sign to change it in place)
        let from =
            if e.kind == Kind::ChangeActor { e.name.as_str() } else { str_field(&e.json, "from").unwrap_or_default() };
        let mut spec = format!("claysong content pack 1\nname {}\nfrom {from}\n", e.name);
        let model = self.model_of_decl(o, &e.json);
        let skin = e.json.get("skin").and_then(Json::as_object);
        let (mi, trees) = self.component_patches(o, e, &mut spec, model.is_some() || skin.is_some());
        // (a routine of this actor's: its schedule a component of its own, a copy of the file the actor it
        // copies names, changed; the pack builder takes that file from the RomFS where the pack has none)
        let routine = schedules.iter().map(|(i, s)| (&routines[*i], s)).find(|(r, _)| r.actor == e.name);
        if let Some((routine, schedule)) = routine.filter(|_| e.kind.is_actor()) {
            schedule_patch(o, e, &mut spec, routine, schedule);
        }
        for a in e.json.get("add").and_then(Json::as_array).unwrap_or_default() {
            let r = str_field(a, "ref").unwrap_or_default();
            match str_field(a, "file") {
                Some(file) => spec.push_str(&format!("add-file {r} {file}\n")),
                None => spec.push_str(&format!("add-from {r} {}\n", str_field(a, "from").unwrap_or_default())),
            }
        }
        for r in e.json.get("remove").and_then(Json::as_array).unwrap_or_default() {
            spec.push_str(&format!("remove {}\n", r.as_str().unwrap_or_default()));
        }
        // (each tree a component names, made into the pack: its changes, its member)
        for t in &trees {
            spec.push_str(&format!("tree {} trees/{}.json AI/{}.ainb\n", t.id, t.name, t.name));
        }
        if let Some((mp, mf, game)) = &model {
            self.model_patch(o, e, &mut spec, (mp.as_str(), mf.as_str(), *game), mi);
        }
        if let Some(anims) = e.json.get("animations").and_then(Json::as_array) {
            self.animation_patch(o, e, &mut spec, anims);
        }
        if let Some(skin) = skin {
            self.skin_patch(o, e, &mut spec, skin, mi);
        }
        o.emit(format!("packs/{}.txt", e.name), Buf(spec.into_bytes()));
    }

    /// The patches of an actor's "params" and "components" (each one's spec line, then its patch), but for the
    /// ModelInfo component when the actor has a model or a skin (`model_info_later`): that one's changes, and the
    /// trees the values name (at most 64).
    fn component_patches<'d>(
        &'d self,
        o: &mut Out<'_>,
        e: &'d Decl,
        spec: &mut String,
        model_info_later: bool,
    ) -> (Option<&'d Json>, Vec<&'d Decl>) {
        // (the ModelInfo component's changes, written with the model's names)
        let mut mi: Option<&Json> = None;
        let mut trees: Vec<&Decl> = Vec::new();
        for (l, list) in ["params", "components"].into_iter().enumerate() {
            for (key, m) in e.json.get(list).and_then(Json::as_object).unwrap_or_default() {
                // (params name the reference with "Ref" added when it is left out; components as written, the
                // pack builder trying it then with "Ref")
                let r = if l == 0 && !key.ends_with("Ref") { format!("{key}Ref") } else { key.clone() };
                if model_info_later && ref_stem(key) == "ModelInfo" {
                    mi = Some(m);
                    continue;
                }
                spec.push_str(&format!("component {r} packs/{}/{r}.json\n", e.name));
                let mut p = Buf::default();
                p.s("{\"target\": \"component\", \"ops\": [");
                let mut n = 0;
                for (k, v) in m.as_object().unwrap_or_default() {
                    p.sep(&mut n, ",");
                    p.s("\n  {\"op\": \"set\", \"path\": ");
                    p.js(k);
                    p.s(", \"value\": ");
                    self.put_value(&mut p, e, v);
                    p.s("}");
                    if let Some(t) = self.tree_named(v)
                        && !trees.iter().any(|x| std::ptr::eq(*x, t))
                        && trees.len() < 64
                    {
                        trees.push(t);
                    }
                }
                p.s("\n]}\n");
                if n > 0 {
                    o.emit(format!("packs/{}/{r}.json", e.name), p);
                }
            }
        }
        (mi, trees)
    }

    /// The ModelInfo component of an actor's model: its model names, and the params' changes of it.
    fn model_patch(
        &self,
        o: &mut Out<'_>,
        e: &Decl,
        spec: &mut String,
        (mp, mf, game): (&str, &str, bool),
        mi: Option<&Json>,
    ) {
        let how = if game { "game-model" } else { "model" };
        spec.push_str(&format!("component ModelInfoRef packs/{}/ModelInfoRef.json\n{how} {mp} {mf}\n", e.name));
        let mut p = Buf::default();
        p.s("{\"target\": \"component\", \"ops\": [\n  {\"op\": \"set\", \"path\": \"ModelProjectName\", \"value\": ");
        p.js(mp);
        p.s("},\n  {\"op\": \"set\", \"path\": \"FmdbName\", \"value\": ");
        p.js(mf);
        p.s("}");
        self.model_info_ops(&mut p, e, mi);
        o.emit(format!("packs/{}/ModelInfoRef.json", e.name), p);
    }

    /// The Animation component's AnimationResources: each file's project, the first ones in their order.
    fn animation_patch(&self, o: &mut Out<'_>, e: &Decl, spec: &mut String, anims: &[Json]) {
        spec.push_str(&format!("component AnimationRef packs/{}/AnimationRef.json\n", e.name));
        let mut p = Buf::default();
        p.s("{\"target\": \"component\", \"ops\": [");
        let mut first = 0;
        for (k, m) in anims.iter().enumerate() {
            let path = if anim_last(m) {
                "AnimationResources/-".to_owned()
            } else {
                first += 1;
                format!("AnimationResources/{}", first - 1)
            };
            p.s(if k > 0 { "," } else { "" });
            p.s(&format!(
                "\n  {{\"op\": \"add\", \"path\": \"{path}\", \"value\": {{\"ModelProjectName\": \"{}_{}_A{k}\"}}}}",
                self.word, e.id
            ));
            spec.push_str(&format!("anim Model/{}_{}_A{k}.anim.bfres.zs\n", self.word, e.id));
        }
        p.s("\n]}\n");
        o.emit(format!("packs/{}/AnimationRef.json", e.name), p);
    }

    /// A skin's ModelInfo component: its project, the params' changes of it, and each texture's image.
    fn skin_patch(&self, o: &mut Out<'_>, e: &Decl, spec: &mut String, skin: &[(String, Json)], mi: Option<&Json>) {
        let project = format!("{}_{}", self.word, e.id);
        spec.push_str(&format!("component ModelInfoRef packs/{}/ModelInfoRef.json\nskin-model {project}\n", e.name));
        for (k, (texture, m)) in skin.iter().enumerate() {
            spec.push_str(&format!("skin {texture} {} skins/{}/{k}.png\n", skin_format(m), e.name));
        }
        let mut p = Buf::default();
        p.s("{\"target\": \"component\", \"ops\": [\n  {\"op\": \"set\", \"path\": \"ModelProjectName\", \"value\": ");
        p.js(&project);
        p.s("}");
        self.model_info_ops(&mut p, e, mi);
        o.emit(format!("packs/{}/ModelInfoRef.json", e.name), p);
    }

    /// The params' changes of the ModelInfo component, after its model's names, and the patch's end.
    fn model_info_ops(&self, p: &mut Buf, e: &Decl, mi: Option<&Json>) {
        for (k, v) in mi.and_then(Json::as_object).unwrap_or_default() {
            p.s(",\n  {\"op\": \"set\", \"path\": ");
            p.js(k);
            p.s(", \"value\": ");
            self.put_value(p, e, v);
            p.s("}");
        }
        p.s("\n]}\n");
    }

    /// Each tree's changes (`trees/<name>.json`), for the packs of the actors that name it.
    fn tree_specs(&self, o: &mut Out<'_>) {
        for e in self.decls.iter().filter(|e| e.kind == Kind::Tree) {
            let mut b = Buf::default();
            b.s("{\"tree\": 1, \"name\": ");
            b.js(&e.name);
            b.s(", \"from\": ");
            b.js(str_field(&e.json, "from").unwrap_or_default());
            if let Some(add) = e.json.get("add").filter(|a| count(a) > 0) {
                b.s(", \"add\": ");
                b.s(e.raw(add));
            }
            b.s(", \"patch\": ");
            b.s(e.json.get("patch").map_or("[]", |p| e.raw(p)));
            b.s("}\n");
            o.emit(format!("trees/{}.json", e.name), b);
        }
    }

    /// The mod's own files the outputs copy (or make by a recipe).
    fn assets(&self, o: &mut Out<'_>) {
        for e in &self.decls {
            if e.kind.packed() {
                // (a skin's images, for the pack's step)
                for (k, (_, m)) in e.json.get("skin").and_then(Json::as_object).unwrap_or_default().iter().enumerate() {
                    o.copy(format!("skins/{}/{k}.png", e.name), skin_file(m).unwrap_or_default());
                }
                // (a plain .anim.bfres made a frame: "zs:<file>")
                for (k, m) in e.json.get("animations").and_then(Json::as_array).unwrap_or_default().iter().enumerate() {
                    let f = anim_file(m).unwrap_or_default();
                    let from = if f.ends_with(".zs") { f.to_owned() } else { format!("zs:{f}") };
                    o.copy(format!("romfs/Model/{}_{}_A{k}.anim.bfres.zs", self.word, e.id), from);
                }
            }
            match e.kind {
                Kind::Sound => {
                    // (the mod's sound made the game's stream: "bwav:<loop>:<file>")
                    o.copy(format!("romfs/Sound/Resource/Stream/{}.bwav", e.name), sound_from(e));
                }
                Kind::Item => {
                    if let Some(icon) = e.json.get("icon") {
                        // (the icon and its shadow, each a PNG made a BNTX named as its file)
                        let (main, shadow) = (icon_file(icon, false), icon_file(icon, true));
                        o.copy(
                            format!("romfs/UI/Tex/Icon/{}.bntx.zs", e.name),
                            format!("bntx:bc7-srgb:{}", main.unwrap_or_default()),
                        );
                        o.copy(
                            format!("romfs/UI/Tex/IconSh/{}_Sh.bntx.zs", e.name),
                            format!("bntx:bc7-srgb:{}", shadow.unwrap_or_default()),
                        );
                    }
                }
                Kind::Model => {
                    o.copy(
                        format!("romfs/Model/{0}.{0}.bfres.zs", e.name),
                        str_field(&e.json, "file").unwrap_or_default(),
                    );
                    for t in e.json.get("textures").and_then(Json::as_array).unwrap_or_default() {
                        // (a PNG made a BNTX: "bntx:<format>:<file>")
                        let f = model_texture_file(t).unwrap_or_default();
                        let name = super::cut(texture_name_of(f), 250);
                        let from = if f.ends_with(".png") { model_png_from(t, f) } else { f.to_owned() };
                        o.copy(format!("romfs/Tex/{name}.bntx.zs"), from);
                    }
                }
                _ => {}
            }
        }
    }

    /// The pause menu's slots: each item's "slot" as an add to the actors of the slot that has its "with" (the table's
    /// lists of dictionaries, each with an "Actor" list of alternatives, the first holding an ActorShort of that name),
    /// a copy of that alternative with the item's name for its ActorShort (its strings and switches). `None` when no
    /// item has a slot.
    fn pouch_patch(&self, g: &Game<'_>) -> Result<Option<Buf>, OutputError> {
        let mut out = Buf::default();
        let mut table: Option<Node> = None;
        let mut any = 0;
        for e in self.decls.iter().filter(|e| e.kind == Kind::Item) {
            let Some(slot) = e.json.get("slot") else { continue };
            let independent = str_field(slot, "id");
            let with = str_field(slot, "with").or_else(|| str_field(&e.json, "from")).unwrap_or_default();
            if table.is_none() {
                let bytes = g.pouch_table.zip(g.files).and_then(|(t, f)| f.file(t));
                let root =
                    bytes.and_then(|b| Document::read(&b).ok()).and_then(|d| d.root).filter(|r| r.as_dict().is_some());
                let Some(root) = root else {
                    return Err(OutputError::NoPouchTable {
                        item: e.name.clone(),
                        table: g.pouch_table.unwrap_or("UI/Pouch/PouchTable").to_owned(),
                    });
                };
                table = Some(root);
                out.s("{\"description\": \"the content stage: pause-menu slots\", \"target\": ");
                out.js(g.pouch_table.unwrap_or_default());
                out.s(", \"ops\": [");
            }
            let root = table
                .as_ref()
                .and_then(Node::as_dict)
                .ok_or_else(|| OutputError::NoSlot { item: e.name.clone(), with: with.to_owned() })?;
            // (the table's lists in their keys' order, each slot, each alternative)
            let found = root.iter().find_map(|(list, arr)| {
                if independent.is_some() && list != b"ItemArray" {
                    return None;
                }
                arr.as_array()?.iter().enumerate().find_map(|(s, sl)| {
                    let alts = sl.get("Actor")?.as_array()?;
                    alts.iter()
                        .find(|a| a.get("ActorShort").and_then(Node::as_bytes) == Some(with.as_bytes()))
                        .map(|a| (list, s, a))
                })
            });
            let Some((list, at, alt)) = found else {
                return Err(OutputError::NoSlot { item: e.name.clone(), with: with.to_owned() });
            };
            out.s(if any > 0 { ",\n  " } else { "\n  " });
            any += 1;
            out.s("{\"op\": \"add\", \"path\": \"");
            // (the list's key as a JSON pointer's part: ~0 a '~', ~1 a '/')
            for &ch in list {
                match ch {
                    b'~' => out.s("~0"),
                    b'/' => out.s("~1"),
                    c => out.0.push(c),
                }
            }
            if let Some(id) = independent {
                // Keep the native row indices and upgrade alternatives intact.
                // The shortcut can list the item before its pause pane exists.
                out.s("/-\", \"value\": {\"BtnName\": ");
                out.js(&format!("Pa_{}_{id}", self.word));
                out.s(", \"Actor\": [{\"ActorShort\": ");
                out.js(&e.name);
                if let Some(model) = alt.get("PouchActorShort").and_then(Node::as_bytes) {
                    out.s(", \"PouchActorShort\": ");
                    out.jstr(model);
                }
                out.s(", \"IsUsableAdult\": true, \"IsUsableChild\": true}]}}");
                continue;
            }
            out.s(&format!("/{at}/Actor/-\", \"value\": {{"));
            let mut f = 0;
            for (k, v) in alt.as_dict().map(|d| d.iter().collect::<Vec<_>>()).unwrap_or_default() {
                let name = k == b"ActorShort";
                if !name && !matches!(v, Node::String(_) | Node::Bool(_)) {
                    continue;
                }
                if f > 0 {
                    out.s(", ");
                }
                f += 1;
                out.jstr(k);
                out.s(": ");
                match v {
                    _ if name => out.js(&e.name),
                    Node::String(s) => out.jstr(s),
                    Node::Bool(b) => out.s(if *b { "true" } else { "false" }),
                    _ => {}
                }
            }
            out.s("}}");
        }
        if any == 0 {
            return Ok(None);
        }
        out.s("\n]}\n");
        Ok(Some(out))
    }
}

/// A routine's schedule as an actor's own AIScheduleRef component: its spec line and its patch.
fn schedule_patch(o: &mut Out<'_>, e: &Decl, spec: &mut String, routine: &Routine<'_>, schedule: &GameSchedule) {
    spec.push_str(&format!("component AIScheduleRef packs/{}/AIScheduleRef.json\n", e.name));
    let mut p = Buf::default();
    p.s("{\"target\": \"component\", \"ops\": [");
    for (n, op) in Content::schedule_ops(routine, schedule).iter().enumerate() {
        p.s(if n > 0 { ",\n  " } else { "\n  " });
        p.s(op);
    }
    p.s("\n]}\n");
    o.emit(format!("packs/{}/AIScheduleRef.json", e.name), p);
}

/// A patrol or a schedule: who walks, in which map file, and what it does through the day.
struct Routine<'a> {
    /// Its declaration, named by the placement's id.
    decl: &'a Decl,
    /// The actor placed there: the game's, or the mod's own (its game name).
    actor: &'a str,
    /// The placement's id.
    placement: u64,
    /// The map file of the placement, the rail and the places gone to.
    file: String,
    /// The path walked (its id, its rail's), if any action walks.
    rail: Option<&'a str>,
    /// Its actions, in their order.
    actions: Vec<Action<'a>>,
}

impl<'a> Routine<'a> {
    /// The actions that go to a place, each with its number among them from 1: the number of its anchor
    /// (`AnchorAction<n>`) and of the schedule's action that goes there (`Action<n>`).
    fn places(&self) -> impl Iterator<Item = (usize, &Action<'a>)> {
        self.actions.iter().filter(|a| a.go.is_some()).enumerate().map(|(k, a)| (k + 1, a))
    }
}

/// The schedule's time division that holds at every hour, as the game's schedules name it (its hash is what the
/// file has: 3710534274).
const SCHEDULE_ALWAYS: &str = "Always";
/// The time division of a day of several actions, each from its start time (2456755292).
const SCHEDULE_FREE: &str = "Free";
/// The schedule's action of walking the Guide rail the placement names (1644798398).
const SCHEDULE_WANDER: &str = "Wander1";

/// How a model's PNG texture is made (the output's recipe `bntx:<format>:<file>`): bc7 or rgba8, sRGB (colour, the
/// default) or unorm.
fn model_png_from(t: &Json, file: &str) -> String {
    let obj = t.as_object().is_some();
    let format = if obj { str_field(t, "format") } else { None }.unwrap_or("bc7");
    let space = if obj && t.get("srgb") == Some(&Json::Bool(false)) { "unorm" } else { "srgb" };
    format!("bntx:{format}-{space}:{file}")
}

/// A sound's recipe: `bwav:<loop>:<file>`, the loop "game" (as the stream it replaces), "none", or the sample (at
/// 48 kHz) it starts at.
fn sound_from(e: &Decl) -> String {
    let how = match (e.json.get("loop"), e.json.get("loopStart").and_then(Json::as_f64)) {
        (_, Some(start)) => format!("{}", (start * 48000.0 + 0.5) as i64),
        (Some(l), None) => (if l == &Json::Bool(true) { "0" } else { "none" }).to_owned(),
        (None, None) => "game".to_owned(),
    };
    format!("bwav:{how}:{}", str_field(&e.json, "file").unwrap_or_default())
}

/// The game's SRTHash of a placement is not known (docs/dev/reference/content.md): this is the FNV-1a 32 of its scale,
/// rotation and position as floats' bytes.
fn srt_hash(v: &[f64; 9]) -> u32 {
    v.iter()
        .flat_map(|x| (*x as f32).to_le_bytes())
        .fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193))
}

/// Three numbers of a list (scaled), the missing ones `dflt`.
fn numbers(v: Option<&Json>, scale: f64, dflt: f64) -> [f64; 3] {
    let mut out = [dflt; 3];
    for (o, m) in out.iter_mut().zip(v.and_then(Json::as_array).unwrap_or_default()) {
        *o = m.as_f64().unwrap_or(0.0) * scale;
    }
    out
}

fn triple(v: &[f64; 3]) -> String {
    format!("[{}, {}, {}]", fmt_g9(v[0]), fmt_g9(v[1]), fmt_g9(v[2]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_as_printf_writes_them() {
        assert_eq!(fmt_g9(1.0), "1");
        assert_eq!(fmt_g9(-2.5), "-2.5");
        assert_eq!(fmt_g9(0.1), "0.1");
        assert_eq!(fmt_g9(1.0 / 3.0), "0.333333333");
        assert_eq!(fmt_g9(123_456_789.0), "123456789");
        assert_eq!(fmt_g9(1_234_567_890.0), "1.23456789e+09");
        assert_eq!(fmt_g9(0.000_012_5), "1.25e-05");
        assert_eq!(fmt_g9(0.0001), "0.0001");
        assert_eq!(fmt_g9(-0.0), "-0");
        assert_eq!(fmt_g9(90.0 * PI / 180.0), "1.57079633");
    }

    #[test]
    fn strings_as_the_c_escaped_them() {
        assert_eq!(json_str(b"a\"b\\c\nd\te\x01"), "\"a\\\"b\\\\c\\nd\\u0009e\\u0001\"");
        assert_eq!(json_str("é".as_bytes()), "\"é\"");
    }

    #[test]
    fn language_keys() {
        assert_eq!(lang_keys("Mals/USen.Product.1.sarc.zs", "EUfr"), ["USen", "en", "EUfr", "fr", "en"]);
        assert_eq!(lang_keys("Mals/CNzh.Product.1.sarc.zs", ""), ["CNzh", "zh-Hans", "", "", "en"]);
        let v = crate::json::parse(br#"{"fr": "Bonjour", "en": "Hello"}"#).unwrap();
        assert_eq!(text_for(Some(&v), "Mals/USen.Product.1.sarc.zs", ""), Some("Hello"));
        assert_eq!(text_for(Some(&v), "Mals/EUfr.Product.1.sarc.zs", ""), Some("Bonjour"));
        assert_eq!(text_for(Some(&v), "Mals/JPja.Product.1.sarc.zs", ""), Some("Hello"));
        let only_de = crate::json::parse(br#"{"de": "Hallo"}"#).unwrap();
        assert_eq!(text_for(Some(&only_de), "Mals/USen.Product.1.sarc.zs", ""), Some("Hallo"), "its first");
    }

    #[test]
    fn a_placement_and_its_patch() {
        let mut c = Content::new("local/seven-rupee", "USen");
        let id = c.declare("place", br#"{"id": "Pot", "map": "Field", "actor": "Obj_Jar", "position": [1, 2, 3]}"#);
        let id = id.unwrap();
        let out = c.outputs(&Game::default()).unwrap();
        let place = out.iter().find(|o| o.path == "patches/place-0.json").unwrap();
        let OutputFile::Bytes(b) = &place.file else { panic!("a file") };
        let text = String::from_utf8(b.clone()).unwrap();
        assert!(text.contains(&format!("\"hash\": \"{id}\"")), "the child's file's hash is the declaration's: {text}");
        assert!(text.contains("\"Translate\": [1, 2, 3]"), "{text}");
        assert_eq!(out.last().unwrap().path, "plan.json");
    }

    /// A game of one map file with a villager placed in it, and the villager's schedule file.
    struct Village {
        map: Vec<u8>,
        schedule: GameSchedule,
        /// The villager has a run clip.
        runs: bool,
    }

    const VILLAGE_MAP: &str = "Banc/Village/Village_Adult_Static.bcett.byml.zs";

    fn dict(fields: Vec<(&str, Node)>) -> Node {
        let mut d = crate::byml::Dict::new();
        for (k, v) in fields {
            d.insert(k.as_bytes(), v);
        }
        Node::Dict(d)
    }

    fn byml(root: Node) -> Document {
        Document { big_endian: false, version: 7, root: Some(root) }
    }

    fn village_map() -> Document {
        let at = Node::Array(vec![Node::Float(1.0), Node::Float(0.0), Node::Float(2.0)]);
        let villager = dict(vec![
            ("Gyaml", Node::string("Npc_Villager")),
            ("Hash", Node::UInt64(0x00a1_b2c3_d4e5_f607)),
            ("Translate", at),
        ]);
        byml(dict(vec![("Actors", Node::Array(vec![villager]))]))
    }

    fn village_schedule() -> Document {
        let slot = dict(vec![("ActionType", Node::UInt(4_013_411_249)), ("StartTime", Node::UInt(6))]);
        let story = dict(vec![
            ("ConditionFlag", Node::string("Story_IsAfter")),
            ("EventEntry", Node::Array(vec![Node::string("its talk after")])),
        ]);
        byml(dict(vec![
            ("ConditionalSchedule", Node::Array(vec![story])),
            (
                "DefaultSchedule",
                dict(vec![
                    ("ActionSchedule", Node::Array(vec![slot.clone(), slot])),
                    ("EventEntry", Node::Array(vec![Node::string("its talk")])),
                ]),
            ),
        ]))
    }

    impl GameFiles for Village {
        fn model_of(&self, name: &str) -> Result<GameModel, String> {
            Err(format!("no model {name}"))
        }
        fn file(&self, path: &str) -> Option<Vec<u8>> {
            (path == VILLAGE_MAP).then(|| self.map.clone())
        }
        fn schedule_of(&self, actor: &str) -> Result<GameSchedule, String> {
            if actor == "Npc_Villager" {
                Ok(self.schedule.clone())
            } else {
                Err(format!("the game has no actor {actor}"))
            }
        }
        fn runs(&self, _actor: &str) -> Result<bool, String> {
            Ok(self.runs)
        }
    }

    fn village() -> Village {
        // (its schedule file, [`village_schedule`]: one schedule of the story's, with a talk and no actions yet)
        let schedule = GameSchedule { conditional: vec![false], ..GameSchedule::named("Npc_Villager") };
        Village { map: village_map().write().unwrap(), schedule, runs: true }
    }

    fn patrol_content(actor: &str, placement: &str, gait: &str) -> Content {
        let mut c = Content::new("a/b", "");
        let rail = c
            .declare(
                "path",
                br#"{"id": "Loop", "map": "Village", "age": "adult", "closed": true,
                    "points": [[0, 0, 0], {"at": [8, 0, 0], "corner": true}, [8, 2, 6], [0, 0, 6]]}"#,
            )
            .unwrap();
        let def = format!(r#"{{"path": "{rail}", "actor": "{actor}", "placement": "{placement}"{gait}}}"#);
        c.declare("patrol", def.as_bytes()).unwrap();
        c
    }

    fn output<'o>(out: &'o [Output], path: &str) -> &'o [u8] {
        match &out.iter().find(|o| o.path == path).unwrap_or_else(|| panic!("no {path}")).file {
            OutputFile::Bytes(b) => b,
            OutputFile::Copy { .. } => panic!("{path} is a copy"),
        }
    }

    fn applied(doc: &mut Document, text: &[u8]) {
        let p = crate::patch::Patch::parse(text).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(text)));
        let a = crate::patch::apply(doc, &[crate::patch::PatchUse { patch: &p, layer: 1 }]);
        assert!(a.failures.is_empty(), "{:?} of {}", a.failures, String::from_utf8_lossy(text));
    }

    #[test]
    fn the_schedules_names_are_the_games_hashes() {
        assert_eq!(crate::patch::flag_hash(SCHEDULE_ALWAYS.as_bytes()), 3_710_534_274);
        assert_eq!(crate::patch::flag_hash(SCHEDULE_WANDER.as_bytes()), 1_644_798_398);
        assert_eq!(crate::patch::flag_hash(SCHEDULE_FREE.as_bytes()), 2_456_755_292);
        // (the actions that go to a place, as the game's schedules have them)
        assert_eq!(crate::patch::flag_hash(b"Action1"), 4_013_411_249);
        assert_eq!(crate::patch::flag_hash(b"Action2"), 3_610_578_669);
        assert_eq!(crate::patch::flag_hash(b"Action9"), 4_233_844_540);
    }

    #[test]
    fn a_patrol_makes_the_rail_the_follower_and_the_schedule() {
        let c = patrol_content("Npc_Villager", "00a1b2c3d4e5f607", "");
        let game = village();
        let out = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap();
        let file = "Banc/Village/Village_Adult_Static.bcett.byml.zs";
        let rail = path_hash("a/b", file, "Loop");

        // the rail and the placement, onto the map as the game has it, in their files' order
        let mut order = ["patches/walk-0.json", "patches/rails-0.json", "patches/place-0.json"];
        order.sort_unstable();
        assert_eq!(order.last(), Some(&"patches/walk-0.json"), "the follower's patch applies after the rail's");
        let mut map = village_map();
        applied(&mut map, output(&out, "patches/rails-0.json"));
        applied(&mut map, output(&out, "patches/walk-0.json"));
        let root = map.root.unwrap();
        let rails = root.get("Rails").unwrap().as_array().unwrap();
        assert_eq!(rails.len(), 1);
        let r = &rails[0];
        assert_eq!(r.get("Hash"), Some(&Node::UInt64(rail)));
        assert_eq!(r.get("Gyaml"), Some(&Node::string("Guide")));
        assert_eq!(r.get("Name"), Some(&Node::string("Guide")));
        assert_eq!(r.get("IsClosed"), Some(&Node::Bool(true)));
        let points = r.get("Points").unwrap().as_array().unwrap();
        assert_eq!(points.len(), 4);
        for (i, p) in points.iter().enumerate() {
            assert_eq!(p.get("Hash"), Some(&Node::UInt64(path_point_hash(rail, i))));
            assert_eq!(p.get("Gyaml"), Some(&Node::string("Guide")));
            for key in ["Translate", "NextDistance", "PrevDistance"] {
                let v = p.get(key).unwrap_or_else(|| panic!("point {i} has no {key}"));
                let floats = match v {
                    Node::Array(a) => a.iter().all(|x| matches!(x, Node::Float(_))),
                    other => matches!(other, Node::Float(_)),
                };
                assert!(floats, "point {i}'s {key} is the game's float: {v:?}");
            }
            // (the second is a corner, as the game's own corners are: no handles)
            assert_eq!(p.get("Control0").is_some(), i != 1, "point {i}");
            assert_eq!(p.get("Control1").is_some(), i != 1, "point {i}");
        }
        assert_eq!(points[1].get("PrevDistance"), points[0].get("NextDistance"), "one length a way, on both its ends");
        assert_eq!(points[0].get("PrevDistance"), points[3].get("NextDistance"), "the way that closes the circuit");
        let villager = &root.get("Actors").unwrap().as_array().unwrap()[0];
        let refs = villager.get("Rails").unwrap().as_array().unwrap();
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].get("Dst"), Some(&Node::UInt64(rail)));
        let Some(&Node::Float(radius)) = villager.get("MoveRadius") else { panic!("a float MoveRadius") };
        // (placed at (1, 0, 2): the far corner (8, 2, 6) is 8.3 away, and the curve goes a little past it)
        assert!((8.3..9.5).contains(&radius), "{radius}");

        // the schedule: one action, the walk, at every hour; the talk kept
        let mut schedule = village_schedule();
        let patch = output(&out, "patches/schedule-0.json");
        assert!(String::from_utf8_lossy(patch).contains(&game.schedule.file));
        applied(&mut schedule, patch);
        let root = schedule.root.unwrap();
        let default = root.get("DefaultSchedule").unwrap();
        assert_eq!(default.get("EventEntry").unwrap().len(), 1);
        let actions = default.get("ActionSchedule").unwrap().as_array().unwrap();
        // (the story's schedule: still there under its flag with its own talk, and the same walk)
        let story = &root.get("ConditionalSchedule").unwrap().as_array().unwrap()[0];
        assert_eq!(story.get("ConditionFlag"), Some(&Node::string("Story_IsAfter")));
        assert_eq!(story.get("EventEntry").unwrap().as_array().unwrap()[0], Node::string("its talk after"));
        assert_eq!(story.get("ActionSchedule"), default.get("ActionSchedule"));
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].get("ActionType"), Some(&Node::UInt(1_644_798_398)));
        assert_eq!(actions[0].get("ActionTimeDivision"), Some(&Node::UInt(3_710_534_274)));
        let setting = actions[0].get("Setting").unwrap();
        assert_eq!(setting.get("WaitMovePostTalkTime"), Some(&Node::Int(0)));
        assert_eq!(setting.get("IsTurnToTargetFromVeryClose"), Some(&Node::Bool(false)));
        assert_eq!(setting.get("MovingAS"), None, "a walk is the game's own gait: nothing names it");
    }

    #[test]
    fn a_patrols_schedule_adds_what_the_file_lacks_and_runs() {
        let c = patrol_content("Npc_Villager", "00a1b2c3d4e5f607", r#", "gait": "run""#);
        let mut game = village();
        game.schedule = GameSchedule {
            file: "Component/AIScheduleParam/Shared.bgyml".to_owned(),
            conditional: Vec::new(),
            default: true,
            actions: false,
        };
        let out = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap();
        let mut schedule = byml(dict(vec![("DefaultSchedule", dict(vec![]))]));
        applied(&mut schedule, output(&out, "patches/schedule-0.json"));
        let root = schedule.root.unwrap();
        assert!(root.get("ConditionalSchedule").is_none());
        let actions = root.get("DefaultSchedule").unwrap().get("ActionSchedule").unwrap().as_array().unwrap();
        assert_eq!(actions[0].get("Setting").unwrap().get("MovingAS"), Some(&Node::string("Run")));
        assert_eq!(actions[0].get("ActionType"), Some(&Node::UInt(1_644_798_398)));
        game.schedule.default = false;
        let out = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap();
        let mut schedule = byml(dict(vec![]));
        applied(&mut schedule, output(&out, "patches/schedule-0.json"));
        assert!(schedule.root.unwrap().get("DefaultSchedule").unwrap().get("ActionSchedule").is_some());
        // (a villager with no run clip: refused, with what to do)
        game.runs = false;
        let e = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap_err();
        assert_eq!(e.code(), "plan.patrol");
        assert!(
            e.to_string().ends_with(
                "Npc_Villager has no run (its animations have no Def_Move_Run clip): leave gait out for its walk"
            ),
            "{e}"
        );
        let walk = patrol_content("Npc_Villager", "00a1b2c3d4e5f607", "");
        assert!(walk.outputs(&Game { files: Some(&game), ..Game::default() }).is_ok());
    }

    #[test]
    fn a_patrol_the_game_lacks_makes_nothing() {
        let game = village();
        let g = Game { files: Some(&game), ..Game::default() };
        let e = patrol_content("Npc_Villager", "00a1b2c3d4e5f608", "").outputs(&g).unwrap_err();
        assert_eq!(e.code(), "plan.patrol");
        assert_eq!(
            e.to_string(),
            "content.patrol of the placement 0x00a1b2c3d4e5f608: Banc/Village/Village_Adult_Static.bcett.byml.zs has \
             no placement of that id"
        );
        let e = patrol_content("Npc_Other", "00a1b2c3d4e5f607", "").outputs(&g).unwrap_err();
        assert!(e.to_string().ends_with("the placement is Npc_Villager, not Npc_Other"), "{e}");
        let e = patrol_content("Npc_Villager", "00a1b2c3d4e5f607", "").outputs(&Game::default()).unwrap_err();
        assert!(e.to_string().ends_with("this build reads no game files"), "{e}");
        // (a map the game cannot read, or does not have: nothing is made, where a schedule alone would leave the
        // character with a walk and no rail)
        let unread = Village { map: Vec::new(), schedule: GameSchedule::named("Npc_Villager"), runs: true };
        let e = patrol_content("Npc_Villager", "00a1b2c3d4e5f607", "")
            .outputs(&Game { files: Some(&unread), ..Game::default() })
            .unwrap_err();
        assert_eq!(e.code(), "plan.patrol");
        assert!(e.to_string().contains("Village_Adult_Static.bcett.byml.zs cannot be read: "), "{e}");
        let mut c = Content::new("a/b", "");
        let rail = c
            .declare("path", br#"{"id": "Far", "map": "Field", "age": "adult", "points": [[0, 0, 0], [8, 0, 0]]}"#)
            .unwrap();
        let def = format!(r#"{{"path": "{rail}", "actor": "Npc_Villager", "placement": "00a1b2c3d4e5f607"}}"#);
        c.declare("patrol", def.as_bytes()).unwrap();
        let e = c.outputs(&g).unwrap_err();
        assert!(e.to_string().ends_with("the game has no map file Banc/Field/Field_Adult_Static.bcett.byml.zs"), "{e}");
        let empty = Village { map: byml(dict(vec![])).write().unwrap(), ..village() };
        let e = patrol_content("Npc_Villager", "00a1b2c3d4e5f607", "")
            .outputs(&Game { files: Some(&empty), ..Game::default() })
            .unwrap_err();
        assert!(e.to_string().ends_with("has no placements (no Actors list)"), "{e}");
        // (a stand-in with no game files, the fake game's: the placement is taken as given)
        struct NoFiles(Village);
        impl GameFiles for NoFiles {
            fn model_of(&self, name: &str) -> Result<GameModel, String> {
                self.0.model_of(name)
            }
            fn file(&self, _path: &str) -> Option<Vec<u8>> {
                None
            }
            fn reads_files(&self) -> bool {
                false
            }
            fn schedule_of(&self, actor: &str) -> Result<GameSchedule, String> {
                self.0.schedule_of(actor)
            }
            fn runs(&self, actor: &str) -> Result<bool, String> {
                self.0.runs(actor)
            }
        }
        let stand_in = NoFiles(village());
        assert!(
            patrol_content("Npc_Villager", "00a1b2c3d4e5f608", "")
                .outputs(&Game { files: Some(&stand_in), ..Game::default() })
                .is_ok()
        );
    }

    #[test]
    fn a_mods_own_actor_at_a_game_placement_needs_its_change_of_it() {
        // (the game's placement is the villager's: the mod's actor is there only once the mod changes the placement
        // to it. Without the change the rail would go to the villager and the routine to the mod's actor's pack)
        let walker = |change: bool| {
            let mut c = Content::new("a/b", "");
            let rail = c
                .declare(
                    "path",
                    br#"{"id": "Loop", "map": "Village", "age": "adult", "points": [[0, 0, 0], [8, 0, 0]]}"#,
                )
                .unwrap();
            let actor = c.declare("actor", br#"{"id": "Guard", "from": "Npc_Villager"}"#).unwrap();
            if change {
                let def =
                    format!(r#"{{"file": "{VILLAGE_MAP}", "placement": "00a1b2c3d4e5f607", "actor": "{actor}"}}"#);
                c.declare("change", def.as_bytes()).unwrap();
            }
            let def = format!(r#"{{"path": "{rail}", "actor": "{actor}", "placement": "00a1b2c3d4e5f607"}}"#);
            c.declare("patrol", def.as_bytes()).unwrap();
            (c, actor)
        };
        let game = village();
        let g = Game { files: Some(&game), ..Game::default() };
        let (c, actor) = walker(false);
        let e = c.outputs(&g).unwrap_err();
        assert_eq!(e.code(), "plan.patrol");
        let how = format!("not {actor}: place {actor} with place(), or change this placement's actor to it");
        assert!(e.to_string().ends_with(&format!("the placement is Npc_Villager, {how}")), "{e}");
        let (mut c, actor) = walker(true);
        let out = c.outputs(&g).unwrap();
        assert!(out.iter().any(|o| o.path == format!("packs/{actor}/AIScheduleRef.json")));
        assert!(!out.iter().any(|o| o.path.starts_with("patches/schedule")), "the game's actor's schedule is left");
        // Later changes apply even when declared after the patrol. Only actor changes of this placement and file count.
        let other = format!(r#"{{"file": "{VILLAGE_MAP}", "placement": "00a1b2c3d4e5f607", "actor": "Npc_Other"}}"#);
        c.declare("change", other.as_bytes()).unwrap();
        let params = format!(r#"{{"file": "{VILLAGE_MAP}", "placement": "00a1b2c3d4e5f607", "params": {{"X": 1}}}}"#);
        c.declare("change", params.as_bytes()).unwrap();
        let e = c.outputs(&g).unwrap_err();
        assert!(e.to_string().contains(&format!("the placement is Npc_Other, not {actor}")), "{e}");
        let restore = format!(r#"{{"file": "{VILLAGE_MAP}", "placement": "0x00A1B2C3D4E5F607", "actor": "{actor}"}}"#);
        c.declare("change", restore.as_bytes()).unwrap();
        let unrelated =
            format!(r#"{{"file": "{VILLAGE_MAP}", "placement": "00a1b2c3d4e5f608", "actor": "Npc_Other"}}"#);
        c.declare("change", unrelated.as_bytes()).unwrap();
        assert!(c.outputs(&g).is_ok());

        let mut game_walker = patrol_content("Npc_Villager", "00a1b2c3d4e5f607", "");
        game_walker.declare("change", other.as_bytes()).unwrap();
        let e = game_walker.outputs(&g).unwrap_err();
        assert!(e.to_string().ends_with("the placement is Npc_Other, not Npc_Villager"), "{e}");
    }

    #[test]
    fn a_points_stop_is_the_rails_own() {
        let mut c = Content::new("a/b", "");
        c.declare(
            "path",
            br#"{"id": "Beat", "map": "Village", "age": "adult", "curve": "straight", "points": [
                {"at": [0, 0, 0], "wait": 4, "animation": "Act_LookAround", "face": 90}, [6, 0, 0],
                {"at": [6, 0, 8], "wait": 1.5}]}"#,
        )
        .unwrap();
        let out = c.outputs(&Game::default()).unwrap();
        let mut map = village_map();
        applied(&mut map, output(&out, "patches/rails-0.json"));
        let root = map.root.unwrap();
        let points = root.get("Rails").unwrap().as_array().unwrap()[0].get("Points").unwrap().as_array().unwrap();
        let stop = points[0].get("Dynamic").unwrap();
        assert_eq!(stop.get("WaitFrame"), Some(&Node::Float(120.0)), "four seconds of thirty frames");
        assert_eq!(stop.get("WaitASKeyName"), Some(&Node::string("Act_LookAround")));
        assert_eq!(stop.get("IsAdjustPosAndDirToPoint"), Some(&Node::Bool(true)));
        let turn = points[0].get("Rotate").unwrap().as_array().unwrap();
        assert_eq!(turn[0], Node::Float(0.0));
        assert!(matches!(turn[1], Node::Float(y) if (y - std::f32::consts::FRAC_PI_2).abs() < 1e-6), "{turn:?}");
        assert!(points[1].get("Dynamic").is_none() && points[1].get("Rotate").is_none());
        let stop = points[2].get("Dynamic").unwrap();
        assert_eq!(stop.get("WaitFrame"), Some(&Node::Float(45.0)));
        assert!(stop.get("WaitASKeyName").is_none() && stop.get("IsAdjustPosAndDirToPoint").is_none());
        assert!(points[2].get("Rotate").is_none());
    }

    #[test]
    fn a_schedule_makes_its_places_its_links_and_its_day() {
        let mut c = Content::new("a/b", "");
        let rail = c
            .declare(
                "path",
                br#"{"id": "Loop", "map": "Village", "age": "adult", "closed": true,
                    "points": [[0, 0, 0], [8, 0, 0], [8, 0, 6]]}"#,
            )
            .unwrap();
        let def = format!(
            r#"{{"actor": "Npc_Villager", "placement": "00a1b2c3d4e5f607", "map": "Village", "age": "adult", "actions": [
                {{"at": "6:00", "walk": "{rail}"}},
                {{"at": "12:30", "go": [4, 0, 2], "face": 180, "animation": "Act_Think_Wait"}},
                {{"at": "20:00", "go": [1, 0, 30], "gait": "run"}}]}}"#
        );
        c.declare("schedule", def.as_bytes()).unwrap();
        let game = village();
        let out = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap();
        let file = "Banc/Village/Village_Adult_Static.bcett.byml.zs";
        let anchor = |n| anchor_hash("a/b", file, 0x00a1_b2c3_d4e5_f607, n);

        // the places, then the walker's rail and links, in their files' order
        let mut order = ["patches/walk-0.json", "patches/rails-0.json", "patches/anchors-0.json"];
        order.sort_unstable();
        assert_eq!(order.last(), Some(&"patches/walk-0.json"));
        let mut map = village_map();
        applied(&mut map, output(&out, "patches/anchors-0.json"));
        applied(&mut map, output(&out, "patches/rails-0.json"));
        applied(&mut map, output(&out, "patches/walk-0.json"));
        let root = map.root.unwrap();
        let actors = root.get("Actors").unwrap().as_array().unwrap();
        assert_eq!(actors.len(), 3);
        assert_eq!(actors[1].get("Gyaml"), Some(&Node::string("AnchorAction1")));
        assert_eq!(actors[1].get("Hash"), Some(&Node::UInt64(anchor(1))));
        assert_eq!(actors[1].get("Phive").unwrap().get("Placement").unwrap().get("ID"), Some(&Node::UInt64(anchor(1))));
        assert!(matches!(actors[1].get("SRTHash"), Some(Node::UInt(_))));
        let turn = actors[1].get("Rotate").unwrap().as_array().unwrap();
        assert!(matches!(turn[1], Node::Float(y) if (y - std::f32::consts::PI).abs() < 1e-6), "{turn:?}");
        assert_eq!(actors[2].get("Gyaml"), Some(&Node::string("AnchorAction2")));
        assert!(actors[2].get("Rotate").is_none(), "no way to face: as it arrives");
        let villager = &actors[0];
        assert_eq!(villager.get("Rails").unwrap().len(), 1);
        let links = villager.get("Links").unwrap().as_array().unwrap();
        assert_eq!(
            links.iter().map(|l| l.get("Dst").cloned()).collect::<Vec<_>>(),
            [Some(Node::UInt64(anchor(1))), Some(Node::UInt64(anchor(2)))]
        );
        assert_eq!(links[0].get("Src"), Some(&Node::UInt64(0x00a1_b2c3_d4e5_f607)));
        // (placed at (1, 0, 2): the far place (1, 0, 30) is 28 away, further than the loop)
        assert_eq!(villager.get("MoveRadius"), Some(&Node::Float(28.0)));

        let mut schedule = village_schedule();
        applied(&mut schedule, output(&out, "patches/schedule-0.json"));
        let root = schedule.root.unwrap();
        let story = &root.get("ConditionalSchedule").unwrap().as_array().unwrap()[0];
        assert_eq!(story.get("ActionSchedule"), root.get("DefaultSchedule").unwrap().get("ActionSchedule"));
        let actions = root.get("DefaultSchedule").unwrap().get("ActionSchedule").unwrap().as_array().unwrap();
        assert_eq!(actions.len(), 3);
        let field = |i: usize, key: &str| actions[i].get(key).cloned();
        for i in 0..3 {
            assert_eq!(field(i, "ActionTimeDivision"), Some(Node::UInt(2_456_755_292)), "Free");
        }
        assert_eq!(field(0, "ActionType"), Some(Node::UInt(1_644_798_398)), "Wander1");
        assert_eq!(field(1, "ActionType"), Some(Node::UInt(4_013_411_249)), "Action1");
        assert_eq!(field(2, "ActionType"), Some(Node::UInt(3_610_578_669)), "Action2");
        assert_eq!((field(0, "StartTime"), field(0, "StartTime_Minutes")), (Some(Node::UInt(6)), Some(Node::UInt(0))));
        assert_eq!(
            (field(1, "StartTime"), field(1, "StartTime_Minutes")),
            (Some(Node::UInt(12)), Some(Node::UInt(30)))
        );
        assert_eq!(field(2, "StartTime"), Some(Node::UInt(20)));
        let there = actions[1].get("Setting").unwrap();
        assert_eq!(there.get("ArrivalAS"), Some(&Node::string("Act_Think_Wait")));
        assert_eq!(there.get("IsAlignmentWaitPosition"), Some(&Node::Bool(true)));
        assert_eq!(there.get("MovingAS"), None);
        let far = actions[2].get("Setting").unwrap();
        assert_eq!(far.get("MovingAS"), Some(&Node::string("Run")));
        assert!(far.get("ArrivalAS").is_none() && far.get("IsAlignmentWaitPosition").is_none());

        // a schedule that only goes to places names no rail
        let mut c = Content::new("a/b", "");
        let def = r#"{"actor": "Npc_Villager", "placement": "00a1b2c3d4e5f607", "map": "Village", "age": "adult",
            "actions": [{"go": [4, 0, 2]}]}"#;
        c.declare("schedule", def.as_bytes()).unwrap();
        let out = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap();
        assert!(!out.iter().any(|o| o.path.starts_with("patches/rails")));
        let walk = String::from_utf8_lossy(output(&out, "patches/walk-0.json")).into_owned();
        assert!(walk.contains("\"connection\"") && !walk.contains("\"rail\""), "{walk}");
        let day = String::from_utf8_lossy(output(&out, "patches/schedule-0.json")).into_owned();
        assert!(day.contains("3710534274") && !day.contains("StartTime"), "one action holds at every hour: {day}");
    }

    #[test]
    fn a_mods_own_actor_patrols_by_a_schedule_of_its_pack() {
        let mut c = Content::new("a/b", "");
        let rail = c
            .declare("path", br#"{"id": "Loop", "map": "Village", "age": "adult", "points": [[0, 0, 0], [8, 0, 0]]}"#)
            .unwrap();
        let actor = c.declare("actor", br#"{"id": "Guard", "from": "Npc_Villager"}"#).unwrap();
        let placed = c
            .declare(
                "place",
                format!(
                    r#"{{"id": "Post", "map": "Village", "age": "adult", "layer": "static", "actor": "{actor}",
                        "position": [2, 0, 0]}}"#
                )
                .as_bytes(),
            )
            .unwrap();
        let def = format!(r#"{{"path": "{rail}", "actor": "{actor}", "placement": "{placed}", "gait": "run"}}"#);
        c.declare("patrol", def.as_bytes()).unwrap();
        let game = village();
        let out = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap();
        assert!(!out.iter().any(|o| o.path.starts_with("patches/schedule")), "the game's actor's schedule is left");
        let change = format!(r#"{{"file": "{VILLAGE_MAP}", "placement": "{placed}", "actor": "Npc_Other"}}"#);
        c.declare("change", change.as_bytes()).unwrap();
        let e = c.outputs(&Game { files: Some(&game), ..Game::default() }).unwrap_err();
        assert!(e.to_string().contains(&format!("the placement is Npc_Other, not {actor}")), "{e}");
        let spec = String::from_utf8_lossy(output(&out, &format!("packs/{actor}.txt"))).into_owned();
        assert_eq!(
            spec,
            format!(
                "claysong content pack 1\nname {actor}\nfrom Npc_Villager\ncomponent AIScheduleRef \
                 packs/{actor}/AIScheduleRef.json\n"
            )
        );
        // (the copied actor's schedule file, changed by the pack builder as a component of the new actor's)
        let mut schedule = village_schedule();
        let patch = output(&out, &format!("packs/{actor}/AIScheduleRef.json"));
        assert!(String::from_utf8_lossy(patch).starts_with("{\"target\": \"component\""));
        applied(&mut schedule, patch);
        let root = schedule.root.unwrap();
        let actions = root.get("DefaultSchedule").unwrap().get("ActionSchedule").unwrap().as_array().unwrap();
        assert_eq!(actions[0].get("ActionType"), Some(&Node::UInt(1_644_798_398)));
        assert_eq!(actions[0].get("Setting").unwrap().get("MovingAS"), Some(&Node::string("Run")));
        // the mod's placement, then its rail's reference: the walk's patch applies after the placement's
        let mut order = ["patches/walk-0.json", "patches/place-0.json"];
        order.sort_unstable();
        assert_eq!(order.last(), Some(&"patches/walk-0.json"));
        let mut map = village_map();
        applied(&mut map, output(&out, "patches/place-0.json"));
        applied(&mut map, output(&out, "patches/rails-0.json"));
        applied(&mut map, output(&out, "patches/walk-0.json"));
        let root = map.root.unwrap();
        let guard = &root.get("Actors").unwrap().as_array().unwrap()[1];
        assert_eq!(guard.get("Gyaml"), Some(&Node::string(&actor)));
        assert_eq!(guard.get("Rails").unwrap().len(), 1);
        assert_eq!(guard.get("MoveRadius"), Some(&Node::Float(6.0)));
    }

    #[test]
    fn a_slot_without_a_table_makes_nothing() {
        let mut c = Content::new("a/b", "");
        c.declare("item", br#"{"id": "I", "from": "Item_A", "slot": {"with": "Item_B"}}"#).unwrap();
        let e = c.outputs(&Game::default()).unwrap_err();
        assert_eq!(e.code(), "plan.no_pouch_table");
        assert!(e.to_string().contains("UI/Pouch/PouchTable"), "{e}");
    }

    #[test]
    fn independent_slots_leave_the_donors_button_and_upgrades_in_place() {
        use crate::byml::Dict;
        struct Pouch(Vec<u8>);
        impl GameFiles for Pouch {
            fn model_of(&self, _: &str) -> Result<GameModel, String> {
                unreachable!()
            }
            fn file(&self, _: &str) -> Option<Vec<u8>> {
                Some(self.0.clone())
            }
            fn schedule_of(&self, _: &str) -> Result<GameSchedule, String> {
                unreachable!()
            }
            fn runs(&self, _: &str) -> Result<bool, String> {
                unreachable!()
            }
        }
        let mut alt = Dict::new();
        alt.insert("ActorShort", Node::String(b"Item_Tool".to_vec()));
        alt.insert("PouchActorShort", Node::String(b"Pouch_Tool".to_vec()));
        let mut row = Dict::new();
        row.insert("BtnName", Node::String(b"Pa_Original".to_vec()));
        row.insert("Actor", Node::Array(vec![Node::Dict(alt)]));
        let mut table = Dict::new();
        table.insert("ItemArray", Node::Array(vec![Node::Dict(row)]));
        let rom = Pouch(Document { big_endian: false, version: 7, root: Some(Node::Dict(table)) }.write().unwrap());
        let mut c = Content::new("test/tools", "");
        let actor = c.declare("item", br#"{"id":"Tool","from":"Item_Tool","slot":{"id":"Primary"}}"#).unwrap();
        assert!(c.declare("item", br#"{"id":"Other","from":"Item_Tool","slot":{"id":"Primary"}}"#).is_err());
        assert!(
            c.declare("item", br#"{"id":"Other","from":"Item_Tool","slot":{"with":"Item_Tool","id":"X"}}"#).is_err()
        );
        c.declare("item", br#"{"id":"Upgrade","from":"Item_Tool","slot":{"with":"Item_Tool"}}"#).unwrap();
        let game = Game { files: Some(&rom), pouch_table: Some("table"), ..Game::default() };
        let patch = c.pouch_patch(&game).unwrap().unwrap();
        let json = crate::json::parse(&patch.0).unwrap();
        let ops = json.get("ops").unwrap().as_array().unwrap();
        assert_eq!(ops.len(), 2);
        assert_eq!(str_field(&ops[0], "path"), Some("ItemArray/-"));
        let row = ops[0].get("value").unwrap();
        assert_eq!(str_field(row, "BtnName").unwrap(), format!("Pa_{}_Primary", c.word));
        let alt = &row.get("Actor").unwrap().as_array().unwrap()[0];
        assert_eq!(str_field(alt, "ActorShort"), Some(actor.as_str()));
        assert_eq!(str_field(alt, "PouchActorShort"), Some("Pouch_Tool"));
        assert_eq!(str_field(&ops[1], "path"), Some("ItemArray/0/Actor/-"));
    }
}
