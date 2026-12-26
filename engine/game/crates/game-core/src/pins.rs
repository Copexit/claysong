//! Game names the source keeps by hash: a name of the player's game that the source does not spell is pinned, a
//! label (a name of the source's own, never the game's) with the hash ([`crate::flags::hash`]) of the game's name.
//!
//! A name the game gives is matched by its hash ([`same`]), with no read of anything. A name the game is to be given
//! (a pouch item, a teleport's map, start and event, a texture's path) is the player's own, read once from the RomFS
//! where the game lists such names ([`real`] with a dictionary: the actor table, the event table, the maps of `Banc/`,
//! a map's own names, the `Tex/` folder) and kept. A pinned name not found stays its label (the game then does not
//! know it, as with a name it lacks).

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};

/// A pinned name: its label in the source and the hash of the game's name.
pub type Pin = (&'static str, u32);

/// The hash `label` is pinned to among `pins`, `None` when it is not pinned (it is the game's name itself).
#[must_use]
pub fn hash_of(label: &str, pins: &[Pin]) -> Option<u32> {
    pins.iter().find(|(l, _)| *l == label).map(|&(_, h)| h)
}

/// Whether `game` (a name the game gave) is the one `label` stands for: its hash for a pinned label, else the same
/// text.
#[must_use]
pub fn same(label: &str, pins: &[Pin], game: &str) -> bool {
    match hash_of(label, pins) {
        Some(h) => crate::flags::hash(game.as_bytes()) == h,
        None => label == game,
    }
}

/// The game's name for `label`: the label itself when it is not pinned or already is a name of the hash, else what
/// `find` gives for the hash, else the label.
pub fn real<'a>(label: &'a str, pins: &[Pin], find: impl Fn(u32) -> Option<String>) -> Cow<'a, str> {
    match hash_of(label, pins) {
        Some(h) if crate::flags::hash(label.as_bytes()) != h => find(h).map_or(Cow::Borrowed(label), Cow::Owned),
        _ => Cow::Borrowed(label),
    }
}

/// The first of `names` whose hash is `h`.
#[must_use]
pub fn of_hash<N: AsRef<[u8]>>(names: &[N], h: u32) -> Option<String> {
    names.iter().map(AsRef::as_ref).find(|n| crate::flags::hash(n) == h).and_then(|n| String::from_utf8(n.to_vec()).ok())
}

/// The game's name of hash `h` found by `find`, kept for the process once found (a `'static` text: the few names
/// pinned, each made once). Not found is not kept: the next ask looks again.
pub fn kept(h: u32, find: impl FnOnce() -> Option<String>) -> Option<&'static str> {
    static KEPT: OnceLock<Mutex<HashMap<u32, &'static str>>> = OnceLock::new();
    let m = KEPT.get_or_init(Mutex::default);
    if let Some(&s) = m.lock().unwrap_or_else(PoisonError::into_inner).get(&h) {
        return Some(s);
    }
    let s: &'static str = Box::leak(find()?.into_boxed_str());
    m.lock().unwrap_or_else(PoisonError::into_inner).insert(h, s);
    Some(s)
}

// ---- the dictionaries: where the player's game lists its names ----

/// A map's placements file ends so (`Banc/<folder>/<map>_Static.bcett.byml.zs`).
const MAP_TAIL: &str = "_Static.bcett.byml.zs";
/// A map's file is at most this big, decompressed.
const MAP_MAX: usize = 64 << 20;

/// The maps of the player's `Banc/` folder, each with its file: listed once (an empty listing, before the RomFS is
/// there, is not kept).
fn maps() -> Vec<(String, String)> {
    static MAPS: OnceLock<Vec<(String, String)>> = OnceLock::new();
    if let Some(m) = MAPS.get() {
        return m.clone();
    }
    let mut out = Vec::new();
    for folder in host_sys::romfs::list("Banc").unwrap_or_default().into_iter().filter(|e| e.is_dir) {
        let dir = format!("Banc/{}", folder.name);
        for f in host_sys::romfs::list(&dir).unwrap_or_default() {
            if let Some(map) = f.name.strip_suffix(MAP_TAIL).filter(|m| !m.is_empty() && !f.is_dir) {
                out.push((map.to_owned(), format!("{dir}/{}", f.name)));
            }
        }
    }
    if !out.is_empty() {
        let _ = MAPS.set(out.clone());
    }
    out
}

/// The map of the player's game whose name hashes to `h`.
#[must_use]
pub fn map_of_hash(h: u32) -> Option<String> {
    maps().into_iter().map(|(m, _)| m).find(|m| crate::flags::hash(m.as_bytes()) == h)
}

/// The name of hash `h` among the names of the map `map` (its start positions, the events its placements name: the
/// strings of its placements file).
#[must_use]
pub fn in_map(map: &str, h: u32) -> Option<String> {
    let (_, file) = maps().into_iter().find(|(m, _)| m == map)?;
    let data = host_sys::romfs::read_zs(&file, MAP_MAX)?;
    of_hash(&crate::songs::byml_strings(&data).ok()?, h)
}

/// The texture of the player's `Tex/` folder whose path (`Tex/<name>`) hashes to `h`.
#[must_use]
pub fn tex_of_hash(h: u32) -> Option<String> {
    host_sys::romfs::list("Tex")?
        .into_iter()
        .map(|e| format!("Tex/{}", e.name))
        .find(|p| crate::flags::hash(p.as_bytes()) == h)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pins() -> [Pin; 1] {
        [("Item_Mallet", crate::flags::hash(b"Item_Hammer"))]
    }

    #[test]
    fn a_pinned_label_matches_the_name_of_its_hash_only() {
        let pins = pins();
        assert!(same("Item_Mallet", &pins, "Item_Hammer"));
        assert!(!same("Item_Mallet", &pins, "Item_Mallet"), "the label is not the game's name");
        assert!(same("Item_Bomb", &pins, "Item_Bomb"), "a name not pinned is itself");
        assert!(!same("Item_Bomb", &pins, "Item_Bombchu"));
        assert_eq!(hash_of("Item_Bomb", &pins), None);
    }

    #[test]
    fn the_real_name_is_found_by_the_hash() {
        let pins = pins();
        let h = crate::flags::hash(b"Item_Hammer");
        let table = |x: u32| (x == h).then(|| "Item_Hammer".to_owned());
        assert_eq!(real("Item_Mallet", &pins, table), "Item_Hammer");
        assert_eq!(real("Item_Mallet", &pins, |_| None), "Item_Mallet", "not found: the label");
        assert_eq!(real("Item_Bomb", &pins, |_| panic!("no read for a name not pinned")), "Item_Bomb");
        assert_eq!(of_hash(&["Item_Bomb", "Item_Hammer"], h).as_deref(), Some("Item_Hammer"));
    }

    #[test]
    fn a_found_name_is_kept_and_a_miss_is_asked_again() {
        let h = 0x1234_5678;
        assert_eq!(kept(h, || None), None);
        assert_eq!(kept(h, || Some("Made_Up".to_owned())), Some("Made_Up"));
        assert_eq!(kept(h, || panic!("kept: not looked for again")), Some("Made_Up"));
    }

    #[test]
    fn maps_and_textures_are_found_in_the_romfs_listing() {
        host_sys::fake::reset();
        host_sys::fake::put_romfs("Banc/Vale/Vale_Child_Static.bcett.byml.zs", b"x");
        host_sys::fake::put_romfs("Banc/Vale/Vale_Child_Dynamic.bcett.byml.zs", b"x");
        host_sys::fake::put_romfs("Tex/Stone_A.bntx.zs", b"x");
        assert_eq!(map_of_hash(crate::flags::hash(b"Vale_Child")).as_deref(), Some("Vale_Child"));
        assert_eq!(map_of_hash(crate::flags::hash(b"Vale_Child_Dynamic")), None);
        assert_eq!(tex_of_hash(crate::flags::hash(b"Tex/Stone_A.bntx.zs")).as_deref(), Some("Tex/Stone_A.bntx.zs"));
        assert_eq!(tex_of_hash(crate::flags::hash(b"Tex/Other.bntx.zs")), None);
    }
}
