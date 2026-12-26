//! The high-fps correctness fixes: the game's per-frame steps kept right under a Frame rate cap above 60, where the
//! frame step is the frame's own time (`frame.seconds`, host/nn_vi.c: 0.5 at 120 fps), and the cloth's time below 60.
//! At a cap of 60 (no frame time given: `frame.seconds` is 0, "not timed") every rule returns what the game computed,
//! so nothing changes.
//!
//! - **The sound manager's job** (f_80435300, its phase in w2): phase 0 hands the game step to the sound engine, whose
//!   fade and delay timers and parameter ramps count updates of at least one whole step. Fed less, some sounds are not
//!   released when an area unloads, the voices in use climb until the game's voice budget is full, and new sounds
//!   (sword, voices), then the area music, stop until a restart. Above 60 fps the job runs at 60 Hz: phase 0 adds the
//!   step to a remainder and runs once a whole step has built up, with a step of 1, keeping the rest; the job's other
//!   phases follow that frame's choice. A step of 1 or more runs as the game has it and keeps the remainder (around
//!   60 fps steps of 0.98 and 1.02 alternate, and the 0.98 that did not run comes back as a whole step later). A step of
//!   0 or less (or NaN), and every phase at a cap of 60, run as the game has them, and clear the remainder. (After
//!   zortos293/Lichii PR #1289 by auz466, GPL-3.0: the same gate as a code patch for the emulator.)
//!   On a frame the gate holds, phase 0 still runs, with a step of 0 ([`sound_job_step_rule`]), and phases 1 and 2 stay
//!   held: a sound event the game queues for one frame is taken by phase 0's run of that frame, and held it was lost. At
//!   144 fps the Lens of Truth's on and off sounds (xlink's GlassTruth_On and GlassTruth_Off, queued on the game thread)
//!   were often missing; with phase 0 run on every frame none of about 20 toggles was. Phase 0's second half
//!   (f_80435860) calls its modules in two loops (vt+0x28, then vt+0x30), then the sound system's update; an in-game run
//!   that skipped both loops on held frames still lost the sounds, so they run. Two modules are skipped there
//!   ([`sound_module_held_rule`], the sites sound.moduleUpdate and sound.moduleUpdateLate jumping past their calls): the
//!   music manager (below), whose clock and change flags count the job's runs, and the song playbacks' note module
//!   (f_806aa3b0, below), whose note flag the song cue counts by them. Both stay at 60 Hz, as with the job held.
//! - **The music manager** (game::Bgm, its update f_83373400) runs inside that job, so at 60 Hz too, but reads the frame
//!   step and seconds from the game's time object itself (+16 and +24): held to 60 Hz and handed the frame's own time,
//!   its clock ran at 60 / fps of the real one. Its loads go through [`sound_step`] and [`sound_seconds`]: while the
//!   gate holds the job, a whole step and that step's seconds. It also reads a byte of change flags the battle manager
//!   sets for one game frame (bit 5 the battle music's name changed, bit 1 its distance volume, bits 2 and 6 two more,
//!   6 running a count down). Held to 60 Hz it saw only the frames it ran: at 120 fps the end of a fight was lost half
//!   the time. On a frame the gate holds the job, the byte is ORed into a latch; the update's next run reads its flags
//!   with them. (Shortcut: one bit set on two held frames between runs is handled once.)
//! - **The physics solver's steps** (f_838ceb80, f_838cfc10): the game sets them to
//!   `(int)(step * steps a 60 fps frame + 0.001)`; a step under 1 cuts that short, and the count wanders from frame to
//!   frame, so a moving platform (the stone one under the spikes in the Great Tree) slides out from under Hero. While
//!   the step is under 1 the count is rounded up instead (give or take 10%, the frame time's jitter), at least 1 and
//!   never under the game's.
//! - **A horse's jump** (f_82c59eb0, s10 its step): above 60 fps every step is under 1, which the state machine takes
//!   for slow motion, so the blend into the jump hardly started and Steed galloped through the fence while her body
//!   went over it. The step is compared with this frame's own step instead: a step that is the whole frame's is not
//!   slow motion.
//! - **A moving floor's carry** (f_80159dc0, f_8015d490, f_838baa40): above 1/dt of 100 the modules carry a character by
//!   a tenth of the floor's velocity (slow time at 60 fps); above 100 fps every frame is under 10 ms, and on the
//!   Shadow Temple's barge Hero slid to its back. Above a cap of 60, on a short frame, 1/dt times the frame's step is
//!   tested instead (the game's test as it would be at 60 fps).
//! - **A driven body's target** (f_804f5030): while Hero pulls himself up a ledge his animation drives his body to a
//!   target each update; above 60 fps Havok's solve delivers only part of each move and the shortfall is never made
//!   up. Hero's driven body is given last update's target plus this frame's move instead, at most three moves more.
//! - **A jump's takeoff** (f_80b97d10's speed, handed to Havok by f_804f5030): on a backflip the next update asks for no
//!   vertical speed, so the body rises by one step of the takeoff speed only (6.4 cm at 60 fps, 4.2 at 94), met a
//!   slope and took off twice. A body handed the takeoff's speed on its own update is watched for one update; when the
//!   game then asks it for no vertical speed, that update gets the rest of a 60 fps step's rise.
//! - **The cloth's time below 60 fps** (f_81b3aa48): the cloth steps a 60th a frame whatever the frame, so at 18 fps
//!   Hero's cap swings far out. While the frame step is over 1 the step context's time is multiplied by it.
//! - **The cloth's solves above 60 fps** (f_81b47080, `HOS_FPS_CLOTH_60=1`, off by default): each solve steps a 60th,
//!   so at 240 fps four solves ran where the console makes one (King RiverClan's robe held the frame at about 55 fps). On a
//!   frame whose step is under 1 the job solves only when the game clock has crossed a whole 60th; every job of one
//!   frame makes the same choice.
//! - **A song's notes** (f_832b2af0, f_832b2dc0): the playback goes on a note when the sound engine's note flag is set,
//!   which it writes once a sound job's run. Above 60 fps the playback read it set two or three times a run and the
//!   notes came two or three at a time; a set flag read again before the job has run again is the same note.
//! - **GuideWisp's turn** (f_808b5ff0): each frame her level heading is turned by the step's part, then projected onto the
//!   plane of her up vector, banked while she turns, which swings it a fixed angle a frame. At 144 fps (not yet at 120) the swing
//!   outweighs the turn: she never comes within the 5 degrees that end it, and events that wait for her (a small chest's
//!   award) run to their 6-second limit. The swing is scaled by the step.
//! - **The saved steering rate** (steer.rate*): the game's multiply, or a divide while the step is under 1.
//!
//! `HOS_FPS_LOG` (off unless set on, the switches' rule): what they do, every 600 calls.
//!
//! The sites' callbacks run on the game's job workers, at high rates: nothing here allocates on their paths, and
//! state shared between them is atomics, the few rules that read and write several words at once taking a
//! [`SpinCell`] for a handful of loads and stores (the C's SRW locks).
//!
//! This module also holds what every core fix shares: the switches' rule ([`switch_on`]), [`SpinCell`] and
//! [`MovieTime`].

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};

use game_sites::{SiteCx, SiteFn, ValueId, rules};
use guest::GuestCtx;

use crate::layout::fixes::high_fps as layout;
use crate::locations::Location;
use crate::mem;

// ---- shared by the core fixes ----

/// Whether a switch's text means off, by the switches' one rule (gpu/vk/compat/claysong_env.h `env_value_off`): empty
/// once spaces and tabs are trimmed (and line ends at its end), or `0`, `false`, `off`, `no` in any case.
#[must_use]
pub(crate) fn value_off(v: &str) -> bool {
    let t = v.trim_start_matches([' ', '\t']).trim_end_matches([' ', '\t', '\r', '\n']);
    t.is_empty() || ["0", "false", "off", "no"].iter().any(|w| t.eq_ignore_ascii_case(w))
}

/// A switch that is on when set to anything but off (`env_on`).
#[must_use]
pub(crate) fn switch_on(name: &str) -> bool {
    host_sys::paths::switch(name).is_some_and(|v| !value_off(&v))
}

/// A switch that is `default` while unset, else on unless off (`env_on_or`).
#[must_use]
pub(crate) fn switch_on_or(name: &str, default: bool) -> bool {
    host_sys::paths::switch(name).map_or(default, |v| !value_off(&v))
}

/// A number as the C's `%#llx` writes it: `0` for zero, `0x...` otherwise.
#[must_use]
pub(crate) fn hex(v: u64) -> String {
    if v == 0 { "0".to_owned() } else { format!("{v:#x}") }
}

/// A few words of state that a rule reads and writes together from the game's threads: each a [`u64`], all of them
/// zero at first, taken whole for a handful of loads and stores (a spin on one flag, then a yield; never across a call
/// into the game). It never allocates, and holds no data outside atomics.
pub(crate) struct SpinCell<const N: usize> {
    lock: AtomicBool,
    words: [AtomicU64; N],
}

impl<const N: usize> SpinCell<N> {
    /// Every word 0.
    pub(crate) const fn new() -> Self {
        Self { lock: AtomicBool::new(false), words: [const { AtomicU64::new(0) }; N] }
    }

    /// Runs `f` over the words, alone.
    pub(crate) fn with<R>(&self, f: impl FnOnce(&mut [u64; N]) -> R) -> R {
        let mut spins = 0u32;
        while self.lock.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            spins = spins.saturating_add(1);
            if spins < 64 {
                core::hint::spin_loop();
            } else {
                std::thread::yield_now();
            }
        }
        let mut w = [0u64; N];
        for (v, a) in w.iter_mut().zip(&self.words) {
            *v = a.load(Ordering::Relaxed);
        }
        let r = f(&mut w);
        for (a, v) in self.words.iter().zip(w) {
            a.store(v, Ordering::Relaxed);
        }
        self.lock.store(false, Ordering::Release);
        r
    }
}

/// A clock for the core's time-based choices that follows an input recording: the wall's, or the game clock's while a
/// recording is recorded or played, so a choice falls on the same frame of a replay as of its recording
/// (host/input_movie.h `HosMovieTime`). It never goes back, and goes on from its last value when it changes clocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct MovieTime {
    /// The last value was the game clock's.
    game: bool,
    /// Added to the clock to go on from `last`, in ns.
    offset: i64,
    /// The last value, in ns.
    last: i64,
}

impl MovieTime {
    /// The time now from a clock's `raw` value, in ns (`movie_time_step`).
    pub(crate) fn step(&mut self, game: bool, raw: i64) -> i64 {
        if game != self.game {
            self.offset = if self.last != 0 { self.last - raw } else { 0 };
            self.game = game;
        }
        let v = (raw + self.offset).max(self.last);
        self.last = v;
        v
    }

    /// The time now, given the wall clock (`hos_input_movie_time`): the game clock in 60ths while an input recording
    /// is recorded or played (`host_sys::movie::clock`), else the wall's.
    pub(crate) fn now(&mut self, wall_ns: i64) -> i64 {
        match host_sys::movie::clock().filter(|c| *c >= 0.0) {
            // (the clock in 60ths, as nanoseconds; the C's cast)
            #[allow(clippy::cast_possible_truncation, reason = "a game clock in 60ths is far below 2^63 ns")]
            Some(c) => self.step(true, (c * (1e9 / 60.0)) as i64),
            None => self.step(false, wall_ns),
        }
    }

    /// Its three words, for a [`SpinCell`].
    pub(crate) fn to_words(self) -> [u64; 3] {
        [u64::from(self.game), self.offset as u64, self.last as u64]
    }

    /// From its three words.
    pub(crate) fn from_words(w: [u64; 3]) -> Self {
        Self { game: w[0] != 0, offset: w[1] as i64, last: w[2] as i64 }
    }
}

// ---- what the fixes read: the frame's time ----

fn value(cell: &'static OnceLock<Option<ValueId>>, name: &str) -> u64 {
    cell.get_or_init(|| ValueId::by_name(name)).map_or(0, rules::value)
}

/// Whether the frame's own time is given (a cap above 60): `frame.seconds` (host/nn_vi.c `hos_frame_seconds_bits`)
/// is not 0.
#[must_use]
pub fn timed() -> bool {
    static ID: OnceLock<Option<ValueId>> = OnceLock::new();
    value(&ID, "frame.seconds") != 0
}

/// f_80706be0's object (`frame.stepObject`, host/nn_vi.c `hos_step_probe`), 0 while none.
fn step_object() -> u64 {
    static ID: OnceLock<Option<ValueId>> = OnceLock::new();
    value(&ID, "frame.stepObject")
}

/// This frame's step from the game's time object (its pointer at the named location `time.slot`), as a float's
/// bits; `None` when it cannot be read.
fn frame_step_bits() -> Option<u32> {
    let object = mem::read_ptr(Location::time_slot.addr(), 0)?;
    let time = mem::read_ptr(object, 0)?;
    layout::TIME_STEP.read(time)
}

/// The cloth's clock word (the game's frame step, the float f_83b6ea90 writes; the named location `cloth.clock`).
fn cloth_clock_bits() -> u32 {
    mem::read::<u32>(Location::cloth_clock.addr(), 0).unwrap_or(0)
}

fn fps_log() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| switch_on("HOS_FPS_LOG"))
}

fn bits(f: f32) -> u32 {
    f.to_bits()
}

fn float(b: u32) -> f32 {
    f32::from_bits(b)
}

// ---- the rules, as pure functions ----

/// The sound job's gate: the remainder of the steps added up since the job last ran (under 1), and phase 0's choice,
/// for the other phases of the same frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SoundGate {
    /// The steps added up since the job last ran.
    pub part: f32,
    /// Phase 0's choice.
    pub run: bool,
}

impl Default for SoundGate {
    /// Every phase runs until a phase 0 has chosen.
    fn default() -> Self {
        Self { part: 0.0, run: true }
    }
}

impl SoundGate {
    fn from_word(w: u64) -> Self {
        // (the run bit stored inverted, so a word of 0 is the gate's start)
        Self { part: float(w as u32), run: w >> 32 & 1 == 0 }
    }

    fn to_word(self) -> u64 {
        u64::from(bits(self.part)) | u64::from(!self.run) << 32
    }
}

/// Whether the step is a part of a frame: the only case the gate and the feed change.
#[must_use]
pub fn sound_partial(step: f32, timed: bool) -> bool {
    timed && step > 0.0 && step < 1.0
}

/// The sound job's gate for one phase (`game_sound_gate`): `true` runs the job now, `false` returns from it at once.
pub fn sound_gate_step(g: &mut SoundGate, phase: u32, step: f32, timed: bool) -> bool {
    if !timed {
        // (a cap of 60: every phase of every frame, whatever came before)
        *g = SoundGate::default();
        return true;
    }
    if phase != 0 {
        return g.run;
    }
    if step.is_nan() || step <= 0.0 {
        // (0, below 0, NaN: as the game has it)
        *g = SoundGate::default();
        return true;
    }
    if step >= 1.0 {
        // (a whole step or more: runs with it, the remainder kept for the next partial ones)
        g.run = true;
        return true;
    }
    g.part += step;
    g.run = g.part >= 1.0;
    if g.run {
        g.part -= 1.0;
    }
    g.run
}

/// The step phase 0 hands to the sound engine (a float's bits): a whole one while the gate holds the job to whole
/// steps (`game_sound_step`).
#[must_use]
pub fn sound_step_rule(step_bits: u32, timed: bool) -> u32 {
    if sound_partial(float(step_bits), timed) { bits(1.0) } else { step_bits }
}

/// Whether the job's phase runs, after the gate's choice: phase 0 on every frame, the others on the job's runs.
#[must_use]
pub fn sound_phase_runs(run: bool, phase: u32) -> bool {
    phase == 0 || run
}

/// The step phase 0 hands to the sound engine (a float's bits): 0 on a frame the gate held, else
/// [`sound_step_rule`]'s.
#[must_use]
pub fn sound_job_step_rule(step_bits: u32, held: bool, timed: bool) -> u32 {
    if held { 0 } else { sound_step_rule(step_bits, timed) }
}

/// Whether phase 0 skips its call of a module: on a frame the gate held, the modules that count the job's runs
/// (`counts_runs`: the music manager, the song playbacks' note module).
#[must_use]
pub fn sound_module_held_rule(counts_runs: bool, held: bool) -> bool {
    held && counts_runs
}

/// The frame's seconds the music manager reads beside the step: a whole step's while the gate holds the job (the
/// seconds over the step; the game's own base, 60 or the half-rate mode's 30, stays in it) (`game_sound_seconds`).
#[must_use]
pub fn sound_seconds_rule(seconds_bits: u32, step_bits: u32, timed: bool) -> u32 {
    let step = float(step_bits);
    if sound_partial(step, timed) { bits(float(seconds_bits) / step) } else { seconds_bits }
}

/// The solver's steps (`game_solver_steps`): `game` the game's own count, `scaled_bits` the float it cut (frame step
/// x the steps of a 60 fps frame + 0.001), `per_frame_bits` the steps of a 60 fps frame.
#[must_use]
pub fn solver_steps_rule(game: i32, scaled_bits: u32, per_frame_bits: u32, timed: bool) -> i32 {
    let scaled = float(scaled_bits) - 0.001;
    let per_frame = float(per_frame_bits);
    if !timed || !(scaled > 0.0 && per_frame > 0.0 && scaled < per_frame) || per_frame > 1000.0 {
        return game;
    }
    // (scaled is under per_frame, at most 1000: the cast is exact)
    #[allow(clippy::cast_possible_truncation, reason = "a value between 0 and 1000")]
    let steps = ((scaled - 0.1).ceil() as i32).max(1);
    steps.max(game)
}

/// A horse's jump (`game_horse_whole_step`): `true` when f_82c59eb0's step is under 1 only because the frame is short,
/// so its branch for steps under 1 (slow motion) is skipped; `false` when the game's own test decides. `frame_step_bits`
/// is this frame's step (0 when there is none). The step is the frame's own when within 0.1% of it.
#[must_use]
pub fn horse_whole_step_rule(step_bits: u32, frame_step_bits: u32, timed: bool) -> bool {
    let (step, frame) = (float(step_bits), float(frame_step_bits));
    if !timed || !(frame > 0.0 && frame < 1.0 && step > 0.0) {
        return false;
    }
    step >= frame * 0.999
}

/// A moving floor's carry (`game_floor_carry_slow`): `true` when the modules' slow-time test stands (asked once the
/// game's, 1/dt over 100, held), `false` when the frame is short and not slow, so the floor carries in full. On a frame
/// of a 60 fps one or longer 1/dt times the step is at least 1/dt: the game's verdict.
#[must_use]
pub fn floor_carry_slow_rule(inv_dt_bits: u32, frame_step_bits: u32, timed: bool) -> bool {
    let (inv_dt, step) = (float(inv_dt_bits), float(frame_step_bits));
    if !timed || step.is_nan() || step <= 0.0 {
        return true;
    }
    inv_dt * step > 100.0
}

/// Whether a body's vertical speed on a jump's takeoff update is the takeoff's (`game_takeoff_match`): upward and within
/// 2% of the jump's, on a frame under a 60 fps one.
#[must_use]
pub fn takeoff_match(vy: f32, jump: f32, step: f32) -> bool {
    if !(step > 0.0 && step < 1.0 && jump > 0.5 && jump < 1000.0 && vy > 0.0) {
        return false;
    }
    (vy - jump).abs() <= 0.02 * jump
}

/// A body's vertical speed on the update after a jump's takeoff (`game_takeoff_rest_speed`): `vy` now, `vy0` and
/// `step0` the takeoff update's speed and step, `step` this frame's. When the game asks for no vertical speed now (at
/// most 10% of `vy0` either way: a backflip's fall starts from rest), the rest of the takeoff's 60 fps step,
/// `vy0 (1 - step0) / 60` m, over this frame's time, `step / 60` s, is added. A body still rising is left as it is.
#[must_use]
pub fn takeoff_rest_speed(vy: f32, vy0: f32, step0: f32, step: f32) -> f32 {
    if !(step0 > 0.0 && step0 < 1.0) || !(step > 0.0 && step < 4.0) || !(vy0 > 0.5 && vy0 < 1000.0) {
        return vy;
    }
    // (vy0 is finite here: only a NaN vy fails both tests)
    if vy.is_nan() || vy.abs() > 0.1 * vy0 {
        return vy;
    }
    vy + vy0 * (1.0 - step0) / step
}

/// The heading GuideWisp turns by (f_808b5ff0), before the game projects it onto the plane of her up vector: `heading` her
/// level heading, already turned by this frame's part, `up` her up vector, banked while she turns. The projection of a
/// level heading onto a banked plane swings it to the side (2.4 degrees in the orientation she was seen stuck in), and
/// the game makes it once a frame whatever the step: at 60 fps the turn outweighs it, at 144 (not yet at 120) the turn,
/// scaled by the step, no longer does, and she hangs banked short of her target until the event's 360-frame limit. On a
/// frame under a 60 fps one the heading returned is in up's plane already (the game's projection keeps it) and has swung
/// by the step's part only; `None` when the game's own is to be used.
#[must_use]
pub fn guidewisp_heading_rule(heading: [f32; 3], up: [f32; 3], step: f32, timed: bool) -> Option<[f32; 3]> {
    if !timed || !(step > 0.0 && step < 1.0) || !heading.iter().chain(&up).all(|v| v.is_finite()) {
        return None;
    }
    // (a plane near the vertical has no heading of its own; GuideWisp's up is a bank from straight up)
    if up[1] < 0.1 {
        return None;
    }
    let dot: f32 = heading.iter().zip(&up).map(|(h, u)| h * u).sum();
    let swung = [heading[0] - up[0] * dot, heading[2] - up[2] * dot];
    if heading[0].hypot(heading[2]) < 1e-3 || swung[0].hypot(swung[1]) < 1e-3 {
        return None;
    }
    let from = heading[0].atan2(heading[2]);
    let mut swing = swung[0].atan2(swung[1]) - from;
    if swing > std::f32::consts::PI {
        swing -= std::f32::consts::TAU;
    } else if swing < -std::f32::consts::PI {
        swing += std::f32::consts::TAU;
    }
    let (sin, cos) = (from + swing * step).sin_cos();
    // (the direction of that heading that lies in up's plane)
    let rise = -(up[0] * sin + up[2] * cos) / up[1];
    let level = 1.0 / rise.hypot(1.0);
    Some([sin * level, rise * level, cos * level])
}

/// A driven body's last target given, the game's then, its body and Hero's update count then.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DriveCarry {
    /// The last target given.
    pub target: [f32; 3],
    /// The game's target then.
    pub game: [f32; 3],
    /// The body (its guest address).
    pub body: u64,
    /// Hero's update count then.
    pub update: u32,
    /// A target is held.
    pub held: bool,
}

fn same_bits(a: &[f32; 3], b: &[f32; 3]) -> bool {
    a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
}

impl DriveCarry {
    fn to_words(self) -> [u64; 5] {
        let p = |a: f32, b: f32| u64::from(bits(a)) | u64::from(bits(b)) << 32;
        [
            p(self.target[0], self.target[1]),
            p(self.target[2], self.game[0]),
            p(self.game[1], self.game[2]),
            self.body,
            u64::from(self.update) | u64::from(self.held) << 32,
        ]
    }

    fn from_words(w: &[u64]) -> Self {
        let lo = |v: u64| float(v as u32);
        let hi = |v: u64| float((v >> 32) as u32);
        Self {
            target: [lo(w[0]), hi(w[0]), lo(w[1])],
            game: [hi(w[1]), lo(w[2]), hi(w[2])],
            body: w[3],
            update: w[4] as u32,
            held: w[4] >> 32 & 1 != 0,
        }
    }
}

/// A driven body's target with last update's shortfall carried (`game_drive_carry`). `body` the body; `update` Hero's
/// update count now; `driven`: Hero's body driven to a target above a 60 fps cap on a frame under a 60 fps one
/// (`false`: the game's target is left as it is, and the next driven call comes after a gap); `at` the body's position
/// now; `target` the game's (the position plus this frame's move), changed in place.
///
/// - A carry needs the same body and its last driven call in this update or the one before: a climb starts from the
///   game's own target. The count only finds gaps: a wrong count drops a carry, it never holds a target back.
/// - A target bit for bit the game's last (the body update run again before the physics) or the last one given (not
///   renewed) gets the last target given, so nothing is carried twice.
/// - The carry is at most three of this frame's moves, so a body the physics held back (a wall) is not flung when it
///   frees.
pub fn drive_carry(st: &mut DriveCarry, body: u64, update: u32, driven: bool, at: [f32; 3], target: &mut [f32; 3]) {
    let finite = |v: f32| !v.is_nan() && v.abs() <= 1e30;
    if !driven || !target.iter().chain(&at).all(|&v| finite(v)) {
        // (st.update stays behind: the next driven call is a gap)
        return;
    }
    let same = st.held && st.body == body && update.wrapping_sub(st.update) <= 1;
    st.update = update;
    if same && (same_bits(&st.game, target) || same_bits(&st.target, target)) {
        // (run again, or not renewed: the target given)
        *target = st.target;
        return;
    }
    st.game = *target;
    if same {
        let mut carry = [0f32; 3];
        let (mut carried, mut moved) = (0f32, 0f32);
        for i in 0..3 {
            carry[i] = st.target[i] - at[i];
            carried += carry[i] * carry[i];
            moved += (target[i] - at[i]) * (target[i] - at[i]);
        }
        // (at most three moves)
        let scale = if carried > 9.0 * moved { 3.0 * (moved / carried).sqrt() } else { 1.0 };
        if carried > 0.0 {
            for i in 0..3 {
                target[i] += carry[i] * scale;
            }
        }
    }
    st.target = *target;
    st.body = body;
    st.held = true;
}

/// The cloth's time (`game_cloth_seconds`): the step context's time, times the game's frame step below 60 fps (floats'
/// bits). A step of 1 or less, or not a number, 0, below 0 or over 8 (the host's longest step is 4), and `on` false
/// (the tests'; the game always passes true since the C's A/B switch went), keep the game's.
#[must_use]
pub fn cloth_seconds_rule(seconds_bits: u32, step_bits: u32, on: bool) -> u32 {
    let step = float(step_bits);
    if !on || !(step > 1.0 && step <= 8.0) {
        return seconds_bits;
    }
    bits(float(seconds_bits) * step)
}

/// The cloth's solve gate: the game clock of the last frame seen, that frame's choice, and whether a frame was seen
/// since the gate last stood aside.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClothGate {
    /// The game clock of the last frame seen, in 60ths.
    pub clock: f64,
    /// That frame's choice, for its other jobs.
    pub solve: bool,
    /// A frame was seen since the gate last stood aside.
    pub have: bool,
}

impl Default for ClothGate {
    fn default() -> Self {
        Self { clock: 0.0, solve: true, have: false }
    }
}

impl ClothGate {
    fn to_words(self) -> [u64; 2] {
        // (the choice stored as "hold", so words of 0 are the gate's start)
        [self.clock.to_bits(), u64::from(self.have) | u64::from(!self.solve) << 1]
    }

    fn from_words(w: &[u64; 2]) -> Self {
        Self { clock: f64::from_bits(w[0]), have: w[1] & 1 != 0, solve: w[1] & 2 == 0 }
    }
}

/// The cloth's solve gate (`game_cloth_gate`): `true` solves the cloth now, `false` holds it this frame. `clock` the
/// game clock in 60ths, `step` the game's frame step, `on` `HOS_FPS_CLOTH_60`, `timed` a cap above 60.
pub fn cloth_gate_step(g: &mut ClothGate, clock: f64, step: f32, on: bool, timed: bool) -> bool {
    if !on || !timed || !(step > 0.0 && step < 1.0) || clock.is_nan() {
        // (as the game has it: every frame)
        g.have = false;
        return true;
    }
    if g.have && clock == g.clock {
        // (another job of the same frame)
        return g.solve;
    }
    let solve = !g.have || clock < g.clock || clock.floor() != g.clock.floor();
    *g = ClothGate { clock, solve, have: true };
    solve
}

/// A song playback's last read of the note flag: the flag then, and the sound job's runs then.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SongCue {
    /// The flag at the playback's last read.
    pub set: bool,
    /// The sound job's runs then.
    pub runs: u64,
}

/// The note flag a song's playback reads (`game_song_cue`): `set` the game's, `runs` the sound job's runs so far.
/// `true` when the playback goes on a note.
pub fn song_cue_step(s: &mut SongCue, set: bool, runs: u64, timed: bool) -> bool {
    // (read before the job ran again: the same note)
    let again = timed && set && s.set && runs == s.runs;
    *s = SongCue { set, runs };
    set && !again
}

/// Whether the steering rate divides (`0 < step < 1`, its bits tested as the patch did: no float compare).
#[must_use]
pub fn steer_divides(step_bits: u32) -> bool {
    step_bits > 0 && step_bits < bits(1.0)
}

// ---- the state the sites share ----

/// The sound job's state, one [`SpinCell`] as the C's one lock: its words.
mod sound {
    /// The gate ([`super::SoundGate`]'s word).
    pub const GATE: usize = 0;
    /// The guest address of the music manager's change flags, from its last read.
    pub const BGM_AT: usize = 1;
    /// The flags seen on held frames since the update last ran (low byte), and those handed to its run (next byte).
    pub const BGM: usize = 2;
    /// Phase 0's runs, for the song playbacks' note flag.
    pub const JOB_RUNS: usize = 3;
    /// Each playback's last read: the runs then.
    pub const CUE_RUNS: [usize; 2] = [4, 5];
    /// ... and its flag then (bit 0 the first playback, bit 1 the other).
    pub const CUE_SET: usize = 6;
    /// `HOS_FPS_LOG`'s counts: phase 0's calls and runs, the playbacks' reads and flags held.
    pub const CALLS: usize = 7;
    /// ... runs.
    pub const RUNS: usize = 8;
    /// ... reads.
    pub const CUE_READS: usize = 9;
    /// ... held.
    pub const CUE_HELD: usize = 10;
    /// How many words.
    pub const WORDS: usize = 11;
}

static SOUND: SpinCell<{ sound::WORDS }> = SpinCell::new();

/// The gate held the job this frame: phase 0 runs for the sound system alone.
static SOUND_HELD: AtomicBool = AtomicBool::new(false);

/// The sound manager's job at its head (f_80435300, `hos_game_sound_gate`): `phase` its w2. `false`: the job returns at
/// once (phases 1 and 2 on a frame the gate holds; phase 0 runs on every frame).
pub fn sound_gate(phase: u32) -> bool {
    let t = timed();
    let step = if t && phase == 0 { frame_step_bits().map_or(1.0, float) } else { 1.0 };
    sound_gate_at(phase, step, t)
}

/// [`sound_gate`] with the frame's step and whether its time is given.
fn sound_gate_at(phase: u32, step: f32, t: bool) -> bool {
    let log = fps_log();
    let (run, ran) = SOUND.with(|w| {
        let mut g = SoundGate::from_word(w[sound::GATE]);
        let run = sound_gate_step(&mut g, phase, step, t);
        w[sound::GATE] = g.to_word();
        SOUND_HELD.store(!g.run, Ordering::Relaxed);
        if !run && w[sound::BGM_AT] != 0 {
            // (what the update would have read now)
            let flags = mem::read::<u8>(w[sound::BGM_AT], 0).unwrap_or(0);
            w[sound::BGM] |= u64::from(flags);
        }
        if run && phase == 0 {
            w[sound::JOB_RUNS] += 1;
        }
        let mut ran = None;
        if phase == 0 && log {
            w[sound::RUNS] += u64::from(run);
            w[sound::CALLS] += 1;
            if w[sound::CALLS] % 600 == 0 {
                ran = Some(w[sound::RUNS]);
                w[sound::RUNS] = 0;
            }
        }
        (run, ran)
    });
    if let Some(ran) = ran {
        let held = if sound_partial(step, t) { ", held to 60 Hz" } else { "" };
        host_sys::log::info(&format!("game: sound job ran {ran} of the last 600 frames (step {:.3}{held})", step));
    }
    sound_phase_runs(run, phase)
}

/// After f_832b7b50 in a song's playback (`hos_game_song_cue`; `site` 0: f_832b2af0, the song just played; 1:
/// f_832b2dc0, the clayflute's other melody playback): `game` its result (bit 0: the note flag is set). Above a cap of
/// 60, bit 0 cleared when the flag was read set before and the sound job has not run since.
#[must_use]
pub fn song_cue(site: usize, game: u64) -> u64 {
    let t = timed();
    let log = t && fps_log();
    let set = game & 1 != 0;
    let k = site & 1;
    let (cue, held) = SOUND.with(|w| {
        let mut s = SongCue { set: w[sound::CUE_SET] >> k & 1 != 0, runs: w[sound::CUE_RUNS[k]] };
        let cue = song_cue_step(&mut s, set, w[sound::JOB_RUNS], t);
        w[sound::CUE_RUNS[k]] = s.runs;
        w[sound::CUE_SET] = (w[sound::CUE_SET] & !(1 << k)) | u64::from(s.set) << k;
        let mut held = None;
        if log {
            w[sound::CUE_HELD] += u64::from(set && !cue);
            w[sound::CUE_READS] += 1;
            if w[sound::CUE_READS] % 600 == 0 {
                held = Some(w[sound::CUE_HELD]);
                w[sound::CUE_HELD] = 0;
            }
        }
        (cue, held)
    });
    if let Some(held) = held {
        host_sys::log::info(&format!(
            "game: a song's playback read its note flag set again before the sound job ran {held} of the last 600 reads"
        ));
    }
    if cue { game } else { game & !1 }
}

/// The step f_80435300's phase 0 hands to the sound engine: 0 on a frame the gate held.
#[must_use]
pub fn sound_job_step(step_bits: u32) -> u32 {
    sound_job_step_rule(step_bits, SOUND_HELD.load(Ordering::Relaxed), timed())
}

/// Whether phase 0 skips its call of the module whose vtable is `vtable`.
#[must_use]
pub fn sound_module_held(vtable: u64) -> bool {
    let counts_runs = vtable == layout::MUSIC_VTABLE || vtable == layout::SONG_NOTE_VTABLE;
    sound_module_held_rule(counts_runs, SOUND_HELD.load(Ordering::Relaxed))
}

/// The step the music manager's update f_83373400 reads (`hos_game_sound_step`; it runs only on the job's runs).
#[must_use]
pub fn sound_step(step_bits: u32) -> u32 {
    sound_step_rule(step_bits, timed())
}

/// The frame's seconds f_83373400 reads, with the step beside it (`hos_game_sound_seconds`).
#[must_use]
pub fn sound_seconds(seconds_bits: u32, step_bits: u32) -> u32 {
    sound_seconds_rule(seconds_bits, step_bits, timed())
}

/// f_83373400's head (`hos_game_bgm_begin`): the change flags held back since its last run are this run's.
pub fn bgm_begin() {
    SOUND.with(|w| w[sound::BGM] = (w[sound::BGM] & 0xff) << 8);
}

/// f_83373400's reads of the change flags (`hos_game_bgm_flags`; `at` their guest address, `flags` the byte it read):
/// with the ones held back.
#[must_use]
pub fn bgm_flags(at: u64, flags: u64) -> u64 {
    let run = SOUND.with(|w| {
        w[sound::BGM_AT] = at;
        w[sound::BGM] >> 8 & 0xff
    });
    flags | run
}

/// The solver steps of f_838ceb80 / f_838cfc10 (`hos_game_solver_steps`).
#[must_use]
pub fn solver_steps(game: u32, scaled_bits: u32, per_frame_bits: u32) -> u32 {
    static CALLS: AtomicI64 = AtomicI64::new(0);
    let steps = solver_steps_rule(game as i32, scaled_bits, per_frame_bits, timed());
    if fps_log() && CALLS.fetch_add(1, Ordering::Relaxed) % 600 == 0 {
        let per_frame = float(per_frame_bits);
        host_sys::log::info(&format!(
            "game: physics solver steps {steps} (the game's {}: frame step {:.3} x {:.0} steps a 60 fps frame)",
            game as i32,
            f64::from((float(scaled_bits) - 0.001) / per_frame),
            f64::from(per_frame)
        ));
    }
    steps as u32
}

/// f_82c59eb0's test of its step against 1, a horse's jump (`hos_game_horse_whole_step`): `true`, the step is the whole
/// frame's, the branch for steps under 1 is skipped.
#[must_use]
pub fn horse_whole_step(step_bits: u32) -> bool {
    static CALLS: AtomicI64 = AtomicI64::new(0);
    static SKIPPED: AtomicI64 = AtomicI64::new(0);
    let t = timed();
    let frame = if t { frame_step_bits().unwrap_or(0) } else { 0 };
    let whole = horse_whole_step_rule(step_bits, frame, t);
    if fps_log() {
        let s = if whole { SKIPPED.fetch_add(1, Ordering::Relaxed) + 1 } else { SKIPPED.load(Ordering::Relaxed) };
        let n = CALLS.fetch_add(1, Ordering::Relaxed) + 1;
        if n % 600 == 0 {
            host_sys::log::info(&format!(
                "game: a horse's jump blend: the whole-frame step skipped the slow-motion branch {s} of {n} times (step \
                 {:.3}, the frame's {:.3})",
                f64::from(float(step_bits)),
                f64::from(float(frame))
            ));
        }
    }
    whole
}

/// The three modules' slow-time test before they carry a character by a tenth of its floor's velocity
/// (`hos_game_floor_carry_slow`; `inv_dt_bits` the physics' 1/dt, which was over 100): `true`, the tenth (the game's
/// verdict).
#[must_use]
pub fn floor_carry_slow(inv_dt_bits: u32) -> bool {
    static CALLS: AtomicI64 = AtomicI64::new(0);
    static KEPT: AtomicI64 = AtomicI64::new(0);
    let frame = frame_step_bits().unwrap_or(0);
    let slow = floor_carry_slow_rule(inv_dt_bits, frame, timed());
    if fps_log() {
        let k = if slow { KEPT.fetch_add(1, Ordering::Relaxed) + 1 } else { KEPT.load(Ordering::Relaxed) };
        let n = CALLS.fetch_add(1, Ordering::Relaxed) + 1;
        if n % 600 == 0 {
            host_sys::log::info(&format!(
                "game: a moving floor's carry: the slow-time tenth kept {k} of {n} times (1/dt {:.1}, the frame's step \
                 {:.3})",
                f64::from(float(inv_dt_bits)),
                f64::from(float(frame))
            ));
        }
    }
    slow
}

// ---- a jump's takeoff ----

/// The takeoff speed's vertical part (a float's bits).
static JUMP_BITS: AtomicU32 = AtomicU32::new(0);
/// When it was kept (host time; 0: none waiting).
static JUMP_NS: AtomicI64 = AtomicI64::new(0);
/// The takeoffs so far: a body is watched once a takeoff.
static JUMP_COUNT: AtomicU32 = AtomicU32::new(0);

/// How many bodies are kept per takeoff.
const TAKEOFF_BODIES: usize = 8;
/// The bodies handed a takeoff's speed on its update: three words each (the object; the takeoff's count and whether
/// the next update is still to come; the speed and that frame's step), then the next one to fill.
static TAKEOFF: SpinCell<{ TAKEOFF_BODIES * 3 + 1 }> = SpinCell::new();

/// f_80b97d10's end (`hos_game_jump_speed`): the velocity it wrote (`vec`: x, y, z). Its vertical part, when (host
/// time) and which takeoff it is are kept for the bodies' velocities in the next 50 ms.
pub fn jump_speed(vec: u64) {
    if vec == 0 || mem::at(vec, 0, layout::VEC_SIZE).is_none() {
        return;
    }
    let Some(y) = mem::read::<u32>(vec, layout::VEC_Y) else { return };
    JUMP_BITS.store(y, Ordering::Relaxed);
    JUMP_COUNT.fetch_add(1, Ordering::Relaxed);
    JUMP_NS.store(host_sys::time::now_ns(), Ordering::Release);
}

/// f_804f5030, before its set-velocity call for a body (`hos_game_takeoff_velocity`): `object` the body's object,
/// `velocity` the guest address of the linear velocity the call reads (x, y, z). A body handed the takeoff's speed in
/// the takeoff's own update (within half that frame of f_80b97d10) is kept; on its next call, the vertical speed
/// [`takeoff_rest_speed`] gives. It returns at once while no takeoff is waiting.
#[allow(clippy::cast_precision_loss, reason = "nanoseconds within 50 ms")]
pub fn takeoff_velocity(object: u64, velocity: u64) {
    static LIFTS: AtomicI64 = AtomicI64::new(0);
    let when = JUMP_NS.load(Ordering::Acquire);
    if when == 0 {
        return;
    }
    let since = host_sys::time::now_ns() - when;
    if since > 50_000_000 {
        // (that takeoff is over: the calls return at once again)
        let _ = JUMP_NS.compare_exchange(when, 0, Ordering::Relaxed, Ordering::Relaxed);
        return;
    }
    if !timed() || mem::at(velocity, 0, layout::VEC_SIZE).is_none() {
        return;
    }
    let step = frame_step_bits().map_or(0.0, float);
    let Some(vy) = mem::read::<u32>(velocity, layout::VEC_Y).map(float) else { return };
    let jump = float(JUMP_BITS.load(Ordering::Relaxed));
    let count = JUMP_COUNT.load(Ordering::Relaxed);
    let since = since as f64;
    let next = TAKEOFF.with(|w| {
        let next_at = TAKEOFF_BODIES * 3;
        let mut seen = None;
        for k in 0..TAKEOFF_BODIES {
            if w[k * 3] == object && w[k * 3 + 1] as u32 == count {
                seen = Some(k);
            }
        }
        match seen {
            None => {
                // (the takeoff's own update: a 60 fps frame is 16.7 ms, this one step times that; a body handed the
                // speed later follows Hero's a step behind)
                if takeoff_match(vy, jump, step) && since < f64::from(step) * (1e9 / 120.0) {
                    let k = (w[next_at] % TAKEOFF_BODIES as u64) as usize;
                    w[next_at] = w[next_at].wrapping_add(1);
                    w[k * 3] = object;
                    w[k * 3 + 1] = u64::from(count) | 1 << 32;
                    w[k * 3 + 2] = u64::from(bits(vy)) | u64::from(bits(step)) << 32;
                }
                None
            }
            Some(k) => {
                let waiting = w[k * 3 + 1] >> 32 & 1 != 0;
                let (vy0, step0) = (float(w[k * 3 + 2] as u32), float((w[k * 3 + 2] >> 32) as u32));
                if waiting && since >= f64::from(step0) * (1e9 / 120.0) {
                    // (its next update)
                    w[k * 3 + 1] &= u64::from(u32::MAX);
                    Some((vy0, step0))
                } else {
                    None
                }
            }
        }
    });
    let Some((vy0, step0)) = next else { return };
    let speed = takeoff_rest_speed(vy, vy0, step0, step);
    if speed == vy {
        // (still rising: a side hop)
        return;
    }
    if !mem::write::<f32>(velocity, layout::VEC_Y, speed) {
        return;
    }
    if fps_log() {
        let n = LIFTS.fetch_add(1, Ordering::Relaxed) + 1;
        if n % 20 == 1 {
            host_sys::log::info(&format!(
                "game: a jump's takeoff: a body rises {:.1} cm more on the update after it ({:.3} m/s, the game's {:.3}; \
                 steps {:.3}, {:.3}; {n} lifts)",
                100.0 * f64::from(speed - vy) * f64::from(step) / 60.0,
                f64::from(speed),
                f64::from(vy),
                f64::from(step0),
                f64::from(step)
            ));
        }
    }
}

// ---- Hero's driven body ----

/// Hero's rigid body ([`note_hero`], from his update).
static HERO_BODY: AtomicU64 = AtomicU64::new(0);
/// Hero's updates, counted there: a carry needs the update before.
static HERO_UPDATES: AtomicU32 = AtomicU32::new(0);
/// The driven body's [`DriveCarry`].
static DRIVE: SpinCell<5> = SpinCell::new();

/// Hero's update (`hos_game_note_hero`, from host/hos_main.c's `hos_game_lift_player`): his components (actor +624);
/// their +0x50, +0x20, +0x10, +8 is his physics character, whose +0x20 is his rigid body. Each pointer is checked to be
/// in guest memory. The count of his updates goes first, whatever the walk finds.
pub fn note_hero(components: u64) {
    HERO_UPDATES.fetch_add(1, Ordering::Relaxed);
    let mut p = components;
    for off in layout::HERO_BODY_WALK {
        p = if p >= layout::HEAP_BASE { mem::read::<u64>(p, off).unwrap_or(0) } else { 0 };
    }
    let (from, len) = layout::BODY_POS_SPAN;
    if p >= layout::HEAP_BASE && mem::at(p, from, len).is_some() {
        HERO_BODY.store(p, Ordering::Relaxed);
    }
}

fn read_vec3(base: u64, offs: [u64; 3]) -> Option<[f32; 3]> {
    Some([mem::read::<f32>(base, offs[0])?, mem::read::<f32>(base, offs[1])?, mem::read::<f32>(base, offs[2])?])
}

/// f_804f5030, on its path for a body driven to a target, before it reads the target (`hos_game_drive_target`):
/// `controller` (its target at +0x3c, its flags at +0x100), `body` (its position at +0x8c, +0x9c, +0xac).
pub fn drive_target(controller: u64, body: u64) {
    static CALLS: AtomicI64 = AtomicI64::new(0);
    if body == 0 || body != HERO_BODY.load(Ordering::Relaxed) {
        return;
    }
    let step = frame_step_bits().map_or(0.0, float);
    let driven = timed()
        && step > 0.0
        && step < 1.0
        && layout::DRIVE_FLAGS
            .read(controller)
            .is_some_and(|f| f & layout::DRIVE_FLAGS_DRIVEN == layout::DRIVE_FLAGS_DRIVEN);
    let t = layout::DRIVE_TARGET;
    let (Some(at), Some(mut target)) = (read_vec3(body, layout::BODY_POS), read_vec3(controller, [t, t + 4, t + 8]))
    else {
        return;
    };
    let game = target;
    let update = HERO_UPDATES.load(Ordering::Relaxed);
    DRIVE.with(|w| {
        let mut st = DriveCarry::from_words(w);
        drive_carry(&mut st, body, update, driven, at, &mut target);
        *w = st.to_words();
    });
    if !driven || same_bits(&game, &target) {
        return;
    }
    let mut out = [0u8; 12];
    for (o, v) in out.as_chunks_mut::<4>().0.iter_mut().zip(target) {
        o.copy_from_slice(&v.to_le_bytes());
    }
    if !mem::write_bytes(controller, t, &out) {
        return;
    }
    if fps_log() && (CALLS.fetch_add(1, Ordering::Relaxed) + 1) % 600 == 0 {
        let d: f32 = (0..3).map(|i| (target[i] - game[i]) * (target[i] - game[i])).sum::<f32>().sqrt();
        host_sys::log::info(&format!(
            "game: Hero's driven body: its target carried {:.4} m more than the game's (step {:.3})",
            f64::from(d),
            f64::from(step)
        ));
    }
}

// ---- the cloth ----

/// The time f_81b3aa48 loads from the cloth's step context, times the game's frame step below 60 fps
/// (`hos_game_cloth_seconds`).
#[must_use]
pub fn cloth_seconds(seconds_bits: u32, step_bits: u32) -> u32 {
    static CALLS: AtomicI64 = AtomicI64::new(0);
    // (HOS_FPS_CLOTH, the C's A/B of this settled fix, is gone: always on)
    let seconds = cloth_seconds_rule(seconds_bits, step_bits, true);
    if fps_log() {
        let n = CALLS.fetch_add(1, Ordering::Relaxed) + 1;
        if n % 600 == 1 {
            host_sys::log::info(&format!(
                "game: cloth time {:.2} ms (the game's {:.2} ms: frame step {:.3}; {n} setups)",
                f64::from(float(seconds) * 1000.0),
                f64::from(float(seconds_bits) * 1000.0),
                f64::from(float(step_bits)),
            ));
        }
    }
    seconds
}

/// The cloth's [`ClothGate`], and `HOS_FPS_LOG`'s counts (the jobs and their solves).
static CLOTH: SpinCell<4> = SpinCell::new();

/// f_81b47080's head, the cloth's solve job (`hos_game_cloth_solve`): `step_bits` the game's frame step. `false`: the
/// job returns at once, the cloth held this frame. `HOS_FPS_CLOTH_60=1` (by the switches' rule): at most 60 solves a
/// second above a cap of 60.
#[must_use]
pub fn cloth_solve(step_bits: u32) -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    let on = *ON.get_or_init(|| switch_on("HOS_FPS_CLOTH_60"));
    let t = timed();
    if !on || !t {
        // (off, or a cap of 60: every job solves, and nothing shared is touched)
        return true;
    }
    // (no clock: the gate stands aside)
    let probe = step_object();
    let clock = if probe != 0 { layout::STEP_CLOCK.read(probe).unwrap_or(f64::NAN) } else { f64::NAN };
    let step = float(step_bits);
    let log = fps_log();
    let (solve, said) = CLOTH.with(|w| {
        let mut g = ClothGate::from_words(&[w[0], w[1]]);
        let solve = cloth_gate_step(&mut g, clock, step, on, t);
        [w[0], w[1]] = g.to_words();
        let mut said = None;
        if log {
            w[3] += u64::from(solve);
            w[2] += 1;
            if w[2] % 600 == 0 {
                said = Some((w[3], w[2]));
                w[3] = 0;
            }
        }
        (solve, said)
    });
    if let Some((solved, calls)) = said {
        host_sys::log::info(&format!(
            "game: cloth solved {solved} of the last 600 solve jobs (step {:.3}, HOS_FPS_CLOTH_60; {calls} jobs)",
            f64::from(step)
        ));
    }
    solve
}

// ---- the sites' callbacks ----

fn low32(g: &GuestCtx<'_>, v: usize) -> u32 {
    g.vreg(v)[0] as u32
}

/// Sets the low 64 bits of vector register `v` to a 32-bit value, the high half kept (the C's `vreg[v][0] = x`).
fn set_low32(g: &mut GuestCtx<'_>, v: usize, x: u32) {
    let [_, hi] = g.vreg(v);
    g.set_vreg(v, [u64::from(x), hi]);
}

/// cloth.solve (entry, can return): the game's frame step to the gate; a frame it holds returns at once with the job's
/// own result, 0.
fn cloth_solve_site(g: &mut GuestCtx<'_>) -> i32 {
    if cloth_solve(cloth_clock_bits()) {
        return 0;
    }
    g.set_x(layout::RESULT_REG, 0);
    1
}

pub(crate) fn on_cloth_solve(cx: &mut SiteCx<'_, '_>) -> i32 {
    cloth_solve_site(cx.guest())
}

/// horse.jumpStep (branch, before the `b.pl` past the slow-motion branch): taken when the step is the whole frame's.
pub(crate) fn on_horse_jump_step(cx: &mut SiteCx<'_, '_>) -> i32 {
    i32::from(horse_whole_step(low32(cx.guest(), layout::HORSE_STEP_VREG)))
}

/// physics.solverSteps and physics.solverStepsOther (after `fcvtzs w1, s0`): w1 the host's count, the game's at a cap
/// of 60.
pub(crate) fn on_physics_solver_steps(cx: &mut SiteCx<'_, '_>) -> i32 {
    let g = cx.guest();
    let n = solver_steps(
        g.w(layout::SOLVER_COUNT_REG),
        low32(g, layout::SOLVER_SCALED_VREG),
        low32(g, layout::SOLVER_PER_FRAME_VREG),
    );
    g.set_w(layout::SOLVER_COUNT_REG, n);
    0
}

/// sound.job (entry, can return): the gate holds the job (non-zero) or runs it.
pub(crate) fn on_sound_job(cx: &mut SiteCx<'_, '_>) -> i32 {
    i32::from(!sound_gate(cx.guest().w(layout::SOUND_PHASE_REG)))
}

/// sound.jobStep (after `ldr s0, [x8, #0x10]`): the step the engine gets, a whole one while the gate holds the job to
/// whole steps, 0 on a frame it held.
pub(crate) fn on_sound_job_step(cx: &mut SiteCx<'_, '_>) -> i32 {
    let g = cx.guest();
    let s = sound_job_step(low32(g, layout::SOUND_STEP_VREG));
    set_low32(g, layout::SOUND_STEP_VREG, s);
    0
}

/// sound.moduleUpdate and sound.moduleUpdateLate (jump, before phase 0's call of a module, x0 the module): non-zero
/// skips the call of the music manager or the song playbacks' note module on a frame the gate held.
pub(crate) fn on_sound_module(cx: &mut SiteCx<'_, '_>) -> i32 {
    let module = cx.guest().x(layout::SOUND_MODULE_REG);
    i32::from(sound_module_held(layout::MODULE_VTABLE.read(module).unwrap_or(0)))
}

/// music.update (entry): the change flags held back since its last run are this run's.
pub(crate) fn on_music_update(_cx: &mut SiteCx<'_, '_>) -> i32 {
    bgm_begin();
    0
}

/// music.time (after `ldr s9, [x8, #0x18]`): its step and its seconds, the seconds with the step as the game wrote it.
fn music_time_site(g: &mut GuestCtx<'_>) {
    let step = sound_step(low32(g, layout::MUSIC_STEP_VREG));
    set_low32(g, layout::MUSIC_STEP_VREG, step);
    let game_step = layout::MUSIC_TIME_STEP.read(g.x(layout::MUSIC_TIME_REG)).unwrap_or(0);
    let seconds = sound_seconds(low32(g, layout::MUSIC_SECONDS_VREG), game_step);
    set_low32(g, layout::MUSIC_SECONDS_VREG, seconds);
}

pub(crate) fn on_music_time(cx: &mut SiteCx<'_, '_>) -> i32 {
    music_time_site(cx.guest());
    0
}

/// music.changeFlags and the three after it (after `ldrb w8, [x26, #0x898]`): the byte with the flags the gate held
/// back.
pub(crate) fn on_music_change_flags(cx: &mut SiteCx<'_, '_>) -> i32 {
    let g = cx.guest();
    let at = g.x(layout::MUSIC_MANAGER_REG).wrapping_add(layout::BGM_FLAGS);
    let v = bgm_flags(at, g.x(layout::MUSIC_FLAGS_REG));
    g.set_x(layout::MUSIC_FLAGS_REG, v);
    0
}

/// physics.driveTarget (after `ldr x23, [x20, #0xf0]`): the controller and its body, before the target is read.
pub(crate) fn on_physics_drive_target(cx: &mut SiteCx<'_, '_>) -> i32 {
    let g = cx.guest();
    drive_target(g.x(layout::DRIVE_CONTROLLER_REG), g.x(layout::DRIVE_BODY_REG));
    0
}

/// physics.driveTargetOther (after `ldr x24, [x20, #0xf0]`): the same on the path's other copy.
pub(crate) fn on_physics_drive_target_other(cx: &mut SiteCx<'_, '_>) -> i32 {
    let g = cx.guest();
    drive_target(g.x(layout::DRIVE_CONTROLLER_REG), g.x(layout::DRIVE_BODY_OTHER_REG));
    0
}

/// cloth.time (after `ldr d0, [x22, #8]`): its low half the host's time, by the game's frame step; the high half as
/// loaded.
fn cloth_time_site(g: &mut GuestCtx<'_>) {
    let [v, hi] = g.vreg(layout::CLOTH_TIME_VREG);
    let low = cloth_seconds(v as u32, cloth_clock_bits());
    g.set_vreg(layout::CLOTH_TIME_VREG, [(v & 0xffff_ffff_0000_0000) | u64::from(low), hi]);
}

pub(crate) fn on_cloth_time(cx: &mut SiteCx<'_, '_>) -> i32 {
    cloth_time_site(cx.guest());
    0
}

/// physics.floorCarry and the two after it (allow, the `b.gt` to the tenth): asked only when the game's own test
/// holds.
pub(crate) fn on_physics_floor_carry(cx: &mut SiteCx<'_, '_>) -> i32 {
    i32::from(floor_carry_slow(low32(cx.guest(), layout::FLOOR_INV_DT_VREG)))
}

/// song.noteCue (before the instruction after f_832b2af0's call of f_832b7b50): the flag through the rule, as site 0.
pub(crate) fn on_song_note_cue(cx: &mut SiteCx<'_, '_>) -> i32 {
    let g = cx.guest();
    let v = song_cue(0, g.x(layout::SONG_CUE_REG));
    g.set_x(layout::SONG_CUE_REG, v);
    0
}

/// song.noteCueOther (the same after f_832b2dc0's call): site 1.
pub(crate) fn on_song_note_cue_other(cx: &mut SiteCx<'_, '_>) -> i32 {
    let g = cx.guest();
    let v = song_cue(1, g.x(layout::SONG_CUE_REG));
    g.set_x(layout::SONG_CUE_REG, v);
    0
}

/// steer.rate* (replace `fmul s<d>, s0, s<m>`): s<d> = s0 / s<m> while 0 < s8 (the step) < 1, its bits tested as the
/// patch did (no host float compare, no guest flag changed); else the game's multiply, s0 * s<m> (its zero's sign from
/// the operands'), both through the runtime's exact helpers the lift's own fall back to, so the value and FPSR are the
/// Arm ones.
fn steer_rate(g: &mut GuestCtx<'_>, (d, m): (usize, usize)) {
    let a = low32(g, layout::STEER_RATE_VREG);
    let b = low32(g, m);
    let z = (a ^ b) & 0x8000_0000;
    let v = if steer_divides(low32(g, layout::STEER_STEP_VREG)) { g.fpe_div32(a, b) } else { g.fpe_fma32(a, b, z) };
    g.set_vreg(d, [u64::from(v), 0]);
}

/// steer.rateLower (replace `fmul s1, s0, s1`).
pub(crate) fn on_steer_rate_lower(cx: &mut SiteCx<'_, '_>) -> i32 {
    steer_rate(cx.guest(), layout::STEER_LOWER);
    0
}

/// steer.rateUpper (replace `fmul s0, s0, s8`).
pub(crate) fn on_steer_rate_upper(cx: &mut SiteCx<'_, '_>) -> i32 {
    steer_rate(cx.guest(), layout::STEER_UPPER);
    0
}

/// jump.takeoffSpeed (after f_80b97d10's last store of the takeoff speed to the vector at x19): the speed kept.
pub(crate) fn on_jump_takeoff_speed(cx: &mut SiteCx<'_, '_>) -> i32 {
    jump_speed(cx.guest().x(layout::JUMP_VEC_REG));
    0
}

/// jump.takeoffVelocity (before f_804f5030's set-velocity call: x19 the body's object, x2 its linear velocity).
pub(crate) fn on_jump_takeoff_velocity(cx: &mut SiteCx<'_, '_>) -> i32 {
    let g = cx.guest();
    takeoff_velocity(g.x(layout::TAKEOFF_OBJECT_REG), g.x(layout::TAKEOFF_VELOCITY_REG));
    0
}

/// guidewisp.turnHeading (after `ldurb w8, [x29, #-0x6c]`): the turned heading, before it is projected onto her up vector's
/// plane.
fn guidewisp_turn_heading_site(g: &mut GuestCtx<'_>) {
    if !timed() {
        return;
    }
    let step = frame_step_bits().map_or(0.0, float);
    let heading = layout::GUIDEWISP_HEADING_VREGS.map(|v| float(low32(g, v)));
    let up = layout::GUIDEWISP_UP_VREGS.map(|v| float(low32(g, v)));
    if let Some(h) = guidewisp_heading_rule(heading, up, step, true) {
        for (v, x) in layout::GUIDEWISP_HEADING_VREGS.into_iter().zip(h) {
            set_low32(g, v, bits(x));
        }
    }
}

pub(crate) fn on_guidewisp_turn_heading(cx: &mut SiteCx<'_, '_>) -> i32 {
    guidewisp_turn_heading_site(cx.guest());
    0
}

/// This module's engine callbacks, by site (for `engine::install`).
pub(crate) const ENGINE_CALLBACKS: &[(&str, SiteFn)] = &[
    ("cloth.solve", on_cloth_solve),
    ("horse.jumpStep", on_horse_jump_step),
    ("physics.solverSteps", on_physics_solver_steps),
    ("physics.solverStepsOther", on_physics_solver_steps),
    ("sound.job", on_sound_job),
    ("sound.jobStep", on_sound_job_step),
    ("sound.moduleUpdate", on_sound_module),
    ("sound.moduleUpdateLate", on_sound_module),
    ("music.update", on_music_update),
    ("music.time", on_music_time),
    ("music.changeFlags", on_music_change_flags),
    ("music.changeFlags1", on_music_change_flags),
    ("music.changeFlags2", on_music_change_flags),
    ("music.changeFlags6", on_music_change_flags),
    ("physics.driveTarget", on_physics_drive_target),
    ("physics.driveTargetOther", on_physics_drive_target_other),
    ("cloth.time", on_cloth_time),
    ("physics.floorCarry", on_physics_floor_carry),
    ("physics.floorCarryOther", on_physics_floor_carry),
    ("physics.floorCarryThird", on_physics_floor_carry),
    ("song.noteCue", on_song_note_cue),
    ("song.noteCueOther", on_song_note_cue_other),
    ("steer.rateLower", on_steer_rate_lower),
    ("steer.rateUpper", on_steer_rate_upper),
    ("jump.takeoffSpeed", on_jump_takeoff_speed),
    ("jump.takeoffVelocity", on_jump_takeoff_velocity),
    ("guidewisp.turnHeading", on_guidewisp_turn_heading),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_rule_reads_off_in_any_case_and_trimmed() {
        for v in ["", "  ", "0", "false", "OFF", " no\r\n", "\tFalse "] {
            assert!(value_off(v), "{v:?}");
        }
        for v in ["1", "on", "yes", "00", "offf", "2000"] {
            assert!(!value_off(v), "{v:?}");
        }
        assert_eq!(hex(0), "0");
        assert_eq!(hex(0x8045_6da4), "0x80456da4");
    }

    #[test]
    fn a_spin_cell_keeps_its_words_between_runs() {
        let c: SpinCell<2> = SpinCell::new();
        c.with(|w| *w = [1, 2]);
        assert_eq!(c.with(|w| *w), [1, 2]);
    }

    #[test]
    fn the_movie_clock_never_goes_back_across_a_change_of_clocks() {
        let mut t = MovieTime::default();
        assert_eq!(t.step(false, 1000), 1000);
        assert_eq!(t.step(true, 50), 1000, "the game clock goes on from the wall's last");
        assert_eq!(t.step(true, 80), 1030);
        assert_eq!(t.step(false, 900), 1030, "never back");
        assert_eq!(MovieTime::from_words(t.to_words()), t);
    }

    #[test]
    fn the_sound_gate_runs_once_a_whole_step_at_120_fps() {
        let mut g = SoundGate::default();
        let runs: Vec<bool> = (0..6).map(|_| sound_gate_step(&mut g, 0, 0.5, true)).collect();
        assert_eq!(runs, [false, true, false, true, false, true]);
        assert!(!sound_gate_step(&mut g, 0, 0.5, true));
        assert!(!sound_gate_step(&mut g, 3, 0.0, true), "the other phases follow phase 0");
        assert!(sound_gate_step(&mut g, 0, 1.02, true), "a whole step runs and keeps the remainder");
        assert_eq!(g.part, 0.5);
        assert!(sound_gate_step(&mut g, 0, f32::NAN, true));
        assert_eq!(g, SoundGate::default(), "NaN clears the remainder");
        assert!(sound_gate_step(&mut g, 0, 0.5, false), "a cap of 60: every phase");
        assert_eq!(SoundGate::from_word(0), SoundGate::default());
        let held = SoundGate { part: 0.25, run: false };
        assert_eq!(SoundGate::from_word(held.to_word()), held);
    }

    #[test]
    fn a_held_frame_runs_phase_0_with_no_step_and_skips_the_counting_modules() {
        // (a sound event queued for one frame is taken by phase 0's run of that frame: at 144 fps the Lens of Truth's
        // on and off sounds were lost on the held ones, Claysong #2721)
        for fps in [120.0f32, 144.0, 165.0, 240.0] {
            let step = 60.0 / fps;
            let (mut g, mut runs, mut clock) = (SoundGate::default(), 0u32, 0.0f32);
            for _ in 0..2400 {
                let run = sound_gate_step(&mut g, 0, step, true);
                let held = !g.run;
                assert!(sound_phase_runs(run, 0), "phase 0 on every frame");
                assert_eq!(sound_phase_runs(sound_gate_step(&mut g, 1, 1.0, true), 1), run);
                assert_eq!(sound_phase_runs(sound_gate_step(&mut g, 2, 1.0, true), 2), run);
                clock += float(sound_job_step_rule(bits(step), held, true));
                assert_eq!(sound_module_held_rule(true, held), !run, "the modules that count the job's runs");
                assert!(!sound_module_held_rule(false, held), "the rest on every frame");
                runs += u32::from(run);
            }
            assert_eq!(clock, runs as f32, "the engine handed a whole step a run and none between");
            let real = 2400.0 * step;
            assert!((clock - real).abs() <= 0.01 * real, "its clock is the real one: {clock} of {real}");
        }
        let mut g = SoundGate::default();
        assert!(!sound_gate_step(&mut g, 0, 0.5, true));
        assert!(sound_gate_step(&mut g, 0, 0.5, false) && g.run, "a cap of 60 holds no frame");
        // (the gate itself, at its head and at the sites after it: a half step holds the frame, the next one runs.
        // The modules known by their vtables; no other test runs the gate)
        assert!(sound_gate_at(0, 0.5, true), "phase 0 on a held frame");
        assert!(!sound_gate_at(1, 1.0, true) && !sound_gate_at(2, 1.0, true));
        assert!(sound_module_held(layout::MUSIC_VTABLE) && sound_module_held(layout::SONG_NOTE_VTABLE));
        assert!(!sound_module_held(0x84bf_7000), "another module");
        assert_eq!(sound_job_step(bits(0.5)), 0);
        assert!(sound_gate_at(0, 0.5, true) && sound_gate_at(1, 1.0, true));
        assert!(!sound_module_held(layout::MUSIC_VTABLE), "a frame the job runs");
    }

    #[test]
    fn the_sound_feed_is_a_whole_step_while_held() {
        let half = bits(0.5);
        assert_eq!(sound_step_rule(half, true), bits(1.0));
        assert_eq!(sound_step_rule(half, false), half);
        assert_eq!(sound_step_rule(bits(1.5), true), bits(1.5));
        assert_eq!(sound_seconds_rule(bits(1.0 / 120.0), half, true), bits((1.0f32 / 120.0) / 0.5));
        assert_eq!(sound_seconds_rule(bits(0.25), bits(2.0), true), bits(0.25));
    }

    #[test]
    fn the_solver_steps_round_up_under_a_whole_step() {
        // (8 steps a 60 fps frame: 8 x 0.49 + 0.001 cut to 3 by the game, 4 here)
        let scaled = |step: f32| bits(step * 8.0 + 0.001);
        assert_eq!(solver_steps_rule(3, scaled(0.49), bits(8.0), true), 4);
        assert_eq!(solver_steps_rule(3, scaled(0.49), bits(8.0), false), 3, "a cap of 60");
        assert_eq!(solver_steps_rule(8, scaled(1.0), bits(8.0), true), 8, "a whole step: the game's");
        assert_eq!(solver_steps_rule(0, scaled(0.05), bits(4.0), true), 1, "at least 1");
        assert_eq!(solver_steps_rule(5, scaled(0.5), bits(8.0), true), 5, "never under the game's");
    }

    #[test]
    fn a_horse_step_of_the_whole_frame_is_not_slow_motion() {
        assert!(horse_whole_step_rule(bits(0.5), bits(0.5), true));
        assert!(!horse_whole_step_rule(bits(0.25), bits(0.5), true), "slow motion within the frame");
        assert!(!horse_whole_step_rule(bits(0.5), bits(0.5), false));
        assert!(!horse_whole_step_rule(bits(0.5), 0, true), "no time object");
        assert!(!horse_whole_step_rule(bits(1.0), bits(1.0), true), "60 fps: the game's test");
    }

    #[test]
    fn a_floor_carries_in_full_on_a_short_frame() {
        // (120 fps: 1/dt 120, step 0.5: 60, not slow)
        assert!(!floor_carry_slow_rule(bits(120.0), bits(0.5), true));
        assert!(floor_carry_slow_rule(bits(240.0), bits(0.5), true), "time slowed: the tenth");
        assert!(floor_carry_slow_rule(bits(120.0), bits(0.5), false));
        assert!(floor_carry_slow_rule(bits(120.0), 0, true));
    }

    #[test]
    fn a_backflip_gets_the_rest_of_its_takeoff_step() {
        assert!(takeoff_match(3.84, 3.85, 0.5));
        assert!(!takeoff_match(3.0, 3.85, 0.5), "not the takeoff's speed");
        assert!(!takeoff_match(3.84, 3.85, 1.0), "a 60 fps frame");
        let rest = takeoff_rest_speed(0.0, 3.84, 0.5, 0.5);
        assert!((rest - 3.84).abs() < 1e-6, "{rest}");
        assert_eq!(takeoff_rest_speed(3.5, 3.84, 0.5, 0.5), 3.5, "still rising: left");
    }

    #[test]
    fn a_driven_target_carries_last_updates_shortfall() {
        let mut st = DriveCarry::default();
        let body = 0x10_0000_1000;
        let mut target = [0.0, 1.0, 0.0];
        drive_carry(&mut st, body, 1, true, [0.0; 3], &mut target);
        assert_eq!(target, [0.0, 1.0, 0.0], "a climb starts from the game's own");
        // (the physics delivered 0.8 of it: the next target from there, with the 0.2 left carried)
        let mut target = [0.0, 1.8, 0.0];
        drive_carry(&mut st, body, 2, true, [0.0, 0.8, 0.0], &mut target);
        assert!((target[1] - 2.0).abs() < 1e-6, "{target:?}");
        let mut again = [0.0, 1.8, 0.0];
        drive_carry(&mut st, body, 2, true, [0.0, 0.8, 0.0], &mut again);
        assert_eq!(again, target, "run again: the target given, nothing carried twice");
        let mut gap = [0.0, 3.0, 0.0];
        drive_carry(&mut st, body, 9, true, [0.0, 2.0, 0.0], &mut gap);
        assert_eq!(gap, [0.0, 3.0, 0.0], "after a gap: the game's");
        let mut off = [f32::NAN, 0.0, 0.0];
        drive_carry(&mut st, body, 10, true, [0.0; 3], &mut off);
        assert!(off[0].is_nan(), "not a number: left as it is");
        assert_eq!(DriveCarry::from_words(&st.to_words()), st);
    }

    #[test]
    fn the_carry_is_at_most_three_moves() {
        let mut st = DriveCarry::default();
        let mut t = [0.0, 1.0, 0.0];
        drive_carry(&mut st, 1, 1, true, [0.0; 3], &mut t);
        // (held back by a wall: the body still at 0, this move 0.1)
        let mut t = [0.0, 0.1, 0.0];
        drive_carry(&mut st, 1, 2, true, [0.0; 3], &mut t);
        assert!((t[1] - 0.4).abs() < 1e-6, "{t:?}");
    }

    #[test]
    fn the_cloth_keeps_the_clock_below_60_fps() {
        assert_eq!(cloth_seconds_rule(bits(1.0 / 60.0), bits(3.3), true), bits((1.0f32 / 60.0) * 3.3));
        assert_eq!(cloth_seconds_rule(bits(1.0 / 60.0), bits(0.5), true), bits(1.0 / 60.0));
        assert_eq!(cloth_seconds_rule(bits(1.0 / 60.0), bits(9.0), true), bits(1.0 / 60.0));
        assert_eq!(cloth_seconds_rule(bits(1.0 / 60.0), bits(3.3), false), bits(1.0 / 60.0));
    }

    #[test]
    fn the_cloth_solves_once_a_60th_and_every_job_of_a_frame_alike() {
        let mut g = ClothGate::default();
        assert!(cloth_gate_step(&mut g, 10.25, 0.25, true, true), "the first frame");
        assert!(cloth_gate_step(&mut g, 10.25, 0.25, true, true), "its other job");
        assert!(!cloth_gate_step(&mut g, 10.5, 0.25, true, true));
        assert!(!cloth_gate_step(&mut g, 10.5, 0.25, true, true));
        assert!(cloth_gate_step(&mut g, 11.0, 0.25, true, true), "a whole 60th crossed");
        assert!(cloth_gate_step(&mut g, 2.0, 0.25, true, true), "a clock that went back");
        assert!(cloth_gate_step(&mut g, 2.25, 1.0, true, true), "a whole step");
        assert!(!g.have);
        assert!(cloth_gate_step(&mut g, f64::NAN, 0.25, true, true));
        assert_eq!(ClothGate::from_words(&[0, 0]), ClothGate::default());
        let held = ClothGate { clock: 3.5, solve: false, have: true };
        assert_eq!(ClothGate::from_words(&held.to_words()), held);
    }

    #[test]
    fn a_note_flag_read_again_before_the_job_ran_is_the_same_note() {
        let mut s = SongCue::default();
        assert!(song_cue_step(&mut s, true, 5, true));
        assert!(!song_cue_step(&mut s, true, 5, true), "the same run");
        assert!(song_cue_step(&mut s, true, 6, true), "the job ran: a new note");
        assert!(!song_cue_step(&mut s, false, 6, true));
        assert!(song_cue_step(&mut s, true, 6, false), "a cap of 60: the game's");
    }

    #[test]
    fn the_steering_rate_divides_only_for_a_step_under_one() {
        assert!(steer_divides(bits(0.5)));
        assert!(!steer_divides(bits(1.0)));
        assert!(!steer_divides(0));
        assert!(!steer_divides(bits(-0.5)), "a negative step's bits are above 1.0's");
    }

    /// One of f_808b5ff0's updates over a level heading at `yaw` with a held bank `up`: the turn toward `target` by the
    /// game's rate (0.14 of the angle a 60 fps frame), then the projection onto up's plane.
    fn guidewisp_turn(yaw: f32, target: f32, up: [f32; 3], step: f32, timed: bool) -> f32 {
        let turned = yaw + 0.14 * step * (target - yaw);
        let level = [turned.sin(), 0.0, turned.cos()];
        let h = guidewisp_heading_rule(level, up, step, timed).unwrap_or(level);
        let dot = h[0] * up[0] + h[1] * up[1] + h[2] * up[2];
        (h[0] - up[0] * dot).atan2(h[2] - up[2] * dot)
    }

    /// GuideWisp's up vector banked as she was seen stuck: the heading at `yaw` swings 2.4 degrees a frame.
    fn guidewisp_bank(yaw: f32) -> [f32; 3] {
        let (pitch, roll) = ((-9.76f32).to_radians(), (-14.54f32).to_radians());
        let (x, y, z) = (-roll.sin(), pitch.cos() * roll.cos(), pitch.sin() * roll.cos());
        [x * yaw.cos() + z * yaw.sin(), y, z * yaw.cos() - x * yaw.sin()]
    }

    #[test]
    fn guidewisp_turns_as_far_in_a_second_at_144_fps_as_at_60() {
        // (her bank held as she was seen stuck, the target 34 degrees off)
        let start = 111.94f32.to_radians();
        let second = |fps: u16, timed: bool| {
            let step = 60.0 / f32::from(fps);
            (0..fps).fold(start, |yaw, _| guidewisp_turn(yaw, start - 0.6, guidewisp_bank(start), step, timed)).to_degrees()
        };
        let at_60 = second(60, false);
        for fps in [90, 120, 144, 165, 240] {
            let d = (second(fps, true) - at_60).abs();
            assert!(d < 1.0, "{fps} fps: {d} degrees from 60 fps's heading, {at_60}");
        }
        let game = second(144, false);
        assert!((game - at_60).abs() > 5.0, "the game's own at 144 fps ({game}) is off 60's ({at_60})");
    }

    #[test]
    fn navis_heading_is_the_games_at_a_whole_step_and_at_a_cap_of_60() {
        let (h, up) = ([0.6f32, 0.0, 0.8], [0.2f32, 0.96, 0.196]);
        assert_eq!(guidewisp_heading_rule(h, up, 0.5, false), None, "a cap of 60");
        assert_eq!(guidewisp_heading_rule(h, up, 1.0, true), None, "a 60 fps frame");
        assert_eq!(guidewisp_heading_rule(h, up, 1.4, true), None, "a longer one");
        assert_eq!(guidewisp_heading_rule(h, up, 0.0, true), None, "no step");
        assert_eq!(guidewisp_heading_rule(h, up, f32::NAN, true), None);
        assert_eq!(guidewisp_heading_rule([f32::NAN, 0.0, 1.0], up, 0.5, true), None);
        assert_eq!(guidewisp_heading_rule([0.0; 3], up, 0.5, true), None, "no heading");
        assert_eq!(guidewisp_heading_rule(h, [1.0, 0.0, 0.0], 0.5, true), None, "an up vector on its side");
        let got = guidewisp_heading_rule(h, up, 0.5, true).expect("a short frame's");
        let dot = got[0] * up[0] + got[1] * up[1] + got[2] * up[2];
        assert!(dot.abs() < 1e-5, "in up's plane: {got:?}");
        let same = guidewisp_heading_rule(h, [0.0, 1.0, 0.0], 0.5, true).expect("a short frame's");
        assert!(same.iter().zip(&h).all(|(a, b)| (a - b).abs() < 1e-5), "no bank: {same:?}");
    }

    #[test]
    fn every_callback_names_a_site_of_the_def() {
        for (site, _) in ENGINE_CALLBACKS {
            assert!(game_sites::SiteId::by_name(site).is_some(), "{site}");
        }
    }
}
