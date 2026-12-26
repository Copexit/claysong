//! Cheats, a system mod: the mods' Atmosphere cheat files and the Debug tab's cheat rows (ported from
//! `host/cheats.c` and the cheat rows of `gpu/vk/vk_menu.cpp`).
//!
//! Each mod that was on at the start may hold `cheats/<build id>.txt`, the build id the first 8 bytes of the game
//! code's build id in hex, as Atmosphere and the emulators name it (`E0F3CCFAF50065AE.txt` for 1.1.1); the file name's
//! case does not matter. [`parse`] reads a file into its cheats, [`key`] gives each its switch key, and the switches
//! are kept in the mod's own storage. [`system_mod`] is the mod itself ([`new`]); [`tab`] is the Mods tab's list;
//! [`settings`] the Debug tab's rows and [`command`] its cheat action.
//!
//! Data cheats run in a VM after Atmosphere's dmnt cheat VM (opcodes 0 to A and C0 to C3; C4 and the `F..`
//! extensions are not supported) at every frame the game presents while their switch is on. Master cheats (`{name}`)
//! are always on. A cheat that writes the game's code is listed as not supported: the code is compiled ahead of time,
//! so such a cheat cannot work here (an ExeFS patch, `.pchtxt`, can).
//!
//! The VM, the opcodes' lengths and the file's parse come from valentderah/totk-pc-recomp's `runtime/cheats.c`,
//! under the MIT licence:
//!
//! > Copyright (c) 2026 Valiantsin Dzerakh
//! >
//! > Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
//! > documentation files (the "Software"), to deal in the Software without restriction, including without limitation
//! > the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and
//! > to permit persons to whom the Software is furnished to do so, subject to the following conditions:
//! >
//! > The above copyright notice and this permission notice shall be included in all copies or substantial portions of
//! > the Software.
//! >
//! > THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO
//! > THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
//! > AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF
//! > CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
//! > DEALINGS IN THE SOFTWARE.

pub mod cheats;
pub mod command;
pub mod debug_tab;
pub mod error;
pub mod key;
pub mod memory;
pub mod parse;
pub mod program;
pub mod settings;
pub mod system_mod;
pub mod tab;
pub mod vm;

pub use cheats::{BuildId, Cheat, CheatKind, CheatSource, Cheats, LoadReport, SwitchStore};
pub use error::CheatError;
pub use key::{SwitchKey, fnv1a32};
pub use memory::{Buttons, Memory, Region, Unmapped};
pub use parse::{ParsedCheat, parse};
pub use program::{Program, Unsupported};
pub use vm::{OPS_PER_RUN, RunEnd, Vm};

api::native_mod!(
    system_mod::CheatsMod::new(),
    keys: [
        settings::DEBUG_TOOLS,
        settings::HEART_PROTECTION,
        settings::NO_CLIP_FLIGHT,
        settings::MOVEMENT_SPEED,
        settings::FREE_CAMERA,
        debug_tab::MARK_POSITION,
        debug_tab::RETURN_TO_MARK,
        debug_tab::CLOCK_HOUR,
        debug_tab::SET_TIME,
        debug_tab::POUCH_ITEM,
        debug_tab::POUCH_CHANGE,
        debug_tab::CHANGE_QUANTITY,
        debug_tab::TELEPORT_TO,
        debug_tab::TELEPORT,
        debug_tab::SWITCH_AGE,
        debug_tab::INVENTORY_SECTIONS[0],
        debug_tab::INVENTORY_SECTIONS[1],
        debug_tab::INVENTORY_SECTIONS[2],
        debug_tab::INVENTORY_SECTIONS[3],
        debug_tab::INVENTORY_SECTIONS[4],
        debug_tab::INVENTORY_SECTIONS[5],
        debug_tab::INVENTORY_AMOUNT,
    ],
);
