//! The mods' own hook sites in the lift (the unsafe tier: `sites::modsites`): the taken mods' tables placed after the
//! game's own sites, each mod whole or not at all, into the same placement (so the same edits write them), their
//! tables in the lift's key, and what became of each in gen/'s `mod_sites.txt`, which the build puts in the game
//! folder for the game to read.
//!
//! With no mod's sites given nothing here changes the lift: no key part, no file (one a lift with them left is taken
//! out).

use build_core::key::Key;
use build_core::{Result, fsx};
use cfg::plan::Plan;
use sites::modsites::{self, Around, ModTable};
use std::collections::BTreeSet;
use std::path::Path;

/// The taken mods' ids, hashes and tables, in order, into the lift's key (none: nothing).
pub fn key(k: &mut Key, mods: &[ModTable]) {
    if mods.is_empty() {
        return;
    }
    let mut text = String::from("mod-sites-1\n");
    for m in mods {
        for part in [&m.id, &m.hash, &m.text] {
            text.push_str(&format!("{}:{part}\n", part.len()));
        }
    }
    k.text("mod_sites", &text);
}

/// What placing the mods' sites added: the placement with them after the game's own, the list's text, a line a mod.
pub struct Placed {
    /// The placement the edits are planned from.
    pub placement: Option<sites::Placement>,
    /// gen/'s `mod_sites.txt` (none: no mod's sites were given).
    pub list: Option<String>,
    /// A line for each mod: placed, or why not.
    pub log: Vec<String>,
}

/// The mods' sites placed after `placement`'s (the game's own, `sites` their table), avoiding the functions the host
/// wraps. With no mods, `placement` as it is.
pub fn place(
    mods: &[ModTable],
    image: &image::Image,
    plan: &Plan,
    sites: &[sites::Site],
    placement: Option<sites::Placement>,
) -> Placed {
    if mods.is_empty() {
        return Placed { placement, list: None, log: Vec::new() };
    }
    // (the functions the game's wrap sites run under a host wrapper)
    let wrapped: BTreeSet<u64> =
        placement.iter().flat_map(|p| &p.sites).filter(|p| p.point == sites::Point::Wrap).map(|p| p.entry).collect();
    let around = Around { placed: placement.as_ref().map(|p| p.sites.as_slice()), sites, wrapped: &wrapped };
    let got = modsites::place_mods(mods, image, plan, &around);
    let list = got.list();
    let mut placement = placement.unwrap_or_default();
    placement.log.extend(got.log.iter().cloned());
    placement.sites.extend(got.sites);
    Placed { placement: Some(placement), list: Some(list), log: got.log }
}

/// gen/'s `mod_sites.txt` written, or taken out when the lift was given no mod's sites.
pub fn write(gen_dir: &Path, list: Option<&str>) -> Result<()> {
    let path = gen_dir.join(modsites::LIST_NAME);
    match list {
        Some(text) => fsx::write_if_changed(&path, text.as_bytes()).map(|_| ()),
        None => fsx::remove_file(&path),
    }
}
