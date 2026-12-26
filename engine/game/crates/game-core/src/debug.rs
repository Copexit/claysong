//! The Debug tab's game access: the actions taken at Hero's update (teleports, the age switch, the Inventory page's
//! edits, the pouch edits, the hour, Mark and Return), the flight, the free camera and Movement speed; and Hero's
//! update itself, where they all run.
//!
//! The Debug tab's page, the window and the input devices stay the host's: the menu sets the knobs below, and the
//! host's input reaches here through `host_sys::input`.
//!
//! **Threads.** Hero can be updated by a different game worker on successive frames. His update's tools take one
//! lock, tried, not waited for, so two workers never run them at once (a worker that finds it taken skips this
//! update's tools). The flight's hold on his pose and rotation lives in the updating thread's own storage: the two
//! sites that read it (player.pose and player.flightRotation) run inside the same update, on the same thread.

use std::cell::Cell;
use std::f32::consts::TAU;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};

use game_sites::SiteCx;
use guest::GuestCtx;
use host_sys::log;

use crate::call::debug as calls;
use crate::flags::GameData;
use crate::layout::debug as layout;
use crate::layout::travel::SEQ_IS_CHILDHOOD;
use crate::locations::Location;
use crate::mem;
use crate::travel::{self, Ask, Outcome, Refusal, Ticket, Traveller};

// ---- the knobs longshot-game sets from the Debug tab (the C's HOS_OPT_CHEAT_*) ----

/// Flight (`HOS_OPT_CHEAT_FLIGHT`). Off by default.
static FLIGHT: AtomicBool = AtomicBool::new(false);
/// The free camera (`HOS_OPT_CHEAT_CAMERA`). Off by default.
static FREE_CAMERA: AtomicBool = AtomicBool::new(false);
/// Movement speed in percent (`HOS_OPT_CHEAT_SPEED`), 100 to 400. 100 (as shipped) by default.
static SPEED_PERCENT: AtomicI32 = AtomicI32::new(100);
/// Heart protection (`HOS_OPT_CHEAT_HEARTS`, or the test runs' switch when the menu has none). Off by default.
static HEART_PROTECTION: AtomicBool = AtomicBool::new(false);
/// The Debug tab's action waiting for Hero's next update (`HOS_OPT_CHEAT_ACTION`'s take), 0 none.
static MENU_ACTION: AtomicI32 = AtomicI32::new(0);
/// The live input file's `!cheat <action>` waiting (test runs: `game_live_cheat`), 0 none.
static LIVE_ACTION: AtomicI32 = AtomicI32::new(0);

/// The Debug tools are on: the Cheats mod's row (a run's LONGSHOT_SET too), the mod itself on. Off by default.
static TOOLS_ON: AtomicBool = AtomicBool::new(false);

/// Sets the flight (default off). While an event plays Hero is let go whatever this says.
pub fn set_flight(on: bool) {
    FLIGHT.store(on, Ordering::Relaxed);
}

/// Whether the flight is on: an input movie's, while one plays and holds it, else the row's.
#[must_use]
pub fn flight() -> bool {
    movie::get(movie::Knob::Flight).map_or_else(|| FLIGHT.load(Ordering::Relaxed), |v| v > 0)
}

/// Sets the free camera (default off).
pub fn set_free_camera(on: bool) {
    FREE_CAMERA.store(on, Ordering::Relaxed);
}

/// Whether the free camera is on: an input movie's, while one plays and holds it, else the row's.
#[must_use]
pub fn free_camera() -> bool {
    movie::get(movie::Knob::Camera).map_or_else(|| FREE_CAMERA.load(Ordering::Relaxed), |v| v != 0)
}

/// Sets Movement speed in percent (default 100). A value outside 100 to 400 is read as 100.
pub fn set_speed_percent(percent: i32) {
    SPEED_PERCENT.store(percent, Ordering::Relaxed);
}

/// Movement speed in percent as Hero's update takes it (100 to 400; anything else 100): an input movie's, while one
/// plays and holds it, else the row's.
#[must_use]
pub fn speed_percent() -> i32 {
    let percent = movie::get(movie::Knob::Speed).unwrap_or_else(|| SPEED_PERCENT.load(Ordering::Relaxed));
    if (100..=400).contains(&percent) { percent } else { 100 }
}

/// Sets heart protection (default off): Hero takes no damage (read by the damage's site, `hos_game_hearts_enabled`).
pub fn set_heart_protection(on: bool) {
    HEART_PROTECTION.store(on, Ordering::Relaxed);
}

/// Whether heart protection is on (`hos_game_hearts_enabled`): an input movie's, while one plays and holds it, else
/// the row's.
#[must_use]
pub fn hearts_protected() -> bool {
    // (HOS_INVINCIBLE=1: a test run's switch, e.g. the 21-zone tours; on over the row, and not a setting, so the run's
    //  settings and the shader cache key stay the player's)
    static TEST_SWITCH: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *TEST_SWITCH.get_or_init(|| host_sys::paths::switch("HOS_INVINCIBLE").is_some_and(|v| v == "1")) {
        return true;
    }
    match movie::get(movie::Knob::Hearts) {
        Some(v) if v >= 0 => v != 0,
        _ => HEART_PROTECTION.load(Ordering::Relaxed), // (-1: the recording left it untouched)
    }
}

/// Sets whether the Debug tools are on (the Cheats mod, as its rows say; off when it stops).
pub fn set_tools_on(on: bool) {
    TOOLS_ON.store(on, Ordering::Relaxed);
}

/// Whether the Debug tools are on, which the rows under them (Damage taken's too) need.
#[must_use]
pub fn tools_on() -> bool {
    TOOLS_ON.load(Ordering::Relaxed)
}

/// An input movie's Debug knobs: a recording holds the values the knobs had (the old renderer's answers to the
/// `HOS_OPT_*` numbers 32, 33, 35 and 36: heart protection, flight, the free camera and Hero's speed in percent; Damage
/// taken's 55 went with its native mod, and a movie's recording of it is no knob), and its replay gives them to the game over the rows, for the rest of the run, without
/// touching the player's settings or asking whether the replaying run has the Debug tools on (host/input_movie.c;
/// `longshot-game`'s `game_movie_setting` decodes the numbers).
pub mod movie {
    use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};

    /// A knob a movie may hold.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Knob {
        /// Heart protection: non-zero on; -1 the run's own (untouched when it was recorded).
        Hearts,
        /// Flight: above 0 on.
        Flight,
        /// The free camera: non-zero on.
        Camera,
        /// Hero's speed in percent.
        Speed,
    }

    const KNOBS: usize = 4;
    static HELD: AtomicU32 = AtomicU32::new(0);
    static VALUES: [AtomicI32; KNOBS] = [const { AtomicI32::new(0) }; KNOBS];

    /// The movie's value of `knob`, `None` when it holds none.
    #[must_use]
    pub fn get(knob: Knob) -> Option<i32> {
        let k = knob as usize;
        (HELD.load(Ordering::Acquire) >> k & 1 != 0).then(|| VALUES[k].load(Ordering::Relaxed))
    }

    /// The movie holds `knob` at `value`; `None`: it no longer does (the row's again).
    pub fn set(knob: Knob, value: Option<i32>) {
        let k = knob as usize;
        match value {
            Some(v) => {
                VALUES[k].store(v, Ordering::Relaxed);
                HELD.fetch_or(1 << k, Ordering::Release);
            }
            None => {
                HELD.fetch_and(!(1 << k), Ordering::Release);
            }
        }
    }

    /// Every knob the row's again.
    pub fn clear() {
        HELD.store(0, Ordering::Release);
    }
}

/// The Debug tab's action, taken at Hero's next update (an [`Action`]'s [`Action::code`]); one waiting is replaced.
pub fn give_action(code: i32) {
    MENU_ACTION.store(code, Ordering::Relaxed);
}

/// The live input file's action (test runs), taken at Hero's next update after the Debug tab's.
pub fn give_live_action(code: i32) {
    LIVE_ACTION.store(code, Ordering::Relaxed);
}

/// Whether the flight's double-jump shortcut may work: Hero is in play (`hos_game_flight_shortcut_ready`).
#[must_use]
pub fn flight_shortcut_ready() -> bool {
    crate::session::player_seen()
}

// ---- the actions ----

/// The age switch's action code (the Debug tab's Age row).
pub const AGE_ACTION: i32 = 999;
/// The first teleport's action code: destination `i` is this plus `i`.
pub const TELEPORT_ACTION: i32 = 1000;
/// The Inventory page's first action code: item `i`'s operation `op` is this plus `i * 256 + op`.
pub const INVENTORY_ACTION: i32 = 3000;
/// The pouch edits' first action code: pouch content `i` changed by `d` (-10 to 10) is this plus `i * 32 + d + 10`.
pub const POUCH_ACTION: i32 = 200;
/// The hour's first action code: hour `h` is this plus `h`.
pub const HOUR_ACTION: i32 = 100;
/// The Inventory page's operation that unlocks (adds one) or relocks (removes all).
pub const INVENTORY_TOGGLE: u32 = 200;

/// One of the Debug tab's actions, as the menu, the live input file, the control bridge and the input movie name it
/// (an action code, recorded by the input movie as it is).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Mark Hero's position.
    Mark,
    /// Return Hero to the mark.
    Return,
    /// Set the world clock to the hour (0 to 23).
    SetHour(u32),
    /// A pouch edit, by its code (200 to 998; checked when made).
    PouchEdit(i32),
    /// The age switch.
    AgeSwitch,
    /// A teleport to the destination of that number.
    Teleport(usize),
    /// An Inventory page edit: the item's place in [`travel::INVENTORY_ITEMS`], and the operation (0 to 127 adds
    /// `op - 64`; [`INVENTORY_TOGGLE`] unlocks or relocks).
    Inventory {
        /// The item.
        item: usize,
        /// The operation.
        op: u32,
    },
}

impl Action {
    /// The action of a code, `None` for 0 and codes that name none (the C's order of tests).
    #[must_use]
    pub fn from_code(code: i32) -> Option<Self> {
        let items = travel::INVENTORY_ITEMS.len() as i32;
        if (INVENTORY_ACTION..INVENTORY_ACTION + 256 * items).contains(&code) {
            let k = (code - INVENTORY_ACTION) as u32;
            Some(Action::Inventory { item: (k / 256) as usize, op: k % 256 })
        } else if code == AGE_ACTION {
            Some(Action::AgeSwitch)
        } else if code >= TELEPORT_ACTION {
            Some(Action::Teleport((code - TELEPORT_ACTION) as usize))
        } else if code >= POUCH_ACTION {
            Some(Action::PouchEdit(code))
        } else if (HOUR_ACTION..HOUR_ACTION + 24).contains(&code) {
            Some(Action::SetHour((code - HOUR_ACTION) as u32))
        } else if code == 2 {
            Some(Action::Mark)
        } else if code == 3 {
            Some(Action::Return)
        } else {
            None
        }
    }

    /// Its code.
    #[must_use]
    pub fn code(self) -> i32 {
        match self {
            Action::Mark => 2,
            Action::Return => 3,
            Action::SetHour(h) => HOUR_ACTION + h as i32,
            Action::PouchEdit(code) => code,
            Action::AgeSwitch => AGE_ACTION,
            Action::Teleport(i) => TELEPORT_ACTION + i as i32,
            Action::Inventory { item, op } => INVENTORY_ACTION + item as i32 * 256 + op as i32,
        }
    }
}

// ---- Hero's update ----

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The flight's and Mark's state, kept between Hero's updates.
#[derive(Debug)]
struct Flight {
    flying_actor: u64,
    marked_actor: u64,
    marked_controller: u64,
    last_tick: i64,
    last_player_tick: i64,
    /// Where the flight holds Hero.
    target: [f32; 3],
    velocity: [f32; 3],
    mark: [f32; 3],
    yaw: f32,
}

/// What Hero's update's tools keep: travel's, the flight's, and the last Movement speed logged.
#[derive(Debug)]
struct Tools {
    travel: Traveller,
    flight: Flight,
    speed_logged: i32,
}

impl Tools {
    const fn new() -> Self {
        Self {
            travel: Traveller::new(),
            flight: Flight {
                flying_actor: 0,
                marked_actor: 0,
                marked_controller: 0,
                last_tick: 0,
                last_player_tick: 0,
                target: [0.0; 3],
                velocity: [0.0; 3],
                mark: [0.0; 3],
                yaw: 0.0,
            },
            speed_logged: 100,
        }
    }
}

static TOOLS: Mutex<Tools> = Mutex::new(Tools::new());
/// Whether HOS_INPUT_SYNC's "not put back" was said (once a run).
static SYNC_SAID: AtomicBool = AtomicBool::new(false);

/// What the flight hands to the two sites inside the same update of Hero's (this thread's): the controller whose
/// rotation it sets while it moves him, the actor whose pose it turns once, and his yaw.
#[derive(Debug, Clone, Copy)]
struct FlightHold {
    controller: u64,
    pose_actor: u64,
    yaw: f32,
}

thread_local! {
    static HOLD: Cell<FlightHold> = const { Cell::new(FlightHold { controller: 0, pose_actor: 0, yaw: 0.0 }) };
}

fn hold() -> FlightHold {
    HOLD.with(Cell::get)
}

fn set_hold(f: impl FnOnce(&mut FlightHold)) {
    HOLD.with(|h| {
        let mut v = h.get();
        f(&mut v);
        h.set(v);
    });
}

/// Hero's update (player.update, `hos_game_lift_player`): `actor` is the one the movement update runs for. Only Hero's
/// (GameActor's vtable, his movement pointing back at him, his player record) goes on: the services are told he was
/// seen, the opening skip lets go when no event plays, the high-fps fix and the actor spawner have their turn, then
/// the Debug tab's tools, the control bridge's state tap and the input movie.
pub fn player_update(g: &mut GuestCtx<'_>, actor: u64) {
    set_hold(|h| h.pose_actor = 0);
    let vtable = Location::actors_vtable.addr();
    if vtable == 0 || mem::read::<u64>(actor, 0) != Some(vtable) {
        return;
    }
    let components = layout::ACTOR_COMPONENTS.read(actor).unwrap_or(0);
    let movement = if components != 0 { layout::COMPONENTS_MOVEMENT.read(components).unwrap_or(0) } else { 0 };
    if movement < layout::HEAP_BASE + layout::MOVEMENT_IN_PLAYER
        || layout::MOVEMENT_ACTOR.read(movement) != Some(actor)
        || !crate::session::is_player(movement - layout::MOVEMENT_IN_PLAYER)
    {
        return;
    }
    crate::player::seen(actor);
    crate::session::note_player_seen();
    if !travel::event_playing() {
        // the opening has let Hero go: later events keep their own skip (a mod's too)
        let _ = crate::skips::site(g, crate::skips::SiteMode::Released);
    }
    crate::fixes::high_fps::note_hero(components);
    crate::spawn::hero_update(g);

    let mut tools = match TOOLS.try_lock() {
        Ok(t) => t,
        Err(TryLockError::Poisoned(p)) => p.into_inner(),
        Err(TryLockError::WouldBlock) => return,
    };
    tools.update(g, actor, components);
    crate::state_tap::tap(actor);
    // an input recording's marks and anchors, and a replay held to them: Hero's position after each update; nothing
    // read with nothing recorded or played
    if host_sys::movie::active() {
        let pos = read_vec3_f32(actor, layout::ACTOR_POS).unwrap_or([0.0; 3]);
        if let Some(to) = host_sys::movie::hero(pos)
            && !put_hero(g, components, to)
            && !SYNC_SAID.swap(true, Ordering::Relaxed)
        {
            log::info("input: HOS_INPUT_SYNC: Hero's character controller was not found: he is not put back");
        }
    }
}

impl Tools {
    /// The Debug tab's tools at Hero's update (`game_update_player_cheats`).
    fn update(&mut self, g: &mut GuestCtx<'_>, actor: u64, components: u64) {
        self.travel.perf_pose(actor);
        crate::travel::Traveller::turf_actor(actor);
        // An event that takes Hero (a map change he flew into, the age switch's, a cutscene) waits for him to stand,
        // and the flight holds him in the air: the screen the event had faded stayed black until the flight was
        // switched off. While an event plays he is let go and lands; the flight takes him again, from where he then
        // stands, when it has ended.
        let flying = flight() && !travel::event_playing();
        let f = &mut self.flight;
        if !flying {
            f.flying_actor = 0;
        }
        let now = host_sys::time::now_ns();
        if f.marked_actor != actor || now - f.last_player_tick > 2_000_000_000 {
            f.marked_controller = 0;
        }
        f.last_player_tick = now;

        let mut code = MENU_ACTION.swap(0, Ordering::Relaxed);
        if code == 0 {
            code = LIVE_ACTION.swap(0, Ordering::Relaxed);
        }
        // (the control bridge's, the API's or the input movie's teleport or age switch: what came of it is kept for
        // its asker)
        let mut bridge: Option<Ticket> = None;
        let mut bridge_adult: Option<bool> = None;
        if code == 0
            && let Some((ticket, ask)) = travel::take()
        {
            bridge = Some(ticket);
            match ask {
                Ask::Age { adult } => {
                    code = AGE_ACTION;
                    bridge_adult = Some(adult);
                }
                Ask::Teleport(i) => code = Action::Teleport(i).code(),
            }
        }
        // (issue 1113) an input recording's playback gives the recording's actions at their frame and takes none of
        // the player's (the menu's, the live file's, the bridge's, which is told so)
        let live = code;
        let (given, dropped) = host_sys::movie::action(live);
        code = given;
        if dropped && let Some(t) = bridge.take() {
            travel::finish(t, Outcome::Refused(Refusal::RecordingPlays));
        }
        if code != live {
            bridge_adult = None; // (the recording's age switch: a switch, as it was taken)
        }
        // (what the game took, for an input recording: not an age switch to the age Hero has)
        let mut taken = code;
        self.travel.followup(g, actor);
        self.travel.refresh_inventory(g, now);
        self.player_speed(components);
        self.travel.refresh_map(g, now);
        let action = Action::from_code(code);
        match action {
            Some(Action::Inventory { item, op }) => inventory_edit(g, item, op),
            Some(Action::AgeSwitch) => {
                // (the asker's: Hero's age now, not its sample's; already the age wanted, nothing to flip)
                let child = GameData::current().and_then(|m| m.bool(SEQ_IS_CHILDHOOD));
                if let (Some(adult), Some(child)) = (bridge_adult, child)
                    && adult != child
                {
                    let age = if child { "child" } else { "adult" };
                    log::info(&format!("cheats: age toggle: Hero is the {age} already"));
                    if let Some(t) = bridge {
                        travel::finish(t, Outcome::AlreadyThatAge);
                    }
                    taken = 0;
                } else {
                    let r = self.travel.toggle_age(g, actor);
                    if let Some(t) = bridge {
                        travel::finish(t, Outcome::of(r));
                    }
                }
            }
            Some(Action::Teleport(i)) => {
                let r = self.travel.teleport(g, actor, i);
                if let Some(t) = bridge {
                    travel::finish(t, Outcome::of(r));
                }
            }
            Some(Action::PouchEdit(code)) => edit_pouch(g, code),
            Some(Action::SetHour(h)) => set_time(g, h),
            Some(Action::Mark | Action::Return) | None => {}
        }
        host_sys::movie::action_taken(taken); // (recording: the action at its frame)
        let marking = action == Some(Action::Mark);
        let returning_asked = action == Some(Action::Return);
        if flying || marking || returning_asked {
            self.fly(g, actor, components, flying, marking, returning_asked, now);
        }
    }

    /// Movement speed (`game_player_speed`): Hero's controller and the percent for [`cct_speed`], which scales the
    /// forward speed the game sets on it. (The controller's speed rate beside it, +476, is no use: the game sets it
    /// again before each step.)
    fn player_speed(&mut self, components: u64) {
        let percent = speed_percent();
        let controller = if percent > 100 { player_controller(components).unwrap_or(0) } else { 0 };
        SPEED_CONTROLLER.store(controller, Ordering::Relaxed);
        SPEED_NOW.store(percent, Ordering::Relaxed);
        if percent != self.speed_logged {
            log::info(&format!("cheats: movement speed {percent}%"));
        }
        self.speed_logged = percent;
    }

    /// Mark, Return and the flight: Hero moved through the game's own move of his character controller.
    #[allow(clippy::too_many_arguments, reason = "the update's state, handed down as the C's locals")]
    #[allow(clippy::fn_params_excessive_bools, reason = "the update's three switches, as the C's locals")]
    fn fly(
        &mut self,
        g: &mut GuestCtx<'_>,
        actor: u64,
        components: u64,
        flying: bool,
        marking: bool,
        returning_asked: bool,
        now: i64,
    ) {
        // Follow OneShotPhysicsCctChangePosition to Hero's controller.
        let Some(controller) = player_controller(components) else { return };
        if !controller_moves() {
            return;
        }
        let f = &mut self.flight;
        if marking {
            f.mark = read_vec3_f32(actor, layout::ACTOR_POS).unwrap_or([0.0; 3]);
            f.marked_actor = actor;
            f.marked_controller = controller;
            log::info(&format!("cheats: marked position {:.2} {:.2} {:.2}", f.mark[0], f.mark[1], f.mark[2]));
        }
        let returning = returning_asked && f.marked_controller == controller;
        if returning_asked && !returning {
            log::info("cheats: no mark for this player controller");
        }
        if !flying && !returning {
            return;
        }
        let elapsed = now - f.last_tick;
        if f.flying_actor != actor {
            let x = layout::ACTOR_FACING_X.read(actor).unwrap_or(0.0);
            let z = layout::ACTOR_FACING_Z.read(actor).unwrap_or(0.0);
            f.yaw = x.atan2(z);
        }
        if returning {
            f.target = f.mark;
            f.velocity = [0.0; 3];
            f.flying_actor = if flying { actor } else { 0 };
        } else if f.flying_actor != actor
            || !(0..=250_000_000).contains(&elapsed)
            || moved_away(read_vec3_f32(actor, layout::ACTOR_POS).unwrap_or([0.0; 3]), f.target)
        {
            // (a new flight, a pause, or the game moved him: held from where he is)
            f.target = read_vec3_f32(actor, layout::ACTOR_POS).unwrap_or([0.0; 3]);
            f.velocity = [0.0; 3];
            f.flying_actor = actor;
            f.last_tick = now;
            return;
        } else if elapsed == 0 {
            return;
        }
        f.last_tick = now;

        if !returning {
            let dt = (elapsed as f32 * 1e-9).min(0.05);
            let desired = if host_sys::input::input_taken() || free_camera() {
                [0.0; 3]
            } else {
                steer(host_sys::input::flight_axes(), key_axis("PageUp", "PageDown"), camera_right())
            };
            step_flight(f, desired, dt);
        }

        // (the position below the stack, x1 pointing at it, the call's stack)
        let arg = g.sp().wrapping_sub(layout::PUT_GAP);
        if !write_position(arg, f.target) {
            return;
        }
        let held = flying && !returning;
        let yaw = f.yaw;
        set_hold(|h| {
            h.yaw = yaw;
            h.pose_actor = if held { actor } else { 0 };
            h.controller = if held { controller } else { 0 };
        });
        let lr = g.lr(); // (LR as the update had it)
        let _ = calls::cct_change_position(g, controller, arg, lr);
        set_hold(|h| h.controller = 0);
        if returning {
            log::info(&format!("cheats: returned to {:.2} {:.2} {:.2}", f.mark[0], f.mark[1], f.mark[2]));
        }
    }
}

/// The flight's desired direction from the flight's input (`hos_flight_input`: the left stick's x and y as two
/// signed 16-bit words, then the climb, -1 to 1, as a third), the Page Up / Page Down keys (`vertical`, which win over
/// the climb) and the camera's right on the ground (`(x, z)`, unit): right and forward along the camera.
#[must_use]
pub fn steer(axes: u64, vertical: i32, (rx, rz): (f32, f32)) -> [f32; 3] {
    let right = f32::from(axes as i16) / 32767.0;
    let forward = f32::from((axes >> 16) as i16) / 32767.0;
    let up = if vertical != 0 { vertical as f32 } else { f32::from((axes >> 32) as i16) };
    [rx * right + rz * forward, up, rz * right - rx * forward]
}

/// One step of the flight towards `desired`: 4 units a second at most, eased (the velocity's blend), and Hero turned
/// towards where he goes at 8 radians a second at most.
fn step_flight(f: &mut Flight, desired: [f32; 3], dt: f32) {
    let length = (desired[0] * desired[0] + desired[1] * desired[1] + desired[2] * desired[2]).sqrt();
    let speed = 4.0 / length.max(1.0);
    let blend = 1.0 - (-12.0 * dt).exp();
    for ((v, t), d) in f.velocity.iter_mut().zip(&mut f.target).zip(desired) {
        *v += (d * speed - *v) * blend;
        *t += *v * dt;
    }
    if desired[0].hypot(desired[2]) > 0.08 {
        let delta = remainder(desired[0].atan2(desired[2]) - f.yaw, TAU);
        f.yaw += (8.0 * dt).min(delta).max(-8.0 * dt);
    }
}

/// `remainderf`: `a` less the nearest whole number of `b`s (ties to even), in `[-b/2, b/2]`.
#[must_use]
pub fn remainder(a: f32, b: f32) -> f32 {
    let (a, b) = (f64::from(a), f64::from(b));
    (a - (a / b).round_ties_even() * b) as f32
}

/// Whether the game moved Hero since the flight last placed him (`game_flight_moved_away`): more than 2 units (the
/// flight moves him 4 a second) from where it holds him. A respawn after a fall or a warp keeps his actor, so the
/// flight took him straight back over the same drop: he fell, respawned and fell again until the flight was switched
/// off. It starts again from where the game put him instead.
#[must_use]
pub fn moved_away(pos: [f32; 3], held: [f32; 3]) -> bool {
    let apart: f32 = (0..3).map(|i| (pos[i] - held[i]) * (pos[i] - held[i])).sum();
    apart > 2.0 * 2.0
}

/// A key pair as an axis: `up` down is 1, `down` down is -1, both or neither 0.
fn key_axis(up: &str, down: &str) -> i32 {
    let key = |n| i32::from(host_sys::input::key_down(n).unwrap_or(false));
    key(up) - key(down)
}

/// The gameplay camera's right on the ground, unit; `(1, 0)` with no gameplay view.
fn camera_right() -> (f32, f32) {
    gameplay_view()
        .filter(|&v| is_gameplay_view(v))
        .and_then(|v| Some((layout::VIEW_RIGHT_X.read(v)?, layout::VIEW_RIGHT_Z.read(v)?)))
        .and_then(|(x, z)| {
            let length = x.hypot(z);
            (length > 0.01).then(|| (x / length, z / length))
        })
        .unwrap_or((1.0, 0.0))
}

/// Writes the position the controller's move reads: three floats and a zero word.
fn write_position(arg: u64, pos: [f32; 3]) -> bool {
    let mut b = [0u8; 16];
    for (i, p) in pos.iter().enumerate() {
        b[i * 4..i * 4 + 4].copy_from_slice(&p.to_le_bytes());
    }
    mem::write_bytes(arg, 0, &b)
}

fn read_vec3_f32(base: u64, off: u64) -> Option<[f32; 3]> {
    Some([mem::read(base, off)?, mem::read(base, off + 4)?, mem::read(base, off + 8)?])
}

fn read_vec3_f64(base: u64, off: u64) -> Option<[f64; 3]> {
    Some([mem::read(base, off)?, mem::read(base, off + 8)?, mem::read(base, off + 16)?])
}

/// Hero's character controller from his components (`game_player_controller`): the one OneShotPhysicsCctChangePosition
/// moves, `None` when the chain is not there or ends at something else.
#[must_use]
pub fn player_controller(components: u64) -> Option<u64> {
    let mut p = components;
    for off in layout::CONTROLLER_CHAIN {
        p = mem::read_ptr(p, off)?;
    }
    (mem::read::<u64>(p, 0) == Some(layout::CONTROLLER_VTABLE)).then_some(p)
}

/// Whether the controller's position change is this build's named move (its vtable's slot holds it).
fn controller_moves() -> bool {
    Location::actors_cctChangePosition
        .func()
        .is_some_and(|f| mem::read::<u64>(layout::CONTROLLER_VTABLE, layout::CONTROLLER_MOVE_SLOT) == Some(f.0))
}

/// (issue 1113, `HOS_INPUT_SYNC`) Hero put at `pos` through the game's own move of his character controller, as
/// Mark and Return do, so his physics body moves with him (`game_put_hero`); `false` when the controller or the move is
/// not there.
pub fn put_hero(g: &mut GuestCtx<'_>, components: u64, pos: [f32; 3]) -> bool {
    let Some(controller) = player_controller(components) else { return false };
    if !controller_moves() {
        return false;
    }
    let arg = g.sp().wrapping_sub(layout::PUT_GAP);
    if !write_position(arg, pos) {
        return false;
    }
    set_hold(|h| {
        h.pose_actor = 0;
        h.controller = 0;
    });
    let lr = g.lr();
    let _ = calls::cct_change_position(g, controller, arg, lr);
    true
}

// ---- the flight's turn of Hero ----

/// The flight's yaw as the rows of a rotation about y, written into a pose matrix (rows of four floats, the first
/// three the rotation).
fn write_rotation(matrix: u64, yaw: f32) {
    let (s, c) = yaw.sin_cos();
    let rows = [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]];
    for (r, row) in rows.iter().enumerate() {
        let mut b = [0u8; 12];
        for (i, v) in row.iter().enumerate() {
            b[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        let _ = mem::write_bytes(matrix, r as u64 * layout::ROTATION_ROW_STRIDE, &b);
    }
}

/// player.flightRotation (`hos_game_flight_rotation`): while the flight moves Hero's controller, the rotation it is
/// given is the flight's yaw.
pub fn flight_rotation(controller: u64, matrix: u64) {
    let h = hold();
    if controller != 0 && h.controller == controller {
        write_rotation(matrix, h.yaw);
    }
}

/// player.pose (`hos_game_flight_pose`): once after the flight moved him, Hero's pose is turned to the flight's yaw.
pub fn flight_pose(actor: u64, matrix: u64) {
    let h = hold();
    if actor != 0 && h.pose_actor == actor {
        set_hold(|h| h.pose_actor = 0);
        write_rotation(matrix, h.yaw);
    }
}

// ---- Movement speed ----

/// Hero's controller while Movement speed is above 1x (0: none), as his last update saw it.
static SPEED_CONTROLLER: AtomicU64 = AtomicU64::new(0);
/// The percent his last update saw.
static SPEED_NOW: AtomicI32 = AtomicI32::new(100);

/// How a speed site gives its speed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeedUnit {
    /// Metres a frame (player.speedMove, player.speedMoveOther).
    PerFrame,
    /// Metres a second (player.speedSet, player.speedSetComponent).
    PerSecond,
}

/// The fastest speed scaled, in metres a second: his run is 4.5, and a ledge climb sets some 55 for a frame, which
/// scaled threw him past the ledge.
pub const SPEED_SCALED_MAX: f32 = 15.0;

/// A speed scaled by Movement speed: `None` (left as it is) above [`SPEED_SCALED_MAX`] or not a number.
#[must_use]
pub fn scaled_speed(speed: f32, percent: i32, unit: SpeedUnit) -> Option<f32> {
    let per_second = speed.abs() * if unit == SpeedUnit::PerFrame { 60.0 } else { 1.0 };
    // (NaN is not <= anything: left alone)
    (per_second <= SPEED_SCALED_MAX).then(|| speed * (percent as f32 / 100.0))
}

/// A character controller's forward speed being set (`hos_game_cct_speed`, s0): Hero's scaled by Movement speed while
/// it is above 1x and the player steers him (a scene's walk, as the one into a map, keeps its pace), the physics step
/// moving him by it with its collisions. Every other controller as it is.
pub fn cct_speed(g: &mut GuestCtx<'_>, controller: u64, unit: SpeedUnit) {
    if controller == 0 || controller != SPEED_CONTROLLER.load(Ordering::Relaxed) {
        return;
    }
    let percent = SPEED_NOW.load(Ordering::Relaxed);
    if percent <= 100 || percent > 400 || !host_sys::input::move_stick_held() {
        return;
    }
    if let Some(s) = scaled_speed(g.vreg_f32(0), percent, unit) {
        g.set_vreg_f32(0, s);
    }
}

// ---- the gameplay camera and the free camera ----

/// Camera zero's view (`game_gameplay_view`), whatever its type; `None` when the cameras are not there.
#[must_use]
pub fn gameplay_view() -> Option<u64> {
    let holder = mem::read_ptr(layout::CAMERA_HOLDER, 0)?;
    let manager = mem::read_ptr(holder, 0)?;
    if layout::CAMERA_COUNT.read(manager).unwrap_or(0) == 0 {
        return None;
    }
    let cameras = layout::CAMERA_LIST.read_ptr(manager)?;
    let camera = mem::read_ptr(cameras, 0)?;
    layout::CAMERA_VIEW.read_ptr(camera)
}

/// Whether the view at `view` is of the gameplay view's type.
#[must_use]
pub fn is_gameplay_view(view: u64) -> bool {
    view != 0 && mem::read::<u64>(view, 0) == Some(layout::VIEW_VTABLE)
}

/// The nearest float no further from 0 than the double (the float nearest to pi is above it, and the relay refuses
/// an angle above pi).
#[must_use]
pub fn float_within(v: f64) -> f32 {
    let f = v as f32;
    if f64::from(f).abs() > v.abs() { f32::from_bits(f.to_bits() - 1) } else { f }
}

/// The view's yaw and pitch in radians from its eye and target (`game_camera_angles`), as the control bridge's camera
/// is: yaw 0 toward +z and pi/2 toward +x, in [-pi, pi]; pitch 0 level, positive looking up, in [-pi/2, pi/2]. (Not
/// the view's fields at +0x1a4 and +0x18c: they read 0.0 all through a game.) `None` when the view has no direction
/// (straight up or down, the eye on the target) or a value no place has.
#[must_use]
pub fn camera_angles(view: u64) -> Option<(f32, f32)> {
    let eye = read_vec3_f64(view, layout::VIEW_EYE)?;
    let target = read_vec3_f64(view, layout::VIEW_TARGET)?;
    let (x, y, z) = (target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]);
    if !(x.is_finite() && y.is_finite() && z.is_finite()) || x * x + z * z <= 1e-9 {
        return None;
    }
    Some((float_within(x.atan2(z)), float_within(y.atan2(x.hypot(z)))))
}

/// The axes of an eye turned by `yaw` and `pitch` (yaw 0 toward +z; pitch positive looking up): its right, up and
/// back.
#[must_use]
pub fn view_axes(yaw: f64, pitch: f64) -> [[f64; 3]; 3] {
    let (sy, cy) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    [[cy, 0.0, -sy], [-sp * sy, cp, -sp * cy], [cp * sy, sp, cp * cy]]
}

/// The view matrix of an eye with those axes, as the game lays it out (`game_write_view`): world to view, row-major
/// 3x4 floats, rows right, up and back, column 3 `-dot(row, eye)`.
#[must_use]
pub fn view_matrix(eye: [f64; 3], axes: [[f64; 3]; 3]) -> [f32; 12] {
    let mut m = [0f32; 12];
    for (row, axis) in axes.iter().enumerate() {
        m[row * 4] = axis[0] as f32;
        m[row * 4 + 1] = axis[1] as f32;
        m[row * 4 + 2] = axis[2] as f32;
        m[row * 4 + 3] = (-(axis[0] * eye[0] + axis[1] * eye[1] + axis[2] * eye[2])) as f32;
    }
    m
}

fn write_matrix(out: u64, m: &[f32; 12]) {
    let mut b = [0u8; 48];
    for (i, v) in m.iter().enumerate() {
        b[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    let _ = mem::write_bytes(out, 0, &b);
}

/// The free camera's state: the view it flies, when it last did, its eye and its angles.
#[derive(Debug)]
struct FreeCamera {
    active_view: u64,
    last_tick: i64,
    eye: [f64; 3],
    yaw: f64,
    pitch: f64,
}

static FREE: Mutex<FreeCamera> =
    Mutex::new(FreeCamera { active_view: 0, last_tick: 0, eye: [0.0; 3], yaw: 0.0, pitch: 0.0 });

impl FreeCamera {
    /// The free camera's step (`game_build_free_view`): `view` the one it flies (0: off, it lets go), its matrix
    /// written at `out`. It starts from the game's eye, looking where the game looked, and flies with the host's
    /// free-camera input while the game has the input.
    fn step(&mut self, view: u64, out: u64) {
        let now = host_sys::time::now_ns();
        let elapsed = now - self.last_tick;
        if view == 0 {
            self.active_view = 0;
            return;
        }
        if self.active_view != view || elapsed > 500_000_000 {
            let eye = read_vec3_f64(view, layout::VIEW_EYE);
            let (Some(eye), Some(target)) = (eye, read_vec3_f64(view, layout::VIEW_TARGET)) else { return };
            let (x, y, z) = (eye[0] - target[0], eye[1] - target[1], eye[2] - target[2]);
            self.eye = eye;
            self.yaw = x.atan2(z);
            self.pitch = y.atan2(x.hypot(z));
            self.active_view = view;
            log::info(&format!("cheats: free camera at {:.2} {:.2} {:.2}", eye[0], eye[1], eye[2]));
        }
        self.last_tick = now;
        let dt = if elapsed > 0 && elapsed < 100_000_000 { elapsed as f64 * 1e-9 } else { 0.0 };
        let control = !host_sys::input::input_taken();
        let (input, height) = if control { host_sys::input::free_camera_axes() } else { (0, 0) };
        let axis = |shift: u32| f64::from((input >> shift) as i16) / 32767.0;
        if control {
            self.yaw -= 1.6 * dt * axis(32);
            self.pitch = (self.pitch - 1.2 * dt * axis(48)).clamp(-1.55, 1.55);
        }
        let axes = view_axes(self.yaw, self.pitch);
        if control {
            let fast = host_sys::input::key_down("Ctrl").unwrap_or(false);
            let step = dt * if fast { 30.0 } else { 8.0 };
            let (right, forward) = (axis(0), axis(16));
            let keys = key_axis("PageUp", "PageDown");
            self.eye[1] += step * f64::from(if keys != 0 { keys } else { height });
            for ((e, r), f) in self.eye.iter_mut().zip(axes[0]).zip(axes[2]) {
                *e += step * (right * r - forward * f);
            }
        }
        write_matrix(out, &view_matrix(self.eye, axes));
    }
}

/// A script mod's camera override, at the free camera's place (`game_mod_view`): the game's eye and target recorded,
/// and the override's view written in place of the game's matrix. `true` when it wrote one.
fn mod_view(view: u64) -> bool {
    if !crate::camera::active() {
        return false;
    }
    let (Some(eye), Some(target)) = (read_vec3_f64(view, layout::VIEW_EYE), read_vec3_f64(view, layout::VIEW_TARGET))
    else {
        return false;
    };
    if !eye.iter().chain(&target).all(|v| v.is_finite()) {
        return false;
    }
    let Some((oe, ot)) = crate::camera::view_hook(eye, target) else { return false };
    let (x, y, z) = (oe[0] - ot[0], oe[1] - ot[1], oe[2] - ot[2]);
    let axes = crate::camera::rolled(view_axes(x.atan2(z), y.atan2(x.hypot(z))), crate::camera::roll());
    write_matrix(view + layout::VIEW_MATRIX, &view_matrix(oe, axes));
    true
}

/// The view matrix the frame is drawn with, once every writer has had its turn (the game's, the free camera's or a
/// mod's), for the mods' world roots and projections (`game_record_matrix`). With nothing watched, one load.
fn record_matrix(view: u64) {
    if !crate::camera::active() {
        return;
    }
    let mut m = [0f32; 12];
    for (i, v) in m.iter_mut().enumerate() {
        let Some(f) = mem::read::<f32>(view, layout::VIEW_MATRIX + 4 * i as u64) else { return };
        *v = f;
    }
    crate::camera::matrix_hook(&m);
}

/// camera.view (`hos_game_free_view`): each view the game builds, after its own camera update. Only camera zero's
/// gameplay view (the same matrix routine serves other cameras): a mod's view wins over the free camera (which starts
/// again after it), then the free camera's, then the matrix is recorded for the mods.
pub fn free_view(view: u64) {
    if !is_gameplay_view(view) || gameplay_view() != Some(view) {
        return;
    }
    let mut fc = lock(&FREE);
    let out = view + layout::VIEW_MATRIX;
    if mod_view(view) {
        fc.step(0, out);
    } else {
        fc.step(if free_camera() { view } else { 0 }, out);
    }
    drop(fc);
    record_matrix(view);
}

// ---- the Cheats page's edits and the hour ----

/// Sets the world clock to `hour`:00 (`game_set_time`): `ExecuteWmSetTime` passes seconds since midnight to the world
/// manager.
pub fn set_time(g: &mut GuestCtx<'_>, hour: u32) {
    let world = mem::read_ptr(Location::state_world.addr(), 0).and_then(|s| mem::read_ptr(s, 0));
    let Some(world) = world.filter(|&w| layout::SET_TIME.exists() && layout::WORLD_CLOCK.read_ptr(w).is_some()) else {
        log::info("cheats: world clock unavailable");
        return;
    };
    let _ = calls::set_world_time(g, world, u64::from(hour) * 3600);
    log::info(&format!("cheats: requested {hour:02}:00"));
}

/// A pouch edit (`game_edit_pouch`): one of [`layout::POUCH_EDIT_ITEMS`] changed by -10 to 10, by its action code.
pub fn edit_pouch(g: &mut GuestCtx<'_>, code: i32) {
    let k = code - POUCH_ACTION;
    if k < 0 {
        return;
    }
    let delta = k % 32 - 10;
    let Some(name) = layout::POUCH_EDIT_ITEMS.get((k / 32) as usize) else { return };
    if delta == 0 || !(-10..=10).contains(&delta) {
        return;
    }
    if let Some(status) = travel::pouch_add(g, name, delta) {
        log::info(&format!("cheats: pouch {name} {delta:+} (event status {status})"));
    }
}

/// An Inventory page edit (`game_inventory_edit`): a song learned or forgotten (its saved flag; songs have no
/// quantity), an item unlocked (one) or relocked (all), or a quantity changed. A mask returns whichever mask is in
/// the shared slot first, and is added as `Item_Mask_X`, as the shop does, and removed under whichever spelling holds
/// it.
pub fn inventory_edit(g: &mut GuestCtx<'_>, item: usize, op: u32) {
    let Some(&name) = travel::INVENTORY_ITEMS.get(item) else { return };
    let have = travel::item_count(g, name);
    let n = |v: Option<i32>| v.unwrap_or(-1);
    if let Some(song) = travel::song_flag(name) {
        let Some(have) = have.filter(|_| op == INVENTORY_TOGGLE) else { return };
        let mgr = GameData::current();
        if mgr.is_none_or(|m| m.set_bool(song, have == 0).is_err()) {
            log::info(&format!("cheats: song {name}: learned flag unavailable"));
            return;
        }
        log::info(&format!(
            "cheats: song {name} {} (had {have}, now {})",
            if have != 0 { "relocked" } else { "unlocked" },
            n(travel::item_count(g, name))
        ));
        return;
    }
    let alias = travel::mask_alias(name);
    let Some(have) = have else { return };
    let mut delta = if op == INVENTORY_TOGGLE {
        if have > 0 { -have } else { 1 }
    } else if op < 128 {
        op as i32 - 64
    } else {
        0
    };
    if delta == 0 {
        return;
    }
    if alias.is_some() && delta > 0 {
        // return whichever mask is in the slot first
        for (i, other) in travel::INVENTORY_ITEMS.iter().enumerate() {
            let Some(other_alias) = travel::mask_alias(other).filter(|_| i != item) else { continue };
            for spelling in [*other, other_alias.as_str()] {
                if let Some(held) = travel::pouch_count(g, spelling).filter(|&h| h > 0) {
                    let status = n(travel::pouch_change(g, spelling, -held));
                    log::info(&format!("cheats: inventory returned {spelling} (status {status})"));
                }
            }
        }
        delta = 1;
    }
    if name == travel::BOTTLE_ITEM && delta < 0 {
        // (the slots: the game's pouch can't take a bottle away)
        let _ = travel::bottles_remove(g, -delta);
        return;
    }
    let mut result = None;
    match &alias {
        Some(alias) if delta < 0 => {
            // remove under whichever spelling holds it
            for spelling in [name, alias.as_str()] {
                if let Some(held) = travel::pouch_count(g, spelling).filter(|&h| h > 0) {
                    result = travel::pouch_change(g, spelling, -held);
                }
            }
        }
        // (masks are added as Item_Mask_X, as the shop does)
        Some(alias) => result = travel::pouch_add(g, alias, delta),
        None => result = travel::pouch_add(g, name, delta),
    }
    log::info(&format!(
        "cheats: inventory {name} {delta:+} (had {have}, now {}, event status {})",
        n(travel::item_count(g, name)),
        n(result)
    ));
}

// ---- the engine callbacks ----

/// player.update (before the movement update's `tbnz w8, #1`): the actor in x19.
pub(crate) fn on_player_update(cx: &mut SiteCx<'_, '_>) -> i32 {
    let g = cx.guest();
    let actor = g.x(19);
    player_update(g, actor);
    0
}

/// player.pose (before +0x198, where the update's two paths meet): the actor in x19 and its pose matrix in x25.
pub(crate) fn on_player_pose(cx: &mut SiteCx<'_, '_>) -> i32 {
    let g = cx.guest();
    flight_pose(g.x(19), g.x(25));
    0
}

/// player.flightRotation (before the blr): the controller in x0 and its matrix in x1.
pub(crate) fn on_player_flight_rotation(cx: &mut SiteCx<'_, '_>) -> i32 {
    let g = cx.guest();
    flight_rotation(g.x(0), g.x(1));
    0
}

/// camera.view (before the head of the views' loop): the view in x20, each time round.
pub(crate) fn on_camera_view(cx: &mut SiteCx<'_, '_>) -> i32 {
    free_view(cx.guest().x(20));
    0
}

/// player.speedMove (after Hero's move takes the controller): x0 the controller, s0 in metres a frame.
pub(crate) fn on_player_speed_move(cx: &mut SiteCx<'_, '_>) -> i32 {
    let g = cx.guest();
    let controller = g.x(0);
    cct_speed(g, controller, SpeedUnit::PerFrame);
    0
}

/// player.speedMoveOther (the move's other path): as player.speedMove.
pub(crate) fn on_player_speed_move_other(cx: &mut SiteCx<'_, '_>) -> i32 {
    on_player_speed_move(cx)
}

/// player.speedSet (the setter's entry): x0 the controller, s0 in metres a second.
pub(crate) fn on_player_speed_set(cx: &mut SiteCx<'_, '_>) -> i32 {
    let g = cx.guest();
    let controller = g.x(0);
    cct_speed(g, controller, SpeedUnit::PerSecond);
    0
}

/// player.speedSetComponent (after the component's controller is taken): as player.speedSet.
pub(crate) fn on_player_speed_set_component(cx: &mut SiteCx<'_, '_>) -> i32 {
    on_player_speed_set(cx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_sys::fake;

    const MEM: u64 = 0x8000_0000;

    #[test]
    fn action_codes_round_trip_in_the_cs_order() {
        for a in [
            Action::Mark,
            Action::Return,
            Action::SetHour(0),
            Action::SetHour(23),
            Action::PouchEdit(200),
            Action::PouchEdit(998),
            Action::AgeSwitch,
            Action::Teleport(0),
            Action::Teleport(30),
            Action::Inventory { item: 0, op: 64 },
            Action::Inventory { item: travel::INVENTORY_ITEMS.len() - 1, op: INVENTORY_TOGGLE },
        ] {
            assert_eq!(Action::from_code(a.code()), Some(a), "{a:?}");
        }
        assert_eq!(Action::from_code(0), None);
        assert_eq!(Action::from_code(124), None, "no hour 24");
        assert_eq!(Action::from_code(1), None);
        // (past the Inventory page's codes: a teleport to no destination, as the C reads it)
        let past = INVENTORY_ACTION + 256 * travel::INVENTORY_ITEMS.len() as i32;
        assert_eq!(Action::from_code(past), Some(Action::Teleport((past - TELEPORT_ACTION) as usize)));
    }

    #[test]
    fn the_flight_steers_along_the_camera() {
        // (the stick full right, the camera's right along +x: Hero goes +x; forward with it: -z, the view's back)
        let right = u64::from(32767u16);
        assert_eq!(steer(right, 0, (1.0, 0.0)), [1.0, 0.0, 0.0]);
        let forward = u64::from(32767u16) << 16;
        assert_eq!(steer(forward, 0, (1.0, 0.0)), [0.0, 0.0, -1.0]);
        let climb = u64::from(1u16) << 32;
        assert_eq!(steer(climb, 0, (1.0, 0.0))[1], 1.0);
        assert_eq!(steer(climb, -1, (1.0, 0.0))[1], -1.0, "the keys win over the climb");
    }

    #[test]
    fn a_flight_step_eases_and_turns_at_most_8_radians_a_second() {
        let mut f = Tools::new().flight;
        step_flight(&mut f, [1.0, 0.0, 0.0], 0.05);
        assert!(f.velocity[0] > 0.0 && f.velocity[0] < 4.0);
        assert!(f.target[0] > 0.0);
        assert!((f.yaw - 0.4).abs() < 1e-6, "turned 8 * dt toward +x");
        assert!(moved_away([3.0, 0.0, 0.0], [0.0, 0.0, 0.0]));
        assert!(!moved_away([1.0, 1.0, 1.0], [0.0, 0.0, 0.0]));
        assert!((remainder(7.0, TAU) - 0.716_814_7).abs() < 1e-5);
        assert!((remainder(-4.0, TAU) - 2.283_185_3).abs() < 1e-5);
    }

    #[test]
    fn movement_speed_scales_only_walking_speeds() {
        assert_eq!(scaled_speed(4.5, 200, SpeedUnit::PerSecond), Some(9.0));
        assert_eq!(scaled_speed(55.0, 200, SpeedUnit::PerSecond), None, "a ledge climb's frame");
        assert_eq!(scaled_speed(0.2, 150, SpeedUnit::PerFrame), Some(0.3));
        assert_eq!(scaled_speed(0.3, 150, SpeedUnit::PerFrame), None, "18 m/s");
        assert_eq!(scaled_speed(f32::NAN, 200, SpeedUnit::PerSecond), None);
    }

    #[test]
    fn angles_stay_within_the_relays_range() {
        let pi = std::f64::consts::PI;
        assert!(f64::from(float_within(pi)) <= pi);
        assert!(f64::from(float_within(-pi)) >= -pi);
        assert_eq!(float_within(0.5), 0.5);
    }

    #[test]
    fn the_view_matrix_is_the_games_layout() {
        // (yaw 0, level: right +x... as the game's rows: right, up, back; the eye's dot in column 3)
        let m = view_matrix([1.0, 2.0, 3.0], view_axes(0.0, 0.0));
        assert_eq!(m, [1.0, 0.0, 0.0, -1.0, 0.0, 1.0, 0.0, -2.0, 0.0, 0.0, 1.0, -3.0]);
    }

    #[test]
    fn camera_angles_come_from_the_eye_and_target() {
        fake::reset();
        fake::map(MEM, 0x200);
        let put = |off: u64, v: [f64; 3]| {
            for (i, x) in v.iter().enumerate() {
                fake::write(MEM + off + 8 * i as u64, &x.to_le_bytes());
            }
        };
        put(layout::VIEW_EYE, [0.0, 0.0, 0.0]);
        put(layout::VIEW_TARGET, [1.0, 0.0, 0.0]);
        let (yaw, pitch) = camera_angles(MEM).unwrap();
        assert!((f64::from(yaw) - std::f64::consts::FRAC_PI_2).abs() < 1e-6, "toward +x");
        assert_eq!(pitch, 0.0);
        put(layout::VIEW_TARGET, [0.0, 5.0, 0.0]);
        assert_eq!(camera_angles(MEM), None, "straight up");
    }

    #[test]
    fn the_flights_rotation_is_written_once_for_its_actor() {
        fake::reset();
        fake::map(MEM, 0x100);
        set_hold(|h| {
            h.pose_actor = 0x1234;
            h.yaw = 0.0;
        });
        flight_pose(0x9999, MEM);
        assert_eq!(fake::read(MEM, 4), [0; 4], "another actor's pose is left");
        flight_pose(0x1234, MEM);
        assert_eq!(fake::read(MEM, 4), 1f32.to_le_bytes(), "cos 0");
        assert_eq!(fake::read(MEM + layout::ROTATION_ROW_STRIDE + 4, 4), 1f32.to_le_bytes());
        assert_eq!(hold().pose_actor, 0, "once");
        flight_rotation(0, MEM + 0x80);
        assert_eq!(fake::read(MEM + 0x80, 4), [0; 4], "no controller held: nothing written");
    }

    #[test]
    fn links_controller_is_the_end_of_his_chain() {
        fake::reset();
        fake::map(MEM, 0x1000);
        let mut p = MEM;
        for (i, off) in layout::CONTROLLER_CHAIN.iter().enumerate() {
            let next = MEM + 0x100 * (i as u64 + 1);
            fake::write_u64(p + off, next);
            p = next;
        }
        assert_eq!(player_controller(MEM), None, "not a controller");
        fake::write_u64(p, layout::CONTROLLER_VTABLE);
        assert_eq!(player_controller(MEM), Some(p));
    }
}
