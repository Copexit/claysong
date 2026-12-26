//! The layout of state: the flags the game's state is read from, EventMgr's event, and the world's clock.

use crate::mem::Field;

/// `Sequence_CurrentBanc` (String64): the map.
pub const FLAG_CURRENT_BANC: u32 = 0x1d61_89da;
/// `Sequence_IsLoadingBanc` (Bool): a map loads.
pub const FLAG_LOADING_BANC: u32 = 0xef2b_60c2;
/// `Sequence_ReservedNextBanc` (String64): the map a change was asked for.
pub const FLAG_RESERVED_BANC: u32 = 0xee27_bf71;
/// `Sequence_IsChildhood` (Bool): Hero is the child.
pub const FLAG_CHILDHOOD: u32 = 0xcea2_20d3;

/// In EventMgr (`[[Location::state_eventMgr]]`, as SeqOneShotRequestEvent loads it): the event playing, 0 none.
pub const EVENTMGR_EVENT: Field<u64> = Field::new(104);

/// The world's clock, as the AI query `QueryWorldGetCurrentTime` (f_82b22d10) reads it. The world manager is
/// `[[Location::state_world]]` (the one hos_main.c's `ExecuteWmSetTime` call is given); its clock is at this field.
pub const WORLD_CLOCK: Field<u64> = Field::new(0x578);
/// The clock's first word: its class's vtable.
pub const CLOCK_VTABLE: Field<u64> = Field::new(0);
/// In the clock's class (its vtable): the method that answers the seconds since midnight. The clock is read only
/// while its class has the game's own method there (`Location::state_worldClockTime`, the default every class of
/// the build has).
pub const CLOCK_TIME_METHOD: Field<u64> = Field::new(0x30);
/// In the clock: the time's record (a pointer).
pub const CLOCK_RECORD: Field<u64> = Field::new(0xd48);
/// In the record: a byte whose bit 1 says which of the two times is the one now.
pub const RECORD_FLAGS: Field<u8> = Field::new(9);
/// The record's flags' bit: the later time ([`RECORD_SECONDS_LATE`]) is the one now.
pub const RECORD_LATE_BIT: u8 = 2;
/// In the record: the seconds since midnight (s32), when the flags' bit 1 is clear (+8 + 0x20).
pub const RECORD_SECONDS: Field<i32> = Field::new(8 + 0x20);
/// In the record: the seconds since midnight (s32), when the flags' bit 1 is set (+8 + 0x50).
pub const RECORD_SECONDS_LATE: Field<i32> = Field::new(8 + 0x50);
