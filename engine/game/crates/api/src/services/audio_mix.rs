//! The mods' sounds below the API (`audio_mix.c`, `audio_groups.c`, ported): their decoding, their voices and the
//! mods' bus, mixed into the game's output after the game's own mix; and the game's own sound groups as the mods change
//! them ([`groups`]).
//!
//! Three threads touch it, under one lock held only for a few entries at a time (never across a decode or a file
//! read):
//!
//! - **the main thread** (the API): loads, plays, a voice's parameters, its place each frame.
//! - **the decoding thread** (`lsmod-audio`, made at the first load, every mod's): it decodes the files loaded whole
//!   (WAV here, Ogg Vorbis by the host's [`AudioDecode`]) with no lock held, then hands the samples to the sound,
//!   charging its mod's bytes. It also runs the streamed voices: a streamed sound keeps its file's bytes
//!   (`Arc<[u8]>`, counted against its mod) and each of its voices gets a stream, a decoder of its own
//!   ([`AudioStreams`]) and a ring of [`RING_MS`]. The thread opens them (a voice waits for its first block), tops
//!   each ring up [`STREAM_BLOCK`] frames at a time with the decoder taken out of the table and no lock held, rewinds a
//!   looping one at its end, and frees a stream whose voice has ended. With a stream live it wakes every 10 ms, and
//!   when the mixer has used half a ring.
//! - **the host's mixer thread** ([`Mixer::mix`], [`Mixer::groups_frame`]): each voice resampled once from its
//!   sound's own rate by its pitch (linear, as the C), its gains ramped across the frame so a change does not click (a
//!   stopped voice fades out over one), through its low pass and into its mod's reverb when it has them ([`dsp`]: the
//!   game's mixer's filters), then the bus and the game's frame through one limiter. A streamed voice reads its ring by
//!   the frame's number; a ring run dry gives silence and keeps its place (counted: [`Mixer::stream_underruns`]).
//!   Nothing is allocated or freed there: a voice that ends is only marked so, and the main thread sweeps it.
//!
//! With no voice of any mod, no reverb ringing and the limiter at rest, a mix is one atomic load.

pub mod decode;
pub mod dsp;
pub mod groups;
mod ring;

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

pub use decode::{Pcm, RATE_MAX, RATE_MIN, decode_wav, to16, wav_down_to_two};
pub use groups::{DUCKS, FADE_MAX as GROUP_FADE_MAX, GROUPS};

use super::host::{AudioDecode, AudioStreams, StreamDecoder, StreamInfo};
use dsp::{Biquad, ReverbParams};
use ring::Ring;

/// The output's rate.
pub const RATE: u32 = 48_000;
/// Sounds a mod holds at once.
pub const SOUNDS_PER_MOD: usize = 64;
/// Voices a mod plays at once (or that wait for their sound).
pub const VOICES_PER_MOD: usize = 32;
/// Memory a mod's sounds hold: decoded 16-bit samples, and a streamed sound's file and its voices' rings.
pub const BYTES_PER_MOD: usize = 32 << 20;
/// One file's bytes, decoded whole.
pub const FILE_MAX: usize = 16 << 20;
/// One streamed file's bytes (Ogg Vorbis: 10 minutes at 400 kbit/s).
pub const STREAM_FILE_MAX: usize = 32 << 20;
/// Voices of streamed sounds a mod plays at once.
pub const STREAMS_PER_MOD: usize = 8;
/// Voices of streamed sounds, every mod's.
pub const STREAMS: usize = 64;
/// A streamed voice's ring: this many milliseconds of its sound, decoded ahead.
pub const RING_MS: u64 = 1500;
/// Frames the decoding thread decodes into a ring at a time.
pub const STREAM_BLOCK: usize = 4096;
/// Every mod's sounds together.
pub const SOUNDS: usize = 512;
/// Every mod's voices.
pub const VOICES: usize = 128;
/// Mods that hold sounds at once.
pub const OWNERS: usize = 64;
/// Files waiting to be decoded, every mod's.
pub const QUEUE: usize = 64;
/// The frames mixed in one block ([`Mixer::mix`] takes longer frames a block at a time).
pub const FRAMES_MAX: usize = 1024;
/// The bus's limiter: the peak it holds the sum under (-0.18 dBFS).
pub const LIMIT: f32 = 0.98;
/// Mods with a reverb at once (each ~160 KB, made at its first voice with one, given back with the mod).
pub const REVERBS: usize = 8;
/// A voice's low pass's lowest cutoff, Hz.
pub const LOWPASS_MIN: f64 = 20.0;
/// Its highest.
pub const LOWPASS_MAX: f64 = 20_000.0;

/// How a file is to be decoded.
#[derive(Clone)]
pub enum Codec {
    /// Whole, on the decoding thread: a WAV file here, an Ogg Vorbis one by the host's decoder (told apart by its
    /// first bytes, `RIFF` or `OggS`, whatever its name).
    Whole(Option<Arc<dyn AudioDecode>>),
    /// Streamed: an Ogg Vorbis file kept as it is, each voice of it decoded as it plays.
    Stream(Option<Arc<dyn AudioStreams>>),
}

/// A sound's state, as the API tells it.
#[derive(Debug, Clone, PartialEq)]
pub enum SoundState {
    /// Waiting for its decode.
    Loading,
    /// Ready to play.
    Ready {
        /// Its length in seconds (`None`: a streamed file whose last page says none).
        seconds: Option<f64>,
    },
    /// Not decoded, and why.
    Failed(String),
}

/// A voice as [`Mixer::voices_of`] shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceView {
    /// Its id.
    pub id: u64,
    /// Its sound's path, `None` released.
    pub sound: Option<String>,
    /// Its volume, side, pitch and loop as played (or set since).
    pub volume: f64,
    /// See `volume`.
    pub pan: f64,
    /// See `volume`.
    pub pitch: f64,
    /// See `volume`.
    pub looped: bool,
    /// The gain its place gives it (1 unplaced).
    pub gain: f64,
    /// The side its place gives it, -1 (left) to 1 (0 unplaced).
    pub side: f64,
    /// It waits for its sound.
    pub waiting: bool,
}

/// A voice's parameters as played.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Play {
    /// 0 to 2.
    pub volume: f64,
    /// -1 to 1.
    pub pan: f64,
    /// 0.25 to 4.
    pub pitch: f64,
    /// Played again from the start at its end.
    pub looped: bool,
    /// Placed in the world: its gain and side given each frame ([`Mixer::place`]; 1 and 0 until then).
    pub placed: bool,
    /// Its low pass's cutoff, Hz ([`LOWPASS_MIN`] to [`LOWPASS_MAX`]); 0 none.
    pub lowpass: f64,
    /// Its mod's reverb's room, 0 (small) to 1 (a hall).
    pub room: f64,
    /// Its send to its mod's reverb, 0 to 1 (0 none).
    pub wet: f64,
}

impl Default for Play {
    fn default() -> Self {
        Self { volume: 1.0, pan: 0.0, pitch: 1.0, looped: false, placed: false, lowpass: 0.0, room: 0.5, wet: 0.0 }
    }
}

/// One of a voice's parameters changed ([`Mixer::voice_set`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VoiceSet {
    /// Its volume, 0 to 2.
    Volume(f64),
    /// Its side, -1 to 1.
    Pan(f64),
    /// Its pitch, 0.25 to 4.
    Pitch(f64),
}

// ---- the tables ----

/// A streamed sound's file and how to open it.
#[derive(Clone)]
struct StreamFile {
    file: Arc<[u8]>,
    info: StreamInfo,
    opener: Arc<dyn AudioStreams>,
}

enum Loaded {
    Loading,
    Pcm(Pcm),
    Stream(StreamFile),
    Failed(String),
}

struct Sound {
    owner: String,
    /// Its path in its mod's folder, for the log.
    path: String,
    /// Loaded streamed.
    stream: bool,
    loaded: Loaded,
    /// The bytes charged to its owner.
    bytes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VState {
    /// Its sound loads, or its stream's first block is not in yet.
    Waiting,
    Playing,
    /// Stopped: faded out over the next frame, then ended.
    Fading,
    /// Ended: swept by the main thread.
    Ended,
}

struct Voice {
    owner: String,
    sound: u64,
    state: VState,
    /// In its sound's frames.
    pos: f64,
    volume: f32,
    pan: f32,
    pitch: f32,
    looped: bool,
    placed: bool,
    place_gain: f32,
    place_pan: f32,
    /// The gains the last frame ended at.
    cur: [f32; 2],
    /// No frame yet: no ramp from silence.
    fresh: bool,
    stream: bool,
    lowpass: f32,
    lp: Biquad,
    lp_z: [[f32; 2]; 2],
    wet: f32,
}

impl Voice {
    fn live(&self) -> bool {
        self.state != VState::Ended
    }

    fn heard(&self) -> bool {
        matches!(self.state, VState::Waiting | VState::Playing)
    }

    /// Its effects from now (a new low pass starts at rest; one it had keeps its state).
    fn effects(&mut self, lowpass: f64, wet: f64) {
        let cut = if lowpass > 0.0 { clampf(lowpass, LOWPASS_MIN, LOWPASS_MAX) } else { 0.0 };
        if cut > 0.0 && self.lowpass <= 0.0 {
            self.lp_z = [[0.0; 2]; 2];
        }
        self.lowpass = cut;
        if cut > 0.0 {
            self.lp = Biquad::lowpass(f64::from(cut), f64::from(RATE));
        }
        self.wet = clampf(wet, 0.0, 1.0);
    }
}

/// A mod's reverb: [`dsp::Reverb`] at the room the last of its voices gave, its voices' sends summed into `send` each
/// frame; it rings on after the last for its decay (the mixer's gate stays open for its tail).
struct RevSlot {
    dsp: dsp::Reverb,
    room: f32,
    send: [[f32; FRAMES_MAX]; 2],
    /// Samples it rings on for.
    tail: i64,
    ringing: bool,
}

/// A reverb's parameters for its room (0 small, 1 a hall), wet only (its dry is the voices' own).
fn room_params(room: f32) -> ReverbParams {
    let room = f64::from(room);
    ReverbParams {
        room: 0.0,
        room_hf: 0.0,
        refl: -1000.0,
        reverb: 0.0,
        hf_ratio: 0.83,
        diffusion: 100.0,
        density: 100.0,
        hf_ref: 5000.0,
        dry: 0.0,
        decay_ns: ((0.3 + 4.7 * room * room) * 1e9) as i64,
        refl_delay_ns: ((0.005 + 0.025 * room) * 1e9) as i64,
        late_delay_ns: ((0.01 + 0.03 * room) * 1e9) as i64,
    }
}

impl RevSlot {
    fn new() -> Box<Self> {
        Box::new(Self {
            dsp: dsp::Reverb::new(room_params(0.5)),
            room: 0.5,
            send: [[0.0; FRAMES_MAX]; 2],
            tail: 0,
            ringing: false,
        })
    }

    fn set_room(&mut self, room: f64) {
        self.room = clampf(room, 0.0, 1.0);
        self.dsp.params = room_params(self.room);
    }
}

struct Owner {
    /// Its Sound volume, a gain 0 to 1.
    volume: f32,
    /// The bytes its sounds and rings hold.
    bytes: usize,
    reverb: Option<Box<RevSlot>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SPhase {
    /// Waiting for its decoder and ring (the decoding thread makes them).
    New,
    Live,
}

/// A streamed voice's decoder and ring, by its voice's id.
struct Stream {
    owner: String,
    sound: u64,
    looped: bool,
    phase: SPhase,
    /// Its file, from its sound once that is ready.
    file: Option<StreamFile>,
    /// Its decoder: taken out while the decoding thread works on it.
    dec: Option<Box<dyn StreamDecoder>>,
    /// The decoding thread works on it with the lock let go.
    busy: bool,
    ring: Option<Ring>,
    /// Its ring's, charged to its owner.
    bytes: usize,
}

struct Job {
    sound: u64,
    /// The file's bytes, or why it could not be read.
    bytes: Result<Vec<u8>, String>,
    codec: Codec,
}

type Buf = [[f32; FRAMES_MAX]; 2];

/// The mixer thread's own buffers, made once.
struct Bufs {
    bus: Buf,
    voice: Buf,
    wet: Buf,
}

struct State {
    owners: BTreeMap<String, Owner>,
    sounds: BTreeMap<u64, Sound>,
    voices: BTreeMap<u64, Voice>,
    streams: BTreeMap<u64, Stream>,
    queue: VecDeque<Job>,
    decoding: bool,
    /// A stream wants the decoding thread now (a new one, a ring half used).
    kick: bool,
    thread: bool,
    next: u64,
    bytes_cap: usize,
    underruns: u64,
    bufs: Box<Bufs>,
}

impl State {
    fn id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// Voices not ended, and reverbs ringing: the mixer's gate.
    fn live(&self) -> usize {
        self.voices.values().filter(|v| v.live()).count()
            + self.owners.values().filter(|o| o.reverb.as_ref().is_some_and(|r| r.ringing)).count()
    }

    /// Whether the stream of voice `k` has no voice left.
    fn orphan(&self, k: u64) -> bool {
        !self.voices.get(&k).is_some_and(|v| v.live() && v.stream)
    }

    /// Bytes given back to an owner.
    fn give_back(&mut self, owner: &str, bytes: usize) {
        if let Some(o) = self.owners.get_mut(owner) {
            o.bytes = o.bytes.saturating_sub(bytes);
        }
    }

    /// A stream's entry taken out, its ring's bytes given back: what to free once the lock is let go.
    fn stream_free(&mut self, k: u64) -> Option<Stream> {
        let st = self.streams.remove(&k)?;
        self.give_back(&st.owner, st.bytes);
        Some(st)
    }

    /// The owner's reverb for a voice that sends `wet` to it at `room`: made of `spare` (taken) when it has none.
    fn reverb_for(&mut self, owner: &str, room: f64, wet: f64, spare: &mut Option<Box<RevSlot>>) -> Result<(), String> {
        // (a NaN is none too)
        if wet.is_nan() || wet <= 0.0 {
            return Ok(());
        }
        let others = self.owners.iter().filter(|(k, o)| k.as_str() != owner && o.reverb.is_some()).count();
        let Some(o) = self.owners.get_mut(owner) else { return Err("the mod's audio is gone".into()) };
        if o.reverb.is_none() {
            if others >= REVERBS {
                return Err(format!("{REVERBS} mods have a reverb already: no room for another's"));
            }
            o.reverb = Some(spare.take().unwrap_or_else(RevSlot::new));
        }
        if let Some(r) = o.reverb.as_mut() {
            r.set_room(room);
        }
        Ok(())
    }
}

/// `v` held to `[lo, hi]` (a NaN is `lo`), as an `f32`.
fn clampf(v: f64, lo: f64, hi: f64) -> f32 {
    (if v >= lo { v.min(hi) } else { lo }) as f32
}

struct Shared {
    state: Mutex<State>,
    work: Condvar,
    /// Voices not ended and reverbs ringing (the mixer's gate).
    live: AtomicUsize,
    quit: AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn relive(&self, s: &State) {
        self.live.store(s.live(), Ordering::Release);
    }
}

/// The mods' mix: shared by the main thread, the decoding thread and the host's mixer thread.
pub struct Mixer {
    shared: Arc<Shared>,
    /// The limiter's gain, an `f32`'s bits (the mixer thread's own).
    limiter: AtomicU32,
    groups: Mutex<groups::Groups>,
    groups_on: AtomicBool,
}

impl Default for Mixer {
    fn default() -> Self {
        let state = State {
            owners: BTreeMap::new(),
            sounds: BTreeMap::new(),
            voices: BTreeMap::new(),
            streams: BTreeMap::new(),
            queue: VecDeque::new(),
            decoding: false,
            kick: false,
            thread: false,
            next: 0,
            bytes_cap: BYTES_PER_MOD,
            underruns: 0,
            bufs: Box::new(Bufs {
                bus: [[0.0; FRAMES_MAX]; 2],
                voice: [[0.0; FRAMES_MAX]; 2],
                wet: [[0.0; FRAMES_MAX]; 2],
            }),
        };
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(state),
                work: Condvar::new(),
                live: AtomicUsize::new(0),
                quit: AtomicBool::new(false),
            }),
            limiter: AtomicU32::new(1f32.to_bits()),
            groups: Mutex::new(groups::Groups::default()),
            groups_on: AtomicBool::new(false),
        }
    }
}

impl Drop for Mixer {
    fn drop(&mut self) {
        // (the decoding thread holds the tables, not the mixer: told to end)
        self.shared.quit.store(true, Ordering::Release);
        let _held = self.shared.lock();
        self.shared.work.notify_all();
    }
}

fn warn(owner: &str, what: &str, why: &str) {
    host_sys::log::warn(&format!("mods: {owner}: claysong/audio: {what}: {why}"));
}

// ---- the decoding thread ----

/// A file decoded whole (told apart by its first bytes) within `left` bytes.
pub(crate) fn decode_whole(bytes: &[u8], left: usize, decoder: Option<&dyn AudioDecode>) -> Result<Pcm, String> {
    if bytes.starts_with(b"RIFF") {
        return decode_wav(bytes, left);
    }
    if !bytes.starts_with(b"OggS") {
        return Err("neither a WAV file (RIFF) nor an Ogg Vorbis file (OggS)".into());
    }
    let d = decoder.ok_or("no Ogg Vorbis decoder in this build")?;
    let p = d.decode(bytes, left)?;
    if !(1..=2).contains(&p.channels) || !(RATE_MIN..=RATE_MAX).contains(&p.rate) || p.frames() == 0 {
        return Err(format!(
            "an Ogg Vorbis file of {} channels at {} Hz and {} frames",
            p.channels,
            p.rate,
            p.frames()
        ));
    }
    if p.bytes() > left {
        return Err(format!("it decodes to {} bytes, more than the {left} the mod has left", p.bytes()));
    }
    Ok(p)
}

/// A streamed file checked within `left` bytes: kept, with what its decoder says it holds.
fn stream_check(bytes: Vec<u8>, left: usize, opener: Option<&Arc<dyn AudioStreams>>) -> Result<StreamFile, String> {
    if !bytes.starts_with(b"OggS") {
        return Err("a streamed sound is an Ogg Vorbis file (OggS)".into());
    }
    if bytes.len() > left {
        return Err(format!("its file is {} bytes, more than the {left} the mod has left", bytes.len()));
    }
    let opener = opener.ok_or("no Ogg Vorbis decoder in this build")?;
    let file: Arc<[u8]> = bytes.into();
    let info = opener.open(Arc::clone(&file))?.info();
    if !(1..=2).contains(&info.channels) || !(RATE_MIN..=RATE_MAX).contains(&info.rate) {
        return Err(format!(
            "an Ogg Vorbis file of {} channels at {} Hz: 1 or 2 channels, {RATE_MIN} to {RATE_MAX} Hz",
            info.channels, info.rate
        ));
    }
    Ok(StreamFile { file, info, opener: Arc::clone(opener) })
}

/// One queued file decoded (or, streamed, checked and kept) with the lock let go, then handed to its sound under it.
fn decode_job<'a>(sh: &'a Shared, g: MutexGuard<'a, State>, job: Job) -> MutexGuard<'a, State> {
    // (what the mod has left of its bytes now: a decode past it is refused before its samples are made)
    let owner = g.sounds.get(&job.sound).map(|s| s.owner.clone());
    let left = owner.as_ref().and_then(|o| g.owners.get(o)).map_or(0, |o| g.bytes_cap.saturating_sub(o.bytes));
    let cap = g.bytes_cap;
    drop(g);
    let Job { sound, bytes, codec } = job;
    let made = match (&owner, bytes, codec) {
        (None, _, _) => Err(String::new()),
        (Some(_), Err(why), _) => Err(why),
        (Some(_), Ok(bytes), Codec::Whole(d)) => decode_whole(&bytes, left, d.as_deref()).map(Loaded::Pcm),
        (Some(_), Ok(bytes), Codec::Stream(o)) => stream_check(bytes, left, o.as_ref()).map(Loaded::Stream),
    };
    let mut g = sh.lock();
    let mut drop_later = None;
    let mut log = None;
    let alive = owner.as_ref().is_some_and(|o| g.owners.contains_key(o)) && g.sounds.contains_key(&sound);
    if let (true, Some(owner)) = (alive, owner) {
        let size = match &made {
            Ok(Loaded::Pcm(p)) => p.bytes(),
            Ok(Loaded::Stream(f)) => f.file.len(),
            _ => 0,
        };
        let held = g.owners.get(&owner).map_or(0, |o| o.bytes);
        let loaded = match made {
            Err(why) => Loaded::Failed(why),
            Ok(l) if held + size > cap => {
                // (another of its sounds came first)
                drop_later = Some(l);
                Loaded::Failed(format!("the mod holds {} MB of sound already", cap >> 20))
            }
            Ok(l) => {
                if let Some(o) = g.owners.get_mut(&owner) {
                    o.bytes += size;
                }
                l
            }
        };
        if let Some(s) = g.sounds.get_mut(&sound) {
            if let Loaded::Failed(why) = &loaded {
                log = Some((owner, s.path.clone(), why.clone()));
            } else {
                s.bytes = size;
            }
            s.loaded = loaded;
        }
    } else {
        // (released, or its mod gone, while it was decoded)
        drop_later = made.ok();
    }
    g.decoding = false;
    drop(g);
    drop(drop_later);
    if let Some((owner, path, why)) = log {
        warn(&owner, &path, &why);
    }
    sh.lock()
}

/// A stream's voice ended (when it still has one) and its entry freed outside the lock; `why` logged.
fn stream_end<'a>(sh: &'a Shared, mut g: MutexGuard<'a, State>, k: u64, why: Option<String>) -> MutexGuard<'a, State> {
    if let Some(v) = g.voices.get_mut(&k)
        && v.stream
    {
        v.state = VState::Ended;
    }
    let st = g.stream_free(k);
    sh.relive(&g);
    drop(g);
    if let (Some(st), Some(why)) = (&st, why) {
        warn(&st.owner, "a streamed voice", &why);
    }
    drop(st);
    sh.lock()
}

/// A new stream's decoder and ring made; one that cannot have them (its sound failed or went, its decoder, the mod's
/// memory) ends its voice.
fn stream_open<'a>(sh: &'a Shared, mut g: MutexGuard<'a, State>, k: u64) -> MutexGuard<'a, State> {
    let Some(sound) = g.streams.get(&k).filter(|st| st.file.is_none()).map(|st| st.sound) else {
        return stream_open_file(sh, g, k);
    };
    // (its file, from its sound once that is ready: a voice played while its sound loads waits)
    let file = match g.sounds.get(&sound).map(|s| &s.loaded) {
        Some(Loaded::Loading) => return g,
        Some(Loaded::Stream(f)) => Some(f.clone()),
        _ => None,
    };
    let Some(file) = file else { return stream_end(sh, g, k, None) };
    if let Some(st) = g.streams.get_mut(&k) {
        st.file = Some(file);
    }
    stream_open_file(sh, g, k)
}

fn stream_open_file<'a>(sh: &'a Shared, mut g: MutexGuard<'a, State>, k: u64) -> MutexGuard<'a, State> {
    let Some(st) = g.streams.get_mut(&k) else { return g };
    let Some(file) = st.file.clone() else { return g };
    st.busy = true;
    drop(g);
    let dec = file.opener.open(Arc::clone(&file.file));
    let info = dec.as_ref().map_or(file.info, |d| d.info());
    let bytes = Ring::bytes_for(info.channels, info.rate);
    let ring = dec.is_ok().then(|| Ring::new(info.channels, info.rate));
    let mut g = sh.lock();
    let Some(st) = g.streams.get_mut(&k) else { return g };
    st.busy = false;
    let owner = st.owner.clone();
    let held = g.owners.get(&owner).map(|o| o.bytes);
    let why = match (&dec, held) {
        (Err(e), _) => Some(format!("its decoder cannot be opened: {e}")),
        (Ok(_), Some(held)) if held + bytes > g.bytes_cap => Some(format!(
            "the mod holds {} MB of sound already: no room for a streamed voice's {} KB ring",
            g.bytes_cap >> 20,
            bytes >> 10
        )),
        _ => None,
    };
    if why.is_some() || held.is_none() || g.orphan(k) {
        let g = stream_end(sh, g, k, why);
        drop((dec, ring));
        return g;
    }
    if let (Some(st), Ok(dec), Some(ring)) = (g.streams.get_mut(&k), dec, ring) {
        st.dec = Some(dec);
        st.ring = Some(ring);
        st.bytes = bytes;
        st.phase = SPhase::Live;
    }
    if let Some(o) = g.owners.get_mut(&owner) {
        o.bytes += bytes;
    }
    g
}

/// A block decoded into a live stream's ring with the lock let go: whether it took one (more may fit).
fn stream_fill<'a>(
    sh: &'a Shared,
    mut g: MutexGuard<'a, State>,
    k: u64,
    block: &mut Vec<i16>,
) -> (MutexGuard<'a, State>, bool) {
    let Some(st) = g.streams.get_mut(&k) else { return (g, false) };
    let Some(want) = st.ring.as_ref().and_then(Ring::wants) else { return (g, false) };
    let Some(mut dec) = st.dec.take() else { return (g, false) };
    st.busy = true;
    let looped = st.looped;
    drop(g);
    block.clear();
    let mut got = dec.read(block, want).unwrap_or(0);
    if got == 0 && looped && dec.rewind().is_ok() {
        // (from the start again)
        block.clear();
        got = dec.read(block, want).unwrap_or(0);
    }
    let mut g = sh.lock();
    let Some(st) = g.streams.get_mut(&k) else { return (g, false) };
    st.busy = false;
    st.dec = Some(dec);
    if let Some(ring) = st.ring.as_mut() {
        let n = (got.min(want) * ring.channels()).min(block.len());
        ring.push(&block[..n]);
        if got == 0 {
            // (its end, or a loop whose start gives nothing: it ends there)
            ring.end = Some(ring.wpos);
        }
    }
    (g, got > 0)
}

/// Every stream seen to: new ones opened, live ones topped up, those whose voice ended freed.
fn streams_service<'a>(sh: &'a Shared, mut g: MutexGuard<'a, State>, block: &mut Vec<i16>) -> MutexGuard<'a, State> {
    let keys: Vec<u64> = g.streams.keys().copied().collect();
    for k in keys {
        let Some((busy, phase)) = g.streams.get(&k).map(|st| (st.busy, st.phase)) else { continue };
        if busy {
            continue;
        }
        if g.orphan(k) {
            let st = g.stream_free(k);
            drop(g);
            drop(st);
            g = sh.lock();
            continue;
        }
        if phase == SPhase::New {
            g = stream_open(sh, g, k);
        }
        for _ in 0..64 {
            if g.orphan(k) || !g.streams.get(&k).is_some_and(|s| s.phase == SPhase::Live) {
                break;
            }
            let (g2, more) = stream_fill(sh, g, k, block);
            g = g2;
            if !more {
                break;
            }
        }
    }
    g
}

fn decode_main(sh: &Shared) {
    let mut block = Vec::with_capacity(STREAM_BLOCK * 2);
    let mut g = sh.lock();
    loop {
        // (with a stream live it wakes every 10 ms, and when the mixer has used half a ring; else only for a file)
        while g.queue.is_empty() && g.streams.is_empty() && !sh.quit.load(Ordering::Acquire) {
            g = sh.work.wait(g).unwrap_or_else(PoisonError::into_inner);
        }
        if g.queue.is_empty() && !g.kick && !sh.quit.load(Ordering::Acquire) {
            g = sh.work.wait_timeout(g, Duration::from_millis(10)).unwrap_or_else(PoisonError::into_inner).0;
        }
        if sh.quit.load(Ordering::Acquire) {
            return;
        }
        g.kick = false;
        if let Some(job) = g.queue.pop_front() {
            g.decoding = true;
            g = decode_job(sh, g, job);
        }
        g = streams_service(sh, g, &mut block);
    }
}

// ---- the mixer thread ----

/// A voice's gains now: its volume, its mod's, its place's; its side by pan, its place's added. Mono: equal power,
/// scaled so the middle is 1 on each side; stereo: a balance.
fn gains_of(v: &Voice, channels: usize, owner_volume: f32) -> [f32; 2] {
    let vol = if v.state == VState::Fading {
        0.0
    } else {
        v.volume * owner_volume * if v.placed { v.place_gain } else { 1.0 }
    };
    let pan = (v.pan + if v.placed { v.place_pan } else { 0.0 }).clamp(-1.0, 1.0);
    if channels == 1 {
        let t = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
        let (l, r) = (std::f32::consts::SQRT_2 * t.cos(), std::f32::consts::SQRT_2 * t.sin());
        [vol * l.min(1.0), vol * r.min(1.0)]
    } else {
        [vol * if pan > 0.0 { 1.0 - pan } else { 1.0 }, vol * if pan < 0.0 { 1.0 + pan } else { 1.0 }]
    }
}

/// What a voice reads its frames from.
enum Source<'a> {
    Pcm(&'a Pcm),
    Ring(&'a mut Ring),
}

/// One voice into `out` for `frames`: resampled by `step` (linear), its gains ramped from `v.cur` to `want`. Whether
/// it reached its end. A ring run dry gives silence for the rest of the frame and keeps its place.
fn mix_frames(
    v: &mut Voice,
    src: Source<'_>,
    frames: usize,
    step: f64,
    want: [f32; 2],
    out: &mut Buf,
    underruns: &mut u64,
) -> bool {
    let cur = v.cur;
    let mut pos = v.pos;
    let mut ended = false;
    let put = |out: &mut Buf, i: usize, pa: &[i16], pb: &[i16], t: f32| {
        let k = (i + 1) as f32 / frames as f32;
        let g = [cur[0] + (want[0] - cur[0]) * k, cur[1] + (want[1] - cur[1]) * k];
        let lerp = |a: i16, b: i16| (f32::from(a) + (f32::from(b) - f32::from(a)) * t) * (1.0 / 32768.0);
        if pa.len() == 1 {
            let x = lerp(pa[0], pb[0]);
            out[0][i] += x * g[0];
            out[1][i] += x * g[1];
        } else {
            out[0][i] += lerp(pa[0], pb[0]) * g[0];
            out[1][i] += lerp(pa[1], pb[1]) * g[1];
        }
    };
    match src {
        Source::Pcm(p) => {
            let ch = usize::from(p.channels.max(1));
            let n = p.frames();
            for i in 0..frames {
                if pos >= n as f64 {
                    if !v.looped || n == 0 {
                        ended = true;
                        break;
                    }
                    pos %= n as f64;
                }
                let a = pos as usize;
                let b = if a + 1 < n {
                    a + 1
                } else if v.looped {
                    0
                } else {
                    a
                };
                let t = (pos - a as f64) as f32;
                put(out, i, &p.samples[a * ch..(a + 1) * ch], &p.samples[b * ch..(b + 1) * ch], t);
                pos += step;
            }
        }
        Source::Ring(r) => {
            for i in 0..frames {
                let a = pos as u64;
                if r.end.is_some_and(|e| a >= e) {
                    ended = true;
                    break;
                }
                let b = if r.end.is_some_and(|e| a + 1 >= e) { a } else { a + 1 };
                if b >= r.wpos {
                    // (not decoded yet: silence for the rest of the frame, its place kept)
                    *underruns += 1;
                    break;
                }
                let t = (pos - a as f64) as f32;
                put(out, i, r.frame(a), r.frame(b), t);
                pos += step;
            }
            r.need = pos as u64;
        }
    }
    v.pos = pos;
    ended
}

impl Mixer {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.shared.lock()
    }

    // ---- the mods ----

    /// A mod's Sound volume (its settings row) changed: a gain 0 to 1, from the next audio frame. Nothing for a mod
    /// that holds no sound (its first load takes it).
    pub fn set_volume(&self, owner: &str, volume: f64) {
        if let Some(o) = self.lock().owners.get_mut(owner) {
            o.volume = clampf(volume, 0.0, 1.0);
        }
    }

    /// What a mod holds now: sounds, voices, bytes (decoded samples, streamed files, rings).
    #[must_use]
    pub fn usage(&self, owner: &str) -> (usize, usize, usize) {
        let s = self.lock();
        let sounds = s.sounds.values().filter(|x| x.owner == owner).count();
        let voices = s.voices.values().filter(|v| v.owner == owner && v.live()).count();
        (sounds, voices, s.owners.get(owner).map_or(0, |o| o.bytes))
    }

    /// Everything of a mod's given back: its voices stopped at once, its sounds' memory freed, its reverb gone (its
    /// tail too), its queued decodes dropped. Its streams are freed by the decoding thread.
    pub fn owner_gone(&self, owner: &str) {
        let mut s = self.lock();
        for v in s.voices.values_mut().filter(|v| v.owner == owner) {
            v.state = VState::Ended;
        }
        let gone: Vec<u64> = s.sounds.iter().filter(|(_, x)| x.owner == owner).map(|(k, _)| *k).collect();
        let sounds: Vec<Sound> = gone.iter().filter_map(|k| s.sounds.remove(k)).collect();
        let (keep, jobs): (VecDeque<Job>, VecDeque<Job>) = s.queue.drain(..).partition(|j| !gone.contains(&j.sound));
        s.queue = keep;
        let o = s.owners.remove(owner);
        s.voices.retain(|_, v| v.live());
        self.shared.relive(&s);
        drop(s);
        drop((sounds, jobs, o));
    }

    // ---- sounds ----

    /// A file's bytes (read by the API: at most [`FILE_MAX`], [`STREAM_FILE_MAX`] streamed; or why they could not be,
    /// which the sound fails with) queued for the decoding thread: the sound's id, or why not (the mods using sound,
    /// the mod's sounds, every mod's, the queue). `path` is for the log. `volume` is its mod's Sound volume, taken when
    /// this is its first sound. Its state is [`SoundState::Loading`] until the thread is done with it.
    pub fn load(
        &self,
        owner: &str,
        path: &str,
        volume: f64,
        bytes: Result<Vec<u8>, String>,
        codec: Codec,
    ) -> Result<u64, String> {
        let mut s = self.lock();
        if !s.owners.contains_key(owner) && s.owners.len() >= OWNERS {
            return Err(format!("{OWNERS} mods use claysong/audio already: no room for another"));
        }
        if s.sounds.values().filter(|x| x.owner == owner).count() >= SOUNDS_PER_MOD {
            return Err(format!("a mod holds at most {SOUNDS_PER_MOD} sounds at once: release one first"));
        }
        if s.queue.len() >= QUEUE {
            return Err(format!("{QUEUE} files wait to be decoded already (every mod's): load it a little later"));
        }
        if s.sounds.len() >= SOUNDS {
            return Err(format!("the mods hold {SOUNDS} sounds together: no room for another"));
        }
        if !s.thread {
            let sh = Arc::clone(&self.shared);
            let made = std::thread::Builder::new()
                .name("lsmod-audio".into())
                .stack_size(1 << 20)
                .spawn(move || decode_main(&sh));
            if made.is_err() {
                return Err("the audio thread could not be started".into());
            }
            s.thread = true;
        }
        let volume = clampf(volume, 0.0, 1.0);
        s.owners.entry(owner.to_owned()).or_insert_with(|| Owner { volume, bytes: 0, reverb: None });
        let id = s.id();
        let stream = matches!(codec, Codec::Stream(_));
        let sound = Sound { owner: owner.to_owned(), path: path.to_owned(), stream, loaded: Loaded::Loading, bytes: 0 };
        s.sounds.insert(id, sound);
        s.queue.push_back(Job { sound: id, bytes, codec });
        self.shared.work.notify_all();
        Ok(id)
    }

    /// A sound's state; `None` once released (or its mod gone).
    #[must_use]
    pub fn sound_state(&self, id: u64) -> Option<SoundState> {
        let s = self.lock();
        Some(match &s.sounds.get(&id)?.loaded {
            Loaded::Loading => SoundState::Loading,
            Loaded::Pcm(p) => SoundState::Ready { seconds: Some(p.seconds()) },
            Loaded::Stream(f) => SoundState::Ready {
                seconds: f.info.frames.filter(|n| *n > 0).map(|n| n as f64 / f64::from(f.info.rate.max(1))),
            },
            Loaded::Failed(why) => SoundState::Failed(why.clone()),
        })
    }

    /// A sound released: its voices end, its memory is freed (now, or when its decode ends).
    pub fn sound_release(&self, id: u64) {
        let mut s = self.lock();
        let Some(x) = s.sounds.remove(&id) else { return };
        s.give_back(&x.owner, x.bytes);
        for v in s.voices.values_mut().filter(|v| v.sound == id) {
            v.state = VState::Ended;
        }
        s.voices.retain(|_, v| v.live());
        self.shared.relive(&s);
        drop(s);
        drop(x);
    }

    // ---- voices ----

    /// A voice of a sound: its id, or why not (the mod's voices or streamed voices, every mod's, a reverb no room
    /// for). A sound that loads gets a voice that waits for it; one that failed, a voice that has ended. A voice of a
    /// streamed sound waits until the decoding thread has made its decoder and ring and decoded its first block.
    pub fn play(&self, sound: u64, p: Play) -> Result<u64, String> {
        // (a mod's reverb, made out of the lock in case this is its first voice with one: dropped when not used)
        let mut spare = (p.wet > 0.0).then(RevSlot::new);
        let mut s = self.lock();
        let r = self.play_locked(&mut s, sound, p, &mut spare);
        drop(s);
        drop(spare);
        r
    }

    fn play_locked(&self, s: &mut State, sound: u64, p: Play, spare: &mut Option<Box<RevSlot>>) -> Result<u64, String> {
        let Some(x) = s.sounds.get(&sound) else { return Err("the sound was released".into()) };
        let (owner, stream) = (x.owner.clone(), x.stream);
        let ready = matches!(x.loaded, Loaded::Pcm(_) | Loaded::Stream(_));
        if matches!(x.loaded, Loaded::Failed(_)) {
            // (a voice that has ended: an id no entry has)
            return Ok(s.id());
        }
        s.voices.retain(|_, v| v.live());
        if s.voices.values().filter(|v| v.owner == owner).count() >= VOICES_PER_MOD {
            return Err(format!("a mod plays at most {VOICES_PER_MOD} voices at once: stop one first"));
        }
        if s.voices.len() >= VOICES {
            return Err(format!("the mods play {VOICES} voices together: no room for another"));
        }
        if stream {
            let mine = s.streams.iter().filter(|(k, st)| st.owner == owner && !s.orphan(**k)).count();
            if mine >= STREAMS_PER_MOD {
                return Err(format!(
                    "a mod plays at most {STREAMS_PER_MOD} voices of streamed sounds at once: stop one first"
                ));
            }
            if s.streams.len() >= STREAMS {
                return Err(format!("the mods play {STREAMS} streamed voices together: no room for another"));
            }
        }
        s.reverb_for(&owner, p.room, p.wet, spare)?;
        let id = s.id();
        let mut v = Voice {
            owner: owner.clone(),
            sound,
            state: if ready && !stream { VState::Playing } else { VState::Waiting },
            pos: 0.0,
            volume: clampf(p.volume, 0.0, 2.0),
            pan: clampf(p.pan, -1.0, 1.0),
            pitch: clampf(p.pitch, 0.25, 4.0),
            looped: p.looped,
            placed: p.placed,
            place_gain: 1.0,
            place_pan: 0.0,
            cur: [0.0; 2],
            fresh: true,
            stream,
            lowpass: 0.0,
            lp: Biquad::default(),
            lp_z: [[0.0; 2]; 2],
            wet: 0.0,
        };
        v.effects(p.lowpass, p.wet);
        s.voices.insert(id, v);
        if stream {
            let st = Stream {
                owner,
                sound,
                looped: p.looped,
                phase: SPhase::New,
                file: None,
                dec: None,
                busy: false,
                ring: None,
                bytes: 0,
            };
            s.streams.insert(id, st);
            s.kick = true;
            self.shared.work.notify_all();
        }
        self.shared.relive(s);
        Ok(id)
    }

    /// A mod's sounds not released, in the order made: each its id, its path, and its state (a fake game's
    /// `game.audio.sounds`: `Longshot.exe mod test`).
    #[must_use]
    pub fn sounds_of(&self, owner: &str) -> Vec<(u64, String, SoundState)> {
        let ids: Vec<(u64, String)> = {
            let s = self.lock();
            let mut v: Vec<(u64, String)> =
                s.sounds.iter().filter(|(_, x)| x.owner == owner).map(|(k, x)| (*k, x.path.clone())).collect();
            v.sort_unstable_by_key(|(k, _)| *k);
            v
        };
        ids.into_iter().filter_map(|(k, p)| Some((k, p, self.sound_state(k)?))).collect()
    }

    /// A mod's voices that play (or wait), in order: each its id, its sound's path, its volume, side, pitch and loop,
    /// the gain and side its place gives it, and whether it waits for its sound (a fake game's `game.audio.voices`).
    #[must_use]
    pub fn voices_of(&self, owner: &str) -> Vec<VoiceView> {
        let s = self.lock();
        let mut out: Vec<VoiceView> = s
            .voices
            .iter()
            .filter(|(_, v)| v.owner == owner && v.heard())
            .map(|(k, v)| VoiceView {
                id: *k,
                sound: s.sounds.get(&v.sound).map(|x| x.path.clone()),
                // (each the f32's shortest decimal: 0.8 as the mod gave it)
                volume: v.volume.to_string().parse().unwrap_or(0.0),
                pan: v.pan.to_string().parse().unwrap_or(0.0),
                pitch: v.pitch.to_string().parse().unwrap_or(0.0),
                looped: v.looped,
                gain: if v.placed { f64::from(v.place_gain) } else { 1.0 },
                side: if v.placed { f64::from(v.place_pan) } else { 0.0 },
                waiting: v.state == VState::Waiting,
            })
            .collect();
        out.sort_unstable_by_key(|v| v.id);
        out
    }

    /// The voices that play (or wait for their sound), in order: one lock for all.
    #[must_use]
    pub fn heard_voices(&self) -> Vec<u64> {
        let mut v: Vec<u64> = self.lock().voices.iter().filter(|(_, v)| v.heard()).map(|(k, _)| *k).collect();
        v.sort_unstable();
        v
    }

    /// Whether a voice plays (or waits for its sound).
    #[must_use]
    pub fn playing(&self, voice: u64) -> bool {
        self.lock().voices.get(&voice).is_some_and(Voice::heard)
    }

    /// A voice's parameter changed, its gains ramped over the next audio frame: `false` when it has ended.
    pub fn voice_set(&self, voice: u64, what: VoiceSet) -> bool {
        let mut s = self.lock();
        let Some(v) = s.voices.get_mut(&voice).filter(|v| v.heard()) else { return false };
        match what {
            VoiceSet::Volume(x) => v.volume = clampf(x, 0.0, 2.0),
            VoiceSet::Pan(x) => v.pan = clampf(x, -1.0, 1.0),
            VoiceSet::Pitch(x) => v.pitch = clampf(x, 0.25, 4.0),
        }
        true
    }

    /// A voice's effects from now (as [`Play`]'s `lowpass`, `room`, `wet`; the reverb's room its mod's from now):
    /// `Ok(false)` when it has ended, `Err` when it asks for a reverb its mod cannot have ([`REVERBS`] mods have one).
    pub fn voice_effects(&self, voice: u64, lowpass: f64, room: f64, wet: f64) -> Result<bool, String> {
        let mut spare = (wet > 0.0).then(RevSlot::new);
        let mut s = self.lock();
        let Some(owner) = s.voices.get(&voice).filter(|v| v.heard()).map(|v| v.owner.clone()) else { return Ok(false) };
        let r = s.reverb_for(&owner, room, wet, &mut spare);
        if r.is_ok()
            && let Some(v) = s.voices.get_mut(&voice)
        {
            v.effects(lowpass, wet);
        }
        drop(s);
        drop(spare);
        r.map(|()| true)
    }

    /// A voice's gain (0 to 1) and side (-1 to 1) from where it is (each frame); it is a placed voice from now on.
    /// `false` when it has ended.
    pub fn place(&self, voice: u64, gain: f64, pan: f64) -> bool {
        let mut s = self.lock();
        let Some(v) = s.voices.get_mut(&voice).filter(|v| v.heard()) else { return false };
        v.placed = true;
        v.place_gain = clampf(gain, 0.0, 1.0);
        v.place_pan = clampf(pan, -1.0, 1.0);
        true
    }

    /// A voice stopped, faded out over one audio frame: `false` when it had ended.
    pub fn stop(&self, voice: u64) -> bool {
        let mut s = self.lock();
        let Some(v) = s.voices.get_mut(&voice).filter(|v| v.heard()) else { return false };
        // (nothing heard yet: nothing to fade)
        v.state = if v.state == VState::Waiting { VState::Ended } else { VState::Fading };
        self.shared.relive(&s);
        true
    }

    // ---- the output ----

    /// The mods' voices mixed into the game's frames (interleaved 16-bit, `channels` a frame: the mods' bus goes to
    /// the first two), each through its low pass and into its mod's reverb when it has them, then the bus and the
    /// game's frame through one limiter (fast attack, ~50 ms release, the sum held under [`LIMIT`]): the game's own
    /// samples are only scaled while the sum would pass it. At rest: one atomic load (and the limiter's).
    pub fn mix(&self, pcm: &mut [i16], channels: usize) {
        if channels < 2 {
            return;
        }
        let at_rest = f32::from_bits(self.limiter.load(Ordering::Relaxed)) >= 1.0;
        if self.shared.live.load(Ordering::Acquire) == 0 && at_rest {
            return;
        }
        for block in pcm.chunks_mut(FRAMES_MAX * channels) {
            self.mix_block(block, channels);
        }
    }

    #[allow(clippy::too_many_lines)]
    fn mix_block(&self, pcm: &mut [i16], channels: usize) {
        let frames = pcm.len() / channels;
        let mut g = self.lock();
        let s = &mut *g;
        let Bufs { bus, voice: vbuf, wet: wetbuf } = &mut *s.bufs;
        for c in bus.iter_mut() {
            c[..frames].fill(0.0);
        }
        let mut stream_wants = false;
        for (vid, v) in &mut s.voices {
            if !v.live() {
                continue;
            }
            let effects = v.lowpass > 0.0 || v.wet > 0.0;
            if effects {
                for c in vbuf.iter_mut() {
                    c[..frames].fill(0.0);
                }
            }
            let volume = s.owners.get(&v.owner).map_or(1.0, |o| o.volume);
            let Some(sound) = s.sounds.get(&v.sound) else {
                v.state = VState::Ended;
                continue;
            };
            let mut stream = if v.stream { s.streams.get_mut(vid) } else { None };
            if v.state == VState::Waiting {
                let ready = match &sound.loaded {
                    Loaded::Failed(_) => {
                        v.state = VState::Ended;
                        continue;
                    }
                    Loaded::Loading => false,
                    Loaded::Pcm(_) => !v.stream,
                    Loaded::Stream(_) => {
                        stream.as_ref().and_then(|st| st.ring.as_ref()).is_some_and(|r| r.wpos > 0 || r.end.is_some())
                    }
                };
                if !ready {
                    continue;
                }
                v.state = VState::Playing;
            }
            let (src, rate, ch) = match (&sound.loaded, stream.as_mut().and_then(|st| st.ring.as_mut())) {
                (Loaded::Pcm(p), None) if !v.stream => (Source::Pcm(p), p.rate, usize::from(p.channels)),
                (Loaded::Stream(f), Some(r)) => (Source::Ring(r), f.info.rate, usize::from(f.info.channels)),
                _ => {
                    // (a streamed voice whose stream is gone: it ends)
                    v.state = VState::Ended;
                    continue;
                }
            };
            let want = gains_of(v, ch, volume);
            if v.fresh {
                v.cur = want;
                v.fresh = false;
            }
            let step = f64::from(rate) / f64::from(RATE) * f64::from(v.pitch);
            let out = if effects { &mut *vbuf } else { &mut *bus };
            let ended = mix_frames(v, src, frames, step, want, out, &mut s.underruns);
            if stream.as_ref().and_then(|st| st.ring.as_ref()).is_some_and(Ring::half_used) {
                stream_wants = true;
            }
            v.cur = want;
            if ended || v.state == VState::Fading {
                v.state = VState::Ended;
            }
            if !effects {
                continue;
            }
            // (a voice with effects: through its low pass, into the bus, and its send into its mod's reverb)
            if v.lowpass > 0.0 {
                for (c, z) in vbuf.iter_mut().zip(v.lp_z.iter_mut()) {
                    v.lp.run(&mut c[..frames], z);
                }
            }
            for (b, x) in bus.iter_mut().zip(vbuf.iter()) {
                for k in 0..frames {
                    b[k] += x[k];
                }
            }
            let rv = if v.wet > 0.0 { s.owners.get_mut(&v.owner).and_then(|o| o.reverb.as_deref_mut()) } else { None };
            if let Some(rv) = rv {
                for (sd, x) in rv.send.iter_mut().zip(vbuf.iter()) {
                    for k in 0..frames {
                        sd[k] += x[k] * v.wet;
                    }
                }
                // (it rings on for its decay after this frame, and a little more)
                rv.tail = rv.dsp.params.decay_ns * i64::from(RATE) / 1_000_000_000 + i64::from(RATE / 10);
                rv.ringing = true;
            }
        }
        // (the mods' reverbs, wet, onto the bus)
        for rv in s.owners.values_mut().filter_map(|o| o.reverb.as_deref_mut()) {
            if !rv.ringing {
                continue;
            }
            {
                let [wl, wr] = &mut *wetbuf;
                let [sl, sr] = &rv.send;
                rv.dsp.process(
                    &[Some(&sl[..frames]), Some(&sr[..frames])],
                    &mut [Some(&mut wl[..frames]), Some(&mut wr[..frames])],
                    frames,
                );
            }
            for (b, w) in bus.iter_mut().zip(wetbuf.iter()) {
                for i in 0..frames {
                    b[i] += w[i];
                }
            }
            for c in &mut rv.send {
                c[..frames].fill(0.0);
            }
            rv.tail -= frames as i64;
            if rv.tail <= 0 {
                // (rung out: at rest, its lines cleared, so its next sound starts from silence)
                rv.ringing = false;
                rv.dsp.clear();
            }
        }
        if stream_wants {
            s.kick = true;
        }
        // (the limiter over the sum: fast attack (the frame's own peak), ~50 ms release (0.0004 a sample at 48 kHz),
        // one gain for every channel so the picture does not move)
        let mut lim = f32::from_bits(self.limiter.load(Ordering::Relaxed));
        let mut x = [0f32; 8];
        let used = channels.min(8);
        for (i, f) in pcm.chunks_exact_mut(channels).enumerate() {
            let mut peak = 0f32;
            for c in 0..used {
                x[c] = f32::from(f[c]) / 32768.0 + if c < 2 { bus[c][i] } else { 0.0 };
                peak = peak.max(x[c].abs());
            }
            let want = if peak > LIMIT { LIMIT / peak } else { 1.0 };
            lim = if want < lim { want } else { lim + (want - lim) * 0.0004 };
            // (snapped to rest within 0.05 %: a float's step near 1 stalls the rise short of it)
            if lim > 0.9995 && want >= 1.0 {
                lim = 1.0;
            }
            for c in 0..used {
                // (at rest with a silent bus, the game's sample comes back as it was)
                f[c] = (x[c] * lim * 32768.0).clamp(-32768.0, 32767.0).round_ties_even() as i16;
            }
        }
        self.limiter.store(lim.to_bits(), Ordering::Relaxed);
        self.shared.relive(s);
        drop(g);
        if stream_wants {
            // (a ring half used: topped up now, not at the decoding thread's next tick)
            self.shared.work.notify_all();
        }
    }

    // ---- the game's groups ----

    fn groups(&self) -> MutexGuard<'_, groups::Groups> {
        self.groups.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A group's gain (0 to 1) from now, reached over `fade` seconds (0: within the next audio frame).
    pub fn group_set(&self, group: usize, gain: f64, fade: f64) {
        let mut g = self.groups();
        g.set(group, gain, fade);
        self.groups_on.store(g.active(), Ordering::Release);
    }

    /// The gain a group is asked to be at.
    #[must_use]
    pub fn group_target(&self, group: usize) -> f64 {
        self.groups().target(group)
    }

    /// A duck: the music held at `gain` while it stands, reached over `attack`; its id, `None` when [`DUCKS`] stand.
    pub fn duck_add(&self, gain: f64, attack: f64, release: f64) -> Option<u32> {
        let mut g = self.groups();
        let id = g.duck_add(gain, attack, release);
        self.groups_on.store(g.active(), Ordering::Release);
        id
    }

    /// A duck gone: the music comes back over its release when it was the lowest.
    pub fn duck_remove(&self, id: u32) {
        let mut g = self.groups();
        g.duck_remove(id);
        self.groups_on.store(g.active(), Ordering::Release);
    }

    /// An audio frame of `frames` samples at [`RATE`]: each group's gain at its start and at its end (the music's with
    /// the ducks in it), the fades moved on. `None` when every group is at 1 and stays there: one atomic load.
    pub fn groups_frame(&self, frames: usize) -> Option<([f32; GROUPS], [f32; GROUPS])> {
        if !self.groups_on.load(Ordering::Acquire) {
            return None;
        }
        let mut g = self.groups();
        let r = g.frame(frames);
        self.groups_on.store(g.active(), Ordering::Release);
        r
    }

    // ---- for tests ----

    /// Whether no file is queued or being decoded and no streamed voice waits for its decoder.
    #[must_use]
    pub fn idle(&self) -> bool {
        let s = self.lock();
        s.queue.is_empty() && !s.decoding && s.streams.values().all(|st| !st.busy && st.phase != SPhase::New)
    }

    /// Whether every streamed voice's ring is full (or holds its sound's end) and none waits for its decoder; when
    /// not, the decoding thread is woken.
    #[must_use]
    pub fn streams_settled(&self) -> bool {
        let mut s = self.lock();
        let settled = s.streams.iter().all(|(k, st)| {
            !st.busy && st.phase != SPhase::New && (s.orphan(*k) || st.ring.as_ref().is_none_or(Ring::settled))
        });
        if !settled {
            s.kick = true;
            self.shared.work.notify_all();
        }
        settled
    }

    /// How many times a streamed voice's ring ran dry.
    #[must_use]
    pub fn stream_underruns(&self) -> u64 {
        self.lock().underruns
    }

    /// The memory a mod's sounds may hold ([`BYTES_PER_MOD`] unless a test sets it lower), from the next load.
    pub fn set_bytes_cap(&self, bytes: usize) {
        self.lock().bytes_cap = bytes;
    }
}

/// Where a sound at `at` is heard from a camera at `eye` looking at `target` (metres; y is up): its gain, 1 up to
/// `near` metres, falling as near / distance beyond it and to 0 at `far` (faded over the last quarter of the way from
/// near to far), and its side, the sine of its angle off the view to the right (-1 left, 1 right; 0 ahead, behind or
/// on the eye).
#[must_use]
pub fn spatial(eye: [f64; 3], target: [f64; 3], at: [f64; 3], near: f64, far: f64) -> (f64, f64) {
    let near = if near > 0.0 { near } else { 0.1 };
    // (a NaN far is twice near too)
    let far = if far > near { far } else { near * 2.0 };
    let d = [at[0] - eye[0], at[1] - eye[1], at[2] - eye[2]];
    let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    let mut gain = if dist <= near { 1.0 } else { near / dist };
    let fade_from = far - (far - near) * 0.25;
    if dist >= far {
        gain = 0.0;
    } else if dist > fade_from {
        gain *= (far - dist) / (far - fade_from);
    }
    // (the view's right is forward x up, flattened to the ground, so a camera looking down still pans)
    let (rx, rz) = (-(target[2] - eye[2]), target[0] - eye[0]);
    let rl = (rx * rx + rz * rz).sqrt();
    if rl.is_nan() || rl <= 1e-9 || dist.is_nan() || dist <= 1e-6 {
        return (gain, 0.0);
    }
    let pan = (d[0] * rx / rl + d[2] * rz / rl) / dist;
    (gain, pan.clamp(-1.0, 1.0))
}

#[cfg(test)]
mod tests;
