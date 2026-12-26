//! A mod's code files and ExeFS state: its ExeFS patch files and code modules against the build's lists
//! (`exefs_patches.txt`, `exefs_modules.txt`; [`Loader::exefs_status`]), the hash its acceptance keeps ([`code_hash`]),
//! and the Mods tab's words for them ([`exefs_note`], [`modules_note`]).

use std::path::Path;
use std::sync::Arc;

use super::{EXEFS_LIST, Loader, NOTE_MAX, RowKind, log};
use crate::bindings::Permission;
use crate::disk::{Disk, EntryKind};

/// An ExeFS patch file's most bytes read to hash it (larger: not counted, as the build would not take it either).
const EXEFS_FILE_MAX: usize = code_mods::CODE_FILE_MAX as usize;

/// A mod's ExeFS patch files (`exefs/*.ips`, `*.pchtxt`) against the build's list: how many of each state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Exefs {
    /// Patch files found.
    pub files: usize,
    /// Built into the game as they are now (code, data, or a file that changes nothing in this version).
    pub built: usize,
    /// Not in the build's list with these contents: they wait for the next build.
    pub waiting: usize,
    /// For another game version.
    pub other: usize,
    /// The build could not apply them.
    pub bad: usize,
    /// Why the first of those could not be applied, as the build's list says (`""` none).
    pub note: String,
}

/// The build's list of the mods' code modules, in the game folder (the builder's `game_files::modules`).
pub const MODULES_LIST: &str = "exefs_modules.txt";

/// A mod's code module file names.
use code_mods::MODULE_NAMES;

/// One code module of a mod (`exefs/subsdk*`, the spec's 8.5) against the build's list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleState {
    /// The file's name.
    pub file: String,
    /// What the build did with it.
    pub state: ModuleBuilt,
    /// Why it was left out (`""` otherwise).
    pub note: String,
}

/// What a build did with a code module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleBuilt {
    /// Built into the game as it is now: placed after the game's modules, translated, started with them.
    Built,
    /// Not in the build's list with these bytes: it goes in at the next build.
    Waits,
    /// The build left it out (the note says why).
    Left,
}

/// The Mods tab's words for a mod's code modules (its page's Code modules line, and the log): each "built in", "waits
/// for a build" or "left out" with why.
#[must_use]
pub fn modules_note(m: &[ModuleState], enabled: bool) -> String {
    let mut n = String::new();
    for s in m {
        let said = match s.state {
            ModuleBuilt::Built if enabled => "built in".to_owned(),
            ModuleBuilt::Built => "built in; it stays in the game until it is built again".to_owned(),
            ModuleBuilt::Waits if enabled => "waits for a build (Claysong Builder)".to_owned(),
            ModuleBuilt::Waits => "not built in while its mod is off".to_owned(),
            ModuleBuilt::Left => format!("left out: {}", s.note),
        };
        n.push_str(&format!("Code module {}: {said}. ", s.file));
    }
    n
}

/// One line of the build's `exefs_patches.txt`: mod, file, FNV-1a of its bytes (`%08x`), kind, note (tab-separated).
struct ExefsLine<'a> {
    id: &'a str,
    file: &'a str,
    hash: &'a str,
    kind: ExefsKind,
    note: &'a str,
}

/// What the build did with an ExeFS patch file.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ExefsKind {
    /// Applied to the game's code.
    Code,
    /// Applied to the game's data.
    Data,
    /// For another game version: not used.
    Other,
    /// Changes nothing in this version.
    Empty,
    /// Cannot be applied (its note says why).
    Bad,
}

impl ExefsKind {
    fn parse(kind: &str) -> Self {
        match kind {
            "code" => Self::Code,
            "data" => Self::Data,
            "other" => Self::Other,
            "empty" => Self::Empty,
            _ => Self::Bad,
        }
    }

    /// The build put its bytes into the game.
    fn applies(self) -> bool {
        matches!(self, Self::Code | Self::Data)
    }
}

impl<'a> ExefsLine<'a> {
    /// A line of at least the four first columns; `None` for any other.
    fn parse(line: &'a str) -> Option<Self> {
        let mut f = line.split('\t');
        let (id, file, hash, kind) = (f.next()?, f.next()?, f.next()?, f.next()?);
        Some(Self { id, file, hash, kind: ExefsKind::parse(kind), note: f.next().unwrap_or("") })
    }

    /// Built in behind a switch: its bytes set at each start as its mod is then, no build needed.
    fn switched(&self) -> bool {
        self.note.starts_with("switch ")
    }
}

/// FNV-1a over a file's bytes, the build's hash of a patch file (`exefs_patches.txt`'s third column, `%08x`).
#[must_use]
pub fn fnv32(data: &[u8]) -> u32 {
    data.iter().fold(0x811C_9DC5_u32, |h, &b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193))
}

/// The hash of a manifest mod's code files, the one its acceptance keeps (`code_mods::code_hash`: the builder's
/// too).
pub use code_mods::code_hash;
/// Whether a file of a mod is one of its code files (`code_mods::is_code_file`), for a reader with a file list.
pub use code_mods::is_code_file;
pub(super) use code_mods::patch_name;

/// The game's [`Disk`] as the files `code_mods` reads (a symlink is neither file nor folder, as the disk says).
pub(crate) struct DiskTree<'a>(pub &'a dyn Disk);

impl code_mods::Tree for DiskTree<'_> {
    fn kind(&self, path: &Path) -> Option<code_mods::Kind> {
        self.0.kind(path).map(kind)
    }

    fn list(&self, dir: &Path) -> Vec<(String, code_mods::Kind)> {
        self.0.list(dir).unwrap_or_default().into_iter().filter_map(|e| Some((e.name?, kind(e.kind)))).collect()
    }

    fn read_inside(&self, root: &Path, rel: &str, max: u64) -> Option<Vec<u8>> {
        self.0.read_inside(root, rel, usize::try_from(max).unwrap_or(usize::MAX)).ok()
    }
}

fn kind(k: EntryKind) -> code_mods::Kind {
    match k {
        EntryKind::File => code_mods::Kind::File,
        EntryKind::Dir => code_mods::Kind::Dir,
        _ => code_mods::Kind::Other,
    }
}

/// A folder mod's code files (`code_mods::code_files` of its folder on `disk`: its `sites.toml`, and with `exefs`
/// its ExeFS patches and code modules), by name in the order of their bytes. [`code_hash`] of them is what the
/// player's acceptance (the trust file's `"accepted"`) is of: the loader, `Longshot.exe mod` and the builder read them
/// by the same rule.
#[must_use]
pub fn folder_code_files(disk: &dyn Disk, dir: &Path, exefs: bool) -> Vec<(String, Vec<u8>)> {
    code_mods::code_files(&code_mods::InTree { tree: &DiskTree(disk), dir }, exefs)
}

impl Loader {
    /// Each ExeFS patch file of each mod of the emulators' layout against the build's list (`exefs_patches.txt` in the
    /// game folder: mod, file, FNV-1a of its bytes, kind, note; `game/mods.c`'s `exefs_status`). ExeFS patches are
    /// applied when the game is built, so a file the list does not have with the same contents waits for the next build,
    /// and the row says so. The files the build applied whose mod is off or gone are counted in the log: their code stays
    /// in the game until it is built again.
    pub(super) fn exefs_status(&mut self) {
        let disk = Arc::clone(&self.cfg.disk);
        let text = disk
            .read(&self.cfg.game_dir.join(EXEFS_LIST), NOTE_MAX)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        let lines: Vec<ExefsLine> = text.lines().filter(|l| !l.starts_with('#')).filter_map(ExefsLine::parse).collect();
        let modules_text = disk
            .read(&self.cfg.game_dir.join(MODULES_LIST), NOTE_MAX)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        let modules: Vec<Vec<&str>> =
            modules_text.lines().filter(|l| !l.starts_with('#')).map(|l| l.split('\t').collect()).collect();
        let mut stale = 0;
        // (a manifest mod's exefs/ is its code under the permission exefs: listed by the build under its id)
        let manifest_exefs: Vec<String> = self
            .rows
            .iter()
            .filter(|r| r.kind == (RowKind::Manifest { package: false }) && !r.system)
            .filter(|r| self.manifest(&r.id).is_some_and(|m| m.lists(Permission::Exefs)))
            .map(|r| r.id.clone())
            .collect();
        for r in &mut self.rows {
            let manifest = manifest_exefs.contains(&r.id);
            if !matches!(r.kind, RowKind::Files { exefs: true, .. }) && !manifest {
                continue;
            }
            let dir = r.path.join("exefs");
            if disk.kind(&dir) != Some(EntryKind::Dir) {
                continue; // (an exefs_patches set: the build does not take those)
            }
            // (the build's lists name a mod by its id, as the builder read it)
            let name = r.id.clone();
            let mut files: Vec<String> = disk
                .list(&dir)
                .unwrap_or_default()
                .into_iter()
                .filter(|e| e.kind == EntryKind::File)
                .filter_map(|e| e.name)
                .filter(|n| patch_name(n))
                .collect();
            files.sort();
            let mut e = Exefs::default();
            for file in files {
                let Ok(bytes) = disk.read(&dir.join(&file), EXEFS_FILE_MAX) else { continue };
                let hash = format!("{:08x}", fnv32(&bytes));
                e.files += 1;
                let line = lines.iter().find(|f| f.id == name && f.file == file && f.hash == hash);
                let kind = line.map(|f| f.kind);
                // (built in behind a switch: its bytes set at each start as its mod is then, no build needed)
                let switched = line.is_some_and(ExefsLine::switched);
                let said = match kind {
                    Some(k) if switched && k.applies() => {
                        if r.enabled {
                            "built into the game behind a switch: on"
                        } else {
                            "built into the game behind a switch: off"
                        }
                    }
                    None if r.enabled => "not in the game yet: it is applied when the game is built again",
                    None => "not applied: its mod is off",
                    Some(ExefsKind::Code | ExefsKind::Data) => "built into the game",
                    Some(ExefsKind::Other) => "for another game version: not used",
                    Some(ExefsKind::Empty) => "changes nothing in this version",
                    Some(ExefsKind::Bad) => "cannot be applied",
                };
                match kind {
                    None => e.waiting += 1,
                    Some(ExefsKind::Code | ExefsKind::Data) => {
                        e.built += 1;
                        if !r.enabled && !switched {
                            stale += 1;
                        }
                    }
                    Some(ExefsKind::Other) => e.other += 1,
                    Some(ExefsKind::Empty) => e.built += 1,
                    Some(ExefsKind::Bad) => {
                        e.bad += 1;
                        if e.note.is_empty() {
                            e.note = line.map(|f| f.note.trim().to_owned()).unwrap_or_default();
                        }
                    }
                }
                log(&format!("mods: {name}: ExeFS {file}: {said}"));
            }
            r.exefs = Some(e);
            // (its code modules, against the build's list of them)
            r.modules = MODULE_NAMES
                .iter()
                .filter(|n| disk.kind(&dir.join(n)) == Some(EntryKind::File))
                .map(|&file| {
                    let fnv = disk.read(&dir.join(file), EXEFS_FILE_MAX).map(|b| format!("{:08x}", fnv32(&b)));
                    let line = modules.iter().find(|f| {
                        f.len() >= 4 && f[0] == name && f[1] == file && fnv.as_deref().is_ok_and(|h| h == f[2])
                    });
                    let (state, note) = match line {
                        Some(f) if f[3] == "built" => (ModuleBuilt::Built, String::new()),
                        Some(f) => (ModuleBuilt::Left, f.get(4).map_or("", |n| n.trim()).to_owned()),
                        None => (ModuleBuilt::Waits, String::new()),
                    };
                    log(&format!(
                        "mods: {name}: code module {file}: {}",
                        modules_note(&[ModuleState { file: file.to_owned(), state, note: note.clone() }], r.enabled)
                    ));
                    ModuleState { file: file.to_owned(), state, note }
                })
                .collect();
        }
        // (applied files whose mod is gone: their code stays in the game until it is built again)
        for f in &lines {
            let named = self.rows.iter().any(|r| r.id == f.id);
            if !named && !f.switched() && f.kind.applies() {
                stale += 1;
            }
        }
        if stale > 0 {
            log(&format!(
                "mods: {stale} ExeFS patch files built into the game belong to mods that are off or gone: they stay in it until it is built again"
            ));
        }
    }
}

/// What of a mod's ExeFS patches is not used, and why (the Mods tab's note, `game/mods.c`'s `mod_text`), each sentence
/// ending in a space; `""` when all is well.
#[must_use]
pub fn exefs_note(e: &Exefs, enabled: bool) -> String {
    let mut n = String::new();
    if e.waiting > 0 && !enabled {
        // (the build leaves out the patches of a mod that is off)
        n.push_str("Its ExeFS patches are not applied while it is off. ");
    } else if e.waiting > 0 {
        let one = e.waiting == 1;
        n.push_str(&format!(
            "{} ExeFS patch file{} {} not in the game yet: build the game again (Claysong Builder) to apply {}. ",
            e.waiting,
            if one { "" } else { "s" },
            if one { "is" } else { "are" },
            if one { "it" } else { "them" }
        ));
    }
    if e.built > 0 && !enabled {
        n.push_str("Its ExeFS patches stay in the game until it is built again. ");
    }
    if e.other > 0 {
        n.push_str(&format!(
            "{} ExeFS patch file{} for another game version. ",
            e.other,
            if e.other == 1 { " is" } else { "s are" }
        ));
    }
    if e.bad > 0 {
        n.push_str(&format!("ExeFS: {}. ", if e.note.is_empty() { "a patch file cannot be applied" } else { &e.note }));
    }
    n
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::disk::{Disk, MemDisk};
    use crate::loader::tests::config;
    use crate::services::Services;

    #[test]
    fn exefs_patches_against_the_builds_list() {
        let disk = Arc::new(MemDisk::new());
        disk.put("/p/mods/fps/exefs/a.ips", "AAAA");
        disk.put("/p/mods/fps/exefs/b.pchtxt", "BBBB");
        disk.put("/p/mods/fps/exefs/c.IPS", "CCCC");
        disk.put("/p/mods/fps/exefs/readme.txt", "not a patch");
        disk.put("/p/mods/old/exefs/x.ips", "XXXX");
        let line = |m: &str, f: &str, data: &str, kind: &str, note: &str| {
            format!("{m}\t{f}\t{:08x}\t{kind}\t{note}\n", fnv32(data.as_bytes()))
        };
        let list = format!(
            "# The mods' ExeFS patch files this game was built with\n{}{}{}{}",
            line("local/fps", "a.ips", "AAAA", "code", ""),
            line("local/fps", "b.pchtxt", "BBBB", "unsupported", "a write falls outside main"),
            line("local/old", "x.ips", "XXXX", "data", ""),
            line("local/gone", "y.ips", "YYYY", "code", ""),
        );
        disk.put("/g/exefs_patches.txt", list);
        disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"local/old\",\"on\":false}]}");
        let mut l = Loader::new(config(&disk, &[]));
        l.scan();
        let fps = &l.rows()[l.row("local/fps").unwrap()];
        assert_eq!(
            fps.exefs,
            Some(Exefs { files: 3, built: 1, waiting: 1, other: 0, bad: 1, note: "a write falls outside main".into() })
        );
        let services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
        let (detail, note) = l.texts(l.row("local/fps").unwrap(), Some(&services));
        assert_eq!(detail, "A mod of the emulators' layout: ExeFS: 3 patch files, some built into the game.");
        assert_eq!(
            note,
            "1 ExeFS patch file is not in the game yet: build the game again (Claysong Builder) to apply it. ExeFS: a write falls outside main."
        );
        let (_, note) = l.texts(l.row("local/old").unwrap(), None);
        assert_eq!(note, "Its ExeFS patches stay in the game until it is built again.");
    }

    /// The builder writes `exefs_patches.txt` (game-files' `list_text`); the loader reads that writer's own lines as the
    /// hand-made list above.
    #[test]
    fn exefs_patches_from_the_builders_own_writer() {
        use game_files::patches::{Kind, PatchFile, fnv32 as builder_fnv, list_text};
        let disk = Arc::new(MemDisk::new());
        disk.put("/p/mods/fps/exefs/a.ips", "AAAA");
        disk.put("/p/mods/fps/exefs/b.pchtxt", "BBBB");
        disk.put("/p/mods/fps/exefs/c.IPS", "CCCC");
        let file = |m: &str, f: &str, data: &str, kind, note: &str| PatchFile {
            mod_name: m.into(),
            file: f.into(),
            hash: format!("{:08x}", builder_fnv(data.as_bytes())),
            kind,
            note: note.into(),
            on: true,
            writes: Vec::new(),
            switch: None,
        };
        let files = [
            file("local/fps", "a.ips", "AAAA", Kind::Code, ""),
            file("local/fps", "b.pchtxt", "BBBB", Kind::Unsupported, "a write falls outside main"),
        ];
        disk.put("/g/exefs_patches.txt", list_text(&files));
        let mut l = Loader::new(config(&disk, &[]));
        l.scan();
        let fps = &l.rows()[l.row("local/fps").unwrap()];
        assert_eq!(
            fps.exefs,
            Some(Exefs { files: 3, built: 1, waiting: 1, other: 0, bad: 1, note: "a write falls outside main".into() })
        );
    }

    #[test]
    fn exefs_notes() {
        let e = Exefs { files: 2, built: 0, waiting: 2, other: 0, bad: 0, note: String::new() };
        assert_eq!(exefs_note(&e, false), "Its ExeFS patches are not applied while it is off. ");
        assert!(exefs_note(&e, true).starts_with("2 ExeFS patch files are not in the game yet"));
        let e = Exefs { files: 3, built: 0, waiting: 0, other: 3, bad: 0, note: String::new() };
        assert_eq!(exefs_note(&e, true), "3 ExeFS patch files are for another game version. ");
        assert_eq!(fnv32(b""), 0x811C_9DC5);
    }
}
