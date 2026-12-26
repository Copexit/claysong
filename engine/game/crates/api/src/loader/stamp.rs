//! The mods as a build would take them now, as the game sees them (`mods-stamp`: the builder makes the same stamp from
//! its own read of the mods folder, writes it into the build record and compares it before it starts the game; the
//! tests hold the two the same).
//!
//! The facts are the scan's: each manifest mod's code files and hash ([`Loader::code_status`]'s), the trust file's
//! acceptances, `profile.json`'s order and switches, and the build's switch table (`exefs_switch.txt`). `mods-stamp` makes
//! the list from them as the builder's `game_files::code_mods::stamp` does from its own. Only manifest mods count, as
//! the builder builds no other: a mod of the emulators' layout still loads as before, but no build takes its code.

use mods_stamp::{Choices, Found, Stamp};

use super::{Loader, RowKind, code_hash, switch};

impl Loader {
    /// The stamp of the mods now, after [`Loader::scan`]: what the builder would write into the record if it built the
    /// game now.
    #[must_use]
    pub fn mods_stamp(&self) -> Stamp {
        let found: Vec<Found> = (0..self.rows.len()).filter_map(|i| self.stamp_found(i)).collect();
        let list: Vec<(String, bool)> = self.list.mods.iter().map(|m| (m.id.clone(), m.enabled)).collect();
        let table = self
            .cfg
            .disk
            .read(&self.cfg.game_dir.join(switch::FILE), switch::FILE_MAX)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        let switches = mods_stamp::switch_mods(&table);
        mods_stamp::stamp(&found, Choices { list: &list, switches: &switches, broken: self.list_bad })
    }

    /// Row `i` as the stamp takes it: a manifest mod with code (not a system mod). A mod of the emulators' layout is
    /// never in it: the builder neither stamps nor builds one.
    fn stamp_found(&self, i: usize) -> Option<Found> {
        let r = &self.rows[i];
        match r.kind {
            RowKind::Manifest { .. } if !r.system => {
                let files = self.code_files(i);
                let accepted = self.trusted(&r.id).and_then(|e| e.string("accepted")).flatten();
                let names: Vec<String> = files.iter().map(|(n, _)| n.clone()).collect();
                Some(Found {
                    id: r.id.clone(),
                    manifest: true,
                    code_hash: (!files.is_empty()).then(|| code_hash(&files)),
                    accepted,
                    observe_only: self.observe_only(i, &names),
                    files: names,
                })
            }
            _ => None,
        }
    }
}
