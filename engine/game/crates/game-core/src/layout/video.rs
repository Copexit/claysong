//! The layout of the frame's video side: the graphics module's frame-rate fields, the game clock, the keys of the
//! whole-frame counters and the fields of an animation's loop.
//!
//! These are the fields host/nn_vi.c and the C callbacks read and wrote by number; [`crate::video`] reads them by
//! these names.

use crate::mem::Field;

// ---- the graphics module (the object whose frame-end clock read the host sees; `hos_gfx_module`) ----

/// Where the graphics module's frame-end clock read returns to (main+0x346c770, the instruction after its `bl`): the
/// host's `GetSystemTick` sees this hero register with the module in `x19` (host/hos_thread.c), which is how the game
/// side learns where the module is.
pub const GRAPHICS_MODULE_CLOCK_READ_RETURN: u64 = 0x8348_c770;

/// The engine's nominal frame rate, an int (main+0x6e6cc4 reads it; `f_83b6e300` makes the step's seconds from it):
/// every frame steps by 60 / this, so the real-time step writes the frames' own rate here. 15 to 60 is a rate the
/// engine made.
pub const NOMINAL_RATE: Field<i32> = Field::new(0x2c8);
/// The frame limiter (`f_8042cd20` sleeps to its frame mark plus 1 / this), an int. The engine's adaptive controller
/// writes it while variable refresh is on (any rate from 40 up).
pub const LIMITER: Field<i32> = Field::new(0xfc);
/// Variable refresh on (`f_804fc0f0` reads it), a byte.
pub const VRR_ON: Field<u8> = Field::new(0x231);
/// The byte after it (logged beside it).
pub const VRR_OTHER: Field<u8> = Field::new(0x232);
/// The game's alternating pacing mode: bit 0 on (`f_8348c680` carries it out; bit 1 flips every frame while it is on,
/// and the frame wait takes turns between its frame mark and the vsync event).
pub const PACING_MODE: Field<u8> = Field::new(0x24f);
/// The pacing mode asked for: 2 on, 1 off (`f_80670d00`, from its config's +0xa30 bit 0).
pub const PACING_ASKED: Field<u8> = Field::new(0x24e);
/// The adaptive frame-rate controller inside the module starts here; its fields below are logged.
pub const CONTROLLER: u64 = 0x270;
/// The controller's +0x58 (the same word as [`NOMINAL_RATE`]: the C logged both).
pub const CONTROLLER_58: Field<i32> = Field::new(CONTROLLER + 0x58);
/// The controller's +0x28.
pub const CONTROLLER_28: Field<i32> = Field::new(CONTROLLER + 0x28);
/// The controller's +0x2c.
pub const CONTROLLER_2C: Field<i32> = Field::new(CONTROLLER + 0x2c);
/// The controller's +0x30.
pub const CONTROLLER_30: Field<i32> = Field::new(CONTROLLER + 0x30);

// ---- the step object (f_80706be0's: the value frame.stepObject, which the lifted code notes) ----

/// The game clock in 60ths of a second, a double (`f_80706be0` adds each frame's step to it).
pub const GAME_CLOCK: Field<f64> = Field::new(0xd58);

// ---- the whole-frame counters (the sites frame.whole*): the address each one's fraction is kept at ----
// (keys only, never read: the addresses the old text patches named, the counter's own or its object's)

/// `frame.wholePickup`: the pick-up indicator's shown count, `x19` + this (`f_80a87e50`'s +864: it moves by
/// `(int)(step * the distance / 50, at least 1)` toward the wallet's).
pub const PICKUP_SHOWN: u64 = 864;
/// `frame.wholeTimeOfDay`: the time of day's counter, `x19` + this.
pub const TIME_OF_DAY: u64 = 60;
/// `frame.wholeScarecrowPlay` and `frame.wholeScarecrowLast`: the Scarecrow's Song's elapsed frames, `x19` + this.
pub const SCARECROW_ELAPSED: u64 = 0x265fc;
/// `frame.wholeFloorWeb`: the floor web's counter, `x19` + this.
pub const FLOOR_WEB: u64 = 2296;

// ---- an animation's loop (the sites anim.loop*) ----

/// `anim.loopStep`: an animation entry (`x20`)'s loop start, a float's bits.
pub const ENTRY_LOOP_START: Field<u32> = Field::new(16);
/// ... and its loop end, a float's bits.
pub const ENTRY_LOOP_END: Field<u32> = Field::new(20);
/// `anim.loopPose`: the time a skeleton is drawn at (`x22`), a float the replaced `str s0, [x22]` writes.
pub const POSE_TIME: Field<u32> = Field::new(0);
/// ... the start of the range its clock may move in, a float's bits.
pub const POSE_START: Field<u32> = Field::new(4);
/// ... and its end, a float's bits.
pub const POSE_END: Field<u32> = Field::new(8);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_loop_fields_follow_each_other() {
        assert_eq!(ENTRY_LOOP_END.offset(), ENTRY_LOOP_START.offset() + 4);
        assert_eq!(POSE_START.offset(), POSE_TIME.offset() + 4);
        assert_eq!(POSE_END.offset(), POSE_START.offset() + 4);
    }

    #[test]
    fn the_controllers_58_is_the_nominal_rate() {
        assert_eq!(CONTROLLER_58.offset(), NOMINAL_RATE.offset());
    }
}
