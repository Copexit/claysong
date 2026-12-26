//! `claysong/input` (input.c, services_input.c): actions on a keybind setting's key or controller chord, the
//! player's controller as the game last read it, presses held for the game, rumble, the mouse's movement captured,
//! and the filter `input.pad.intercept`, whose draft is what the game reads until the next frame.
//!
//! Everything runs on the main thread at the acquire phase. With no mod holding an input permission and none of these
//! in use, the frame's step looks at the running mods' grants and returns: the game reads its controller as it always
//! did. An action, a capture and a press are a mod's own; its stop takes them back (the journal's live effects).

use std::collections::{BTreeMap, BTreeSet};

use game_sites::MainThread;

use crate::bindings::{
    ActionApi, ActionEvent, ActionOptions, EventId, FilterId, HandleType, InputApi, InputPadApi, InputPointerApi,
    PadButton, PadButtons, PadDevice, PadGyro, PadState, Permission, PointerCaptureApi, PointerMoved, PressOptions,
    RumbleOptions, Stick, Vec3,
};
use crate::call::{CallCx, ModId};
use crate::error::{ApiError, ApiResult, ErrorClass};
use crate::journal::LiveKey;
use crate::script::ScriptHost;
use crate::value::{FromValue, Handle, ToValue};

use super::Services;
use super::slots::Slots;

/// Actions of all mods at once.
pub const ACTIONS: usize = 64;
/// Actions of one mod at once.
pub const ACTIONS_A_MOD: usize = 16;
/// Presses held at once, all mods together.
pub const PRESS_RECORDS: usize = 256;
/// `input.press` calls of one mod in one frame.
pub const PRESSES_A_FRAME: u32 = 64;
/// Rumbles of one mod in one second (more are dropped, not refused).
pub const RUMBLES_A_SECOND: u32 = 10;

struct Action {
    key: String,
    chord: u32,
    consume: bool,
    held: bool,
    by_pad: bool,
    /// Its key or chord held from while the input was not the game's: no press until let go.
    wait_up: bool,
    pressed_once: bool,
    /// Its key or chord held at the last step, taken or not (a press while taken: its edge).
    down: bool,
    setting: String,
    live: LiveKey,
}

struct Press {
    owner: ModId,
    button: game_core::pad::Button,
    until: i64,
}

#[derive(Default)]
struct Count {
    frame: i64,
    presses: u32,
    second: i64,
    rumbles: u32,
}

/// The controller as the API reads it: buttons in `PadButton`'s order, sticks -1 to 1, and what a filter cannot change
/// (the kind of controller, its motion).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct ApiPad {
    connected: bool,
    buttons: u32,
    stick: [f32; 4],
    device: game_core::pad::Device,
    motion: Option<game_core::pad::Motion>,
}

/// The input service's state.
pub(crate) struct InputService {
    actions: Slots<Action>,
    captures: Slots<LiveKey>,
    presses: Vec<Press>,
    counts: BTreeMap<ModId, Count>,
    pad_watching: bool,
    camera_watching: bool,
    published: bool,
    pointer_on: bool,
    pad_frame: i64,
    pad_now: Option<ApiPad>,
    rumble: Option<(ModId, i64)>,
    /// The mods with a window of their own open (the UI's), which a pointer capture needs.
    pub(crate) windows: BTreeSet<ModId>,
}

impl Default for InputService {
    fn default() -> Self {
        Self {
            actions: Slots::new(HandleType::Action, ACTIONS),
            captures: Slots::new(HandleType::PointerCapture, ACTIONS),
            presses: Vec::new(),
            counts: BTreeMap::new(),
            pad_watching: false,
            camera_watching: false,
            published: false,
            pointer_on: false,
            pad_frame: -1,
            pad_now: None,
            rumble: None,
            windows: BTreeSet::new(),
        }
    }
}

const PAD_BUTTONS: [PadButton; 16] = [
    PadButton::A,
    PadButton::B,
    PadButton::X,
    PadButton::Y,
    PadButton::L,
    PadButton::R,
    PadButton::Zl,
    PadButton::Zr,
    PadButton::Plus,
    PadButton::Minus,
    PadButton::Ls,
    PadButton::Rs,
    PadButton::DpadLeft,
    PadButton::DpadUp,
    PadButton::DpadRight,
    PadButton::DpadDown,
];

fn button_index(b: PadButton) -> u32 {
    PAD_BUTTONS.iter().position(|x| *x == b).map_or(0, |i| i as u32)
}

/// A chord's buttons by `PadButton`'s names (any case), joined with `+`; `None` when a name is not one.
fn parse_chord(text: &str) -> Option<u32> {
    crate::manifest::setting::pad_chord(text)
}

fn buttons_record(b: u32) -> PadButtons {
    let on = |i: u32| b >> i & 1 != 0;
    PadButtons {
        a: on(0),
        b: on(1),
        x: on(2),
        y: on(3),
        l: on(4),
        r: on(5),
        zl: on(6),
        zr: on(7),
        plus: on(8),
        minus: on(9),
        ls: on(10),
        rs: on(11),
        dpad_left: on(12),
        dpad_up: on(13),
        dpad_right: on(14),
        dpad_down: on(15),
    }
}

fn buttons_bits(p: &PadButtons) -> u32 {
    let all = [
        p.a,
        p.b,
        p.x,
        p.y,
        p.l,
        p.r,
        p.zl,
        p.zr,
        p.plus,
        p.minus,
        p.ls,
        p.rs,
        p.dpad_left,
        p.dpad_up,
        p.dpad_right,
        p.dpad_down,
    ];
    all.iter().enumerate().fold(0, |acc, (i, on)| if *on { acc | 1 << i } else { acc })
}

fn device_of(d: game_core::pad::Device) -> PadDevice {
    match d {
        game_core::pad::Device::Switch => PadDevice::Console,
        game_core::pad::Device::Xbox => PadDevice::Xbox,
        game_core::pad::Device::Ps4 => PadDevice::Ps4,
        game_core::pad::Device::Ps5 => PadDevice::Ps5,
        game_core::pad::Device::SteamDeck => PadDevice::SteamDeck,
        game_core::pad::Device::Keyboard => PadDevice::Keyboard,
    }
}

/// The host's motion as the API's: turns a second as degrees a second; a reading that is no number, none.
fn gyro_of(m: &game_core::pad::Motion) -> Option<PadGyro> {
    let v = |a: [f32; 3], scale: f64| Vec3 {
        x: f64::from(a[0]) * scale,
        y: f64::from(a[1]) * scale,
        z: f64::from(a[2]) * scale,
    };
    m.accel
        .iter()
        .chain(&m.gyro)
        .all(|x| x.is_finite())
        .then(|| PadGyro { rate: v(m.gyro, 360.0), accel: v(m.accel, 1.0) })
}

/// The record a mod sees: the controller read (none: not watched, or not read yet: nothing held, and the kind of
/// controller asked of the host).
fn state_of(frame: i64, p: Option<ApiPad>) -> PadState {
    let device = p.map_or_else(game_core::pad::device, |p| p.device);
    let p = p.unwrap_or_default();
    PadState {
        frame,
        connected: p.connected,
        buttons: buttons_record(p.buttons),
        left: Stick { x: f64::from(p.stick[0]), y: f64::from(p.stick[1]) },
        right: Stick { x: f64::from(p.stick[2]), y: f64::from(p.stick[3]) },
        device: device_of(device),
        gyro: p.motion.as_ref().and_then(gyro_of),
    }
}

fn host_pad(p: &ApiPad) -> game_core::pad::Pad {
    game_core::pad::Pad { connected: i32::from(p.connected), buttons: p.buttons, stick: p.stick }
}

impl InputService {
    /// The player's controller in this frame, read once a frame (a torn read keeps the last).
    fn pad_read(&mut self, frame: i64) -> Option<ApiPad> {
        if self.pad_frame != frame {
            self.pad_frame = frame;
            if !self.pad_watching {
                self.pad_now = None;
            } else {
                match game_core::pad::last() {
                    game_core::pad::PadRead::Read(p) => {
                        self.pad_now = Some(ApiPad {
                            connected: p.connected != 0,
                            buttons: p.buttons & 0xffff,
                            stick: p.stick,
                            device: game_core::pad::device(),
                            motion: game_core::pad::motion(),
                        });
                    }
                    game_core::pad::PadRead::NotYet => self.pad_now = None,
                    game_core::pad::PadRead::Torn => {}
                }
            }
        }
        self.pad_now
    }

    /// The buttons the actions keep from the game: a consuming action's chord while the chord holds it.
    fn consumed(&self) -> u32 {
        self.actions.iter().filter(|(_, _, a)| a.consume && a.held && a.by_pad).fold(0, |c, (_, _, a)| c | a.chord)
    }

    /// A button's end over every mod's presses still held.
    fn press_end(&self, button: game_core::pad::Button, now: i64) -> i64 {
        self.presses.iter().filter(|p| p.button == button && p.until > now).map(|p| p.until).max().unwrap_or(0)
    }
}

impl Services {
    /// A mod's window of its own opened or closed (the UI's): a pointer capture applies only while it is open.
    pub fn set_window_open(&self, id: &ModId, open: bool) {
        let mut i = self.input.borrow_mut();
        if open {
            i.windows.insert(id.clone())
        } else {
            i.windows.remove(id)
        };
    }

    fn input_settle(&mut self, filters: usize) {
        // (a camera rig looking by the right stick reads the controller too, and a pad filter takes it as its draft:
        // the test runner's holds input.write only while its setup subscribes)
        let want_pad = filters > 0
            || self.held_by_any_p(Permission::InputRead)
            || self.held_by_any_p(Permission::InputWrite)
            || self.camera.get_mut().wants_stick();
        // (the UI's world roots and placed sounds use the view too)
        let want_camera = [Permission::StateRead, Permission::CameraWrite, Permission::UiHud, Permission::Audio]
            .into_iter()
            .any(|p| self.held_by_any_p(p));
        let i = self.input.get_mut();
        if want_pad != i.pad_watching {
            game_core::pad::watch(want_pad);
            i.pad_watching = want_pad;
            i.pad_frame = -1;
            i.pad_now = None;
        }
        if want_camera != i.camera_watching {
            game_core::camera::watch(want_camera);
            i.camera_watching = want_camera;
        }
        // (nothing of a mod's left: the game reads the controller as it always did, and its mouse look has the mouse)
        if i.published && filters == 0 && i.consumed() == 0 {
            game_core::pad::set(None, 0);
            i.published = false;
        }
        if i.pointer_on && i.captures.len() == 0 {
            game_core::pad::pointer_hold(false);
            i.pointer_on = false;
        }
    }

    /// The input's frame, after `update`: actions' pressed and released, the pointer's moves, then the filters on a
    /// draft of the controller.
    pub(crate) fn input_step(&mut self, main: &MainThread, scripts: &mut dyn ScriptHost) {
        // (the host's key presses taken every frame, actions or none: a press is never kept for an action made later)
        let presses = host_sys::input::key_take_presses();
        let filters = scripts.filter_subscribed(FilterId::InputPadIntercept as u16);
        self.input_settle(filters);
        self.hud_step(main);
        let frame = self.frame_no();
        let (live, pad) = {
            let i = self.input.get_mut();
            (i.actions.len() + i.captures.len(), i.pad_read(frame))
        };
        // (a camera rig looking by the right stick turns by the player's own, before any filter)
        let stick = pad.filter(|p| p.connected).map(|p| [p.stick[2], p.stick[3]]);
        self.camera.get_mut().turn_step(stick, host_sys::time::now_ns());
        // (a colliding rig's ray answered and the next asked)
        self.camera.get_mut().collide_step(main, frame);
        // (an actor a rig follows gone: the game's view)
        self.camera.get_mut().follow_step(main);
        if live == 0 && filters == 0 {
            return;
        }
        let buttons = pad.map_or(0, |p| p.buttons);
        let taken = host_sys::input::input_taken();
        // (Shift+F8 reloads every folder mod: an action on F8 is not held while Shift is)
        let shift = host_sys::input::key_down("Shift") == Some(true);
        let mut fired: Vec<(EventId, Handle)> = Vec::new();
        let mut close_on: Vec<(ModId, String)> = Vec::new();
        for (h, owner, a) in self.input.get_mut().actions.iter_mut() {
            // (taken: a press of its key or chord goes to the UI thread, which closes the mod's focused Window if
            // that Window's closeOn names this action; the action itself waits until it is let go. The key read as
            // it is (key_held: key_down reads every key up while the input is taken), and a press latched by the host
            // (a tap between two frames, the control bridge's) counts as one)
            let f8_shifted = a.key == "F8" && shift;
            let tapped = !a.key.is_empty() && presses.has(&a.key) && !f8_shifted;
            let held_key = !a.key.is_empty() && host_sys::input::key_held(&a.key) == Some(true) && !f8_shifted;
            let down = held_key || (a.chord != 0 && buttons & a.chord == a.chord);
            if (tapped || held_key) && !a.down {
                host_sys::log::info(&format!(
                    "mods: {owner}: action {}'s key {} seen (a tap {tapped}, held {held_key}, the input taken {taken}; \
                     the action held {}, waiting for a let-go {})",
                    a.setting, a.key, a.held, a.wait_up
                ));
            }
            if taken && ((down && !a.down) || (tapped && !a.down)) {
                host_sys::log::info(&format!(
                    "mods: {owner}: action {} pressed while the input is taken: its window's closeOn asked",
                    a.setting
                ));
                close_on.push((owner.clone(), a.setting.clone()));
            }
            a.down = down;
            let by_key = !taken && held_key;
            let by_pad = !taken && a.chord != 0 && buttons & a.chord == a.chord;
            // (only a key or chord held while taken waits for its let-go: a scripted run's unfocused window reads
            // taken at every frame no bridge key is held, and an action whose key was up all that while fires at once)
            if taken && down {
                a.wait_up = true;
            } else if !taken && a.wait_up && !by_key && !by_pad {
                a.wait_up = false;
            }
            a.by_pad = by_pad && !a.wait_up;
            let held = (by_key && !a.wait_up) || a.by_pad;
            // (a tap no frame saw held: pressed and released at once, both this frame)
            if !taken && tapped && !held && !a.held && !a.wait_up {
                log_first(a, owner, true);
                fired.push((EventId::ActionPressed, h));
                fired.push((EventId::ActionReleased, h));
                continue;
            }
            if held == a.held {
                continue;
            }
            a.held = held;
            if held {
                log_first(a, owner, by_key);
            }
            fired.push((if held { EventId::ActionPressed } else { EventId::ActionReleased }, h));
        }
        for (id, action) in close_on {
            self.ui_close_on(&id, &action);
        }
        for (ev, h) in fired {
            scripts.fire_handle(main, self, ev as u16, h, &ActionEvent { frame }.to_value());
        }
        // (the pointer: only for a mod with an open window or the camera; the game's mouse look leaves it meanwhile)
        let holder = self.claims.get_mut().holder("camera").map(ModId::new);
        let capture = {
            let i = self.input.get_mut();
            i.captures.iter().find(|(_, o, _)| i.windows.contains(*o) || holder.as_ref() == Some(*o)).map(|(h, _, _)| h)
        };
        if let Some(h) = capture
            && let Some((dx, dy)) = host_sys::input::pointer_take()
            && (dx != 0.0 || dy != 0.0)
        {
            scripts.fire_handle(
                main,
                self,
                EventId::PointerCaptureMoved as u16,
                h,
                &PointerMoved { frame, dx, dy }.to_value(),
            );
        }
        {
            let i = self.input.get_mut();
            if capture.is_some() != i.pointer_on {
                game_core::pad::pointer_hold(capture.is_some());
                i.pointer_on = capture.is_some();
            }
        }
        // (the filters, on a draft of the player's controller; what they leave the game reads until the next frame)
        let consume = self.input.get_mut().consumed();
        if filters > 0
            && let Some(p) = pad
        {
            let draft = state_of(frame, Some(p));
            let out = match scripts.filter(main, self, FilterId::InputPadIntercept as u16, draft.to_value()) {
                Some(v) => match PadState::from_value(&v, "the draft") {
                    Ok(d) => ApiPad {
                        connected: true,
                        buttons: buttons_bits(&d.buttons),
                        stick: [d.left.x as f32, d.left.y as f32, d.right.x as f32, d.right.y as f32],
                        ..p
                    },
                    Err(_) => p,
                },
                // (cancelled: no button, the sticks at rest, the controller still there)
                None => ApiPad { buttons: 0, stick: [0.0; 4], ..p },
            };
            // (a filter's mod stopped in this round: what it left is not the game's)
            let still = scripts.filter_subscribed(FilterId::InputPadIntercept as u16) > 0;
            let i = self.input.get_mut();
            if still {
                game_core::pad::set(Some(&host_pad(&out)), consume);
                i.published = true;
            } else if consume != 0 || i.published {
                game_core::pad::set(None, consume);
                i.published = consume != 0;
            }
        } else {
            let i = self.input.get_mut();
            if consume != 0 {
                game_core::pad::set(None, consume);
                i.published = true;
            } else if i.published {
                game_core::pad::set(None, 0);
                i.published = false;
            }
        }
    }

    fn action_drop(&self, id: &ModId, h: Handle) -> Option<LiveKey> {
        self.input.borrow_mut().actions.remove(id, h).map(|a| a.live)
    }

    fn capture_drop(&self, id: &ModId, h: Handle) -> Option<LiveKey> {
        self.input.borrow_mut().captures.remove(id, h)
    }

    /// A stopped mod's presses taken back (each button held until the other mods' end) and its rumble ended.
    pub(crate) fn input_gone(&self, id: &ModId) {
        let mut i = self.input.borrow_mut();
        i.counts.remove(id);
        let now = host_sys::time::now_ns();
        let mut touched = Vec::new();
        i.presses.retain(|p| {
            if &p.owner == id {
                if p.until > now && !touched.contains(&p.button) {
                    touched.push(p.button);
                }
                false
            } else {
                true
            }
        });
        for b in touched {
            game_core::pad::press_set(b, i.press_end(b, now));
        }
        if i.rumble.as_ref().is_some_and(|(m, _)| m == id) {
            if i.rumble.as_ref().is_some_and(|(_, until)| now < *until) {
                host_sys::input::rumble(0.0, 0);
            }
            i.rumble = None;
        }
    }
}

impl InputApi for Services {
    fn action(&self, cx: &mut CallCx<'_>, setting: &str, options: &ActionOptions) -> ApiResult<Handle> {
        let main = cx.main()?;
        let m = self.manifest_of(cx)?;
        let id = cx.mod_id.clone();
        let found = self.settings.borrow().keybind(&self.storage.borrow(), id.as_str(), &m, setting);
        let (key, pad) = match found {
            Ok(Some(kp)) => kp,
            Ok(None) => {
                return Err(ApiError::new(
                    ErrorClass::UnknownName,
                    format!("no setting {setting:?} in mod.toml's \"settings\""),
                ));
            }
            Err(crate::settings::NotKeybind) => {
                return Err(ApiError::argument(format!(
                    "the setting {setting:?} is not a keybind (its \"type\" is not \"keybind\")"
                )));
            }
        };
        let (key, pad) = (key.unwrap_or_default(), pad.unwrap_or_default());
        let chord = if pad.is_empty() {
            0
        } else {
            parse_chord(&pad).ok_or_else(|| {
                ApiError::argument(format!(
                    "the setting {setting:?}'s \"pad\" is {pad:?}: PadButton names joined with +, such as \"l+r\""
                ))
            })?
        };
        let consume = options.consume == Some(true);
        if consume && !self.holds_p(&id, Permission::InputWrite) {
            return Err(ApiError::permission("input.write").with_field(0, "input.write"));
        }
        let h = {
            let mut i = self.input.borrow_mut();
            if i.actions.count_of(&id) >= ACTIONS_A_MOD {
                return Err(ApiError::limit(format!("a mod may have {ACTIONS_A_MOD} actions at once")));
            }
            let a = Action {
                key: key.clone(),
                chord,
                consume,
                held: false,
                by_pad: false,
                wait_up: false,
                pressed_once: false,
                down: false,
                setting: setting.to_owned(),
                live: LiveKey::default(),
            };
            i.actions
                .insert(&id, a)
                .ok_or_else(|| ApiError::limit(format!("the mods have {ACTIONS} actions at once already")))?
        };
        match (key.is_empty(), pad.is_empty()) {
            (false, false) => host_sys::log::info(&format!("mods: {id}: action {setting} on key {key} and pad {pad}")),
            (false, true) => host_sys::log::info(&format!("mods: {id}: action {setting} on key {key}")),
            (true, false) => host_sys::log::info(&format!("mods: {id}: action {setting} on pad {pad}")),
            (true, true) => {
                host_sys::log::info(&format!("mods: {id}: action {setting} on no key and no pad: nothing holds it"))
            }
        }
        if !key.is_empty() && host_sys::input::key_down(&key).is_none() {
            host_sys::log::warn(&format!(
                "mod runtime: {id}: the action {setting:?}'s key {key:?} is not a key Claysong knows: only its controller buttons hold it"
            ));
        }
        let owner = id.clone();
        let live = self.live_add(main, &id, format!("the action {setting}"), move |s, _| {
            s.action_drop(&owner, h);
        });
        if let Some(a) = self.input.borrow_mut().actions.get_mut(&id, h) {
            a.live = live;
        }
        Ok(h)
    }

    fn press(&self, cx: &mut CallCx<'_>, button: PadButton, options: &PressOptions) -> ApiResult<()> {
        let seconds = options.seconds.unwrap_or(0.1);
        if !(0.01..=60.0).contains(&seconds) {
            return Err(ApiError::argument(format!("seconds is from 0.01 to 60, given {seconds}")));
        }
        let frame = self.frame_no();
        let mut i = self.input.borrow_mut();
        let c = i.counts.entry(cx.mod_id.clone()).or_default();
        if c.frame != frame {
            c.frame = frame;
            c.presses = 0;
        }
        c.presses += 1;
        if c.presses > PRESSES_A_FRAME {
            return Err(ApiError::limit(format!("a mod may press {PRESSES_A_FRAME} times a frame")));
        }
        let now = host_sys::time::now_ns();
        let until = now + (seconds * 1e9) as i64;
        i.presses.retain(|p| p.until > now);
        if i.presses.len() >= PRESS_RECORDS {
            return Err(ApiError::limit(format!("the mods hold {PRESS_RECORDS} presses at once already")));
        }
        let Some(b) = game_core::pad::Button::from_index(button_index(button)) else { return Ok(()) };
        i.presses.push(Press { owner: cx.mod_id.clone(), button: b, until });
        game_core::pad::press(b, until);
        Ok(())
    }

    fn rumble(&self, cx: &mut CallCx<'_>, options: &RumbleOptions) -> ApiResult<()> {
        let strength = options.strength.unwrap_or(0.5);
        let seconds = options.seconds.unwrap_or(0.2);
        if !(0.0..=1.0).contains(&strength) {
            return Err(ApiError::argument(format!("strength is from 0 to 1, given {strength}")));
        }
        if !(0.01..=2.0).contains(&seconds) {
            return Err(ApiError::argument(format!("seconds is from 0.01 to 2, given {seconds}")));
        }
        let now = host_sys::time::now_ns();
        let mut i = self.input.borrow_mut();
        let c = i.counts.entry(cx.mod_id.clone()).or_default();
        if c.second != now / 1_000_000_000 {
            c.second = now / 1_000_000_000;
            c.rumbles = 0;
        }
        c.rumbles += 1;
        if c.rumbles > RUMBLES_A_SECOND {
            return Ok(()); // (dropped, not refused: the guide says so)
        }
        i.rumble = Some((cx.mod_id.clone(), now + (seconds * 1e9) as i64));
        host_sys::input::rumble(strength, (seconds * 1000.0) as i32);
        Ok(())
    }
}

impl InputPadApi for Services {
    fn state(&self, _cx: &mut CallCx<'_>) -> ApiResult<PadState> {
        let frame = self.frame_no();
        let p = self.input.borrow_mut().pad_read(frame);
        Ok(state_of(frame, p))
    }
}

impl InputPointerApi for Services {
    fn capture(&self, cx: &mut CallCx<'_>) -> ApiResult<Handle> {
        let main = cx.main()?;
        let id = cx.mod_id.clone();
        let h = {
            let mut i = self.input.borrow_mut();
            if i.captures.count_of(&id) > 0 {
                return Err(ApiError::context("the mod has a pointer capture already: release it first"));
            }
            i.captures
                .insert(&id, LiveKey::default())
                .ok_or_else(|| ApiError::limit(format!("the mods have {ACTIONS} pointer captures at once already")))?
        };
        let owner = id.clone();
        let live = self.live_add(main, &id, "a pointer capture".into(), move |s, _| {
            s.capture_drop(&owner, h);
        });
        if let Some(k) = self.input.borrow_mut().captures.get_mut(&id, h) {
            *k = live;
        }
        Ok(h)
    }
}

impl ActionApi for Services {
    fn held(&self, cx: &mut CallCx<'_>, this: Handle) -> ApiResult<bool> {
        self.input.borrow().actions.get(cx.mod_id, this).map(|a| a.held).ok_or_else(|| ApiError::stale("action"))
    }

    fn release(&self, cx: &mut CallCx<'_>, this: Handle) -> ApiResult<()> {
        if let Some(k) = self.action_drop(cx.mod_id, this) {
            self.live_end(k);
        }
        Ok(())
    }
}

impl PointerCaptureApi for Services {
    fn release(&self, cx: &mut CallCx<'_>, this: Handle) -> ApiResult<()> {
        if let Some(k) = self.capture_drop(cx.mod_id, this) {
            self.live_end(k);
        }
        Ok(())
    }
}

/// The action's first press this run, said once.
fn log_first(a: &mut Action, owner: &ModId, by_key: bool) {
    if a.pressed_once {
        return;
    }
    a.pressed_once = true;
    host_sys::log::info(&format!(
        "mods: {owner}: action {} pressed, its first time (by {})",
        a.setting,
        if by_key { format!("key {}", a.key) } else { "its pad chord".into() }
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chords_read_button_names_in_any_case() {
        assert_eq!(parse_chord("l+R"), Some(1 << 4 | 1 << 5));
        assert_eq!(parse_chord("dpadUp"), Some(1 << 13));
        assert_eq!(parse_chord("l+"), None);
        assert_eq!(parse_chord("q"), None);
    }

    #[test]
    fn buttons_round_trip_through_the_record() {
        let b = 0b1010_0000_0000_0101;
        assert_eq!(buttons_bits(&buttons_record(b)), b);
    }
    fn services() -> Services {
        host_sys::fake::reset();
        Services::for_tests(std::sync::Arc::new(crate::disk::MemDisk::new()))
    }

    #[test]
    fn the_players_pad_is_read_in_the_apis_order_and_a_torn_read_keeps_the_last() {
        use host_sys::fake;
        let s = services();
        let mut i = s.input.borrow_mut();
        assert_eq!(i.pad_read(1), None, "not watched: none");
        i.pad_watching = true;
        // (the host's record: L is the HID's bit 6, the left stick's press its bit 4)
        fake::set_pad(Some(host_sys::ffi::HosPad { connected: 1, buttons: 1 << 6 | 1 << 4, stick: [0, 32767, 0, 0] }));
        let p = i.pad_read(2).expect("a read");
        assert!(p.connected);
        assert_eq!(p.buttons, 1 << 4 | 1 << 10, "L (API 4) and the left stick's press (API 10)");
        assert_eq!(p.buttons, 1 << button_index(PadButton::L) | 1 << button_index(PadButton::Ls));
        assert_eq!(p.stick, [0.0, 1.0, 0.0, 0.0]);
        fake::set_pad(None);
        assert_eq!(i.pad_read(2), Some(p), "read once a frame");
        fake::set_pad_torn(true);
        assert_eq!(i.pad_read(3), Some(p), "torn: the last kept");
        fake::set_pad_torn(false);
        assert_eq!(i.pad_read(4), None, "none since watching began");
    }

    #[test]
    fn the_state_has_the_kind_of_controller_and_its_motion_in_degrees() {
        use host_sys::fake;
        let s = services();
        let mut i = s.input.borrow_mut();
        // (not watched: no read, the kind still asked of the host; host 5 is the keyboard)
        fake::set_pad_device(5);
        let st = state_of(1, i.pad_read(1));
        assert_eq!((st.device, st.gyro), (PadDevice::Keyboard, None));
        i.pad_watching = true;
        fake::set_pad(Some(host_sys::ffi::HosPad { connected: 1, buttons: 0, stick: [0; 4] }));
        fake::set_pad_device(3);
        fake::set_pad_motion(Some(game_core::pad::Motion { accel: [0.0, 0.0, -1.0], gyro: [0.5, -0.25, 0.0] }));
        let st = state_of(2, i.pad_read(2));
        assert_eq!(st.device, PadDevice::Ps5);
        let g = st.gyro.expect("motion");
        assert_eq!((g.rate.x, g.rate.y, g.rate.z), (180.0, -90.0, 0.0), "turns a second as degrees");
        assert_eq!((g.accel.x, g.accel.y, g.accel.z), (0.0, 0.0, -1.0), "G as it is");
        // (a controller lying still, and a reading that is no number: none)
        fake::set_pad_motion(None);
        assert_eq!(state_of(3, i.pad_read(3)).gyro, None);
        fake::set_pad_motion(Some(game_core::pad::Motion { accel: [f32::NAN; 3], gyro: [0.0; 3] }));
        assert_eq!(state_of(4, i.pad_read(4)).gyro, None);
        // (every kind by the host's number, an unknown one the keyboard)
        let kinds = [0, 1, 2, 3, 4, 5, 9].map(|n| device_of(game_core::pad::Device::from_host(n)));
        assert_eq!(
            kinds,
            [
                PadDevice::Console,
                PadDevice::Xbox,
                PadDevice::Ps4,
                PadDevice::Ps5,
                PadDevice::SteamDeck,
                PadDevice::Keyboard,
                PadDevice::Keyboard
            ]
        );
    }

    #[test]
    fn a_filter_cannot_change_the_kind_of_controller_or_its_motion() {
        let spec = crate::bindings::FILTERS
            .iter()
            .find(|f| matches!(f.id, FilterId::InputPadIntercept))
            .expect("the pad's filter");
        assert_eq!(spec.readonly, ["frame", "connected", "device", "gyro"]);
    }

    #[test]
    fn a_stopped_mods_presses_are_let_go_to_the_others_end_and_its_rumble_ended() {
        use game_core::pad::Button;
        use host_sys::fake;
        let s = services();
        fake::set_now(1_000);
        let (a, b) = (ModId::new("a"), ModId::new("b"));
        {
            let mut i = s.input.borrow_mut();
            for (owner, button, until) in [(&a, Button::L, 5_000), (&b, Button::L, 3_000), (&a, Button::A, 4_000)] {
                i.presses.push(Press { owner: owner.clone(), button, until });
                game_core::pad::press(button, until);
            }
            i.rumble = Some((a.clone(), 2_000));
        }
        // (the host's presses by the HID's bits: A 0, L 6)
        assert_eq!(fake::pad_presses()[6], 5_000);
        assert_eq!(fake::pad_presses()[0], 4_000);
        s.input_gone(&a);
        assert_eq!(fake::pad_presses()[6], 3_000, "L held to b's end");
        assert_eq!(fake::pad_presses()[0], 0, "A let go");
        assert_eq!(fake::rumbles(), vec![(0.0, 0)], "its rumble ended");
        let i = s.input.borrow();
        assert_eq!(i.presses.len(), 1);
        assert!(i.rumble.is_none());
    }

    /// The engine's side of an action's frame: the handles' events fired, in order.
    #[derive(Default)]
    struct Fired(Vec<(u16, Handle)>);

    impl ScriptHost for Fired {
        fn start(
            &mut self,
            _: &MainThread,
            _: &mut Services,
            _: &crate::script::ScriptMod,
        ) -> Result<(), crate::script::StartError> {
            Ok(())
        }
        fn frame_begin(&mut self, _: &MainThread, _: u64) {}
        fn fire(&mut self, _: &MainThread, _: &mut Services, _: u16, _: &crate::value::Value, _: Option<&ModId>) {}
        fn settle(&mut self, _: &MainThread, _: &mut Services) {}
        fn frame_end(&mut self, _: &MainThread) {}
        fn stop(&mut self, _: &MainThread, _: &ModId, _: &str) {}
        fn reap(&mut self, _: &MainThread) -> Vec<(ModId, crate::script::Stop)> {
            Vec::new()
        }
        fn fire_handle(
            &mut self,
            _: &MainThread,
            _: &mut Services,
            event: u16,
            handle: Handle,
            _: &crate::value::Value,
        ) {
            self.0.push((event, handle));
        }
    }

    #[test]
    fn a_key_pressed_after_the_input_was_taken_with_the_key_up_fires_its_action() {
        // (a scripted run's window has no focus: the input reads taken at every frame the control bridge holds no key,
        // so the action's key, up all that while, must not wait for a let-go when the bridge presses it)
        use host_sys::fake;
        let main = MainThread::for_tests();
        let mut s = services();
        let h = s
            .input
            .get_mut()
            .actions
            .insert(
                &ModId::new("system/mod-inspector"),
                Action {
                    key: "F8".into(),
                    chord: 0,
                    consume: false,
                    held: false,
                    by_pad: false,
                    wait_up: false,
                    pressed_once: false,
                    down: false,
                    setting: "open".into(),
                    live: LiveKey::default(),
                },
            )
            .expect("an action");
        let mut e = Fired::default();
        fake::set_key("F8", false);
        fake::set_input_taken(true);
        s.input_step(&main, &mut e);
        s.input_step(&main, &mut e);
        assert!(e.0.is_empty());
        // (the bridge presses F8: held, a tap latched, the input the game's while it is held)
        fake::set_input_taken(false);
        fake::set_key("F8", true);
        fake::tap_key("F8");
        s.input_step(&main, &mut e);
        assert_eq!(e.0, [(EventId::ActionPressed as u16, h)], "pressed");
        fake::set_key("F8", false);
        fake::set_input_taken(true);
        s.input_step(&main, &mut e);
        assert_eq!(e.0.len(), 2, "let go");
        // (a key held while the input was taken still waits for its let-go)
        fake::set_key("F8", true);
        s.input_step(&main, &mut e);
        fake::set_input_taken(false);
        s.input_step(&main, &mut e);
        assert_eq!(e.0.len(), 2, "held from while taken: no press");
        fake::set_key("F8", false);
        s.input_step(&main, &mut e);
        fake::set_key("F8", true);
        s.input_step(&main, &mut e);
        assert_eq!(e.0.len(), 3, "pressed again after its let-go");
    }

    /// An action on `key` of `owner`, as `input.action` makes one.
    fn action_on(s: &mut Services, owner: &str, setting: &str, key: &str) -> Handle {
        s.input
            .get_mut()
            .actions
            .insert(
                &ModId::new(owner),
                Action {
                    key: key.into(),
                    chord: 0,
                    consume: false,
                    held: false,
                    by_pad: false,
                    wait_up: false,
                    pressed_once: false,
                    down: false,
                    setting: setting.into(),
                    live: LiveKey::default(),
                },
            )
            .expect("an action")
    }

    #[test]
    fn a_press_from_before_an_action_was_made_does_not_fire_it() {
        // (an F typed minutes ago, into a text field, with no action on it: the host's latch must not keep it)
        use host_sys::fake;
        let main = MainThread::for_tests();
        let mut s = services();
        let mut e = Fired::default();
        fake::tap_key("F");
        s.input_step(&main, &mut e);
        s.input_step(&main, &mut e);
        action_on(&mut s, "a/b", "go", "F");
        s.input_step(&main, &mut e);
        assert!(e.0.is_empty(), "no press of its own: {:?}", e.0);
    }

    #[test]
    fn one_press_of_a_key_fires_every_action_on_it() {
        use host_sys::fake;
        let main = MainThread::for_tests();
        let mut s = services();
        let a = action_on(&mut s, "a/one", "go", "F");
        let b = action_on(&mut s, "a/two", "go", "F");
        let mut e = Fired::default();
        fake::tap_key("F");
        s.input_step(&main, &mut e);
        let pressed = EventId::ActionPressed as u16;
        assert!(e.0.contains(&(pressed, a)) && e.0.contains(&(pressed, b)), "both pressed: {:?}", e.0);
    }

    #[test]
    fn another_mods_rumble_is_not_ended() {
        use host_sys::fake;
        let s = services();
        fake::set_now(1_000);
        s.input.borrow_mut().rumble = Some((ModId::new("b"), 2_000));
        s.input_gone(&ModId::new("a"));
        assert!(fake::rumbles().is_empty());
        assert!(s.input.borrow().rumble.is_some());
    }
}
