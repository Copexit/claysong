//! The layout of texts: the dialog screen's fields the two text sites read.
//!
//! At `text.opened` (before the dialog's text lookup is tested, f_80a8c460 +0x50) and `text.set` (before the screen's
//! update hands the text to its letter animation, f_80795090 +0x4d0) x19 is the dialog screen, and the text the lookup
//! left is in these two fields.

use crate::mem::Field;

/// The dialog screen's text, as the lookup left it: a pointer to its bytes.
pub const SCREEN_TEXT: Field<u64> = Field::new(0x318);
/// The dialog screen's text's length in bytes.
pub const SCREEN_TEXT_LEN: Field<u32> = Field::new(0x320);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_length_follows_the_pointer() {
        assert_eq!(SCREEN_TEXT.offset() + 8, SCREEN_TEXT_LEN.offset());
    }
}
