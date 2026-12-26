//! What the save trace and the "is this Hero" check read: build e0f3ccfa's addresses.

use crate::mem::Field;

// ---- the save manager's request (save.request) ----

/// The return address (LR) of the save manager's queueing call the Transition autosave comes through.
pub const SAVE_QUEUE_CALLER: u64 = 0x80bc_7764;
/// From the stack pointer at the site: where that caller keeps the address it was asked from.
pub const SAVE_PARENT: Field<u64> = Field::new(24);
/// The Transition autosave's request sites, each with its reason (x1). A crossing can queue both arrival requests as
/// well as the transition's.
pub const TRANSITION_SITES: [(u64, u32); 3] = [(0x80bc_7710, 6), (0x80bc_7864, 2), (0x832a_9764, 1)];

// ---- Hero ----

/// The vtable the player's record has (other actors share it: the resource name tells Hero).
pub const PLAYER_VTABLE: u64 = 0x84b6_c460;
/// The record's resource record.
pub const PLAYER_RESOURCE: Field<u64> = Field::new(16);
/// The resource's name, its first four bytes: "Play".
pub const RESOURCE_NAME_HEAD: Field<u32> = Field::new(88);
/// "Play" as a little-endian word.
pub const RESOURCE_NAME_HEAD_IS: u32 = 0x7961_6c50;
/// The name's next two bytes: "er".
pub const RESOURCE_NAME_TAIL: Field<u16> = Field::new(92);
/// "er" as a little-endian half-word.
pub const RESOURCE_NAME_TAIL_IS: u16 = 0x7265;
/// The name's end: its NUL ("Player" and nothing more).
pub const RESOURCE_NAME_END: Field<u8> = Field::new(94);

/// `Sequence_IsLoadingBanc`. (also layout::travel)
pub const SEQ_IS_LOADING_BANC: u32 = 0xef2b_60c2;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_resource_name_spells_player() {
        let mut b = RESOURCE_NAME_HEAD_IS.to_le_bytes().to_vec();
        b.extend_from_slice(&RESOURCE_NAME_TAIL_IS.to_le_bytes());
        assert_eq!(b, b"Player");
        assert_eq!(RESOURCE_NAME_TAIL.offset(), RESOURCE_NAME_HEAD.offset() + 4);
        assert_eq!(RESOURCE_NAME_END.offset(), RESOURCE_NAME_TAIL.offset() + 2);
    }
}
