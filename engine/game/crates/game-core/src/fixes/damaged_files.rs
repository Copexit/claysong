//! The textures an incomplete dump damages, read as a whole texture of their kind.
//!
//! The 23.3 GB dumps (a complete one is about 23.8 GB) hold three .zs textures whose start is zeros, not a zstd frame.
//! The game fails each model that uses one and asks for it again: the Great Fairy Fountain's floor is in the Overworld
//! Field preload, which then never finishes, and its 10.8 MiB model is decoded about 15 times a second while Hero is in
//! ForestFolk or the Market (~1.3 cores on the Steam Deck). The builder's RomFS index points each at its stand-in
//! (builder/crates/game-files/src/romfs.rs, the same choice); a romfs folder (a developer's unpacked dump) keeps them.
//! So the host's file open asks [`stand_in`], and reads the same stand-in in their place, from the folder too, and
//! nothing is written to the player's files.

use std::io::Read;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::layout::fixes::damaged::{PINNED_TEX, STAND_INS};

/// Whether a file's first bytes start zstd data (`starts_as_zstd`): a frame (28 b5 2f fd) or a skippable frame
/// (5? 2a 4d 18), as builder/crates/game-files' `zstd::starts_as_zstd`.
#[must_use]
pub fn starts_as_zstd(head: &[u8]) -> bool {
    matches!(head, [0x28, 0xb5, 0x2f, 0xfd, ..]) || matches!(head, [b0, 0x2a, 0x4d, 0x18, ..] if b0 & 0xf0 == 0x50)
}

/// The first four bytes of a host file, from the game's RomFS when the path is the RomFS's (the host's index), else
/// from the folder; `None` when it cannot be read.
fn head(path: &str) -> Option<Vec<u8>> {
    if let Some(rel) = host_sys::files::romfs_rel(path) {
        return host_sys::romfs::head(&rel, 4);
    }
    let mut out = Vec::with_capacity(4);
    std::fs::File::open(path).ok()?.take(4).read_to_end(&mut out).ok()?;
    Some(out)
}

/// `Some(true)` when the file starts as zstd data, `Some(false)` when it does not, `None` when it could not be read
/// (left to the open that follows).
fn zstd_at(path: &str) -> Option<bool> {
    head(path).map(|h| h.len() == 4 && starts_as_zstd(&h))
}

/// The C's buffer for the stand-in's guest path: a longer one is not looked for.
const GUEST_MAX: usize = 1024;

/// OpenFile's host path for a game file (`hos_stand_in_damaged`): `guest` the game's path (`content:/Tex/...`), `path`
/// the host path the host resolved it to, `max_len` the most bytes the host takes back (its buffer less the NUL). One
/// of the damaged textures, when it is damaged and its stand-in is whole, becomes the stand-in's host path: `Some`.
/// A file that is whole (a complete dump, or a romfs the builder fixed) costs a name compare and, for these three
/// names only, a read of its first four bytes. Each damaged texture is said once in the log, as a warning.
#[must_use]
pub fn stand_in(guest: &str, path: &str, max_len: usize) -> Option<String> {
    static SAID: [AtomicU32; STAND_INS.len()] = [const { AtomicU32::new(0) }; STAND_INS.len()];
    let at = guest.find(":/")? + 2;
    let rel_at = at + guest[at..].bytes().take_while(|&b| b == b'/').count();
    let rel = &guest[rel_at..];
    if !rel.starts_with("Tex/") {
        return None;
    }
    let i = STAND_INS.iter().position(|(damaged, _)| crate::pins::same(damaged, &PINNED_TEX, rel))?;
    if zstd_at(path) != Some(false) {
        return None;
    }
    let stand_in = crate::pins::real(STAND_INS[i].1, &PINNED_TEX, crate::pins::tex_of_hash);
    let shown = &stand_in["Tex/".len()..];
    let alt_guest = format!("{}{stand_in}", &guest[..rel_at]);
    let alt = (alt_guest.len() < GUEST_MAX)
        .then(|| host_sys::files::resolve_read(&alt_guest))
        .flatten()
        .filter(|alt| alt.len() <= max_len && zstd_at(alt) == Some(true));
    let first = SAID[i].fetch_add(1, Ordering::Relaxed) == 0;
    match alt {
        None => {
            if first {
                host_sys::log::warn(&format!(
                    "fs: {guest} is damaged in this copy of the game (zeros where its data starts) and its stand-in \
                     {shown} is missing or damaged too: the game goes without it and asks for it again and again. Your \
                     dump is incomplete (about 23.3 GB instead of 23.8 GB): dump the game again"
                ));
            }
            None
        }
        Some(alt) => {
            if first {
                host_sys::log::warn(&format!(
                    "fs: {guest} is damaged in this copy of the game (zeros where its data starts): {shown}, a similar \
                     texture, is read in its place. Your dump is incomplete (about 23.3 GB instead of 23.8 GB): dump \
                     the game again for the original"
                ));
            }
            Some(alt)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zstd_data_starts_with_a_frame_or_a_skippable_frame() {
        assert!(starts_as_zstd(&[0x28, 0xb5, 0x2f, 0xfd]));
        assert!(starts_as_zstd(&[0x5a, 0x2a, 0x4d, 0x18]));
        assert!(!starts_as_zstd(&[0x4a, 0x2a, 0x4d, 0x18]));
        assert!(!starts_as_zstd(&[0, 0, 0, 0]), "a damaged texture's zeros");
        assert!(!starts_as_zstd(&[0x28, 0xb5]));
    }

    #[test]
    fn another_file_is_left_as_it_is() {
        assert_eq!(stand_in("content:/Model/Hero.bfres.zs", "/x", 1023), None);
        assert_eq!(stand_in("content:/Tex/Other.bntx.zs", "/x", 1023), None);
        assert_eq!(stand_in("no colon", "/x", 1023), None);
    }
}
