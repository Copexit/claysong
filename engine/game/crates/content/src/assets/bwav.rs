//! A BWAV written on the player's PC from a mod's sound: what `content.sound` serves in place of one of the game's
//! streams (`romfs/Sound/Resource/Stream/<name>.bwav`, the output recipe `bwav:<loop>:<file>`), made from the mod's Ogg
//! Vorbis or WAV file once the caller decoded it to 16-bit PCM. Ported from `host/bwav_write.c`. No game file is in it:
//! the format is the one `host/audio_source.h` reads and `host/nn_audio.c` plays, written here from its offsets.
//!
//! A BWAV, as this writes it (little-endian):
//!
//! - `0x00`: `"BWAV"`, `0xfeff`, version 1 (u16), a CRC-32 of the samples (u32), 0 (u16: not a prefetch), channels (u16).
//! - `0x10`: per channel, 0x4c bytes: codec 1 (DSP-ADPCM, u16), pan (u16: 0 left, 1 right, 2 a mono file's one), rate
//!   (u32), samples (u32), the same again (u32), 8 coefficient pairs (16 x s16, Q11), the samples' offset (u32), the
//!   same again (u32), 1 (u32), the loop's end (u32: its last sample + 1, or `0xffffffff` for none), the loop's start
//!   (u32), the ADPCM context at the loop's start (or the first frame's when it does not loop): its header byte (u16)
//!   and two samples of history (s16, s16), 0 (u16).
//! - Then each channel's samples, on 0x40 boundaries: DSP-ADPCM, frames of 8 bytes for 14 samples (a header byte, the
//!   coefficient pair in bits 4-6 and the scale's exponent in 0-3, then 14 nibbles high first); the last frame as long
//!   as its samples need.
//!
//! It is 48 kHz: the caller resamples to it ([`resample`]).
//!
//! The DSP-ADPCM encoder, per channel:
//!
//! - **The coefficients**: each 14-sample frame's own best two-tap predictor (least squares over the frame, from the
//!   samples before it), the frames' predictors gathered into 7 pairs by k-means weighted by each frame's energy, and
//!   pair 0 kept at (0, 0) for silence and noise; Q11, as the decoder takes them.
//! - **A frame**: for each pair, the scale its residual needs and one either side, each encoded against the decoded
//!   history (as a decoder will run it), the nibble nearest the residual; the pair and scale whose decoded samples are
//!   nearest the frame's (least squares) win.

use crate::bin::{put_u16, put_u32};
use crate::crc::crc32;

/// The rate a BWAV is written at.
pub const RATE: u32 = 48_000;
/// Channels it writes at most.
pub const CHANNELS: usize = 2;
/// Samples a channel at most: 20 minutes at 48 kHz.
pub const MAX_FRAMES: usize = 48_000 * 60 * 20;

/// The file header's size, and where a channel's table starts.
pub const HEADER: usize = 0x10;
/// A channel's table's size.
pub const CHANNEL: usize = 0x4c;
const ALIGN: usize = 0x40;
const NO_LOOP: u32 = 0xFFFF_FFFF;

/// Why a BWAV is not written. Each message is the C's.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BwavError {
    /// Not 1 or 2 channels.
    #[error("{0} channels: a BWAV of 1 or 2 is written")]
    Channels(usize),
    /// No samples.
    #[error("no samples")]
    Empty,
    /// More than [`MAX_FRAMES`].
    #[error("{frames} samples: at most {MAX_FRAMES} (20 minutes at 48 kHz)")]
    TooLong {
        /// The samples a channel has.
        frames: usize,
    },
    /// A loop that starts at or past the last sample.
    #[error("the loop starts at sample {0}, past its end")]
    LoopPastEnd(usize),
    /// A rate of 0.
    #[error("a sound of 0 Hz")]
    Rate,
}

impl BwavError {
    /// A stable code for the kind of error, which never changes meaning.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            BwavError::Channels(_) => "bwav.channels",
            BwavError::Empty => "bwav.empty",
            BwavError::TooLong { .. } => "bwav.too_long",
            BwavError::LoopPastEnd(_) => "bwav.loop_past_end",
            BwavError::Rate => "bwav.rate",
        }
    }
}

fn clamp16(v: f64) -> i16 {
    if v >= 32767.0 {
        32767
    } else if v <= -32768.0 {
        -32768
    } else {
        // (lrint's rounding, as the C: to the nearest, ties to even; in range, so the cast is exact)
        v.round_ties_even() as i16
    }
}

fn checks(len: usize, channels: usize) -> Result<usize, BwavError> {
    if channels == 0 || channels > CHANNELS {
        return Err(BwavError::Channels(channels));
    }
    let frames = len / channels;
    if frames == 0 {
        return Err(BwavError::Empty);
    }
    if frames > MAX_FRAMES {
        return Err(BwavError::TooLong { frames });
    }
    Ok(frames)
}

/// PCM (interleaved 16-bit, 1 or 2 channels) at `rate` resampled to 48 kHz: Catmull-Rom between the samples; the same
/// samples when it is 48 kHz already. Refused: no samples, a rate of 0, or more than [`MAX_FRAMES`] once resampled.
pub fn resample(pcm: &[i16], channels: usize, rate: u32) -> Result<Vec<i16>, BwavError> {
    if channels == 0 || channels > CHANNELS {
        return Err(BwavError::Channels(channels));
    }
    let frames = pcm.len() / channels;
    if frames == 0 {
        return Err(BwavError::Empty);
    }
    if rate == 0 {
        return Err(BwavError::Rate);
    }
    if rate == RATE {
        checks(pcm.len(), channels)?;
        return Ok(pcm[..frames * channels].to_vec());
    }
    // (in f64: frames is at most a usize, the product far from its precision's end for any sound that fits)
    let n = (frames as f64 * f64::from(RATE) / f64::from(rate) + 0.5) as usize;
    if n == 0 {
        return Err(BwavError::Empty);
    }
    if n > MAX_FRAMES {
        return Err(BwavError::TooLong { frames: n });
    }
    let step = f64::from(rate) / f64::from(RATE);
    let last = frames - 1;
    let at = |k: i64, c: usize| -> f64 {
        let k = usize::try_from(k.max(0)).unwrap_or(0).min(last);
        f64::from(pcm[k * channels + c])
    };
    let mut out = Vec::with_capacity(n * channels);
    for j in 0..n {
        let t = j as f64 * step;
        let i = t as i64;
        let f = t - i as f64;
        for c in 0..channels {
            let (p0, p1, p2, p3) = (at(i - 1, c), at(i, c), at(i + 1, c), at(i + 2, c));
            let v =
                p1 + 0.5 * f * (p2 - p0 + f * (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3 + f * (3.0 * (p1 - p2) + p3 - p0)));
            out.push(clamp16(v));
        }
    }
    Ok(out)
}

/// The bytes of `n` samples of DSP-ADPCM (the last frame as long as its samples need).
#[must_use]
pub fn adpcm_bytes(n: usize) -> usize {
    let (whole, rest) = (n / 14, n % 14);
    whole * 8 + if rest > 0 { 1 + rest.div_ceil(2) } else { 0 }
}

/// A frame's predictor, and its weight (the frame's energy).
#[derive(Clone, Copy)]
struct Pred {
    c1: f64,
    c2: f64,
    w: f64,
}

/// One channel's samples, every `stride`-th from `pcm` (its first at index 0).
struct Lane<'a> {
    pcm: &'a [i16],
    stride: usize,
    n: usize,
}

impl Lane<'_> {
    fn at(&self, k: usize) -> i16 {
        self.pcm[k * self.stride]
    }
}

fn choose_coefs(x: &Lane<'_>) -> [i16; 16] {
    let mut coefs = [0i16; 16];
    let nf = x.n.div_ceil(14);
    let mut p: Vec<Pred> = Vec::with_capacity(nf);
    for f in 0..nf {
        let (mut r11, mut r22, mut r12, mut p1, mut p2, mut e) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        for k in f * 14..x.n.min(f * 14 + 14) {
            let s = f64::from(x.at(k));
            let s1 = if k > 0 { f64::from(x.at(k - 1)) } else { 0.0 };
            let s2 = if k > 1 { f64::from(x.at(k - 2)) } else { 0.0 };
            r11 += s1 * s1;
            r22 += s2 * s2;
            r12 += s1 * s2;
            p1 += s * s1;
            p2 += s * s2;
            e += s * s;
        }
        let det = r11 * r22 - r12 * r12;
        let (c1, c2) = if r11 > 0.0 && det > 1e-9 * r11 * r22 && det > 0.0 {
            ((p1 * r22 - p2 * r12) / det, (p2 * r11 - p1 * r12) / det)
        } else if r11 > 0.0 {
            (p1 / r11, 0.0)
        } else {
            continue;
        };
        // (a stable second-order predictor's range)
        p.push(Pred { c1: c1.clamp(-2.0, 2.0), c2: c2.clamp(-1.0, 0.999), w: e + 1.0 });
    }
    p.sort_by(|a, b| a.c1.total_cmp(&b.c1));
    let np = p.len();
    // (the start: spread over the predictors in the order of their first coefficient)
    let mut cent = [[0.0f64; 2]; 7];
    for (k, c) in cent.iter_mut().enumerate() {
        if np > 0 {
            let q = p[(np - 1) * (2 * k + 1) / 14];
            *c = [q.c1, q.c2];
        }
    }
    for _ in 0..24 {
        if np == 0 {
            break;
        }
        let mut sum = [[0.0f64; 3]; 7];
        for q in &p {
            let mut best = 0;
            let mut bd = f64::INFINITY;
            for (k, c) in cent.iter().enumerate() {
                let (d1, d2) = (q.c1 - c[0], q.c2 - c[1]);
                let d = d1 * d1 + d2 * d2;
                if d < bd {
                    bd = d;
                    best = k;
                }
            }
            sum[best][0] += q.c1 * q.w;
            sum[best][1] += q.c2 * q.w;
            sum[best][2] += q.w;
        }
        for (c, s) in cent.iter_mut().zip(&sum) {
            if s[2] > 0.0 {
                *c = [s[0] / s[2], s[1] / s[2]];
            }
        }
    }
    for (k, c) in cent.iter().enumerate() {
        coefs[2 * (k + 1)] = clamp16(c[0] * 2048.0);
        coefs[2 * (k + 1) + 1] = clamp16(c[1] * 2048.0);
    }
    coefs
}

/// The mixer's step (`host/nn_audio.c` `adpcm_sample`: the same sums): one sample from its nibble, the frame's scale and
/// pair, and the two samples decoded before it.
#[must_use]
pub fn adpcm_step(nibble: i32, scale: i32, c1: i32, c2: i32, h1: i16, h2: i16) -> i16 {
    // (in i64: a file's coefficients may be any s16, and the sums then pass i32's range; the mixer's i32 gives the
    // same for every coefficient this writes)
    let v = (i64::from(nibble) * i64::from(scale) * 2048
        + i64::from(c1) * i64::from(h1)
        + i64::from(c2) * i64::from(h2)
        + 1024)
        >> 11;
    v.clamp(-32768, 32767) as i16
}

/// `n` samples of DSP-ADPCM at `data` decoded as the mixer decodes them: from the history (0, 0), each frame's header
/// byte choosing its pair of `coefs` and its scale. Samples past `data`'s end decode as 0.
#[must_use]
pub fn adpcm_decode(data: &[u8], n: usize, coefs: &[i16; 16]) -> Vec<i16> {
    let (mut h1, mut h2) = (0i16, 0i16);
    (0..n)
        .map(|s| {
            let (frame, inside) = (s / 14, s % 14);
            let (Some(&header), Some(&byte)) = (data.get(frame * 8), data.get(frame * 8 + 1 + inside / 2)) else {
                return 0;
            };
            let mut nibble = i32::from(if inside % 2 == 1 { byte & 0xF } else { byte >> 4 });
            if nibble >= 8 {
                nibble -= 16;
            }
            let pair = usize::from((header >> 4) & 7);
            let v = adpcm_step(
                nibble,
                1 << (header & 0xF),
                i32::from(coefs[pair * 2]),
                i32::from(coefs[pair * 2 + 1]),
                h1,
                h2,
            );
            h2 = h1;
            h1 = v;
            v
        })
        .collect()
}

/// `m` samples encoded with one pair and one scale exponent from the history: their squared error, with the nibbles
/// and the decoded samples in `nib` and `dec`.
#[allow(clippy::too_many_arguments)]
fn try_frame(
    x: &[i16],
    c1: i32,
    c2: i32,
    sexp: u32,
    mut h1: i16,
    mut h2: i16,
    nib: &mut [i8; 14],
    dec: &mut [i16; 14],
) -> f64 {
    let scale = 1i32 << sexp;
    let mut err = 0.0;
    for (k, &s) in x.iter().enumerate() {
        let pred = (f64::from(c1) * f64::from(h1) + f64::from(c2) * f64::from(h2)) / 2048.0;
        let q = ((f64::from(s) - pred) / f64::from(scale)).round_ties_even().clamp(-8.0, 7.0) as i32;
        nib[k] = q as i8;
        dec[k] = adpcm_step(q, scale, c1, c2, h1, h2);
        let d = f64::from(s) - f64::from(dec[k]);
        err += d * d;
        h2 = h1;
        h1 = dec[k];
    }
    err
}

/// One channel encoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Encoded {
    /// Its 8 coefficient pairs, Q11.
    pub coefs: [i16; 16],
    /// Its frames: [`adpcm_bytes`] of its samples.
    pub bytes: Vec<u8>,
    /// What a decoder makes of them.
    pub decoded: Vec<i16>,
}

/// Channel `channel` of interleaved PCM of `channels` encoded: its coefficients chosen for it, each frame the pair and
/// the scale that decode closest to it.
#[must_use]
pub fn adpcm_encode(pcm: &[i16], channels: usize, channel: usize) -> Encoded {
    let channels = channels.max(1);
    let n = pcm.len() / channels;
    let lane =
        Lane { pcm: pcm.get(channel..).unwrap_or(&[]), stride: channels, n: if channel < channels { n } else { 0 } };
    let coefs = choose_coefs(&lane);
    let mut bytes = vec![0u8; adpcm_bytes(lane.n)];
    let mut decoded = vec![0i16; lane.n];
    let (mut h1, mut h2) = (0i16, 0i16);
    for f in 0..lane.n.div_ceil(14) {
        let m = (lane.n - f * 14).min(14);
        let mut x = [0i16; 14];
        for (k, s) in x.iter_mut().enumerate().take(m) {
            *s = lane.at(f * 14 + k);
        }
        let x = &x[..m];
        let mut best = f64::INFINITY;
        let (mut bp, mut bs) = (0usize, 0u32);
        let (mut bn, mut bd) = ([0i8; 14], [0i16; 14]);
        let (mut nib, mut dec) = ([0i8; 14], [0i16; 14]);
        for pr in 0..8 {
            let (c1, c2) = (i32::from(coefs[2 * pr]), i32::from(coefs[2 * pr + 1]));
            // (the scale the residual needs, from the samples as they are: its exponent, and one either side)
            let mut peak = 0.0f64;
            let (mut a1, mut a2) = (h1, h2);
            for &s in x {
                let r = (f64::from(s) - (f64::from(c1) * f64::from(a1) + f64::from(c2) * f64::from(a2)) / 2048.0).abs();
                peak = peak.max(r);
                a2 = a1;
                a1 = s;
            }
            let mut s0 = 0u32;
            while s0 < 12 && peak > 7.0 * f64::from(1u32 << s0) {
                s0 += 1;
            }
            for s in s0.saturating_sub(1)..=(s0 + 1).min(12) {
                let e = try_frame(x, c1, c2, s, h1, h2, &mut nib, &mut dec);
                if e < best {
                    best = e;
                    bp = pr;
                    bs = s;
                    bn = nib;
                    bd = dec;
                }
            }
        }
        let o = &mut bytes[f * 8..];
        o[0] = (bp << 4) as u8 | bs as u8;
        for k in 0..m {
            let v = (bn[k] as u8) & 0xF;
            if k % 2 == 1 {
                o[1 + k / 2] |= v;
            } else {
                o[1 + k / 2] = v << 4;
            }
        }
        decoded[f * 14..f * 14 + m].copy_from_slice(&bd[..m]);
        if m >= 2 {
            h1 = bd[m - 1];
            h2 = bd[m - 2];
        } else {
            h2 = h1;
            h1 = bd[0];
        }
    }
    Encoded { coefs, bytes, decoded }
}

fn align(v: usize) -> usize {
    v.div_ceil(ALIGN) * ALIGN
}

/// A BWAV of 48 kHz PCM (interleaved 16-bit, 1 or 2 channels): every channel DSP-ADPCM. `loop_start`: the sample its
/// loop goes back to (taken down to its frame's start, where the context is the frame's own history), or `None` (it
/// then plays once); a loop ends at the last sample.
pub fn write(pcm: &[i16], channels: usize, loop_start: Option<usize>) -> Result<Vec<u8>, BwavError> {
    let frames = checks(pcm.len(), channels)?;
    if let Some(l) = loop_start
        && l >= frames
    {
        return Err(BwavError::LoopPastEnd(l));
    }
    let loop_start = loop_start.map(|l| l - l % 14);
    let data = adpcm_bytes(frames);
    let mut at = [0usize; CHANNELS];
    at[0] = align(HEADER + channels * CHANNEL);
    for c in 1..channels {
        at[c] = align(at[c - 1] + data);
    }
    let total = at[channels - 1] + data;
    let mut b = vec![0u8; total];
    b[..4].copy_from_slice(b"BWAV");
    put_u16(&mut b, 4, 0xFEFF);
    put_u16(&mut b, 6, 1);
    put_u16(&mut b, 0x0c, 0);
    put_u16(&mut b, 0x0e, channels as u16);
    // (frames is at most MAX_FRAMES, the offsets a few hundred MB at most: each fits a u32)
    let n32 = frames as u32;
    for c in 0..channels {
        let e = adpcm_encode(pcm, channels, c);
        b[at[c]..at[c] + data].copy_from_slice(&e.bytes);
        let h = HEADER + c * CHANNEL;
        put_u16(&mut b, h, 1);
        put_u16(&mut b, h + 2, if channels == 1 { 2 } else { c as u16 });
        put_u32(&mut b, h + 4, RATE);
        put_u32(&mut b, h + 8, n32);
        put_u32(&mut b, h + 0x0c, n32);
        for (k, v) in e.coefs.iter().enumerate() {
            put_u16(&mut b, h + 0x10 + 2 * k, *v as u16);
        }
        put_u32(&mut b, h + 0x30, at[c] as u32);
        put_u32(&mut b, h + 0x34, at[c] as u32);
        put_u32(&mut b, h + 0x38, 1);
        let ls = loop_start.unwrap_or(0);
        put_u32(&mut b, h + 0x3c, if loop_start.is_some() { n32 } else { NO_LOOP });
        put_u32(&mut b, h + 0x40, ls as u32);
        let ps = u16::from(b[at[c] + ls / 14 * 8]);
        put_u16(&mut b, h + 0x44, ps);
        put_u16(&mut b, h + 0x46, if ls > 0 { e.decoded[ls - 1] as u16 } else { 0 });
        put_u16(&mut b, h + 0x48, if ls > 1 { e.decoded[ls - 2] as u16 } else { 0 });
    }
    let crc = crc32(&b[at[0]..]);
    put_u32(&mut b, 8, crc);
    Ok(b)
}

/// One channel's table of a BWAV, as `host/audio_source.h` reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Channel {
    /// Its codec (1: DSP-ADPCM).
    pub codec: u16,
    /// Its pan (0 left, 1 right, 2 a mono file's one).
    pub pan: u16,
    /// Its rate.
    pub rate: u32,
    /// Its samples.
    pub samples: u32,
    /// Its coefficient pairs.
    pub coefs: [i16; 16],
    /// Where its samples start in the file.
    pub offset: u32,
    /// Its loop's end (`0xffffffff`: none).
    pub loop_end: u32,
    /// Its loop's start.
    pub loop_start: u32,
    /// The ADPCM context at the loop's start: the frame's header byte, and the two samples before it.
    pub loop_ps: u16,
    /// The sample before the loop's start.
    pub loop_h1: i16,
    /// The one before that.
    pub loop_h2: i16,
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// A BWAV's channels when `b` starts one with 1 to 8 channels and room for their tables.
#[must_use]
pub fn channels(b: &[u8]) -> Option<usize> {
    if b.len() < HEADER || &b[..4] != b"BWAV" || u16_at(b, 4) != 0xFEFF {
        return None;
    }
    let n = usize::from(u16_at(b, 0x0e));
    ((1..=8).contains(&n) && b.len() >= HEADER + n * CHANNEL).then_some(n)
}

/// Whether a BWAV is a prefetch (a stream's first part, kept in a sound archive), not a whole stream.
#[must_use]
pub fn is_prefetch(b: &[u8]) -> bool {
    b.len() >= HEADER && u16_at(b, 0x0c) != 0
}

/// The CRC its header holds.
#[must_use]
pub fn crc_of(b: &[u8]) -> Option<u32> {
    channels(b).map(|_| u32_at(b, 8))
}

/// Channel `ch`'s table, `None` when `b` is no BWAV or has no such channel.
#[must_use]
pub fn channel(b: &[u8], ch: usize) -> Option<Channel> {
    if ch >= channels(b)? {
        return None;
    }
    let h = HEADER + ch * CHANNEL;
    let mut coefs = [0i16; 16];
    for (k, c) in coefs.iter_mut().enumerate() {
        *c = u16_at(b, h + 0x10 + 2 * k) as i16;
    }
    Some(Channel {
        codec: u16_at(b, h),
        pan: u16_at(b, h + 2),
        rate: u32_at(b, h + 4),
        samples: u32_at(b, h + 8),
        coefs,
        offset: u32_at(b, h + 0x30),
        loop_end: u32_at(b, h + 0x3c),
        loop_start: u32_at(b, h + 0x40),
        loop_ps: u16_at(b, h + 0x44),
        loop_h1: u16_at(b, h + 0x46) as i16,
        loop_h2: u16_at(b, h + 0x48) as i16,
    })
}

/// What a stream of the game's a sound replaces is, from its header: its channels, and whether it loops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stream {
    /// 1 or 2.
    pub channels: usize,
    /// It loops.
    pub loops: bool,
}

/// The game's stream `head` starts (its first bytes; 0x200 is enough for 2 channels): `Err` with why it is not one a
/// sound replaces (only a stream of 1 or 2 channels of DSP-ADPCM is).
pub fn stream(game: &str, head: &[u8]) -> Result<Stream, String> {
    let c = channel(head, 0)
        .filter(|_| !is_prefetch(head))
        .ok_or_else(|| format!("the game's {game} is not a stream's BWAV"))?;
    let n = channels(head).unwrap_or(0);
    if n > CHANNELS || c.codec != 1 {
        return Err(format!(
            "the game's {game} is {n} channels of codec {}: only a stream of 1 or 2 channels of DSP-ADPCM is replaced yet",
            c.codec
        ));
    }
    Ok(Stream { channels: n, loops: c.loop_end != NO_LOOP })
}

/// A mod's sound (interleaved 16-bit PCM of `channels` at `rate`) made the game's stream: its channels made the
/// stream's (a mono sound to both sides of a stereo stream, a stereo one to mono as their mean), resampled to 48 kHz,
/// written a BWAV looping as `how` says: `"game"` as the game's stream does (from its start), `"none"`, or the sample
/// it loops back to.
pub fn from_sound(pcm: &[i16], channels: usize, rate: u32, stream: Stream, how: &str) -> Result<Vec<u8>, String> {
    if channels == 0 || channels > CHANNELS {
        return Err(BwavError::Channels(channels).to_string());
    }
    let frames = pcm.len() / channels;
    let to = stream.channels;
    let mut mixed = Vec::with_capacity(frames * to);
    for i in 0..frames {
        let s = &pcm[i * channels..(i + 1) * channels];
        match (channels, to) {
            (a, b) if a == b => mixed.extend_from_slice(s),
            (1, 2) => mixed.extend_from_slice(&[s[0], s[0]]),
            _ => mixed.push(((i32::from(s[0]) + i32::from(s[1])) / 2) as i16),
        }
    }
    let at48 = resample(&mixed, to, rate).map_err(|e| e.to_string())?;
    let start = match how {
        "game" => stream.loops.then_some(0),
        "none" => None,
        n => Some(n.parse::<usize>().map_err(|_| format!("a sound's loop is \"game\", \"none\" or a sample: {n}"))?),
    };
    write(&at48, to, start).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests;
