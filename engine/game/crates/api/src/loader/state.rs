//! `profile.json` written again with what the Mods tab changed ([`Loader::write_state`]).

use std::path::Path;
use std::sync::Arc;

use super::list::{self, ListMod, ModsList};
use super::{Loader, Row, log};

impl Loader {
    fn tab_moved(&self) -> bool {
        self.synced.len() != self.rows.len() || self.synced.iter().zip(&self.rows).any(|(s, r)| s.0 != r.id)
    }

    fn tab_switched(&self, r: &Row) -> bool {
        self.synced.iter().find(|s| s.0 == r.id).is_none_or(|s| s.1 != r.enabled)
    }

    /// `profile.json` written again: the file as it is now (the launcher may have written it since the start) with what
    /// the Mods tab changed in this run, and nothing else of the tab's: a switch the tab changed is the tab's, the
    /// others stay the file's; the order is the tab's when the tab moved a mod, else the file's. An entry of a mod
    /// that is not there stays in its place, with what else it holds; a mod the file did not name gets an entry, after
    /// the others. A file that is not a list is left as it is, the change not saved. `true` when written; else the
    /// change is kept for the next write.
    pub(super) fn write_state(&mut self) -> bool {
        if self.cfg.safe_start {
            return false;
        }
        let Some(path) = self.cfg.list_path() else { return false };
        let disk = Arc::clone(&self.cfg.disk);
        if disk.kind(&path).is_some() {
            let why = match disk.read(&path, list::LIST_MAX - 1).map(|t| ModsList::parse(&t)) {
                Ok(Ok(now)) => {
                    self.list = now;
                    None
                }
                Err(crate::disk::DiskError::Io(why)) => {
                    Some(format!("cannot be opened now ({why}): the change is kept and written at the next one"))
                }
                // (a profile's file is more than the list: never put aside for one of the tab's own)
                Ok(Err(why)) => {
                    Some(format!("is not a profile's list of mods ({why}): left as it is, the change is not saved"))
                }
                Err(e) => Some(format!("cannot be read ({e}): left as it is, the change is not saved")),
            };
            if let Some(why) = why {
                log(&format!("mods: {} {why}", path.display()));
                self.unsaved = true;
                return false;
            }
        }
        let old = std::mem::take(&mut self.list.mods);
        let moved = self.tab_moved();
        let n = self.rows.len();
        // (each row's entry in the file, None none; each entry's row, None for a mod not there)
        let mut entry: Vec<Option<usize>> = vec![None; n];
        let mut owner: Vec<Option<usize>> = vec![None; old.len()];
        let mut named: Vec<bool> = vec![true; n];
        for i in 0..n {
            if let Some(e) = (0..old.len()).find(|&e| owner[e].is_none() && old[e].id == self.rows[i].id) {
                entry[i] = Some(e);
                owner[e] = Some(i);
            }
            // (a system mod gets an entry only once the player switched it: until then its manifest's default holds; a
            // development mod never gets one, it is not the profile's)
            if (self.rows[i].system && entry[i].is_none() && !self.tab_switched(&self.rows[i])) || self.rows[i].dev {
                named[i] = false;
            }
        }
        let mods_dir = self.cfg.mods_dir();
        let written = |l: &Self, i: usize, e: Option<usize>| -> ListMod {
            let mut m = e.map_or_else(
                || {
                    let mut m = ListMod::new(l.rows[i].id.clone(), true);
                    // (a manual mod new to the list: where it is, "mods/<its folder>")
                    let name = mods_dir.as_deref().and_then(|d| l.rows[i].path.strip_prefix(d).ok());
                    if let Some(name) =
                        name.and_then(Path::to_str).filter(|n| !n.is_empty() && !n.contains(['/', '\\']))
                    {
                        m.set_string("path", &format!("{}/{name}", profile_mods::MODS));
                    }
                    m
                },
                |e| old[e].clone(),
            );
            if e.is_none() || l.tab_switched(&l.rows[i]) {
                m.enabled = l.rows[i].enabled;
            }
            m
        };
        let mut out = Vec::with_capacity(old.len() + n);
        let mut k = 0;
        for e in 0..=old.len() {
            if e < old.len() && owner[e].is_none() {
                out.push(old[e].clone());
            } else if e < old.len() && !moved {
                let i = owner[e].expect("an owned entry");
                out.push(written(self, i, Some(e)));
            } else {
                // (the tab's order: a mod's place is filled with the next mod of the tab's list; after the last place,
                // the rest)
                while k < n {
                    let i = k;
                    k += 1;
                    if !named[i] || (!moved && entry[i].is_some()) {
                        continue;
                    }
                    out.push(written(self, i, entry[i]));
                    if e < old.len() {
                        break;
                    }
                }
            }
        }
        // (a folder mod run linked in is this run's alone: the profile keeps its own entry for that id as it was, and
        // gets none when it had none)
        let dev: Vec<&str> = self.rows.iter().filter(|r| r.dev).map(|r| r.id.as_str()).collect();
        out.retain(|m| !dev.contains(&m.id.as_str()) || old.iter().any(|o| o.id == m.id));
        for m in &mut out {
            if dev.contains(&m.id.as_str())
                && let Some(o) = old.iter().find(|o| o.id == m.id)
            {
                *m = o.clone();
            }
        }
        for m in &mut out {
            if let Some((_, g)) = self.granted_now.iter().find(|(id, _)| *id == m.id) {
                m.set_raw("granted", g.clone());
            }
        }
        if let Some(sink) = &self.list_sink {
            // (the builder writes the profile under its edit lock: the entries it has, the tab's switches, order and
            // grants (never the unsafe tier's, the trust file's). A mod the profile does not name is not the builder's
            // to take from the game)
            let mods: Vec<(String, bool, Option<String>)> = out
                .iter()
                .filter(|m| old.iter().any(|o| o.id == m.id))
                .map(|m| (m.id.clone(), m.enabled, m.raw("granted").map(str::to_owned)))
                .collect();
            if sink(&mods) {
                self.list.mods = out;
                self.sync_tab();
                self.list_bad = false;
                self.unsaved = false;
                return true;
            }
        }
        self.list.mods = out;
        let text = self.list.write();
        if text.len() >= list::LIST_MAX {
            log(&format!(
                "mods: {} would be {} bytes, too large to be read again: left as it is, the change is not saved",
                path.display(),
                text.len()
            ));
            self.unsaved = true;
            return false;
        }
        // (in place: the sandbox's rule names this file, and a file moved over it would lose the rule, so the game could
        // neither read nor write the list again this run)
        if !disk.write_in_place(&path, text.as_bytes()) {
            log(&format!("mods: cannot write {}: the change is kept and written at the next one", path.display()));
            self.unsaved = true;
            return false;
        }
        self.sync_tab();
        self.list_bad = false;
        self.unsaved = false;
        true
    }
}
