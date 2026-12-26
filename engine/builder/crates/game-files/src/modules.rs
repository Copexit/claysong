//! The mods' code modules (`exefs/subsdk0` .. `subsdk9`, the Modding API spec's 8.5), built into the game: the port
//! of nx2/exefs_modules.py.
//!
//! A console or an emulator lays a mod's `exefs` folder over the game's, so a `subsdk` file in it is one more module:
//! loaded with the game's, relocated, its imports bound and its start routine called. Claysong translates code ahead
//! of time, so a module is taken when the game is built: the image builder places it **after the game's last module**
//! (no address of the game moves, and only the module's own code is new to compile), relocates and binds it as it
//! does the game's, the lift translates it, and the game calls its start routine after the game's modules' (its init
//! in `gen/image.c`). A module reaches the game through what the build already has: a pointer the mod's patch file
//! reads, the game's functions called by address, the system calls the host has.
//!
//! A module is taken from a mod that is on, and for a manifest mod only under the permission `exefs` with its code
//! accepted (its modules are in its code's hash: `code_mods::code_files`). It is **left out**, with why, and
//! never stops the build, when it is not an NSO the loader reads, is larger than any module, or holds a system call
//! that makes or maps code memory: such a module (exlaunch and the like) writes branches into the game's code at its
//! start-up, and translated code has no instructions to write into. (Running that start-up once at build time in a
//! confined processor emulator, and taking the bytes it writes as a patch file's, is the spec's plan; it is deferred:
//! game/DESIGN.md, "Deferred".)
//! A replacement `main`, `sdk` or `rtld` is never loaded: it would be the game's own code.
//!
//! What became of each is `exefs_modules.txt` in the game folder ([`list_text`]), which the game reads for the Mods
//! tab: "built in", "waits for a build" (a file the list does not have with these bytes), or "left out" with why.

use crate::nso::Nso;
use crate::patches::{self, fnv32};
use std::path::{Path, PathBuf};

/// The list's name, in the game folder.
pub const LIST: &str = "exefs_modules.txt";
/// The file names a mod's code module may have.
pub const NAMES: [&str; 10] =
    ["subsdk0", "subsdk1", "subsdk2", "subsdk3", "subsdk4", "subsdk5", "subsdk6", "subsdk7", "subsdk8", "subsdk9"];
/// The game's own modules, which a mod's file never replaces.
pub const REPLACED: [&str; 4] = ["main", "main.npdm", "sdk", "rtld"];
/// A module file's most bytes (a mod's module is a few hundred KB).
pub const FILE_MAX: u64 = 64 << 20;
/// All the modules one build takes, in bytes of their images: past it the rest are left out, in the list's order.
pub const TOTAL_MAX: u64 = 128 << 20;
/// The system calls a module uses to write instructions while the game runs.
pub const CODE_WRITERS: [(u32, &str); 5] = [
    (0x4B, "CreateCodeMemory"),
    (0x4C, "ControlCodeMemory"),
    (0x73, "SetProcessMemoryPermission"),
    (0x74, "MapProcessMemory"),
    (0x77, "MapProcessCodeMemory"),
];

/// One code module file of a mod, as the build found it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleFile {
    /// Its mod's name (an emulator mod's folder, a manifest mod's id), as `exefs_patches.txt` names it.
    pub mod_name: String,
    /// The file's name in the mod's `exefs` folder.
    pub file: String,
    /// FNV-1a of its bytes, 8 hex digits.
    pub hash: String,
    /// Built into the game.
    pub built: bool,
    /// Why not, when it is not.
    pub note: String,
    /// The file.
    pub path: PathBuf,
}

/// Why a module's bytes cannot be built in, or `None` when they can: not an NSO, or a system call that writes code.
pub fn refusal(name: &str, raw: &[u8]) -> Option<String> {
    let nso = match Nso::parse(name.into(), raw) {
        Ok(n) => n,
        Err(e) => return Some(format!("it is not a module the loader reads ({e})")),
    };
    if nso.image.len() as u64 > FILE_MAX {
        return Some(format!("{} MB: larger than any code module", nso.image.len() >> 20));
    }
    let text = &nso.segments[0];
    let code = nso.image.get(text.offset as usize..(text.offset + text.size) as usize).unwrap_or_default();
    for w in code.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)) {
        // (svc #imm: 0xd4000001 | imm16 << 5)
        if w & 0xFFE0_001F == 0xD400_0001
            && let Some((_, what)) = CODE_WRITERS.iter().find(|(n, _)| *n == (w >> 5) & 0xFFFF)
        {
            return Some(format!(
                "it writes instructions into the game at its start-up ({what}, as exlaunch and the like do): running that \
                 start-up when the game is built is not supported yet"
            ));
        }
    }
    None
}

/// The code module files of the mods (`mods`: [`crate::code_mods::exefs_mods`]'s, name, folder, on), each taken or
/// left out, in the list's order, as [`patches::collect`] reads their patches. Every line said goes to `log`.
pub fn collect(mods: &[patches::Mod], log: &mut dyn FnMut(String)) -> Vec<ModuleFile> {
    let mut out = Vec::new();
    let mut total = 0u64;
    for (name, path, _) in mods.iter().filter(|m| m.2) {
        let dir = path.join("exefs");
        for file in NAMES.iter().chain(REPLACED.iter()) {
            let p = dir.join(file);
            if !p.is_file() {
                continue;
            }
            let len = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(u64::MAX);
            let raw = if len > FILE_MAX { Vec::new() } else { std::fs::read(&p).unwrap_or_default() };
            let note = if REPLACED.contains(file) {
                format!("a replacement of the game's own {file} is never loaded: it would be the game's code")
            } else if len > FILE_MAX {
                format!("{} MB: larger than any code module", len >> 20)
            } else if let Some(why) = refusal(file, &raw) {
                why
            } else if total.saturating_add(len) > TOTAL_MAX {
                format!("the mods above it in the list take the {} MB the build gives modules", TOTAL_MAX >> 20)
            } else {
                String::new()
            };
            let built = note.is_empty();
            if built {
                total += len;
            }
            log(format!(
                "exefs: {} {name}/exefs/{file}{}",
                if built { "module    " } else { "left out  " },
                if built { String::new() } else { format!(" ({note})") }
            ));
            out.push(ModuleFile {
                mod_name: name.clone(),
                file: (*file).to_string(),
                hash: format!("{:08x}", fnv32(&raw)),
                built,
                note,
                path: p,
            });
        }
    }
    out
}

/// The modules the image takes, in order, each named for the image (`mod<n>.<file>`: no game module's name).
pub fn load(files: &[ModuleFile]) -> build_core::Result<Vec<Nso>> {
    files
        .iter()
        .filter(|f| f.built)
        .enumerate()
        .map(|(i, f)| {
            let raw = std::fs::read(&f.path)
                .map_err(|e| build_core::Error::format(f.path.display().to_string(), e.to_string()))?;
            Nso::parse(format!("mod{i}.{}", f.file), &raw)
        })
        .collect()
}

/// `exefs_modules.txt`: a line a module file (mod, file, FNV-1a, `built` or `left`, note).
pub fn list_text(files: &[ModuleFile]) -> String {
    let mut out = String::from(
        "# The mods' code modules this game was built with (longshot-builder): mod, file, FNV-1a of its bytes, built or \
         left, note\n",
    );
    for f in files {
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\n",
            f.mod_name,
            f.file,
            f.hash,
            if f.built { "built" } else { "left" },
            f.note.replace(['\t', '\r', '\n'], " ")
        ));
    }
    out
}

/// The mods of `mods` (as [`collect`]'s) with a code module file, on or off (their patches are never switched:
/// [`crate::switches::plan`]).
pub fn mods_with_modules(mods: &[patches::Mod]) -> std::collections::BTreeSet<String> {
    mods.iter().filter(|(_, path, _)| has_modules(path)).map(|(name, _, _)| name.clone()).collect()
}

/// Whether `dir` (a mod's folder) has a code module file.
pub fn has_modules(dir: &Path) -> bool {
    NAMES.iter().any(|n| dir.join("exefs").join(n).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modules_are_taken_or_left_out_with_why() {
        let d = crate::nup::tests::scratch("modules");
        let module = crate::nso::tests::synthetic(0xe0, false);
        let put = |rel: &str, bytes: &[u8]| {
            let p = d.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        };
        put("a/exefs/subsdk9", &module);
        put("a/exefs/main", b"x");
        put("b/exefs/subsdk1", b"not a module");
        put("off/exefs/subsdk0", &module);
        let mods = vec![
            ("a".to_string(), d.join("a"), true),
            ("b".to_string(), d.join("b"), true),
            ("off".to_string(), d.join("off"), false),
        ];
        let got = collect(&mods, &mut |_| {});
        let shown: Vec<(&str, &str, bool)> =
            got.iter().map(|f| (f.mod_name.as_str(), f.file.as_str(), f.built)).collect();
        assert_eq!(
            shown,
            [("a", "subsdk9", true), ("a", "main", false), ("b", "subsdk1", false)],
            "an off mod's are none"
        );
        assert!(got[1].note.contains("never loaded") && got[2].note.contains("not a module"));
        let loaded = load(&got).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].name, "mod0.subsdk9");
        let text = list_text(&got);
        assert!(text.lines().nth(1).unwrap().starts_with("a\tsubsdk9\t") && text.contains("\tbuilt\t"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_module_that_writes_code_at_its_start_is_left_out() {
        let mut raw = crate::nso::tests::synthetic(0xe0, false);
        assert_eq!(refusal("m", &raw), None);
        // (svc #0x77, MapProcessCodeMemory, over a nop of .text (0x44 in its image), its hash no longer checked)
        let at = u32::from_le_bytes(raw[0x10..0x14].try_into().unwrap()) as usize + 0x44;
        raw[at..at + 4].copy_from_slice(&(0xD400_0001u32 | 0x77 << 5).to_le_bytes());
        raw[0xC] &= !8;
        let why = refusal("m", &raw).expect("refused");
        assert!(why.contains("MapProcessCodeMemory"), "{why}");
    }
}
