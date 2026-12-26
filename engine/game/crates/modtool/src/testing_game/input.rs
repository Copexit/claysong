//! The fake game's controller, keyboard and mouse: what the player holds (a test's `game.input.setPad`, `holdKey`,
//! `movePointer`), given to the host's stand-in as the game's own read; and what the game reads after the mods (their
//! filter's replacement, the buttons they consume, their presses), the presses and the rumbles the mods asked for.

use host_sys::ffi::HosPad;
use host_sys::input::{Pad, api_from_hid, hid_from_api};
use serde_json::{Value as J, json};

/// The buttons' names in the API's order (`PadButton`).
pub const BUTTONS: [&str; 16] = [
    "a",
    "b",
    "x",
    "y",
    "l",
    "r",
    "zl",
    "zr",
    "plus",
    "minus",
    "ls",
    "rs",
    "dpadLeft",
    "dpadUp",
    "dpadRight",
    "dpadDown",
];

/// What the test's player holds, and what the mods asked of the host so far.
#[derive(Debug, Clone)]
pub struct Input {
    /// The pad the player holds.
    pub pad: Pad,
    /// Each button's press end the host was last seen holding (the host's `hos_pad_press`), to tell a new press.
    press_until: [i64; 16],
    /// The presses the mods made: frame, button, seconds.
    pub presses: Vec<J>,
    /// The rumbles taken from the host so far.
    rumbles_seen: usize,
    /// The rumbles the mods asked for: frame, strength, seconds.
    pub rumbles: Vec<J>,
}

impl Default for Input {
    fn default() -> Self {
        Self {
            pad: Pad { connected: 1, buttons: 0, stick: [0.0; 4] },
            press_until: [0; 16],
            presses: Vec::new(),
            rumbles_seen: 0,
            rumbles: Vec::new(),
        }
    }
}

/// An axis as the host keeps it, +-32767.
fn axis(v: f32) -> i32 {
    if v.is_nan() { 0 } else { (v.clamp(-1.0, 1.0) * 32767.0).round() as i32 }
}

/// A host axis as the API's, -1 to 1, rounded as the host's record allows (to 4 places: what a test compares).
fn axis_back(v: i32) -> f64 {
    (f64::from(v) / 32767.0 * 1e4).round() / 1e4
}

impl Input {
    /// What the test sets (`setPad`): each field given changes, the others are kept.
    pub fn set_pad(&mut self, a: &J) {
        if let Some(c) = a.get("connected").and_then(J::as_bool) {
            self.pad.connected = i32::from(c);
        }
        if let Some(b) = a.get("buttons").and_then(J::as_object) {
            for (name, held) in b {
                if let Some(i) = BUTTONS.iter().position(|n| n == name) {
                    if held.as_bool() == Some(true) {
                        self.pad.buttons |= 1 << i;
                    } else {
                        self.pad.buttons &= !(1 << i);
                    }
                }
            }
        }
        for (k, at) in [("left", 0), ("right", 2)] {
            if let Some(s) = a.get(k).filter(|s| s.is_object()) {
                if let Some(x) = s.get("x").and_then(J::as_f64) {
                    self.pad.stick[at] = x as f32;
                }
                if let Some(y) = s.get("y").and_then(J::as_f64) {
                    self.pad.stick[at + 1] = y as f32;
                }
            }
        }
    }

    /// The player's pad as the host's stand-in hands it to the game's read, before the frame.
    pub fn before_frame(&self) {
        host_sys::fake::set_pad(Some(HosPad {
            connected: self.pad.connected,
            buttons: hid_from_api(self.pad.buttons),
            stick: self.pad.stick.map(axis),
        }));
    }

    /// After the frame: the mods' new presses and rumbles noted.
    pub fn after_frame(&mut self, frame: u64) {
        let now = host_sys::time::now_ns();
        let held = host_sys::fake::pad_presses();
        // (the host keeps them by the HID's bits)
        for (api, &bit) in host_sys::input::HID_BITS.iter().enumerate() {
            let until = held[bit as usize];
            if until > self.press_until[api] && until > now {
                self.presses.push(json!({
                    "frame": frame,
                    "button": BUTTONS[api],
                    "seconds": ((until - now) as f64 / 1e6).round() / 1e3,
                }));
            }
            self.press_until[api] = until;
        }
        // A neutral frame releases the reservation even when a test does not inspect gameReads.
        let _ = self.effective_pad();
        let all = host_sys::fake::rumbles();
        for &(strength, ms) in all.iter().skip(self.rumbles_seen) {
            if ms > 0 {
                self.rumbles.push(json!({ "frame": frame, "strength": strength, "seconds": f64::from(ms) / 1e3 }));
            }
        }
        self.rumbles_seen = all.len();
    }

    /// What the game reads now: the player's pad, or a mod's replacement; less the buttons the mods consume; with the
    /// buttons the mods press held.
    fn effective_pad(&self) -> HosPad {
        let player = HosPad {
            connected: self.pad.connected,
            buttons: hid_from_api(self.pad.buttons),
            stick: self.pad.stick.map(axis),
        };
        let (mut pad, consume) = match host_sys::fake::published_pad() {
            Some((replace, consume)) => (replace.unwrap_or(player), consume),
            None => (player, 0),
        };
        pad.buttons &= !consume;
        let now = host_sys::time::now_ns();
        let held = host_sys::fake::pad_presses();
        for &bit in &host_sys::input::HID_BITS {
            if held[bit as usize] > now {
                pad.buttons |= 1 << bit;
            }
        }
        pad.buttons = host_sys::fake::filter_item_use(player.buttons, pad.buttons);
        pad
    }

    /// The pad state after applying the mods and a UI window's capture.
    pub fn game_reads(&self) -> J {
        let mut pad = self.effective_pad();
        // (a UI window with the focus takes the player's input: the game gets no button and the sticks at rest, as
        // with the menu open)
        if host_sys::input::input_taken() {
            pad.buttons = 0;
            pad.stick = [0; 4];
        }
        let api = api_from_hid(pad.buttons);
        let buttons: serde_json::Map<String, J> =
            BUTTONS.iter().enumerate().map(|(i, n)| ((*n).to_owned(), J::Bool(api >> i & 1 != 0))).collect();
        json!({
            "connected": pad.connected != 0,
            "buttons": buttons,
            "left": { "x": axis_back(pad.stick[0]), "y": axis_back(pad.stick[1]) },
            "right": { "x": axis_back(pad.stick[2]), "y": axis_back(pad.stick[3]) },
        })
    }
}
