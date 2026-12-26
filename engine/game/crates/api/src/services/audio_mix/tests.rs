//! The mixer with its decoding thread: WAV sounds made here, streams from a fake decoder of constant samples (the
//! Ogg decoder is `longshot-game`'s, tested there over its own fixtures).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::decode::tests::wav16;
use super::*;

/// Until the decoding thread has nothing to do and every ring is topped up.
fn settle(m: &Mixer) {
    let end = Instant::now() + Duration::from_secs(10);
    while !(m.idle() && m.streams_settled()) {
        assert!(Instant::now() < end, "the decoding thread did not settle");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// One audio frame of `n` silent stereo frames mixed.
fn block(m: &Mixer, n: usize) -> Vec<i16> {
    let mut pcm = vec![0i16; n * 2];
    m.mix(&mut pcm, 2);
    pcm
}

fn wav(m: &Mixer, owner: &str, rate: u32, samples: &[i16]) -> u64 {
    let id = m.load(owner, "a.wav", 1.0, Ok(wav16(rate, 1, samples)), Codec::Whole(None)).unwrap();
    settle(m);
    id
}

/// A stream of a constant sample, of `frames` frames.
struct Fake {
    info: StreamInfo,
    at: u64,
    value: i16,
}

impl StreamDecoder for Fake {
    fn info(&self) -> StreamInfo {
        self.info
    }

    fn read(&mut self, out: &mut Vec<i16>, frames: usize) -> Result<usize, String> {
        let left = self.info.frames.unwrap_or(u64::MAX) - self.at;
        let n = left.min(frames as u64) as usize;
        out.extend(std::iter::repeat_n(self.value, n * usize::from(self.info.channels)));
        self.at += n as u64;
        Ok(n)
    }

    fn rewind(&mut self) -> Result<(), String> {
        self.at = 0;
        Ok(())
    }
}

struct FakeOpener {
    info: StreamInfo,
    value: i16,
    opened: AtomicUsize,
}

impl AudioStreams for FakeOpener {
    fn open(&self, _file: Arc<[u8]>) -> Result<Box<dyn StreamDecoder>, String> {
        self.opened.fetch_add(1, Ordering::Relaxed);
        Ok(Box::new(Fake { info: self.info, at: 0, value: self.value }))
    }
}

const FILE: &[u8] = b"OggS and a hundred bytes of a file the fake decoder does not read..........................";

fn stream(m: &Mixer, owner: &str, rate: u32, frames: u64, value: i16) -> u64 {
    let info = StreamInfo { channels: 1, rate, frames: Some(frames) };
    let opener: Arc<dyn AudioStreams> = Arc::new(FakeOpener { info, value, opened: AtomicUsize::new(0) });
    let id = m.load(owner, "music.ogg", 1.0, Ok(FILE.to_vec()), Codec::Stream(Some(opener))).unwrap();
    settle(m);
    id
}

#[test]
fn no_voice_leaves_the_games_frames_as_they_are() {
    let m = Mixer::default();
    let mut pcm = [100i16, -100, 7, 8];
    m.mix(&mut pcm, 2);
    assert_eq!(pcm, [100, -100, 7, 8]);
    assert!(m.groups_frame(240).is_none());
    m.group_set(0, 0.5, 0.0);
    let (_, end) = m.groups_frame(240).unwrap();
    assert!((end[0] - 0.5).abs() < 1e-6);
}

#[test]
fn a_sound_at_half_the_rate_plays_twice_as_long_at_its_level() {
    let m = Mixer::default();
    let s = wav(&m, "a/mod", 24_000, &[16384; 480]);
    assert_eq!(m.sound_state(s), Some(SoundState::Ready { seconds: Some(0.02) }));
    assert_eq!(m.usage("a/mod"), (1, 0, 960), "16-bit mono: 2 bytes a frame");
    let v = m.play(s, Play::default()).unwrap();
    // (mono in the middle: equal power, 1 on each side; 480 frames at 24 kHz are 960 at 48 kHz)
    for _ in 0..4 {
        let out = block(&m, 240);
        assert!(out.iter().all(|x| *x == 16384), "{:?}", &out[..4]);
        assert!(m.playing(v));
    }
    assert!(block(&m, 240).iter().all(|x| *x == 0));
    assert!(!m.playing(v), "it ended at its sound's end");
}

#[test]
fn a_change_of_volume_is_ramped_over_the_next_frame() {
    let m = Mixer::default();
    let s = wav(&m, "a/mod", 48_000, &[16384; 4800]);
    let v = m.play(s, Play::default()).unwrap();
    block(&m, 240);
    assert!(m.voice_set(v, VoiceSet::Volume(0.0)));
    let out = block(&m, 240);
    let left: Vec<i16> = out.iter().step_by(2).copied().collect();
    assert!(left[0] > 16000 && left[0] < 16384, "it starts where it was: {}", left[0]);
    assert!(left.windows(2).all(|w| w[1] <= w[0]), "and falls");
    assert_eq!(left[239], 0, "to the new level at the frame's end");
    assert!(block(&m, 240).iter().all(|x| *x == 0));
}

#[test]
fn a_stopped_voice_fades_out_over_one_frame() {
    let m = Mixer::default();
    let s = wav(&m, "a/mod", 48_000, &[16384; 4800]);
    let v = m.play(s, Play::default()).unwrap();
    block(&m, 240);
    assert!(m.stop(v));
    assert!(!m.playing(v), "it has ended for the API at once");
    let out = block(&m, 240);
    assert!(out[0] > 0 && out[478] == 0, "faded, not cut: {} to {}", out[0], out[478]);
    assert!(!m.stop(v));
}

#[test]
fn what_cannot_be_played_fails_with_why_and_its_voices_have_ended() {
    let m = Mixer::default();
    let s = m.load("a/mod", "gone.wav", 1.0, Err("no such file".into()), Codec::Whole(None)).unwrap();
    let t = m.load("a/mod", "a.ogg", 1.0, Ok(b"OggS....".to_vec()), Codec::Whole(None)).unwrap();
    let u = m.load("a/mod", "a.wav", 1.0, Ok(b"MThd".to_vec()), Codec::Whole(None)).unwrap();
    settle(&m);
    assert_eq!(m.sound_state(s), Some(SoundState::Failed("no such file".into())));
    assert_eq!(m.sound_state(t), Some(SoundState::Failed("no Ogg Vorbis decoder in this build".into())));
    assert!(matches!(m.sound_state(u), Some(SoundState::Failed(why)) if why.contains("neither")));
    let v = m.play(s, Play::default()).unwrap();
    assert!(!m.playing(v));
    m.sound_release(s);
    assert_eq!(m.sound_state(s), None);
    assert!(m.play(s, Play::default()).is_err());
}

#[test]
fn a_sound_past_the_mods_memory_fails() {
    let m = Mixer::default();
    m.set_bytes_cap(1000);
    let a = wav(&m, "a/mod", 48_000, &[1; 400]);
    let b = wav(&m, "a/mod", 48_000, &[1; 400]);
    assert!(matches!(m.sound_state(a), Some(SoundState::Ready { .. })));
    let failed = matches!(m.sound_state(b), Some(SoundState::Failed(why)) if why.contains("more than the 200"));
    assert!(failed, "{:?}", m.sound_state(b));
    m.sound_release(a);
    assert_eq!(m.usage("a/mod").2, 0, "its bytes given back");
}

#[test]
fn a_voice_of_a_sound_that_loads_waits_for_it() {
    let m = Mixer::default();
    let s = m.load("a/mod", "a.wav", 1.0, Ok(wav16(48_000, 1, &[8192; 2400])), Codec::Whole(None)).unwrap();
    let v = m.play(s, Play::default()).unwrap();
    assert!(m.playing(v));
    settle(&m);
    assert!(block(&m, 240).iter().all(|x| *x == 8192));
}

#[test]
fn a_streamed_sound_plays_through_its_ring_without_running_dry() {
    let m = Mixer::default();
    // (3 s at 8 kHz: twice the ring)
    let s = stream(&m, "a/mod", 8000, 24_000, 8192);
    assert_eq!(m.sound_state(s), Some(SoundState::Ready { seconds: Some(3.0) }));
    assert_eq!(m.usage("a/mod").2, FILE.len(), "the file's bytes, not its decoded length");
    let v = m.play(s, Play::default()).unwrap();
    settle(&m);
    assert_eq!(m.usage("a/mod").2, FILE.len() + ring::Ring::bytes_for(1, 8000), "and a ring for its voice");
    let mut blocks = 0;
    while m.playing(v) {
        let out = block(&m, 240);
        if m.playing(v) {
            assert!(out.iter().all(|x| *x == 8192), "block {blocks}: {:?}", &out[..4]);
        }
        settle(&m);
        blocks += 1;
        assert!(blocks < 1000);
    }
    // (3 s at 48 kHz, give or take the last frame's rounding)
    assert!((600..=601).contains(&blocks), "{blocks}");
    assert_eq!(m.stream_underruns(), 0);
    m.sound_release(s);
    // (its stream is freed by the decoding thread, which wakes every 10 ms while one stands)
    let end = Instant::now() + Duration::from_secs(10);
    while m.usage("a/mod") != (0, 0, 0) {
        assert!(Instant::now() < end, "its stream is freed with its voice: {:?}", m.usage("a/mod"));
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_looping_stream_goes_back_to_its_start() {
    let m = Mixer::default();
    let s = stream(&m, "a/mod", 48_000, 1000, 4096);
    let v = m.play(s, Play { looped: true, ..Play::default() }).unwrap();
    settle(&m);
    for _ in 0..40 {
        assert!(block(&m, 240).iter().all(|x| *x == 4096));
        settle(&m);
    }
    assert!(m.playing(v), "9600 frames of a 1000-frame sound");
    assert_eq!(m.stream_underruns(), 0);
}

#[test]
fn a_streamed_voice_waits_for_its_first_block() {
    let m = Mixer::default();
    let s = stream(&m, "a/mod", 48_000, 48_000, 4096);
    let v = m.play(s, Play::default()).unwrap();
    // (the decoding thread may not have opened it yet: silence, still playing)
    let out = block(&m, 240);
    assert!(out.iter().all(|x| *x == 0 || *x == 4096));
    assert!(m.playing(v));
}

#[test]
fn a_mod_plays_at_most_eight_streamed_voices() {
    let m = Mixer::default();
    let s = stream(&m, "a/mod", 48_000, 48_000, 1);
    for _ in 0..STREAMS_PER_MOD {
        m.play(s, Play::default()).unwrap();
    }
    let e = m.play(s, Play::default()).unwrap_err();
    assert!(e.contains("streamed"), "{e}");
    let w = wav(&m, "a/mod", 48_000, &[1; 100]);
    assert!(m.play(w, Play::default()).is_ok(), "a sound decoded whole is not a stream");
}

#[test]
fn a_reverb_rings_out_its_tail_then_rests() {
    let m = Mixer::default();
    let s = wav(&m, "a/mod", 48_000, &[16384; 240]);
    let v = m.play(s, Play { wet: 1.0, room: 0.0, ..Play::default() }).unwrap();
    block(&m, 240);
    block(&m, 240);
    assert!(!m.playing(v));
    // (room 0: a 0.3 s decay, and 0.1 s more)
    let mut heard = false;
    for _ in 0..100 {
        heard |= block(&m, 240).iter().any(|x| *x != 0);
    }
    assert!(heard, "its tail after the voice");
    let mut pcm = [5i16, 6];
    m.mix(&mut pcm, 2);
    assert_eq!(pcm, [5, 6], "rung out: at rest");
}

#[test]
fn no_more_than_eight_mods_have_a_reverb() {
    let m = Mixer::default();
    let wet = Play { wet: 0.5, ..Play::default() };
    for i in 0..REVERBS {
        let s = wav(&m, &format!("mod/{i}"), 48_000, &[1; 10]);
        m.play(s, wet).unwrap();
    }
    let s = wav(&m, "mod/late", 48_000, &[1; 10]);
    assert!(m.play(s, wet).unwrap_err().contains("reverb"));
    let v = m.play(s, Play::default()).unwrap();
    assert!(m.voice_effects(v, 0.0, 0.5, 0.5).is_err());
    assert_eq!(m.voice_effects(v, 500.0, 0.5, 0.0), Ok(true), "a low pass needs no reverb");
    m.owner_gone("mod/0");
    assert_eq!(m.voice_effects(v, 0.0, 0.5, 0.5), Ok(true), "the gone mod's given back");
}

#[test]
fn the_limiter_holds_the_sum_under_its_peak() {
    let m = Mixer::default();
    let s = wav(&m, "a/mod", 48_000, &[32767; 4800]);
    m.play(s, Play { volume: 2.0, ..Play::default() }).unwrap();
    let mut pcm = vec![30_000i16; 480];
    m.mix(&mut pcm, 2);
    let lim = (LIMIT * 32768.0) as i16 + 1;
    assert!(pcm.iter().all(|x| *x <= lim), "{:?}", pcm.iter().max());
}

#[test]
fn a_mod_gone_gives_back_everything() {
    let m = Mixer::default();
    let a = wav(&m, "a/mod", 48_000, &[1; 100]);
    let s = stream(&m, "a/mod", 48_000, 48_000, 1);
    m.play(a, Play::default()).unwrap();
    m.play(s, Play { wet: 0.5, ..Play::default() }).unwrap();
    settle(&m);
    m.owner_gone("a/mod");
    settle(&m);
    assert_eq!(m.usage("a/mod"), (0, 0, 0));
    assert_eq!(m.sound_state(a), None);
    let mut pcm = [9i16, 9];
    m.mix(&mut pcm, 2);
    assert_eq!(pcm, [9, 9], "nothing left playing or ringing");
}

#[test]
fn the_mods_volume_and_a_placed_voice_scale_its_level() {
    let m = Mixer::default();
    let s = m.load("a/mod", "a.wav", 0.5, Ok(wav16(48_000, 2, &[16384; 4800])), Codec::Whole(None)).unwrap();
    settle(&m);
    let v = m.play(s, Play::default()).unwrap();
    assert!(block(&m, 240).iter().all(|x| *x == 8192), "its Sound volume, taken at its first load");
    assert!(m.place(v, 0.5, 1.0));
    let out = block(&m, 240);
    assert_eq!((out[478], out[479]), (0, 4096), "a stereo sound to the right: a balance");
}

#[test]
fn the_camera_places_a_sound() {
    let (g, p) = spatial([0.0; 3], [0.0, 0.0, 1.0], [0.0, 0.0, 1.0], 2.0, 50.0);
    assert_eq!((g, p), (1.0, 0.0));
    let (g, _) = spatial([0.0; 3], [0.0, 0.0, 1.0], [0.0, 0.0, 60.0], 2.0, 50.0);
    assert_eq!(g, 0.0);
    let (g, _) = spatial([0.0; 3], [0.0, 0.0, 1.0], [0.0, 0.0, 4.0], 2.0, 50.0);
    assert!((g - 0.5).abs() < 1e-12, "near / distance past near");
    let (_, p) = spatial([0.0; 3], [0.0, 0.0, 1.0], [-1.0, 0.0, 0.0], 2.0, 50.0);
    assert!(p.abs() > 0.99);
}
