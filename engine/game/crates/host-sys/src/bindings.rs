//! The controls' inputs, as the host holds them (`host/nn_hid.c`: `hos_binding`, `hos_rebind_control`,
//! `hos_binding_is_default`; `host/prompts.c` `hos_prompts_face`): what the Insert menu's Controls grid reads. A control
//! is its `bind_<name>` setting (`game/mods/controls/mod.toml`), its button the host's number for it (`HOS_SW_*`, then
//! `HOS_KEY_*`: [`NAMES`]' order). The names of the inputs are the old Controls page's (`gpu/vk/vk_menu.cpp` `pad_name`,
//! `key_name`), in English: keys of the menu's translations.

/// The controls by their host number (`HOS_SW_*`, then `HOS_KEY_*`), each its setting's name after `bind_`.
pub const NAMES: [&str; 32] = [
    "a",
    "b",
    "x",
    "y",
    "ls",
    "rs",
    "l",
    "r",
    "zl",
    "zr",
    "plus",
    "minus",
    "left",
    "up",
    "right",
    "down",
    "move_up",
    "move_down",
    "move_left",
    "move_right",
    "cam_up",
    "cam_down",
    "cam_left",
    "cam_right",
    "note_l",
    "note_r",
    "note_a",
    "note_y",
    "note_x",
    "walk",
    "toggle_hud",
    "sprint",
];

/// The controls' names by host number, as the Controls page names them (each its setting's label).
pub const LABELS: [&str; 32] = [
    "A",
    "B",
    "X",
    "Y",
    "Left stick press",
    "Right stick press",
    "L",
    "R",
    "ZL",
    "ZR",
    "Plus",
    "Minus",
    "D-pad left",
    "D-pad up",
    "D-pad right",
    "D-pad down",
    "Move forward",
    "Move back",
    "Move left",
    "Move right",
    "Camera up",
    "Camera down",
    "Camera left",
    "Camera right",
    "ClayFlute note (L)",
    "ClayFlute note (R)",
    "ClayFlute note (A)",
    "ClayFlute note (Y)",
    "ClayFlute note (X)",
    "Walk",
    "Toggle HUD",
    "Sprint",
];

/// Whether a control takes gamepad inputs: all but the stick's and the camera's directions and Walk (keys only).
#[must_use]
pub fn has_pad(button: i32) -> bool {
    (0..32).contains(&button) && !(16..=23).contains(&button) && button != 29
}

/// Whether a control has a Toggle column: the Switch's buttons but Plus and Minus, and Sprint.
#[must_use]
pub fn has_toggle(button: i32) -> bool {
    ((0..16).contains(&button) && button != 10 && button != 11) || button == SPRINT
}

/// Sprint's host number (`HOS_KEY_SPRINT`): its Toggle is on by default, the buttons' off.
pub const SPRINT: i32 = 31;

/// The gamepad's inputs a control can take (`HOS_PAD_N`): 0 to `PAD_N - 1`.
pub const PAD_N: i32 = 21;
/// The first paddle (`HOS_PAD_RPADDLE1`): from it, the inputs are named alike on every controller.
const PADDLE: i32 = 17;
/// The keyboard's prompts (`HOS_PROMPT_KEYBOARD`): no controller of its own.
const PROMPT_KEYBOARD: i32 = 5;

/// A set of inputs (`HOS_BIND_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Set {
    /// The gamepad's (`HOS_BIND_PAD`): a `HOS_PAD_*` code, -1 none.
    Pad = 0,
    /// The keyboard's and the mouse's (`HOS_BIND_KEY`): a Windows key code, 0 none.
    Key = 1,
}
/// `HOS_BIND_SPRINT_AUTO`: Sprint's own input moved off a button it shared (button and slot 0), 0 none.
const SPRINT_AUTO: i32 = 2;

/// The gamepad's inputs by their places (`HOS_PAD_*`), the ones the layout presets bind.
mod pad {
    pub const SOUTH: i32 = 0;
    pub const EAST: i32 = 1;
    pub const WEST: i32 = 2;
    pub const NORTH: i32 = 3;
}
/// The Switch's buttons on a Switch pad's own, in `HOS_SW_*`'s order (`gpu/vk/menu/bindings.cpp` `kPadOwn`).
const PAD_OWN: [i32; 16] = [1, 0, 3, 2, 7, 8, 9, 10, 15, 16, 6, 4, 13, 11, 14, 12];

/// The Layout preset the face buttons' inputs make (#2434: the game's, read back after the host's bindings change):
/// 0 Console, 1 Xbox / PC, 2 Swap Face, 3 Switch 2 Pro (every button the pad's own, the Switch's prompts, a preset
/// other than Console chosen: `now`), 4 Custom. `prompts` the Button prompts setting (1 Switch).
#[must_use]
pub fn detect_pad_layout(prompts: i64, now: i64) -> i64 {
    let f = |b| binding(Set::Pad, b, 0);
    let (a, b, x, y) = (f(0), f(1), f(2), f(3));
    if (a, b, x, y) == (pad::EAST, pad::SOUTH, pad::NORTH, pad::WEST) {
        let own = prompts == 1 && now != 0 && (0..16).all(|i| f(i) == PAD_OWN[i as usize]);
        return if own { 3 } else { 0 };
    }
    if (a, b, x, y) == (pad::SOUTH, pad::EAST, pad::WEST, pad::NORTH) {
        return 1;
    }
    if (a, b, x, y) == (pad::SOUTH, pad::EAST, pad::NORTH, pad::WEST) {
        return 2;
    }
    4
}

/// The controls' lines of the options file as the host holds them (`host/nn_hid.c` `binds_load` reads them):
/// `pad_<name>=<input>[,<second>]` for a control with gamepad inputs, `key_<name>=<first>,<second>` for every one, and
/// `sprint_auto_bind=` when Sprint's own input moved. (The Toggle's `toggle_<name>` is its binding setting's line.)
#[must_use]
pub fn control_lines() -> Vec<(String, String)> {
    let mut out = Vec::new();
    let sprint_auto = sprint_auto();
    if sprint_auto != 0 {
        out.push(("sprint_auto_bind".to_owned(), sprint_auto.to_string()));
    }
    for (i, name) in (0..).zip(NAMES) {
        if (0..16).contains(&i) || (24..=28).contains(&i) || i == 30 || i == SPRINT {
            let second = binding(Set::Pad, i, 1);
            let first = binding(Set::Pad, i, 0);
            let v = if second >= 0 { format!("{first},{second}") } else { first.to_string() };
            out.push((format!("pad_{name}"), v));
        }
        out.push((format!("key_{name}"), format!("{},{}", binding(Set::Key, i, 0), binding(Set::Key, i, 1))));
    }
    out
}

/// `HOS_REBIND_PROBE`: only the conflicts are reported.
const REBIND_PROBE: u64 = 1 << 62;

/// The host number of the control `key` (`bind_jump`'s `jump`), `None` for one that is not a control.
#[must_use]
pub fn button_of(key: &str) -> Option<i32> {
    let name = key.strip_prefix("bind_")?;
    NAMES.iter().position(|n| *n == name).and_then(|i| i32::try_from(i).ok())
}

/// The name of a control's host number, its setting's after `bind_`.
#[must_use]
pub fn name_of(button: i32) -> Option<&'static str> {
    usize::try_from(button).ok().and_then(|i| NAMES.get(i)).copied()
}

/// The input bound to a control's slot (0 or 1): a gamepad's code (-1 none), a key's (0 none).
#[must_use]
pub fn binding(set: Set, button: i32, slot: i32) -> i32 {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: the host's own reader, any value allowed (out of range: none).
        unsafe { ffi::hos_binding(set as i32, button, slot) }
    }
    #[cfg(feature = "fake")]
    {
        fake::with(|f| f.binds.get(&(set as i32, button, slot)).copied()).unwrap_or(match set {
            Set::Pad => -1,
            Set::Key => 0,
        })
    }
}

/// Sprint's moved input (`HOS_BIND_SPRINT_AUTO`), 0 none.
fn sprint_auto() -> i32 {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: the host's own reader, any value allowed.
        unsafe { ffi::hos_binding(SPRINT_AUTO, 0, 0) }
    }
    #[cfg(feature = "fake")]
    {
        fake::with(|f| f.binds.get(&(SPRINT_AUTO, 0, 0)).copied()).unwrap_or(0)
    }
}

/// Whether a control's inputs are its defaults.
#[must_use]
pub fn is_default(button: i32) -> bool {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: the host's own reader, any value allowed.
        unsafe { ffi::hos_binding_is_default(button) != 0 }
    }
    #[cfg(feature = "fake")]
    {
        !fake::with(|f| f.changed.contains(&button))
    }
}

/// The controls (a bit each, by host number) that use `code` already, which binding it to a control's slot would take
/// it from; 0 none (or an input the slot cannot take).
#[must_use]
pub fn conflicts(set: Set, button: i32, slot: i32, code: i32) -> u64 {
    #[cfg(not(feature = "fake"))]
    {
        let mut out = 0u64;
        // SAFETY: out lives for the call; PROBE changes nothing.
        unsafe { ffi::hos_rebind_control(set as i32, button, slot, code, REBIND_PROBE, &raw mut out) };
        out
    }
    #[cfg(feature = "fake")]
    {
        let _ = (REBIND_PROBE, slot);
        fake::with(|f| {
            f.binds
                .iter()
                .filter(|((s, b, _), c)| *s == set as i32 && *b != button && **c == code)
                .fold(0u64, |m, ((_, b, _), _)| {
                    u32::try_from(*b).ok().and_then(|b| 1u64.checked_shl(b)).map_or(m, |bit| m | bit)
                })
        })
    }
}

/// A binding's slots and the values that name them (the Controls grid's): slot 0 and 1 the gamepad's,
/// 2 and 3 the keys, 4 the Toggle.
pub mod slot {
    /// The gamepad's first and second inputs.
    pub const PAD: [u16; 2] = [0, 1];
    /// The first and second keys.
    pub const KEY: [u16; 2] = [2, 3];
    /// The Toggle (a code: 0 off, 1 on).
    pub const TOGGLE: u16 = 4;
    /// Or'd into a value: the question to ask first when another control uses the input.
    pub const ASK: i32 = 1 << 25;
    /// Or'd into a value: the player said Rebind.
    pub const SWAP: i32 = 1 << 24;

    /// The value that binds `code` to `slot` (`None`: clears the slot).
    #[must_use]
    pub fn value(slot: u16, code: Option<u16>) -> i32 {
        (i32::from(slot) << 16) | i32::from(code.unwrap_or(0xFFFF))
    }
}

/// `HOS_REBIND_ONE_KEY`: a key binds that slot alone.
const REBIND_ONE_KEY: u64 = 1 << 61;
/// `HOS_REBIND_SWAP`: each control that used the input gets the slot's old one.
const REBIND_SWAP: u64 = 1 << 63;

/// What a bind did: bound, refused (an input the slot cannot take), or in use by others (nothing changed: ask first).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bound {
    /// Bound.
    Done,
    /// An input this slot cannot take.
    Refused,
    /// Another control uses it: nothing changed.
    Taken,
}

/// `code` bound to a control's `slot` (0 or 1 of its set) when no other control uses it, or `swap` (the player said
/// Rebind): each that did gets the slot's old input, as the Controls page's `binding_take` did. `None` clears the slot.
#[must_use]
pub fn bind(set: Set, button: i32, slot: i32, code: Option<i32>, swap: bool) -> Bound {
    let Some(code) = code.filter(|c| match set {
        Set::Pad => *c >= 0,
        Set::Key => *c > 0,
    }) else {
        clear(set, button, slot);
        return Bound::Done;
    };
    let one = if set == Set::Key { REBIND_ONE_KEY } else { 0 };
    let (done, conflicts) = rebind(set, button, slot, code, one);
    if done {
        return Bound::Done;
    }
    if conflicts == 0 {
        return Bound::Refused;
    }
    if !swap {
        return Bound::Taken;
    }
    if rebind(set, button, slot, code, conflicts | one | REBIND_SWAP).0 { Bound::Done } else { Bound::Taken }
}

/// A control's inputs back to its defaults, its gamepad's and its keys' (`hos_binding_reset`: the Controls grid's Reset
/// on its row); an input another control holds moves as a rebind moves it.
pub fn reset(button: i32) {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: the host checks the button.
        unsafe { ffi::hos_binding_reset(button) };
    }
    #[cfg(feature = "fake")]
    {
        fake::with(|f| {
            f.binds.retain(|(_, b, _), _| *b != button);
            f.changed.remove(&button);
        });
    }
}

/// `hos_rebind_control`: whether it bound, and the controls that use the input.
fn rebind(set: Set, button: i32, slot: i32, code: i32, approved: u64) -> (bool, u64) {
    #[cfg(not(feature = "fake"))]
    {
        let mut out = 0u64;
        // SAFETY: out lives for the call; the host checks every value.
        let done = unsafe { ffi::hos_rebind_control(set as i32, button, slot, code, approved, &raw mut out) } != 0;
        (done, out)
    }
    #[cfg(feature = "fake")]
    {
        let c = conflicts(set, button, slot, code);
        let mine = approved & !(REBIND_ONE_KEY | REBIND_SWAP | REBIND_PROBE);
        if c != 0 && c != mine {
            return (false, c);
        }
        fake::with(|f| {
            // (the others lose it; Rebind gives them the slot's old one)
            let old = f.binds.get(&(set as i32, button, slot)).copied();
            for v in f.binds.iter_mut().filter(|((s, b, _), v)| *s == set as i32 && *b != button && **v == code) {
                *v.1 = if approved & REBIND_SWAP != 0 { old.unwrap_or(-1) } else { -1 };
            }
            f.binds.insert((set as i32, button, slot), code);
            f.changed.insert(button);
        });
        (true, c)
    }
}

/// A control's slot cleared (`hos_bind` with no input).
fn clear(set: Set, button: i32, slot: i32) {
    let none = if set == Set::Pad { -1 } else { 0 };
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: the host's own entry, any value allowed.
        unsafe { ffi::hos_bind(set as i32, button, slot, none) };
    }
    #[cfg(feature = "fake")]
    {
        fake::with(|f| f.binds.insert((set as i32, button, slot), none));
    }
}

/// The controller whose names the gamepad's inputs take (`HOS_PROMPT_*`): the Button prompts setting's (`prompts`: 0
/// Auto, else its controller + 1), Auto the face the host shows; -1 none known (by their places).
#[must_use]
pub fn prompt_face(prompts: i64) -> i32 {
    if prompts > 0 {
        return i32::try_from(prompts - 1).unwrap_or(-1);
    }
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: the host's own reader.
        unsafe { ffi::hos_prompts_face() }
    }
    #[cfg(feature = "fake")]
    {
        -1
    }
}

/// A gamepad input's name on the controller `face` ([`prompt_face`]), else by its place; `"None"` for none.
#[must_use]
pub fn pad_name(code: i32, face: i32) -> &'static str {
    const PADDLES: [&str; 4] = ["R4", "L4", "R5", "L5"];
    const BY: [[&str; 17]; 6] = [
        [
            "Bottom button",
            "Right button",
            "Left button",
            "Top button",
            "Select / Back",
            "Home",
            "Start",
            "L3",
            "R3",
            "L1 / LB",
            "R1 / RB",
            "D-pad up",
            "D-pad down",
            "D-pad left",
            "D-pad right",
            "L2 / LT",
            "R2 / RT",
        ],
        [
            "B",
            "A",
            "Y",
            "X",
            "Minus",
            "Home",
            "Plus",
            "L3",
            "R3",
            "L",
            "R",
            "D-pad up",
            "D-pad down",
            "D-pad left",
            "D-pad right",
            "ZL",
            "ZR",
        ],
        [
            "A",
            "B",
            "X",
            "Y",
            "View",
            "Xbox",
            "Menu",
            "L3",
            "R3",
            "LB",
            "RB",
            "D-pad up",
            "D-pad down",
            "D-pad left",
            "D-pad right",
            "LT",
            "RT",
        ],
        [
            "Cross",
            "Circle",
            "Square",
            "Triangle",
            "Share",
            "PS",
            "Options",
            "L3",
            "R3",
            "L1",
            "R1",
            "D-pad up",
            "D-pad down",
            "D-pad left",
            "D-pad right",
            "L2",
            "R2",
        ],
        [
            "Cross",
            "Circle",
            "Square",
            "Triangle",
            "Create",
            "PS",
            "Options",
            "L3",
            "R3",
            "L1",
            "R1",
            "D-pad up",
            "D-pad down",
            "D-pad left",
            "D-pad right",
            "L2",
            "R2",
        ],
        [
            "A",
            "B",
            "X",
            "Y",
            "View",
            "Steam",
            "Menu",
            "L3",
            "R3",
            "L1",
            "R1",
            "D-pad up",
            "D-pad down",
            "D-pad left",
            "D-pad right",
            "L2",
            "R2",
        ],
    ];
    if !(0..PAD_N).contains(&code) {
        return "None";
    }
    if code >= PADDLE {
        return usize::try_from(code - PADDLE).ok().and_then(|i| PADDLES.get(i)).copied().unwrap_or("None");
    }
    let row = if (0..PROMPT_KEYBOARD).contains(&face) { usize::try_from(face + 1).unwrap_or(0) } else { 0 };
    usize::try_from(code).ok().and_then(|i| BY[row].get(i)).copied().unwrap_or("None")
}

/// A key's name as the Controls grid shows it (`"F7"`, `"Page Up"`, `"Left click"`), `None` for a key with no name of
/// its own (shown `Key %d`, its number): `key_names::shown`, the one table.
#[must_use]
pub fn key_name(vk: i32) -> Option<String> {
    key_names::shown(u16::try_from(vk).ok()?)
}

#[cfg(not(feature = "fake"))]
mod ffi {
    unsafe extern "C" {
        pub fn hos_binding(set: i32, button: i32, slot: i32) -> i32;
        pub fn hos_binding_is_default(button: i32) -> i32;
        pub fn hos_binding_reset(button: i32);
        pub fn hos_rebind_control(
            set: i32,
            button: i32,
            slot: i32,
            code: i32,
            approved: u64,
            conflicts: *mut u64,
        ) -> i32;
        pub fn hos_prompts_face() -> i32;
        pub fn hos_bind(set: i32, button: i32, slot: i32, code: i32);
    }
}

/// (the stand-in host) The controls' inputs a test gives.
#[cfg(feature = "fake")]
pub mod fake {
    use std::cell::RefCell;
    use std::collections::{BTreeMap, BTreeSet};

    use super::Set;

    #[derive(Default)]
    pub(super) struct Binds {
        pub(super) binds: BTreeMap<(i32, i32, i32), i32>,
        pub(super) changed: BTreeSet<i32>,
    }

    thread_local! {
        static BINDS: RefCell<Binds> = RefCell::new(Binds::default());
    }

    pub(super) fn with<R>(f: impl FnOnce(&mut Binds) -> R) -> R {
        BINDS.with(|b| f(&mut b.borrow_mut()))
    }

    /// No control has inputs, every one at its defaults.
    pub fn reset() {
        with(|b| *b = Binds::default());
    }

    /// A control's slot bound to `code`.
    pub fn bind(set: Set, button: i32, slot: i32, code: i32) {
        with(|b| b.binds.insert((set as i32, button, slot), code));
    }

    /// Whether a control's inputs are its defaults (true until said).
    pub fn set_default(button: i32, default: bool) {
        with(|b| if default { b.changed.remove(&button) } else { b.changed.insert(button) });
    }
}

#[cfg(all(test, feature = "fake"))]
mod tests {
    use super::*;

    #[test]
    fn the_layout_preset_is_read_back_from_the_face_buttons() {
        fake::reset();
        for (i, c) in [1, 0, 3, 2].into_iter().enumerate() {
            fake::bind(Set::Pad, i as i32, 0, c);
        }
        assert_eq!(detect_pad_layout(0, 3), 0, "Console's faces, the rest not the pad's own");
        for (i, c) in PAD_OWN.into_iter().enumerate() {
            fake::bind(Set::Pad, i as i32, 0, c);
        }
        assert_eq!(detect_pad_layout(1, 3), 3);
        assert_eq!(detect_pad_layout(1, 0), 0, "Console chosen over the same inputs");
        fake::bind(Set::Pad, 0, 0, 0);
        assert_eq!(detect_pad_layout(1, 3), 4, "Custom");
        fake::bind(Set::Key, 31, 0, 16);
        fake::with(|f| f.binds.insert((SPRINT_AUTO, 0, 0), 3));
        let lines = control_lines();
        assert_eq!(lines[0], ("sprint_auto_bind".to_owned(), "3".to_owned()));
        assert!(lines.contains(&("key_sprint".to_owned(), "16,0".to_owned())));
        assert!(lines.contains(&("pad_a".to_owned(), "0".to_owned())));
        assert!(!lines.iter().any(|(k, _)| k == "pad_walk" || k == "pad_move_up"));
        fake::reset();
    }

    #[test]
    fn controls_and_names_are_the_old_pages() {
        assert_eq!(button_of("bind_sprint"), Some(SPRINT));
        assert!(has_pad(SPRINT) && !has_pad(button_of("bind_walk").expect("walk")));
        assert!(has_toggle(0) && !has_toggle(10) && has_toggle(SPRINT) && !has_toggle(30));
        assert_eq!(LABELS[usize::try_from(button_of("bind_ls").expect("ls")).expect("i")], "Left stick press");
        assert_eq!(button_of("bind_jump"), None);
        assert_eq!(name_of(4), Some("ls"));
        assert_eq!(pad_name(0, -1), "Bottom button");
        assert_eq!(pad_name(0, 0), "B", "the Switch's");
        assert_eq!(pad_name(15, 2), "L2", "a PlayStation 4's");
        assert_eq!(pad_name(18, 1), "L4", "a paddle, the same on all");
        assert_eq!(pad_name(-1, 1), "None");
        assert_eq!(pad_name(0, PROMPT_KEYBOARD), "Bottom button", "the keyboard's: by place");
        assert_eq!(key_name(0x76).as_deref(), Some("F7"));
        assert_eq!(key_name(0x21).as_deref(), Some("Page Up"));
        assert_eq!(key_name(0x63).as_deref(), Some("Num 3"));
        assert_eq!(key_name(0xFF), None);
    }
}
