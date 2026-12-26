//! The system mods found at the scan ([`Loader::scan_systems`]): the native ones from the compile-time list, the
//! script ones the build's table trusts.

use std::path::PathBuf;
use std::sync::Arc;

use super::{
    Found, Loader, MANIFEST_MAX, Row, RowKind, has_manifest_file, manifest_why, native_manifest, native_not_here,
};
use crate::manifest::{self, Reader};
use crate::mods::Enabled;
use crate::system;

impl Loader {
    /// The system mods of this start: the native ones (always looked at: they are the binary's), and the script ones
    /// the build's table trusts.
    pub(super) fn scan_systems(&mut self, player_mods: bool) {
        let mut systems = Vec::new();
        for (k, n) in self.natives.iter().enumerate() {
            let man = n.def.manifest();
            let always = man.enabled == Enabled::Always;
            if !(player_mods || always) {
                continue;
            }
            let id = man.id.to_string();
            match native_manifest(man) {
                Ok(parsed) => {
                    self.found.push(Found {
                        id: id.clone(),
                        path: PathBuf::new(),
                        rel: format!("(built in) {id}"),
                        package: false,
                        manifest: Some(Arc::new(parsed)),
                        text: Vec::new(),
                        why: String::new(),
                        misplaced: false,
                        system: true,
                        native: Some(k),
                        problem: None,
                    });
                }
                Err(why) => {
                    host_sys::log::error(&format!("mods: the built-in mod {id} is not loaded: {why}"));
                    self.found.push(Found {
                        id: id.clone(),
                        path: PathBuf::new(),
                        rel: id.clone(),
                        package: false,
                        manifest: None,
                        text: Vec::new(),
                        why,
                        misplaced: false,
                        system: true,
                        native: Some(k),
                        problem: None,
                    });
                }
            }
            let mut row = Row::new(id, PathBuf::new(), RowKind::NativeSystem(k), true);
            row.system = true;
            row.required = man.required;
            row.held = native_not_here(man);
            systems.push(row);
        }
        let switch = self.cfg.switch;
        let scan = system::scan(
            self.cfg.disk.as_ref(),
            &self.cfg.system_table,
            &self.cfg.game_dir,
            player_mods,
            self.cfg.safe_start,
            &switch,
        );
        self.system_dev = scan.dev;
        if scan.dev {
            host_sys::log::warn(&format!(
                "mods: the built-in script mods are read from {} ({}): their sources as they are, unchecked, and reloaded \
                 when they change (development only)",
                system::source_dir(&switch).unwrap_or_default().display(),
                system::DIR_SWITCH
            ));
        }
        for m in &scan.missing {
            host_sys::log::error(&format!(
                "mods: the built-in mod system/{m} is not there: it is not in this Claysong's program"
            ));
        }
        for s in scan.found {
            let mut f = Found {
                id: s.id.clone(),
                path: s.folder.clone(),
                rel: if scan.dev { s.id.clone() } else { format!("system_mods/{}", s.entry.name) },
                package: false,
                manifest: None,
                text: Vec::new(),
                why: String::new(),
                misplaced: false,
                system: false,
                native: None,
                problem: None,
            };
            {
                const NAME: &str = manifest::file::NAME;
                let read = if has_manifest_file(&*self.cfg.disk, &s.folder) {
                    self.cfg.disk.read_inside(&s.folder, NAME, MANIFEST_MAX).map_err(|e| format!("{NAME}: {e}"))
                } else {
                    Err("no mod.toml".to_owned())
                };
                match read {
                    Err(why) => f.why = why,
                    Ok(text) => {
                        // (Reader::System: the one reading that takes a system/ id; the trust is the table's, checked before)
                        match manifest::parse_toml(&text, Reader::System) {
                            Err(e) => {
                                f.why = manifest_why(&e);
                                f.problem = Some(e);
                            }
                            Ok(m) if m.id != s.id => f.why = format!("its {NAME}'s id {} is not {}", m.id, s.id),
                            Ok(m) => f.manifest = Some(Arc::new(m)),
                        }
                        f.text = text;
                    }
                }
            }
            f.system = f.ok();
            if !f.ok() {
                host_sys::log::error(&format!("mods: the built-in mod {} is not loaded: {}", s.id, f.why));
            }
            self.found.push(f);
            let mut row = Row::new(s.id, s.folder, RowKind::ScriptSystem, s.entry.on);
            row.system = true;
            row.required = s.entry.required;
            systems.push(row);
        }
        self.pending_systems = systems;
    }
}
