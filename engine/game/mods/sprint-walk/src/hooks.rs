//! Sprint: Hero sprints while his input flags hold the dash input (the hook sites `sprint.hero` and
//! `sprint.stance`).
//!
//! The dash input is the flag the game sets itself for the run that follows a roll. Two places load Hero's input
//! flags, and right after each load the sites OR the bit in while the sprint is on, so the game's own sprint runs: its
//! speed, animation, camera and every rule that ends it. A is never touched.
//!
//! What is here is what the sprint's rules read of the game: whether a Hero is the one the player controls, whether
//! an event runs, Hero's state and what it does to a sprint, whether he stands still (at any frame rate), and the
//! dash bit at each site. The rules themselves (a press, the toggle, the waits) are the Sprint mod's.

use std::sync::OnceLock;

use game_sites::ValueId;
use guest::GuestCtx;

use crate::layout;
use game_core::mem;

/// Whether `hero` is the Hero the player controls. Hero's class has one more instance the player does not control:
/// the game's actor manager names the controlled one, whose actor must be Hero's own.
#[must_use]
pub fn is_controlled_hero(hero: u64) -> bool {
    if hero == 0 || mem::read::<u64>(hero, 0) != Some(layout::CONNECTION_CLASS) {
        return false;
    }
    let Some(holder) = mem::read_ptr(layout::ACTOR_MGR_HOLDER, 0) else { return false };
    let Some(mgr) = mem::read_ptr(holder, 0) else { return false };
    if mem::read::<u64>(mgr, 0) != Some(layout::ACTOR_MGR_CLASS) {
        return false;
    }
    let Some(ctl) = layout::MGR_CONTROLLED.read_ptr(mgr) else { return false };
    if mem::read::<u64>(ctl, 0) != Some(layout::CONTROLLED_CLASS) {
        return false;
    }
    let Some(actor) = layout::CONTROLLED_ACTOR.read_ptr(ctl) else { return false };
    layout::HERO_ACTOR.read_ptr(hero) == Some(actor)
}

/// Hero's state id now: `None` when his state machine is not there. A state that wraps another (0x11a) gives its
/// inner one's; a field that cannot be read is 0.
#[must_use]
pub fn state_id(hero: u64) -> Option<i32> {
    let actor = layout::HERO_ACTOR.read_ptr(hero)?;
    let components = layout::ACTOR_COMPONENTS.read_ptr(actor)?;
    let movement = layout::COMPONENTS_MOVEMENT.read_ptr(components)?;
    let state = layout::MOVEMENT_STATE.read_ptr(movement)?;
    let id = layout::STATE_ID.read(state).unwrap_or(0);
    Some(if id == layout::STATE_WRAPS { layout::STATE_INNER_ID.read(state).unwrap_or(0) } else { id })
}

/// What Hero's state does to a sprint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateKind {
    /// Moving: keeps it, and counts as having moved.
    Move,
    /// Keeps it.
    Keep,
    /// Ends it after a few frames standing.
    Wait,
    /// Ends it at once (any state not listed).
    Stop,
}

/// Walk (also running; standing still in it is [`StateKind::Wait`]).
pub const STATE_WALK: i32 = 1;

/// The states that keep a sprint, by the game's state table's ids (their names beside them).
pub const STATES: [(i32, StateKind); 13] = [
    (STATE_WALK, StateKind::Move), // Walk
    (13, StateKind::Move),         // Jump
    (32, StateKind::Move),         // Land
    (33, StateKind::Move),         // Fall
    (68, StateKind::Move),         // Clamber
    (253, StateKind::Keep),        // StepOn
    (35, StateKind::Keep),         // Slide
    (36, StateKind::Keep),         // SlideLand
    (99, StateKind::Keep),         // Rolling: a roll keeps a toggled sprint, which goes on when it ends
    (21, StateKind::Keep),         // TurnAround: a turn keeps it (a U-turn stands him still a few frames in Walk)
    (22, StateKind::Keep),         // Turn
    (188, StateKind::Keep),        // QuickTurn
    (40, StateKind::Wait),         // Wait
];

impl StateKind {
    /// What the state `id` does (`None`: no state, which stops it); Walk while standing still (`still`) is Wait.
    #[must_use]
    pub fn of(id: Option<i32>, still: bool) -> Self {
        let Some(id) = id else { return StateKind::Stop };
        STATES
            .iter()
            .find(|(s, _)| *s == id)
            .map_or(StateKind::Stop, |&(s, kind)| if s == STATE_WALK && still { StateKind::Wait } else { kind })
    }
}

/// Hero's place across the ground (x, z), from the actor at Hero +0x18: `None` when it cannot be read.
#[must_use]
pub fn ground_position(hero: u64) -> Option<(f32, f32)> {
    let actor = layout::HERO_ACTOR.read_ptr(hero)?;
    // (the whole x, y, z in the window)
    mem::at(actor, layout::ACTOR_POS, 12)?;
    Some((mem::read::<f32>(actor, layout::ACTOR_POS)?, mem::read::<f32>(actor, layout::ACTOR_POS + 8)?))
}

/// How many 60 Hz frames one update of Hero is worth: the frame's time above a cap of 60 (the host's `frame.seconds`
/// value, 0 at or below 60 fps), else 1. Above 60 fps Hero updates once a rendered frame, each step worth the frame's
/// time, so a count of updates would end a sprint on any short stop at 240 fps.
#[must_use]
pub fn frame_step_frames() -> f64 {
    static ID: OnceLock<Option<ValueId>> = OnceLock::new();
    let Some(id) = *ID.get_or_init(|| ValueId::by_name("frame.seconds")) else { return 1.0 };
    // (a 32-bit value: its low bytes are the float's)
    let bits = u32::try_from(game_sites::rules::value(id) & u64::from(u32::MAX)).unwrap_or(0);
    step_frames_of(bits)
}

/// [`frame_step_frames`] of the value's bits.
#[must_use]
pub fn step_frames_of(bits: u32) -> f64 {
    if bits == 0 {
        return 1.0;
    }
    let secs = f32::from_bits(bits);
    if secs > 0.0 { f64::from(secs) * 60.0 } else { 1.0 }
}

/// Hero in Walk below this speed across the ground (metres a second) ...
pub const STILL_SPEED: f64 = 0.5;
/// ... for this many 60 Hz frames stands still (held against a wall, or with a stick resting a little off its centre,
/// Walk never becomes Wait). A run is 4.5 (child) to 5.3, a walk at the Walk key's 45% about 2. A U-turn stands Hero
/// still in Walk for about 6 frames before he runs back: a turn keeps the sprint.
pub const STILL_WALK_FRAMES: f64 = 16.0;

/// Whether Hero stands still, from his place at each update (`stood_still`). Its user keeps it with the sprint's other
/// state (Hero's update runs on one game thread at a time).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Stillness {
    last: Option<(f32, f32)>,
    still_for: f64,
}

impl Stillness {
    /// No place seen yet.
    #[must_use]
    pub const fn new() -> Self {
        Self { last: None, still_for: 0.0 }
    }

    /// One update of Hero at `pos` (`None`: not read), worth `step` 60 Hz frames: whether he has stood still for
    /// [`STILL_WALK_FRAMES`]. `after`: there is no last place to compare with (the first update after a pause or a
    /// load).
    pub fn step(&mut self, pos: Option<(f32, f32)>, after: bool, step: f64) -> bool {
        let Some((x, z)) = pos else {
            self.last = None;
            self.still_for = 0.0;
            return false;
        };
        let reach = STILL_SPEED * step / 60.0;
        self.still_for = match self.last {
            Some((lx, lz)) if !after => {
                let (dx, dz) = (f64::from(x) - f64::from(lx), f64::from(z) - f64::from(lz));
                if dx * dx + dz * dz < reach * reach { self.still_for + step } else { 0.0 }
            }
            _ => 0.0,
        };
        self.last = Some((x, z));
        self.still_for > STILL_WALK_FRAMES
    }
}

/// What Hero's state does to a sprint this update (`state_kind`): his state, Walk without moving read as standing.
/// `after`: the first update after a pause or a load. Also the state's id, for the log (`None`: none read).
pub fn state_kind(hero: u64, after: bool, still: &mut Stillness) -> (StateKind, Option<i32>) {
    let standing = still.step(ground_position(hero), after, frame_step_frames());
    let id = state_id(hero);
    (StateKind::of(id, standing), id)
}

/// At `sprint.hero` (`hos_sprint_hero`): Hero (x19) when he is the one the player controls, else `None` (the site
/// does nothing).
#[must_use]
pub fn hero_at_site(g: &GuestCtx<'_>) -> Option<u64> {
    let hero = g.x(layout::HERO_REG);
    is_controlled_hero(hero).then_some(hero)
}

/// At `sprint.hero`: the dash input ORed into Hero's input flags (x10).
pub fn dash_hero(g: &mut GuestCtx<'_>) {
    let flags = g.x(layout::HERO_FLAGS_REG);
    g.set_x(layout::HERO_FLAGS_REG, flags | layout::DASH_INPUT);
}

/// At `sprint.stance` (`hos_sprint_stance`): the dash input ORed into the flags' low byte (x8) while the sprint is on
/// and x19 is the Hero the player controls.
pub fn dash_stance(g: &mut GuestCtx<'_>, sprinting: bool) {
    if sprinting && hero_at_site(g).is_some() {
        let flags = g.x(layout::STANCE_FLAGS_REG);
        g.set_x(layout::STANCE_FLAGS_REG, flags | layout::DASH_INPUT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_sys::fake;

    #[test]
    fn a_state_not_listed_stops_the_sprint() {
        assert_eq!(StateKind::of(Some(STATE_WALK), false), StateKind::Move);
        assert_eq!(StateKind::of(Some(STATE_WALK), true), StateKind::Wait, "standing in Walk");
        assert_eq!(StateKind::of(Some(99), true), StateKind::Keep);
        assert_eq!(StateKind::of(Some(7), false), StateKind::Stop);
        assert_eq!(StateKind::of(None, false), StateKind::Stop);
    }

    #[test]
    fn standing_still_is_counted_in_60_hz_frames() {
        let mut s = Stillness::new();
        assert!(!s.step(Some((0.0, 0.0)), false, 1.0));
        for _ in 0..16 {
            assert!(!s.step(Some((0.0, 0.0)), false, 1.0));
        }
        assert!(s.step(Some((0.0, 0.0)), false, 1.0), "17 frames still");
        assert!(!s.step(Some((1.0, 0.0)), false, 1.0), "he moved");
        let mut fast = Stillness::new();
        fast.step(Some((0.0, 0.0)), false, 0.25);
        let n = (0..100).take_while(|_| !fast.step(Some((0.0, 0.0)), false, 0.25)).count();
        assert_eq!(n, 64, "at 240 fps four times the updates");
        assert!(!fast.step(Some((0.0, 0.0)), true, 0.25), "after a load: no last place");
    }

    #[test]
    fn the_frame_step_is_the_frames_time() {
        assert_eq!(step_frames_of(0), 1.0);
        assert!((step_frames_of((1.0f32 / 120.0).to_bits()) - 0.5).abs() < 1e-6);
        assert_eq!(step_frames_of((-1.0f32).to_bits()), 1.0);
    }

    #[test]
    fn the_controlled_hero_is_the_managers() {
        fake::reset();
        let heap = 0x9000_0000u64;
        fake::map(heap, 0x1000);
        fake::map(layout::ACTOR_MGR_HOLDER, 8);
        let (hero, actor, mgr, ctl) = (heap, heap + 0x100, heap + 0x200, heap + 0x800);
        fake::write_u64(hero, layout::CONNECTION_CLASS);
        fake::write_u64(hero + layout::HERO_ACTOR.offset(), actor);
        fake::write_u64(layout::ACTOR_MGR_HOLDER, heap + 0x900);
        fake::write_u64(heap + 0x900, mgr);
        fake::write_u64(mgr, layout::ACTOR_MGR_CLASS);
        fake::write_u64(mgr + layout::MGR_CONTROLLED.offset(), ctl);
        fake::write_u64(ctl, layout::CONTROLLED_CLASS);
        assert!(!is_controlled_hero(hero));
        fake::write_u64(ctl + layout::CONTROLLED_ACTOR.offset(), actor);
        assert!(is_controlled_hero(hero));
        let mut raw = guest::Ctx::zeroed();
        raw.x[19] = hero;
        raw.x[8] = 1;
        let mut g = GuestCtx::new(&mut raw);
        dash_stance(&mut g, true);
        assert_eq!(g.x(8), 0x11);
    }
}
