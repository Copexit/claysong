//! The prompts' game files where the game keeps them, changed while it runs: a new face (the Button prompts row, or
//! Auto's controller) or new controls (the Controls page, a layout preset) reach what the game has loaded at once, by
//! the rules the start follows.
//!
//! - The textures (`Common.bntx`): their data lies in a memory pool the game makes over the file. The host tells the
//!   mod of each pool the game makes and finalizes (`game_prompts_pool`, `game_prompts_pool_gone`, from
//!   `host/nvn_native.c`'s NVN memory-pool HLE); the mod knows the textures' by bytes no run writes ([`Textures`]).
//! - The layouts (`Common.blarc`): the host finds where the game keeps them (`host/prompts.c`'s `find_layouts`) and
//!   hands the place here; a run is written there only where the game's bytes are still the file's (guarded).
//!
//! A change puts the game's own bytes back where the runs written before fall, then writes the runs the new face and
//! controls choose (the host chooses them, as at the start). Only within what was found: the rest waits for the next
//! start. What is written is marked, so the renderer uploads it again.

use crate::base::{Base, Run};

/// A run's place: (offset, length).
pub type Range = (u32, u32);

/// One of the game's files where the game keeps it.
#[derive(Debug, Default)]
pub struct Region {
    /// The game's bytes under the runs (the file's `.base`).
    pub src: Option<std::sync::Arc<Base>>,
    /// The guest address of the file's offset 0 once seen, 0 before (or let go).
    pub base: u64,
    /// The guest range runs may be written in.
    pub lo: u64,
    /// ... its end.
    pub hi: u64,
    /// The runs written, the game's own bytes put back over them first at the next change.
    pub ranges: Vec<Range>,
    /// A run is written only where the game's bytes are still the file's.
    pub guarded: bool,
}

/// What [`Region::put_runs`] did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Put {
    /// Runs written.
    pub written: usize,
    /// Ranges of the runs before with the game's bytes put back.
    pub put_back: usize,
    /// Runs outside the region, or (guarded) over bytes the game changed: not written.
    pub outside: usize,
}

/// The guest bytes at `a` copied out, `None` when any may not be read.
fn guest_read(a: u64, n: u64) -> Option<Vec<u8>> {
    let mut v = vec![0u8; usize::try_from(n).ok()?];
    guest::read_bytes(a, &mut v).ok()?;
    Some(v)
}

impl Region {
    fn inside(&self, a: u64, len: u64) -> bool {
        a >= self.lo && a.checked_add(len).is_some_and(|z| z <= self.hi)
    }

    /// The runs' places kept, as the ones to put back.
    pub fn keep_ranges(&mut self, runs: &[Run<'_>]) {
        self.ranges = runs.iter().map(|r| (r.off, r.data.len() as u32)).collect();
    }

    /// The game's own bytes back where the runs before were, then these runs (in their order: a later one over an
    /// earlier), each marked written. Guarded, every run is looked at before any is written (a later one over an
    /// earlier finds the file's bytes). Only those written are put back at the next change.
    pub fn put_runs(&mut self, runs: &[Run<'_>]) -> Put {
        let mut put = Put::default();
        let base = self.base;
        let Some(src) = self.src.clone().filter(|_| base != 0) else {
            // (the game let the memory go: nothing written then)
            self.ranges.clear();
            return put;
        };
        for &(off, len) in &self.ranges {
            let a = base.wrapping_add(u64::from(off));
            if !self.inside(a, u64::from(len)) {
                continue;
            }
            // (the game's own bytes, written and marked: the renderer uploads them again)
            let mut q = vec![0u8; len as usize];
            if host_sys::mem::range(a, u64::from(len)).is_some()
                && src.at(u64::from(off), &mut q)
                && guest::write_bytes(a, &q).is_ok()
            {
                put.put_back += 1;
            }
        }
        let ok: Vec<bool> = runs
            .iter()
            .map(|r| {
                let (a, len) = (base.wrapping_add(u64::from(r.off)), r.data.len() as u64);
                if !self.inside(a, len) {
                    return false;
                }
                if host_sys::mem::range(a, len).is_none() {
                    return false;
                }
                if !self.guarded {
                    return true;
                }
                let Some(q) = guest_read(a, len) else { return false };
                let mut chunk = vec![0u8; q.len().min(crate::base::BLOCK)];
                q.chunks(crate::base::BLOCK).enumerate().all(|(i, part)| {
                    let c = &mut chunk[..part.len()];
                    src.at(u64::from(r.off) + (i * crate::base::BLOCK) as u64, c) && c == part
                })
            })
            .collect();
        let mut kept = Vec::new();
        for (r, &ok) in runs.iter().zip(&ok) {
            let (a, len) = (base.wrapping_add(u64::from(r.off)), r.data.len() as u64);
            if !ok || !self.inside(a, len) || guest::write_bytes(a, r.data).is_err() {
                put.outside += 1;
                continue;
            }
            put.written += 1;
            kept.push((r.off, len as u32));
        }
        self.ranges = kept;
        put
    }
}

/// Whether `[a, a + n)` meets any of the runs.
#[must_use]
pub fn in_runs(a: u64, n: u64, runs: &[Run<'_>]) -> bool {
    runs.iter().any(|r| a < u64::from(r.off) + r.data.len() as u64 && u64::from(r.off) < a + n)
}

/// The samples the textures' pool is known by, and their length.
pub const SAMPLES: usize = 3;
/// A sample's bytes.
pub const SAMPLE_LEN: usize = 64;

/// The textures (`Common.bntx`) as served and, once the game makes its memory pool, where they are.
#[derive(Debug)]
pub struct Textures {
    /// Over the game's file.
    pub region: Region,
    /// The texture data's offset in the file (the BRTD block's + 16), and its length (0: not a file known).
    pub data_off: u64,
    /// ... its length.
    pub data_len: u64,
    sample: [u64; SAMPLES],
    want: [[u8; SAMPLE_LEN]; SAMPLES],
    /// The runs of the file as served: a pool made again holds them.
    served: Vec<Range>,
}

impl Default for Textures {
    fn default() -> Self {
        Self {
            region: Region::default(),
            data_off: 0,
            data_len: 0,
            sample: [0; SAMPLES],
            want: [[0; SAMPLE_LEN]; SAMPLES],
            served: Vec::new(),
        }
    }
}

/// What [`Textures::pool`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pool {
    /// Not the textures' pool (or the textures not known, or already found).
    No,
    /// The textures' pool, found now.
    Found,
}

impl Textures {
    /// The file as served (`base`, the runs written over it): its texture data, the bytes to know its pool by (the
    /// samples the build chose: no run of any face writes them), and the runs' places. `false` when the file is not a
    /// texture file known (the textures then change at the next start).
    pub fn start(&mut self, base: std::sync::Arc<Base>, runs: &[Run<'_>]) -> bool {
        let mut h = [0u8; 0x38];
        let mut blk = [0u8; 16];
        let mut ok = base.at(0, &mut h) && &h[..4] == b"BNTX";
        // (the NX block's pointer to the BRTD block, as the file has it: an offset)
        let brtd = u64::from_le_bytes(h[0x30..0x38].try_into().unwrap_or([0; 8]));
        ok = ok && base.at(brtd, &mut blk) && &blk[..4] == b"BRTD" && base.samples() as usize >= SAMPLES;
        if ok {
            let size = u64::from_le_bytes(blk[8..16].try_into().unwrap_or([0; 8]));
            self.data_off = brtd + 16;
            self.data_len = size.saturating_sub(16);
            for s in 0..SAMPLES {
                if !ok {
                    break;
                }
                self.sample[s] = base.sample(s as u32);
                ok = !in_runs(self.sample[s], SAMPLE_LEN as u64, runs) && base.at(self.sample[s], &mut self.want[s]);
            }
        }
        if !ok || self.data_len == 0 {
            self.data_len = 0;
            return false;
        }
        self.region.src = Some(base);
        self.region.keep_ranges(runs);
        self.served = self.region.ranges.clone();
        true
    }

    /// A memory pool the game made (its storage `mem`, `size` bytes): the one the textures' data is in (its texture
    /// data there, or the whole file)? Found the first time: written from then on, the runs served the ones put back.
    pub fn pool(&mut self, mem: u64, size: u64) -> Pool {
        if self.data_len == 0 || self.region.base != 0 || size < SAMPLE_LEN as u64 {
            return Pool::No;
        }
        let Some(p) = guest_read(mem, 4) else { return Pool::No };
        let base = if p == b"BNTX" { mem } else { mem.wrapping_sub(self.data_off) };
        for s in 0..SAMPLES {
            let a = base.wrapping_add(self.sample[s]);
            let inside = a >= mem && a.checked_add(SAMPLE_LEN as u64).is_some_and(|z| z <= mem + size);
            let q = if inside { guest_read(a, SAMPLE_LEN as u64) } else { None };
            if q.is_none_or(|q| q[..] != self.want[s]) {
                return Pool::No;
            }
        }
        self.region.lo = mem;
        self.region.hi = mem + size;
        self.region.ranges = self.served.clone();
        self.region.base = base;
        Pool::Found
    }

    /// The game finalized a memory pool (its storage `mem`): the textures' one? Then nothing is written there any more
    /// (the memory may hold something else), until the game makes it again. `true` when it was theirs.
    pub fn pool_gone(&mut self, mem: u64) -> bool {
        let ours = self.region.base != 0 && mem == self.region.lo;
        if ours {
            self.region.base = 0;
        }
        ours
    }
}

#[cfg(test)]
mod tests;
