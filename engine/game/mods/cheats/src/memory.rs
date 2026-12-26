//! What the VM reads and writes: the game's memory at its own (guest) addresses, behind [`Memory`], and the buttons
//! held, behind [`Buttons`]. The mod gives the API's memory and input services behind them; the tests give their own.

use std::ops::Range;

/// A region a cheat's address may be relative to, by the number the opcode gives it (`M`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Region {
    /// 0: the game's main code module (its image).
    Main,
    /// 1: the heap.
    Heap,
}

impl Region {
    /// The region an opcode's `M` names. Only 0 (main) and 1 (the heap) have a counterpart here: 2 (the alias region),
    /// 3 (the ASLR region) and the numbers past them have none, so `None`, and an address in them is outside the
    /// game's memory (a read finds nothing, a write is left out).
    #[must_use]
    pub const fn from_id(id: u8) -> Option<Self> {
        match id {
            0 => Some(Self::Main),
            1 => Some(Self::Heap),
            _ => None,
        }
    }
}

/// A range of the game's memory that is not all mapped: nothing was read or written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("outside the game's memory")]
pub struct Unmapped;

/// The game's memory, by guest address.
///
/// Only what the game was given counts (the image, the heap, the address regions it mapped), never Claysong's own:
/// a range that is not all inside it is refused with [`Unmapped`], and nothing of it is read or written.
pub trait Memory {
    /// Copies the `buf.len()` bytes at `address` into `buf`.
    fn read(&self, address: u64, buf: &mut [u8]) -> Result<(), Unmapped>;
    /// Writes `bytes` at `address`, marked for the renderer's copies as the game's own writes are. The VM never
    /// asks for a write into [`Memory::main_code`].
    fn write(&mut self, address: u64, bytes: &[u8]) -> Result<(), Unmapped>;
    /// Where `region` starts.
    fn region_base(&self, region: Region) -> u64;
    /// The main module's code: from its base to the end of its code. Cheats never write there.
    fn main_code(&self) -> Range<u64>;
}

/// The buttons the game was last given, as the cheat format's key masks have them (the `HidNpadButton` bits).
pub trait Buttons {
    /// The buttons held. 0 while the Insert menu is open, as the game's own input reads then.
    fn held(&self) -> u64;
}

impl Buttons for u64 {
    fn held(&self) -> u64 {
        *self
    }
}
