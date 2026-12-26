//! Hot reload's rebuild of the RomFS layers while the game runs (the C's `hos_mods_hot` and `hot_layers` in
//! `host/mods.c`; docs/modding/dev.md, "Files, content and patches"). The watch ([`crate::watch`]) hands the
//! folders whose served files changed (a mod's `romfs/`, `patches/`, or anything of one with a content module) to
//! [`Loader::hot_layers`] at the frame's end:
//!
//! 1. a changed mod with a content module has its stage run again ([`LayersHost::stage`], `Loader::content_stage_one`):
//!    its plan is taken from the cache when its scripts are the same, and its outputs are made again only where they
//!    changed; its declarations replace its old ones in the runtime's services;
//! 2. every layer is added again into a new table beside the live one ([`content::layers::Layers::rebuild`]) and the
//!    merged-file step run over it, as at the start: what is the same is found made in `modcache/`;
//! 3. each path whose served file differs ([`content::layers::Builder::changes`]) is served anew from its next load,
//!    unless it needs a larger entry in the resource size table than the table the game read at the start (it reads it
//!    once): that path keeps its old file until the next start ([`content::layers::Builder::keep`]);
//! 4. the new table is published, and when a path served anew was opened since the map began loading, the reload of the
//!    map is offered ([`crate::services::reload`]), made at once in dev mode.
//!
//! The layers are the start's order and switches: once the Mods tab moved or switched a mod (the menu's restart
//! question), a change waits for the next start. The game's parts (its layers, RomFS, size table and content stage)
//! are given by the game side ([`Loader::set_layers_host`]); without them a change waits for the next start too.

use std::path::PathBuf;

use super::{Loader, log, same_path};
use crate::call::ModId;
use crate::services::Services;

/// Lines of paths changed the log names, a rebuild.
const HOT_LINES: usize = 16;

/// What a rebuild of the layers while the game runs needs of the game (`longshot-game`'s).
pub trait LayersHost: Send {
    /// The layers the game's opens read.
    fn layers(&self) -> &content::layers::Layers;
    /// The player's game and the host's files.
    fn rom(&self) -> &dyn content::merge::Rom;
    /// The host's sizes, for the resource size table's check.
    fn sizes(&self) -> Option<&dyn content::restbl::SizeHost>;
    /// Dev mode: the reload of the map is made at once.
    fn dev_mode(&self) -> bool;
    /// The content stage run again for the mod `id` (`Loader::content_stage_one`, on services of the stage's own):
    /// whether its content was added.
    fn stage(&self, loader: &mut Loader, id: &str) -> bool;
}

impl Loader {
    /// What hot reload's rebuild of the layers needs of the game: set before [`Loader::start`] (`game_init`'s).
    pub fn set_layers_host(&mut self, host: Box<dyn LayersHost>) {
        self.layers_host = Some(host);
    }

    /// The layers rebuilt while the game runs, for a change in the folders `roots` (see the module's doc). How many
    /// paths are served anew, `None` when nothing was rebuilt (it waits for the next start, said in the log).
    pub fn hot_layers(&mut self, services: &mut Services, roots: &[PathBuf]) -> Option<usize> {
        let rows: Vec<usize> = (0..self.rows.len())
            .filter(|&i| self.loads(&self.rows[i].id) && roots.iter().any(|r| same_path(&self.rows[i].path, r)))
            .collect();
        let names: Vec<&str> = rows.iter().map(|&i| self.rows[i].id.as_str()).collect();
        let names = if names.is_empty() { "a mod".to_owned() } else { names.join(", ") };
        if self.changed() != 0 {
            log(&format!(
                "mods: hot reload: {names}: files changed, but the Mods tab's order or switches changed since the start: \
                 they apply at the next start"
            ));
            return None;
        }
        let Some(host) = self.layers_host.take() else {
            log(&format!("mods: hot reload: {names}: files changed: they apply at the next start"));
            return None;
        };
        let out = self.hot_rebuild(services, host.as_ref(), &rows, &names);
        self.layers_host = Some(host);
        out
    }

    fn hot_rebuild(
        &mut self,
        services: &mut Services,
        host: &dyn LayersHost,
        rows: &[usize],
        names: &str,
    ) -> Option<usize> {
        let t0 = host_sys::time::now_ns();
        // (each changed mod's content module, run again or its plan kept; its declarations the session's once the new
        // layers are published, so scripts never look up outputs the old layers do not serve)
        let mut declared = Vec::new();
        for &i in rows {
            let id = self.rows[i].id.clone();
            if !self.manifest(&id).is_some_and(|m| m.content.is_some()) {
                continue;
            }
            let mid = ModId::new(id.as_str());
            if host.stage(self, &id) {
                let kept = self.content_kept.iter().find(|(k, _)| k == &mid).map(|(_, c)| c.clone());
                declared.push((mid, kept));
            } else {
                // (its module failed, or its outputs cannot be made: nothing of its content is served any more)
                self.rows[i].content_out = None;
                declared.push((mid, None));
            }
        }
        let mut b = match host.layers().rebuild() {
            Ok(b) => b,
            Err(e) => {
                log(&format!(
                    "mods: hot reload: {names}: files changed, and the layers cannot be rebuilt now ({e}): they apply \
                     at the next start"
                ));
                return None;
            }
        };
        self.build_layers(&mut b, Some(host.rom()), true);
        let changes = b.changes();
        let held = self.held_back(&b, host, &changes);
        for key in &held {
            b.keep(key);
        }
        let (mut served, mut loaded, mut first) = (0usize, 0u32, None);
        let mut lines = 0;
        for c in &changes {
            if held.contains(&c.key) {
                if lines < HOT_LINES {
                    log(&format!(
                        "mods: hot reload: {} changed, and needs a larger entry in the resource size table than the game \
                         read at the start: its old bytes are served until the next start",
                        c.rel
                    ));
                }
                lines += 1;
                continue;
            }
            // (the reload of the map: a path served anew that the game opened since its map began loading)
            if host.layers().opened(&c.key) {
                loaded += 1;
                first.get_or_insert_with(|| c.rel.clone());
            }
            if lines < HOT_LINES {
                let what = if c.now.is_some() && !c.is_dir { "served anew" } else { "the game's own file" };
                log(&format!("mods: hot reload: {} changed: {what} from its next load", c.rel));
            }
            lines += 1;
            served += 1;
        }
        if lines > HOT_LINES {
            log(&format!("mods: hot reload: and {} more paths changed", lines - HOT_LINES));
        }
        b.publish();
        for (mid, kept) in declared {
            match kept {
                Some(c) => services.content_added(&mid, c),
                None => services.content_forget(&mid),
            }
        }
        if let Some(rel) = first {
            crate::services::reload::RELOAD.ask(loaded, &rel);
        }
        self.tab_dirty = true;
        log(&format!(
            "mods: hot reload: {names}: rebuilt while the game runs, {served} paths served anew from their next load, \
             {} held to the next start, {} ms",
            held.len(),
            (host_sys::time::now_ns() - t0) / 1_000_000
        ));
        Some(served)
    }

    /// The changed paths that need a larger entry in the resource size table than the one the game read at the start
    /// (the C's `hot_fits`): the table fitted to the new layers ([`content::restbl::fit`]) against the start's, entry
    /// by entry. None when the start fitted no table (no size table read: nothing to hold to). When the tables cannot
    /// be read or fitted, every changed file (said in the log): the check fails closed.
    fn held_back(
        &self,
        b: &content::layers::Builder<'_>,
        host: &dyn LayersHost,
        changes: &[content::layers::Change],
    ) -> Vec<String> {
        let files = || changes.iter().filter(|c| c.now.is_some() && !c.is_dir);
        let Some(start) = &self.start_sizes else { return Vec::new() };
        let all = |why: &str| {
            log(&format!(
                "mods: hot reload: the resource size table cannot be checked ({why}): every changed file is held to the \
                 next start"
            ));
            files().map(|c| c.key.clone()).collect()
        };
        let Some(sizes) = host.sizes() else { return all("the host has no sizes") };
        let fit = match content::restbl::fit(b.table(), sizes) {
            Ok(Some(fit)) => fit,
            Ok(None) => return Vec::new(), // (the layers serve no file: nothing to hold)
            Err(e) => return all(&format!("it cannot be fitted: {e}")),
        };
        // (nothing raised over the game's table: every file fits what the start served, which is at least it)
        let Some(table) = fit.table.as_deref() else { return Vec::new() };
        let Ok(new) = content::restbl::Restbl::parse(table) else { return all("the fitted table does not parse") };
        let start = match start {
            Some(t) => content::restbl::Restbl::parse(t).ok(),
            None => sizes
                .game_table()
                .and_then(|rel| sizes.game_zs(&rel))
                .and_then(|raw| content::restbl::Restbl::parse(&raw).ok()),
        };
        let Some(start) = start else { return all("the start's table cannot be read") };
        files()
            .filter(|c| {
                let k = content::restbl::key(&c.rel);
                new.get(k).is_some_and(|n| start.get(k).is_none_or(|s| n > s))
            })
            .map(|c| c.key.clone())
            .collect()
    }
}
