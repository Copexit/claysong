//! The fake game's memory as the host maps it for `claysong/memory` (`game.memory`): the parts a test maps, each with
//! its kind and bytes, under the API's own memory service. Nothing here is the game's: the parts and their bytes are a
//! test's.

use std::sync::{Mutex, PoisonError};

use api::services::host::{GameMemory, MemPart};

/// One part: its start, its kind, its bytes.
#[derive(Debug)]
struct Part {
    at: u64,
    kind: MemPart,
    bytes: Vec<u8>,
}

/// The parts a test mapped.
#[derive(Debug, Default)]
pub struct FakeMemory {
    parts: Mutex<Vec<Part>>,
}

impl FakeMemory {
    fn with<R>(&self, f: impl FnOnce(&mut Vec<Part>) -> R) -> R {
        f(&mut self.parts.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// A part mapped (in place of any at the same start).
    pub fn map(&self, at: u64, bytes: Vec<u8>, kind: MemPart) {
        self.with(|p| {
            p.retain(|x| x.at != at);
            p.push(Part { at, kind, bytes });
            p.sort_by_key(|x| x.at);
        });
    }

    /// The part at `at` gone.
    pub fn unmap(&self, at: u64) {
        self.with(|p| p.retain(|x| x.at != at));
    }

    /// The bytes the game writes at `addr` (within one part): whether they landed.
    pub fn poke(&self, addr: u64, data: &[u8]) -> bool {
        self.copy_in(addr, data)
    }

    /// The bytes at `addr`, `None` across a gap.
    pub fn peek(&self, addr: u64, len: usize) -> Option<Vec<u8>> {
        let mut out = vec![0; len];
        self.copy_out(addr, &mut out).then_some(out)
    }

    /// The part holding `[addr, addr + len)` wholly, and the offset in it.
    fn find(p: &[Part], addr: u64, len: u64) -> Option<(usize, usize)> {
        p.iter()
            .position(|x| addr >= x.at && addr.checked_add(len).is_some_and(|e| e <= x.at + x.bytes.len() as u64))
            .map(|i| (i, usize::try_from(addr - p[i].at).unwrap_or(usize::MAX)))
    }
}

/// A part's kind by its name (`"data"`...), `None` for no such kind.
pub fn kind_of(name: &str) -> Option<MemPart> {
    Some(match name {
        "code" => MemPart::Code,
        "readOnly" => MemPart::ReadOnly,
        "data" => MemPart::Data,
        "heap" => MemPart::Heap,
        "region" => MemPart::Region,
        "system" => MemPart::System,
        _ => return None,
    })
}

impl GameMemory for FakeMemory {
    fn part(&self, addr: u64, len: u64) -> MemPart {
        self.with(|p| Self::find(p, addr, len.max(1)).map_or(MemPart::Unmapped, |(i, _)| p[i].kind))
    }

    fn parts(&self) -> Vec<(u64, u64, MemPart)> {
        self.with(|p| p.iter().map(|x| (x.at, x.bytes.len() as u64, x.kind)).collect())
    }

    fn copy_out(&self, addr: u64, out: &mut [u8]) -> bool {
        self.with(|p| match Self::find(p, addr, out.len() as u64) {
            Some((i, o)) => {
                out.copy_from_slice(&p[i].bytes[o..o + out.len()]);
                true
            }
            None => false,
        })
    }

    fn copy_in(&self, addr: u64, data: &[u8]) -> bool {
        self.with(|p| match Self::find(p, addr, data.len() as u64) {
            Some((i, o)) => {
                p[i].bytes[o..o + data.len()].copy_from_slice(data);
                true
            }
            None => false,
        })
    }

    fn main_base(&self) -> u64 {
        0
    }

    fn main_code_end(&self) -> u64 {
        0
    }

    fn heap_base(&self) -> u64 {
        0
    }
}
