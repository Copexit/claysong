//! The game's save moments, told to the mods' storage ([`api::storage::StorageNotes`]): the save request from
//! game-core's save trace, and what the host's file system (`host/nn_fs.c`) saw the game do to the save slots.
//!
//! Without these the storage never heard a save: `storage.save` was never written, `storage.save.slot` stayed null,
//! and the undo journal never learnt of saves or loads.

use std::sync::{Mutex, PoisonError};

use api::storage::{Note, StorageNotes, slot_of};

/// The storage's notes, set each time the API's services are made; before that the notes are dropped (no mod's store
/// is open yet, so none would be wanted).
static NOTES: Mutex<Option<StorageNotes>> = Mutex::new(None);

/// The slots whose `progress.sav` was written and closed since the last Commit (the save's files staged).
static STAGED: Mutex<Vec<i32>> = Mutex::new(Vec::new());

/// The game opened a slot's `progress.sav` to read it (a load: the Load screen's previews read `caption.sav`).
pub const READ: i32 = 1;
/// The game closed a slot's `progress.sav` it had opened for writing: staged, its Commit to come.
pub const WRITTEN: i32 = 2;
/// The game made a slot's folder.
pub const CREATED: i32 = 3;
/// The game deleted a slot's folder.
pub const DELETED: i32 = 4;
/// The save mount's Commit published what was staged.
pub const COMMITTED: i32 = 5;

/// Sets where the notes go (when the services are made).
pub fn set(notes: StorageNotes) {
    *NOTES.lock().unwrap_or_else(PoisonError::into_inner) = Some(notes);
}

fn send(said: Vec<Note>) {
    if said.is_empty() {
        return;
    }
    if let Some(n) = NOTES.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
        for x in said {
            n.note(x);
        }
    }
}

/// The save trace's save request ([`game_core::engine::Wiring::save_request`]).
pub fn request() {
    send(vec![Note::Request]);
}

/// What a file system event becomes: the notes to send, `staged` kept between events.
fn notes_of(kind: i32, rel: &str, staged: &mut Vec<i32>) -> Vec<Note> {
    match kind {
        READ => slot_of(rel, true).map(Note::Read).into_iter().collect(),
        WRITTEN => slot_of(rel, true)
            .map(|s| {
                if !staged.contains(&s) {
                    staged.push(s);
                }
                Note::Staged(s)
            })
            .into_iter()
            .collect(),
        CREATED => slot_of(rel, false).map(Note::Created).into_iter().collect(),
        DELETED => slot_of(rel, false)
            .map(|s| {
                staged.retain(|&x| x != s);
                Note::Deleted(s)
            })
            .into_iter()
            .collect(),
        COMMITTED => staged.drain(..).map(Note::Written).collect(),
        _ => Vec::new(),
    }
}

/// game/game.h `game_save_note`: the host's file system saw the game do `kind` ([`READ`], [`WRITTEN`], [`CREATED`],
/// [`DELETED`], [`COMMITTED`]) to `rel`, a path under the save mount (`slot_03/progress.sav`; ignored for a Commit).
/// Any thread; cheap (queued, acted on at the next frame). Paths that are no slot's are ignored.
///
/// # Safety
///
/// `rel` is null or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_save_note(kind: core::ffi::c_int, rel: *const core::ffi::c_char) {
    let rel = if rel.is_null() {
        String::new()
    } else {
        // SAFETY: the caller's promise: a NUL-terminated string.
        unsafe { core::ffi::CStr::from_ptr(rel) }.to_string_lossy().into_owned()
    };
    let said = notes_of(kind, &rel, &mut STAGED.lock().unwrap_or_else(PoisonError::into_inner));
    send(said);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_is_staged_at_close_and_written_at_commit() {
        let mut st = Vec::new();
        assert_eq!(notes_of(WRITTEN, "slot_03/progress.sav", &mut st), [Note::Staged(3)]);
        assert_eq!(notes_of(WRITTEN, "slot_03/caption.sav", &mut st), [], "only the progress file");
        assert_eq!(notes_of(WRITTEN, "slot_03/progress.sav", &mut st), [Note::Staged(3)]);
        assert_eq!(notes_of(COMMITTED, "", &mut st), [Note::Written(3)], "once a slot");
        assert_eq!(notes_of(COMMITTED, "", &mut st), [], "nothing staged");
    }

    #[test]
    fn loads_new_slots_and_deletes_are_told() {
        let mut st = Vec::new();
        assert_eq!(notes_of(READ, "/slot_07/progress.sav", &mut st), [Note::Read(7)]);
        assert_eq!(notes_of(READ, "slot_07/caption.sav", &mut st), [], "a preview is no load");
        assert_eq!(notes_of(CREATED, "slot_08", &mut st), [Note::Created(8)]);
        assert_eq!(notes_of(WRITTEN, "slot_08/progress.sav", &mut st), [Note::Staged(8)]);
        assert_eq!(notes_of(DELETED, "slot_08", &mut st), [Note::Deleted(8)]);
        assert_eq!(notes_of(COMMITTED, "", &mut st), [], "a deleted slot's staged save goes with it");
        assert_eq!(notes_of(CREATED, "account.sav", &mut st), []);
    }
}
