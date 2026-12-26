//! What the builder keeps of the prompts' game files (was `host/prompts_base.c`), and the patch of a game file as it
//! streams out of the RomFS.
//!
//! The textures (`UI/Layout2Archive/Common.*.bntx.zs`) and the layouts (`Common.*.blarc.zs`) are read from the game's
//! RomFS as they stream out of their zstd frames; the builder keeps only what the prompts need of them besides
//! (`builder/crates/build-assets/src/prompts/base.rs`):
//!
//! ```text
//! prompts/<Common.bntx | Common.blarc>.base: "HPBS", u32 version (1), u64 the game's file's size unpacked,
//!     u32 samples, u64 each sample's offset (bytes no run of any face writes: the textures' pool is known by them),
//!     u32 runs, then each: u32 offset, u32 length, the game's bytes there
//! ```
//!
//! The runs hold the game's bytes under every byte any face's runs may write, merged, and the bytes the prompts read
//! to know the file by (its header, the samples): what a change while the game runs puts back, and what a run written
//! only over the game's bytes compares with. A file made from another game version is refused: its size differs, or
//! (as it streams) its bytes under the runs do.
//!
//! [`Patch`] writes the file as served (`cache/prompts/<file>.zs`): the game's bytes as they stream, the runs chosen
//! written over them (a later run over an earlier where they meet), as a zstd frame of raw blocks of 128 KB.

use std::io::Write;

fn rd32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}
fn rd64(b: &[u8], at: usize) -> u64 {
    u64::from(rd32(b, at)) | u64::from(rd32(b, at + 4)) << 32
}

/// A `.base` file read.
#[derive(Debug, Clone)]
pub struct Base {
    bytes: Vec<u8>,
    /// The game's file's size, unpacked.
    pub size: u64,
    nsamples: u32,
    nruns: u32,
    runs_at: usize,
}

impl Base {
    /// The bytes read as a base; `None` when they are not one (a base whose runs are not in order, apart and never
    /// touching is refused, as the builder never writes one).
    #[must_use]
    pub fn parse(bytes: Vec<u8>) -> Option<Base> {
        let n = bytes.len();
        if n < 24 || &bytes[..4] != b"HPBS" || rd32(&bytes, 4) != 1 {
            return None;
        }
        let size = rd64(&bytes, 8);
        let ns = rd32(&bytes, 16);
        if ns as usize > (n - 20) / 8 || 20 + 8 * ns as usize + 4 > n {
            return None;
        }
        let mut at = 20 + 8 * ns as usize;
        let nr = rd32(&bytes, at);
        at += 4;
        let runs_at = at;
        let mut last = 0u64;
        for r in 0..nr {
            // (whole, in order, apart, never touching: at finds a range in one run)
            if at + 8 > n {
                return None;
            }
            let (off, len) = (rd32(&bytes, at), rd32(&bytes, at + 4));
            if len as usize > n - at - 8 || (r != 0 && u64::from(off) <= last) || u64::from(off) + u64::from(len) > size
            {
                return None;
            }
            last = u64::from(off) + u64::from(len);
            at += 8 + len as usize;
        }
        if at != n {
            return None;
        }
        Some(Base { bytes, size, nsamples: ns, nruns: nr, runs_at })
    }

    /// The samples.
    #[must_use]
    pub fn samples(&self) -> u32 {
        self.nsamples
    }

    /// Sample `k`'s offset (0 past the last).
    #[must_use]
    pub fn sample(&self, k: u32) -> u64 {
        if k < self.nsamples { rd64(&self.bytes, 20 + 8 * k as usize) } else { 0 }
    }

    /// The runs: (offset, the game's bytes there), in the file's order.
    pub fn runs(&self) -> impl Iterator<Item = (u64, &[u8])> {
        let mut at = self.runs_at;
        (0..self.nruns).map(move |_| {
            let (o, len) = (rd32(&self.bytes, at), rd32(&self.bytes, at + 4) as usize);
            let data = &self.bytes[at + 8..at + 8 + len];
            at += 8 + len;
            (u64::from(o), data)
        })
    }

    /// The game's bytes `[off, off + dst.len())` into `dst`: `true` when the base has them all (inside one run).
    pub fn at(&self, off: u64, dst: &mut [u8]) -> bool {
        let n = dst.len() as u64;
        for (o, data) in self.runs() {
            let len = data.len() as u64;
            // (off + n would wrap for an off near 2^64)
            if off >= o && n <= len && off - o <= len - n {
                let from = (off - o) as usize;
                dst.copy_from_slice(&data[from..from + dst.len()]);
                return true;
            }
            if o > off {
                return false;
            }
        }
        false
    }
}

/// A run written over the game's file: its offset, its bytes and its place in the list chosen (a later one over an
/// earlier).
#[derive(Debug, Clone, Copy)]
pub struct Run<'a> {
    /// Its offset in the file.
    pub off: u32,
    /// Its place in the list chosen.
    pub idx: u32,
    /// Its bytes.
    pub data: &'a [u8],
}

impl Run<'_> {
    fn end(&self) -> u64 {
        u64::from(self.off) + self.data.len() as u64
    }
}

/// The raw blocks' size: 128 KB.
pub const BLOCK: usize = 131_072;

/// A zstd frame's header for `n` bytes of raw blocks (the 4-byte content size, a window of 128 KB: raw blocks never
/// look back); `None` when `n` does not fit in 4 bytes. `host/zs.c`'s `hos_zs_write` writes the same.
#[must_use]
pub fn raw_head(n: u64) -> Option<[u8; 10]> {
    let n = u32::try_from(n).ok().filter(|&n| n != u32::MAX)?;
    let mut h = [0u8; 10];
    h[..4].copy_from_slice(&0xFD2F_B528u32.to_le_bytes());
    h[4] = 0x80; // (FCS 4 bytes, not single segment, no checksum, no dictionary)
    h[5] = 7 << 3; // (window 2^(10+7))
    h[6..].copy_from_slice(&n.to_le_bytes());
    Some(h)
}

/// One raw block's 3-byte header: `k` bytes (at most [`BLOCK`]), `last` for the frame's last.
#[must_use]
pub fn raw_block_head(k: usize, last: bool) -> [u8; 3] {
    let bh = (k as u32) << 3 | u32::from(last);
    [bh as u8, (bh >> 8) as u8, (bh >> 16) as u8]
}

/// The patch of the game's file into `out`, as it streams: its bytes checked against the base's as they come, the runs
/// written over them.
pub struct Patch<'a, W: Write> {
    out: W,
    base: &'a Base,
    runs: Vec<Run<'a>>,
    first: usize,
    base_runs: Vec<(u64, &'a [u8])>,
    next_base: usize,
    chunk: Vec<u8>,
    pos: u64,
    ok: bool,
}

impl<'a, W: Write> Patch<'a, W> {
    /// The patch begun (its header written); `None` when it cannot be. The runs are sorted here (by offset, then by
    /// their place).
    pub fn begin(mut out: W, base: &'a Base, mut runs: Vec<Run<'a>>) -> Option<Self> {
        runs.sort_by_key(|r| (r.off, r.idx));
        out.write_all(&raw_head(base.size)?).ok()?;
        Some(Patch {
            out,
            base,
            runs,
            first: 0,
            base_runs: base.runs().collect(),
            next_base: 0,
            chunk: Vec::with_capacity(BLOCK),
            pos: 0,
            ok: true,
        })
    }

    /// The chunk checked against the base, the runs written over it, out as one raw block.
    fn flush(&mut self) -> bool {
        let (pos, k) = (self.pos, self.chunk.len());
        let end = pos + k as u64;
        // (the base's bytes that fall here: the stream's must be the same)
        while let Some(&(o, data)) = self.base_runs.get(self.next_base) {
            if o >= end {
                break;
            }
            let len = data.len() as u64;
            let (a, z) = (o.max(pos), (o + len).min(end));
            if z > a && self.chunk[(a - pos) as usize..(z - pos) as usize] != data[(a - o) as usize..(z - o) as usize] {
                return false;
            }
            if o + len > end {
                break; // (the rest of it in the next chunk)
            }
            self.next_base += 1;
        }
        while self.first < self.runs.len() && self.runs[self.first].end() <= pos {
            self.first += 1;
        }
        // (the runs in this chunk, written in their order: a later one over an earlier)
        let mut here: Vec<Run<'a>> = self.runs[self.first..]
            .iter()
            .take_while(|r| u64::from(r.off) < end)
            .filter(|r| r.end() > pos)
            .copied()
            .collect();
        here.sort_by_key(|r| r.idx);
        for r in here {
            let (a, z) = (u64::from(r.off).max(pos), r.end().min(end));
            let from = (a - u64::from(r.off)) as usize;
            self.chunk[(a - pos) as usize..(z - pos) as usize].copy_from_slice(&r.data[from..from + (z - a) as usize]);
        }
        let head = raw_block_head(k, end == self.base.size);
        if self.out.write_all(&head).is_err() || self.out.write_all(&self.chunk).is_err() {
            return false;
        }
        self.pos = end;
        self.chunk.clear();
        true
    }

    /// The game's next bytes: `false` when the stream is not the base's file (or a write failed).
    pub fn feed(&mut self, mut data: &[u8]) -> bool {
        while self.ok && !data.is_empty() {
            if self.pos + (self.chunk.len() + data.len()) as u64 > self.base.size {
                self.ok = false; // (longer than the base's file)
                return false;
            }
            let k = (BLOCK - self.chunk.len()).min(data.len());
            self.chunk.extend_from_slice(&data[..k]);
            data = &data[k..];
            if self.chunk.len() == BLOCK || self.pos + self.chunk.len() as u64 == self.base.size {
                self.ok = self.flush();
            }
        }
        self.ok
    }

    /// The patch ended: `true` when the whole file came, as the base says it, and was written.
    pub fn end(mut self) -> bool {
        self.ok && self.chunk.is_empty() && self.pos == self.base.size && self.base.size > 0 && self.out.flush().is_ok()
    }
}

#[cfg(test)]
mod tests;
