//! The layout the title screen's skip reads (`crate::title`): the save list's caption records and the game data's
//! CaptionData, and the functions of the game's it calls (all of build e0f3ccfa, as #1577 and #2464 read them).

use guest::GameFn;

use crate::mem::Field;

/// The game build these addresses are of (the skip refuses any other).
pub const BUILD: &str = "e0f3ccfaf50065ae4ea01eb5aeb13b1a45da3348";
/// The game data flag the title's graph sets at its first node (`UI_Debug_IsOpenedTitle`).
pub const TITLE_OPENED: &str = "UI_Debug_IsOpenedTitle";
/// The pointer to the caption manager (the save list's records, one a slot).
pub const CAPTIONS_HOLDER: u64 = 0x84e9_8e38;
/// The pointer to the game data's blackboard.
pub const BLACKBOARD_HOLDER: u64 = 0x84ea_42a8;
/// `CaptionMgr_Record(captions, &out, i)`: the i-th record into `out`, bit 0 of x0 when there is one.
pub const RECORD: GameFn = GameFn(0x833c_d490);
/// The blackboard's struct lookup by name (`blackboard, &out, hash`): bit 0 of x0 when found.
pub const FIND_STRUCT: GameFn = GameFn(0x809d_3eb0);
/// The blackboard's int setter (`blackboard, value, &struct, field hash`).
pub const SET_INT: GameFn = GameFn(0x809d_39e0);
/// The caption manager's records (CaptionMgr_Construct makes six).
pub const RECORDS: u64 = 6;
/// A record's slot number.
pub const RECORD_SLOT: Field<u32> = Field::new(4);
/// A record's state: bit 1 when its save is usable.
pub const RECORD_STATE: Field<u8> = Field::new(640);
/// The usable bit.
pub const RECORD_USABLE: u8 = 2;
/// A record's screenshot: all ones when it has none (as SaveCard_Fill asks).
pub const RECORD_SHOT: Field<u64> = Field::new(240);
/// The murmur3 of `CaptionData`, the struct the save list's pick writes.
pub const CAPTION_DATA: u32 = 0x4692_6d32;
/// The murmur3 of its `SelectedSavePathIndex`.
pub const SELECTED_SAVE: u32 = 0xd13d_898b;
/// The frame below the caller's stack: the struct handle at +0, the record's pointer at +0x40.
pub const FRAME: u64 = 0x100;
/// Where in the frame the record's pointer is written.
pub const FRAME_RECORD: u64 = 0x40;
