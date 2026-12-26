//! The reload of the map after a change to its files (asset reload, Preview; the C's `host/modapi/reload.c`): a
//! rebuild of the RomFS layers while the game runs (hot reload, `Loader`'s rebuild) that changes a file the game
//! opened since its map began loading (`content::layers::Layers::opened`) asks for it ([`MapReload::ask`]), which the
//! Mods tab offers as "Reload the map to see the change" ([`MapReload::offer`], [`MapReload::now`]); in dev mode it is
//! made at once. What the game loaded keeps its bytes until it loads them again, so the reload is the game's own load
//! of the same map: Hero is taken there through the game's map change (`game_core::travel`'s queue, as `world.travel` is),
//! and once the map has loaded again and he is in play, put back where he stood, facing as he faced.
//!
//! The map is entered again through the destination that has it (`world.destinations()`), at its start, then Hero is
//! moved: a map that is in no destination is not reloaded (said, and the change shows when the player next enters it).
//!
//! The map watch: once the layers can be rebuilt ([`MapReload::watch`], at the loader's start of hot reload), the
//! game's map loads are polled (`services::game` polls them for this too, and hands each load here): a load that begins
//! forgets the paths opened ([`MapReload::map_loading`]), and the reload's own load is known by its end.
//!
//! The game's side is [`Game`] ([`GameGame`]: `game_core::travel`, `game_core::player`, `game_core::state`, Hero's move as an actor
//! write), so the steps are tested without a game. The main thread runs [`MapReload::frame`] (the loader's frame);
//! the Mods tab's two calls are any thread's. Nothing asked: nothing read, one check a frame.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use game_sites::MainThread;

/// The map change not taken in this many frames (30 s at 60): cancelled.
pub const TAKE_FRAMES: u32 = 1800;
/// The map not loaded again in this many frames (60 s): given up.
pub const LOAD_FRAMES: u32 = 3600;
/// Hero not in play this many frames after the load (30 s): given up.
pub const PLAY_FRAMES: u32 = 1800;
/// Frames of play after the load before he is moved (the arrival's own placing first).
pub const SETTLE_FRAMES: u32 = 20;
/// Frames after a move before his place is read back.
pub const CHECK_FRAMES: u32 = 10;
/// Moves made at most (one his controller does not take is made again).
pub const MOVES: u32 = 3;
/// Metres: read back within this of his place, the move is done.
pub const NEAR_M: f32 = 1.0;

/// What came of the map change asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Travel {
    /// Not taken yet.
    Waiting,
    /// Sent, and the game's event manager took it.
    Taken,
    /// Sent, and the event manager did not take it.
    NotTaken,
    /// Refused, and why.
    Refused(String),
    /// Replaced by a later map change, or cancelled.
    Gone,
}

/// What the reload needs of the game.
pub trait Game {
    /// The map now, while the game is in play (`None` in a menu, a load, a scene, the title screen).
    fn in_play(&self) -> Option<String>;
    /// Hero's place, and his facing (degrees, 0 toward +z) when it is known, while he is there.
    fn player(&self) -> Option<([f32; 3], Option<f64>)>;
    /// The destination whose child's or adult's map is `map`.
    fn destination(&self, map: &str) -> Option<usize>;
    /// Whether this build can change the map and move Hero (its sites are placed).
    fn can(&self) -> bool;
    /// The map change to destination `index` asked: its ticket, `None` when it cannot be asked.
    fn travel(&self, index: usize) -> Option<i32>;
    /// What came of a map change asked.
    fn travel_state(&self, ticket: i32) -> Travel;
    /// A map change not taken yet dropped.
    fn cancel(&self, ticket: i32);
    /// Hero moved to `pos`, facing `facing` when given: whether the move was handed to the game.
    fn move_to(&self, main: &MainThread, pos: [f32; 3], facing: Option<f64>) -> bool;
}

/// What the Mods tab shows of the reload.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Offer {
    /// Paths changed that the map loaded, offering the reload; 0 none.
    pub paths: u32,
    /// A reload is under way.
    pub busy: bool,
    /// The last reload's failure, "" none.
    pub why: String,
}

/// What any thread reads and asks.
#[derive(Debug, Default)]
struct Shared {
    offered: u32,
    /// The player's Reload (or dev mode's): made at the next frame.
    go: bool,
    busy: bool,
    why: String,
    /// A change made while a reload runs: offered again once it is done.
    again: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Step {
    #[default]
    Idle,
    Travel,
    Load,
    Place,
}

/// The main thread's steps of a reload under way.
#[derive(Debug, Default)]
struct Machine {
    step: Step,
    ticket: i32,
    moves: u32,
    out: u32,
    frames: u32,
    map: String,
    pos: [f32; 3],
    facing: Option<f64>,
    /// The map watch saw this map's load end (`Some(false)`: another map's).
    loaded: Option<bool>,
}

/// The reload of the map: the game has one ([`RELOAD`]); tests make their own.
#[derive(Debug)]
pub struct MapReload {
    shared: Mutex<Shared>,
    machine: Mutex<Machine>,
    watching: AtomicBool,
    dev: AtomicBool,
}

/// The game's reload of the map.
pub static RELOAD: MapReload = MapReload::new();

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Default for MapReload {
    fn default() -> Self {
        MapReload::new()
    }
}

impl MapReload {
    /// Nothing asked, nothing watched.
    #[must_use]
    pub const fn new() -> MapReload {
        MapReload {
            shared: Mutex::new(Shared { offered: 0, go: false, busy: false, why: String::new(), again: false }),
            machine: Mutex::new(Machine {
                step: Step::Idle,
                ticket: 0,
                moves: 0,
                out: 0,
                frames: 0,
                map: String::new(),
                pos: [0.0; 3],
                facing: None,
                loaded: None,
            }),
            watching: AtomicBool::new(false),
            dev: AtomicBool::new(false),
        }
    }

    /// The map loads watched from now (the loader's start of hot reload); `dev`: dev mode, where a reload asked is
    /// made at once.
    pub fn watch(&self, dev: bool) {
        self.dev.store(dev, Ordering::Relaxed);
        self.watching.store(true, Ordering::Release);
    }

    /// Whether the map loads are watched for the reload.
    #[must_use]
    pub fn watching(&self) -> bool {
        self.watching.load(Ordering::Acquire)
    }

    /// A rebuild changed `paths` paths the map loaded (`rel` the first): the reload offered, or made at once in dev
    /// mode. Said in the log.
    pub fn ask(&self, paths: u32, rel: &str) {
        if paths == 0 {
            return;
        }
        let dev = self.dev.load(Ordering::Relaxed);
        {
            let mut s = lock(&self.shared);
            s.offered = s.offered.saturating_add(paths);
            s.why.clear();
            if dev {
                s.go = true;
            }
            if s.busy {
                s.again = true;
            }
        }
        host_sys::log::info(&format!(
            "mods: {paths} changed path{} loaded in this map ({rel}{}): {}",
            if paths == 1 { " is" } else { "s are" },
            if paths > 1 { " and more" } else { "" },
            if dev { "the map is reloaded (dev mode)" } else { "the Mods tab offers to reload the map" }
        ));
    }

    /// What the Mods tab shows: the paths offering the reload, a reload under way, the last one's failure. Any thread.
    #[must_use]
    pub fn offer(&self) -> Offer {
        let s = lock(&self.shared);
        Offer { paths: s.offered, busy: s.busy, why: s.why.clone() }
    }

    /// The Mods tab's Reload: made at the next frame. `false` when none is offered or one is under way. Any thread.
    pub fn now(&self) -> bool {
        let mut s = lock(&self.shared);
        let ok = s.offered > 0 && !s.busy;
        if ok {
            s.go = true;
            s.why.clear();
        }
        ok
    }

    /// A map load begins: the paths opened from now are the new map's (`layers`' notes forgotten).
    pub fn map_loading(&self, layers: &content::layers::Layers) {
        layers.opens_new_map();
    }

    /// A map load ended, on `map`.
    pub fn map_loaded(&self, map: &str) {
        let mut m = lock(&self.machine);
        if m.step == Step::Load {
            m.loaded = Some(m.map == map);
        }
    }

    /// The reload over: failed (`why`) or done. A change made meanwhile is offered again.
    fn finish(&self, m: &mut Machine, why: Option<&str>) {
        {
            let mut s = lock(&self.shared);
            s.busy = false;
            match why {
                Some(w) => w.clone_into(&mut s.why),
                None => s.offered = 0,
            }
            if s.again {
                s.again = false;
                if why.is_none() && self.dev.load(Ordering::Relaxed) {
                    s.go = true;
                }
                s.offered = s.offered.max(1);
            }
        }
        m.step = Step::Idle;
        match why {
            Some(w) => host_sys::log::warn(&format!("mods: the reload of the map {}: not made: {w}", m.map)),
            None => host_sys::log::info(&format!(
                "mods: the reload of the map {}: done, Hero put back at {:.2} {:.2} {:.2}",
                m.map, m.pos[0], m.pos[1], m.pos[2]
            )),
        }
    }

    fn start(&self, m: &mut Machine, game: &dyn Game) {
        // (out of play: it waits, still asked)
        let Some(map) = game.in_play() else { return };
        let Some((pos, facing)) = game.player() else { return };
        {
            let mut s = lock(&self.shared);
            s.go = false;
            s.busy = true;
        }
        *m = Machine { map, pos, facing, ..Machine::default() };
        if !game.can() {
            self.finish(m, Some("this game build has no map change or move of Hero for it"));
            return;
        }
        let Some(index) = game.destination(&m.map) else {
            self.finish(
                m,
                Some("this map is in no destination the reload can enter: the change shows when you next enter it"),
            );
            return;
        };
        let Some(ticket) = game.travel(index) else {
            self.finish(m, Some("the game's map change could not be asked"));
            return;
        };
        m.ticket = ticket;
        m.step = Step::Travel;
        host_sys::log::info(&format!(
            "mods: the reload of the map {}: asked (Hero at {:.2} {:.2} {:.2}{})",
            m.map,
            m.pos[0],
            m.pos[1],
            m.pos[2],
            if m.facing.is_some() { "" } else { ", his facing not known" }
        ));
    }

    /// The reload's step, once a frame on the main thread: one asked starts in play; one under way follows the map
    /// change, the load and Hero's move.
    pub fn frame(&self, main: &MainThread, game: &dyn Game) {
        let mut m = lock(&self.machine);
        if m.step == Step::Idle {
            if lock(&self.shared).go {
                self.start(&mut m, game);
            }
            return;
        }
        m.frames = m.frames.saturating_add(1);
        match m.step {
            Step::Idle => {}
            Step::Travel => match game.travel_state(m.ticket) {
                Travel::Waiting if m.frames < TAKE_FRAMES => {}
                Travel::Waiting => {
                    game.cancel(m.ticket);
                    self.finish(&mut m, Some("the map change was not taken: Hero was not in play for 30 s"));
                }
                Travel::Taken => {
                    m.step = Step::Load;
                    m.frames = 0;
                    m.loaded = None;
                }
                Travel::NotTaken => self.finish(&mut m, Some("the game's event manager did not take the map change")),
                Travel::Refused(why) => self.finish(&mut m, Some(&format!("the map change was refused: {why}"))),
                Travel::Gone => self.finish(
                    &mut m,
                    Some("the map change was replaced by a later one (a mod's travel, the Debug tab's or the control bridge's)"),
                ),
            },
            Step::Load => match m.loaded {
                Some(false) => self.finish(&mut m, Some("the game went to another map")),
                Some(true) => {
                    m.step = Step::Place;
                    m.frames = 0;
                }
                None if m.frames >= LOAD_FRAMES => self.finish(&mut m, Some("the map did not load again within 60 s")),
                None => {}
            },
            Step::Place => self.place(&mut m, main, game),
        }
    }

    /// In play for [`SETTLE_FRAMES`], then moved; read back [`CHECK_FRAMES`] after, and moved again while not there.
    fn place(&self, m: &mut Machine, main: &MainThread, game: &dyn Game) {
        let here = game.in_play().and_then(|_| game.player());
        let Some((pos, _)) = here else {
            m.out = m.out.saturating_add(1);
            if m.out >= PLAY_FRAMES {
                self.finish(m, Some("Hero was not in play after the load"));
            }
            // (the settling, or the wait for the read back, starts again in play)
            m.frames = 0;
            return;
        };
        let wait = if m.moves > 0 { CHECK_FRAMES } else { SETTLE_FRAMES };
        if m.frames < wait {
            return;
        }
        if m.moves > 0 {
            let d = (0..3).map(|i| (pos[i] - m.pos[i]).powi(2)).sum::<f32>().sqrt();
            if d <= NEAR_M {
                self.finish(m, None);
                return;
            }
        }
        if m.moves >= MOVES {
            self.finish(m, Some("Hero's controller did not take the move back to where he stood"));
            return;
        }
        if !game.move_to(main, m.pos, m.facing) {
            // (no controller of the game's now: tried each frame)
            m.out = m.out.saturating_add(1);
            if m.out >= PLAY_FRAMES {
                self.finish(m, Some("Hero cannot be moved now (his controller is not the game's)"));
            }
            return;
        }
        m.moves += 1;
        m.frames = 0;
    }
}

/// The game's side, over `game-core`: the state's mode and map, Hero, the destinations and the travel queue; Hero's move an
/// actor write of his position and facing (his controller's, as `player.setPosition`'s).
#[derive(Debug, Clone, Copy, Default)]
pub struct GameGame;

impl Game for GameGame {
    fn in_play(&self) -> Option<String> {
        let s = game_core::state::read()?;
        (s.mode == game_core::state::Mode::Play).then(|| s.map.unwrap_or_default())
    }

    fn player(&self) -> Option<([f32; 3], Option<f64>)> {
        let p = game_core::player::read();
        if !p.present {
            return None;
        }
        Some((p.pos?, p.facing))
    }

    fn destination(&self, map: &str) -> Option<usize> {
        game_core::travel::destination_of_map(map, None).map(|(i, _)| i)
    }

    fn can(&self) -> bool {
        game_core::actors::features().contains(game_core::actors::Features::WRITE_POS)
    }

    fn travel(&self, index: usize) -> Option<i32> {
        game_core::travel::ask_teleport(index).map(|t| t.0)
    }

    fn travel_state(&self, ticket: i32) -> Travel {
        use game_core::travel::{Outcome, TicketState};
        match game_core::travel::ticket_state(game_core::travel::Ticket(ticket)) {
            TicketState::Waiting => Travel::Waiting,
            TicketState::Done(Outcome::Sent { accepted: true, .. }) => Travel::Taken,
            TicketState::Done(Outcome::Sent { accepted: false, .. }) => Travel::NotTaken,
            TicketState::Done(Outcome::Refused(why)) => Travel::Refused(why.to_string()),
            TicketState::Done(Outcome::AlreadyThatAge) => Travel::Taken,
            TicketState::Gone => Travel::Gone,
        }
    }

    fn cancel(&self, ticket: i32) {
        game_core::travel::cancel(game_core::travel::Ticket(ticket));
    }

    fn move_to(&self, main: &MainThread, pos: [f32; 3], facing: Option<f64>) -> bool {
        let Some(hero) = game_core::player::actor() else { return false };
        if game_core::actors::controller(hero).is_none() || game_core::actors::writes_room(main) == 0 {
            return false;
        }
        let mut w = game_core::actors::ActorWrite::new(game_core::actors::WriteTarget::Address(hero));
        w.pos = Some(pos);
        w.rot = facing.map(rotation_of);
        game_core::actors::writes(main, &[w]) > 0
    }
}

/// Hero's facing (degrees, 0 toward +z, 90 toward +x) as a rotation about the up axis, by rows.
#[must_use]
pub fn rotation_of(facing: f64) -> [f32; 9] {
    let (s, c) = facing.to_radians().sin_cos();
    let (s, c) = (s as f32, c as f32);
    [c, 0.0, s, 0.0, 1.0, 0.0, -s, 0.0, c]
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    /// A made-up game: in play on a map, Hero at a place, the map change taken when asked, his moves taken as
    /// `takes` says.
    struct Fake {
        map: RefCell<Option<String>>,
        at: RefCell<Option<[f32; 3]>>,
        dest: Option<usize>,
        travel: RefCell<Travel>,
        moves: Cell<u32>,
        takes: bool,
    }

    impl Fake {
        fn new() -> Fake {
            Fake {
                map: RefCell::new(Some("Field".into())),
                at: RefCell::new(Some([1.0, 2.0, 3.0])),
                dest: Some(4),
                travel: RefCell::new(Travel::Waiting),
                moves: Cell::new(0),
                takes: true,
            }
        }
    }

    impl Game for Fake {
        fn in_play(&self) -> Option<String> {
            self.map.borrow().clone()
        }
        fn player(&self) -> Option<([f32; 3], Option<f64>)> {
            self.at.borrow().map(|p| (p, Some(90.0)))
        }
        fn destination(&self, _map: &str) -> Option<usize> {
            self.dest
        }
        fn can(&self) -> bool {
            true
        }
        fn travel(&self, _index: usize) -> Option<i32> {
            Some(7)
        }
        fn travel_state(&self, _ticket: i32) -> Travel {
            self.travel.borrow().clone()
        }
        fn cancel(&self, _ticket: i32) {}
        fn move_to(&self, _main: &MainThread, pos: [f32; 3], _facing: Option<f64>) -> bool {
            self.moves.set(self.moves.get() + 1);
            if self.takes {
                *self.at.borrow_mut() = Some(pos);
            }
            true
        }
    }

    fn frames(r: &MapReload, main: &MainThread, g: &Fake, n: u32) {
        for _ in 0..n {
            r.frame(main, g);
        }
    }

    #[test]
    fn a_reload_offered_takes_hero_back_into_the_map_and_where_he_stood() {
        let main = MainThread::for_tests();
        let r = MapReload::new();
        let g = Fake::new();
        r.watch(false);
        assert!(!r.now(), "nothing offered");
        r.ask(2, "Model/X.bfres.zs");
        assert_eq!(r.offer(), Offer { paths: 2, busy: false, why: String::new() });
        frames(&r, &main, &g, 3);
        assert!(!r.offer().busy, "offered, not made: the player's Reload makes it");
        assert!(r.now());
        r.frame(&main, &g);
        assert!(r.offer().busy);
        // (the map change taken, then the map loaded again; he arrives at the map's start)
        *g.travel.borrow_mut() = Travel::Taken;
        frames(&r, &main, &g, 2);
        r.map_loaded("Field");
        *g.at.borrow_mut() = Some([50.0, 0.0, 50.0]);
        frames(&r, &main, &g, 1 + SETTLE_FRAMES);
        assert_eq!(g.moves.get(), 1, "moved once he settled");
        frames(&r, &main, &g, CHECK_FRAMES + 1);
        assert_eq!(r.offer(), Offer::default(), "done: nothing offered any more");
        assert_eq!(g.at.borrow().unwrap(), [1.0, 2.0, 3.0]);
    }

    #[test]
    fn dev_mode_reloads_at_once_and_a_map_in_no_destination_is_said() {
        let main = MainThread::for_tests();
        let r = MapReload::new();
        let mut g = Fake::new();
        g.dest = None;
        r.watch(true);
        r.ask(1, "a");
        r.frame(&main, &g);
        let o = r.offer();
        assert!(!o.busy);
        assert!(o.why.starts_with("this map is in no destination"), "{}", o.why);
        assert_eq!(o.paths, 1, "still offered");
    }

    #[test]
    fn another_map_or_a_controller_that_does_not_take_the_move_fails_the_reload() {
        let main = MainThread::for_tests();
        let r = MapReload::new();
        let mut g = Fake::new();
        g.takes = false;
        r.watch(true);
        r.ask(1, "a");
        *g.travel.borrow_mut() = Travel::Taken;
        frames(&r, &main, &g, 3);
        r.map_loaded("Elsewhere");
        frames(&r, &main, &g, 1);
        assert_eq!(r.offer().why, "the game went to another map");
        // (again, and his moves are not taken)
        assert!(r.now());
        frames(&r, &main, &g, 3);
        r.map_loaded("Field");
        *g.at.borrow_mut() = Some([50.0, 0.0, 50.0]);
        frames(&r, &main, &g, 1 + SETTLE_FRAMES + (CHECK_FRAMES + 1) * MOVES + 2);
        assert_eq!(r.offer().why, "Hero's controller did not take the move back to where he stood");
        assert_eq!(g.moves.get(), MOVES);
    }

    #[test]
    fn facing_is_a_turn_about_the_up_axis() {
        let r = rotation_of(90.0);
        // (forward, +z, turned to +x)
        assert!((r[2] - 1.0).abs() < 1e-6 && r[8].abs() < 1e-6 && (r[4] - 1.0).abs() < 1e-6);
    }
}
