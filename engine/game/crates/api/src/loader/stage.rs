//! The content stage (Modding API spec 6.2; the C's `host/modapi/content.c` and its caller in `host/mods.c`): each
//! loading mod's content module (mod.toml's `"content"`) run once while the game starts, before the game opens its
//! first file, in the list's order. `game_init` runs it ([`Loader::content_stage`]) between the loader's scan and the
//! layers' publish, on services of its own: the stage's runtimes are in the content context (no game, no frames, no
//! events), and the declarations it kept are given to the runtime's services at the first acquire phase
//! ([`Loader::start`], [`Services::content_added`]), so `owner/name:id` names resolve for the whole session.
//!
//! A mod's stage, in order: its grants checked as its script's start checks them (every permission it requires
//! granted: `content.add` or `content.patch` among them), [`Services::content_begin`], the module run
//! ([`ContentRunner`]), [`Services::content_end`]; then the outputs made ([`content::plan::Content::outputs`]) and
//! written. A module that fails adds nothing. Cached by content in the game folder's `modcache/content/`:
//!
//! - `plans/<key>.json`: the declarations (`plan.json`), by the content of the mod's script files and mod.toml, the
//!   other files' paths, sizes and times of writing (its data, which a JSON module or `claysong/files` reads), and the
//!   values of its settings marked `restart`: a start with the same ones runs no script, and its plan goes through
//!   [`Services::content_added`] as the module's own declarations would. A plan with saved flags is not taken while the
//!   mod lacks `save.flags` (the module runs again, and says why).
//! - `<key>/`: the outputs, by the plan, the game files they name and the mod's files they copy (size, last write):
//!   a start with the same ones writes nothing. [`Loader::publish_layers`] serves them as the mod's own files: its
//!   `romfs/` as its romfs folder, its `patches/` as its patches, its `packs/<name>.txt` as new packs
//!   (`content::merge`).
//!
//! A mod whose tree adds nodes has the game's tree schema made first (`modcache/ainb-schema.txt`,
//! [`content::merge::ainb_schema`]), once a run: its new packs' trees are checked by it.
//!
//! Hot reload runs one mod's stage again when its folder changes while the game runs ([`Loader::content_stage_one`]).
//!
//! With no mod that has a content module, nothing here runs (and `game_init` makes no services for it).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use content::merge::Rom;
use content::plan::{Content, Game, GameFiles, GameModel, GameSchedule, OutputFile};

use super::{Loader, RowKind, log, warn};
use crate::bindings::Permission;
use crate::call::ModId;
use crate::disk::EntryKind;
use crate::manifest::ModManifest;
use crate::perms::Grants;
use crate::script::{ContentModule, ContentRunner};
use crate::services::Services;
use crate::services::host::AudioDecode;

/// The stage's folder in `modcache/`.
pub const CONTENT_DIR: &str = "content";
/// Script files a plan's key reads, at most.
const PLAN_FILES: usize = 512;
/// A script file's most bytes read for the key (`MODRT_MODULE_MAX`).
const SCRIPT_MAX: usize = 8 << 20;
/// A file of the mod's the outputs copy (a model, a texture, an animation), at most.
const ASSET_MAX: usize = 64 << 20;
/// A `bwav:` sound's samples, decoded, at most (128 MiB: about 11 minutes of 48 kHz stereo).
const SOUND_MAX: usize = 128 << 20;
/// A kept plan's most bytes.
const PLAN_MAX: usize = 16 << 20;
/// How deep the mod's folder is walked for the key.
const WALK_DEPTH: usize = 8;
/// The pause menu's table (an item's slot).
const POUCH_TABLE: &str = "UI/Pouch/PouchTable/PouchTable.game__ui__PouchTable.bgyml";

const SEED: u64 = 0xcbf2_9ce4_8422_2325;

fn mix(h: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(h, |h, &c| (h ^ u64::from(c)).wrapping_mul(0x100_0000_01b3))
}

fn mix_str(h: u64, s: &str) -> u64 {
    mix(mix(h, s.as_bytes()), &[0])
}

/// A script module's name (what the plan's key reads by content): JavaScript, or the TypeScript the game compiles; and
/// the manifest (`mod.toml`).
fn script_name(name: &str) -> bool {
    name.ends_with(".js")
        || name.ends_with(".mjs")
        || (name.ends_with(".ts") && !name.ends_with(".d.ts"))
        || name.ends_with(".tsx")
        || (name.ends_with(".mts") && !name.ends_with(".d.mts"))
        || crate::manifest::file::is_name(name)
}

/// What the outputs read of the player's game: its text archives, tables, flag list and pause-menu table.
#[derive(Debug, Default)]
struct Facts {
    mals: Vec<String>,
    tables: [Option<String>; 3],
    flags: Option<String>,
    pouch: Option<String>,
}

/// The last file by name of a folder of the game's whose name starts with `prefix` and ends with `suffix`.
fn last_of(rom: &dyn Rom, dir: &str, prefix: &str, suffix: &str) -> Option<String> {
    rom.game_list(dir)?
        .into_iter()
        .filter(|(n, is_dir)| !is_dir && n.starts_with(prefix) && n.ends_with(suffix) && n.len() < 100)
        .map(|(n, _)| n)
        .max()
        .map(|n| format!("{dir}/{n}"))
}

fn facts(rom: &dyn Rom) -> Facts {
    let mut mals: Vec<String> = rom
        .game_list("Mals")
        .unwrap_or_default()
        .into_iter()
        .filter(|(n, is_dir)| !is_dir && n.ends_with(".sarc.zs") && n.len() < 80)
        .map(|(n, _)| format!("Mals/{n}"))
        .collect();
    mals.sort();
    mals.truncate(32);
    let prefix = ["ActorInfo.Product.", "GameActorInfo.Product.", "PouchActorInfo.Product."];
    Facts {
        mals,
        tables: prefix.map(|p| last_of(rom, "RSDB", p, ".rstbl.byml.zs")),
        flags: last_of(rom, "GameData", "GameDataList.Product.", ".byml.zs"),
        pouch: [POUCH_TABLE.to_owned(), format!("{POUCH_TABLE}.zs")].into_iter().find(|p| rom.game_size(p).is_some()),
    }
}

/// The player's game as the outputs read it.
struct GameRom<'a>(&'a dyn Rom);

impl GameRom<'_> {
    fn model_file(&self, project: &str, fmdb: &str) -> bool {
        ["zs", "mc"].iter().any(|e| self.0.game_size(&format!("Model/{project}.{fmdb}.bfres.{e}")).is_some())
    }
}

impl GameFiles for GameRom<'_> {
    fn model_of(&self, name: &str) -> Result<GameModel, String> {
        if !name.contains('.')
            && let Some(pack) = self.0.game(&format!("Pack/Actor/{name}.pack.zs"))
        {
            // (an actor's: its ModelInfo, through its ActorParam's $parent chain)
            let (doc, _) = content::pack::component(&pack, name, "ModelInfo")
                .map_err(|e| format!("the game's {name} has no model ({e})"))?;
            let get = |k: &str| {
                doc.root.as_ref().and_then(|r| r.get(k)).and_then(content::byml::Node::text).filter(|s| !s.is_empty())
            };
            let (Some(project), Some(fmdb)) = (get("ModelProjectName"), get("FmdbName")) else {
                return Err(format!("the game's {name} has no model (its ModelInfo names none)"));
            };
            if !self.model_file(project, fmdb) {
                return Err(format!(
                    "the game's {name} names the model {project}.{fmdb}, which is no file of the game's"
                ));
            }
            return Ok(GameModel { project: project.to_owned(), fmdb: fmdb.to_owned() });
        }
        let (project, fmdb) = name.split_once('.').unwrap_or((name, name));
        if self.model_file(project, fmdb) {
            return Ok(GameModel { project: project.to_owned(), fmdb: fmdb.to_owned() });
        }
        Err(format!("the game has no actor {name} and no model Model/{project}.{fmdb}.bfres.zs"))
    }

    fn file(&self, path: &str) -> Option<Vec<u8>> {
        self.0.game(path)
    }

    fn schedule_of(&self, actor: &str) -> Result<GameSchedule, String> {
        let Some(pack) = self.0.game(&format!("Pack/Actor/{actor}.pack.zs")) else {
            return Err(format!("the game has no actor {actor}"));
        };
        let Some(file) = content::pack::reference(&pack, actor, "AISchedule") else {
            return Err(format!("the game's {actor} has no schedule (no AISchedule component)"));
        };
        // (its pack's member, or a file of the RomFS: the game keeps its NPCs' schedules there)
        let bytes = content::pack::member_bytes(&pack, &file).map(<[u8]>::to_vec).or_else(|| self.0.game(&file));
        let Some(bytes) = bytes else {
            return Err(format!("the game's {actor} names the schedule {file}, which is no file of the game's"));
        };
        let doc = content::byml::Document::read(&bytes)
            .map_err(|e| format!("the game's schedule {file} cannot be read ({e})"))?;
        let default = doc.root.as_ref().and_then(|r| r.get("DefaultSchedule"));
        Ok(GameSchedule {
            conditional: doc
                .root
                .as_ref()
                .and_then(|r| r.get("ConditionalSchedule"))
                .and_then(content::byml::Node::as_array)
                .map(|list| list.iter().map(|c| c.get("ActionSchedule").is_some()).collect())
                .unwrap_or_default(),
            default: default.is_some(),
            actions: default.is_some_and(|d| d.get("ActionSchedule").is_some()),
            file,
        })
    }

    fn runs(&self, actor: &str) -> Result<bool, String> {
        let Some(pack) = self.0.game(&format!("Pack/Actor/{actor}.pack.zs")) else {
            return Err(format!("the game has no actor {actor}"));
        };
        // (an actor with no Animation component has no clips at all)
        let Ok((doc, _)) = content::pack::component(&pack, actor, "Animation") else { return Ok(false) };
        let list = doc.root.as_ref().and_then(|r| r.get("AnimationResources")).and_then(content::byml::Node::as_array);
        Ok(list.into_iter().flatten().any(|r| {
            let project = r.get("ModelProjectName").and_then(content::byml::Node::text).unwrap_or_default();
            !project.is_empty()
                && self
                    .0
                    .game(&format!("Model/{project}.anim.bfres.zs"))
                    .is_some_and(|b| content::assets::anim_named(&b, &content::plan::RUN_CLIPS))
        }))
    }
}

/// The file of the mod's a recipe or a copy names (`zs:<file>`, `bntx:<format>:<file>`, `bwav:<loop>:<file>`, or
/// the path itself).
fn recipe_file(from: &str) -> &str {
    if let Some(f) = from.strip_prefix("zs:") {
        return f;
    }
    for r in ["bntx:", "bwav:"] {
        if let Some(rest) = from.strip_prefix(r) {
            return rest.split_once(':').map_or("", |(_, f)| f);
        }
    }
    from
}

/// A path the outputs name, kept inside the stage's folder.
fn out_ok(rel: &str) -> bool {
    !rel.is_empty() && !rel.contains(['\\', ':']) && rel.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
}

impl Loader {
    /// Whether a loading mod has a content module: the stage has something to run.
    #[must_use]
    pub fn has_content_modules(&self) -> bool {
        self.rows
            .iter()
            .any(|r| r.is_manifest() && self.loads(&r.id) && self.manifest(&r.id).is_some_and(|m| m.content.is_some()))
    }

    /// The content stage (see the module's doc): each loading mod's content module run (or its plan taken from the
    /// cache) in the list's order, its outputs made in `modcache/content/`, for [`Loader::publish_layers`] to serve
    /// and [`Loader::start`] to give the runtime's services. `services` are the stage's (a test's may be the
    /// runtime's); `rom` reads the player's game. After [`Loader::scan`] (run first when it has not). How many mods'
    /// content was added.
    pub fn content_stage(&mut self, services: &mut Services, runner: &mut dyn ContentRunner, rom: &dyn Rom) -> usize {
        self.scan();
        let mut added = 0;
        for i in 0..self.rows.len() {
            let r = &self.rows[i];
            if !r.is_manifest()
                || r.chosen.is_none()
                || !self.loads(&r.id)
                || matches!(r.kind, RowKind::NativeSystem(_))
            {
                continue;
            }
            let Some(m) = self.manifest(&r.id) else { continue };
            let Some(module) = m.content.clone() else { continue };
            if self.stage_one(services, runner, rom, i, &m, &module) {
                added += 1;
            }
        }
        added
    }

    /// The content stage of the loading mod `id` alone (hot reload's, when its folder changed while the game runs:
    /// [`Loader::hot_layers`]): its plan taken from the cache when its scripts are the same, else its module run again,
    /// and its outputs found made or made now. `services` and `runner` are the stage's own, as at the start. Whether
    /// its content was added (its row's outputs kept for the layers' rebuild).
    pub fn content_stage_one(
        &mut self,
        services: &mut Services,
        runner: &mut dyn ContentRunner,
        rom: &dyn Rom,
        id: &str,
    ) -> bool {
        let Some(i) = self.row(id) else { return false };
        let r = &self.rows[i];
        if !r.is_manifest() || r.chosen.is_none() || !self.loads(id) || matches!(r.kind, RowKind::NativeSystem(_)) {
            return false;
        }
        let Some(m) = self.manifest(id) else { return false };
        let Some(module) = m.content.clone() else { return false };
        self.stage_one(services, runner, rom, i, &m, &module)
    }

    /// What a content module may use: everything its manifest requires granted (a system mod: all it lists).
    fn stage_grants(&self, services: &Services, i: usize, m: &ModManifest) -> Result<Grants, String> {
        let r = &self.rows[i];
        if r.system {
            return Ok(m.all_permissions().map(|(p, _)| p.clone()).collect());
        }
        if let Some((name, _)) = m.all_permissions().find(|(p, _)| p.schema().system()) {
            return Err(format!("it asks for {name}, which only Claysong's built-in mods may hold"));
        }
        let have = services.perms.borrow().granted(&r.id);
        let mut grants = Grants::default();
        let mut missing = Vec::new();
        for (p, optional) in m.all_permissions() {
            if have.has(p) {
                grants.insert(p.clone());
            } else if !optional {
                missing.push(p.to_string());
            }
        }
        if !missing.is_empty() {
            return Err(format!("it waits for the player to grant: {}", missing.join(", ")));
        }
        Ok(grants)
    }

    /// The folder a loading mod's content module runs in (a package unpacked into the cache first).
    fn stage_root(&mut self, i: usize) -> Result<PathBuf, String> {
        let c = self.rows[i].chosen.ok_or("not chosen")?;
        if !self.found[c].package {
            return Ok(self.found[c].path.clone());
        }
        if let Some(root) = self.rows[i].root.clone() {
            return Ok(root);
        }
        let root = self.unpack(c)?;
        self.rows[i].root = Some(root.clone());
        Ok(root)
    }

    /// The plan's key: the mod's script files and mod.toml by content, its other files by path, size and last write,
    /// and its settings marked `restart` by value.
    fn plan_key(&self, services: &Services, id: &ModId, root: &Path, m: &ModManifest) -> u64 {
        let mut h = mix_str(SEED, "claysong content plan 1");
        h = mix_str(mix_str(h, crate::bindings::API_VERSION), "content 1");
        for s in m.settings.iter().filter(|s| s.restart) {
            h = mix_str(h, &s.id);
            let v = services.settings.borrow().value(&services.storage.borrow(), id.as_str(), m, &s.id);
            h = mix_str(h, v.as_deref().unwrap_or("(none)"));
        }
        let (mut names, mut others) = (Vec::new(), 0u64);
        self.key_walk(root, "", 0, &mut names, &mut others);
        h = mix(h, &others.to_le_bytes());
        names.sort();
        for n in names {
            h = mix_str(h, &n);
            h = match self.cfg.disk.read_inside(root, &n, SCRIPT_MAX) {
                Ok(b) => mix(h, &b),
                Err(_) => mix_str(h, "(unreadable)"),
            };
        }
        h
    }

    fn key_walk(&self, root: &Path, rel: &str, depth: usize, names: &mut Vec<String>, others: &mut u64) {
        if depth >= WALK_DEPTH {
            return;
        }
        let dir = if rel.is_empty() { root.to_path_buf() } else { root.join(rel) };
        let Some(mut entries) = self.cfg.disk.list(&dir) else { return };
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        for e in entries {
            let Some(name) = e.name else { continue };
            if name.starts_with('.')
                || names.len() >= PLAN_FILES
                || (depth == 0 && matches!(name.as_str(), "node_modules" | "romfs" | "patches"))
            {
                continue;
            }
            let sub = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            match e.kind {
                EntryKind::Dir => self.key_walk(root, &sub, depth + 1, names, others),
                EntryKind::File if script_name(&sub) => names.push(sub),
                EntryKind::File => {
                    let (size, at) = self.cfg.disk.meta(&root.join(&sub)).unwrap_or((0, 0));
                    *others =
                        others.wrapping_add(mix(mix(mix_str(SEED, &sub), &size.to_le_bytes()), &at.to_le_bytes()));
                }
                EntryKind::Other => {}
            }
        }
    }

    /// One mod's stage: `true` with its outputs' folder kept in its row and its declarations for the runtime.
    fn stage_one(
        &mut self,
        services: &mut Services,
        runner: &mut dyn ContentRunner,
        rom: &dyn Rom,
        i: usize,
        m: &Arc<ModManifest>,
        module: &str,
    ) -> bool {
        let t0 = host_sys::time::now_ns();
        let id = ModId::new(self.rows[i].id.as_str());
        let system = self.rows[i].system;
        services.perms.get_mut().listed(id.as_str(), self.rows[i].listed_granted.as_deref(), system);
        let grants = match self.stage_grants(services, i, m) {
            Ok(g) => g,
            Err(why) => {
                warn(&format!("mods: {id}: its content module is not run: {why}"));
                return false;
            }
        };
        let root = match self.stage_root(i) {
            Ok(r) => r,
            Err(why) => {
                warn(&format!("mods: {id}: its content module is not run: {why}"));
                return false;
            }
        };
        services.set_manifest(&id, Some(Arc::clone(m)));
        services.set_mod_root(&id, Some(root.clone()));
        // (granted, and the run plays in the mod's own profile that is not vanilla-compatible: the player's saves never
        // get a mod's flags)
        let allow_saved = grants.holds(Permission::SaveFlags) && services.plays_in_flags_profile(id.as_str());
        let lang = m.default_language.as_deref().unwrap_or("").to_owned();
        let base = self.cfg.cache_dir.join(CONTENT_DIR);
        let plan_path = base.join("plans").join(format!("{:016x}.json", self.plan_key(services, &id, &root, m)));
        // (the declarations: the plan made before of the same files, else the content module run now)
        let kept = match self.cfg.disk.read(&plan_path, PLAN_MAX) {
            Ok(text) => match Content::from_plan(id.as_str(), &lang, &text) {
                Ok(c) if !allow_saved && c.saved_flags() > 0 => {
                    log(&format!(
                        "mods: {id}: content: the kept plan declares saved flags, and save.flags is not granted: its module runs again"
                    ));
                    None
                }
                Ok(c) => Some(c),
                Err(e) => {
                    log(&format!("mods: {id}: content: the kept plan is not used ({e}): its module runs again"));
                    None
                }
            },
            Err(_) => None,
        };
        let ran = kept.is_none();
        let c = if let Some(c) = kept {
            services.content_added(&id, c.clone());
            c
        } else {
            services.perms.get_mut().started(id.as_str(), grants);
            services.content_begin(&id, &lang, allow_saved);
            let run = runner.run(services, &ContentModule { id: &id, root: &root, module, system });
            services.perms.get_mut().gone(id.as_str());
            if let Err(why) = run {
                services.content_abort();
                warn(&format!(
                    "mods: {id}: its content module ({module}) failed: {why}: nothing of its content is added"
                ));
                return false;
            }
            let Some(c) = services.content_end() else { return false };
            if !(self.cfg.disk.make_dirs(&base.join("plans"))
                && self.cfg.disk.write_atomic(&plan_path, c.plan().as_bytes()))
            {
                warn(&format!(
                    "mods: {id}: content: its plan cannot be kept ({}): its module runs again at the next start",
                    plan_path.display()
                ));
            }
            c
        };
        // (a tree that adds nodes: the game's tree schema, which the new packs' trees are checked by, made once a run)
        if c.adds_nodes() && !self.schema_checked {
            self.schema_checked = true;
            content::merge::ainb_schema(rom, &self.cfg.cache_dir);
        }
        let decoder = services.hosts().decode;
        let Some((dir, made)) = self.stage_outputs(&id, &root, &c, rom, decoder.as_deref()) else {
            services.content_forget(&id);
            return false;
        };
        let mut counts = std::collections::BTreeMap::<&str, usize>::new();
        for e in c.entries() {
            *counts.entry(e.kind.name()).or_default() += 1;
        }
        let said: Vec<String> = counts.iter().map(|(k, n)| format!("{n} {k}")).collect();
        log(&format!(
            "mods: {id}: content: {} ({}, {}), {} ms",
            if said.is_empty() { "nothing declared".to_owned() } else { said.join(", ") },
            if ran { "its module run" } else { "the plan kept" },
            match made {
                Some(0) => "nothing to make",
                Some(_) => "made now",
                None => "made before",
            },
            (host_sys::time::now_ns() - t0) / 1_000_000
        ));
        self.rows[i].content_out = Some(dir);
        self.content_kept.retain(|(k, _)| k != &id);
        self.content_kept.push((id, c));
        true
    }

    /// A stage's outputs made in `modcache/content/<key>/` (found made before, or written now, `plan.json` last): the
    /// folder, and how many files were written now (`None`: made before). `None` when they cannot be made.
    fn stage_outputs(
        &self,
        id: &ModId,
        root: &Path,
        c: &Content,
        rom: &dyn Rom,
        decoder: Option<&dyn AudioDecode>,
    ) -> Option<(PathBuf, Option<usize>)> {
        if c.has_independent_item_slots() && !game_core::equipment::independent_slots_available() {
            warn(&format!("mods: {id}: this game build does not support independent item slots"));
            return None;
        }
        let disk = self.cfg.disk.as_ref();
        let f = facts(rom);
        let mals: Vec<&str> = f.mals.iter().map(String::as_str).collect();
        let game_rom = GameRom(rom);
        let game = Game {
            mals: &mals,
            actor_info: f.tables[0].as_deref(),
            game_actor_info: f.tables[1].as_deref(),
            pouch_actor_info: f.tables[2].as_deref(),
            game_data_list: f.flags.as_deref(),
            pouch_table: f.pouch.as_deref(),
            files: Some(&game_rom),
        };
        if c.entries().any(|e| e.kind == content::plan::Kind::Flag) && f.flags.is_none() {
            warn(&format!("mods: {id}: content: the game has no GameData/GameDataList file: its flags are not added"));
        }
        let outputs = match c.outputs(&game) {
            Ok(o) => o,
            Err(e) => {
                warn(&format!("mods: {id}: its content cannot be made: {e}"));
                return None;
            }
        };
        // (the key: the plan's outputs, the mod's files they copy by size and last write)
        let mut key = mix(mix_str(SEED, "claysong content outputs"), &content::plan::VERSION.to_le_bytes());
        for o in &outputs {
            key = mix_str(key, &o.path);
            match &o.file {
                OutputFile::Bytes(b) => key = mix(key, b),
                OutputFile::Copy { from } => {
                    key = mix_str(key, from);
                    let (size, at) = disk.meta(&root.join(recipe_file(from))).unwrap_or((0, 0));
                    key = mix(mix(key, &size.to_le_bytes()), &at.to_le_bytes());
                }
            }
        }
        let dir = self.cfg.cache_dir.join(CONTENT_DIR).join(format!("{key:016x}"));
        if disk.kind(&dir.join("plan.json")) == Some(EntryKind::File) {
            return Some((dir, None));
        }
        let mut written = 0;
        for o in &outputs {
            if !out_ok(&o.path) {
                continue;
            }
            let path = dir.join(&o.path);
            let made = match &o.file {
                OutputFile::Bytes(b) => path.parent().is_some_and(|p| disk.make_dirs(p)) && disk.write_atomic(&path, b),
                OutputFile::Copy { from } => match self.make_copy(root, &o.path, from, &path, rom, decoder) {
                    Ok(()) => true,
                    Err(why) => {
                        // (the rest is still made: a missing model leaves the actor with its own)
                        warn(&format!("mods: {id}: content: {} is not made: {why}", o.path));
                        continue;
                    }
                },
            };
            if !made {
                warn(&format!("mods: {id}: its content cannot be made: {} cannot be written", path.display()));
                return None;
            }
            written += 1;
        }
        Some((dir, Some(written)))
    }

    /// One copied or made output: a file of the mod's as it is (`<file>`), as a zstd frame (`zs:<file>`), a PNG or KTX2
    /// made a BNTX texture (`bntx:<bc7|rgba8>-<srgb|unorm>:<file>`), or a WAV or Ogg Vorbis sound made the game's
    /// stream at `rel` (`bwav:<game|none|sample>:<file>`: its channels, and its loop as asked).
    fn make_copy(
        &self,
        root: &Path,
        rel: &str,
        from: &str,
        path: &Path,
        rom: &dyn Rom,
        decoder: Option<&dyn AudioDecode>,
    ) -> Result<(), String> {
        let disk = self.cfg.disk.as_ref();
        let read =
            |file: &str| disk.read_inside(root, file, ASSET_MAX).map_err(|e| format!("{file} cannot be read: {e}"));
        if !path.parent().is_some_and(|p| disk.make_dirs(p)) {
            return Err(format!("{} cannot be made", path.display()));
        }
        if let Some(file) = from.strip_prefix("zs:") {
            let data = read(file)?;
            return if rom.write(path, &data, true) { Ok(()) } else { Err("it cannot be written".into()) };
        }
        match content::assets::recipe::Recipe::parse(from) {
            Some(content::assets::recipe::Recipe::Bntx { bc7, srgb, file }) => {
                let bntx = content::assets::recipe::make_bntx(rel, bc7, srgb, file, &read(file)?)?;
                return if rom.write(path, &bntx, true) { Ok(()) } else { Err("it cannot be written".into()) };
            }
            Some(content::assets::recipe::Recipe::Bwav { how, file }) => {
                // (the game's stream it replaces says the channels and whether it loops)
                let game = rel.strip_prefix("romfs/").unwrap_or(rel);
                let head = rom.game(game).ok_or_else(|| format!("the game has no {game} for {file} to replace"))?;
                let stream = content::assets::bwav::stream(game, &head)?;
                let pcm = crate::services::audio_mix::decode_whole(&read(file)?, SOUND_MAX, decoder)
                    .map_err(|e| format!("{file}: {e}"))?;
                let bwav =
                    content::assets::bwav::from_sound(&pcm.samples, usize::from(pcm.channels), pcm.rate, stream, how)
                        .map_err(|e| format!("{file}: {e}"))?;
                return if rom.write(path, &bwav, false) { Ok(()) } else { Err("it cannot be written".into()) };
            }
            _ => {}
        }
        let data = read(from)?;
        if disk.write_atomic(path, &data) { Ok(()) } else { Err("it cannot be written".into()) }
    }
}
