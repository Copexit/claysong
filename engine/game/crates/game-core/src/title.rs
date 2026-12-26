//! The title screen's skip on the game's side: whether the title's graph has started, and the pick of a save the save
//! list's card makes (SaveCard_Pick), made for a slot. With the title graph changed (`content::ainb::title`), the game
//! then loads that save its own way. `api::title_skip` drives both, once a frame on the main thread.
//!
//! The pick: once the caption manager has loaded its six records, the one of the slot, usable and with its screenshot,
//! is the save; its slot is written into the game data's `CaptionData.SelectedSavePathIndex` through the blackboard,
//! as the card does. The records' order need not be the slots'.

use crate::call::{self, Caller};
use crate::flags::{self, GameData};
use crate::layout::title as layout;
use crate::mem;

/// What a pick came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    /// Not yet: the title has not started, or the save list's records are not loaded. Asked again.
    NotYet,
    /// Picked: the game loads the slot's save.
    Picked,
    /// It cannot be made (the reason, for the log).
    Cannot(&'static str),
}

/// Whether this is the game build the pick's addresses are of (`layout::title::BUILD`): on another, nothing of the
/// skip's is made.
#[must_use]
pub fn this_build() -> bool {
    host_sys::info::build_id() == layout::BUILD
}

/// Whether the title's graph has started (its first node set `UI_Debug_IsOpenedTitle`).
#[must_use]
pub fn opened() -> bool {
    GameData::current().and_then(|g| g.bool(flags::hash(layout::TITLE_OPENED.as_bytes()))) == Some(true)
}

/// The save list's pick of `slot`, on `c`'s guest thread with a frame below its stack.
pub fn pick(c: &mut impl Caller, slot: u32) -> Pick {
    if !this_build() {
        return Pick::Cannot("this is not the game build the save list's addresses are of");
    }
    if !opened() {
        return Pick::NotYet;
    }
    if !(layout::RECORD.exists() && layout::FIND_STRUCT.exists() && layout::SET_INT.exists()) {
        return Pick::Cannot("this game build has not the save list's functions");
    }
    let (Some(captions), Some(blackboard)) =
        (mem::read_ptr(layout::CAPTIONS_HOLDER, 0), mem::read_ptr(layout::BLACKBOARD_HOLDER, 0))
    else {
        return Pick::NotYet;
    };
    if captions == 0 || blackboard == 0 {
        return Pick::NotYet;
    }
    let Some(sp) = c.stack_pointer().and_then(|s| s.checked_sub(layout::FRAME)).map(|s| s & !0xf) else {
        return Pick::NotYet;
    };
    let out = sp + layout::FRAME_RECORD;
    let mut loaded = false;
    for i in 0..layout::RECORDS {
        if !mem::write::<u64>(out, 0, 0) {
            return Pick::NotYet;
        }
        match call::title::record(c, sp, captions, out, i) {
            Ok(true) => loaded = true,
            Ok(false) => break,
            Err(_) => return Pick::Cannot("the save list's records could not be read"),
        }
        let Some(rec) = mem::read_ptr(out, 0).filter(|&r| r != 0) else { continue };
        let usable = layout::RECORD_SLOT.read(rec) == Some(slot)
            && layout::RECORD_STATE.read(rec).is_some_and(|s| s & layout::RECORD_USABLE != 0)
            && layout::RECORD_SHOT.read(rec).is_some_and(|s| s != u64::MAX);
        if !usable {
            continue;
        }
        // (the struct's handle: 16 bytes cleared at the frame's base)
        if !mem::write_bytes(sp, 0, &[0u8; 16]) {
            return Pick::NotYet;
        }
        return match call::title::find_struct(c, sp, blackboard, sp, layout::CAPTION_DATA) {
            Ok(true) => match call::title::set_int(c, sp, blackboard, slot, sp, layout::SELECTED_SAVE) {
                Ok(()) => Pick::Picked,
                Err(_) => Pick::Cannot("the game data's int could not be set"),
            },
            Ok(false) => Pick::Cannot("the game data has no CaptionData"),
            Err(_) => Pick::Cannot("the game data's struct lookup could not be called"),
        };
    }
    if loaded { Pick::Cannot("the save list has no usable record of the slot") } else { Pick::NotYet }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flags::FlagKind;
    use crate::locations::{Location, fake as locations};
    use host_sys::call::CallResult;
    use host_sys::fake;

    const MGR: u64 = 0x8000_0000;
    const HOLDER: u64 = 0x8100_0000;
    const STACK: u64 = 0x8200_0000;
    const REC: u64 = 0x8300_0000;
    const CAPTIONS: u64 = 0x8400_0000;
    const BLACKBOARD: u64 = 0x8500_0000;

    /// The game as the pick sees it: the title's flag (`opened`), the caption manager's records (slot 4 at index 1,
    /// usable, with its screenshot) and the blackboard; the int set noted in `set`.
    fn game(opened: bool) -> std::rc::Rc<std::cell::Cell<Option<(u64, u64)>>> {
        fake::reset();
        fake::set_build("test", layout::BUILD);
        locations::reset();
        for (at, len) in [(MGR, 0x10_0000), (HOLDER, 0x1000), (STACK, 0x1_0000), (REC, 0x1000)] {
            fake::map(at, len);
        }
        fake::map(layout::CAPTIONS_HOLDER & !0xfff, 0x2000);
        fake::map(layout::BLACKBOARD_HOLDER & !0xfff, 0x2000);
        // (GameDataMgr's bool container: one flag, UI_Debug_IsOpenedTitle)
        locations::set(Location::flags_manager, HOLDER);
        fake::write_u64(HOLDER, HOLDER + 0x100);
        fake::write_u64(HOLDER + 0x100, MGR);
        let c = FlagKind::Bool.container();
        let (entries, table) = (MGR + 0x1_0000, MGR + 0x2_0000);
        fake::write_u32(MGR + c.at + 8, 1);
        fake::write_u64(MGR + c.at + 16, entries);
        fake::write_u64(MGR + c.at + 24, table);
        fake::write_u32(MGR + c.at + 36, 4);
        let h = crate::flags::hash(layout::TITLE_OPENED.as_bytes());
        fake::write_u32(table + u64::from(h % 4) * 8, h);
        fake::write(entries + c.value, &[u8::from(opened)]);
        fake::write_u64(layout::CAPTIONS_HOLDER, CAPTIONS);
        fake::write_u64(layout::BLACKBOARD_HOLDER, BLACKBOARD);
        // (two records: index 0 another slot, index 1 slot 4)
        for (i, slot) in [(0u64, 2u32), (1, 4)] {
            let r = REC + i * 0x400;
            fake::write_u32(r + 4, slot);
            fake::write(r + 640, &[2]);
            fake::write_u64(r + 240, 0x1234);
        }
        fake::add_function(layout::RECORD.0, |a| {
            if a[0] != CAPTIONS || a[2] > 1 {
                return CallResult::default();
            }
            fake::write_u64(a[1], REC + a[2] * 0x400);
            CallResult { x0: 1, ..CallResult::default() }
        });
        fake::add_function(layout::FIND_STRUCT.0, |a| CallResult {
            x0: u64::from(a[0] == BLACKBOARD && a[2] == u64::from(layout::CAPTION_DATA)),
            ..CallResult::default()
        });
        let set = std::rc::Rc::new(std::cell::Cell::new(None));
        let noted = std::rc::Rc::clone(&set);
        fake::add_function(layout::SET_INT.0, move |a| {
            if a[0] == BLACKBOARD && a[3] == u64::from(layout::SELECTED_SAVE) {
                noted.set(Some((a[1], a[3])));
            }
            CallResult::default()
        });
        set
    }

    fn pick_on(slot: u32) -> Pick {
        let mut raw = guest::Ctx::zeroed();
        raw.x[31] = STACK + 0x8000;
        pick(&mut guest::GuestCtx::new(&mut raw), slot)
    }

    #[test]
    fn the_slots_record_is_picked_through_the_blackboard() {
        let set = game(true);
        assert!(opened());
        assert_eq!(pick_on(4), Pick::Picked);
        assert_eq!(set.get(), Some((4, u64::from(layout::SELECTED_SAVE))), "SelectedSavePathIndex = 4");
    }

    #[test]
    fn nothing_before_the_title_and_a_slot_with_no_record_cannot_be() {
        let set = game(false);
        assert_eq!(pick_on(4), Pick::NotYet, "the title has not started");
        let set2 = game(true);
        assert!(matches!(pick_on(3), Pick::Cannot(_)), "no record of slot 3");
        assert_eq!((set.get(), set2.get()), (None, None));
    }

    #[test]
    fn another_build_is_never_picked() {
        let set = game(true);
        fake::set_build("test", "0000000000000000000000000000000000000000");
        assert!(!this_build());
        assert!(matches!(pick_on(4), Pick::Cannot(_)));
        assert_eq!(set.get(), None, "nothing set");
    }
}
