//! Voice language: the hook site `options.voiceWritten` (replace `bl f_80a9d1c0`, x30 set), the voice resource's
//! question "was the Voice Language option written?" (x0 GameDataMgr, x1 the option's hash; the answer in x0 bit 0),
//! asked once an update.
//!
//! The build e0f3ccfa (the game's 1.1.1) addresses and fields this mod reads and writes, its own (they were
//! `game_core::layout`'s: the core names no mod).

/// GameDataMgr.
pub const MGR_REG: usize = 0;
/// The flag asked about.
pub const HASH_REG: usize = 1;
/// The answer (its bit 0).
pub const ANSWER_REG: usize = 0;
/// `OptionData.VoiceLanguage`'s hash (MurmurHash3), an Enum flag.
pub const VOICE_OPTION: u32 = 0xa2dc_dc9d;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flag_hash_is_its_name() {
        assert_eq!(game_core::flags::hash(b"OptionData.VoiceLanguage"), VOICE_OPTION);
    }
}
