//! The content stage's plan: what a mod's content module declares (`claysong/content`: items, actors, models,
//! placements, paths, patrols, texts, flags, trees, typed patches, sounds ...), the mod-owned names each gets, and the
//! files made of them. Ported from `host/mod_content.c` (the pack builder, `host/mod_content_pack.c`, is [`crate::pack`]'s).
//!
//! No game state and no globals: the declarations are checked and turned into typed patches ([`crate::patch`]'s rows,
//! placements, texts, flags and keys) and pack specs, which the loader then serves through the RomFS layers as the
//! mod's own. The fake game (`mod test`) makes the same files of the same declarations, and
//! `game/crates/content/vectors/content.json` holds both to it. Mod authors: `docs/modding/content.md`.
//!
//! **Mod-owned names.** A mod's word is "M" and 8 lower-case hex digits, the FNV-1a 32 of its id (`owner/name`): the
//! same at every start and on every PC ([`word`]). A new actor's (or item's) game name is `<category>_<word>_<id>`:
//! the category is the first part of the actor it copies, up to its first '_' (Obj, Enemy, Npc, Item...; "Mod" when it
//! has none), as the game names its own, so code that tells actors apart by that part treats it as what it copies. At
//! most 63 bytes in all, as the game's longest names. A model's name is `<word>_<id>`; a message file's
//! `<folder>/<word>_<name>.msbt`. A placement's id is the FNV-1a 64 of "claysong content place", the mod's id, the map's
//! file and the id, each with a NUL after it ([`place_hash`]). A flag's name is `<word>.<id>`; a saved bool64 flag's is
//! the id of the mod's placement of its id ("0x..."), its key. A tree's name is `<word>_<id>.<kind>` (its source's
//! kind: "action.root"). A path's id is its rail's hash, made as a placement's from "claysong content path"
//! ([`path_hash`]), and each of its points' from "claysong content path point", the rail's hash and the point's number.
//! A place a schedule goes to is a placement of the stage's own (an anchor), its id made from "claysong content
//! anchor", the mod's id, the map's file, the walker's placement and the anchor's number ([`anchor_hash`]).
//!
//! **The outputs** ([`Content::outputs`]), in the stage's folder (`modcache/content/<key>/`):
//!
//! - `patches/rows-<table>.json`, `patches/texts-<code>-<n>.json`, `patches/place-<n>.json`,
//!   `patches/change-<n>.json`, `patches/flags.json`, `patches/patch-<n>.json` (each content.patch's text as given),
//!   `patches/pouch.json` (the pause menu's slots), `patches/rails-<n>.json` (each map file's new rails),
//!   `patches/anchors-<n>.json` (the places schedules go to), `patches/walk-<n>.json` (the placements that follow
//!   the rails and are linked to the anchors: named so it applies after theirs and the placements' own) and
//!   `patches/schedule-<n>.json` (each of the game's actors' schedule; a mod's own actor's is a component of its
//!   pack): typed patches;
//! - `packs/<name>.txt` and `packs/<name>/<ref>.json`: each new or changed actor's pack spec and its component patches
//!   (the format [`crate::pack`] reads);
//! - `trees/<name>.json`: each tree's changes;
//! - `skins/...`, `romfs/...`: the mod's own files copied, or made on the player's PC by a recipe
//!   (`bntx:<format>:<png>`, `bwav:<loop>:<file>`, `zs:<file>`);
//! - `plan.json` last: the declarations as the content module made them, read back with [`Content::from_plan`].

mod curve;
mod declare;
mod outputs;
mod raw;
#[cfg(test)]
mod vectors;

pub use outputs::{Game, GameFiles, GameModel, GameSchedule, Output, OutputError, OutputFile, RUN_CLIPS};

use strict_json::JsonError;

use crate::json::{self, Json};

/// The outputs' rules' version: a change makes every mod's outputs again.
pub const VERSION: u32 = 2;
/// Bytes of a declaration's id, at most.
pub const ID: usize = 24;
/// What a content flag may be bound to (`content.flag`'s `bind`): `"clayflute.sung"`, set as the clayflute recognises a
/// song, true heard and false on the note buttons (`game_core::clayflute`).
pub const BINDS: [&str; 1] = ["clayflute.sung"];
/// A game name's buffer, its NUL included: names are at most `NAME - 1` bytes.
pub const NAME: usize = 64;
/// Declarations of one mod, at most.
pub const DECLS: usize = 1024;
/// Bytes of one declaration's JSON, at most.
pub const DEF_MAX: usize = 65536;
/// Points of one path, at most.
pub const PATH_POINTS: usize = 64;
/// How far apart two points of a path that follow each other are, at least, in the map's units: the game's own Guide
/// rails keep their points further apart than a walker's reach of one
/// (docs/dev/reference/content.md#paths-and-patrols).
pub const PATH_SPACING: f64 = 0.65;
/// Seconds a walker waits at a path's point, at most.
pub const PATH_WAIT: f64 = 3600.0;
/// The frames of a second, as a rail's point counts its wait (`WaitFrame`).
pub const WAIT_FRAMES: f64 = 30.0;
/// Actions of one schedule, at most.
pub const SCHEDULE_ACTIONS: usize = 10;
/// Places one schedule goes to, at most: the game's actions of that kind (`Action1` to `Action9`, each with its
/// anchor).
pub const SCHEDULE_PLACES: usize = 9;

/// A kind of declaration, as the content module names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// `content.item`: a new item, a copy of a game actor with texts and a pouch row.
    Item,
    /// `content.actor`: a new actor, a copy of a game actor.
    Actor,
    /// `content.model`: a model of the mod's own.
    Model,
    /// `content.place`: a new placement in a map.
    Place,
    /// `content.text`: a label of a message file.
    Text,
    /// `content.flag`: a new flag in the game's list.
    Flag,
    /// `content.tree`: a behaviour tree copied and changed.
    Tree,
    /// `content.change`: one of the game's placements changed.
    Change,
    /// `content.modelOf`: a game model by name.
    ModelOf,
    /// `content.changeActor`: one of the game's actors changed in place.
    ChangeActor,
    /// `content.patch`: a typed patch, as a `patches/` file's text.
    Patch,
    /// `content.messages`: a message file of the mod's own.
    Messages,
    /// `content.sound`: one of the game's streams replaced.
    Sound,
    /// `content.path`: a path through a map, one of the game's Guide rails.
    Path,
    /// `content.patrol`: a placed character walking a path.
    Patrol,
    /// `content.schedule`: a placed character's day, by the hour.
    Schedule,
}

impl Kind {
    const ALL: [Kind; 16] = [
        Kind::Item,
        Kind::Actor,
        Kind::Model,
        Kind::Place,
        Kind::Text,
        Kind::Flag,
        Kind::Tree,
        Kind::Change,
        Kind::ModelOf,
        Kind::ChangeActor,
        Kind::Patch,
        Kind::Messages,
        Kind::Sound,
        Kind::Path,
        Kind::Patrol,
        Kind::Schedule,
    ];

    /// Its name as the content module and the plan write it ("item", "changeActor" ...).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Kind::Item => "item",
            Kind::Actor => "actor",
            Kind::Model => "model",
            Kind::Place => "place",
            Kind::Text => "text",
            Kind::Flag => "flag",
            Kind::Tree => "tree",
            Kind::Change => "change",
            Kind::ModelOf => "modelOf",
            Kind::ChangeActor => "changeActor",
            Kind::Patch => "patch",
            Kind::Messages => "messages",
            Kind::Sound => "sound",
            Kind::Path => "path",
            Kind::Patrol => "patrol",
            Kind::Schedule => "schedule",
        }
    }

    /// The kind of a name, `None` for a name that is no kind.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.name() == name)
    }

    /// An item or an actor: they share their ids, and their names are game actors' names.
    fn is_actor(self) -> bool {
        matches!(self, Kind::Item | Kind::Actor)
    }

    /// Named by the mod's own id. The others are named by what they name: a text by its label, a change by the
    /// placement's id, a modelOf by the name given, a changeActor by the game's actor (its id the stage's own, "C" and
    /// 8 hex digits, for its skin's and animations' names), a patch by nothing, a message file by its file, a sound by
    /// the stream it replaces, a patrol and a schedule by the placement that walks.
    fn has_id(self) -> bool {
        !matches!(
            self,
            Kind::Text
                | Kind::Change
                | Kind::ModelOf
                | Kind::ChangeActor
                | Kind::Patch
                | Kind::Messages
                | Kind::Sound
                | Kind::Patrol
                | Kind::Schedule
        )
    }

    /// A patrol or a schedule: what a placed character does, written as its actor's schedule.
    fn is_routine(self) -> bool {
        matches!(self, Kind::Patrol | Kind::Schedule)
    }

    /// An item, an actor or a changed game actor: a pack spec of its own.
    fn packed(self) -> bool {
        matches!(self, Kind::Item | Kind::Actor | Kind::ChangeActor)
    }
}

/// Why a declaration is refused. The messages are the C's: the mod's author sees them.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum DeclareError {
    /// A kind the stage does not know.
    #[error("\"{}\" is not a kind of content", cut(.kind, 20))]
    UnknownKind {
        /// The kind given.
        kind: String,
    },
    /// The mod declared [`DECLS`] things already.
    #[error("a mod declares at most {DECLS} things")]
    TooMany,
    /// The declaration's JSON is longer than [`DEF_MAX`].
    #[error("a declaration is at most {DEF_MAX} bytes as JSON")]
    TooLarge,
    /// The declaration is not JSON.
    #[error("not JSON: {0}")]
    NotJson(JsonError),
    /// The declaration is no object.
    #[error("a declaration is an object")]
    NotObject,
    /// The declaration has no id, or one that is not an id.
    #[error("\"id\" is the mod's own name for it: a letter, then letters and digits, at most {ID}")]
    BadId,
    /// The id names another declaration of the mod's already.
    #[error("the id \"{id}\" is this mod's {kind} already")]
    IdTaken {
        /// The id.
        id: String,
        /// The kind of the one that has it.
        kind: &'static str,
    },
    /// A saved flag (a flag's, or a patch's bool64 flags) from a mod that lacks the permission save.flags.
    #[error("{}", needs_save_flags(.patch))]
    NeedsSaveFlags {
        /// A patch's flags (else a flag's).
        patch: bool,
    },
    /// A field of the declaration is wrong: which, and what is wrong with it.
    #[error("{why}")]
    Invalid {
        /// The reason, naming the field.
        why: String,
    },
}

impl DeclareError {
    /// A stable code for the kind of error, which never changes meaning.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            DeclareError::UnknownKind { .. } => "plan.unknown_kind",
            DeclareError::TooMany => "plan.too_many",
            DeclareError::TooLarge => "plan.too_large",
            DeclareError::NotJson(_) => "plan.not_json",
            DeclareError::NotObject => "plan.not_object",
            DeclareError::BadId => "plan.bad_id",
            DeclareError::IdTaken { .. } => "plan.id_taken",
            DeclareError::NeedsSaveFlags { .. } => "plan.needs_save_flags",
            DeclareError::Invalid { .. } => "plan.invalid",
        }
    }
}

/// [`DeclareError::NeedsSaveFlags`]'s message.
fn needs_save_flags(patch: &bool) -> &'static str {
    if *patch {
        "a patch's saved flags need the permission save.flags (they change what the game saves)"
    } else {
        "a saved flag needs the permission save.flags (it changes what the game saves)"
    }
}

/// Why a plan could not be read back.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum PlanError {
    /// The plan is not JSON.
    #[error("the plan is not JSON: {0}")]
    NotJson(JsonError),
    /// Not `{"content": 1, "mod": <this mod>, "decls": [...]}`.
    #[error("not a plan of this mod's")]
    NotThisMods,
    /// A declaration of the plan is refused (or is not `{kind, def}`).
    #[error("the plan's declaration {index}: {why}")]
    Declaration {
        /// Its number, from 1.
        index: usize,
        /// Why ("not one" when it is not `{kind, def}`).
        why: String,
    },
}

impl PlanError {
    /// A stable code for the kind of error, which never changes meaning.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            PlanError::NotJson(_) => "plan.plan_not_json",
            PlanError::NotThisMods => "plan.not_this_mods",
            PlanError::Declaration { .. } => "plan.plan_declaration",
        }
    }
}

/// One declaration, as it was given and as it was read.
#[derive(Debug, Clone)]
struct Decl {
    kind: Kind,
    /// The mod's id for it, or the stage's own (a changed actor's), or "".
    id: String,
    /// Its result: a game name, a placement id, a label, a message file ("" for a patch).
    name: String,
    /// Its JSON text, as given (the outputs copy values out of it as they were written).
    def: String,
    json: Json,
    spans: raw::Span,
}

impl Decl {
    /// Where its values are copied from as written.
    fn src(&self) -> raw::Src<'_> {
        raw::Src { text: &self.def, json: &self.json, spans: &self.spans }
    }
    /// The text of `v` (a value inside this declaration's JSON) as the declaration wrote it.
    fn raw(&self, v: &Json) -> &str {
        self.src().raw(v)
    }
}

/// One declaration's facts: for the runtime's names (items.grant of "owner/name:id") and the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry<'a> {
    /// Its kind.
    pub kind: Kind,
    /// The mod's id for it (a changed actor's is the stage's own; "" for the kinds named otherwise).
    pub id: &'a str,
    /// Its result: its game name, placement id, label or message file.
    pub name: &'a str,
}

/// A mod's content declarations, in their order.
#[derive(Debug, Clone)]
pub struct Content {
    mod_id: String,
    lang: String,
    word: String,
    decls: Vec<Decl>,
    /// Whether a saved flag may be declared (the mod holds save.flags).
    saved_allowed: bool,
}

impl Content {
    /// No declarations yet, for the mod `mod_id` whose manifest's defaultLanguage is `default_language` ("" none).
    /// Saved flags are allowed until [`Content::allow_saved`] says otherwise.
    #[must_use]
    pub fn new(mod_id: &str, default_language: &str) -> Content {
        Content {
            mod_id: mod_id.to_owned(),
            lang: default_language.to_owned(),
            word: word(mod_id),
            decls: Vec::new(),
            saved_allowed: true,
        }
    }

    /// The mod's word ("M" and 8 hex digits).
    #[must_use]
    pub fn word(&self) -> &str {
        &self.word
    }

    /// One declaration of `kind`, `def` its JSON text (an object): its result (a game name, a placement id, a label, a
    /// message file; a patch's is ""), or why it is refused (which field, and what is wrong).
    pub fn declare(&mut self, kind: &str, def: &[u8]) -> Result<String, DeclareError> {
        let k = Kind::from_name(kind).ok_or_else(|| DeclareError::UnknownKind { kind: kind.to_owned() })?;
        if self.decls.len() >= DECLS {
            return Err(DeclareError::TooMany);
        }
        if def.len() > DEF_MAX {
            return Err(DeclareError::TooLarge);
        }
        let d = json::parse(def).map_err(DeclareError::NotJson)?;
        // (valid JSON is UTF-8 throughout, so this is the text as given)
        let text = String::from_utf8_lossy(def).into_owned();
        let spans = raw::spans(text.as_bytes()).unwrap_or_default();
        if !matches!(d, Json::Object(_)) {
            return Err(DeclareError::NotObject);
        }
        let id = str_field(&d, "id");
        if k.has_id() {
            let Some(id) = id.filter(|id| id_ok(id)) else { return Err(DeclareError::BadId) };
            // (items and actors share their names; the other kinds each their own)
            if let Some(e) = self
                .decls
                .iter()
                .find(|e| e.kind.has_id() && e.id == id && ((e.kind.is_actor() && k.is_actor()) || e.kind == k))
            {
                return Err(DeclareError::IdTaken { id: id.to_owned(), kind: e.kind.name() });
            }
        }
        let checked = declare::check(self, k, raw::Src { text: &text, json: &d, spans: &spans })?;
        let id = if k.has_id() { id.unwrap_or_default().to_owned() } else { checked.own_id };
        let name = checked.name.clone();
        self.decls.push(Decl { kind: k, id, name: checked.name, def: text, json: d, spans });
        Ok(name)
    }

    /// The declarations as `plan.json`'s text, in their order: the content module's output, read back with
    /// [`Content::from_plan`] (each declared again, so a plan is checked as a script's calls are).
    #[must_use]
    pub fn plan(&self) -> String {
        let mut b = String::from("{\"content\": 1, \"mod\": ");
        b.push_str(&outputs::json_str(self.mod_id.as_bytes()));
        b.push_str(", \"decls\": [");
        for (i, e) in self.decls.iter().enumerate() {
            b.push_str(if i > 0 { "," } else { "" });
            b.push_str("\n  {\"kind\": \"");
            b.push_str(e.kind.name());
            b.push_str("\", \"def\": ");
            b.push_str(&e.def);
            b.push('}');
        }
        b.push_str("\n]}\n");
        b
    }

    /// A plan's declarations read back for the mod `mod_id`, each declared again.
    pub fn from_plan(mod_id: &str, default_language: &str, text: &[u8]) -> Result<Content, PlanError> {
        let root = json::parse_with_members(text, DECLS + 8).map_err(PlanError::NotJson)?;
        let ok = root.get("content").and_then(Json::as_f64) == Some(1.0)
            && root.get("mod").and_then(Json::as_str) == Some(mod_id);
        let Some(decls) = root.get("decls").and_then(Json::as_array).filter(|_| ok) else {
            return Err(PlanError::NotThisMods);
        };
        let spans = raw::spans(text).unwrap_or_default();
        let mut c = Content::new(mod_id, default_language);
        for d in decls {
            let index = c.decls.len() + 1;
            let kind = str_field(d, "kind");
            let def = d.get("def").and_then(|v| raw::find_bytes(text, &root, &spans, v));
            let (Some(kind), Some(def)) = (kind, def) else {
                return Err(PlanError::Declaration { index, why: "not one".to_owned() });
            };
            c.declare(kind, def).map_err(|e| PlanError::Declaration { index, why: e.to_string() })?;
        }
        Ok(c)
    }

    /// How many declarations.
    #[must_use]
    pub fn len(&self) -> usize {
        self.decls.len()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.decls.is_empty()
    }

    /// The `i`-th declaration's kind, id and result.
    #[must_use]
    pub fn entry(&self, i: usize) -> Option<Entry<'_>> {
        self.decls.get(i).map(|e| Entry { kind: e.kind, id: &e.id, name: &e.name })
    }

    /// Every declaration's kind, id and result, in their order.
    pub fn entries(&self) -> impl Iterator<Item = Entry<'_>> {
        self.decls.iter().map(|e| Entry { kind: e.kind, id: &e.id, name: &e.name })
    }

    /// Whether an item declares a shortcut row whose pause-menu widget is optional.
    pub fn has_independent_item_slots(&self) -> bool {
        self.decls.iter().any(|d| d.kind == Kind::Item && d.json.get("slot").and_then(|s| s.get("id")).is_some())
    }

    /// The flags bound to something Claysong keeps them set to (`content.flag`'s `bind`, [`BINDS`]): each one's game
    /// name and what it is bound to, in their order.
    pub fn binds(&self) -> impl Iterator<Item = (&str, &str)> {
        self.decls
            .iter()
            .filter(|e| e.kind == Kind::Flag)
            .filter_map(|e| e.json.get("bind").and_then(Json::as_str).map(|b| (e.name.as_str(), b)))
    }

    /// Saved flags (content.flag's `"saved": true`, a patch's bool64 flags) change what the game saves: allowed (a new
    /// `Content`'s), or refused at their declaration (a mod that lacks the permission save.flags).
    pub fn allow_saved(&mut self, allow: bool) {
        self.saved_allowed = allow;
    }

    /// How many declarations add saved flags (a saved flag, or a patch with bool64 flags: each counts once).
    #[must_use]
    pub fn saved_flags(&self) -> usize {
        self.decls
            .iter()
            .filter(|e| match e.kind {
                Kind::Flag => e.json.get("saved") == Some(&Json::Bool(true)),
                Kind::Patch => crate::patch::saved_flags(e.def.as_bytes()) > 0,
                _ => false,
            })
            .count()
    }

    /// Whether a tree adds nodes (its "add"): the content stage then makes the game's tree schema.
    #[must_use]
    pub fn adds_nodes(&self) -> bool {
        self.decls.iter().any(|e| e.kind == Kind::Tree && e.json.get("add").is_some_and(|a| count(a) > 0))
    }

    /// The `i`-th declaration's `k`-th scripted component ("mymod.Flee", of its "scripts"), `None` past the last (or
    /// for a declaration that is no item or actor): claysong/behaviour attaches them to the actor's game name.
    #[must_use]
    pub fn script(&self, i: usize, k: usize) -> Option<&str> {
        let e = self.decls.get(i).filter(|e| e.kind.is_actor())?;
        e.json.get("scripts")?.as_array()?.get(k)?.as_str()
    }
}

// ---- names

fn fnv32(s: &[u8]) -> u32 {
    s.iter().fold(0x811c_9dc5u32, |h, &c| (h ^ u32::from(c)).wrapping_mul(0x0100_0193))
}

/// The text and a NUL after it, into an FNV-1a 64.
fn fnv64_part(h: u64, s: &[u8]) -> u64 {
    let h = s.iter().fold(h, |h, &c| (h ^ u64::from(c)).wrapping_mul(0x0000_0100_0000_01b3));
    h.wrapping_mul(0x0000_0100_0000_01b3)
}

/// The mod's word: "M" and the FNV-1a 32 of its id as 8 lower-case hex digits.
#[must_use]
pub fn word(mod_id: &str) -> String {
    format!("M{:08x}", fnv32(mod_id.as_bytes()))
}

/// A placement's id: the FNV-1a 64 of "claysong content place", the mod's id, the map's file and the id, each with a
/// NUL after it.
#[must_use]
pub fn place_hash(mod_id: &str, file: &str, id: &str) -> u64 {
    let h = fnv64_part(0xcbf2_9ce4_8422_2325, b"claysong content place");
    fnv64_part(fnv64_part(fnv64_part(h, mod_id.as_bytes()), file.as_bytes()), id.as_bytes())
}

/// A path's id, its rail's hash: the FNV-1a 64 of "claysong content path", the mod's id, the map's file and the id,
/// each with a NUL after it (never 0, which the game takes for no rail).
#[must_use]
pub fn path_hash(mod_id: &str, file: &str, id: &str) -> u64 {
    let h = fnv64_part(0xcbf2_9ce4_8422_2325, b"claysong content path");
    fnv64_part(fnv64_part(fnv64_part(h, mod_id.as_bytes()), file.as_bytes()), id.as_bytes()).max(1)
}

/// The hash of a path's `index`-th point: the FNV-1a 64 of "claysong content path point", the rail's hash and the
/// index (each 8 bytes, little-endian) with a NUL after each (never 0).
#[must_use]
pub fn path_point_hash(rail: u64, index: usize) -> u64 {
    let h = fnv64_part(0xcbf2_9ce4_8422_2325, b"claysong content path point");
    fnv64_part(fnv64_part(h, &rail.to_le_bytes()), &(index as u64).to_le_bytes()).max(1)
}

/// The id of the `number`-th place a schedule goes to (from 1), a placement of the stage's own: the FNV-1a 64 of
/// "claysong content anchor", the mod's id and the map's file (a NUL after each), the walker's placement and the
/// number (each 8 bytes, little-endian, a NUL after each); never 0.
#[must_use]
pub fn anchor_hash(mod_id: &str, file: &str, placement: u64, number: usize) -> u64 {
    let h = fnv64_part(0xcbf2_9ce4_8422_2325, b"claysong content anchor");
    let h = fnv64_part(fnv64_part(h, mod_id.as_bytes()), file.as_bytes());
    fnv64_part(fnv64_part(h, &placement.to_le_bytes()), &(number as u64).to_le_bytes()).max(1)
}

/// Whether `id` is a declaration's id: a letter, then letters and digits, 1 to [`ID`] bytes.
#[must_use]
pub fn id_ok(id: &str) -> bool {
    let b = id.as_bytes();
    !b.is_empty() && b.len() <= ID && b[0].is_ascii_alphabetic() && b.iter().all(u8::is_ascii_alphanumeric)
}

// ---- small helpers over the declarations' JSON

/// An object's string of `key`.
fn str_field<'a>(obj: &'a Json, key: &str) -> Option<&'a str> {
    obj.get(key)?.as_str()
}

/// How many values an array or object holds (0 for another value).
fn count(v: &Json) -> usize {
    match v {
        Json::Array(a) => a.len(),
        Json::Object(o) => o.len(),
        _ => 0,
    }
}

/// The first `max` bytes of `s`, as the C's `%.Ns` showed them (cut back to a character's start, where the C could
/// cut one in two).
fn cut(s: &str, max: usize) -> &str {
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_the_cs() {
        // (FNV-1a 32 of "" is its offset basis)
        assert_eq!(word(""), "M811c9dc5");
        assert_eq!(word("local/seven-rupee"), "M37444242", "the vectors' word");
        assert!(id_ok("Rupee7"));
        assert!(!id_ok("9bad"));
        assert!(!id_ok(""));
        assert!(!id_ok("a_b"));
        assert!(!id_ok(&"a".repeat(ID + 1)));
        assert_eq!(Kind::from_name("changeActor"), Some(Kind::ChangeActor));
        assert_eq!(Kind::from_name("patrol"), Some(Kind::Patrol));
        assert_eq!(Kind::from_name("schedule"), Some(Kind::Schedule));
        assert_ne!(anchor_hash("a/b", "f", 7, 1), anchor_hash("a/b", "f", 7, 2));
        assert_ne!(anchor_hash("a/b", "f", 7, 1), anchor_hash("a/b", "f", 8, 1));
        assert_eq!(Kind::from_name("boat"), None);
        let rail = path_hash("local/seven-rupee", "Banc/Field/Field_Adult_Static.bcett.byml.zs", "Loop");
        assert_ne!(rail, path_hash("local/seven-rupee", "Banc/Field/Field_Child_Static.bcett.byml.zs", "Loop"));
        assert_ne!(rail, place_hash("local/seven-rupee", "Banc/Field/Field_Adult_Static.bcett.byml.zs", "Loop"));
        assert_ne!(path_point_hash(rail, 0), path_point_hash(rail, 1));
    }

    #[test]
    fn a_declaration_and_its_plan() {
        let mut c = Content::new("local/seven-rupee", "USen");
        let name = c.declare("actor", br#"{"id": "LuckyPot", "from": "Obj_Jar_A_01"}"#).unwrap();
        assert_eq!(name, "Obj_M37444242_LuckyPot");
        let e = c.declare("actor", br#"{"id": "LuckyPot", "from": "Obj_Other"}"#).unwrap_err();
        assert_eq!(e.to_string(), "the id \"LuckyPot\" is this mod's actor already");
        assert!(matches!(c.declare("boat", b"{}"), Err(DeclareError::UnknownKind { .. })));
        assert_eq!(c.declare("actor", b"[]").unwrap_err(), DeclareError::NotObject);
        let plan = c.plan();
        assert_eq!(
            plan,
            "{\"content\": 1, \"mod\": \"local/seven-rupee\", \"decls\": [\n  {\"kind\": \"actor\", \"def\": \
             {\"id\": \"LuckyPot\", \"from\": \"Obj_Jar_A_01\"}}\n]}\n"
        );
        let back = Content::from_plan("local/seven-rupee", "USen", plan.as_bytes()).unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back.entry(0).unwrap().name, "Obj_M37444242_LuckyPot");
        assert_eq!(Content::from_plan("local/other", "", plan.as_bytes()).unwrap_err(), PlanError::NotThisMods);
    }

    #[test]
    fn scripts_and_entries() {
        let mut c = Content::new("a/b", "");
        c.declare("actor", br#"{"id": "X", "from": "Obj_A", "scripts": ["mymod.Flee", "mymod.Hide"]}"#).unwrap();
        assert_eq!(c.script(0, 1), Some("mymod.Hide"));
        assert_eq!(c.script(0, 2), None);
        let e = c.entry(0).unwrap();
        assert_eq!((e.kind, e.id), (Kind::Actor, "X"));
    }
}
