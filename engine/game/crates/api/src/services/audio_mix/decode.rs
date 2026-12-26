//! A sound's samples as the mixer keeps them ([`Pcm`]: 16-bit, 1 or 2 channels, at the file's own rate), and the WAV
//! reader (`audio_mix.c`'s, ported). Ogg Vorbis is the host's ([`super::super::host::AudioDecode`]).

use std::sync::Arc;

/// The lowest rate a sound's file may have.
pub const RATE_MIN: u32 = 8000;
/// The highest.
pub const RATE_MAX: u32 = 192_000;

/// A decoded sound: interleaved 16-bit samples, 1 or 2 channels, at its file's own rate (the mixer resamples it once,
/// with the voice's pitch).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pcm {
    /// The frames, interleaved.
    pub samples: Arc<[i16]>,
    /// 1 or 2.
    pub channels: u8,
    /// Its rate, Hz ([`RATE_MIN`] to [`RATE_MAX`]).
    pub rate: u32,
}

impl Pcm {
    /// Its frames.
    #[must_use]
    pub fn frames(&self) -> usize {
        self.samples.len() / usize::from(self.channels.max(1))
    }

    /// The memory it holds, counted against its mod.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.samples.len() * 2
    }

    /// Its length in seconds.
    #[must_use]
    pub fn seconds(&self) -> f64 {
        if self.rate == 0 { 0.0 } else { self.frames() as f64 / f64::from(self.rate) }
    }
}

/// A sample, -1 to 1, as a 16-bit one (rounded to the nearest, a NaN 0, held to the range).
#[must_use]
pub fn to16(x: f32) -> i16 {
    let x = x * 32767.0;
    if x.is_nan() {
        return 0;
    }
    x.clamp(-32768.0, 32767.0).round_ties_even() as i16
}

/// The -3 dB gain of the mix-down: 0.7071, as the C had it (a hair under 1/sqrt(2)).
#[allow(clippy::approx_constant, reason = "the C's 0.7071; FRAC_1_SQRT_2 would change the mixed samples")]
const MINUS_3_DB: f32 = 0.7071;

/// A WAV frame of more than two channels down to the two kept, in WAV's order (left, right, centre, LFE, then the
/// others alternating): even channels to the left, odd to the right, the others past the first two at -3 dB, the
/// third (a 5.1's centre) to both at -3 dB, the fourth (its LFE) left out when there are 6 or more.
#[must_use]
pub fn wav_down_to_two(frame: &[f32]) -> (f32, f32) {
    let n = frame.len();
    let (mut l, mut r) = (0.0, 0.0);
    for (c, x) in frame.iter().enumerate() {
        if c == 3 && n >= 6 {
            continue;
        }
        if c == 2 && n >= 3 {
            l += x * MINUS_3_DB;
            r += x * MINUS_3_DB;
            continue;
        }
        let g = if c < 2 { 1.0 } else { MINUS_3_DB };
        if c & 1 == 1 {
            r += x * g;
        } else {
            l += x * g;
        }
    }
    (l, r)
}

fn le16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// One sample of a WAV frame as -1 to 1.
fn wav_sample(p: &[u8], bits: u16, float: bool) -> f32 {
    if float {
        let f = f32::from_le_bytes([p[0], p[1], p[2], p[3]]);
        return if (-4.0..=4.0).contains(&f) { f } else { 0.0 };
    }
    match bits {
        8 => (f32::from(p[0]) - 128.0) / 128.0,
        16 => f32::from(i16::from_le_bytes([p[0], p[1]])) / 32768.0,
        24 => (i32::from_le_bytes([0, p[0], p[1], p[2]]) >> 8) as f32 / 8_388_608.0,
        _ => (f64::from(i32::from_le_bytes([p[0], p[1], p[2], p[3]])) / 2_147_483_648.0) as f32,
    }
}

/// A WAV file (PCM 8, 16, 24 or 32 bits, 32-bit float; `WAVE_FORMAT_EXTENSIBLE` of those; 1 to 8 channels, more than 2
/// mixed down to 2) decoded, or why not. A result of more than `max_bytes` is refused before it is made.
pub fn decode_wav(d: &[u8], max_bytes: usize) -> Result<Pcm, String> {
    if d.len() < 12 || d.get(0..4) != Some(b"RIFF") || d.get(8..12) != Some(b"WAVE") {
        return Err("not a WAV file (no WAVE header)".into());
    }
    let (mut fmt, mut data): (Option<&[u8]>, Option<&[u8]>) = (None, None);
    let mut at = 12usize;
    while at + 8 <= d.len() {
        let n = le32(d, at + 4).unwrap_or(0) as usize;
        let body = at + 8;
        // (a chunk cut short: what is there)
        let have = &d[body..body + n.min(d.len() - body)];
        match &d[at..at + 4] {
            b"fmt " if fmt.is_none() => fmt = Some(have),
            b"data" if data.is_none() => data = Some(have),
            _ => {}
        }
        if n > d.len() - body {
            break;
        }
        at = body + n + (n & 1);
    }
    let fmt = fmt.filter(|f| f.len() >= 16).ok_or("a WAV file with no format chunk")?;
    let data = data.ok_or("a WAV file with no data chunk")?;
    let short = || "a WAV file whose format chunk is cut short".to_owned();
    let mut tag = le16(fmt, 0).ok_or_else(short)?;
    let channels = le16(fmt, 2).ok_or_else(short)?;
    let rate = le32(fmt, 4).ok_or_else(short)?;
    let align = usize::from(le16(fmt, 12).ok_or_else(short)?);
    let bits = le16(fmt, 14).ok_or_else(short)?;
    if tag == 0xFFFE {
        // (WAVE_FORMAT_EXTENSIBLE: the sub format's first two bytes are the tag)
        tag =
            le16(fmt, 24).filter(|_| fmt.len() >= 40).ok_or("a WAV file whose extensible format chunk is cut short")?;
    }
    let float = tag == 3;
    if tag != 1 && tag != 3 {
        return Err(format!(
            "a WAV file of format {tag}: only PCM (1) and 32-bit float (3) are read (not ADPCM, not mp3)"
        ));
    }
    let bits_ok = if float { bits == 32 } else { matches!(bits, 8 | 16 | 24 | 32) };
    if !bits_ok {
        let kind = if float { "float" } else { "PCM" };
        return Err(format!("a WAV file of {bits}-bit {kind} samples: 8, 16, 24 or 32-bit PCM, or 32-bit float"));
    }
    if !(1..=8).contains(&channels) {
        return Err(format!("a WAV file of {channels} channels: 1 to 8"));
    }
    if !(RATE_MIN..=RATE_MAX).contains(&rate) {
        return Err(format!("a WAV file at {rate} Hz: {RATE_MIN} to {RATE_MAX}"));
    }
    let channels = usize::from(channels);
    let width = usize::from(bits / 8);
    if align != width * channels {
        return Err(format!("a WAV file whose block align ({align}) is not its frame's size"));
    }
    let keep = channels.min(2);
    let frames = data.len() / align;
    if frames == 0 {
        return Err("a WAV file with no samples".into());
    }
    let size = frames.saturating_mul(keep * 2);
    if size > max_bytes {
        return Err(format!("it decodes to {size} bytes, more than the {max_bytes} the mod has left"));
    }
    let mut s = Vec::with_capacity(frames * keep);
    let mut frame = [0f32; 8];
    for f in data.chunks_exact(align) {
        for (c, x) in frame.iter_mut().take(channels).enumerate() {
            *x = wav_sample(&f[c * width..], bits, float);
        }
        match channels {
            1 => s.push(to16(frame[0])),
            2 => s.extend([to16(frame[0]), to16(frame[1])]),
            _ => {
                let (l, r) = wav_down_to_two(&frame[..channels]);
                s.extend([to16(l), to16(r)]);
            }
        }
    }
    Ok(Pcm { samples: s.into(), channels: keep as u8, rate })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A 16-bit PCM WAV file of `channels` at `rate`.
    pub(crate) fn wav16(rate: u32, channels: u16, samples: &[i16]) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + samples.len() as u32 * 2).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&channels.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * 2 * u32::from(channels)).to_le_bytes());
        b.extend_from_slice(&(2 * channels).to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&(samples.len() as u32 * 2).to_le_bytes());
        for s in samples {
            b.extend_from_slice(&s.to_le_bytes());
        }
        b
    }

    #[test]
    fn a_mono_wav_keeps_its_channel_and_its_rate() {
        let p = decode_wav(&wav16(22_050, 1, &[16384, -16384, 0]), 1 << 20).unwrap();
        assert_eq!((p.channels, p.rate, p.frames()), (1, 22_050, 3));
        assert_eq!(&p.samples[..], &[16384, -16384, 0]);
        assert_eq!(p.bytes(), 6);
    }

    #[test]
    fn a_six_channel_wav_is_mixed_down_without_its_lfe() {
        // (left, right, centre, LFE, rear left, rear right)
        let p = decode_wav(&wav16(48_000, 6, &[0, 0, 0, 32767, 0, 0]), 1 << 20).unwrap();
        assert_eq!(&p.samples[..], &[0, 0], "the LFE is left out");
        let p = decode_wav(&wav16(48_000, 6, &[0, 0, 16384, 0, 0, 0]), 1 << 20).unwrap();
        assert_eq!(p.samples[0], p.samples[1], "the centre goes to both");
        assert!((i32::from(p.samples[0]) - 11585).abs() < 3);
    }

    #[test]
    fn what_no_mod_s_sound_is_is_refused_with_why() {
        assert!(decode_wav(b"nope", 1 << 20).is_err());
        assert!(decode_wav(&wav16(4000, 1, &[0; 4]), 1 << 20).unwrap_err().contains("4000 Hz"));
        assert!(decode_wav(&wav16(48_000, 1, &[0; 100]), 100).unwrap_err().contains("more than the 100"));
        assert!(decode_wav(&wav16(48_000, 1, &[]), 1 << 20).unwrap_err().contains("no samples"));
    }

    #[test]
    fn samples_round_and_hold_to_sixteen_bits() {
        assert_eq!(to16(1.0), 32767);
        assert_eq!(to16(-2.0), -32768);
        assert_eq!(to16(f32::NAN), 0);
        assert_eq!(to16(0.5), 16384);
    }
}
