//! Ogg Vorbis for the mods' sounds, over lewton (pure Rust; the C linked stb_vorbis): [`Ogg`] decodes a file whole
//! ([`AudioDecode`]) and opens streamed ones ([`AudioStreams`]), each streamed voice a decoder of its own that reads
//! a packet at a time. Both give 16-bit samples at the file's own rate, 1 or 2 channels (a file of more mixed down in
//! Vorbis's channel order); the mixer resamples once, with the voice's pitch.

use std::io::Cursor;
use std::sync::Arc;

use crate::services::audio_mix::{Pcm, RATE_MAX, RATE_MIN, to16};
use crate::services::host::{AudioDecode, AudioStreams, StreamDecoder, StreamInfo};
use lewton::inside_ogg::OggStreamReader;
use lewton::samples::InterleavedSamples;

type Reader = OggStreamReader<Cursor<Arc<[u8]>>>;

/// The host's Ogg Vorbis decoder, for `Services::set_hosts` (both `decode` and `streams`).
#[derive(Debug, Default, Clone, Copy)]
pub struct Ogg;

/// The last page's granule position: the stream's length in frames, when it says one (`None`: no page, or -1). The
/// file is scanned back from its end for a page's capture pattern.
#[must_use]
pub fn length(bytes: &[u8]) -> Option<u64> {
    let mut end = bytes.len();
    while end >= 27 {
        let at = bytes[..end].windows(4).rposition(|w| w == b"OggS")?;
        // (a page header: version 0, then its flags and its granule)
        if bytes.len() >= at + 27 && bytes[at + 4] == 0 {
            let g = u64::from_le_bytes(bytes[at + 6..at + 14].try_into().ok()?);
            return (g != u64::MAX).then_some(g);
        }
        end = at + 3;
    }
    None
}

/// Channel `c` of `n`'s gains on the left and the right, in Vorbis's order (its spec's 4.3.9): the centre to both at
/// -3 dB, the sides and rears to theirs at -3 dB, the LFE left out; past 8 channels, even ones left and odd right.
fn gains(n: usize, c: usize) -> (f32, f32) {
    const H: f32 = std::f32::consts::FRAC_1_SQRT_2;
    const L: (f32, f32) = (1.0, 0.0);
    const R: (f32, f32) = (0.0, 1.0);
    const C: (f32, f32) = (H, H);
    const SL: (f32, f32) = (H, 0.0);
    const SR: (f32, f32) = (0.0, H);
    const NONE: (f32, f32) = (0.0, 0.0);
    let table: &[(f32, f32)] = match n {
        1 => &[(1.0, 1.0)],
        2 => &[L, R],
        3 => &[L, C, R],
        4 => &[L, R, SL, SR],
        5 => &[L, C, R, SL, SR],
        6 => &[L, C, R, SL, SR, NONE],
        7 => &[L, C, R, SL, SR, (0.5, 0.5), NONE],
        8 => &[L, C, R, SL, SR, SL, SR, NONE],
        _ => &[],
    };
    table.get(c).copied().unwrap_or(match c {
        0 => L,
        1 => R,
        _ if c.is_multiple_of(2) => SL,
        _ => SR,
    })
}

/// Interleaved float frames of `n` channels appended to `out` as the channels kept (1, or 2 when `n` is more).
fn keep(samples: &[f32], n: usize, out: &mut Vec<i16>) {
    if n <= 2 {
        out.extend(samples.iter().map(|s| to16(*s)));
        return;
    }
    for f in samples.chunks_exact(n) {
        let (mut l, mut r) = (0.0, 0.0);
        for (c, x) in f.iter().enumerate() {
            let (gl, gr) = gains(n, c);
            l += x * gl;
            r += x * gr;
        }
        out.extend([to16(l), to16(r)]);
    }
}

fn open(file: Arc<[u8]>) -> Result<(Reader, StreamInfo, usize), String> {
    let frames = length(&file);
    let r = OggStreamReader::new(Cursor::new(file)).map_err(|e| format!("not an Ogg Vorbis file it can read ({e})"))?;
    let (n, rate) = (usize::from(r.ident_hdr.audio_channels), r.ident_hdr.audio_sample_rate);
    if n == 0 || !(RATE_MIN..=RATE_MAX).contains(&rate) {
        return Err(format!(
            "an Ogg Vorbis file of {n} channels at {rate} Hz: 1 or more channels, {RATE_MIN} to {RATE_MAX} Hz"
        ));
    }
    let channels = if n == 1 { 1 } else { 2 };
    Ok((r, StreamInfo { channels, rate, frames }, n))
}

/// The next packet's frames, as the channels kept, appended to `out`: how many samples (0 at the end).
fn packet(r: &mut Reader, n: usize, out: &mut Vec<i16>) -> Result<Option<usize>, String> {
    let before = out.len();
    match r.read_dec_packet_generic::<InterleavedSamples<f32>>() {
        Ok(Some(p)) => {
            keep(&p.samples, n, out);
            Ok(Some(out.len() - before))
        }
        Ok(None) => Ok(None),
        Err(e) => Err(format!("its audio cannot be decoded ({e})")),
    }
}

impl AudioDecode for Ogg {
    fn decode(&self, bytes: &[u8], max_bytes: usize) -> Result<Pcm, String> {
        let (mut r, info, n) = open(Arc::from(bytes))?;
        let kept = usize::from(info.channels);
        let frame_bytes = kept * 2;
        // (its length from its last page: refused before its samples are made)
        if let Some(told) = info.frames {
            let size = usize::try_from(told).unwrap_or(usize::MAX).saturating_mul(frame_bytes);
            if size > max_bytes {
                return Err(format!("it decodes to {size} bytes, more than the {max_bytes} the mod has left"));
            }
        }
        let cap = info.frames.map_or(48_000, |f| usize::try_from(f).unwrap_or(0)).min(max_bytes / frame_bytes.max(1));
        let mut s = Vec::with_capacity(cap * kept);
        loop {
            match packet(&mut r, n, &mut s) {
                Ok(Some(_)) => {}
                Ok(None) => break,
                // (a broken page past some sound: what came before plays, as stb_vorbis's)
                Err(e) if s.is_empty() => return Err(e),
                Err(_) => break,
            }
            if s.len() * 2 > max_bytes {
                return Err(format!("it decodes to more than the {max_bytes} bytes the mod has left"));
            }
        }
        if s.is_empty() {
            return Err("an Ogg Vorbis file with no samples".into());
        }
        Ok(Pcm { samples: s.into(), channels: info.channels, rate: info.rate })
    }
}

/// One streamed voice's decoder: a packet decoded at a time, what the last one gave beyond the frames asked kept for
/// the next read.
pub struct OggStream {
    file: Arc<[u8]>,
    reader: Reader,
    info: StreamInfo,
    /// The file's channels.
    n: usize,
    /// Decoded samples not read yet, from `at`.
    pending: Vec<i16>,
    at: usize,
}

impl AudioStreams for Ogg {
    fn open(&self, file: Arc<[u8]>) -> Result<Box<dyn StreamDecoder>, String> {
        let (reader, info, n) = open(Arc::clone(&file))?;
        Ok(Box::new(OggStream { file, reader, info, n, pending: Vec::new(), at: 0 }))
    }
}

impl StreamDecoder for OggStream {
    fn info(&self) -> StreamInfo {
        self.info
    }

    fn read(&mut self, out: &mut Vec<i16>, frames: usize) -> Result<usize, String> {
        let ch = usize::from(self.info.channels);
        let mut got = 0;
        while got < frames {
            if self.at >= self.pending.len() {
                self.pending.clear();
                self.at = 0;
                if packet(&mut self.reader, self.n, &mut self.pending)?.is_none() {
                    break;
                }
                continue;
            }
            let take = ((self.pending.len() - self.at) / ch).min(frames - got);
            out.extend_from_slice(&self.pending[self.at..self.at + take * ch]);
            self.at += take * ch;
            got += take;
        }
        Ok(got)
    }

    fn rewind(&mut self) -> Result<(), String> {
        // (opened again over the same bytes: its headers read again, no seek into a page of them)
        let (reader, _, _) = open(Arc::clone(&self.file))?;
        self.reader = reader;
        self.pending.clear();
        self.at = 0;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The fixtures are sine waves made for these tests, nothing of the game's (ffmpeg's lavfi `sine` source and
    // libvorbis at -q:a 0, metadata stripped): 1 s of 440 Hz, mono at 22050 Hz; 2 s of 440 Hz left and 660 Hz right,
    // stereo at 44100 Hz.
    const MONO: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/sine-440-mono-22050.ogg"));
    const STEREO: &[u8] =
        include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/sine-440-660-stereo-44100.ogg"));

    /// Upward zero crossings a second of `samples` (channel `c` of `ch`) at `rate`: the tone's frequency.
    fn frequency(samples: &[i16], ch: usize, c: usize, rate: u32) -> f64 {
        let x: Vec<i16> = samples.iter().skip(c).step_by(ch).copied().collect();
        let ups = x.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count();
        ups as f64 * f64::from(rate) / x.len() as f64
    }

    #[test]
    fn the_last_page_tells_the_length() {
        assert_eq!(length(MONO), Some(22_050));
        assert_eq!(length(STEREO), Some(88_200));
        assert_eq!(length(b"no pages here at all, not one of them"), None);
    }

    #[test]
    fn a_mono_file_decodes_whole_at_its_own_rate() {
        let p = Ogg.decode(MONO, 1 << 20).unwrap();
        assert_eq!((p.channels, p.rate), (1, 22_050));
        assert_eq!(p.frames(), 22_050, "the last packet cut to the last page's granule");
        assert!((frequency(&p.samples, 1, 0, p.rate) - 440.0).abs() < 5.0);
        // (lavfi's sine is at 1/8 of full scale: 4096)
        assert!(p.samples.iter().any(|s| s.unsigned_abs() > 3500), "it is loud enough to be the tone");
        assert!(p.samples.iter().all(|s| s.unsigned_abs() < 5000), "and no louder");
    }

    #[test]
    fn a_stereo_file_keeps_its_two_sides() {
        let p = Ogg.decode(STEREO, 1 << 20).unwrap();
        assert_eq!((p.channels, p.rate, p.frames()), (2, 44_100, 88_200));
        assert!((frequency(&p.samples, 2, 0, p.rate) - 440.0).abs() < 5.0);
        assert!((frequency(&p.samples, 2, 1, p.rate) - 660.0).abs() < 5.0);
    }

    #[test]
    fn a_file_past_the_mod_s_bytes_is_refused_before_it_is_decoded() {
        let e = Ogg.decode(STEREO, 1000).unwrap_err();
        assert!(e.contains("352800 bytes"), "{e}");
        assert!(Ogg.decode(b"OggS but nothing else", 1 << 20).is_err());
    }

    #[test]
    fn a_stream_reads_in_blocks_what_the_whole_decode_gives() {
        let whole = Ogg.decode(STEREO, 1 << 20).unwrap();
        let mut s = Ogg.open(Arc::from(STEREO)).unwrap();
        assert_eq!(s.info(), StreamInfo { channels: 2, rate: 44_100, frames: Some(88_200) });
        let mut out = Vec::new();
        let mut reads = 0;
        loop {
            let n = s.read(&mut out, 4096).unwrap();
            if n == 0 {
                break;
            }
            assert!(n <= 4096);
            reads += 1;
        }
        assert!(reads >= 21, "a block at a time: {reads}");
        assert_eq!(&out[..], &whole.samples[..]);
    }

    #[test]
    fn a_stream_rewound_starts_again() {
        let mut s = Ogg.open(Arc::from(MONO)).unwrap();
        let mut first = Vec::new();
        s.read(&mut first, 1000).unwrap();
        let mut rest = Vec::new();
        while s.read(&mut rest, 4096).unwrap() > 0 {}
        assert_eq!(s.read(&mut rest, 10).unwrap(), 0, "at its end");
        s.rewind().unwrap();
        let mut again = Vec::new();
        assert_eq!(s.read(&mut again, 1000).unwrap(), 1000);
        assert_eq!(first, again);
    }

    #[test]
    fn more_channels_mix_down_in_vorbis_order() {
        // (5.1 in Vorbis order: front left, centre, front right, rear left, rear right, LFE)
        let mut out = Vec::new();
        keep(&[0.0, 0.5, 0.0, 0.0, 0.0, 1.0], 6, &mut out);
        assert_eq!(out[0], out[1], "the centre to both");
        assert!((i32::from(out[0]) - 11585).abs() < 3, "at -3 dB, the LFE left out: {}", out[0]);
        out.clear();
        keep(&[0.5, 0.0, 0.0, 0.0, 0.0, 0.0], 6, &mut out);
        assert_eq!(out[1], 0, "the front left is the left's");
    }
}
