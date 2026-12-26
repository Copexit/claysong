//! The Mods tab's list of cheats and its switches, for the Mods tab system mod through `claysong/mods-host`'s cheats
//! (`longshot-game::mods_host`).
//!
//! The menu runs on the renderer's thread; the cheats are the mod's, on the main thread. So the mod publishes the list
//! whole ([`publish`]) after each change, the menu reads a copy ([`rows`], [`row`]), and a switch the player flips is
//! asked for ([`ask`]) and made by the mod at its next frame ([`take_asked`]), which publishes the list again.

use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::cheats::{CheatKind, Cheats};

/// One cheat as the Mods tab lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// Its name.
    pub name: String,
    /// The folder name of its mod.
    pub mod_folder: String,
    /// Why it is not supported, or empty.
    pub note: String,
    /// Its kind's number (0 heading, 1 data, 2 master, 3 not supported: [`CheatKind::number`]).
    pub kind: u8,
    /// It runs.
    pub on: bool,
}

/// The list as last published.
static ROWS: Mutex<Vec<Row>> = Mutex::new(Vec::new());
/// The switches asked for since the mod's last frame: a cheat by its place in the list, and on or off.
static ASKED: Mutex<Vec<(usize, bool)>> = Mutex::new(Vec::new());

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The mod's list published (the main thread).
pub fn publish(cheats: &Cheats) {
    let rows = cheats
        .cheats()
        .iter()
        .map(|c| Row {
            name: c.name().to_owned(),
            mod_folder: c.mod_folder().to_owned(),
            note: match c.kind() {
                CheatKind::Unsupported(why) => why.to_string(),
                _ => String::new(),
            },
            kind: c.kind().number(),
            on: c.is_on(),
        })
        .collect();
    *lock(&ROWS) = rows;
}

/// The list emptied (the mod stopped): no cheat is listed, and switches asked are dropped.
pub fn clear() {
    lock(&ROWS).clear();
    lock(&ASKED).clear();
}

/// The list now (any thread).
#[must_use]
pub fn rows() -> Vec<Row> {
    lock(&ROWS).clone()
}

/// The cheat at place `i` of the list, `None` past its end (any thread).
#[must_use]
pub fn row(i: usize) -> Option<Row> {
    lock(&ROWS).get(i).cloned()
}

/// The player switches the cheat at place `i` on or off (any thread): made at the mod's next frame. Only a data
/// cheat switches; anything else is left as it is then.
pub fn ask(i: usize, on: bool) {
    let mut asked = lock(&ASKED);
    // (one ask a cheat: the last one counts)
    asked.retain(|(k, _)| *k != i);
    asked.push((i, on));
}

/// The switches asked since the last take, oldest first (the mod, at its frame).
pub fn take_asked() -> Vec<(usize, bool)> {
    std::mem::take(&mut *lock(&ASKED))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_ask_for_a_cheat_counts() {
        take_asked();
        ask(1, true);
        ask(2, true);
        ask(1, false);
        assert_eq!(take_asked(), [(2, true), (1, false)]);
        assert!(take_asked().is_empty());
    }
}
