//! A streamed voice's ring: the frames of its sound decoded ahead, counted from its start on through its loops.
//!
//! The ring holds frames `[wpos - cap, wpos)`, frame `f` at `(f % cap) * channels`. The mixer reads it by the frame's
//! number and says which frame it still needs (`need`); the decoding thread writes a block into the room left, keeping
//! frame `need - 1` for the mixer's interpolation.

use super::{RING_MS, STREAM_BLOCK};

/// A streamed voice's ring.
#[derive(Debug)]
pub(super) struct Ring {
    buf: Box<[i16]>,
    channels: usize,
    cap: u64,
    /// Frames written since the start.
    pub(super) wpos: u64,
    /// The first frame the mixer still needs.
    pub(super) need: u64,
    /// The frame its sound ends at (not looping), once the decoder reaches it.
    pub(super) end: Option<u64>,
}

impl Ring {
    /// An empty ring of [`RING_MS`] of a sound of `channels` (1 or 2) at `rate`, and a block more.
    pub(super) fn new(channels: u8, rate: u32) -> Self {
        let channels = usize::from(channels.clamp(1, 2));
        let cap = u64::from(rate) * RING_MS / 1000 + STREAM_BLOCK as u64;
        Self { buf: vec![0; cap as usize * channels].into_boxed_slice(), channels, cap, wpos: 0, need: 0, end: None }
    }

    /// The memory it holds, counted against its mod.
    pub(super) fn bytes_for(channels: u8, rate: u32) -> usize {
        let cap = u64::from(rate) * RING_MS / 1000 + STREAM_BLOCK as u64;
        cap as usize * usize::from(channels.clamp(1, 2)) * 2
    }

    /// Its channels.
    pub(super) fn channels(&self) -> usize {
        self.channels
    }

    /// The frames a block decoded into it now may have: `None` when its sound has ended, or less than a quarter block
    /// is free.
    pub(super) fn wants(&self) -> Option<usize> {
        let room = (self.need + self.cap).saturating_sub(1 + self.wpos);
        if self.end.is_some() || room < STREAM_BLOCK as u64 / 4 {
            return None;
        }
        Some(room.min(STREAM_BLOCK as u64) as usize)
    }

    /// Whether it is full, or holds its sound's end.
    pub(super) fn settled(&self) -> bool {
        self.wants().is_none()
    }

    /// Whether the mixer has used half of it.
    pub(super) fn half_used(&self) -> bool {
        self.end.is_none() && self.wpos.saturating_sub(self.need) < self.cap / 2
    }

    /// Interleaved frames appended at `wpos` (the caller asked [`Ring::wants`] how many fit).
    pub(super) fn push(&mut self, samples: &[i16]) {
        let ch = self.channels;
        for f in samples.chunks_exact(ch) {
            let at = (self.wpos % self.cap) as usize * ch;
            self.buf[at..at + ch].copy_from_slice(f);
            self.wpos += 1;
        }
    }

    /// Frame `f`'s samples; the caller keeps `f` in `[wpos - cap, wpos)`.
    pub(super) fn frame(&self, f: u64) -> &[i16] {
        let at = (f % self.cap) as usize * self.channels;
        &self.buf[at..at + self.channels]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ring_takes_blocks_until_full_and_keeps_the_frame_before_need() {
        let mut r = Ring::new(1, 8000);
        // (1.5 s at 8 kHz and a block: 16096 frames)
        assert_eq!(r.wants(), Some(STREAM_BLOCK));
        let mut n = 0u32;
        while let Some(w) = r.wants() {
            let block: Vec<i16> = (0..w).map(|i| (i % 100) as i16).collect();
            r.push(&block);
            n += 1;
            assert!(n < 100);
        }
        assert!(r.wpos >= r.cap - STREAM_BLOCK as u64 / 4 - 1 && r.wpos < r.cap);
        assert!(!r.half_used());
        r.need = r.wpos - 10;
        assert!(r.half_used());
        assert_eq!(r.wants(), Some(STREAM_BLOCK));
        assert_eq!(r.frame(5), &[5]);
    }

    #[test]
    fn its_end_stops_the_decoding() {
        let mut r = Ring::new(2, 48_000);
        r.push(&[1, 2, 3, 4]);
        r.end = Some(r.wpos);
        assert_eq!(r.wants(), None);
        assert!(r.settled());
        assert_eq!(r.frame(1), &[3, 4]);
        assert_eq!(Ring::bytes_for(2, 48_000), (72_000 + 4096) * 4);
    }
}
