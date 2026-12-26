//! The songs the clayflute recognises, and how each was played: `claysong/game`'s `songPlayed`, and the content flags a
//! mod binds to `"clayflute.sung"`.
//!
//! **Which song.** The event flows ask the query `QueryMelodyTypeForNormal` which song the clayflute recognised, right
//! after the note-wait action ends and before they branch on it (`Dm_SY_ClayFlute`'s song switches). The query reads it
//! from the clayflute component (+0x220: 0 to 12 a song, 13 none) and answers it, -1 for none; the site
//! `clayflute.melody` is just after that answer is made (`w1`), on the game's thread ([`on_clayflute_melody`]).
//!
//! **How it was played.** A try is one run of the note-wait action (the site `clayflute.waitStart`, [`try_started`]).
//! It was played on the buttons when a note button went down in the word the game reads while the wait was for the
//! note buttons (the controller's, the keyboard's, Claysong's note controls and a mod's presses all reach the game as
//! those five: `host/nn_hid.c` hands each read's word to [`notes`]), and heard when none did and the game listened on
//! the microphone at some read of the wait (its clayflute microphone option on, the Insert menu's Microphone not Off:
//! `host/nn_audio_in.c`'s `hos_mic_listening`). The game stops its streams as it recognises the song, so whether it
//! listened is kept for the whole try. A song recognised with neither is the buttons'.
//!
//! **Once a try.** The flows ask the query again further on (the result's switches), for the same song: a try is told
//! at its first recognised song.
//!
//! **What is told.** The flags bound to `"clayflute.sung"` are set first, on the game's thread, true heard and false on
//! the buttons, so the flow reads them as soon as the query returns ([`binds`]); then the song is kept for the next
//! frame's `songPlayed` while a mod listens ([`watch`], [`take`]). With no bound flag and no listener, a song costs
//! the site's few loads.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use game_sites::SiteCx;

use crate::flags::GameData;
use crate::video::{NoteWait, note_wait};

/// The game's songs, 0 to 12, in its own order (the schema's `Song`).
pub const SONGS: u8 = 13;
/// Songs kept for the next frame's `songPlayed`, at most (more in one frame are dropped).
pub const SEEN_MAX: usize = 16;

/// A song the clayflute recognised.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Song {
    /// Which, 0 to 12 ([`SONGS`]).
    pub song: u8,
    /// Heard (the microphone): `true`; played on the note buttons: `false`.
    pub sung: bool,
}

// ---- the try (the note-wait action's runs) and how it is played: the input thread's (notes), the site's (start)
static STARTS: AtomicU32 = AtomicU32::new(0);
/// The try [`notes`] last saw begin (its [`STARTS`]), and the note buttons held at its last read.
static SEEN_START: AtomicU32 = AtomicU32::new(0);
static HELD: AtomicU64 = AtomicU64::new(0);
static BUTTONS_USED: AtomicBool = AtomicBool::new(false);
static MIC_SEEN: AtomicBool = AtomicBool::new(false);

// ---- what is told
/// The try whose song was told (the game's thread's), `None` before the first.
static TOLD_TRY: Mutex<Option<u32>> = Mutex::new(None);
static TOLD: AtomicU32 = AtomicU32::new(0);
static WATCH_ON: AtomicBool = AtomicBool::new(false);
static SEEN: Mutex<Vec<Song>> = Mutex::new(Vec::new());
static BINDS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// The note-wait action began (`clayflute.waitStart`): a new try.
pub(crate) fn try_started() {
    STARTS.fetch_add(1, Ordering::AcqRel);
}

/// One read of the controllers (`host/nn_hid.c`, `game_clayflute_notes`): the five note buttons held in the word the
/// game reads (`held`, the word's own bits), and whether the game listens on the microphone now (`mic`). A button
/// already held as the try starts (the one that took the clayflute out) is no note until it is let go and pressed again.
/// The input thread only.
pub fn notes(held: u64, mic: bool) {
    let starts = STARTS.load(Ordering::Acquire);
    if SEEN_START.swap(starts, Ordering::AcqRel) != starts {
        BUTTONS_USED.store(false, Ordering::Release);
        MIC_SEEN.store(false, Ordering::Release);
    }
    if note_wait() == NoteWait::Buttons {
        if held & !HELD.load(Ordering::Relaxed) != 0 {
            BUTTONS_USED.store(true, Ordering::Release);
        }
        if mic {
            MIC_SEEN.store(true, Ordering::Release);
        }
    }
    HELD.store(held, Ordering::Relaxed);
}

/// `clayflute.melody` (`before` the query's answer is handed on, `w1` the song, -1 none): a try's first recognised
/// song told ([`recognised`]).
pub(crate) fn on_clayflute_melody(cx: &mut SiteCx<'_, '_>) -> i32 {
    recognised(cx.guest().w(1) as i32);
    0
}

/// The query's answer (`melody`: 0 to 12 a song, anything else none): told at a try's first song, sung when no note
/// button went down in the try and the game listened on the microphone.
pub fn recognised(melody: i32) {
    let Ok(song) = u8::try_from(melody) else { return };
    if song >= SONGS {
        return;
    }
    let attempt = STARTS.load(Ordering::Acquire);
    {
        let mut told = TOLD_TRY.lock().unwrap_or_else(PoisonError::into_inner);
        if *told == Some(attempt) {
            return;
        }
        *told = Some(attempt);
    }
    let sung = !BUTTONS_USED.load(Ordering::Acquire) && MIC_SEEN.load(Ordering::Acquire);
    tell(Song { song, sung });
}

/// A song recognised, as the site tells it (the test game's `playSong` too): the bound flags set, then the song kept
/// for `songPlayed` while a mod listens.
pub fn tell(s: Song) {
    TOLD.fetch_add(1, Ordering::Relaxed);
    let binds = BINDS.lock().unwrap_or_else(PoisonError::into_inner).clone();
    if !binds.is_empty()
        && let Some(data) = GameData::current()
    {
        for h in binds {
            // (a flag the game's list lacks is the mod's to fix: its content was refused, or another build's)
            let _ = data.set_bool(h, s.sung);
        }
    }
    if WATCH_ON.load(Ordering::Acquire) {
        let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
        if seen.len() < SEEN_MAX {
            seen.push(s);
        }
    }
    host_sys::log::info(&format!(
        "clayflute: song {} recognised, {}",
        s.song,
        if s.sung { "heard (the microphone)" } else { "played on the note buttons" }
    ));
}

/// Keeps the songs for `songPlayed` (`true`), or not: off drops what was kept.
pub fn watch(on: bool) {
    WATCH_ON.store(on, Ordering::Release);
    if !on {
        SEEN.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }
}

/// Whether the songs are kept.
#[must_use]
pub fn watch_on() -> bool {
    WATCH_ON.load(Ordering::Acquire)
}

/// The songs recognised since the last take, oldest first.
#[must_use]
pub fn take() -> Vec<Song> {
    core::mem::take(&mut *SEEN.lock().unwrap_or_else(PoisonError::into_inner))
}

/// The flags set at each recognised song (every running mod's content flags bound to `"clayflute.sung"`, by the game's
/// hash of their names), in place of the last set. Any thread.
pub fn binds(hashes: &[u32]) {
    let mut b = BINDS.lock().unwrap_or_else(PoisonError::into_inner);
    b.clear();
    b.extend_from_slice(hashes);
}

/// The flags bound now (the tests', and the API's: it publishes them only when they change).
#[must_use]
pub fn bound() -> Vec<u32> {
    BINDS.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// Songs told since the start.
#[must_use]
pub fn songs_told() -> u32 {
    TOLD.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    // (one test: the state is the process's)
    #[test]
    fn a_try_is_told_once_how_it_was_played_and_kept_while_watched() {
        watch(true);
        let _ = take();
        // a try played on the buttons: a note goes down during the wait
        try_started();
        crate::video::force_note_wait_for_tests(NoteWait::Buttons);
        notes(0b1, false);
        notes(0b0, false);
        notes(0b10, false);
        recognised(3);
        recognised(3);
        assert_eq!(take(), [Song { song: 3, sung: false }], "told once, on the buttons");
        // a try heard: the microphone listened, no note went down (a button held from before is no note)
        crate::video::force_note_wait_for_tests(NoteWait::Off);
        notes(0b100, false);
        try_started();
        crate::video::force_note_wait_for_tests(NoteWait::Buttons);
        notes(0b100, true);
        notes(0b100, false);
        recognised(11);
        assert_eq!(take(), [Song { song: 11, sung: true }]);
        // a note pressed after the wait started but before its first read
        notes(0, false);
        try_started();
        notes(0b1, true);
        recognised(4);
        assert_eq!(take(), [Song { song: 4, sung: false }]);
        // none recognised, or another number: nothing
        try_started();
        recognised(-1);
        recognised(13);
        assert!(take().is_empty());
        // not watched: nothing kept
        watch(false);
        try_started();
        recognised(0);
        assert!(take().is_empty());
        let told = songs_told();
        assert!(told >= 3, "{told}");
        binds(&[1, 2, 3]);
        assert_eq!(bound(), [1, 2, 3]);
        let many: Vec<u32> = (0..65).collect();
        binds(&many[..64]);
        assert_eq!(bound(), many[..64]);
        binds(&many);
        assert_eq!(bound(), many);
        binds(&[]);
        crate::video::force_note_wait_for_tests(NoteWait::Off);
    }
}
