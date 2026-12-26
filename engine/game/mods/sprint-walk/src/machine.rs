//! The sprint's rules: when Hero sprints, from
//! Sprint's presses and Hero's state.
//!
//! Two threads share it. The controllers' reads ([`Sprint::input`], the thread that reads them for the game) note the
//! presses, what blocks them and ZL; Hero's update ([`Sprint::step`], at the hook site `sprint.hero`, on one game
//! thread at a time) decides whether the sprint is on this update, and the stance site reads that
//! ([`Sprint::active`]). What both write is atomic; what only one of them keeps is behind its own lock.
//!
//! **Held** (Toggle off): Hero sprints while Sprint's key or button is held, from a press that began in gameplay.
//!
//! **Toggled** (Toggle on, the default; its rules as Hotoni's sprint mod describes them): a press starts the sprint,
//! the next press or Hero's state ends it. A toggled sprint goes on through jumps, slides, rolls and landings (a roll
//! keeps it, and it goes on when the roll ends) and ends when Hero's state is anything else (an attack, Z-targeting,
//! an item, talking, swimming, climbing, a ledge, Steed, a cutscene), when ZL is held, or after
//! [`WAIT_STOP_FRAMES`] 60 Hz frames standing still ([`WAIT_START_FRAMES`] after a press made while standing, before
//! Hero has moved), at any frame rate. It is Hero's state's to end, not the input's: Insert open and the focus lost
//! hold it as it is, the game's pause and its panel too (their screens' updates say they are open), and a load, which
//! stops Hero's update; back, Hero has [`WAIT_START_FRAMES`] to move again, as after a press. A turn, a U-turn too,
//! keeps it.
//!
//! **A press counts for Sprint only when it begins in gameplay**: Hero updated within [`GAMEPLAY_POLLS`] reads and no
//! event (a conversation, a cutscene) running. Hero's update goes on during a conversation, where the left stick's
//! press hides the text box; Sprint has that press when its row is on, so a press of it that begins outside gameplay
//! is handed to the game as LS for as long as it is held, and starts no sprint.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use crate::hooks::{StateKind, Stillness};

/// The left stick's press, as the game's buttons hold it (`host/nn_hid.c`'s `B_LS`).
pub const BIT_LS: u64 = 1 << 4;
/// ZL (targeting), as the game's buttons hold it (`B_ZL`).
pub const BIT_ZL: u64 = 1 << 8;

/// A press is Sprint's while Hero's update ran within this many reads of the controllers.
pub const GAMEPLAY_POLLS: i32 = 8;
/// Standing still this many 60 Hz frames ends a toggled sprint that has moved.
pub const WAIT_STOP_FRAMES: f64 = 4.0;
/// ... and this many after a press made while standing, before Hero has moved.
pub const WAIT_START_FRAMES: f64 = 90.0;
/// The 60 Hz frames the game's pause or panel is given to open after Plus or Minus.
pub const PAUSE_OPEN_FRAMES: f64 = 30.0;

/// Why no press is Sprint's or the game's at a read of the controllers (`hos_sprint_input`'s `blocked`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Blocked(pub u32);

impl Blocked {
    /// Nothing blocks.
    pub const NONE: Blocked = Blocked(0);
    /// Insert open, the clayflute waiting for a note, a test run that keeps the player out: ends a held sprint, not a
    /// toggled one.
    pub const BLOCKED: u32 = 1;
    /// Toggled, the player's input does not reach the game (Insert open, the focus lost): also holds a toggled sprint
    /// as it is.
    pub const AWAY: u32 = 2;
    /// Plus or Minus pressed at this read (the game's pause or its panel opens): holds a toggled sprint while the game
    /// stops under them.
    pub const PAUSE: u32 = 4;

    fn has(self, bit: u32) -> bool {
        self.0 & bit != 0
    }
}

/// One read of the controllers, as the host hands it over (`hos_sprint_input`'s arguments).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InputRead {
    /// The buttons the game gets (the Switch's bits).
    pub buttons: u64,
    /// The Sprint row is on, with its bindings laid out (the host's view).
    pub on: bool,
    /// Sprint's key, gamepad input or a test run's `SPRINT` is held.
    pub down: bool,
    /// That gamepad input is the left stick's press (and no key holds Sprint).
    pub l3: bool,
    /// Sprint's Toggle (the Controls page's cell).
    pub toggle: bool,
    /// A toggled sprint ends: the row turned off, or the bindings laid out again.
    pub reset: bool,
    /// What blocks the presses.
    pub blocked: Blocked,
}

/// Why a toggled sprint started or ended: one log line each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// A press started it.
    Press,
    /// The next press ended it.
    NextPress,
    /// The row turned off, or the controls were laid out again.
    Reset,
    /// An event (a conversation, a cutscene) began.
    Event,
    /// ZL is held.
    ZlHeld,
    /// Hero's state is another action.
    State,
    /// Hero stood still.
    Stopped,
    /// Hero did not start moving after the press.
    NeverMoved,
}

impl Why {
    /// The reason as the log says it.
    #[must_use]
    pub fn text(self) -> &'static str {
        match self {
            Why::Press => "a press",
            Why::NextPress => "the next press",
            Why::Reset => "the row turned off or the controls laid out",
            Why::Event => "an event (a conversation, a cutscene)",
            Why::ZlHeld => "ZL held",
            Why::State => "Hero's state, another action",
            Why::Stopped => "Hero stopped",
            Why::NeverMoved => "Hero did not start moving after the press",
        }
    }
}

/// A toggled sprint started or ended (`said`): what the log tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Said {
    /// It started (`false`: ended).
    pub on: bool,
    /// Why.
    pub why: Why,
    /// Hero's state at his last update (`None`: none read).
    pub state: Option<i32>,
}

impl Said {
    /// The log's line.
    #[must_use]
    pub fn line(&self) -> String {
        format!(
            "input: a toggled sprint {}: {} (Hero's state {})",
            if self.on { "starts" } else { "ends" },
            self.why.text(),
            self.state.unwrap_or(-1)
        )
    }
}

/// What only the controllers' reads keep.
#[derive(Debug, Default)]
struct InputOnly {
    was_down: bool,
    passing: bool,
}

/// What only Hero's update keeps.
#[derive(Debug)]
struct StepOnly {
    paused: bool,
    pause_wait: f64,
    moved: bool,
    wait_frames: f64,
    still: Stillness,
}

/// The sprint's state, shared by the controllers' reads and Hero's update.
#[derive(Debug)]
pub struct Sprint {
    /// The Sprint row on.
    enabled: AtomicBool,
    /// The Toggle on.
    toggled: AtomicBool,
    /// A press of Sprint's since Hero's last update.
    pressed: AtomicBool,
    /// A toggled sprint ends at Hero's next update.
    reset_pending: AtomicBool,
    /// Sprint held at the last read.
    held: AtomicBool,
    /// The press now held began in gameplay: Sprint's.
    latched: AtomicBool,
    /// ZL held at the last read.
    zl_held: AtomicBool,
    /// Reads since Hero's last update (none yet: not gameplay).
    polls: AtomicI32,
    /// The sprint is on: the dash input goes in.
    active: AtomicBool,
    /// Toggled, Insert open or the focus lost: the sprint held as it is.
    holding: AtomicBool,
    /// Toggled, Plus or Minus pressed since Hero's last update.
    pause_pressed: AtomicBool,
    /// Hero's state at his last update (-1: none read), for the log.
    state_id: AtomicI32,
    input_only: Mutex<InputOnly>,
    step_only: Mutex<StepOnly>,
}

impl Default for Sprint {
    fn default() -> Self {
        Self::new()
    }
}

const RELAXED: Ordering = Ordering::Relaxed;

impl Sprint {
    /// No sprint, no read yet.
    #[must_use]
    pub const fn new() -> Self {
        Sprint {
            enabled: AtomicBool::new(false),
            toggled: AtomicBool::new(false),
            pressed: AtomicBool::new(false),
            reset_pending: AtomicBool::new(false),
            held: AtomicBool::new(false),
            latched: AtomicBool::new(false),
            zl_held: AtomicBool::new(false),
            polls: AtomicI32::new(GAMEPLAY_POLLS),
            active: AtomicBool::new(false),
            holding: AtomicBool::new(false),
            pause_pressed: AtomicBool::new(false),
            state_id: AtomicI32::new(-1),
            input_only: Mutex::new(InputOnly { was_down: false, passing: false }),
            step_only: Mutex::new(StepOnly {
                paused: false,
                pause_wait: 0.0,
                moved: false,
                wait_frames: 0.0,
                still: Stillness::new(),
            }),
        }
    }

    /// Back to no sprint and no read, as at the start (the mod stopped or started again).
    pub fn reset(&self) {
        for a in [
            &self.enabled,
            &self.toggled,
            &self.pressed,
            &self.reset_pending,
            &self.held,
            &self.latched,
            &self.zl_held,
            &self.active,
            &self.holding,
            &self.pause_pressed,
        ] {
            a.store(false, RELAXED);
        }
        self.polls.store(GAMEPLAY_POLLS, RELAXED);
        self.state_id.store(-1, RELAXED);
        *lock(&self.input_only) = InputOnly::default();
        let mut s = lock(&self.step_only);
        *s = StepOnly { paused: false, pause_wait: 0.0, moved: false, wait_frames: 0.0, still: Stillness::new() };
    }

    /// Whether the Sprint row is on (as the last read said).
    #[must_use]
    pub fn enabled(&self) -> bool {
        self.enabled.load(RELAXED)
    }

    /// Whether the sprint is on now: the dash input goes in.
    #[must_use]
    pub fn active(&self) -> bool {
        self.active.load(RELAXED)
    }

    /// Hero's state at his last update, for the log.
    #[must_use]
    pub fn state_id(&self) -> Option<i32> {
        let id = self.state_id.load(RELAXED);
        (id >= 0).then_some(id)
    }

    /// Notes Hero's state as his update read it (`None`: none).
    pub fn set_state_id(&self, id: Option<i32>) {
        self.state_id.store(id.unwrap_or(-1), RELAXED);
    }

    /// Hero's update began: whether Hero was not updated for [`GAMEPLAY_POLLS`] reads before it (a pause, a load),
    /// and the count starts again.
    pub fn hero_updated(&self) -> bool {
        let resumed = self.polls.load(RELAXED) >= GAMEPLAY_POLLS;
        self.polls.store(0, RELAXED);
        resumed
    }

    /// Runs `f` with Hero's stillness, which only Hero's update keeps.
    pub fn with_stillness<R>(&self, f: impl FnOnce(&mut Stillness) -> R) -> R {
        f(&mut lock(&self.step_only).still)
    }

    /// One read of the controllers (`hos_sprint_input`): `event_running` says whether an event (a conversation, a
    /// cutscene) runs, asked only while the row is on. The buttons the game gets (with LS while a press of the left
    /// stick that began outside gameplay is held), and a toggled sprint that ended here.
    pub fn input(&self, read: InputRead, event_running: impl FnOnce() -> bool) -> (u64, Option<Said>) {
        let InputRead { buttons, on, down, l3, toggle, reset, blocked } = read;
        let mut io = lock(&self.input_only);
        let away = blocked.has(Blocked::AWAY);
        if blocked.has(Blocked::PAUSE) && toggle {
            self.pause_pressed.store(true, RELAXED);
        }
        let blocked = blocked.has(Blocked::BLOCKED) || away;
        if !on || toggle != self.toggled.load(RELAXED) {
            self.active.store(false, RELAXED);
            self.pressed.store(false, RELAXED);
        }
        self.enabled.store(on, RELAXED);
        self.toggled.store(toggle, RELAXED);
        if !on {
            self.latched.store(false, RELAXED);
            self.held.store(false, RELAXED);
            self.holding.store(false, RELAXED);
            self.polls.store(GAMEPLAY_POLLS, RELAXED);
            io.was_down = down;
            io.passing = false;
            return (buttons, None);
        }
        let n = self.polls.load(RELAXED);
        if n <= GAMEPLAY_POLLS {
            self.polls.store(n + 1, RELAXED);
        }
        let event = event_running();
        let gameplay = n < GAMEPLAY_POLLS && !event;
        // (a press is decided at its start, for its whole length: Sprint's when it begins in gameplay; else the
        // game's, the left stick's press as LS, and no sprint's)
        if down && !io.was_down {
            let mine = gameplay && !blocked;
            self.latched.store(mine, RELAXED);
            if mine {
                self.pressed.store(true, RELAXED);
            }
            io.passing = !mine && !blocked && l3;
        } else if !down {
            self.latched.store(false, RELAXED);
            io.passing = false;
        }
        // (a toggled sprint is Hero's state's to end, not the input's: blocked ends none, and Insert open and the
        // focus lost hold it as it is, as the game's pause does. An event is Hero's state: it ends it)
        let hold = toggle && away && !event;
        let mut said = None;
        if blocked || event {
            self.latched.store(false, RELAXED);
            if event && toggle && self.active.load(RELAXED) {
                said = Some(Said { on: false, why: Why::Event, state: self.state_id() });
            }
            if event || !toggle {
                self.active.store(false, RELAXED);
                self.pressed.store(false, RELAXED);
            }
            if blocked {
                io.passing = false;
            }
        }
        self.holding.store(hold, RELAXED);
        io.was_down = down;
        if reset {
            self.reset_pending.store(true, RELAXED);
            self.pressed.store(false, RELAXED);
        }
        self.held.store(down, RELAXED);
        self.zl_held.store(buttons & BIT_ZL != 0, RELAXED);
        (if io.passing { buttons | BIT_LS } else { buttons }, said)
    }

    /// The sprint for this update of Hero (`hos_sprint_step`): whether it is on, and a toggled sprint that started or
    /// ended. `kind`: what Hero's state does to it; `resumed`: Hero was not updated for a while before (a load);
    /// `menu`: the game's pause or panel screen updated; `step`: the 60 Hz frames this update is worth.
    pub fn step(&self, kind: StateKind, resumed: bool, menu: bool, step: f64) -> (bool, Option<Said>) {
        let mut s = lock(&self.step_only);
        let toggled = self.toggled.load(RELAXED);
        let mut on = self.active.load(RELAXED);
        let was = on;
        let mut why = None;
        let (mut kind, mut resumed) = (kind, resumed);
        if self.reset_pending.swap(false, RELAXED) {
            on = false;
            why = Some(Why::Reset);
        }
        let said = |on: bool, why: Option<Why>| {
            why.filter(|_| toggled && on != was).map(|why| Said { on, why, state: self.state_id() })
        };
        if toggled && self.holding.load(RELAXED) {
            // (Insert open or the focus lost: the sprint as it is, a press kept for later; back, the time a press
            // gives to start moving again, as after a pause or a load)
            if on {
                s.moved = false;
                s.wait_frames = 0.0;
            }
            self.active.store(on, RELAXED);
            return (on, said(on, why));
        }
        // (screen updates, not Hero's position, tell when the menu is open and when it closes)
        if self.pause_pressed.swap(false, RELAXED) && !s.paused && toggled && on {
            s.pause_wait = PAUSE_OPEN_FRAMES;
        }
        if menu && toggled {
            s.paused = true;
            s.pause_wait = 0.0;
            s.moved = false;
            s.wait_frames = 0.0;
            self.pressed.store(false, RELAXED);
            self.active.store(on, RELAXED);
            return (on, said(on, why));
        }
        if s.paused {
            s.paused = false;
            resumed = true;
        }
        if s.pause_wait > 0.0 {
            s.pause_wait -= step;
            if kind == StateKind::Wait {
                kind = StateKind::Keep;
            }
        }
        let press = self.pressed.swap(false, RELAXED);
        let zl = self.zl_held.load(RELAXED);
        if zl {
            kind = StateKind::Stop;
        }
        if !self.enabled.load(RELAXED) {
            on = false;
        } else if !toggled {
            on = self.held.load(RELAXED) && self.latched.load(RELAXED) && kind != StateKind::Stop;
        } else if press {
            if on {
                on = false;
                why = Some(Why::NextPress);
            } else if kind != StateKind::Stop {
                on = true;
                s.moved = kind == StateKind::Move;
                s.wait_frames = 0.0;
                why = Some(Why::Press);
            }
        } else if on {
            if resumed {
                s.moved = false;
                s.wait_frames = 0.0;
            }
            match kind {
                StateKind::Stop => {
                    on = false;
                    why = Some(if zl { Why::ZlHeld } else { Why::State });
                }
                StateKind::Wait => {
                    s.wait_frames += step;
                    if s.wait_frames > if s.moved { WAIT_STOP_FRAMES } else { WAIT_START_FRAMES } {
                        on = false;
                        why = Some(if s.moved { Why::Stopped } else { Why::NeverMoved });
                    }
                }
                StateKind::Move | StateKind::Keep => {
                    s.wait_frames = 0.0;
                    s.moved |= kind == StateKind::Move;
                }
            }
        }
        self.active.store(on, RELAXED);
        (on, said(on, why))
    }
}

/// A lock whatever a panic left in it: the state is plain numbers, valid at any point.
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(down: bool, toggle: bool) -> InputRead {
        InputRead { on: true, down, toggle, ..InputRead::default() }
    }

    /// The reads of a press in gameplay: Hero updated just before.
    fn press(s: &Sprint, toggle: bool) {
        s.hero_updated();
        s.input(read(true, toggle), || false);
        s.input(read(false, toggle), || false);
    }

    #[test]
    fn held_sprints_while_the_press_that_began_in_gameplay_is_held() {
        let s = Sprint::new();
        s.hero_updated();
        s.input(read(true, false), || false);
        assert!(s.step(StateKind::Move, false, false, 1.0).0);
        assert!(s.step(StateKind::Wait, false, false, 1.0).0, "held: standing does not end it");
        assert!(!s.step(StateKind::Stop, false, false, 1.0).0, "another action does");
        s.input(read(false, false), || false);
        assert!(!s.step(StateKind::Move, false, false, 1.0).0, "let go");
    }

    #[test]
    fn a_press_outside_gameplay_is_the_games_left_stick() {
        let s = Sprint::new();
        // (no update of Hero yet: not gameplay)
        let r = InputRead { l3: true, ..read(true, true) };
        let (buttons, _) = s.input(r, || false);
        assert_eq!(buttons, BIT_LS, "handed to the game as LS");
        let (buttons, _) = s.input(r, || false);
        assert_eq!(buttons, BIT_LS, "for as long as it is held");
        assert!(!s.step(StateKind::Move, false, false, 1.0).0, "and it starts no sprint");
        let (buttons, _) = s.input(read(false, true), || false);
        assert_eq!(buttons, 0);
    }

    #[test]
    fn a_press_during_an_event_is_not_sprints() {
        let s = Sprint::new();
        s.hero_updated();
        let (_, said) = s.input(read(true, true), || true);
        assert_eq!(said, None);
        assert!(!s.step(StateKind::Move, false, false, 1.0).0);
    }

    #[test]
    fn a_toggled_sprint_starts_on_a_press_and_ends_on_the_next() {
        let s = Sprint::new();
        press(&s, true);
        let (on, said) = s.step(StateKind::Move, false, false, 1.0);
        assert!(on);
        assert_eq!(said.map(|s| s.why), Some(Why::Press));
        assert!(s.step(StateKind::Keep, false, false, 1.0).0, "a roll keeps it");
        press(&s, true);
        let (on, said) = s.step(StateKind::Move, false, false, 1.0);
        assert!(!on);
        assert_eq!(said.map(|s| (s.on, s.why)), Some((false, Why::NextPress)));
    }

    #[test]
    fn a_toggled_sprint_ends_after_standing_a_few_frames_at_any_rate() {
        // (60 fps, and 240 fps: four times the updates for the same time)
        for (step, updates) in [(1.0, 4), (0.25, 16)] {
            let s = Sprint::new();
            press(&s, true);
            assert!(s.step(StateKind::Move, false, false, step).0);
            let frames = (0..1000).take_while(|_| s.step(StateKind::Wait, false, false, step).0).count();
            assert_eq!(frames, updates, "{step}: ends past {WAIT_STOP_FRAMES} 60 Hz frames");
        }
    }

    #[test]
    fn a_press_while_standing_gives_time_to_start_moving() {
        let s = Sprint::new();
        press(&s, true);
        assert!(s.step(StateKind::Wait, false, false, 1.0).0);
        let frames = (0..1000).take_while(|_| s.step(StateKind::Wait, false, false, 1.0).0).count();
        assert_eq!(frames, 90, "{WAIT_START_FRAMES} 60 Hz frames after the press's own update");
        let s = Sprint::new();
        press(&s, true);
        s.step(StateKind::Wait, false, false, 1.0);
        let (_, said) = (0..200).map(|_| s.step(StateKind::Wait, false, false, 1.0)).find(|(on, _)| !on).unwrap();
        assert_eq!(said.map(|s| s.why), Some(Why::NeverMoved));
    }

    #[test]
    fn zl_ends_a_toggled_sprint() {
        let s = Sprint::new();
        press(&s, true);
        assert!(s.step(StateKind::Move, false, false, 1.0).0);
        s.input(InputRead { buttons: BIT_ZL, ..read(false, true) }, || false);
        let (on, said) = s.step(StateKind::Move, false, false, 1.0);
        assert!(!on);
        assert_eq!(said.map(|s| s.why), Some(Why::ZlHeld));
    }

    #[test]
    fn insert_open_holds_a_toggled_sprint_as_it_is() {
        let s = Sprint::new();
        press(&s, true);
        assert!(s.step(StateKind::Move, false, false, 1.0).0);
        let away = InputRead { blocked: Blocked(Blocked::AWAY), ..read(false, true) };
        s.input(away, || false);
        for _ in 0..200 {
            assert!(s.step(StateKind::Stop, false, false, 1.0).0, "held as it is, whatever Hero's state");
        }
        s.input(read(false, true), || false);
        assert!(s.step(StateKind::Wait, false, false, 1.0).0, "back: time to move again");
    }

    #[test]
    fn the_games_pause_holds_a_toggled_sprint_and_a_load_gives_time_again() {
        let s = Sprint::new();
        press(&s, true);
        assert!(s.step(StateKind::Move, false, false, 1.0).0);
        for _ in 0..50 {
            assert!(s.step(StateKind::Stop, false, true, 1.0).0, "the pause menu up");
        }
        assert!(s.step(StateKind::Wait, false, false, 1.0).0, "after the pause: resumed");
        assert!(s.step(StateKind::Wait, true, false, 1.0).0, "after a load too");
    }

    #[test]
    fn plus_gives_the_pause_time_to_open() {
        let s = Sprint::new();
        press(&s, true);
        assert!(s.step(StateKind::Move, false, false, 1.0).0);
        s.input(InputRead { blocked: Blocked(Blocked::PAUSE), ..read(false, true) }, || false);
        for _ in 0..25 {
            assert!(s.step(StateKind::Wait, false, false, 1.0).0, "standing while the pause opens counts as keeping");
        }
    }

    #[test]
    fn an_event_ends_a_toggled_sprint_and_says_so() {
        let s = Sprint::new();
        press(&s, true);
        s.set_state_id(Some(1));
        assert!(s.step(StateKind::Move, false, false, 1.0).0);
        let (_, said) = s.input(read(false, true), || true);
        let said = said.expect("told");
        assert_eq!((said.on, said.why, said.state), (false, Why::Event, Some(1)));
        assert_eq!(said.line(), "input: a toggled sprint ends: an event (a conversation, a cutscene) (Hero's state 1)");
        assert!(!s.active());
    }

    #[test]
    fn the_row_off_ends_it_at_the_next_update() {
        let s = Sprint::new();
        press(&s, true);
        assert!(s.step(StateKind::Move, false, false, 1.0).0);
        s.input(InputRead { reset: true, ..read(false, true) }, || false);
        let (on, said) = s.step(StateKind::Move, false, false, 1.0);
        assert!(!on);
        assert_eq!(said.map(|s| s.why), Some(Why::Reset));
    }

    #[test]
    fn the_row_off_or_the_toggle_changed_drops_the_sprint() {
        let s = Sprint::new();
        press(&s, true);
        assert!(s.step(StateKind::Move, false, false, 1.0).0);
        s.input(read(false, false), || false);
        assert!(!s.active(), "the toggle changed");
        let (buttons, _) = s.input(InputRead { buttons: 7, on: false, ..read(true, true) }, || false);
        assert_eq!(buttons, 7, "off: the buttons as they are");
        assert!(!s.enabled());
        assert!(s.hero_updated(), "off: not gameplay");
    }

    #[test]
    fn blocked_ends_a_held_sprint_but_not_a_toggled_one() {
        let s = Sprint::new();
        s.hero_updated();
        s.input(read(true, false), || false);
        assert!(s.step(StateKind::Move, false, false, 1.0).0);
        s.input(InputRead { blocked: Blocked(Blocked::BLOCKED), ..read(true, false) }, || false);
        assert!(!s.step(StateKind::Move, false, false, 1.0).0);
        let t = Sprint::new();
        press(&t, true);
        assert!(t.step(StateKind::Move, false, false, 1.0).0);
        t.input(InputRead { blocked: Blocked(Blocked::BLOCKED), ..read(false, true) }, || false);
        assert!(t.step(StateKind::Move, false, false, 1.0).0);
    }

    #[test]
    fn reset_forgets_everything() {
        let s = Sprint::new();
        press(&s, true);
        s.step(StateKind::Move, false, false, 1.0);
        s.reset();
        assert!(!s.active());
        assert!(!s.enabled());
        assert_eq!(s.state_id(), None);
        assert!(s.hero_updated(), "no read yet: not gameplay");
    }
}
