//! What placements, events, shops and bottles give: the records the mods' rewards are read from and written to
//! (build e0f3ccfa; docs/dev/reference/items.md).

use crate::mem::Field;

// ---- a placement's drop (rewards.drop, rewards.dropOther) ----

/// The drop-name reader's second argument: the dropping actor at +0x40.
pub const DROP_INFO_ACTOR: Field<u64> = Field::new(0x40);
/// The drop's record: its actor name's buffer ...
pub const DROP_NAME: Field<u64> = Field::new(0x48);
/// ... then the buffer's size (an int).
pub const DROP_NAME_CAP: Field<i32> = Field::new(0x50);
/// An item's name, its NUL included.
pub const ITEM_CAP: usize = 64;
/// Rules in one reward table.
pub const REWARDS_MAX: usize = 4096;

// ---- what an event gives (rewards.gift, rewards.giftCount) ----
// The action's frame keeps the name in a buffer of its own: the text pointer at [x29 - 0x98], its capacity at
// [x29 - 0x90]. Its owner actor is [[[node + 8] + 8] + 0x1f0]: an NPC's own tree, as a shopkeeper's.

/// Below the frame (x29): the name's text pointer.
pub const GIFT_NAME_BELOW: u64 = 0x98;
/// Below the frame: the name buffer's capacity (an int).
pub const GIFT_CAP_BELOW: u64 = 0x90;
/// A gift's name buffer is at most this big (anything bigger is not the frame's buffer).
pub const GIFT_CAP_MAX: i32 = 4096;
/// A behaviour-tree node's +8, and that record's +8: the way to the node's owner.
pub const NODE_CONNECTION: Field<u64> = Field::new(8);
/// The owner actor, behind the node's +8 and its +8.
pub const NODE_OWNER: Field<u64> = Field::new(0x1f0);
/// A map's name, its NUL included.
pub const MAP_CAP: usize = 64;
/// Gifts in one table.
pub const GIFTS_MAX: usize = 1024;
/// A gift's count is at most this.
pub const GIFT_COUNT_MAX: i32 = 999;

// ---- what a shop asks (rules.price, rules.priceOther) ----

/// The Shop component's entries ...
pub const SHOP_ENTRIES: Field<u64> = Field::new(0x28);
/// ... and their count.
pub const SHOP_COUNT: Field<u32> = Field::new(0x20);
/// One entry's size.
pub const SHOP_ENTRY_SIZE: u64 = 0xa0;
/// The walk's own limit on entries.
pub const SHOP_ENTRIES_MAX: u32 = 8;
/// A price is at most this many rupees.
pub const PRICE_MAX: u32 = 999;
/// Prices in one table.
pub const PRICES_MAX: usize = 4096;

// ---- what a bottle is filled with (rules.bottle) ----
// The pouch's name lookup (pouch, &name) takes a name record whose first word points at the text, then its
// capacity; the host builds one below the caller's stack.

/// The name record's frame below the caller's stack, 16-aligned.
pub const NAME_RECORD_FRAME: u64 = 0x80;
/// In the record: its capacity (an int).
pub const NAME_RECORD_CAP: u64 = 8;
/// In the record's frame: the text.
pub const NAME_RECORD_TEXT: u64 = 0x10;
/// Fills in one table.
pub const BOTTLES_MAX: usize = 256;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gift_capacity_is_just_above_the_name() {
        assert_eq!(GIFT_NAME_BELOW - GIFT_CAP_BELOW, 8);
        assert!(NAME_RECORD_TEXT as usize + ITEM_CAP <= NAME_RECORD_FRAME as usize);
    }
}
