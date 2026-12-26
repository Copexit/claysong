//! The emulators on this PC and their mods for this game (`mod emulators`): the launcher's scan, here. Yuzu's family
//! (Eden and its forks, yuzu, suyu, sudachi, citron, torzu) keeps mods in `<data>/load/<title id>/<mod>/` (or the
//! `load_directory` its `qt-config.ini` names) and `<data>/sdmc/atmosphere/contents/<title id>/`; Ryujinx in
//! `<data>/mods/contents/<title id>/<mod>/` and `<data>/sdcard/atmosphere/contents/<title id>/`. Folders are read,
//! never changed, and no symlink is followed.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// The game's title id, as the emulators name its folders (any case).
pub const TITLE: &str = "0400486024DEC000";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    Yuzu,
    Ryujinx,
}

/// One emulator looked for: its name, what it is shown as, its data folders (`{data}`: `$XDG_DATA_HOME` or
/// `~/.local/share`; `{config}`: `$XDG_CONFIG_HOME` or `~/.config`; `{appdata}`: `%APPDATA%`), its layout.
struct Emulator {
    name: &'static str,
    display: &'static str,
    linux: &'static [&'static str],
    windows: &'static [&'static str],
    layout: Layout,
}

const fn yuzu(
    name: &'static str,
    display: &'static str,
    linux: &'static [&'static str],
    windows: &'static [&'static str],
) -> Emulator {
    Emulator { name, display, linux, windows, layout: Layout::Yuzu }
}

const EDEN_L: &[&str] = &["{data}/eden"];
const EDEN_W: &[&str] = &["{appdata}/eden"];

/// Every emulator looked for, in the launcher's order (Eden's forks share its folder, and are one emulator there).
const EMULATORS: &[Emulator] = &[
    yuzu("lichii", "Lichii", &["{data}/lichii", "{data}/eden"], &["{appdata}/lichii", "{appdata}/eden"]),
    yuzu("frizti", "Frizti (Fritchii)", EDEN_L, EDEN_W),
    yuzu("orchid", "Orchid", EDEN_L, EDEN_W),
    yuzu("pokedinner", "PokeDinner", EDEN_L, EDEN_W),
    yuzu("eden", "Eden", EDEN_L, EDEN_W),
    yuzu("eglantine", "Eglantine", &["{data}/eglantine"], &["{appdata}/eglantine"]),
    yuzu("yuzu", "yuzu", &["{data}/yuzu"], &["{appdata}/yuzu"]),
    yuzu("suyu", "suyu", &["{data}/suyu"], &["{appdata}/suyu"]),
    yuzu("sudachi", "Sudachi", &["{data}/sudachi"], &["{appdata}/sudachi"]),
    yuzu("citron", "Citron", &["{data}/citron"], &["{appdata}/citron"]),
    yuzu("torzu", "torzu", &["{data}/torzu"], &["{appdata}/torzu"]),
    Emulator {
        name: "ryujinx",
        display: "Ryujinx",
        linux: &["{config}/Ryujinx"],
        windows: &["{appdata}/Ryujinx"],
        layout: Layout::Ryujinx,
    },
];

/// Where the user's folders are: the environment read through `getenv`, for this platform (`windows`).
pub struct Places<'a> {
    /// The environment.
    pub getenv: &'a dyn Fn(&str) -> Option<String>,
    /// Windows' folders, not Linux's.
    pub windows: bool,
}

impl Places<'_> {
    /// This process's environment, on this platform.
    #[must_use]
    pub fn here(getenv: &dyn Fn(&str) -> Option<String>) -> Places<'_> {
        Places { getenv, windows: cfg!(windows) }
    }
    fn var(&self, k: &str) -> Option<String> {
        (self.getenv)(k).filter(|v| !v.is_empty())
    }
    fn home(&self) -> PathBuf {
        self.var("HOME").or_else(|| self.var("USERPROFILE")).map(PathBuf::from).unwrap_or_default()
    }
    fn config(&self) -> PathBuf {
        self.var("XDG_CONFIG_HOME").map_or_else(|| self.home().join(".config"), PathBuf::from)
    }
    fn expand(&self, t: &str) -> PathBuf {
        let (head, rest) = t.split_once('/').unwrap_or((t, ""));
        let base = match head {
            "{data}" => self.var("XDG_DATA_HOME").map_or_else(|| self.home().join(".local/share"), PathBuf::from),
            "{config}" => self.config(),
            "{appdata}" => self.var("APPDATA").map_or_else(|| self.home().join("AppData/Roaming"), PathBuf::from),
            _ => PathBuf::from(head),
        };
        base.join(rest)
    }
}

fn real_dir(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

/// A folder's real folders (no links), by name.
fn folders(p: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(p)
        .map(|r| r.flatten().map(|e| e.path()).filter(|p| real_dir(p)).collect())
        .unwrap_or_default();
    v.sort();
    v
}

fn title_folders(p: &Path) -> Vec<PathBuf> {
    folders(p)
        .into_iter()
        .filter(|f| f.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(TITLE)))
        .collect()
}

fn has_mod_folders(d: &Path) -> bool {
    ["romfs", "exefs", "cheats"].iter().any(|n| real_dir(&d.join(n)))
}

type Ini = BTreeMap<String, BTreeMap<String, String>>;

/// A Qt settings file as {section (lower case): {key: value}} (`%20` in sections read as spaces, quoted values
/// unquoted); empty when it cannot be read.
fn read_ini(path: &Path) -> Ini {
    let mut ini = Ini::new();
    let ok = std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() <= 4 << 20);
    let Some(text) = ok.then(|| std::fs::read_to_string(path).ok()).flatten() else { return ini };
    let mut section = String::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with([';', '#']) {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].replace("%20", " ").to_lowercase();
            continue;
        }
        let Some((k, v)) = line.split_once('=').filter(|(k, _)| !k.is_empty()) else { continue };
        let mut v = v.trim().to_owned();
        if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
            v = v[1..v.len() - 1].replace("\\\"", "\"").replace("\\\\", "\\");
        }
        ini.entry(section.clone()).or_default().insert(k.trim().to_owned(), v);
    }
    ini
}

fn value<'a>(ini: &'a Ini, s: &str, k: &str) -> Option<&'a str> {
    ini.get(s).and_then(|m| m.get(k)).map(String::as_str).filter(|v| !v.is_empty())
}

fn is_title(v: &str) -> bool {
    let v = v.trim();
    if let (Ok(n), Ok(t)) = (v.parse::<u64>(), u64::from_str_radix(TITLE, 16)) {
        return n == t;
    }
    v.trim_start_matches("0x").trim_start_matches("0X").eq_ignore_ascii_case(TITLE)
}

/// The add-ons a yuzu-family emulator switched off for this game (`DisabledAddOns`).
fn disabled(ini: &Ini) -> Vec<String> {
    let Some(s) = ini.get("disabledaddons") else { return Vec::new() };
    let mut off = Vec::new();
    for (k, v) in s {
        let Some(n) = k.strip_suffix("\\title_id").filter(|_| is_title(v)) else { continue };
        let pre = format!("{n}\\disabled\\");
        off.extend(s.iter().filter(|(k, _)| k.starts_with(&pre) && k.ends_with("\\d")).map(|(_, d)| d.clone()));
    }
    off
}

/// Ryujinx's switches for this game's mods (`games/<title id>/mods.json`), by path and by name.
fn ryujinx_switches(data: &Path) -> (BTreeMap<PathBuf, bool>, BTreeMap<String, bool>) {
    let (mut by_path, mut by_name) = (BTreeMap::new(), BTreeMap::new());
    for g in title_folders(&data.join("games")) {
        let f = g.join("mods.json");
        if !std::fs::symlink_metadata(&f).is_ok_and(|m| m.is_file() && m.len() <= 4 << 20) {
            continue;
        }
        let v: Value = std::fs::read(&f).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        for m in v["mods"].as_array().into_iter().flatten() {
            let Some(on) = m["enabled"].as_bool() else { continue };
            if let Some(p) = m["path"].as_str().filter(|p| !p.is_empty()) {
                by_path.insert(PathBuf::from(p.trim_end_matches(['/', '\\'])), on);
            }
            if let Some(n) = m["name"].as_str().filter(|n| !n.is_empty()) {
                by_name.insert(n.to_owned(), on);
            }
        }
    }
    (by_path, by_name)
}

/// The most files one mod's folders are read for.
const ENTRIES_MAX: usize = 100_000;

/// Every real file under `root` (no symlink followed), its path from `root` and its size, at most [`ENTRIES_MAX`].
fn files_under(root: &Path) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((d, rel)) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&d) else { continue };
        for e in read.flatten() {
            let Ok(m) = std::fs::symlink_metadata(e.path()) else { continue };
            let path = if rel.is_empty() { name_of(&e.path()) } else { format!("{rel}/{}", name_of(&e.path())) };
            if m.is_dir() {
                stack.push((e.path(), path));
            } else if m.is_file() && out.len() < ENTRIES_MAX {
                out.push((path, m.len()));
            }
        }
    }
    out.sort();
    out
}

/// What a mod's folder holds: romfs files and bytes, ExeFS patches (`.ips`, `.pchtxt`) and code modules (the other
/// ExeFS files), cheat files.
fn holds(folder: &Path) -> Value {
    let romfs = files_under(&folder.join("romfs"));
    let exefs = files_under(&folder.join("exefs"));
    let is_patch = |n: &str| {
        let n = n.to_ascii_lowercase();
        n.ends_with(".ips") || n.ends_with(".pchtxt")
    };
    let patches: Vec<&str> = exefs.iter().map(|(n, _)| n.as_str()).filter(|n| is_patch(n)).collect();
    let modules: Vec<&str> = exefs.iter().map(|(n, _)| n.as_str()).filter(|n| !is_patch(n)).collect();
    json!({"romfs_files": romfs.len(), "romfs_bytes": romfs.iter().map(|(_, s)| s).sum::<u64>(),
           "patches": patches, "modules": modules, "cheats": files_under(&folder.join("cheats")).len()})
}

/// What says two mods are the same, as the launcher has it: the paths and sizes of every file in their `romfs/`,
/// `exefs/` and `cheats/` (links left out) and the bytes' hash of the code and cheat files up to 1 MiB; `None` with
/// no such file.
pub fn fingerprint(folder: &Path) -> Option<String> {
    let mut lines = Vec::new();
    for top in ["romfs", "exefs", "cheats"] {
        for (rel, size) in files_under(&folder.join(top)) {
            let mut line = format!("{top}/{rel}\0{size}");
            if top != "romfs" && size <= 1 << 20 {
                let bytes = std::fs::read(folder.join(top).join(&rel)).unwrap_or_default();
                line.push_str(&format!("\0{}", content::archive::sha256_hex(&bytes)));
            }
            lines.push(line);
        }
    }
    lines.sort();
    (!lines.is_empty()).then(|| content::archive::sha256_hex(lines.join("\n").as_bytes()))
}

/// The mods of a profile's mods/ folder by their fingerprint: (fingerprint, the folder's name).
fn ours(mods: Option<&Path>) -> Vec<(String, String)> {
    let Some(mods) = mods else { return Vec::new() };
    folders(mods).iter().filter_map(|f| Some((fingerprint(f)?, name_of(f)))).collect()
}

fn name_of(p: &Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// Every emulator on this PC and its mods for this game: `{emulators: [{name, data_folder, mod_folders, problem}],
/// mods: [{emulator, name, folder, source, enabled, code, romfs_files, romfs_bytes, patches, modules, cheats,
/// already}], looked: [folders]}`; `enabled` is null when the emulator's switch is not known; `already` the profile's
/// mods/ folder with the same files (by [`fingerprint`]), or null. `mod import <folder>` imports one.
#[must_use]
pub fn scan(places: &Places<'_>, mods_dir: Option<&Path>) -> Value {
    let mut groups: Vec<(PathBuf, Layout, Vec<&Emulator>)> = Vec::new();
    let mut looked: Vec<String> = Vec::new();
    for e in EMULATORS {
        let tried: Vec<PathBuf> =
            (if places.windows { e.windows } else { e.linux }).iter().map(|t| places.expand(t)).collect();
        let Some(used) = tried.iter().find(|t| real_dir(t)) else {
            for t in tried.iter().map(|t| t.display().to_string()) {
                if !looked.contains(&t) {
                    looked.push(t);
                }
            }
            continue;
        };
        match groups.iter_mut().find(|g| g.0 == *used) {
            Some(g) => g.2.push(e),
            None => groups.push((used.clone(), e.layout, vec![e])),
        }
    }
    let (mut emulators, mut mods) = (Vec::new(), Vec::new());
    let ours = std::cell::OnceCell::new();
    for (data, layout, programs) in groups {
        let folder_name = name_of(&data);
        // (the emulator the folder is named for first: Eden's folder is Eden's, its forks after it)
        let own = programs.iter().copied().find(|p| p.name.eq_ignore_ascii_case(&folder_name)).unwrap_or(programs[0]);
        let display = std::iter::once(own.display)
            .chain(programs.iter().filter(|p| p.name != own.name).map(|p| p.display))
            .collect::<Vec<_>>()
            .join(" / ");
        let mut push = |name: String, folder: &Path, source: &Path, enabled: Option<bool>| {
            let code = real_dir(&folder.join("exefs"));
            let print = fingerprint(folder);
            let already = print.and_then(|p| {
                ours.get_or_init(|| self::ours(mods_dir))
                    .iter()
                    .find(|(f, _)| *f == p)
                    .map(|(_, n)| format!("mods/{n}"))
            });
            let mut m = json!({"emulator": display, "name": name, "folder": folder, "source": source,
                               "enabled": enabled, "code": code, "already": already});
            if let (Value::Object(m), Value::Object(h)) = (&mut m, holds(folder)) {
                m.extend(h);
            }
            mods.push(m);
        };
        let seen = if layout == Layout::Yuzu {
            let config = [places.config().join(&folder_name).join("qt-config.ini"), data.join("config/qt-config.ini")]
                .into_iter()
                .find(|c| c.is_file());
            let ini = config.as_deref().map(read_ini).unwrap_or_default();
            let custom = (value(&ini, "data storage", "load_directory\\default") != Some("true"))
                .then(|| value(&ini, "data storage", "load_directory"))
                .flatten();
            let load = custom.map_or_else(|| data.join("load"), |d| data.join(d));
            let off = disabled(&ini);
            // (no settings file: the switches are not known)
            let known = !ini.is_empty();
            let switch = |n: &str| known.then(|| !off.iter().any(|o| o == n));
            for t in title_folders(&load) {
                for m in folders(&t).into_iter().filter(|m| has_mod_folders(m)) {
                    let n = name_of(&m);
                    let on = switch(&n);
                    push(n, &m, &t, on);
                }
            }
            let sdmc = data.join("sdmc/atmosphere/contents");
            for t in title_folders(&sdmc).into_iter().filter(|t| has_mod_folders(t)) {
                push("SDMC".into(), &t, &sdmc, switch("SDMC"));
            }
            [load, sdmc]
        } else {
            let (by_path, by_name) = ryujinx_switches(&data);
            let any = !by_path.is_empty() || !by_name.is_empty();
            let switch = |f: &Path, n: &str| by_path.get(f).or_else(|| by_name.get(n)).copied().or(any.then_some(true));
            let contents = data.join("mods/contents");
            for t in title_folders(&contents) {
                for m in folders(&t).into_iter().filter(|m| has_mod_folders(m)) {
                    let n = name_of(&m);
                    let on = switch(&m, &n);
                    push(n, &m, &t, on);
                }
            }
            let sd = data.join("sdcard/atmosphere/contents");
            for t in title_folders(&sd).into_iter().filter(|t| has_mod_folders(t)) {
                let on = switch(&t, "SD card");
                push("SD card".into(), &t, &sd, on);
            }
            [contents, sd]
        };
        emulators.push(json!({"name": display, "data_folder": data, "mod_folders": seen, "problem": Value::Null}));
    }
    json!({"emulators": emulators, "mods": mods, "looked": looked})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Scratch;

    #[test]
    fn eden_and_ryujinx_mods_are_found_with_their_switches() {
        let s = Scratch::new("emulators");
        let home = s.path().to_string_lossy().into_owned();
        s.write(".local/share/eden/load/0400486024dec000/Grass/romfs/a.bin", "a");
        s.write(".local/share/eden/load/0400486024DEC000/Speed/exefs/p.ips", "p");
        s.write(".local/share/eden/load/0100000000000000/Other/romfs/x", "another game's");
        s.write(
            ".config/eden/qt-config.ini",
            "[DisabledAddOns]\n1\\title_id=288309953924349952\n1\\disabled\\1\\d=Speed\n",
        );
        s.write(".config/Ryujinx/mods/contents/0400486024dec000/Hud/romfs/h", "h");
        let env = |k: &str| (k == "HOME").then(|| home.clone());
        // (the profile has Grass already: imported, its files the same)
        let mods = s.path().join("profile/mods");
        s.write("profile/mods/local~grass/romfs/a.bin", "a");
        s.write("profile/mods/local~grass/mod.toml", "");
        let r = scan(&Places { getenv: &env, windows: false }, Some(&mods));
        let names: Vec<&str> = r["emulators"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["Eden / Lichii / Frizti (Fritchii) / Orchid / PokeDinner", "Ryujinx"]);
        let mods: Vec<(&str, Value, bool)> = r["mods"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| (m["name"].as_str().unwrap(), m["enabled"].clone(), m["code"].as_bool().unwrap()))
            .collect();
        // (by folder: the title id in capitals first; one folder where the file system folds case, Windows' and macOS',
        // its mods by name)
        let load = s.path().join(".local/share/eden/load");
        let ours = std::fs::read_dir(&load).unwrap().filter(|e| e.as_ref().unwrap().file_name() != "0100000000000000");
        if ours.count() == 2 {
            assert_eq!(
                mods,
                [("Speed", json!(false), true), ("Grass", json!(true), false), ("Hud", Value::Null, false)]
            );
        } else {
            assert_eq!(
                mods,
                [("Grass", json!(true), false), ("Speed", json!(false), true), ("Hud", Value::Null, false)]
            );
        }
        let named = |n: &str| r["mods"].as_array().unwrap().iter().find(|m| m["name"] == n).unwrap();
        let speed = named("Speed");
        assert_eq!((speed["patches"].clone(), speed["modules"].clone()), (json!(["p.ips"]), json!([])));
        let grass = named("Grass");
        assert_eq!((grass["romfs_files"].as_u64(), grass["romfs_bytes"].as_u64()), (Some(1), Some(1)));
        assert_eq!((grass["already"].as_str(), speed["already"].as_str()), (Some("mods/local~grass"), None));
        assert!(r["looked"].as_array().unwrap().iter().any(|l| l.as_str().unwrap().ends_with("yuzu")));
    }
}
