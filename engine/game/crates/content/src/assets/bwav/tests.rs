//! The BWAV writer, game-free (ported from tests/bwav_write_test.c): files of made-up sound (a sweep, a chord with
//! noise, silence, a click, a full-scale square, files of 1 to 15 samples) read back as `host/audio_source.h` reads them
//! (the header, each channel's table, the samples led back to their header as the mixer finds a wave's) and decoded
//! with the mixer's DSP-ADPCM step: the encoder's own decode bit for bit, the input within ADPCM's error (over 30 dB
//! for music-like sound, 18 dB for noise, silence exact), the last frame as long as its samples need, a loop's end,
//! start and context, the CRC of the samples, the resampling to 48 kHz.

use super::*;
use std::f64::consts::PI;

/// The same every run, in (-1, 1).
struct Noise(u32);
impl Noise {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        f64::from(self.0 >> 8) / f64::from(1u32 << 23) - 1.0
    }
}

fn s16(v: f64) -> i16 {
    clamp16(v)
}

/// `host/audio_source.h`'s audio_source_find: from a channel's samples back, on 0x40 steps, to the nearest header
/// whose channel starts there: how far back it is.
fn find_header(b: &[u8], samples: usize) -> Option<usize> {
    let mut back = ALIGN * 2;
    while back <= samples.min(0x10000) {
        let h = &b[samples - back..];
        if let Some(n) = channels(&h[..back]) {
            return (0..n).any(|ch| u32_at(h, HEADER + ch * CHANNEL + 0x30) as usize == back).then_some(back);
        }
        back += ALIGN;
    }
    None
}

/// `pcm` (48 kHz, interleaved) written and read back, checked: each channel's signal-to-noise ratio, and the largest
/// error of a sample.
fn round_trip(what: &str, pcm: &[i16], channels_: usize, lp: Option<usize>) -> (Vec<f64>, i32) {
    let frames = pcm.len() / channels_;
    let b = write(pcm, channels_, lp).unwrap_or_else(|e| panic!("{what}: written: {e}"));
    assert_eq!(channels(&b), Some(channels_), "{what}: a BWAV of {channels_} channels");
    assert!(u16_at(&b, 6) == 1 && !is_prefetch(&b), "{what}: version 1, not a prefetch");
    let data = adpcm_bytes(frames);
    let cs: Vec<Channel> = (0..channels_).map(|ch| channel(&b, ch).expect("its table")).collect();
    for (ch, c) in cs.iter().enumerate() {
        assert!(c.codec == 1 && c.rate == 48_000 && c.samples as usize == frames, "{what}: channel {ch}: {c:?}");
        assert_eq!(c.pan, if channels_ == 1 { 2 } else { ch as u16 }, "{what}: channel {ch}'s pan");
        let o = c.offset as usize;
        assert!(
            o.is_multiple_of(0x40) && o >= HEADER + channels_ * CHANNEL && o + data <= b.len(),
            "{what}: channel {ch}'s samples at {o:#x}, on 0x40, after the tables and inside the file"
        );
        let h = HEADER + ch * CHANNEL;
        assert!(
            u32_at(&b, h + 0x34) == c.offset && u32_at(&b, h + 0x0c) == c.samples && u32_at(&b, h + 0x38) == 1,
            "{what}: channel {ch}'s second copies"
        );
        // (as far back as the mixer looks: a later channel of a long stream is past it)
        if o <= 0x10000 {
            assert_eq!(find_header(&b, o), Some(o), "{what}: channel {ch}'s samples lead back to their header");
        }
        match lp {
            Some(l) => assert!(
                c.loop_end as usize == frames && c.loop_start as usize == l - l % 14,
                "{what}: the loop {} to {}",
                c.loop_start,
                c.loop_end
            ),
            None => assert!(c.loop_end == NO_LOOP && c.loop_start == 0, "{what}: no loop"),
        }
    }
    assert_eq!(b.len(), cs[channels_ - 1].offset as usize + data, "{what}: the file ends with its last frame");
    assert_eq!(crc_of(&b), Some(crate::crc::crc32(&b[cs[0].offset as usize..])), "{what}: the CRC of the samples");
    let (mut snr, mut worst) = (Vec::new(), 0);
    for (ch, c) in cs.iter().enumerate() {
        let o = c.offset as usize;
        let dec = adpcm_decode(&b[o..o + data], frames, &c.coefs);
        // (the encoder's own decode is what a decoder makes of it)
        let again = adpcm_encode(pcm, channels_, ch);
        assert!(again.bytes == b[o..o + data] && again.coefs == c.coefs, "{what}: channel {ch}: the same encode");
        assert_eq!(dec, again.decoded, "{what}: channel {ch}: decoded as the encoder decoded it");
        let (mut sig, mut err) = (0.0, 0.0);
        for (i, &d) in dec.iter().enumerate() {
            let x = f64::from(pcm[i * channels_ + ch]);
            let e = x - f64::from(d);
            sig += x * x;
            err += e * e;
            worst = worst.max(e.abs() as i32);
        }
        snr.push(match (sig == 0.0, err == 0.0) {
            (_, true) => 999.0,
            (true, false) => -999.0,
            _ => 10.0 * (sig / err).log10(),
        });
        // (the context at the loop's start: its frame's header byte, the two samples decoded before it; or the first
        // frame's)
        let ls = lp.map_or(0, |l| l - l % 14);
        assert!(
            c.loop_ps == u16::from(b[o + ls / 14 * 8])
                && c.loop_h1 == if ls > 0 { dec[ls - 1] } else { 0 }
                && c.loop_h2 == if ls > 1 { dec[ls - 2] } else { 0 },
            "{what}: channel {ch}: the loop's context"
        );
    }
    (snr, worst)
}

const N: usize = 48_000 * 3 + 5; // (3 s and 5 samples: a last frame of 5)

#[test]
fn a_sweep_and_a_chord_in_stereo_loop_within_adpcm_error() {
    let mut pcm = vec![0i16; N * 2];
    let mut ph = 0.0;
    for i in 0..N {
        let t = i as f64 / 48_000.0;
        ph += 2.0 * PI * 100.0 * 80f64.powf(t / 3.0) / 48_000.0;
        pcm[2 * i] = s16(12_000.0 * ph.sin());
        pcm[2 * i + 1] = s16(6000.0
            * ((2.0 * PI * 220.0 * t).sin() + (2.0 * PI * 277.2 * t).sin() + (2.0 * PI * 329.6 * t).sin())
            / 1.5);
    }
    let (snr, _) = round_trip("sweep and chord", &pcm, 2, Some(48_000 * 3 / 2 + 3));
    assert!(snr[0] > 30.0 && snr[1] > 30.0, "sweep and chord: {snr:?} dB");
}

#[test]
fn mono_a_chord_with_noise_then_silence_then_a_click() {
    let mut noise = Noise(12345);
    let pcm: Vec<i16> = (0..N)
        .map(|i| {
            let t = i as f64 / 48_000.0;
            if i < 48_000 * 2 {
                s16(8000.0 * (2.0 * PI * 440.0 * t).sin()
                    + 4000.0 * (2.0 * PI * 660.0 * t).sin()
                    + 600.0 * noise.next())
            } else if i == 48_000 * 5 / 2 {
                20_000
            } else {
                0
            }
        })
        .collect();
    let (snr, _) = round_trip("mono", &pcm, 1, None);
    assert!(snr[0] > 30.0, "a chord with noise, then silence: {} dB", snr[0]);
    let b = write(&pcm, 1, None).unwrap();
    let c = channel(&b, 0).unwrap();
    let dec = adpcm_decode(&b[c.offset as usize..], N, &c.coefs);
    assert!(dec[48_000 * 2 + 4800..48_000 * 5 / 2 - 14].iter().all(|&s| s == 0), "the silence is silent");
}

#[test]
fn noise_and_a_full_scale_square() {
    let mut noise = Noise(12345);
    let pcm: Vec<i16> = (0..N).map(|_| s16(9000.0 * noise.next())).collect();
    let (snr, _) = round_trip("noise", &pcm, 1, Some(0));
    assert!(snr[0] > 18.0, "noise: {} dB", snr[0]);
    let pcm: Vec<i16> = (0..N).map(|i| if (i / 60) % 2 == 1 { 32767 } else { -32768 }).collect();
    let (snr, _) = round_trip("square", &pcm, 1, None);
    assert!(snr[0] > 15.0, "a full-scale square: {} dB", snr[0]);
}

#[test]
fn short_files_have_a_last_frame_as_long_as_its_samples() {
    for n in [1usize, 13, 14, 15] {
        let pcm: Vec<i16> = (0..n).map(|i| s16(10_000.0 * (i as f64).sin())).collect();
        round_trip(&format!("{n} samples"), &pcm, 1, None);
    }
    assert_eq!(adpcm_bytes(1), 2);
    assert_eq!(adpcm_bytes(14), 8);
    assert_eq!(adpcm_bytes(15), 10);
}

#[test]
fn refused_three_channels_no_samples_and_a_loop_past_the_end() {
    let pcm = vec![0i16; 300];
    assert_eq!(write(&pcm, 3, None).unwrap_err().to_string(), "3 channels: a BWAV of 1 or 2 is written");
    assert_eq!(write(&[], 1, None).unwrap_err(), BwavError::Empty);
    assert!(write(&pcm[..100], 1, Some(100)).unwrap_err().to_string().contains("past its end"));
}

#[test]
fn resampling_to_48_khz() {
    let pcm: Vec<i16> = (0..24_000)
        .flat_map(|i| {
            let v = s16(10_000.0 * (2.0 * PI * 300.0 * f64::from(i) / 24_000.0).sin());
            [v, v]
        })
        .collect();
    let up = resample(&pcm, 2, 24_000).unwrap();
    assert_eq!(up.len(), 48_000 * 2, "24 kHz to 48 kHz: twice the frames");
    let mut e = 0.0f64;
    for i in 4..48_000 - 4 {
        let want = 10_000.0 * (2.0 * PI * 300.0 * i as f64 / 48_000.0).sin();
        e = e.max((f64::from(up[2 * i]) - want).abs() + (f64::from(up[2 * i + 1]) - want).abs());
    }
    assert!(e < 60.0, "a 300 Hz sine through the resampler: {e:.1} off at most");
    assert_eq!(resample(&pcm[..2000], 2, 48_000).unwrap(), pcm[..2000], "48 kHz as it is");
}

#[test]
fn a_sound_made_the_games_stream() {
    let mono: Vec<i16> = (0..4800).map(|i| s16(5000.0 * (f64::from(i) / 10.0).sin())).collect();
    let stereo = Stream { channels: 2, loops: true };
    let b = from_sound(&mono, 1, 48_000, stereo, "game").unwrap();
    assert_eq!(channels(&b), Some(2), "a mono sound on both sides of a stereo stream");
    assert_eq!(channel(&b, 0).unwrap().loop_start, 0, "\"game\": it loops as the game's does, from its start");
    let b = from_sound(&mono, 1, 24_000, Stream { channels: 1, loops: true }, "none").unwrap();
    assert_eq!(channel(&b, 0).unwrap().samples, 9600, "resampled");
    assert_eq!(channel(&b, 0).unwrap().loop_end, NO_LOOP);
    let b = from_sound(&mono, 1, 48_000, Stream { channels: 1, loops: false }, "100").unwrap();
    assert_eq!(channel(&b, 0).unwrap().loop_start, 98, "on its frame's start");
    assert!(from_sound(&mono, 1, 48_000, stereo, "soon").is_err());
    // (the game's stream read from its header)
    assert_eq!(stream("a.bwav", &b), Ok(Stream { channels: 1, loops: true }));
    assert!(stream("a.bwav", b"BWAV").is_err());
}

/// The mixer decodes DSP-ADPCM with the sums [`adpcm_step`] makes: `host/nn_audio.c`'s `adpcm_sample`, read as text.
#[test]
fn the_mixer_decodes_with_the_same_step() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../host/nn_audio.c");
    let Ok(src) = std::fs::read_to_string(&root) else { return };
    assert!(
        src.contains("int32_t val = ((nibble * scale) << 11) + c1 * v->yn1 + c2 * v->yn2;")
            && src.contains("val = (val + 1024) >> 11;"),
        "host/nn_audio.c's adpcm_sample no longer sums as adpcm_step does: the writer's check would not read its files \
         as the mixer does"
    );
}
