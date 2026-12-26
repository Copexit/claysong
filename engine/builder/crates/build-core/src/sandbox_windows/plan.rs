//! The Windows sandbox's plan, as rules alone (no system call; ported one for one from host/sandbox_win_plan.h's
//! `sbxw_plan`, which the game's plan-only run used to work out): which folders and files the confined game is given
//! and how. Two kinds: the player's folders and files (the game folder and everything of the game's, the user folder,
//! the profile's, the renderer's shader store and the NFC tags) are the builder's roots ([`Grant::served`]: no ACL is
//! changed on them, the builder opens them for the game, `crate::files_windows`); what stays an ACL of the container's
//! SID is what Windows and the drivers open themselves as the container: the program folder (the exe and its DLLs,
//! which the loader maps), the drivers' shader caches and DLSS's runtime (DLLs).
//!
//! Nothing is granted at or above a folder of the never list (the player's own folders, Windows', Program Files...) nor
//! at or above the grants' record's folder, no drive's root, no share; a grant under another with as much is none of
//! its own. [`super::gather`] finds the [`Input`] on the PC.

use super::{Access, PATH_MAX, path_norm, same, under};

/// The most grants a plan holds: one past them is dropped, which only denies more.
pub const GRANTS_MAX: usize = 96;
/// The most program files granted (the exe, the renderer, the game's module, SDL, FFmpeg's, Streamline's and DLSS's
/// DLLs beside them).
pub const PROGRAM_FILES_MAX: usize = 48;
/// The most dropped paths a plan says (`SBXW_DROPPED_MAX`).
pub const DROPPED_MAX: usize = 16;
/// The mods' items journal's name, in the user folder (game/crates/api/src/services/items.rs).
pub const ITEMS_NAME: &str = "claysong_mod_items.txt";
/// The most folders [`Input::never`] holds: a plan with more is refused, never cut short.
pub const NEVER_MAX: usize = 8;
/// The needs list's longest (`SBXW_NEEDS_MAX`, host/sandbox_win_plan.h: the confined game's buffer).
pub const NEEDS_MAX: usize = 8192;

/// What the plan is made from: what [`super::gather`] found, each `None` (or empty) when it has none.
#[derive(Clone, Debug, Default)]
pub struct Input {
    /// The game folder (`bin\`'s parent when the exe is in `bin\`).
    pub game_dir: Option<String>,
    /// The game folder is organized (#2708: `data\image.bin`): its diagnostics in `diagnostics\`
    /// ([`game_subdir`]).
    pub organized: bool,
    /// The folder of the exe and its DLLs (the game folder itself; `bin\` in an older layout): never an ACL of its
    /// own, nor anything at, above or under it but [`Input::program_files`].
    pub program_dir: Option<String>,
    /// The program's own files: the exe and the DLLs beside it, each read (and run) by an ACE of its own, as Windows'
    /// loader maps them as the container; not the folder they are in, which holds the game's logs, crash records, mods
    /// and a portable user folder too.
    pub program_files: Vec<String>,
    /// The user folder: `--user`, else the one the game chooses (`%APPDATA%\Claysong`), else the game folder's `user\`.
    pub user_dir: Option<String>,
    /// The profile's saves folder (host/save_dir.h): its `save\`, `save-work\` and `modstore\` written.
    pub save_dir: Option<String>,
    /// The settings' own folder, a profile's `settings\` or the game folder's (host/options_path.c).
    pub settings_dir: Option<String>,
    /// The profile's profile.json, read alone (its switches, order and grants are the builder's to write: set_mods).
    pub mods_list: Option<String>,
    /// The profile's trust.json: read, never written (the builder's `trust` keeps it).
    pub mods_trust: Option<String>,
    /// The profile's `mods\`, its manual mods.
    pub mods_dir: Option<String>,
    /// The development mods' folders (`CLAYSONG_DEV_MODS`), read: four at most.
    pub dev_mods: Vec<String>,
    /// The builder's mod store's `blobs\` and `versions\` (`CLAYSONG_MOD_STORE`), read: two at most.
    pub mod_store: Vec<String>,
    /// `--romfs`, else the game folder's `romfs\`.
    pub romfs: Option<String>,
    /// The image's file, when it is not the game folder's image.bin.
    pub image: Option<String>,
    /// The player's .nup the RomFS is read from in place (the index's), read alone.
    pub nup: Option<String>,
    /// `%LOCALAPPDATA%`: the drivers' shader caches.
    pub local_appdata: Option<String>,
    /// `CLAYSONG_NFC_DIR`, else `%LOCALAPPDATA%\Claysong\nfc`.
    pub nfc_dir: Option<String>,
    /// The renderer's shader store (gpu/vk/spirv_pack.h): `LONGSHOT_SHADER_STORE`, else `%LOCALAPPDATA%\Claysong\shaders`.
    pub shader_store: Option<String>,
    /// The builder's shader caches for the game it plays (`LONGSHOT_SHADER_CACHE`, files_rules::SHADER_CACHE).
    pub shader_cache: Option<String>,
    /// The folders the diagnostic switches name (files_rules::SWITCH_DIRS, and SWITCH_FILES' folders).
    pub switch_dirs: Vec<String>,
    /// DLSS's runtime: `%LOCALAPPDATA%\Claysong\ngx` and `RX_VK_DLSS_DIR`, read: two at most.
    pub dlss_dirs: Vec<String>,
    /// Whether the game folder has `ngx\`, where a build places DLSS's runtime.
    pub game_ngx: bool,
    /// NVIDIA's folder of downloaded models (`%ProgramData%\NVIDIA\NGX\models`), for a game folder with Streamline: its
    /// plugins ask what that folder is as they load, and a refusal unloads them.
    pub nvidia_models: Option<String>,
    /// Folders never granted, nor anything above them: the profile, `%APPDATA%`, `%LOCALAPPDATA%`, `%USERPROFILE%`, the
    /// Windows folder, Program Files...: eight at most.
    pub never: Vec<String>,
    /// The grants' record's folder: never granted, nor anything above it.
    pub record_dir: Option<String>,
}

/// One grant of the plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    /// In the plan's form ([`path_norm`]).
    pub path: String,
    /// What it allows.
    pub access: Access,
    /// A folder made before its grant, as the game would make it later.
    pub make: bool,
    /// A root of the builder's file service (no ACL); else an ACE of the container's on it.
    pub served: bool,
    /// Why, for the log.
    pub why: &'static str,
    /// Replaced by a grant above it with as much (`access = -1` in the C): left out of [`Grants::live`].
    gone: bool,
}

/// The plan's grants, as [`plan`] adds them (`SbxwPlan`).
#[derive(Clone, Debug, Default)]
pub struct Grants {
    /// Each grant in the order added, a replaced one among them until the next add takes it out.
    pub g: Vec<Grant>,
    /// What was not granted, and why ([`DROPPED_MAX`] at most).
    pub dropped: Vec<(String, &'static str)>,
    /// A grant did not fit: the plan is short of one, which only denies more.
    pub full: bool,
    /// The grants added now are the builder's roots.
    serving: bool,
    /// The game folder and the program folder, once the program's own ACL is added: no other ACL at, above or under
    /// them (the container writing the exe, its DLLs or the image would run its code unconfined at the next start).
    guard: Vec<String>,
}

impl Grants {
    /// The grants that stand.
    pub fn live(&self) -> impl Iterator<Item = &Grant> {
        self.g.iter().filter(|g| !g.gone)
    }

    /// The standing grant at `path` (by NTFS's case folding).
    pub fn find(&self, path: &str) -> Option<&Grant> {
        self.live().find(|g| same(&g.path, path))
    }

    fn drop_path(&mut self, path: &str, why: &'static str) {
        if self.dropped.len() < DROPPED_MAX {
            self.dropped.push((path.to_owned(), why));
        }
    }

    /// A grant, checked: a path the plan's form takes, not a drive's root, not a folder on the never list
    /// nor one above it (a grant there would reach the player's other files), not a share; and only once: one under a
    /// grant with as much is dropped, and one above grants it replaces them.
    pub fn add(&mut self, input: &Input, path: Option<&str>, access: Access, make: bool, why: &'static str) {
        let Some(path) = path.filter(|p| !p.is_empty()) else { return };
        let Some(norm) = path_norm(path) else {
            self.drop_path(
                path,
                "not a drive's whole path (a share, a relative path, or a name Windows takes otherwise)",
            );
            return;
        };
        if norm.len() <= 3 {
            self.drop_path(&norm, "a drive's root");
            return;
        }
        if norm[3..].split('\\').any(short_name) {
            self.drop_path(&norm, "a short (8.3) name, which the never list's checks would not know");
            return;
        }
        if input.never.iter().filter_map(|n| path_norm(n)).any(|n| under(&n, &norm)) {
            self.drop_path(&norm, "the player's own folder, or one above it");
            return;
        }
        if input.record_dir.as_deref().and_then(path_norm).is_some_and(|r| under(&r, &norm) || under(&norm, &r)) {
            self.drop_path(
                &norm,
                "the grants' record's folder, or one above or under it (the container must never write the record, \
                 nor the builder's crash dumps there)",
            );
            return;
        }
        if !self.serving && self.guard.iter().any(|x| under(&norm, x) || under(x, &norm)) {
            self.drop_path(
                &norm,
                "the game's or the program's folder, or one above or under it (never an ACL of its own)",
            );
            return;
        }
        let file = access.is_file();
        for g in self.g.iter_mut().filter(|g| !g.gone) {
            if g.served != self.serving {
                continue; // (a root of the builder's covers no ACL, nor an ACL a root)
            }
            let covers = !g.access.is_file()
                && under(&norm, &g.path)
                && (g.access == Access::Write || access == Access::Read || access == Access::FileRead);
            if covers || (same(&norm, &g.path) && g.access == access) {
                return;
            }
            // (a folder granted as much from higher up: the one below goes)
            if !file
                && !g.access.is_file()
                && under(&g.path, &norm)
                && (access == Access::Write || g.access == Access::Read)
            {
                g.gone = true;
            }
        }
        self.g.retain(|g| !g.gone);
        if self.g.len() >= GRANTS_MAX {
            self.full = true;
            return;
        }
        self.g.push(Grant { path: norm, access, make: make && !file, served: self.serving, why, gone: false });
    }

    /// Each standing grant checked again by what it is on the disk (`resolve(path, follow)`: its real path, as the
    /// builder's `real_path` finds it; links refused unless `follow`). An ACL whose real path is not its own (a
    /// junction, a symlink, a short name, a subst drive) or that cannot be resolved is dropped (Windows'
    /// `SetNamedSecurityInfoW` would write the ACE on the symlink's target). A root of the builder's may be a symlink (a game
    /// folder moved to another drive: the file service takes its real path), but it too is dropped when its real path
    /// is at or above a never folder's real path or the record's, as is any grant.
    pub fn recheck(&mut self, input: &Input, resolve: impl Fn(&str, bool) -> Result<String, &'static str>) {
        let real = |p: &str| path_norm(p).map(|n| resolve(&n, true).unwrap_or(n));
        let mut never: Vec<String> = input.never.iter().filter_map(|n| real(n)).collect();
        never.extend(input.record_dir.as_deref().and_then(real));
        let mut out = Vec::new();
        for g in self.g.iter_mut().filter(|g| !g.gone) {
            let why = match resolve(&g.path, g.served) {
                Err(why) => why,
                Ok(r) if !g.served && !same(&r, &g.path) => {
                    "its real path is another (a symlink, a short name or a subst drive)"
                }
                Ok(r) if never.iter().any(|n| under(n, &r)) => "its real path is at or above the player's own folder",
                Ok(_) => continue,
            };
            g.gone = true;
            out.push((g.path.clone(), why));
        }
        self.g.retain(|g| !g.gone);
        for (p, why) in out {
            self.drop_path(&p, why);
        }
    }

    /// `dir\leaf` added ([`Self::add`]); nothing when `dir` is none or the path does not fit.
    pub fn add_in(
        &mut self,
        input: &Input,
        dir: Option<&str>,
        leaf: &str,
        access: Access,
        make: bool,
        why: &'static str,
    ) {
        let Some(dir) = dir.filter(|d| !d.is_empty()) else { return };
        let path = format!("{dir}\\{leaf}");
        if path.len() < PATH_MAX {
            self.add(input, Some(&path), access, make, why);
        }
    }
}

/// Whether a path's part looks like a short (8.3) name, `PROGRA~1` (a `~` and a digit after it).
pub fn short_name(part: &str) -> bool {
    part.as_bytes().windows(2).any(|w| w[0] == b'~' && w[1].is_ascii_digit())
}

pub use crate::files_rules::{GAME_SUBDIRS, USER_SUBDIRS};
/// The drivers' shader caches under `%LOCALAPPDATA%`: NVIDIA's (D3D's and Vulkan's DXCache, OpenGL's GLCache), AMD's
/// (Vulkan's VkCache, D3D's DxCache and DxcCache), Intel's ShaderCache and D3D's own D3DSCache. Made first, so a
/// driver that would make its folder on its first start finds it there with its grant.
pub const DRIVER_CACHES: [&str; 7] = [
    "NVIDIA\\DXCache",
    "NVIDIA\\GLCache",
    "AMD\\VkCache",
    "AMD\\DxCache",
    "AMD\\DxcCache",
    "Intel\\ShaderCache",
    "D3DSCache",
];

/// Where one of [`GAME_SUBDIRS`] is in the game folder: an organized folder's diagnostics (logs, performance
/// summaries) in `diagnostics\`, every other at the top, as in the flat layout.
pub fn game_subdir(leaf: &str, organized: bool) -> String {
    if organized && crate::files_rules::DIAGNOSTICS.contains(&leaf) {
        format!("diagnostics\\{leaf}")
    } else {
        leaf.to_owned()
    }
}

/// The mods' items journal in the user folder.
pub fn items_file(user_dir: Option<&str>) -> Option<String> {
    let u = user_dir.filter(|u| !u.is_empty())?;
    let mut n = u.len();
    while n > 3 && matches!(u.as_bytes()[n - 1], b'\\' | b'/') {
        n -= 1;
    }
    let p = format!("{}\\{ITEMS_NAME}", &u[..n]);
    (p.len() < PATH_MAX).then_some(p)
}

/// `path` added to the needs list (`|`-joined: a character no Windows name has; [`NEEDS_MAX`] at most): whether it was.
pub fn needs_add(list: &mut String, path: &str) -> bool {
    if path.is_empty() || path.contains('|') || list.len() + path.len() + 2 > NEEDS_MAX {
        return false;
    }
    if !list.is_empty() {
        list.push('|');
    }
    list.push_str(path);
    true
}

/// The plan: the game folder read; its own folders, the user folder's and the drivers' caches written;
/// the files written in place (the user folder's files_rules::USER_FILES); the settings'
/// folder, read; its trust.json read alone; what the game reads from elsewhere (an image, a
/// RomFS folder, the player's .nup, the profile's mods, the development mods). The user folder itself is only listed:
/// the launcher keeps its own `launcher\` there, which the game neither reads nor writes. `false` when it has no grant
/// of the game folder (without it there is nothing to confine the game to).
pub fn plan(input: &Input) -> (bool, Grants) {
    let mut p = Grants::default();
    if input.never.len() > NEVER_MAX {
        p.drop_path("(the never list)", "more folders than the plan holds: refused, never cut short");
        return (false, p);
    }
    let Some(game) = input.game_dir.as_deref().and_then(path_norm) else {
        p.drop_path(input.game_dir.as_deref().unwrap_or("(none)"), "the game folder is not a drive's whole path");
        return (false, p);
    };
    let i = input;
    let g = game.as_str();
    let game = Some(g);
    p.serving = true;
    p.add(i, game, Access::Read, false, "the game folder (never written)");
    if p.g.first().map(|x| x.path.as_str()) != game {
        return (false, p);
    }
    // (made first; no user\: one that is the user folder is served below as the user folder, written in its folders
    // alone, as Linux's)
    for sub in GAME_SUBDIRS {
        p.add_in(i, game, &game_subdir(sub, i.organized), Access::Write, true, "the game folder's own");
    }
    match i.user_dir.as_deref() {
        Some(u) if path_norm(u).is_some() => {
            let user = path_norm(u);
            // (the user folder is listed, so the game finds its folders; written only in those)
            if !under(user.as_deref().unwrap_or(""), g) {
                p.add(i, user.as_deref(), Access::FileRead, false, "the user folder (listed, not written)");
            }
            for sub in USER_SUBDIRS {
                p.add_in(i, user.as_deref(), sub, Access::Write, true, "the user folder's");
            }
        }
        Some(u) => p.drop_path(u, "the user folder is not a drive's whole path"),
        None => {}
    }
    match i.save_dir.as_deref().filter(|s| !s.is_empty()) {
        Some(s) if path_norm(s).is_some() => {
            let saves = path_norm(s);
            // (a launcher profile's saves: listed, and written in its save tree alone, as the user folder's)
            if !under(saves.as_deref().unwrap_or(""), g) {
                p.add(i, saves.as_deref(), Access::FileRead, false, "the save folder (the profile's saves, listed)");
            }
            p.add_in(i, saves.as_deref(), "save", Access::Write, true, "the save folder's (the profile's saves)");
            p.add_in(i, saves.as_deref(), "save-work", Access::Write, true, "the save folder's (the profile's saves)");
            p.add_in(
                i,
                saves.as_deref(),
                "modstore",
                Access::Write,
                true,
                "the mods' per-save data (the profile's saves)",
            );
        }
        Some(s) => p.drop_path(s, "the save folder is not a drive's whole path"),
        None => {}
    }
    // (read alone: the builder writes its file, settings_write. Every confined start has a profile, play's and `game`'s)
    p.add(
        i,
        i.settings_dir.as_deref(),
        Access::Read,
        false,
        "the settings' folder, read (the builder writes its file: settings_write)",
    );
    p.add(
        i,
        i.mods_list.as_deref(),
        Access::FileRead,
        false,
        "the profile's profile.json, read (the builder writes it)",
    );
    p.add(
        i,
        i.mods_trust.as_deref(),
        Access::FileRead,
        false,
        "the profile's trust.json, read (the builder writes it)",
    );
    // (the user folder's single files, files_rules::USER_FILES; none in the game folder: the game writes no
    // language.txt, it reads one a build from before left, with the game folder)
    if let Some(user) = i.user_dir.as_deref().and_then(path_norm) {
        for name in crate::files_rules::USER_FILES {
            p.add_in(
                i,
                Some(user.as_str()),
                name,
                Access::FileWrite,
                false,
                "a file of the user folder's, written in place",
            );
        }
    }
    p.add(i, i.mods_dir.as_deref(), Access::Read, false, "the mods");
    for d in i.dev_mods.iter().take(4) {
        p.add(i, Some(d), Access::Read, false, "a development mod");
    }
    for d in i.mod_store.iter().take(2) {
        p.add(i, Some(d), Access::Read, false, "the mod store, read");
    }
    p.add(i, i.romfs.as_deref(), Access::Read, false, "the RomFS");
    p.add(i, i.image.as_deref(), Access::FileRead, false, "the image");
    p.add(i, i.nup.as_deref(), Access::FileRead, false, "the player's .nup, its files read in place");
    // (the folder alone, listed: nothing in it is opened, mapped or written, and no ACL is changed)
    p.add(i, i.nvidia_models.as_deref(), Access::FileRead, false, "NVIDIA's models folder (listed, for Streamline)");
    // (a folder a switch names written, never at or above the game folder nor at or under the program's: the game would
    // write its own program, or the whole of its folder)
    let program = i.program_dir.as_deref().and_then(path_norm);
    let fixed = [
        (i.nfc_dir.as_deref(), "the NFC tags"),
        (i.shader_store.as_deref(), "the renderer's shader store"),
        (i.shader_cache.as_deref(), "the builder's shader caches (LONGSHOT_SHADER_CACHE)"),
    ];
    let switches = i.switch_dirs.iter().map(|d| (Some(d.as_str()), "a diagnostic switch's folder"));
    for (d, why) in fixed.into_iter().chain(switches) {
        let Some(n) = d.and_then(path_norm) else {
            p.add(i, d, Access::Write, true, why);
            continue;
        };
        if under(g, &n) || program.as_deref().is_some_and(|b| under(&n, b) || under(b, &n)) {
            p.drop_path(&n, "a written folder at or above the game folder, or at the program's");
        } else {
            p.add(i, Some(&n), Access::Write, true, why);
        }
    }
    p.serving = false;
    for f in i.program_files.iter().take(PROGRAM_FILES_MAX) {
        p.add(
            i,
            Some(f),
            Access::FileRead,
            false,
            "the program's own file (the exe, a DLL: Windows loads it as the container)",
        );
    }
    p.guard = [Some(g), i.program_dir.as_deref()].into_iter().flatten().filter_map(path_norm).collect();
    if i.local_appdata.is_some() {
        for c in DRIVER_CACHES {
            p.add_in(i, i.local_appdata.as_deref(), c, Access::Write, true, "a driver's shader cache");
        }
    }
    for d in i.dlss_dirs.iter().take(2) {
        p.add(i, Some(d), Access::Read, false, "DLSS's runtime");
    }
    if i.game_ngx {
        // (the one ACL under the game folder but the program's own files: NGX opens its runtime itself, not through the
        // builder's service. Read alone, so the container still writes nothing there that a later start would load)
        let guard = std::mem::take(&mut p.guard);
        p.add_in(i, Some(g), "ngx", Access::Read, false, "DLSS's runtime in the game folder");
        p.guard = guard;
    }
    (true, p)
}

#[cfg(test)]
mod tests {
    //! The plan's checks, from tests/test_sandbox_windows.py's C driver (`plan()`), on a launcher's layout with
    //! made-up folders.
    use super::*;

    fn layout() -> Input {
        let s = |p: &str| Some(p.to_owned());
        Input {
            game_dir: s(r"C:\Games\Claysong"),
            program_dir: s(r"C:\Games\Claysong"),
            program_files: vec![
                r"C:\Games\Claysong\longshot-game.exe".into(),
                r"C:\Games\Claysong\longshot_vk.dll".into(),
                r"C:\Games\Claysong\SDL3.dll".into(),
            ],
            user_dir: s(r"C:\Users\p\AppData\Roaming\Claysong"),
            settings_dir: s(r"C:\Games\Claysong\settings"),
            mods_list: s(r"C:\Users\p\AppData\Roaming\Claysong\profile.json"),
            mods_trust: s(r"C:\Users\p\AppData\Roaming\Claysong\trust.json"),
            mods_dir: s(r"C:\Games\Claysong\mods"),
            romfs: s(r"C:\Games\Claysong\romfs"),
            local_appdata: s(r"C:\Users\p\AppData\Local"),
            nfc_dir: s(r"C:\Users\p\AppData\Local\Claysong\nfc"),
            shader_store: s(r"C:\Users\p\AppData\Local\Claysong\shaders"),
            dlss_dirs: vec![r"C:\Users\p\AppData\Local\Claysong\ngx".into()],
            nup: s(r"C:\Users\p\Downloads\game.nup"),
            never: [
                r"C:\Users\p",
                r"C:\Users\p\AppData\Roaming",
                r"C:\Users\p\AppData\Local",
                r"C:\Windows",
                r"C:\Program Files",
                r"C:\ProgramData",
            ]
            .map(String::from)
            .to_vec(),
            record_dir: s(r"C:\Users\p\AppData\Local\Claysong\sandbox"),
            ..Input::default()
        }
    }

    fn made(i: &Input) -> Grants {
        let (ok, p) = plan(i);
        assert!(ok && !p.full, "plan made");
        p
    }

    fn has(p: &Grants, path: &str, access: Access) -> bool {
        p.find(path).is_some_and(|g| g.access == access)
    }

    #[test]
    fn a_launcher_s_layout() {
        let i = layout();
        let p = made(&i);
        let first = p.live().next().unwrap();
        assert!(first.path == r"C:\Games\Claysong" && first.access == Access::Read, "the game folder read, first");
        for sub in GAME_SUBDIRS {
            let g = p.find(&format!(r"C:\Games\Claysong\{sub}")).unwrap_or_else(|| panic!("{sub}"));
            assert!(g.access == Access::Write && g.make, "the game folder's {sub} written, made first");
        }
        assert!(has(&p, r"C:\Users\p\AppData\Roaming\Claysong", Access::FileRead), "the user folder only listed");
        for sub in USER_SUBDIRS {
            assert!(has(&p, &format!(r"C:\Users\p\AppData\Roaming\Claysong\{sub}"), Access::Write), "{sub}");
        }
        assert!(p.find(r"C:\Users\p\AppData\Roaming\Claysong\launcher").is_none(), "no launcher folder");
        assert!(
            p.find(r"C:\Games\Claysong\settings").is_none_or(|g| g.access == Access::Read)
                && p.find(r"C:\Games\Claysong\settings\settings.toml").is_none(),
            "the settings' folder read alone (the builder writes its file), never the file in place"
        );
        assert!(
            has(&p, r"C:\Users\p\AppData\Roaming\Claysong\profile.json", Access::FileRead),
            "the builder writes it"
        );
        assert!(!has(&p, r"C:\Users\p\AppData\Roaming\Claysong\profile.json", Access::FileWrite));
        assert!(has(&p, r"C:\Users\p\AppData\Roaming\Claysong\trust.json", Access::FileRead), "trust.json read alone");
        assert!(has(&p, r"C:\Users\p\AppData\Roaming\Claysong\claysong_mod_items.txt", Access::FileWrite));
        assert!(has(&p, r"C:\Users\p\AppData\Roaming\Claysong\mouse_sens.txt", Access::FileWrite), "mouse_sens.txt");
        assert!(p.find(r"C:\Games\Claysong\language.txt").is_none(), "language.txt: the game writes none");
        assert!(
            p.find(r"C:\Games\Claysong\mods").is_none() && p.find(r"C:\Games\Claysong\romfs").is_none(),
            "the mods and the RomFS under the game folder: no grant of their own"
        );
        for c in ["NVIDIA\\DXCache", "NVIDIA\\GLCache", "AMD\\VkCache", "Intel\\ShaderCache", "D3DSCache"] {
            assert!(has(&p, &format!(r"C:\Users\p\AppData\Local\{c}"), Access::Write), "{c}");
        }
        assert!(has(&p, r"C:\Users\p\AppData\Local\Claysong\nfc", Access::Write), "the NFC tags");
        let store = p.find(r"C:\Users\p\AppData\Local\Claysong\shaders").unwrap();
        assert!(store.access == Access::Write && store.make, "the shader store written, made first");
        assert!(has(&p, r"C:\Users\p\AppData\Local\Claysong\ngx", Access::Read), "DLSS's runtime read");
        assert!(
            has(&p, r"C:\Users\p\Downloads\game.nup", Access::FileRead) && p.find(r"C:\Users\p\Downloads").is_none(),
            "the .nup read alone"
        );
        assert!(p.find(r"C:\Users\p\AppData\Local\Claysong").is_none(), "no grant on Claysong's own %LOCALAPPDATA%");
        // (the player's folders are the builder's roots, no ACL; what Windows itself opens as the container keeps one)
        for g in p.live() {
            let local =
                under(&g.path, r"C:\Users\p\AppData\Local") && !under(&g.path, r"C:\Users\p\AppData\Local\Claysong");
            let acl = local
                || same(&g.path, r"C:\Users\p\AppData\Local\Claysong\ngx")
                || i.program_files.iter().any(|f| same(&g.path, f));
            assert_eq!(g.served, !acl, "{}", g.path);
        }
        // (the program's own files, each its own ACE, read and run; never the game folder by ACL)
        for f in &i.program_files {
            let g = p.find(f).unwrap_or_else(|| panic!("{f}"));
            assert!(g.access == Access::FileRead && !g.served && first.served, "{f}: read by an ACE of its own");
        }
        assert_eq!(
            Access::FileRead.mask() & 0x20,
            0x20,
            "a file read's ACE runs it too (FILE_EXECUTE: the loader maps it)"
        );
        assert!(p.live().all(|g| g.served || !same(&g.path, r"C:\Games\Claysong")), "no ACL on the game folder");
        assert!(
            !p.live().any(|g| i.never.iter().any(|n| under(n, &g.path))),
            "nothing at or above the player's folders"
        );
        assert!(p.dropped.is_empty(), "nothing dropped: {:?}", p.dropped);
        assert!(
            !p.live().any(|g| under(r"C:\Users\p\AppData\Local\Claysong\sandbox", &g.path)),
            "nothing at or above the grants' record's folder"
        );
        assert!(p.find(r"C:\Games\Claysong\diagnostics\logs").is_none(), "flat: no diagnostics\\");
    }

    #[test]
    fn a_profile_s_settings_folder_is_read_alone() {
        let mut i = layout();
        i.settings_dir = Some(r"D:\Profiles\two\settings".into());
        let p = made(&i);
        let g = p.find(r"D:\Profiles\two\settings").expect("granted");
        assert!(g.access == Access::Read && g.served, "read, served by the builder (its settings_write writes)");
        assert!(p.find(r"D:\Profiles\two\settings\settings.toml").is_none(), "no grant of the file");
    }

    /// A launcher profile's folder (tests/test_sandbox_profile.py): its mods\ read, its saves\ save tree written (the
    /// folder itself listed), its settings\ folder read (the builder writes its file), its profile.json and its trust.json read
    /// alone, and nothing else of it.
    #[test]
    fn a_profile_is_granted_what_it_needs_and_no_more() {
        const P: &str = r"C:\Users\p\AppData\Roaming\ClaysongLauncher\profiles\ana";
        let s = |rest: &str| Some(format!("{P}{rest}"));
        let i = Input {
            game_dir: Some(r"C:\Games\Claysong".into()),
            user_dir: Some(r"C:\Users\p\AppData\Roaming\Claysong".into()),
            settings_dir: s(r"\settings"),
            mods_list: s(r"\profile.json"),
            mods_trust: s(r"\trust.json"),
            mods_dir: s(r"\mods"),
            save_dir: s(r"\saves"),
            romfs: Some(r"C:\Games\Claysong\romfs".into()),
            local_appdata: Some(r"C:\Users\p\AppData\Local".into()),
            never: [r"C:\Users\p", r"C:\Users\p\AppData\Roaming", r"C:\Users\p\AppData\Local", r"C:\Windows"]
                .map(String::from)
                .to_vec(),
            record_dir: Some(r"C:\Users\p\AppData\Local\Claysong\sandbox".into()),
            ..Input::default()
        };
        let p = made(&i);
        assert!(p.dropped.is_empty(), "a grant dropped: {:?}", p.dropped);
        let mut mine: Vec<(String, &str)> =
            p.live().filter(|g| under(&g.path, P)).map(|g| (g.path[P.len()..].to_owned(), g.access.name())).collect();
        mine.sort();
        let mut want = vec![
            (r"\saves".to_owned(), "file-read"),
            (r"\saves\save".into(), "write"),
            (r"\saves\save-work".into(), "write"),
            (r"\saves\modstore".into(), "write"),
            (r"\settings".into(), "read"),
            (r"\profile.json".into(), "file-read"),
            (r"\trust.json".into(), "file-read"),
            (r"\mods".into(), "read"),
        ];
        want.sort();
        assert_eq!(mine, want, "the profile's grants");
        // (the builder's own state, the log's tail halves: no grant on it, nor on the profile or a folder above it)
        let builder = format!(r"{P}uilder");
        assert!(!p.live().any(|g| under(&builder, &g.path) || under(&g.path, &builder)), "a grant reaches builder\\");
    }

    #[test]
    fn an_organized_game_folder() {
        let mut i = layout();
        i.organized = true;
        let q = made(&i);
        for d in ["logs", "perf_pending", "perf_sent"] {
            assert!(has(&q, &format!(r"C:\Games\Claysong\diagnostics\{d}"), Access::Write), "{d}");
        }
        assert!(q.find(r"C:\Games\Claysong\logs").is_none(), "no logs\\ at the top");
        assert!(q.find(r"C:\Games\Claysong\diagnostics\bug-reports").is_none(), "bug-reports\\ the builder's");
        assert!(has(&q, r"C:\Games\Claysong\cache", Access::Write), "cache\\ at the top, as flat");
        assert!(q.find(r"C:\Games\Claysong\config\language.txt").is_none(), "no config\\language.txt");
    }

    /// The builder's shader caches and the diagnostic switches' folders written (files_rules SHADER_CACHE,
    /// SWITCH_DIRS), guarded as the store: never at or above the game folder.
    #[test]
    fn the_shader_caches_and_the_switches_folders_are_written() {
        let mut i = layout();
        i.shader_cache = Some(r"C:\Users\p\AppData\Local\longshot-builder\shaders\s1\nv".into());
        i.switch_dirs = vec![r"C:\Users\p\shots".into(), r"C:\Games".into()];
        let (_, p) = plan(&i);
        assert!(has(&p, r"C:\Users\p\AppData\Local\longshot-builder\shaders\s1\nv", Access::Write), "the caches");
        assert!(has(&p, r"C:\Users\p\shots", Access::Write), "a switch's folder");
        assert!(p.find(r"C:\Games").is_none() && !p.dropped.is_empty(), "above the game folder: dropped");
    }

    #[test]
    fn nothing_at_or_above_the_record() {
        let mut i = layout();
        i.shader_store = Some(r"C:\Users\p\AppData\Local\Claysong".into());
        let (_, p) = plan(&i);
        assert!(p.find(r"C:\Users\p\AppData\Local\Claysong").is_none() && !p.dropped.is_empty());
        let mut i = layout();
        i.nfc_dir = Some(r"C:\Users\p\AppData\Local\Claysong\sandbox".into());
        let (_, p) = plan(&i);
        assert!(p.find(r"C:\Users\p\AppData\Local\Claysong\sandbox").is_none() && !p.dropped.is_empty());
        // (nor under it: the builder's own crash dumps are written there, sandbox_windows.rs dump)
        let mut i = layout();
        i.nfc_dir = Some(r"C:\Users\p\AppData\Local\Claysong\sandbox\dumps".into());
        i.dev_mods = vec![r"C:\Users\p\AppData\Local\Claysong\sandbox\x".into()];
        let (_, p) = plan(&i);
        assert!(!p.live().any(|g| under(&g.path, r"C:\Users\p\AppData\Local\Claysong\sandbox")), "under the record");
    }

    /// DLSS's runtime as a build places it, in the game folder's `ngx\`: an ACL of its own, read alone, and none when it
    /// is a junction.
    #[test]
    fn the_game_folder_s_dlss_runtime_is_read() {
        let ngx = r"C:\Games\Claysong\ngx";
        let mut i = layout();
        assert!(made(&i).find(ngx).is_none(), "none without the folder");
        i.game_ngx = true;
        let mut p = made(&i);
        assert!(p.live().any(|g| !g.served && same(&g.path, ngx) && g.access == Access::Read && !g.make));
        let acls = p.live().filter(|g| !g.served && under(&g.path, r"C:\Games\Claysong")).count();
        assert_eq!(acls, i.program_files.len() + 1, "the program's files and ngx alone");
        assert!(
            !p.live().any(|g| g.access == Access::Write && (under(&g.path, ngx) || under(ngx, &g.path))),
            "nothing writes it"
        );
        p.recheck(&i, |path, _| Ok(if same(path, ngx) { r"D:\elsewhere".into() } else { path.into() }));
        assert!(!p.live().any(|g| same(&g.path, ngx)), "a junction there");
    }

    /// NVIDIA's models folder, for Streamline: the folder alone, listed and served (no ACL), nothing in it or around it,
    /// nothing written; none without Streamline (a symlink there is refused by gather's nvidia_models).
    #[test]
    fn nvidia_s_models_folder_is_listed_alone() {
        let models = r"C:\ProgramData\NVIDIA\NGX\models";
        let mut i = layout();
        assert!(made(&i).find(models).is_none(), "none without Streamline");
        i.nvidia_models = Some(models.into());
        let p = made(&i);
        assert!(p.live().any(|g| g.served && same(&g.path, models) && g.access == Access::FileRead && !g.make));
        let around = p.live().filter(|g| under(&g.path, r"C:\ProgramData") || under(models, &g.path)).count();
        assert_eq!(around, 1, "that folder and nothing above or under it");
    }

    /// No ACL at, above or under the game folder or the program's but the program's own, and no written root at or
    /// above the game folder or in the program's: a shader store, NFC or DLSS folder there (`LONGSHOT_SHADER_STORE=...`
    /// made whole by Windows is the game folder) is dropped.
    #[test]
    fn no_acl_at_above_or_under_the_game_folder() {
        for at in [
            r"C:\Games\Claysong",
            r"C:\Games",
            r"C:\Games\Claysong\x",
            r"C:\Games\Claysong\longshot_vk.dll",
            r"C:\Games\Claysong\cache",
        ] {
            let mut i = layout();
            i.shader_store = Some(at.into());
            i.nfc_dir = Some(format!(r"{at}\nfc"));
            i.dlss_dirs = vec![at.into()];
            let (ok, p) = plan(&i);
            assert!(ok, "{at}");
            for g in p.live().filter(|g| !g.served) {
                assert!(
                    i.program_files.iter().any(|f| same(&g.path, f)) && g.access == Access::FileRead
                        || !(under(&g.path, r"C:\Games\Claysong") || under(r"C:\Games\Claysong", &g.path)),
                    "{at}: an ACL {} on {}",
                    g.access.name(),
                    g.path
                );
            }
            for g in p.live().filter(|g| g.served && g.access == Access::Write) {
                assert!(
                    !under(r"C:\Games\Claysong", &g.path) && !under(&g.path, r"C:\Games\Claysong\bin"),
                    "{at}: a written root {} at or above the game folder, or in the program's",
                    g.path
                );
            }
            assert!(!p.dropped.is_empty(), "{at}: said");
        }
        // (the program folder is the game folder: no ACL on it, the program's files each their own)
        let mut i = layout();
        i.shader_store = Some(r"C:\Games\Claysong".into());
        let (_, p) = plan(&i);
        assert!(!p.live().any(|g| !g.served && same(&g.path, r"C:\Games\Claysong")), "no ACL on the game folder");
        let acl: Vec<_> = p.live().filter(|g| !g.served && under(&g.path, r"C:\Games\Claysong")).collect();
        assert!(
            acl.len() == i.program_files.len() && acl.iter().all(|g| g.access == Access::FileRead),
            "the program's files read alone: {acl:?}"
        );
        // (the plan's own grants there stay: a portable user folder's, the settings', the organized diagnostics\, all
        // the builder's roots, not ACLs)
        let mut i = layout();
        i.organized = true;
        i.user_dir = Some(r"C:\Games\Claysong\user".into());
        i.shader_store = Some(r"C:\Games\Claysong".into());
        let (ok, p) = plan(&i);
        assert!(ok);
        for (d, a) in [
            (r"C:\Games\Claysong\user\save", Access::Write),
            (r"C:\Games\Claysong\cache", Access::Write),
            (r"C:\Games\Claysong\diagnostics\logs", Access::Write),
        ] {
            let g = p.find(d).unwrap_or_else(|| panic!("{d} kept"));
            assert!(g.access == a && g.served, "{d}");
        }
    }

    /// Short names are refused; a never list too long refuses the plan; a grant whose real path is another (a
    /// junction to the home folder) or above a never folder's real one is dropped.
    #[test]
    fn grants_by_what_they_are_on_the_disk() {
        let mut i = layout();
        i.dev_mods = vec![r"C:\Users\PLAYER~1".into(), r"D:\mods\hud~2x".into()];
        let p = made(&i);
        assert!(p.find(r"C:\Users\PLAYER~1").is_none() && p.find(r"D:\mods\hud~2x").is_none(), "short names");
        let mut i = layout();
        i.never = (0..NEVER_MAX + 1).map(|n| format!(r"C:\N{n}")).collect();
        assert!(!plan(&i).0, "a ninth never folder: no plan");
        let mut i = layout();
        i.dev_mods = vec![r"D:\mods\symlink".into(), r"D:\mods\plain".into(), r"D:\mods\gone".into()];
        i.never.push(r"E:\Home\p".into());
        i.dev_mods.push(r"F:\Home".into());
        assert!(made(&i).find(r"D:\mods\symlink").is_some(), "textually fine");
        i.mods_dir = Some(r"E:\Mods".into());
        i.romfs = Some(r"D:\Dumps\romfs".into());
        let mut p = made(&i);
        p.recheck(&i, |path, follow| match path {
            r"E:\Mods" if follow => Ok(r"C:\Users\p".into()),
            r"D:\Dumps\romfs" if follow => Ok(r"G:\romfs".into()),
            r"C:\Users\p\AppData\Local\NVIDIA\DXCache" if !follow => Ok(r"H:\cache".into()),
            r"D:\mods\symlink" => Ok(r"C:\Users\p".into()),
            r"D:\mods\gone" => Err("a symlink in its path"),
            r"E:\Home\p" => Ok(r"F:\Home\p".into()),
            other => Ok(other.into()),
        });
        assert!(p.find(r"D:\mods\symlink").is_none(), "a junction to the home folder");
        assert!(p.find(r"D:\mods\gone").is_none(), "a reparse point in its path");
        assert!(has(&p, r"D:\mods\plain", Access::Read), "a real folder kept");
        assert!(has(&p, r"C:\Games\Claysong", Access::Read), "the game folder kept");
        assert!(p.find(r"E:\Mods").is_none(), "a root whose real path is the home folder");
        assert!(has(&p, r"D:\Dumps\romfs", Access::Read), "a root moved to another drive kept");
        assert!(p.find(r"C:\Users\p\AppData\Local\NVIDIA\DXCache").is_none(), "an ACL that is a symlink");
        assert!(p.find(r"F:\Home").is_none(), "above a never folder's real path (E:\\Home\\p a junction to F:)");
    }

    #[test]
    fn a_profile_s_saves() {
        let mut i = layout();
        i.save_dir = Some(r"D:\Profiles\two\saves".into());
        let p = made(&i);
        assert!(has(&p, r"D:\Profiles\two\saves", Access::FileRead), "listed");
        let save = p.find(r"D:\Profiles\two\saves\save").unwrap();
        assert!(save.access == Access::Write && save.make);
        assert!(has(&p, r"D:\Profiles\two\saves\save-work", Access::Write));
        assert!(has(&p, r"D:\Profiles\two\saves\modstore", Access::Write));
        assert!(
            p.find(r"D:\Profiles\one\saves\save").is_none()
                && p.find(r"D:\Profiles\two").is_none()
                && p.find(r"D:\Profiles").is_none(),
            "no other profile, nothing above it"
        );
        i.save_dir = Some("saves".into());
        let (_, p) = plan(&i);
        assert!(p.find("saves").is_none() && !p.dropped.is_empty(), "a saves folder that is no whole path");
    }

    #[test]
    fn what_the_game_reads_from_elsewhere() {
        let mut i = layout();
        i.romfs = Some(r"D:\Dumps\romfs".into());
        i.image = Some(r"D:\Dumps\image.bin".into());
        i.mods_dir = Some(r"E:\Mods".into());
        i.dev_mods = vec![r"F:\Dev\hud".into()];
        let p = made(&i);
        assert!(has(&p, r"D:\Dumps\romfs", Access::Read), "a RomFS elsewhere read");
        assert!(has(&p, r"D:\Dumps\image.bin", Access::FileRead), "an image elsewhere read as a file");
        assert!(has(&p, r"E:\Mods", Access::Read), "the profile's mods elsewhere read");
        assert!(has(&p, r"F:\Dev\hud", Access::Read), "a development mod's folder read");
    }

    #[test]
    fn a_development_mod_is_never_the_home_a_root_or_a_system_folder() {
        let mut i = layout();
        i.dev_mods = [r"C:\Users\p", r"C:\", r"C:\Windows", r"C:\Users"].map(String::from).to_vec();
        let (_, p) = plan(&i);
        for d in [r"C:\Users\p", r"C:\", r"C:\Windows", r"C:\Users"] {
            assert!(p.find(d).is_none(), "{d}");
        }
        assert!(p.dropped.len() >= 4);
        i.dev_mods = vec![r"C:\Users\p\mods\hud".into()];
        assert!(has(&made(&i), r"C:\Users\p\mods\hud", Access::Read), "one in a folder of its own: read");
    }

    #[test]
    fn a_user_folder_in_the_game_folder() {
        let mut i = layout();
        i.user_dir = Some(r"C:\Games\Claysong\user".into());
        i.settings_dir = Some(r"C:\Games\Claysong\user\settings".into());
        i.mods_list = Some(r"C:\Games\Claysong\user\mods.json".into());
        let (_, p) = plan(&i);
        // (the user folder in the game folder: never written whole (the launcher's launcher\ in it), read with the game
        // folder, written in its own folders alone)
        assert!(p.find(r"C:\Games\Claysong\user").is_none(), "neither written whole nor listed apart");
        for sub in USER_SUBDIRS {
            assert!(has(&p, &format!(r"C:\Games\Claysong\user\{sub}"), Access::Write), "{sub}");
        }
        assert!(
            p.live().all(|g| !matches!(g.access, Access::Write | Access::FileWrite)
                || !r"C:\Games\Claysong\user\launcher\x".starts_with(g.path.as_str())),
            "the launcher's folder written by no grant"
        );
    }

    #[test]
    fn folders_that_are_never_granted() {
        let mut i = layout();
        i.user_dir = Some(r"C:\Users\p\AppData\Roaming".into());
        assert!(plan(&i).1.find(r"C:\Users\p\AppData\Roaming").is_none(), "%APPDATA% itself as the user folder");
        let mut i = layout();
        i.user_dir = Some(r"C:\".into());
        let (_, p) = plan(&i);
        assert!(p.find(r"C:\").is_none() && !p.dropped.is_empty(), "a drive's root as the user folder");
        for game in [r"\\nas\games\Claysong", r"C:\Users\p", r"C:\Users"] {
            let mut i = layout();
            i.game_dir = Some(game.into());
            assert!(!plan(&i).0, "{game} as the game folder: no plan");
        }
    }

    #[test]
    fn one_grant_with_as_much_from_higher_up() {
        let none = Input::default();
        let mut q = Grants::default();
        q.add(&none, Some(r"D:\a\b"), Access::Write, true, "low");
        q.add(&none, Some(r"D:\a"), Access::Write, false, "high");
        q.add(&none, Some(r"D:\a\c"), Access::Read, false, "under");
        q.add(&none, Some(r"D:\a"), Access::Write, false, "again");
        let live: Vec<_> = q.live().collect();
        assert!(live.len() == 1 && live[0].path == r"D:\a" && live[0].access == Access::Write, "one write left");
        let mut q = Grants::default();
        q.add(&none, Some(r"D:\a"), Access::Read, false, "read");
        q.add(&none, Some(r"D:\a\w"), Access::Write, false, "write under read");
        assert_eq!(q.live().count(), 2, "a write under a read kept");
        let mut q = Grants::default();
        for n in 0..GRANTS_MAX + 4 {
            q.add(&none, Some(&format!(r"D:\x{n}")), Access::Read, false, "many");
        }
        assert!(q.full && q.g.len() == GRANTS_MAX, "full is said, never past the end");
    }

    #[test]
    fn the_masks_and_the_names() {
        assert_eq!(Access::Read.mask(), 0x1200a9);
        assert!(Access::Write.mask() & 0x10000 != 0 && Access::Write.mask() & 0x2 != 0, "write has DELETE");
        assert!(Access::FileWrite.mask() & 0x10000 == 0 && Access::FileWrite.mask() & 0x2 != 0, "in place: no DELETE");
        assert_eq!(Access::FileRead.mask() & 0x6, 0, "a file read cannot write");
        assert!(Access::Read.inherit() == 3 && Access::Write.inherit() == 3);
        assert!(Access::FileWrite.inherit() == 0 && Access::FileRead.inherit() == 0);
        assert!(Access::of("write") == Some(Access::Write) && Access::of("file-write") == Some(Access::FileWrite));
        assert_eq!(Access::of("full"), None);
    }

    #[test]
    fn the_needs_list_and_the_items_journal() {
        let mut needs = String::new();
        assert!(needs_add(&mut needs, r"D:\Game") && needs_add(&mut needs, r"E:\a.nup"));
        assert_eq!(needs, r"D:\Game|E:\a.nup");
        assert!(!needs_add(&mut needs, r"D:\a|b") && !needs_add(&mut needs, ""));
        let mut full = "x".repeat(NEEDS_MAX - 4);
        assert!(!needs_add(&mut full, r"D:\Longer\path"), "a full list refused");
        assert_eq!(items_file(Some(r"C:\U\")).as_deref(), Some(r"C:\U\claysong_mod_items.txt"));
        assert_eq!(items_file(Some("")), None);
    }
}
