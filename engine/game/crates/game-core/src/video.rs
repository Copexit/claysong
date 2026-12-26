//! The game side of the frame's video and input glue: the camera's turn speed, the movie frames, the whole-frame
//! counters, the loops of one pose, the clayflute's note wait and the real-time step.
//!
//! These are the parts of host/nn_vi.c and host/nn_hid.c that read or write the game (its registers at a hook site,
//! its memory) and the rules and state they keep, with their engine callbacks beside them. The
//! host keeps what is the host's: the vsync ticker, the display pacing and the frame rate cap it paces to
//! (`fps_refresh`), the HDR and VRR answers, the dynamic resolution and the scene format (the renderer's), the HID
//! devices and the note controls' bindings. What the host called before is a function here that `longshot-game` calls
//! through `game.h`:
//!
//! | C (host) | Rust |
//! |---|---|
//! | `fps_refresh`'s `fps_now` (read by the game's counters) | [`set_frame_cap`] (the host says the cap it paces at) |
//! | `GetSystemTick`'s `hos_gfx_module = x19` at LR `0x8348c770` | [`clock_read`] |
//! | `realtime_step` (the game's part), from `hos_vi_native_presented` | [`presented`] |
//! | `hos_camera_scale`, `camera_scale` | [`camera_scale`], [`set_camera_speed`], [`camera_scale_of`] |
//! | `hos_movie_frames` | [`movie_frames`] |
//! | `movie_seen_at` (read by `fps_refresh`'s movie pacing) | [`movie_seen_ns`] |
//! | `hos_frame_seconds_bits` (read by host/input_movie.c) | [`frame_seconds`], [`frame_seconds_bits`] |
//! | `hos_step_probe` (read by host/input_movie.c) | [`step_object`] |
//! | `carry_fractions` | [`carry_fractions`] |
//! | `hos_frame_whole`, `hos_frame_whole_times` | [`frame_whole`], [`frame_whole_times`] |
//! | `hos_loop_step`, `hos_loop_pose` | [`loop_step`], [`loop_pose`] |
//! | `hos_oc_wait`, `hos_oc_last_kind` (read by nn_hid.c) | [`note_wait`], [`note_kind`], [`notes_add_only`] |
//! | `oc_notes`' stale wait and its log line | [`note_wait_poll`] |
//!
//! **Knobs.** What the C read from the renderer's numbered options at each present is read the same way by
//! [`presented`] into atomics: the Camera speed row (its old option number 48: percent, 100 the game's own) into
//! [`camera_scale`], and Game speed's Real time (option 0: 1 Real time, the default; 0 Per frame) into
//! [`real_time`]. The environment switches (gpu/vk/switches.def) are read once, as the C did: [`Switches`].

use core::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use game_sites::SiteCx;
use game_sites::rules::{self, ValueId};
use guest::GuestCtx;

use crate::layout::video as layout;

/// A lock that a panic elsewhere did not leave unusable (the game build aborts on a panic; tests go on).
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---- the environment switches ----

/// The environment switches the video side reads, once at their first use (each has its row in
/// gpu/vk/switches.def). [`Switches::default`] is the shipping value of each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "one switch a field, as switches.def has them")]
pub struct Switches {
    /// `HOS_FPS_STEP` (on): above or below a 60 cap the game steps by the frames' own time.
    pub fps_step: bool,
    /// Always on (the C's `HOS_FPS_MOVIE`, gone): a movie player's frame count follows the frames' own time.
    pub fps_movie: bool,
    /// Always on (the C's `HOS_FRAME_CARRY`, gone): at a 60 cap, a step that is not a whole frame keeps its fractions in the counters.
    pub frame_carry: bool,
    /// `HOS_FPS_LOG` (off): the limiter, the game clock and the whole-frame counters logged now and then.
    pub fps_log: bool,
    /// `HOS_FPS_TARGET` (0, left alone): the engine's frame limiter held at least at this rate.
    pub fps_target: i32,
    /// 5 (the C's `HOS_REALTIME_WINDOW`, gone): how many frames (1 to 5) the real-time step averages.
    pub realtime_window: usize,
}

impl Default for Switches {
    fn default() -> Self {
        Self { fps_step: true, fps_movie: true, frame_carry: true, fps_log: false, fps_target: 0, realtime_window: 5 }
    }
}

impl Switches {
    /// The switches as the host's environment sets them.
    #[must_use]
    pub fn read() -> Self {
        let d = Self::default();
        // (HOS_FPS_MOVIE, HOS_FRAME_CARRY and HOS_REALTIME_WINDOW were the C's A/Bs of settled steps: gone, their
        // defaults kept)
        Self {
            fps_step: switch_on("HOS_FPS_STEP", d.fps_step),
            fps_log: switch_on("HOS_FPS_LOG", d.fps_log),
            fps_target: host_sys::paths::switch("HOS_FPS_TARGET").map_or(0, |v| atoi(&v)),
            ..d
        }
    }
}

/// The switches, read at the first ask.
fn switches() -> &'static Switches {
    static S: OnceLock<Switches> = OnceLock::new();
    S.get_or_init(Switches::read)
}

/// Whether a switch's value says off (`env_value_off`): empty, `0`, `false`, `off` or `no`, any case, the spaces
/// around it not counted.
fn value_off(v: &str) -> bool {
    let t = v.trim_start_matches([' ', '\t']).trim_end_matches([' ', '\t', '\r', '\n']);
    t.is_empty() || ["0", "false", "off", "no"].iter().any(|w| t.eq_ignore_ascii_case(w))
}

/// A switch read as `env_on_or`: `default` when it is unset, else on unless its value says off.
fn switch_on(name: &str, default: bool) -> bool {
    host_sys::paths::switch(name).map_or(default, |v| !value_off(&v))
}

/// C's `atoi`, which the C read these numbers with: spaces skipped, a sign, the decimal digits that follow; 0 when
/// there are none.
fn atoi(s: &str) -> i32 {
    let t = s.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    let (neg, digits) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let mut n: i64 = 0;
    for b in digits.bytes().take_while(u8::is_ascii_digit) {
        n = (n * 10 + i64::from(b - b'0')).min(i64::from(i32::MAX) + 1);
    }
    (if neg { -n } else { n }).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

// ---- the frame rate cap, the graphics module and the frame's seconds ----

/// The console's frame rate: the cap at which the game makes its own step.
pub const CAP_CONSOLE: u32 = 60;

/// The frame rate cap the host paces at now (`fps_now`), 0 before its first decision.
static FRAME_CAP: AtomicU32 = AtomicU32::new(0);
/// The graphics module (`hos_gfx_module`), 0 before the host saw its clock read.
static GRAPHICS_MODULE: AtomicU64 = AtomicU64::new(0);
/// The frame's seconds as a float's bits while the frames' own time is the step, 0 while the step is the game's own
/// (`hos_frame_seconds_bits`; the data rule frame.seconds holds the same).
static FRAME_SECONDS: AtomicU32 = AtomicU32::new(0);

/// The host decided the frame rate cap it paces at (`fps_refresh`): 30, 45, 60, 61 to 1000 (1000 uncapped), or the movie
/// pacing's 240 while a movie plays at the console's cap. The game's counters read it from any thread.
pub fn set_frame_cap(fps: u32) {
    FRAME_CAP.store(fps, Ordering::Relaxed);
}

/// The frame rate cap the host paces at, `None` before its first decision.
#[must_use]
pub fn frame_cap() -> Option<u32> {
    Some(FRAME_CAP.load(Ordering::Relaxed)).filter(|&c| c != 0)
}

/// The return address [`clock_read`] looks for (the host compares it inline and calls only there).
pub const CLOCK_READ_LR: u64 = layout::GRAPHICS_MODULE_CLOCK_READ_RETURN;

/// The host's `GetSystemTick` was called (host/hos_thread.c): when the call returns to the graphics module's frame-end
/// clock read, `x19` is the module, which the real-time step and the counters read.
pub fn clock_read(lr: u64, x19: u64) {
    if lr == CLOCK_READ_LR {
        GRAPHICS_MODULE.store(x19, Ordering::Relaxed);
    }
}

/// The graphics module, `None` before its first frame-end clock read.
#[must_use]
pub fn graphics_module() -> Option<u64> {
    Some(GRAPHICS_MODULE.load(Ordering::Relaxed)).filter(|&m| m != 0)
}

/// The data rule frame.seconds, which the sites `frame.stepDivide` and `frame.globalStepDivide` read inline.
fn seconds_rule() -> Option<ValueId> {
    static V: OnceLock<Option<ValueId>> = OnceLock::new();
    *V.get_or_init(|| ValueId::by_name("frame.seconds"))
}

/// The data rule `frame.stepObject`, which the lifted code writes (`f_80706be0`'s object).
fn step_object_rule() -> Option<ValueId> {
    static V: OnceLock<Option<ValueId>> = OnceLock::new();
    *V.get_or_init(|| ValueId::by_name("frame.stepObject"))
}

fn set_frame_seconds_bits(bits: u32) {
    FRAME_SECONDS.store(bits, Ordering::Relaxed);
    if let Some(v) = seconds_rule() {
        rules::set_value(v, u64::from(bits));
    }
}

/// The frame's seconds as a float's bits, 0 while the step is the game's own.
#[must_use]
pub fn frame_seconds_bits() -> u32 {
    FRAME_SECONDS.load(Ordering::Relaxed)
}

/// The frame's seconds while the frames' own time is the game's step (a cap other than 60), `None` while the step is
/// the game's own.
#[must_use]
pub fn frame_seconds() -> Option<f32> {
    Some(frame_seconds_bits()).filter(|&b| b != 0).map(f32::from_bits)
}

/// The game's step object (`f_80706be0`'s; its +0xd58 the game clock in 60ths), `None` while the lift has no
/// frame-time hook in this build or the game has not stepped yet.
#[must_use]
pub fn step_object() -> Option<u64> {
    step_object_rule().map(rules::value).filter(|&o| o != 0)
}

// ---- the camera's turn speed (the sites camera.*Speed*) ----

/// The right stick's camera turn speeds' scale (`f_80643f10` and three more), a float's bits: 1.0 as shipped.
static CAMERA_SCALE: AtomicU32 = AtomicU32::new(0x3f80_0000);

/// The scale of a Camera speed in percent: 50 to 400 percent of the game's own turn speed; anything else (no
/// renderer's menu answered) the game's. Even the fastest of the game's own camera speeds turned slowly for players;
/// the game's setting still picks the speed this multiplies.
#[must_use]
pub fn camera_scale_of(percent: i32) -> f32 {
    (if (50..=400).contains(&percent) { percent } else { 100 }) as f32 / 100.0
}

/// Sets the camera's turn scale from a Camera speed in percent ([`camera_scale_of`]).
pub fn set_camera_speed(percent: i32) {
    CAMERA_SCALE.store(camera_scale_of(percent).to_bits(), Ordering::Relaxed);
}

/// What the camera's turn speeds are multiplied by now (1.0: the game's own).
#[must_use]
pub fn camera_scale() -> f32 {
    f32::from_bits(CAMERA_SCALE.load(Ordering::Relaxed))
}

/// At a turn-speed function's return: `s0`, the speed it returns, times `scale`; at exactly 1.0 the register is left as
/// the game left it (its upper half too).
#[allow(clippy::float_cmp, reason = "exactly 100 % leaves the register untouched, as the C did")]
pub fn turn_speed(g: &mut GuestCtx<'_>, scale: f32) {
    if scale != 1.0 {
        let t = g.vreg_f32(0) * scale;
        g.set_vreg_f32(0, t);
    }
}

/// `camera.yawSpeed` (return).
pub(crate) fn on_camera_yaw_speed(cx: &mut SiteCx<'_, '_>) -> i32 {
    turn_speed(cx.guest(), camera_scale());
    0
}

/// `camera.pitchSpeed` (return).
pub(crate) fn on_camera_pitch_speed(cx: &mut SiteCx<'_, '_>) -> i32 {
    turn_speed(cx.guest(), camera_scale());
    0
}

/// `camera.yawSpeedLevel2` (return).
pub(crate) fn on_camera_yaw_speed_level2(cx: &mut SiteCx<'_, '_>) -> i32 {
    turn_speed(cx.guest(), camera_scale());
    0
}

/// `camera.pitchSpeedLevel2` (return).
pub(crate) fn on_camera_pitch_speed_level2(cx: &mut SiteCx<'_, '_>) -> i32 {
    turn_speed(cx.guest(), camera_scale());
    0
}

// ---- Game speed's Real time ----

/// Game speed is Real time (the default), not Per frame: read from the renderer's row at each present.
static REAL_TIME: AtomicBool = AtomicBool::new(true);

/// Whether Game speed is Real time (the game's time follows the clock), not Per frame (a 60th each frame).
#[must_use]
pub fn real_time() -> bool {
    REAL_TIME.load(Ordering::Relaxed)
}

// ---- the movie frames (the site movie.frameCount) ----

/// How many movie players keep a fraction of their own.
const MOVIE_PLACES: usize = 16;

#[derive(Debug, Clone, Copy)]
struct MoviePlace {
    player: u64,
    used: u64,
    part: f64,
}

/// The movie players' fractions of a 60th, carried from one update to their next.
///
/// A movie's frame count, while the frames' time is given (a Frame rate cap other than 60), steps by how many 60ths
/// of a second this update of that player is worth, the rest carried to its next one, so the count the cutscene's cues
/// are placed by keeps the clock as the movie's picture does (otherwise the narration runs ahead above 60 fps). The
/// step is more than 1 when a frame takes longer than a 60th (up to 4), and the count then passes values over: the
/// timeline does not need each one, it fires the events whose time lies between its last frame and the new one
/// (`f_8124cfc0`). Measured at 36 fps under a cap of 120, steps of 1 and 2 all the way: every narration line and the
/// rumble as at 60.
#[derive(Debug, Clone)]
pub struct MovieCarry {
    places: [MoviePlace; MOVIE_PLACES],
    calls: u64,
    made: u32,
}

impl Default for MovieCarry {
    fn default() -> Self {
        Self::new()
    }
}

impl MovieCarry {
    /// No player seen yet.
    #[must_use]
    pub const fn new() -> Self {
        Self { places: [MoviePlace { player: 0, used: 0, part: 0.0 }; MOVIE_PLACES], calls: 0, made: 0 }
    }

    /// The 60ths this update of `player` is worth for a frame of `secs` seconds.
    ///
    /// A player not seen yet takes the place used longest ago, so a movie that plays keeps its own while others come
    /// and go (its count is exact while no more than 16 players, itself among them, update in turn). It starts at a
    /// part of a 60th drawn from a hash of how many places were made: with that many players at once every update is
    /// a first one, and each count then still grows by the frames' time on average instead of standing still (a
    /// sequence with a fixed step, the golden ratio's multiples, stood still for one player in 233).
    pub fn frames(&mut self, player: u64, secs: f32) -> u32 {
        let i = match self.places.iter().position(|p| p.player == player) {
            Some(i) => i,
            None => {
                let x = fmix32(self.made);
                self.made = self.made.wrapping_add(1);
                // (the first of the places used longest ago)
                let i = self.places.iter().enumerate().min_by_key(|(_, p)| p.used).map_or(0, |(i, _)| i);
                self.places[i] = MoviePlace { player, used: self.places[i].used, part: f64::from(x) / 4_294_967_296.0 };
                i
            }
        };
        self.calls += 1;
        let p = &mut self.places[i];
        p.used = self.calls;
        p.part += f64::from(secs) * 60.0;
        let n = p.part as u32;
        p.part -= f64::from(n);
        n
    }
}

/// MurmurHash3's last step (`fmix32`).
#[must_use]
fn fmix32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x85eb_ca6b);
    x ^= x >> 13;
    x = x.wrapping_mul(0xc2b2_ae35);
    x ^ (x >> 16)
}

static MOVIES: Mutex<MovieCarry> = Mutex::new(MovieCarry::new());
/// The host clock at the last movie player's update, 0 before the first (`movie_seen_at`).
static MOVIE_SEEN_AT: AtomicI64 = AtomicI64::new(0);

/// How many 60ths of a second this update of the movie player at `player` is worth (`hos_movie_frames`; the lifted
/// `f_83b7c710` calls it once per update of a movie player): 1, the game's own step, while the step is the game's own
/// or with `HOS_FPS_MOVIE=0`.
///
/// First of all it stamps the time of the update ([`movie_seen_ns`]): a fresh stamp means a movie is playing, and the
/// host's pacing then goes to 240 fps at the console's cap (issue #73), since the player takes at most one picture
/// per update and a 60 fps loop undersupplies a 59.95-picture-second movie.
pub fn movie_frames(player: u64) -> u32 {
    MOVIE_SEEN_AT.store(host_sys::time::now_ns(), Ordering::Relaxed);
    let bits = frame_seconds_bits();
    if bits == 0 || !switches().fps_movie {
        return 1;
    }
    lock(&MOVIES).frames(player, f32::from_bits(bits))
}

/// When a movie player last updated (the host clock's nanoseconds), `None` before any: the host's movie pacing
/// counts a movie as over a quarter second after its last update.
#[must_use]
pub fn movie_seen_ns() -> Option<i64> {
    Some(MOVIE_SEEN_AT.load(Ordering::Relaxed)).filter(|&t| t != 0)
}

/// A movie plays: a movie player updated within the last quarter second (`hos_movie_playing`).
#[must_use]
pub fn movie_playing() -> bool {
    movie_seen_ns().is_some_and(|t| host_sys::time::now_ns() - t < MOVIE_LIVE_NS)
}

/// How long after a movie player's last update its movie counts as playing.
pub const MOVIE_LIVE_NS: i64 = 250_000_000;

/// `movie.frameCount`'s work (replace `add w8, w8, #1`): the count steps by `frames` 60ths, a 32-bit add as the game's.
pub fn movie_count_step(g: &mut GuestCtx<'_>, frames: u32) {
    let w = g.w(8).wrapping_add(frames);
    g.set_w(8, w);
}

/// `movie.frameCount` (replace `add w8, w8, #1`; the player in `x20`).
pub(crate) fn on_movie_frame_count(cx: &mut SiteCx<'_, '_>) -> i32 {
    let g = cx.guest();
    let n = movie_frames(g.x(20));
    movie_count_step(g, n);
    0
}

// ---- the whole-frame counters (the sites frame.whole*) ----

/// Whether the whole-frame counters and the loops keep the fractions of the game's step (`carry_fractions`): while
/// the frames' own time is the step (a cap other than 60), and at a cap of 60 while the rate the game was given
/// (the graphics module's nominal rate, the real-time step's) makes a step 60 / rate that is not a whole frame
/// (`HOS_FRAME_CARRY`, on). 46 fps steps 1.30, and the game's cuts counted 46 whole frames a second, not 60: the time
/// of day, the water's ripples, the floor web and the Scarecrow's Song ran at 77 %. A rate of 60, 30, 20 or 15, Per
/// frame's 60, and a cap above 60 without the frames' time are cut as the game cuts them.
#[must_use]
pub fn carry_fractions() -> bool {
    carry_fractions_with(frame_seconds_bits(), switches().frame_carry, graphics_module(), frame_cap())
}

/// [`carry_fractions`] for these inputs: the rate is read where the game reads it, so the decision follows the step
/// the game makes from it.
#[must_use]
pub fn carry_fractions_with(seconds_bits: u32, frame_carry: bool, module: Option<u64>, cap: Option<u32>) -> bool {
    if seconds_bits != 0 {
        return true;
    }
    let Some(module) = module.filter(|_| frame_carry && cap == Some(CAP_CONSOLE)) else { return false };
    let Some(rate) = layout::NOMINAL_RATE.read(module) else { return false };
    (15..=60).contains(&rate) && 60 % rate != 0
}

/// How many counters keep a fraction of their own.
const WHOLE_SLOTS: usize = 64;

/// A float cut to a whole number as the lifted code cuts it: toward zero, NaN and below zero 0, at most `0x7fffffff`
/// (the counts are small and positive).
#[must_use]
pub fn whole_cut(f: f32) -> u32 {
    if f.is_nan() || f <= 0.0 {
        0
    } else if f >= 2_147_483_648.0 {
        0x7fff_ffff
    } else {
        f as u32
    }
}

/// Whole frames out of a frame step that can be under one, for the game's counters that add the step (or the step
/// times a whole number) cut to whole frames.
///
/// At the console's 60 fps the step is 1 and they count frames. Under a cap above 60 the step is the frame's own time
/// (0.42 at 144 fps), cut to 0 every frame, and the counter never moves, so what waits on it never comes: the pick-up
/// indicator above Hero's head counts the rupees shown up to the wallet's and fades only when they meet; it stayed
/// at the old count until a door or a talk replaced it. While the fractions are carried the amount is added to the
/// counter's own remainder and the whole frames in it are handed out, so the counter moves at the game's rate whatever
/// the frame rate. One remainder per counter address (or per object: each water surface keeps its own), reused oldest
/// first: 64, since a scene's water surfaces each take one every frame, and more of them than slots would evict each
/// other in turn, every one starting again from 0 and standing still.
#[derive(Debug, Clone)]
pub struct FrameWhole {
    at: [u64; WHOLE_SLOTS],
    rem: [f32; WHOLE_SLOTS],
    used: [u32; WHOLE_SLOTS],
    calls: u32,
}

impl Default for FrameWhole {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameWhole {
    /// No counter seen yet.
    #[must_use]
    pub const fn new() -> Self {
        Self { at: [0; WHOLE_SLOTS], rem: [0.0; WHOLE_SLOTS], used: [0; WHOLE_SLOTS], calls: 0 }
    }

    /// The whole frames the counter keyed `at` takes for `amount_bits` (a float's bits) of the step: its fraction
    /// carried when `carry`, else cut as the game cuts it.
    pub fn whole(&mut self, at: u64, amount_bits: u32, carry: bool) -> u32 {
        let amount = f32::from_bits(amount_bits);
        if !carry || amount.is_nan() || amount <= 0.0 || amount >= 2_147_483_648.0 {
            return whole_cut(amount);
        }
        self.calls = self.calls.wrapping_add(1);
        let mut slot = None;
        let mut oldest = 0;
        for i in 0..WHOLE_SLOTS {
            if self.at[i] == at {
                slot = Some(i);
                break;
            }
            if self.used[i] < self.used[oldest] {
                oldest = i;
            }
        }
        let slot = slot.unwrap_or_else(|| {
            self.at[oldest] = at;
            self.rem[oldest] = 0.0;
            oldest
        });
        self.used[slot] = self.calls;
        let sum = self.rem[slot] + amount;
        let whole = whole_cut(sum);
        self.rem[slot] = sum - whole as f32;
        whole
    }

    /// The whole substeps of the amount, `times` substeps a frame, for a counter that runs that many a frame (the
    /// water's ripple simulation, `f_800672e0`). The game cuts the amount and then multiplies, so above 60 fps a frame
    /// ran all its substeps or none, and the ripples stood still for a frame and then jumped. Carried, the substeps are
    /// handed out instead (2 or 3 of 4 a frame at 108 fps).
    pub fn whole_times(&mut self, at: u64, amount_bits: u32, times: u32, carry: bool) -> u32 {
        let amount = f32::from_bits(amount_bits);
        if !carry {
            return whole_cut(amount).wrapping_mul(times);
        }
        self.whole(at, (amount * times as f32).to_bits(), true)
    }
}

/// `HOS_FPS_LOG`'s count of what the counters took: every 3000 calls, the whole frames against the step they were
/// handed, 1.000 while their fractions are kept, under 1 while they are cut ((int)(2 * 1.30) / 2.6 = 0.77 for the time
/// of day at 46 fps).
#[derive(Debug, Clone, Default)]
struct WholeSeen {
    asked: f64,
    given: u64,
    calls: u64,
}

impl WholeSeen {
    const fn new() -> Self {
        Self { asked: 0.0, given: 0, calls: 0 }
    }

    /// Counts a call; the log line when one is due.
    fn seen(&mut self, amount_bits: u32, times: u32, whole: u32, carry: bool) -> Option<String> {
        let amount = f32::from_bits(amount_bits);
        if amount.is_nan() || amount <= 0.0 || amount >= 2_147_483_648.0 {
            return None;
        }
        self.asked += f64::from(amount) * f64::from(times);
        self.given += u64::from(whole);
        self.calls += 1;
        if !self.calls.is_multiple_of(3000) {
            return None;
        }
        let line = format!(
            "vi: whole-frame counters took {} whole frames for {:.1} of the step ({:.3}), fractions {}",
            self.given,
            self.asked,
            self.given as f64 / self.asked,
            if carry { "kept" } else { "cut" }
        );
        self.asked = 0.0;
        self.given = 0;
        Some(line)
    }
}

struct WholeState {
    counters: FrameWhole,
    seen: WholeSeen,
}

/// The counters' remainders (the game's update threads take them in turn).
static WHOLE: Mutex<WholeState> = Mutex::new(WholeState { counters: FrameWhole::new(), seen: WholeSeen::new() });

/// The whole frames the game counter keyed `at` takes for `amount_bits` of the frame step (`hos_frame_whole`).
pub fn frame_whole(at: u64, amount_bits: u32) -> u32 {
    count_whole(at, amount_bits, None)
}

/// The whole substeps a counter of `times` substeps a frame runs (`hos_frame_whole_times`).
pub fn frame_whole_times(at: u64, amount_bits: u32, times: u32) -> u32 {
    count_whole(at, amount_bits, Some(times))
}

fn count_whole(at: u64, amount_bits: u32, times: Option<u32>) -> u32 {
    let log = switches().fps_log;
    let (whole, line) = {
        let mut s = lock(&WHOLE);
        let carry = carry_fractions();
        let whole = match times {
            None => s.counters.whole(at, amount_bits, carry),
            Some(t) => s.counters.whole_times(at, amount_bits, t, carry),
        };
        let line = if log { s.seen.seen(amount_bits, times.unwrap_or(1), whole, carry) } else { None };
        (whole, line)
    };
    if let Some(line) = line {
        host_sys::log::info(&line);
    }
    whole
}

/// A `frame.whole*` site's work (replace the cut of `s0` to a whole number): register `dest` = the whole frames
/// of `s0` for the counter keyed `key`.
fn whole_into(g: &mut GuestCtx<'_>, dest: usize, key: u64) {
    let whole = frame_whole(key, g.vreg_u64(0) as u32);
    g.set_w(dest, whole);
}

/// `frame.wholePickup`: `x12`, the pick-up indicator's step.
pub(crate) fn on_frame_whole_pickup(cx: &mut SiteCx<'_, '_>) -> i32 {
    let g = cx.guest();
    let key = g.x(19).wrapping_add(layout::PICKUP_SHOWN);
    whole_into(g, 12, key);
    0
}

/// `frame.wholeWater`'s work: `w9` the whole substeps of the water's ripples (keyed by the surface, `x21`), and
/// `w8`, which the game multiplies `w9` by, 1 (the substeps are already in `w9`).
pub fn whole_water(g: &mut GuestCtx<'_>) {
    let whole = frame_whole_times(g.x(21), g.vreg_u64(0) as u32, g.w(8));
    g.set_w(9, whole);
    g.set_x(8, 1);
}

/// `frame.wholeWater`.
pub(crate) fn on_frame_whole_water(cx: &mut SiteCx<'_, '_>) -> i32 {
    whole_water(cx.guest());
    0
}

/// `frame.wholeTimeOfDay`: `w8`.
pub(crate) fn on_frame_whole_time_of_day(cx: &mut SiteCx<'_, '_>) -> i32 {
    let g = cx.guest();
    let key = g.x(19).wrapping_add(layout::TIME_OF_DAY);
    whole_into(g, 8, key);
    0
}

/// `frame.wholeScarecrowPlay`: `w8`, the song's elapsed frames.
pub(crate) fn on_frame_whole_scarecrow_play(cx: &mut SiteCx<'_, '_>) -> i32 {
    let g = cx.guest();
    let key = g.x(19).wrapping_add(layout::SCARECROW_ELAPSED);
    whole_into(g, 8, key);
    0
}

/// `frame.wholeScarecrowLast`: `w8`, the song's elapsed frames (the same counter as `frame.wholeScarecrowPlay`'s).
pub(crate) fn on_frame_whole_scarecrow_last(cx: &mut SiteCx<'_, '_>) -> i32 {
    on_frame_whole_scarecrow_play(cx)
}

/// `frame.wholeScarecrowRecord`: `w8`, keyed by the counter's own address in `x9`.
pub(crate) fn on_frame_whole_scarecrow_record(cx: &mut SiteCx<'_, '_>) -> i32 {
    let g = cx.guest();
    let key = g.x(9);
    whole_into(g, 8, key);
    0
}

/// `frame.wholeFloorWeb`: `w22`.
pub(crate) fn on_frame_whole_floor_web(cx: &mut SiteCx<'_, '_>) -> i32 {
    let g = cx.guest();
    let key = g.x(19).wrapping_add(layout::FLOOR_WEB);
    whole_into(g, 22, key);
    0
}

// ---- the loops of one pose (the sites anim.loop*) ----

/// How many animation entries keep a fraction of their own.
const LOOP_SLOTS: usize = 4096;
/// How far an entry looks past its hashed place for its own or a free one.
const LOOP_PROBE: usize = 32;

/// Whether a loop from `start_bits` to `end_bits` (floats' bits) is one frame or less: `start < end` and
/// `end - start <= 1` (NaN is not).
#[must_use]
pub fn loop_is_pose(start_bits: u32, end_bits: u32) -> bool {
    let (start, end) = (f32::from_bits(start_bits), f32::from_bits(end_bits));
    end > start && end - start <= 1.0
}

/// The clocks of animations that loop over one frame or less.
///
/// Such a loop is one pose: the frozen Zoras under the ice in adult RiverClan's Domain (start 0, end 1) are drawn from it
/// and stand still. At the console's 60 fps the step is 1, every update lands on the same phase and the pose never
/// changes. Under a cap above 60 the step is the frame's own time (0.36 at 165 fps), the phase moves by it each frame
/// and wraps, so each frame drew a different phase: the Zoras twitched. So the clock's step of such a loop takes
/// whole frames of it, the fractions carried per animation entry (it moves as often as at 60 fps and by the same
/// whole steps), and the time it is drawn at is the loop's start ([`loop_pose_of`]). Longer loops, and every loop
/// while nothing is carried, keep the game's. 4096 entries, found by their address with a short probe: a scene has
/// some hundreds at most, and an entry that finds no place starts again from 0 (a pose that stands still, as it did).
#[derive(Debug, Clone)]
pub struct LoopStep {
    at: [u64; LOOP_SLOTS],
    rem: [f32; LOOP_SLOTS],
}

impl Default for LoopStep {
    fn default() -> Self {
        Self::new()
    }
}

impl LoopStep {
    /// No entry seen yet.
    #[must_use]
    pub const fn new() -> Self {
        Self { at: [0; LOOP_SLOTS], rem: [0.0; LOOP_SLOTS] }
    }

    /// The step (a float's bits) the entry at `at` takes; `timed`: the fractions are carried.
    pub fn step(&mut self, at: u64, step_bits: u32, start_bits: u32, end_bits: u32, timed: bool) -> u32 {
        let step = f32::from_bits(step_bits);
        if !timed || step.is_nan() || step <= 0.0 || !loop_is_pose(start_bits, end_bits) {
            return step_bits;
        }
        let h = ((at.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 40) as u32) as usize % LOOP_SLOTS;
        let k = (0..LOOP_PROBE).find(|k| {
            let a = self.at[(h + k) % LOOP_SLOTS];
            a == 0 || a == at
        });
        let i = (h + k.unwrap_or(0)) % LOOP_SLOTS;
        if self.at[i] != at {
            self.at[i] = at;
            self.rem[i] = 0.0;
        }
        let sum = self.rem[i] + step;
        let whole = if sum >= 2_147_483_648.0 { 2_147_483_648.0 } else { (sum as u32) as f32 };
        self.rem[i] = sum - whole;
        whole.to_bits()
    }
}

/// The time (a float's bits) a skeleton is drawn at, for a clock that may only move in `[start, end]`: the start for
/// a loop of one frame or less while `timed`, else the time as it is.
#[must_use]
pub fn loop_pose_of(time_bits: u32, start_bits: u32, end_bits: u32, timed: bool) -> u32 {
    if timed && loop_is_pose(start_bits, end_bits) { start_bits } else { time_bits }
}

static LOOPS: Mutex<LoopStep> = Mutex::new(LoopStep::new());

/// The step of the animation entry at `at`'s clock (`hos_loop_step`): whole frames for a loop of one frame or less
/// while the fractions are carried ([`carry_fractions`]); else the game's.
pub fn loop_step(at: u64, step_bits: u32, start_bits: u32, end_bits: u32) -> u32 {
    let timed = carry_fractions();
    if !timed || !loop_is_pose(start_bits, end_bits) {
        return step_bits; // (most entries: no lock)
    }
    lock(&LOOPS).step(at, step_bits, start_bits, end_bits, timed)
}

/// The time a skeleton is drawn at (`hos_loop_pose`): [`loop_pose_of`] while the fractions are carried.
#[must_use]
pub fn loop_pose(time_bits: u32, start_bits: u32, end_bits: u32) -> u32 {
    loop_pose_of(time_bits, start_bits, end_bits, carry_fractions())
}

/// `anim.loopStep`'s and `anim.loopStepOther`'s work (replace `fmul s<d>, s8, s<m>`): `s<d>` = the step for the entry
/// at `x20` times `s<m>`, its zero's sign from the operands', through the runtime's exact helper the lift's own
/// multiply falls back to (so the value and FPSR are the Arm ones); `s8` keeps the game's step. An entry whose range
/// cannot be read takes the game's step.
pub fn loop_step_mul(g: &mut GuestCtx<'_>, d: usize, m: usize) {
    let entry = g.x(20);
    let game_step = g.vreg_u64(8) as u32;
    let a = match (layout::ENTRY_LOOP_START.read(entry), layout::ENTRY_LOOP_END.read(entry)) {
        (Some(start), Some(end)) => loop_step(entry, game_step, start, end),
        _ => game_step,
    };
    let b = g.vreg_u64(m) as u32;
    let v = g.fpe_fma32(a, b, (a ^ b) & 0x8000_0000);
    g.set_vreg_u64(d, u64::from(v));
}

/// `anim.loopStep` (replace `fmul s2, s8, s1`).
pub(crate) fn on_anim_loop_step(cx: &mut SiteCx<'_, '_>) -> i32 {
    loop_step_mul(cx.guest(), 2, 1);
    0
}

/// `anim.loopStepOther` (replace `fmul s1, s8, s0`).
pub(crate) fn on_anim_loop_step_other(cx: &mut SiteCx<'_, '_>) -> i32 {
    loop_step_mul(cx.guest(), 1, 0);
    0
}

/// `anim.loopPose`'s work (replace `str s0, [x22]`): the time for drawing stored (the range at +4 and +8 of `x22`);
/// `s0` kept. A range that cannot be read stores `s0` as the game would.
pub fn loop_pose_store(g: &mut GuestCtx<'_>) {
    let pose = g.x(22);
    let time = g.vreg_u64(0) as u32;
    let v = match (layout::POSE_START.read(pose), layout::POSE_END.read(pose)) {
        (Some(start), Some(end)) => loop_pose(time, start, end),
        _ => time,
    };
    // (the game's own store; a pointer the window refuses is written by nobody, where the game's store would fault)
    let _ = layout::POSE_TIME.write(pose, v);
}

/// `anim.loopPose`.
pub(crate) fn on_anim_loop_pose(cx: &mut SiteCx<'_, '_>) -> i32 {
    loop_pose_store(cx.guest());
    0
}

// ---- the clayflute's note wait (the sites clayflute.wait*; read by the host's note controls) ----

/// Whether the clayflute waits for notes, and how.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum NoteWait {
    /// No wait: the note controls are the buttons they always are.
    Off = 0,
    /// A wait for the note buttons: the note controls play the notes.
    Buttons = 1,
    /// A wait of another kind (a dialogue's): the game's own.
    Other = 2,
}

impl NoteWait {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => NoteWait::Buttons,
            2 => NoteWait::Other,
            _ => NoteWait::Off,
        }
    }

    /// What the host's log says of it.
    #[must_use]
    pub fn describe(self) -> &'static str {
        match self {
            NoteWait::Off => "off",
            NoteWait::Buttons => "on (buttons)",
            NoteWait::Other => "on (another way)",
        }
    }
}

/// The song lesson's input kind: it teaches the game's own note buttons, so the note controls add to them and never
/// replace them.
pub const KIND_SONG_LESSON: i32 = 2;

/// Whether an input kind's wait is for the note buttons: 1 and 3 the field clayflute, 2 a song lesson, 7 the DeepWoods
/// maskimps' songs, 10 the scarecrow's recording, 11 its recall; 13, a dialogue's, stays the game's.
#[must_use]
pub fn kind_uses_buttons(kind: i32) -> bool {
    matches!(kind, 1 | 2 | 3 | 7 | 10 | 11)
}

/// Whether the note controls only add to the game's note buttons in a wait of `kind` (the song lesson), rather than
/// take their place.
#[must_use]
pub fn notes_add_only(kind: i32) -> bool {
    kind == KIND_SONG_LESSON
}

static NOTE_WAIT: AtomicU8 = AtomicU8::new(0);
static NOTE_KIND: AtomicI32 = AtomicI32::new(0);
/// Stamped at each tick of the wait's action: a wait nobody ticks is not a wait.
static NOTE_BEAT: AtomicU32 = AtomicU32::new(0);

fn note_arm(kind: i32) {
    let wait = if kind_uses_buttons(kind) { NoteWait::Buttons } else { NoteWait::Other };
    NOTE_WAIT.store(wait as u8, Ordering::Release);
    NOTE_BEAT.fetch_add(1, Ordering::Release);
}

fn note_off() {
    NOTE_WAIT.store(NoteWait::Off as u8, Ordering::Release);
}

/// The note wait as the sites left it (`hos_oc_wait`).
#[must_use]
pub fn note_wait() -> NoteWait {
    NoteWait::from_u8(NOTE_WAIT.load(Ordering::Acquire))
}

/// The input kind of the last wait that began (`hos_oc_last_kind`).
#[must_use]
pub fn note_kind() -> i32 {
    NOTE_KIND.load(Ordering::Acquire)
}

/// `clayflute.waitStart`'s work (after `ldr w1, [x19, #0x20]`): the wait began, for the note buttons or not by its kind
/// (`w1`).
pub fn note_wait_start(g: &GuestCtx<'_>) {
    let kind = g.w(1) as i32;
    NOTE_KIND.store(kind, Ordering::Release);
    note_arm(kind);
    // (a new try at a song: crate::clayflute tells how it is played)
    crate::clayflute::try_started();
}

/// The note wait set as a site would (the clayflute's tests).
#[cfg(test)]
pub(crate) fn force_note_wait_for_tests(w: NoteWait) {
    NOTE_WAIT.store(w as u8, Ordering::Release);
}

/// `clayflute.waitStart`.
pub(crate) fn on_clayflute_wait_start(cx: &mut SiteCx<'_, '_>) -> i32 {
    note_wait_start(cx.guest());
    0
}

/// `clayflute.waitTick` (before `tbz w8, #1` past the tick): not running (bit 1 of `w8` clear), no wait; running,
/// re-armed and the beat stamped.
pub(crate) fn on_clayflute_wait_tick(cx: &mut SiteCx<'_, '_>) -> i32 {
    if (cx.guest().x(8) >> 1) & 1 == 0 {
        note_off();
    } else {
        note_arm(note_kind());
    }
    0
}

/// `clayflute.waitMode` (before the mode check's `b.ne` away): the mode refused (Z clear), no wait.
pub(crate) fn on_clayflute_wait_mode(cx: &mut SiteCx<'_, '_>) -> i32 {
    if !cx.guest().z() {
        note_off();
    }
    0
}

/// `clayflute.waitContext` (before the `cbnz` / `cbz` on the answer): none (`x0` 0), no wait.
pub(crate) fn on_clayflute_wait_context(cx: &mut SiteCx<'_, '_>) -> i32 {
    if cx.guest().x(0) == 0 {
        note_off();
    }
    0
}

/// `clayflute.waitOwner`: as `clayflute.waitContext`.
pub(crate) fn on_clayflute_wait_owner(cx: &mut SiteCx<'_, '_>) -> i32 {
    on_clayflute_wait_context(cx)
}

/// `clayflute.waitDone` (after the done store): no wait.
pub(crate) fn on_clayflute_wait_done(_cx: &mut SiteCx<'_, '_>) -> i32 {
    note_off();
    0
}

/// `clayflute.waitReset` (after the input reset's call): no wait.
pub(crate) fn on_clayflute_wait_reset(_cx: &mut SiteCx<'_, '_>) -> i32 {
    note_off();
    0
}

/// How long a wait for the note buttons lasts with no tick of its action: one a pause cancelled must not keep eating
/// the keys the note controls share.
pub const NOTE_STALE_NS: i64 = 500_000_000;

/// The note controls' read of the wait (`oc_notes`): its beat watched, and what changed.
#[derive(Debug, Clone, Copy)]
pub struct NotePoll {
    last_beat: u32,
    beat_ns: i64,
    last_wait: NoteWait,
}

/// What one [`NotePoll::poll`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotePolled {
    /// The wait the note controls follow now.
    pub wait: NoteWait,
    /// The wait was for the buttons but no tick came for [`NOTE_STALE_NS`]: it is over.
    pub stale: bool,
    /// The wait is not what the last poll found (for the log).
    pub turned: bool,
}

impl Default for NotePoll {
    fn default() -> Self {
        Self::new()
    }
}

impl NotePoll {
    /// Nothing seen yet.
    #[must_use]
    pub const fn new() -> Self {
        Self { last_beat: 0, beat_ns: 0, last_wait: NoteWait::Off }
    }

    /// Reads a wait and its beat at `now_ns`.
    pub fn poll(&mut self, wait: NoteWait, beat: u32, now_ns: i64) -> NotePolled {
        let mut wait = wait;
        let mut stale = false;
        if wait == NoteWait::Buttons {
            if beat != self.last_beat {
                self.last_beat = beat;
                self.beat_ns = now_ns;
            } else if now_ns - self.beat_ns > NOTE_STALE_NS {
                wait = NoteWait::Off;
                stale = true;
            }
        }
        let turned = wait != self.last_wait;
        self.last_wait = wait;
        NotePolled { wait, stale, turned }
    }
}

static NOTE_POLL: Mutex<NotePoll> = Mutex::new(NotePoll::new());

/// The wait the note controls follow, read once a controller read (`oc_notes`' head): a wait for the buttons that
/// nobody ticked for half a second is over (and turned off), and a change is logged.
pub fn note_wait_poll() -> NoteWait {
    let now = host_sys::time::now_ns();
    let wait = note_wait();
    let polled = lock(&NOTE_POLL).poll(wait, NOTE_BEAT.load(Ordering::Acquire), now);
    if polled.stale {
        // (only the stale wait: one a site armed again meanwhile is left alone)
        let _ = NOTE_WAIT.compare_exchange(
            NoteWait::Buttons as u8,
            NoteWait::Off as u8,
            Ordering::AcqRel,
            Ordering::Relaxed,
        );
    }
    if polled.turned {
        host_sys::log::info(&format!(
            "oc: the note wait turned {} (the action's kind {})",
            polled.wait.describe(),
            note_kind()
        ));
    }
    polled.wait
}

// ---- the real-time step (the game's part of `realtime_step`, at each present) ----

/// One present, as the real-time step sees it.
#[derive(Debug, Clone, Copy)]
pub struct Present {
    /// The host clock at the present, ns.
    pub now_ns: i64,
    /// The frame rate cap the host paces at.
    pub cap: u32,
    /// The graphics module.
    pub module: u64,
    /// Game speed is Per frame (a 60th each frame), not Real time.
    pub per_frame: bool,
    /// The game's step object, when the lift has the frame-time hook.
    pub step_object: Option<u64>,
}

/// What one real-time step decided.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stepped {
    /// The frame's seconds' bits to publish (0: the game's own step); `None`: left as they were.
    pub seconds: Option<u32>,
    /// The log lines it made.
    pub lines: Vec<String>,
}

/// Game time following the clock, and the frame limiter, kept from one present to the next.
///
/// The engine steps every frame by 60 / its nominal rate, so at 50 fps the game ran at 83 % speed: walking the same
/// 8 s at 52 and 33 fps went as far as those rates. Each present writes the rate of the last frames there (5 by
/// default), the rounding error carried to the next frame so that no time is lost; a step is at most 1/15 s (slower
/// frames slow the game down, as on the console) and at least 1/60 s (the game's own limit holds it at 60). Above a
/// cap of 60 the engine's controller puts 60 back over a higher rate before the step is made from it, so every frame
/// still stepped 1/60 s and the game ran too fast: the step is then the frames' own time, given at the two places the
/// engine makes it (the data rule frame.seconds), at most 4/60 s and at least 1/240 s (a 1000th uncapped), and the
/// rate under it stays the engine's, 60 at most.
#[derive(Debug, Clone)]
pub struct Realtime {
    mode_seen: Option<u8>,
    log_n: u64,
    clock_before: f64,
    at_before: i64,
    raised: i32,
    game_limit: i32,
    slot_set: i32,
    last: i64,
    samples: [f64; 5],
    count: usize,
    next: usize,
    carry: f64,
    steps: u64,
    rate_logged: bool,
}

impl Default for Realtime {
    fn default() -> Self {
        Self::new()
    }
}

/// The slowest real-time step, as a rate: a 15th of a second (slower frames slow the game down, as on the console), or
/// the cap's own frame at a cap of 10 to 14 (the host's lowest is 10), so the game keeps the clock at those caps too.
#[must_use]
pub fn slowest_rate(cap: u32) -> i32 {
    i32::try_from(cap.clamp(10, 15)).unwrap_or(15)
}

/// The real-time step's rate: the ratio (the frame's time in 60ths) plus the carried debt, cut to the engine's integer
/// rate from `slowest` ([`slowest_rate`]) up to `maximum`. Debt from a short frame is kept even when the least step is 1/60 (dropping it made
/// alternating short and long frames advance more game time than wall time), at most four frames of it, so unpaced
/// fast presents cannot leave a long recovery; steps beyond 1/`slowest` s are dropped, not caught up after a stall.
#[must_use]
pub fn realtime_rate(ratio: f64, maximum: i32, slowest: i32, carry: &mut f64) -> i32 {
    let mut ratio = ratio + *carry;
    let longest = 60.0 / f64::from(slowest);
    if ratio > longest {
        ratio = longest;
    }
    let least = 60.0 / f64::from(maximum);
    let bounded = if ratio < least { least } else { ratio };
    let rounded = (60.0 / bounded + 0.5) as i32;
    let fps = if rounded < slowest {
        slowest
    } else if rounded > maximum {
        maximum
    } else {
        rounded
    };
    *carry = ratio - 60.0 / f64::from(fps);
    if *carry < -4.0 {
        *carry = -4.0;
    }
    fps
}

impl Realtime {
    /// Nothing presented yet.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            mode_seen: None,
            log_n: 0,
            clock_before: 0.0,
            at_before: 0,
            raised: 0,
            game_limit: 0,
            slot_set: 0,
            last: 0,
            samples: [0.0; 5],
            count: 0,
            next: 0,
            carry: 0.0,
            steps: 0,
            rate_logged: false,
        }
    }

    /// One present's step: the pacing mode's log, the frame limiter, then the frame's rate and seconds.
    pub fn step(&mut self, p: &Present, sw: &Switches) -> Stepped {
        let mut out = Stepped::default();
        self.pacing_mode(p, &mut out.lines);
        self.limiter(p, sw, &mut out.lines);
        self.rate(p, sw, &mut out);
        out
    }

    /// (issue #1639) The game's alternating pacing mode, logged when it changes: the frame-time oscillation that set
    /// in after an clayflute song or a zone change at a cap of 60, and left only at a reload, is suspected to be it.
    fn pacing_mode(&mut self, p: &Present, lines: &mut Vec<String>) {
        let Some(byte) = layout::PACING_MODE.read(p.module) else { return };
        let mode = byte & 1;
        if self.mode_seen == Some(mode) {
            return;
        }
        if self.mode_seen.is_some() || mode != 0 {
            lines.push(format!(
                "vi: the game's alternating frame pacing (+0x24f bit 0) {} (asked {}), at cap {}",
                if mode != 0 { "on" } else { "off" },
                layout::PACING_ASKED.read(p.module).unwrap_or(0),
                p.cap
            ));
        }
        self.mode_seen = Some(mode);
    }

    /// The frame limiter: `HOS_FPS_TARGET` holds it up; a cap below 60 (30, 45) lowers it and a higher cap raises it, and when
    /// the cap comes back to 60 the game's value from before is put back, unless the game wrote a new one since.
    /// `HOS_FPS_LOG`: what the game asks for, and the game clock's speed, every 300 presents.
    fn limiter(&mut self, p: &Present, sw: &Switches, lines: &mut Vec<String>) {
        let m = p.module;
        let Some(mut limit) = layout::LIMITER.read(m) else { return };
        let was = limit;
        if sw.fps_log {
            let due = self.log_n.is_multiple_of(300);
            self.log_n += 1;
            if due {
                let r = |f: crate::mem::Field<i32>| f.read(m).unwrap_or(0);
                let b = |f: crate::mem::Field<u8>| f.read(m).unwrap_or(0);
                lines.push(format!(
                    "vi: frame limiter {limit}, vrr {} {}, nominal {}, controller +0x58.. {} {} {} {}, \
                     pacing mode {} (asked {})",
                    b(layout::VRR_ON),
                    b(layout::VRR_OTHER),
                    r(layout::NOMINAL_RATE),
                    r(layout::CONTROLLER_58),
                    r(layout::CONTROLLER_28),
                    r(layout::CONTROLLER_2C),
                    r(layout::CONTROLLER_30),
                    b(layout::PACING_MODE),
                    b(layout::PACING_ASKED)
                ));
                if let Some(probe) = p.step_object {
                    self.clock_line(probe, p.now_ns, lines);
                }
            }
        }
        if sw.fps_target != 0 && limit > 0 && limit < sw.fps_target {
            limit = sw.fps_target;
        }
        let cap = p.cap as i32;
        if p.cap != CAP_CONSOLE && limit > 0 && (p.cap < CAP_CONSOLE || limit < cap) {
            if limit != self.raised {
                self.game_limit = limit;
            }
            limit = cap;
            self.raised = cap;
        } else if self.raised != 0 && limit == self.raised && cap != self.raised {
            limit = if p.cap != CAP_CONSOLE { cap } else { self.game_limit };
            self.raised = if p.cap != CAP_CONSOLE { cap } else { 0 };
        }
        if limit != was {
            let _ = layout::LIMITER.write(m, limit);
        }
    }

    /// The game speed: the game clock's 60ths a second of wall time (60.0 at speed 1).
    fn clock_line(&mut self, probe: u64, now: i64, lines: &mut Vec<String>) {
        let Some(clock) = layout::GAME_CLOCK.read(probe) else { return };
        if self.at_before != 0 && now > self.at_before {
            let span = (now - self.at_before) as f64;
            let rate = (clock - self.clock_before) * 1e9 / span;
            lines.push(format!(
                "vi: game clock {clock:.1}: {rate:.2} a second of wall time (speed {:.3}) at {:.1} fps; now_ns={now}",
                rate / 60.0,
                300e9 / span
            ));
        }
        self.clock_before = clock;
        self.at_before = now;
    }

    /// The frame's rate into the graphics module, and the frame's seconds.
    fn rate(&mut self, p: &Present, sw: &Switches, out: &mut Stepped) {
        let m = p.module;
        // (Per frame advances a 60th of game time per frame; the other caps use wall time to keep normal speed: below
        // 60 (30, 45) not to run slow, above it not to run fast. The rate this wrote last, one over the cap, is ours from before the
        // cap came down)
        if p.per_frame && p.cap == CAP_CONSOLE {
            out.seconds = Some(0);
            if let Some(slot) = layout::NOMINAL_RATE.read(m)
                && ((15..=60).contains(&slot) || (self.slot_set != 0 && slot == self.slot_set))
            {
                let _ = layout::NOMINAL_RATE.write(m, 60);
                self.slot_set = 60;
            }
            return;
        }
        let dt = (p.now_ns - self.last) as f64 / 1e9;
        self.last = p.now_ns;
        if dt <= 0.0 || dt > 0.25 {
            // (a load: the average starts again)
            self.count = 0;
            self.next = 0;
            self.carry = 0.0;
            return;
        }
        let window = sw.realtime_window.clamp(1, 5);
        self.samples[self.next % window] = dt;
        self.next = self.next.wrapping_add(1);
        if self.count < window {
            self.count += 1;
        }
        let sum: f64 = self.samples[..self.count].iter().sum();
        let mean = sum / self.count as f64;
        let timed = p.cap != CAP_CONSOLE && sw.fps_step && p.step_object.is_some();
        out.seconds = Some(if timed {
            let shortest = 1.0 / f64::from(p.cap.max(240));
            let longest = 1.0 / f64::from(slowest_rate(p.cap));
            let secs = if mean > longest {
                longest
            } else if mean < shortest {
                shortest
            } else {
                mean
            };
            (secs as f32).to_bits()
        } else {
            0
        });
        let top = if timed { 60 } else { p.cap as i32 };
        let ratio = mean * 60.0;
        let Some(slot) = layout::NOMINAL_RATE.read(m) else { return };
        let ceiling = p.cap.max(60) as i32;
        // (a rate under 15 is ours when we set it, a cap of 10 to 14, also after the cap went back up)
        if slot != self.slot_set && (slot < slowest_rate(p.cap) || slot > ceiling) {
            if !self.rate_logged {
                self.rate_logged = true;
                out.lines.push(format!("vi: the graphics module's frame rate reads {slot}: no real-time step"));
            }
            return;
        }
        // (the timed step already gives the frame's own time: its nominal rate tracks this frame, without debt)
        let mut frame_carry = if timed { 0.0 } else { self.carry };
        let fps = realtime_rate(ratio, top, slowest_rate(p.cap), &mut frame_carry);
        self.carry = if timed { 0.0 } else { frame_carry };
        let _ = layout::NOMINAL_RATE.write(m, fps);
        self.slot_set = fps;
        if self.steps.is_multiple_of(3000) {
            out.lines.push(format!("vi: real-time step on: ratio {ratio:.3}, game's frame rate {fps}"));
        }
        self.steps += 1;
    }
}

static REALTIME: Mutex<Realtime> = Mutex::new(Realtime::new());

/// The game presented a frame (`realtime_step`'s game part, from `hos_vi_native_presented`), at `now_ns` on the host
/// clock, the host pacing at `cap` (its `fps_refresh` ran first).
///
/// Reads the game's Camera speed and Game speed settings (its snapshot) into their knobs, then, once the graphics module is known,
/// makes the frame's step: the limiter, the engine's nominal rate and the frame's seconds.
pub fn presented(now_ns: i64, cap: u32) {
    set_frame_cap(cap);
    let now = host_sys::settings_connection::now();
    REAL_TIME.store(now.as_ref().is_none_or(|s| s.game_speed != 0), Ordering::Relaxed);
    set_camera_speed(now.as_ref().map_or(100, |s| s.camera_speed));
    let Some(module) = graphics_module() else { return };
    let present = Present { now_ns, cap, module, per_frame: !real_time(), step_object: step_object() };
    let stepped = lock(&REALTIME).step(&present, switches());
    if let Some(bits) = stepped.seconds {
        set_frame_seconds_bits(bits);
    }
    for line in &stepped.lines {
        host_sys::log::info(line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_sys::fake;

    const MODULE: u64 = 0x8100_0000;
    const PROBE: u64 = 0x8200_0000;

    fn module_with(rate: i32, limit: i32) {
        fake::reset();
        fake::map(MODULE, 0x1000);
        fake::map(PROBE, 0x1000);
        fake::write_u32(MODULE + layout::NOMINAL_RATE.offset(), rate as u32);
        fake::write_u32(MODULE + layout::LIMITER.offset(), limit as u32);
    }

    fn read_i32(a: u64) -> i32 {
        let b = fake::read(a, 4);
        i32::from_le_bytes([b[0], b[1], b[2], b[3]])
    }

    #[test]
    fn a_switch_says_off_as_the_c_reads_it() {
        for v in ["", " ", "0", "FALSE", " off\r\n", "No"] {
            assert!(value_off(v), "{v:?}");
        }
        for v in ["1", "on", "yes", "00", "offf"] {
            assert!(!value_off(v), "{v:?}");
        }
        assert_eq!(atoi(" 42x"), 42);
        assert_eq!(atoi("-7"), -7);
        assert_eq!(atoi("x"), 0, "no digits: 0, as atoi");
        assert_eq!(atoi("99999999999"), i32::MAX);
    }

    #[test]
    fn the_camera_scale_takes_50_to_400_percent() {
        assert_eq!(camera_scale_of(100).to_bits(), 1.0f32.to_bits());
        assert_eq!(camera_scale_of(250).to_bits(), 2.5f32.to_bits());
        assert_eq!(camera_scale_of(49).to_bits(), 1.0f32.to_bits());
        assert_eq!(camera_scale_of(401).to_bits(), 1.0f32.to_bits());
    }

    #[test]
    fn a_turn_speed_is_scaled_and_left_alone_at_100_percent() {
        let mut raw = guest::Ctx::zeroed();
        raw.vreg[0] = [u64::from(3.0f32.to_bits()) | 0xdead_0000_0000, 7];
        let mut g = GuestCtx::new(&mut raw);
        turn_speed(&mut g, 1.0);
        assert_eq!(raw.vreg[0], [u64::from(3.0f32.to_bits()) | 0xdead_0000_0000, 7], "untouched");
        let mut g = GuestCtx::new(&mut raw);
        turn_speed(&mut g, 2.0);
        assert_eq!(raw.vreg[0], [u64::from(6.0f32.to_bits()), 0], "an s0 write: the rest zeroed");
    }

    #[test]
    fn a_movie_player_counts_the_frames_time_and_keeps_its_fraction() {
        let mut m = MovieCarry::new();
        let secs = 1.0 / 144.0;
        let n: u32 = (0..1440).map(|_| m.frames(0x1234, secs)).sum();
        // (1440 frames of a 144th: 10 s, 600 60ths, give or take the starting part)
        assert!((599..=601).contains(&n), "{n}");
        assert!(m.frames(0x1234, 2.0 / 60.0) >= 1);
    }

    #[test]
    fn a_new_movie_player_takes_the_place_used_longest_ago() {
        let mut m = MovieCarry::new();
        for p in 1..=16u64 {
            m.frames(p, 1.0 / 60.0);
        }
        m.frames(1, 1.0 / 60.0); // (player 1 used again: player 2 is now the oldest)
        m.frames(99, 1.0 / 60.0);
        assert!(m.places.iter().any(|p| p.player == 1));
        assert!(!m.places.iter().any(|p| p.player == 2));
        assert!(m.places.iter().any(|p| p.player == 99));
        assert!(m.places.iter().all(|p| (0.0..1.0).contains(&p.part)));
    }

    #[test]
    fn murmurs_last_step_mixes() {
        assert_eq!(fmix32(0), 0);
        assert_ne!(fmix32(1), 1);
        assert_ne!(fmix32(1), fmix32(2));
    }

    #[test]
    fn a_movie_count_adds_in_32_bits() {
        let mut raw = guest::Ctx::zeroed();
        raw.x[8] = 0x1_ffff_ffff;
        let mut g = GuestCtx::new(&mut raw);
        movie_count_step(&mut g, 2);
        assert_eq!(raw.x[8], 1);
    }

    #[test]
    fn whole_frames_are_cut_as_the_lifted_code_cuts() {
        assert_eq!(whole_cut(f32::NAN), 0);
        assert_eq!(whole_cut(-3.5), 0);
        assert_eq!(whole_cut(2.9), 2);
        assert_eq!(whole_cut(3e9), 0x7fff_ffff);
    }

    #[test]
    fn a_counters_fractions_are_carried_only_when_asked() {
        let mut w = FrameWhole::new();
        let step = 0.42f32.to_bits();
        assert_eq!((0..3).map(|_| w.whole(0x10, step, false)).sum::<u32>(), 0, "cut: never moves");
        let got: Vec<u32> = (0..5).map(|_| w.whole(0x10, step, true)).collect();
        assert_eq!(got, [0, 0, 1, 0, 1], "0.42, 0.84, 1.26, 0.68, 1.10");
        assert_eq!(w.whole(0x20, step, true), 0, "another counter keeps its own");
    }

    #[test]
    fn the_oldest_counter_gives_its_place_up() {
        let mut w = FrameWhole::new();
        let half = 0.5f32.to_bits();
        for at in 1..=64u64 {
            w.whole(at, half, true);
        }
        w.whole(65, half, true); // (counter 1 was the oldest: its half is dropped)
        assert_eq!(w.whole(2, half, true), 1, "counter 2 kept its half");
        assert_eq!(w.whole(1, half, true), 0, "counter 1 starts again");
    }

    #[test]
    fn substeps_are_handed_out_when_carried() {
        let mut w = FrameWhole::new();
        let step = (60.0f32 / 108.0).to_bits();
        assert_eq!(w.whole_times(0x30, step, 4, false), 0, "the game's: all or none");
        let got: u32 = (0..108).map(|_| w.whole_times(0x30, step, 4, true)).sum();
        assert!((239..=240).contains(&got), "a second's 240 substeps: {got}");
    }

    #[test]
    fn whole_seen_logs_every_3000_calls() {
        let mut s = WholeSeen::new();
        let one = 1.0f32.to_bits();
        for _ in 0..2999 {
            assert_eq!(s.seen(one, 1, 1, true), None);
        }
        let line = s.seen(one, 1, 1, true).expect("the 3000th");
        assert!(line.contains("took 3000 whole frames for 3000.0 of the step (1.000), fractions kept"), "{line}");
        assert_eq!(s.seen(0, 1, 0, true), None, "no amount: not counted");
    }

    #[test]
    fn fractions_are_carried_by_the_rule_of_the_c() {
        module_with(46, 60);
        assert!(carry_fractions_with(0x3c00_0000, false, None, None), "the frames' own time");
        assert!(carry_fractions_with(0, true, Some(MODULE), Some(60)), "46 fps at the 60 cap");
        assert!(!carry_fractions_with(0, false, Some(MODULE), Some(60)), "HOS_FRAME_CARRY=0");
        assert!(!carry_fractions_with(0, true, Some(MODULE), Some(120)), "another cap without the frames' time");
        assert!(!carry_fractions_with(0, true, None, Some(60)), "no module yet");
        module_with(30, 60);
        assert!(!carry_fractions_with(0, true, Some(MODULE), Some(60)), "30: whole steps of 2");
    }

    #[test]
    fn a_loop_of_one_frame_moves_in_whole_frames_and_draws_its_start() {
        let (start, end) = (0.0f32.to_bits(), 1.0f32.to_bits());
        assert!(loop_is_pose(start, end));
        assert!(!loop_is_pose(start, 2.0f32.to_bits()), "a longer loop");
        assert!(!loop_is_pose(f32::NAN.to_bits(), end));
        let mut l = LoopStep::new();
        let step = 0.36f32.to_bits();
        assert_eq!(l.step(0x500, step, start, end, false), step, "nothing carried: the game's");
        let got: Vec<f32> = (0..3).map(|_| f32::from_bits(l.step(0x500, step, start, end, true))).collect();
        assert_eq!(got.iter().map(|f| f.to_bits()).collect::<Vec<_>>(), [0.0f32, 0.0, 1.0].map(f32::to_bits));
        assert_eq!(l.step(0x500, step, start, 3.0f32.to_bits(), true), step, "a longer loop keeps its step");
        assert_eq!(loop_pose_of(0.7f32.to_bits(), start, end, true), start);
        assert_eq!(loop_pose_of(0.7f32.to_bits(), start, end, false), 0.7f32.to_bits());
    }

    #[test]
    fn note_kinds_say_which_waits_are_the_buttons() {
        for k in [1, 2, 3, 7, 10, 11] {
            assert!(kind_uses_buttons(k), "{k}");
        }
        for k in [0, 4, 13] {
            assert!(!kind_uses_buttons(k), "{k}");
        }
        assert!(notes_add_only(2));
        assert!(!notes_add_only(1));
    }

    #[test]
    fn a_wait_nobody_ticks_goes_stale() {
        let mut p = NotePoll::new();
        let first = p.poll(NoteWait::Buttons, 1, 1_000);
        assert_eq!(first, NotePolled { wait: NoteWait::Buttons, stale: false, turned: true });
        assert_eq!(p.poll(NoteWait::Buttons, 1, 1_000 + NOTE_STALE_NS).wait, NoteWait::Buttons, "not over yet");
        let late = p.poll(NoteWait::Buttons, 1, 1_001 + NOTE_STALE_NS);
        assert_eq!(late, NotePolled { wait: NoteWait::Off, stale: true, turned: true });
        let again = p.poll(NoteWait::Buttons, 2, 2_000 + NOTE_STALE_NS);
        assert_eq!(again.wait, NoteWait::Buttons, "a new beat: a wait again");
        assert!(!p.poll(NoteWait::Other, 2, 0).stale, "another kind of wait never goes stale");
    }

    #[test]
    fn the_note_sites_arm_and_end_the_wait() {
        // (the only test that touches the note wait's statics)
        let mut raw = guest::Ctx::zeroed();
        raw.x[1] = 13;
        note_wait_start(&GuestCtx::new(&mut raw));
        assert_eq!((note_wait(), note_kind()), (NoteWait::Other, 13), "a dialogue's");
        raw.x[1] = 10;
        let beat = NOTE_BEAT.load(Ordering::Acquire);
        note_wait_start(&GuestCtx::new(&mut raw));
        assert_eq!((note_wait(), note_kind()), (NoteWait::Buttons, 10));
        assert_eq!(NOTE_BEAT.load(Ordering::Acquire), beat.wrapping_add(1));
        note_off();
        assert_eq!(note_wait(), NoteWait::Off);
    }

    #[test]
    fn the_rate_follows_the_clock_and_its_debt() {
        let mut carry = 0.0;
        assert_eq!(realtime_rate(1.0, 60, 15, &mut carry), 60);
        assert!(carry.abs() < 1e-12);
        let mut carry = 0.0;
        assert_eq!(realtime_rate(60.0 / 46.0, 60, 15, &mut carry), 46);
        let mut carry = 0.0;
        assert_eq!(realtime_rate(9.0, 60, 15, &mut carry), 15, "at most a 15th");
        assert!((carry - (4.0 - 4.0)).abs() < 1e-12, "the ratio cut to 4: no debt past it");
        let mut carry = 0.0;
        assert_eq!(realtime_rate(0.5, 60, 15, &mut carry), 60, "at least a 60th");
        assert!((carry + 0.5).abs() < 1e-12, "a short frame's debt kept");
        // (caps 10 and 12: the step is the cap's own frame, the game at full speed)
        assert_eq!((slowest_rate(10), slowest_rate(12), slowest_rate(30), slowest_rate(5)), (10, 12, 15, 10));
        let mut carry = 0.0;
        assert_eq!(realtime_rate(6.0, 10, slowest_rate(10), &mut carry), 10, "a 10th at cap 10");
        assert!(carry.abs() < 1e-12);
        let mut carry = 0.0;
        assert_eq!(realtime_rate(9.0, 60, slowest_rate(10), &mut carry), 10, "at most a 10th");
    }

    #[test]
    fn per_frame_at_60_gives_the_game_its_own_step() {
        module_with(46, 60);
        let mut r = Realtime::new();
        let p = Present { now_ns: 1, cap: 60, module: MODULE, per_frame: true, step_object: None };
        let out = r.step(&p, &Switches::default());
        assert_eq!(out.seconds, Some(0));
        assert_eq!(read_i32(MODULE + layout::NOMINAL_RATE.offset()), 60);
    }

    #[test]
    fn real_time_writes_the_frames_rate_and_a_timed_cap_its_seconds() {
        module_with(60, 60);
        let mut r = Realtime::new();
        let sw = Switches::default();
        let ms = 1_000_000;
        let mut p = Present { now_ns: 1_000 * ms, cap: 60, module: MODULE, per_frame: false, step_object: None };
        assert_eq!(r.step(&p, &sw).seconds, None, "the first present: no frame time yet");
        for _ in 0..5 {
            p.now_ns += 20 * ms; // (50 fps)
            r.step(&p, &sw);
        }
        assert_eq!(read_i32(MODULE + layout::NOMINAL_RATE.offset()), 50);
        p.cap = 120;
        p.step_object = Some(PROBE);
        p.now_ns += 20 * ms;
        let out = r.step(&p, &sw);
        let secs = f32::from_bits(out.seconds.expect("timed"));
        assert!((secs - 0.02).abs() < 1e-6, "{secs}");
        assert_eq!(read_i32(MODULE + layout::NOMINAL_RATE.offset()), 50, "the rate under it stays the engine's");
        p.now_ns += 400 * ms;
        assert_eq!(r.step(&p, &sw).seconds, None, "a load: the average starts again");
    }

    #[test]
    fn a_cap_of_10_steps_a_10th_and_60_takes_its_rate_back() {
        module_with(60, 60);
        let mut r = Realtime::new();
        let sw = Switches::default();
        let ms = 1_000_000;
        let mut p = Present { now_ns: 1_000 * ms, cap: 10, module: MODULE, per_frame: false, step_object: Some(PROBE) };
        r.step(&p, &sw);
        let mut secs = 0.0;
        for _ in 0..5 {
            p.now_ns += 100 * ms;
            secs = f32::from_bits(r.step(&p, &sw).seconds.expect("timed"));
        }
        assert!((secs - 0.1).abs() < 1e-6, "a 10th of a second, not cut to a 15th: {secs}");
        p.step_object = None;
        p.now_ns += 100 * ms;
        r.step(&p, &sw);
        assert_eq!(read_i32(MODULE + layout::NOMINAL_RATE.offset()), 10);
        p.cap = 60;
        for _ in 0..5 {
            p.now_ns += 16_666_667;
            r.step(&p, &sw);
        }
        assert_eq!(read_i32(MODULE + layout::NOMINAL_RATE.offset()), 60, "the rate under 15 was ours: still stepped");
    }

    #[test]
    fn the_limiter_is_raised_for_the_cap_and_put_back_at_60() {
        module_with(60, 60);
        let mut r = Realtime::new();
        let sw = Switches::default();
        let mut p = Present { now_ns: 1, cap: 144, module: MODULE, per_frame: false, step_object: None };
        r.step(&p, &sw);
        assert_eq!(read_i32(MODULE + layout::LIMITER.offset()), 144);
        p.cap = 60;
        p.now_ns += 1;
        r.step(&p, &sw);
        assert_eq!(read_i32(MODULE + layout::LIMITER.offset()), 60, "the game's value back");
        p.cap = 30;
        p.now_ns += 1;
        r.step(&p, &sw);
        assert_eq!(read_i32(MODULE + layout::LIMITER.offset()), 30, "30 lowers it");
        p.cap = 45;
        p.now_ns += 1;
        r.step(&p, &sw);
        assert_eq!(read_i32(MODULE + layout::LIMITER.offset()), 45, "45 lowers it too (#1585)");
    }

    #[test]
    fn the_pacing_mode_is_logged_when_it_changes() {
        module_with(60, 60);
        let mut r = Realtime::new();
        let sw = Switches::default();
        let p = Present { now_ns: 1, cap: 60, module: MODULE, per_frame: false, step_object: None };
        let first = r.step(&p, &sw).lines;
        assert!(!first.iter().any(|l| l.contains("pacing")), "off from the start: nothing to say: {first:?}");
        fake::write(MODULE + layout::PACING_MODE.offset(), &[3]);
        let lines = r.step(&p, &sw).lines;
        assert!(lines.iter().any(|l| l.contains("pacing (+0x24f bit 0) on")), "{lines:?}");
    }
}
