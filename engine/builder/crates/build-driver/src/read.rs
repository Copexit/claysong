//! The read stage over the game-files and image crates: the [`GameFiles`] the builder runs with.

use crate::options::GameSource;
use crate::stages::{Check, Disk, GameFiles, GameRead, Patches, RomfsDir, RomfsPlaced};
use build_core::report::Reporter;
use build_core::{Error, IoContext, Result, fsx};
use game_files::nup::{self, Nup, Part};
use game_files::{checks, disk, mod_layout, nso, patches, romfs, title};
use std::collections::BTreeSet;
use std::path::Path;

/// The read stage.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReadStage;

/// The manifest mods of `profile` whose ExeFS patches and code modules a build takes (name, folder, on), in the order
/// of its `profile.json`: a mod's `exefs/` only under the permission `exefs` with its code accepted in the profile's
/// `trust.json` as it is now, else the mod is off (`game_files::code_mods::exefs_mods`). Each mod left out goes to
/// `log`, with why. None without a profile.
pub fn manifest_mods(profile: Option<&Path>, log: &mut dyn FnMut(String)) -> Result<Vec<patches::Mod>> {
    let mut mods = game_files::code_mods::exefs_mods(profile, log);
    // (the profile's source mods, read through the mod store's records in the builder's cache: `--cache`'s)
    if let Some(p) = profile {
        crate::modhook::note_profile(p);
        let cache = crate::layout::cache_root(crate::env_os);
        source_mods_whole(&cache, p, log)?;
        mods.extend(modtool::profile::store_code_mods(&cache, p, log));
    }
    Ok(mods)
}

/// Every source mod the profile has on, whole in the store at `cache`: one a cleared cache lost fetched again by its
/// hash from its source (`modtool::service::ensure_on_mods`). One that cannot be (offline, its source gone or no
/// longer listing that release) stops the build with `mod_unavailable`, naming it and its source: the player turns it
/// off, or builds again once it can be fetched. The profile is not changed.
pub fn source_mods_whole(cache: &Path, profile: &Path, log: &mut dyn FnMut(String)) -> Result<()> {
    if modtool::profile::missing_source_mods(cache, profile).is_empty() {
        return Ok(());
    }
    let play = |_: modtool::PlayRequest| std::process::ExitCode::FAILURE;
    let confirm = |_: &modtool::Confirmation| false;
    let cx = modtool::BuilderCx {
        profile_dir: Some(profile.to_path_buf()),
        game_input: None,
        version_dir: None,
        cache_dir: cache.to_path_buf(),
        output: modtool::OutputMode::Text,
        play: &play,
        confirm: &confirm,
    };
    let env =
        modtool::service::Env { cx: &cx, net: modtool::net::system(&cx), id: 0, events: &|_| {}, cancelled: &|| false };
    match modtool::service::ensure_on_mods(&env) {
        Ok(fetched) => {
            for id in fetched {
                log(format!("mods: {id}: not in the cache whole: fetched again from its source by its hash"));
            }
            Ok(())
        }
        Err(u) => Err(Error::player("mod_unavailable", unavailable_text(&u))),
    }
}

/// What the player reads when a mod the profile has on cannot be had.
pub fn unavailable_text(u: &modtool::service::Unavailable) -> String {
    let from = u.source.as_deref().map_or_else(|| "no source you added offers it".to_owned(), |s| format!("from {s}"));
    format!(
        "The mod {} {} is on in this profile, but its files are not on this PC and could not be fetched again ({from}: \
         {}). Connect to the internet and build again, or turn the mod off (the Mods tab, or \
         `Longshot.exe mod remove {}`).",
        u.id, u.version, u.why.text, u.id
    )
}

impl GameFiles for ReadStage {
    fn check(&self, game: &GameSource) -> Result<Check> {
        let (ok, build, text) = match game {
            GameSource::Nup(p) => checks::check(Some(p), None)?,
            GameSource::Folder { exefs, .. } => checks::check(None, Some(exefs))?,
        };
        Ok(Check { ok, build, text })
    }

    fn disk(&self, folder: &Path) -> Disk {
        Disk { free: disk::free_bytes(folder), spinning: disk::spinning(folder) }
    }

    fn check_writable(&self, out: &Path) -> Result<()> {
        checks::check_writable(out)
    }

    fn read_exefs(&self, game: &GameSource, exefs: &Path, staging: &Path, r: &Reporter) -> Result<GameRead> {
        read_exefs_of(game, exefs, staging, r, &[checks::SUPPORTED_BUILD])
    }

    fn patches(&self, exefs: &Path, profile: Option<&Path>, tables: &Path, r: &Reporter) -> Result<Patches> {
        let main = nso::Nso::load(&exefs.join("main"))?;
        // (the one mod format: a mod left in the emulators' layout in the profile's mods/ is said, never read)
        if let Some(mods) = profile.map(crate::play::mods) {
            let old = mod_layout::needing_import(&mods);
            if !old.is_empty() {
                r.warn("mod_needs_import", mod_layout::import_text(&mods, &old));
            }
        }
        let mods = manifest_mods(profile, &mut |l| r.log(l))?;
        let mut files = patches::collect(&main, &mods, &mut |l| r.log(l))?;
        if !files.is_empty() {
            crate::clashes::refuse(&main, &sites::Tables::new(tables), &mut files)?;
        }
        // (the mods, on or off, behind switches the game sets at its start: a switch flipped needs no build; the
        // others as before)
        let with_modules = game_files::modules::mods_with_modules(&mods);
        let switched = game_files::switches::plan(&main, &mut files, &with_modules);
        if switched > 0 {
            let code: BTreeSet<&str> = files
                .iter()
                .filter(|f| f.switch.is_some() && f.kind == patches::Kind::Code)
                .map(|f| f.mod_name.as_str())
                .collect();
            r.log(format!(
                "exefs: {switched} mod(s) built in behind a switch, {} of them with code (the game sets them at its \
                 start)",
                code.len()
            ));
        }
        let applied = files.iter().filter(|f| f.takes()).count();
        let list = if files.is_empty() { String::new() } else { patches::list_text(&files) };
        let switches = game_files::switches::table_text(&main, &files).unwrap_or_default();
        // (the mods' code modules, placed after the game's last module)
        let modules = game_files::modules::collect(&mods, &mut |l| r.log(l));
        Ok(Patches { files: patches::to_json(&files), list, applied, switches, modules })
    }

    fn image(&self, exefs: &Path, p: &Patches, hle: &BTreeSet<String>, image: &Path, r: &Reporter) -> Result<()> {
        let files = if p.files.is_empty() { Vec::new() } else { patches::from_json(&p.files)? };
        let opts = image::build::Options { hle: hle.clone(), ..Default::default() };
        let mut modules = nso::load_exefs(exefs)?;
        modules.extend(game_files::modules::load(&p.modules)?);
        let built = image::build::Image::build(modules, &files, &opts)?;
        built.write(image)?;
        r.log(format!(
            "image: {} modules, {} MB, {} hooks, {} unresolved imports",
            built.modules.len(),
            built.mem.len() >> 20,
            built.hooks.len(),
            built.unresolved.len()
        ));
        Ok(())
    }

    fn romfs(&self, game: &GameSource, out: &Path, staging: &Path, r: &Reporter) -> Result<RomfsPlaced> {
        let own = [romfs::INDEX_FILE, romfs::INDEX_NOTE, checks::DAMAGED_NOTE];
        match game {
            GameSource::Nup(p) => {
                let n = Nup::open(p)?;
                let t = n.pick_title(None)?;
                std::fs::create_dir_all(staging).at(staging)?;
                // (the game folder's own index, of this .nup, taken as the staged one's start: a work folder made
                // anew, or the first build that stages it, indexes nothing again)
                if !staging.join(romfs::INDEX_FILE).is_file()
                    && build_core::game_layout::data(out).join(romfs::INDEX_FILE).is_file()
                {
                    let _ = romfs::reuse(&build_core::game_layout::data(out), staging, &n);
                }
                let (done, kept) = romfs::index_or_keep(&n, t, staging, &mut |_| {})?;
                if kept {
                    r.log("romfs: the index is of this .nup, made by these rules: kept");
                }
                let index = romfs::Index::open(&staging.join(romfs::INDEX_FILE))?;
                checks::check_game_romfs(&checks::Romfs::Index(&index), &format!("Your .nup file {}", p.display()))?;
                let note = staging.join(checks::DAMAGED_NOTE);
                if done.stand_ins.is_empty() {
                    fsx::remove_file(&note)?;
                } else {
                    fsx::write_atomic(&note, checks::damaged_note(&done.stand_ins).as_bytes())?;
                    checks::unresolved(&done.stand_ins)?;
                }
                // (the game reads a romfs folder beside it before the index (host/hos_main.c): a stale dump's folder
                // would win over the .nup. One the builder made goes at the swap; a player's own stays, said)
                let romfs_dir = if !out.join("romfs").is_dir() {
                    RomfsDir::None
                } else if crate::folder::romfs_made_here(out) {
                    RomfsDir::Remove
                } else {
                    RomfsDir::Theirs
                };
                Ok(RomfsPlaced {
                    files: done.entries,
                    bytes: done.bytes,
                    stood_in: done.stand_ins.iter().map(|s| s.damaged.clone()).collect(),
                    romfs_dir,
                    // (an old damaged list the new build has none of)
                    remove: if done.stand_ins.is_empty() { vec![checks::DAMAGED_NOTE.into()] } else { vec![] },
                })
            }
            GameSource::Folder { romfs: from, .. } => {
                checks::check_romfs_folder(from)?;
                checks::refuse_dump_links(from)?;
                // (a folder's romfs: no index read over it, staged or in the game folder, where it goes at the swap)
                for f in own {
                    fsx::remove_file(&staging.join(f))?;
                }
                // (a romfs folder already in the game folder that the builder did not make is the player's own: the
                // links would write over its files, and the note would then take the whole folder for the builder's)
                let dir = out.join("romfs");
                let there = dir.symlink_metadata().is_ok();
                let empty = std::fs::read_dir(&dir).is_ok_and(|mut e| e.next().is_none()) && !dir.is_symlink();
                if there && !empty && !crate::folder::romfs_made_here(out) {
                    return Err(Error::player(
                        "romfs_folder_theirs",
                        format!(
                            "The game folder already has a romfs folder, {}, that the builder did not make: it is \
                             yours, and a build from your dump would write over it. Move it out of the game folder, \
                             or choose another game folder, then build again.",
                            dir.display()
                        ),
                    ));
                }
                // (hard links, no copy: where a symlink is refused, another drive, it is a copy of 26 GB. Linked now,
                // before the swap, as no 26 GB is staged: the player's own files, which the old build reads the same)
                // (noted before the first symlink when the builder makes it from nothing: a build stopped half way
                // leaves a folder still known for the builder's)
                let made = !there || empty;
                if made {
                    std::fs::create_dir_all(out).at(out)?;
                    crate::folder::note_romfs_made(out);
                }
                let how = fsx::hardlink_tree(from, &dir)?;
                if how == fsx::Placed::Copied {
                    r.warn(
                        "romfs_copied",
                        "The romfs was copied into the game folder (it is on another drive): 26 GB.",
                    );
                }
                let files = fsx::files_under(from)?.len();
                Ok(RomfsPlaced { files, remove: own.iter().map(|f| f.to_string()).collect(), ..RomfsPlaced::default() })
            }
        }
    }
}

/// The game's name and icon as the read stage kept them: staged in `staging`, else (a dump's build, which reads no
/// title, or the first build that stages it) as the game folder `out` has them.
pub fn title_of(staging: &Path, out: &Path) -> (Option<String>, Option<Vec<u8>>) {
    match title::kept(staging) {
        (None, None) => title::kept(&build_core::game_layout::data(out)),
        kept => kept,
    }
}

/// The read stage's exefs ([`GameFiles::read_exefs`]) for a game of one of `builds` (each a build id's start): the
/// builder's own asks for the supported build alone; a test's synthetic game is a build of its own
/// (builder/crates/synthetic-game). The game's name and icon are kept in `staging` (the finish's folder: the game
/// folder gets them at the swap).
pub fn read_exefs_of(
    game: &GameSource,
    exefs: &Path,
    staging: &Path,
    r: &Reporter,
    builds: &[&str],
) -> Result<GameRead> {
    // (made again from nothing: a module an earlier build or another dump left would be loaded with these)
    fsx::remove_tree(exefs)?;
    let mut read = GameRead::default();
    match game {
        GameSource::Nup(p) => {
            let n = Nup::open(p)?;
            let t = n.pick_title(None)?;
            // (beside its place, then renamed: a read stopped half way leaves no exefs that looks whole)
            let part = exefs.with_extension("part");
            fsx::remove_tree(&part)?;
            nup::extract(&n, t, &part, Some(Part::Exefs), &mut |_| {})?;
            std::fs::rename(part.join(Part::Exefs.name()), exefs).at(exefs)?;
            fsx::remove_tree(&part)?;
            // (the game's own name and icon: nothing here stops a build)
            match title::from_nup(&n) {
                Ok(Some((name, icon))) => {
                    title::keep(staging, &name, icon.as_deref())?;
                    read.title = Some(name);
                }
                Ok(None) => {}
                Err(e) => r.log(format!("the game's name and icon could not be read from the .nup ({e})")),
            }
        }
        GameSource::Folder { exefs: from, .. } => {
            checks::refuse_dump_links(from)?;
            fsx::copy_tree(from, exefs)?; // (unpacked in the copy: the player's dump stays as it is)
            for rel in fsx::files_under(exefs)? {
                nso::unpack_in_place(&exefs.join(rel))?;
            }
        }
    }
    checks::check_modules(exefs)?;
    checks::check_build_in(exefs, builds)?;
    read.build_id = checks::main_build_id(exefs)?;
    let (name, icon) = title::kept(staging);
    r.log(format!(
        "the game: build {}, named {}, {}",
        &read.build_id[..read.build_id.len().min(8)],
        name.as_deref().unwrap_or("Claysong"),
        if icon.is_some() { "with its icon" } else { "no icon" }
    ));
    Ok(read)
}

#[cfg(test)]
mod tests {
    use super::*;
    use build_core::report::Format;

    /// A stand-in dump's romfs: the names the check looks for, nothing of the game's.
    fn stand_in_dump(romfs: &Path) {
        std::fs::create_dir_all(romfs.join("Pack")).unwrap();
        std::fs::create_dir_all(romfs.join("System/Resource")).unwrap();
        std::fs::create_dir_all(romfs.join("System/HeapSize")).unwrap();
        std::fs::write(romfs.join("Pack/ZsDic.pack.zs"), b"stand-in").unwrap();
        std::fs::write(romfs.join("System/HeapSize/Default.Nin_Ounce_NVN2.HeapDef.byml.zs"), b"stand-in").unwrap();
    }

    #[test]
    fn a_dump_s_build_takes_no_romfs_folder_of_the_player_s() {
        let d = crate::scratch("romfs-theirs");
        let (dump, out, staging) = (d.join("dump/romfs"), d.join("out"), d.join("staging"));
        stand_in_dump(&dump);
        let game = GameSource::Folder { romfs: dump.clone(), exefs: d.join("dump/exefs") };
        let r = Reporter::to(Format::Json, Box::new(std::io::sink()));
        // (the player's own romfs folder, a mod's files in it: refused, and every file of it as it was)
        std::fs::create_dir_all(out.join("romfs/Pack")).unwrap();
        std::fs::write(out.join("romfs/Pack/ZsDic.pack.zs"), b"theirs").unwrap();
        let e = ReadStage.romfs(&game, &out, &staging, &r).unwrap_err();
        assert!(matches!(e, Error::Player { code: "romfs_folder_theirs", .. }), "{e}");
        assert_eq!(std::fs::read(out.join("romfs/Pack/ZsDic.pack.zs")).unwrap(), b"theirs");
        assert!(!crate::folder::romfs_made_here(&out), "not taken for the builder's");
        // (none there: made, and noted the builder's; a build after links it again)
        fsx::remove_tree(&out.join("romfs")).unwrap();
        ReadStage.romfs(&game, &out, &staging, &r).unwrap();
        assert!(crate::folder::romfs_made_here(&out));
        assert!(fsx::same_file(&out.join("romfs/Pack/ZsDic.pack.zs"), &dump.join("Pack/ZsDic.pack.zs")));
        ReadStage.romfs(&game, &out, &staging, &r).unwrap();
        // (an empty one, as a stopped build or the player's mkdir leaves it: nothing to lose, made the builder's)
        fsx::remove_tree(&out.join("romfs")).unwrap();
        std::fs::remove_file(out.join(crate::folder::RECORD_FILE)).unwrap(); // (its note: the record's files)
        std::fs::create_dir_all(out.join("romfs")).unwrap();
        ReadStage.romfs(&game, &out, &staging, &r).unwrap();
        assert!(crate::folder::romfs_made_here(&out));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_profiles_accepted_manifest_mods_are_its_exefs_mods_in_its_order() {
        let d = crate::scratch("manifest-mods");
        let put = |rel: &str, bytes: &[u8]| {
            let p = d.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        };
        for m in ["one", "two"] {
            put(&format!("mods/{m}/mod.toml"), format!("id = \"x/{m}\"\npermissions = [\"exefs\"]\n").as_bytes());
            put(&format!("mods/{m}/exefs/E0.ips"), b"PATCHEOF");
        }
        put("mods/old/exefs/E0.ips", b"PATCHEOF");
        put("profile.json", br#"{"v":1,"mods":[{"id":"x/two","on":true},{"id":"x/one","on":false}]}"#);
        let hash = |_: &str| game_files::code_mods::code_hash(&[("exefs/E0.ips".to_owned(), b"PATCHEOF".to_vec())]);
        let from = |m: &str| {
            ::code_mods::from_content(&::code_mods::InTree { tree: &::code_mods::Fs, dir: &d.join("mods").join(m) })
        };
        put(
            "trust.json",
            format!(
                r#"{{"mods":[{{"id":"x/one","from":"{}","accepted":"{}"}},{{"id":"x/two","from":"{}","accepted":"{}"}}]}}"#,
                from("one"),
                hash("one"),
                from("two"),
                hash("two")
            )
            .as_bytes(),
        );
        let got: Vec<(String, bool)> = manifest_mods(Some(&d), &mut |_| {})
            .unwrap()
            .into_iter()
            .map(|(n, p, on)| {
                assert!(p.starts_with(d.join("mods")));
                (n, on)
            })
            .collect();
        assert_eq!(got, [("x/two".to_string(), true), ("x/one".to_string(), false)], "the list's order and switches");
        assert!(manifest_mods(None, &mut |_| {}).unwrap().is_empty(), "no profile: none");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
