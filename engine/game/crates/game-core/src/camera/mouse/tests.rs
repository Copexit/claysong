//! The mouse look against a stand-in host that keeps host/mouse_native.c's half (its clock, the controller's
//! handshake, the mouse's motion and the menu's rows) and a fake guest camera: the cases tests/test_mouse_native.py
//! checked of the C's `hos_mouse_camera`, with the same numbers.

use super::*;
use host_sys::fake;

const LIVE_NS: i64 = 150_000_000;
const FRAME_NS: i64 = 16_666_667;
const CAM: u64 = 0x9000_0040;
const CAM2: u64 = 0x9001_0040;
const OTHER: u64 = 0x9002_0000;

/// host/mouse_native.c's half, and the recording's, as the test sets them.
struct Fake {
    clock_ns: i64,
    last_hook_ns: i64,
    last_state: i64,
    game_free: bool,
    stick_held: bool,
    move_x: i32,
    move_y: i32,
    captured: bool,
    native: bool,
    invert_x: bool,
    invert_y: bool,
    sensitivity: f64,
    /// A map loads; an event plays.
    loading: bool,
    event: bool,
    /// The map's name's hash (`Sequence_CurrentBanc`), `None` not read.
    map: Option<u32>,
    /// A recording: -1 none, 0 recorded, 1 played (`play` its update).
    movie: i32,
    play: Cam,
    ended: Vec<Cam>,
}

impl Fake {
    fn new() -> Self {
        Self {
            clock_ns: 1_000_000_000,
            last_hook_ns: 0,
            last_state: -1,
            game_free: true,
            stick_held: false,
            move_x: 0,
            move_y: 0,
            captured: true,
            native: true,
            invert_x: false,
            invert_y: false,
            sensitivity: 1.0,
            loading: false,
            event: false,
            map: Some(1),
            movie: -1,
            play: Cam::default(),
            ended: Vec::new(),
        }
    }

    fn free_look(&self) -> bool {
        self.clock_ns - self.last_hook_ns < LIVE_NS && (self.last_state == 3 || self.last_state == 4) && self.game_free
    }

    /// `hos_mouse_native`: what the controller's read does with the mouse (-1 the stick's, 1 the camera's, 0 none).
    fn controller(&self) -> i32 {
        if !self.free_look() {
            return -1;
        }
        i32::from(self.captured)
    }
}

impl Host for Fake {
    fn movie_active(&mut self) -> bool {
        self.movie >= 0
    }
    fn cam_begin(&mut self, c: &mut Cam, _cam: u64) -> i32 {
        if self.movie == 1 {
            *c = self.play;
        }
        self.movie
    }
    fn cam_end(&mut self, c: &Cam) {
        self.ended.push(*c);
    }
    fn on(&mut self) -> bool {
        self.native
    }
    fn away(&mut self) {
        self.last_hook_ns = 0;
    }
    fn ran(&mut self, state: u32) -> bool {
        let stale = self.clock_ns - self.last_hook_ns >= LIVE_NS;
        self.last_hook_ns = self.clock_ns;
        self.last_state = i64::from(state);
        stale
    }
    fn free(&mut self) -> bool {
        self.free_look()
    }
    fn held(&mut self) -> bool {
        self.stick_held
    }
    fn take(&mut self) -> Option<(i32, i32)> {
        let m = (self.move_x, self.move_y);
        self.move_x = 0;
        self.move_y = 0;
        self.captured.then_some(m)
    }
    fn sensitivity(&mut self) -> f64 {
        self.sensitivity
    }
    fn inverted(&mut self, vertical: bool) -> bool {
        if vertical { self.invert_y } else { self.invert_x }
    }
    fn loading(&mut self) -> bool {
        self.loading
    }
    fn event(&mut self) -> bool {
        self.event
    }
    fn map(&mut self) -> Option<u32> {
        self.map
    }
    fn log(&mut self, _line: &str) {}
}

fn getf(a: u64) -> f32 {
    let b = fake::read(a, 4);
    f32::from_le_bytes([b[0], b[1], b[2], b[3]])
}
fn putf(a: u64, v: f32) {
    fake::write(a, &v.to_le_bytes());
}
fn pitch() -> f32 {
    getf(CAM + 0x18c)
}
fn yaw() -> f32 {
    getf(CAM + 0x1a4)
}
fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}
fn state(cam: u64, v: u32) {
    fake::write_u32(cam + 0x204, v);
}
fn camera(cam: u64) {
    putf(cam + 0x178, -85.0);
    putf(cam + 0x17c, 89.0);
    state(cam, 3);
}

struct T {
    look: MouseLook,
    h: Fake,
}

impl T {
    fn new() -> Self {
        fake::reset();
        for c in [CAM, CAM2, OTHER] {
            fake::map(c & !0xfff, 0x1000);
        }
        camera(CAM);
        Self { look: MouseLook::new(), h: Fake::new() }
    }
    fn frame(&mut self, dx: i32, dy: i32) {
        self.h.move_x += dx;
        self.h.move_y += dy;
        self.h.clock_ns += FRAME_NS;
        self.look.update(&mut self.h, CAM);
    }
    /// The camera's angles become the mouse's start (a stick turn of the game's own).
    fn seed(&mut self) {
        self.h.stick_held = true;
        self.frame(0, 0);
        self.h.stick_held = false;
    }
    fn seed_at(&mut self, p: f32, y: f32) {
        putf(CAM + 0x18c, p);
        putf(CAM + 0x1a4, y);
        self.seed();
    }
}

#[test]
fn turns_the_player_camera_and_holds_it() {
    let mut t = T::new();
    putf(CAM + 0x18c, 10.0);
    putf(CAM + 0x1a4, 30.0);
    state(CAM, 4);
    assert_eq!(t.h.controller(), -1, "no camera has run yet: the stick takes it");
    t.frame(10, 4);
    assert!(near(yaw(), 29.0) && near(pitch(), 10.4), "right: yaw falls; down: pitch rises");
    assert_eq!(t.h.controller(), 1, "the camera's now");
    // (the game's follow camera inside a frame: the mouse's angles are put back)
    putf(CAM + 0x1a4, 12.0);
    putf(CAM + 0x18c, 4.0);
    t.frame(0, 0);
    assert!(near(yaw(), 29.0) && near(pitch(), 10.4), "no drift back toward Hero");
    putf(CAM + 0x1a4, -40.0);
    putf(CAM + 0x18c, 40.0);
    t.frame(4, 0);
    assert!(near(yaw(), 28.6) && near(pitch(), 10.4), "a move adds to the mouse's angles, not the game's");
    t.frame(0, 100_000);
    assert!(near(pitch(), 89.0), "kept within the limits");
    t.seed_at(0.0, 0.0);
    t.frame(0, -100_000);
    assert!(near(pitch(), -85.0));
    t.seed_at(0.0, -179.5);
    t.frame(10, 0);
    assert!(near(yaw(), 179.5), "wrapped");
}

#[test]
fn the_inversions_turn_each_direction_around() {
    let mut t = T::new();
    state(CAM, 4);
    t.seed_at(0.0, 0.0);
    t.h.invert_y = true;
    t.frame(0, 10);
    assert!(near(pitch(), -1.0), "Invert mouse vertical: down tilts up");
    t.h.invert_y = false;
    t.seed_at(0.0, 0.0);
    t.h.invert_x = true;
    t.frame(10, 4);
    assert!(near(yaw(), 1.0) && near(pitch(), 0.4), "Invert mouse horizontal: right turns left");
    t.h.invert_y = true;
    t.frame(10, 4);
    assert!(near(yaw(), 2.0) && near(pitch(), 0.0), "both rows");
    t.h.invert_x = false;
    t.h.invert_y = false;
    t.frame(10, 4);
    assert!(near(yaw(), 1.0) && near(pitch(), 0.4), "off again");
    t.h.sensitivity = 2.5;
    t.frame(4, 0);
    assert!(near(yaw(), 0.0), "the sensitivity scales the 0.1 degrees a count");
}

#[test]
fn the_games_stick_and_another_camera_are_new_starts() {
    let mut t = T::new();
    state(CAM, 4);
    putf(CAM + 0x1a4, 70.0);
    putf(CAM + 0x18c, 30.0);
    t.seed();
    assert!(near(yaw(), 70.0) && near(pitch(), 30.0));
    t.frame(-10, 0);
    assert!(near(yaw(), 71.0), "the stick's angles are the mouse's start, and it still turns");
    camera(CAM2);
    putf(CAM2 + 0x18c, -20.0);
    putf(CAM2 + 0x1a4, 100.0);
    for _ in 0..2 {
        t.h.clock_ns += FRAME_NS;
        t.look.update(&mut t.h, CAM2);
        assert!(near(getf(CAM2 + 0x18c), -20.0) && near(getf(CAM2 + 0x1a4), 100.0), "its own angles, not the last's");
    }
    putf(OTHER + 0x18c, f32::NAN);
    t.h.move_x = 50;
    t.look.update(&mut t.h, OTHER);
    assert!(t.h.move_x == 50 && getf(OTHER + 0x18c).is_nan(), "not a camera: nothing taken or written");
}

#[test]
fn releasing_the_right_stick_does_not_snap_back_one_frame() {
    let mut t = T::new();
    state(CAM, 4);
    // Mouse owned the camera at yaw 10.0, pitch 5.0
    putf(CAM + 0x18c, 5.0);
    putf(CAM + 0x1a4, 10.0);
    t.frame(10, 0);
    assert!(near(yaw(), 9.0));

    // Frame f1: right stick held; update() runs at entry BEFORE the game applies the stick turn
    putf(CAM + 0x1a4, 25.0);
    putf(CAM + 0x18c, 12.0);
    t.h.stick_held = true;
    t.frame(0, 0);
    // Game applies right-stick turn AFTER update() returns -> yaw advances to 32.5, pitch to 14.0
    putf(CAM + 0x1a4, 32.5);
    putf(CAM + 0x18c, 14.0);

    // Frame f2: right stick released, no mouse motion -> must NOT rewind to stale 25.0 / 12.0
    t.h.stick_held = false;
    t.frame(0, 0);
    assert!(
        near(yaw(), 32.5) && near(pitch(), 14.0),
        "releasing the stick must not snap back to pre-turn angles: yaw={} pitch={}",
        yaw(),
        pitch()
    );

    // Frame f3: subsequent mouse move starts from the post-stick angles (32.5, 14.0)
    t.frame(10, 5);
    assert!(near(yaw(), 31.5) && near(pitch(), 14.5), "mouse resumes from post-stick angles: {} {}", yaw(), pitch());
}

#[test]
fn off_or_not_free_leaves_the_camera_to_the_game() {
    let mut t = T::new();
    t.h.move_x = 0;
    t.h.native = false;
    putf(CAM + 0x1a4, 0.0);
    t.frame(10, 0);
    assert!(near(yaw(), 0.0), "the menu's Mouse camera off: nothing");
    t.h.native = true;
    t.h.move_x = 0;
    t.seed_at(10.0, 30.0);
    state(CAM, 1);
    putf(CAM + 0x1a4, 0.0);
    t.h.move_x = 10;
    t.look.update(&mut t.h, CAM);
    assert!(t.h.move_x == 10 && near(yaw(), 0.0), "another state: the right stick's");
    assert_eq!(t.h.controller(), -1);
    t.h.move_x = 0;
    state(CAM, 3);
    t.h.game_free = false;
    putf(CAM + 0x1a4, 5.0);
    t.h.move_x = 10;
    t.look.update(&mut t.h, CAM);
    assert!(t.h.move_x == 10 && near(yaw(), 5.0), "a button the game takes the stick for");
    assert_eq!(t.h.controller(), -1);
    t.h.game_free = true;
    t.h.move_x = 0;
    t.h.captured = false;
    t.look.update(&mut t.h, CAM);
    assert_eq!(t.h.controller(), 0, "not captured: nothing");
    t.h.captured = true;
    t.h.clock_ns += 200_000_000;
    assert_eq!(t.h.controller(), -1, "no camera for 200 ms: the stick again");
}

#[test]
fn first_person_aim_gives_the_stick_back_at_once() {
    let mut t = T::new();
    for resumed in 3..=4 {
        state(CAM, 4);
        t.frame(0, 0);
        state(CAM, 0);
        putf(CAM + 0x1a4, 0.0);
        putf(CAM + 0x18c, 20.0);
        t.frame(10, 5);
        assert!(near(yaw(), 0.0) && near(pitch(), 20.0) && t.h.move_x == 10 && t.h.move_y == 5);
        assert_eq!(t.h.controller(), -1, "at once, not 150 ms later");
        t.h.move_x = 0;
        t.h.move_y = 0;
        state(CAM, resumed);
        t.frame(10, 5);
        assert!(near(yaw(), -1.0) && near(pitch(), 20.5), "the game's angles now are the start");
        assert_eq!(t.h.controller(), 1);
    }
}

/// Claysong #1728: the view turned away from Hero's facing as he walks through a loading zone (the mouse's angles,
/// held), and the new map's camera put behind him, as its update does while the map loads, while the arrival's event
/// plays and over its first frames. The camera keeps running in state 3 through it, so nothing else starts the mouse
/// again from the game's angles: the held ones were put back over the new map's, a swing by how far the view stood
/// from Hero as he left.
#[test]
fn a_new_maps_camera_is_the_games_not_the_last_maps_mouse() {
    let mut t = T::new();
    state(CAM, 3);
    t.seed_at(0.0, 0.0);
    t.frame(-900, 0);
    assert!(near(yaw(), 90.0), "the mouse turned the view 90 degrees from behind Hero");
    // (the load, then the arrival's event: the game puts the new map's camera behind Hero at -30 every update)
    for (loading, event, frames) in [(true, false, 20), (false, true, 15), (false, false, 10)] {
        t.h.loading = loading;
        t.h.event = event;
        for _ in 0..frames {
            putf(CAM + 0x1a4, -30.0);
            t.frame(0, 0);
            assert!(near(yaw(), -30.0), "the new map's camera where the game put it, not the mouse's 90: {}", yaw());
        }
    }
    // (the mouse still turns it meanwhile, from the game's angles)
    putf(CAM + 0x1a4, -30.0);
    t.frame(100, 0);
    assert!(near(yaw(), -40.0), "a move from the game's angles: {}", yaw());
    // (once settled, the mouse holds its angles again: the game's follow does not drift the view)
    for _ in 0..40 {
        t.frame(0, 0);
    }
    putf(CAM + 0x1a4, -40.0);
    t.frame(0, 0);
    let held = yaw();
    putf(CAM + 0x1a4, 12.0);
    t.frame(0, 0);
    assert!(near(yaw(), held), "held again after the arrival: {} {}", yaw(), held);
    // (an event without a load, as GuideWisp's words while Hero walks, leaves the mouse's angles held)
    t.h.event = true;
    putf(CAM + 0x1a4, 12.0);
    t.frame(0, 0);
    assert!(near(yaw(), held), "an event alone: still held: {}", yaw());
}

/// Claysong #1728 on a fast PC: the load is over between two of the camera's updates, the camera ran within 150 ms
/// and in state 3 throughout, and no arrival event plays. Only the map's name changed; the new map keeps the camera's
/// yaw in its own frame, so the old map's yaw held is another direction there.
#[test]
fn a_load_seen_only_by_the_map_changing_is_a_new_start() {
    let mut t = T::new();
    state(CAM, 3);
    t.seed_at(0.0, 0.0);
    t.frame(-900, 0);
    assert!(near(yaw(), 90.0));
    t.h.map = Some(2);
    for _ in 0..10 {
        putf(CAM + 0x1a4, -180.0);
        t.frame(0, 0);
        assert!(near(yaw(), -180.0), "the new map's yaw, not the old map's 90: {}", yaw());
    }
}

#[test]
fn a_recording_takes_the_decisions_down_and_a_replay_gives_them_back() {
    let mut t = T::new();
    state(CAM, 4);
    t.h.movie = 0;
    t.seed_at(0.0, 0.0);
    t.frame(10, 4);
    let last = *t.h.ended.last().expect("recorded");
    assert_eq!((last.native, last.free, last.held, last.moved), (1, 1, 0, 1));
    assert_eq!((last.dyaw, last.dpitch), turn(10, 4, 1.0, false, false));
    // (a replay: the recording's turn, whatever the mouse, the row and the window do now)
    t.h.movie = 1;
    t.h.native = false;
    t.h.game_free = false;
    t.h.play = Cam { native: 1, free: 1, held: 0, moved: 1, dyaw: 2.0, dpitch: -1.0, ..Cam::default() };
    t.frame(500, 500);
    assert!(near(yaw(), -3.0) && near(pitch(), -0.6), "the recording's turn: {} {}", yaw(), pitch());
    t.h.play.native = 0;
    putf(CAM + 0x1a4, 7.0);
    t.frame(0, 0);
    assert!(near(yaw(), 7.0), "recorded off: the camera left alone");
    assert_eq!(t.h.ended.len(), 4, "every update recorded");
}

#[test]
fn the_maths_match_the_c() {
    // (float)((-dx) * (0.1 * sens)), f64 product then one rounding to f32)
    assert_eq!(turn(10, 4, 1.0, false, false), ((10.0 * 0.1f64) as f32, (4.0 * 0.1f64) as f32));
    assert_eq!(turn(3, -7, 1.7, true, true), ((-3.0 * (0.1 * 1.7f64)) as f32, (7.0 * (0.1 * 1.7f64)) as f32));
    assert_eq!(turn(i32::MIN, 0, 1.0, true, false).0, (f64::from(i32::MIN) * 0.1) as f32);
    // remainderf(x, 360): the nearest multiple, ties to even
    for (x, r) in [
        (0.0f32, 0.0f32),
        (179.5, 179.5),
        (-189.5, 170.5),
        (189.5, -170.5),
        (180.0, 180.0),
        (-180.0, -180.0),
        (540.0, -180.0),
        (-540.0, 180.0),
        (900.0, 180.0),
        (720.0, 0.0),
        (1.0e9, -80.0),
    ] {
        assert_eq!(remainder360(x), r, "remainderf({x}, 360)");
    }
    assert_eq!(remainder360(-0.0).to_bits(), (-0.0f32).to_bits());
    assert!(remainder360(f32::INFINITY).is_nan() && remainder360(f32::NAN).is_nan());
    assert!(remainder360(f32::MAX).abs() <= 180.0);
    // the pitch within the limits; a NaN limit keeps none; a NaN pitch stays NaN
    assert_eq!(apply(0.0, 80.0, 0.0, 20.0, -85.0, 89.0), (0.0, 89.0));
    assert_eq!(apply(0.0, -80.0, 0.0, -20.0, -85.0, 89.0), (0.0, -85.0));
    assert_eq!(apply(10.0, 0.0, 30.0, 0.0, -85.0, 89.0), (-20.0, 0.0));
    assert_eq!(apply(0.0, 100.0, 0.0, 0.0, f32::NAN, f32::NAN).1, 100.0);
    assert!(apply(0.0, f32::NAN, 0.0, 0.0, -85.0, 89.0).1.is_nan());
}
