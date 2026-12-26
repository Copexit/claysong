use crate::ffi::HosPad;

/// The HID's bit of each button, in the API's order (A, B, X, Y, L, R, ZL, ZR, Plus, Minus, the left stick's
/// press, the right's, the d-pad's left, up, right, down): the bits of `host/game_host.h`'s `HosPad`.
pub const HID_BITS: [u32; 16] = [0, 1, 2, 3, 6, 7, 8, 9, 10, 11, 4, 5, 12, 13, 14, 15];

/// How far an axis of the host's sticks reads, either way.
const STICK_MAX: f32 = 32767.0;

/// Buttons in the API's order as the HID's bits (bits past the 16 buttons dropped).
#[must_use]
pub fn hid_from_api(api: u32) -> u32 {
    HID_BITS.iter().enumerate().filter(|&(i, _)| api >> i & 1 != 0).fold(0, |acc, (_, &b)| acc | 1 << b)
}

/// The HID's button bits in the API's order (bits past the 16 buttons dropped).
#[must_use]
pub fn api_from_hid(hid: u32) -> u32 {
    HID_BITS.iter().enumerate().filter(|&(_, &b)| hid >> b & 1 != 0).fold(0, |acc, (i, _)| acc | 1 << i)
}

/// An axis of the host's sticks as the API's, -1 to 1.
#[allow(clippy::cast_precision_loss)] // (at most 32768 either way: exact in an f32)
fn axis_from_host(v: i32) -> f32 {
    (v as f32 / STICK_MAX).clamp(-1.0, 1.0)
}

/// An axis of the API's as the host's: held to -1 to 1, a value that is no number at rest.
#[allow(clippy::cast_possible_truncation)] // (held to +-32767 first)
fn axis_to_host(v: f32) -> i32 {
    if v.is_nan() { 0 } else { (v.clamp(-1.0, 1.0) * STICK_MAX) as i32 }
}

/// The host's record as the API's.
fn pad_from_host(p: &HosPad) -> Pad {
    Pad { connected: i32::from(p.connected != 0), buttons: api_from_hid(p.buttons), stick: p.stick.map(axis_from_host) }
}

/// The API's record as the host's.
fn pad_to_host(p: &Pad) -> HosPad {
    HosPad {
        connected: i32::from(p.connected != 0),
        buttons: hid_from_api(p.buttons),
        stick: p.stick.map(axis_to_host),
    }
}

/// The controller as the game reads it, as the mod API gives it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Pad {
    /// 1 when a controller is connected.
    pub connected: i32,
    /// The buttons held, one bit each by the API's button order (`a` = bit 0 ... `dpadDown` = bit 15).
    pub buttons: u32,
    /// Left x, left y, right x, right y, each -1 to 1.
    pub stick: [f32; 4],
}

/// What [`pad_read`] found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PadRead {
    /// The controller as the game last read it.
    Read(Pad),
    /// Not read since watching began.
    NotYet,
    /// The copy was torn by the game's reads: keep the last one.
    Torn,
}

/// Presses for the game, as the input movie writes them (`"0:A/200"`: pad 0's A held 200 ms).
pub fn tap(presses: &str) {
    #[cfg(not(feature = "fake"))]
    {
        let p = crate::c_string(presses);
        // SAFETY: a NUL-terminated string the host parses and copies.
        unsafe { crate::ffi::hos_hid_tap(p.as_ptr()) }
    }
    #[cfg(feature = "fake")]
    crate::fake::tap(presses);
}

/// Reserve native item triggers until the custom selection ends and the player releases them.
pub fn pad_item_use(selected: bool) {
    #[cfg(not(feature = "fake"))]
    // SAFETY: a value call; the host updates an atomic flag.
    unsafe {
        crate::ffi::hos_pad_item_use(i32::from(selected));
    }
    #[cfg(feature = "fake")]
    crate::fake::set_item_use(selected);
}

/// Starts or stops recording what the player holds each time the game reads the controller (`hos_pad_watch`).
/// Stopping forgets the last read.
pub fn pad_watch(on: bool) {
    #[cfg(not(feature = "fake"))]
    // SAFETY: a value call; the host stores atomics.
    unsafe {
        crate::ffi::hos_pad_watch(i32::from(on));
    }
    #[cfg(feature = "fake")]
    crate::fake::pad_watch(on);
}

/// The player's controller as the game last read it, before any mod (`hos_pad_last`), in the API's button order
/// and with sticks of -1 to 1.
#[must_use]
pub fn pad_read() -> PadRead {
    let mut raw = HosPad::default();
    #[cfg(not(feature = "fake"))]
    // SAFETY: raw is a local the host writes whole.
    let r = unsafe { crate::ffi::hos_pad_last(&raw mut raw) };
    #[cfg(feature = "fake")]
    let r = crate::fake::pad_last(&mut raw);
    match r {
        1 => PadRead::Read(pad_from_host(&raw)),
        0 => PadRead::NotYet,
        _ => PadRead::Torn,
    }
}

/// What the game reads until the next call (`hos_pad_set`): `pad` in place of the player's when given, and the
/// buttons in `consume` (the API's order) taken away either way. `None` and 0 give the game its own read back.
/// What is set lapses 250 ms after it was set, so the caller sets it again each frame while it wants it.
pub fn pad_publish(pad: Option<&Pad>, consume: u32) {
    let raw = pad.map(pad_to_host);
    let consume = hid_from_api(consume);
    #[cfg(not(feature = "fake"))]
    {
        let at = raw.as_ref().map_or(core::ptr::null(), core::ptr::from_ref);
        // SAFETY: at is null or points to a local the host copies before it returns.
        unsafe { crate::ffi::hos_pad_set(i32::from(raw.is_some()), at, consume) }
    }
    #[cfg(feature = "fake")]
    crate::fake::pad_set(raw, consume);
}

/// The motion the game is handed now (`hos_pad_motion`): `None` while it is handed a controller lying still
/// (Motion controls off, no controller with a gyroscope, the window behind another).
#[must_use]
pub fn pad_motion() -> Option<Motion> {
    let (mut accel, mut gyro) = ([0f32; 3], [0f32; 3]);
    #[cfg(not(feature = "fake"))]
    // SAFETY: two local arrays of three floats the host writes.
    let r = unsafe { crate::ffi::hos_pad_motion(accel.as_mut_ptr(), gyro.as_mut_ptr()) };
    #[cfg(feature = "fake")]
    let r = crate::fake::pad_motion(&mut accel, &mut gyro);
    (r == 1).then_some(Motion { accel, gyro })
}

/// Whether a controller with a gyroscope is connected (`hos_sdl_gyro_status`): 2 one is, 1 the connected one has
/// none, 0 no controller, -1 not known (the stand-in host: not known).
#[must_use]
pub fn gyro_status() -> i32 {
    let status: i32;
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: a value call; the host reads its own state.
        status = unsafe { crate::ffi::hos_sdl_gyro_status() };
    }
    #[cfg(feature = "fake")]
    {
        status = -1;
    }
    status
}

/// The kind of controller the player plays with (`hos_pad_device`), as Auto's button prompts tell it.
#[must_use]
pub fn pad_device() -> Device {
    #[cfg(not(feature = "fake"))]
    // SAFETY: a value call; the host reads its own records under their locks.
    let r = unsafe { crate::ffi::hos_pad_device() };
    #[cfg(feature = "fake")]
    let r = crate::fake::pad_device();
    Device::from_host(r)
}

/// A controller's motion as the game is handed it: the Switch's frame (x right, y away from the player, z out of
/// the face), after the player's Motion rows.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Motion {
    /// The acceleration in G: gravity's pull and the controller's own (lying face up and still, (0, 0, -1)).
    pub accel: [f32; 3],
    /// The angular velocity about x, y and z, in turns a second.
    pub gyro: [f32; 3],
}

/// The kind of controller the player plays with (`HOS_PROMPT_*` of `gpu/vk/vk_api.h`, in its order).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Device {
    /// A Switch controller (and the game's own icons).
    Switch,
    /// An Xbox controller, or one laid out as it is.
    Xbox,
    /// A PlayStation 4 controller.
    Ps4,
    /// A PlayStation 5 controller.
    Ps5,
    /// A Steam Deck, or a Steam Controller.
    SteamDeck,
    /// The keyboard and mouse: no controller.
    #[default]
    Keyboard,
}

impl Device {
    /// The host's number; one it does not know is the keyboard.
    #[must_use]
    pub fn from_host(v: i32) -> Self {
        match v {
            0 => Self::Switch,
            1 => Self::Xbox,
            2 => Self::Ps4,
            3 => Self::Ps5,
            4 => Self::SteamDeck,
            _ => Self::Keyboard,
        }
    }
}

/// A button (by the API's order) held for the game until `until_ns` (the host's clock): the later of this and
/// what it had (`hos_pad_press`), or exactly that when `exact` (0 or before: let go; `hos_pad_press_set`). A
/// number past the last button does nothing.
pub fn pad_press(button: u32, until_ns: i64, exact: bool) {
    let Some(&bit) = HID_BITS.get(button as usize) else { return };
    let until_ns = if exact { until_ns.max(0) } else { until_ns };
    #[cfg(not(feature = "fake"))]
    // SAFETY: a value call; the host checks the bit and stores atomics.
    unsafe {
        #[allow(clippy::cast_possible_wrap)] // (a bit number, 0 to 15)
        let bit = bit as i32;
        if exact {
            crate::ffi::hos_pad_press_set(bit, until_ns);
        } else {
            crate::ffi::hos_pad_press(bit, until_ns);
        }
    }
    #[cfg(feature = "fake")]
    crate::fake::pad_press(bit, until_ns, exact);
}

/// The Windows virtual key of a key's name as a keybind gives it (`"F6"`, `"A"`, `"Num1"`, `"Space"`, `"PageUp"`,
/// `"MouseRight"`), `None` for a name that is none: `key_names`, the one table.
#[must_use]
pub fn key_vk(name: &str) -> Option<u32> {
    key_names::vk(name).map(u32::from)
}

/// Whether a key, by a keybind's name ([`key_vk`]), is down for the game's window now; `None` for a name that is
/// none. Every key reads up while the player's input is not the game's ([`input_taken`]).
#[must_use]
pub fn key_down(name: &str) -> Option<bool> {
    #[cfg(not(feature = "fake"))]
    {
        let vk = key_vk(name)?;
        // SAFETY: a value call; the host reads its keyboard's state.
        Some(unsafe { crate::ffi::hos_key_down(vk as i32) } != 0)
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::key_down(name)
    }
}

/// Whether a key is down, the player's input the game's or not (an action's key closing its mod's focused window).
#[must_use]
pub fn key_held(name: &str) -> Option<bool> {
    #[cfg(not(feature = "fake"))]
    {
        let vk = key_vk(name)?;
        // SAFETY: a value call; the host reads its keyboard's state.
        Some(unsafe { crate::ffi::hos_key_held(vk as i32) } != 0)
    }
    #[cfg(feature = "fake")]
    {
        key_vk(name)?;
        Some(crate::fake::key_held(name).unwrap_or(false))
    }
}

/// Every key's presses since the last take, all taken at once (held or let go since: a tap shorter than a game frame,
/// the control bridge's presses, are not lost). Taken once a frame, every frame: a press is never kept for a later
/// reader, and every reader of a key sees its press.
#[must_use]
pub fn key_take_presses() -> KeyPresses {
    let mut out = [0u8; 32];
    #[cfg(not(feature = "fake"))]
    // SAFETY: out is the 32 bytes the host writes.
    unsafe {
        crate::ffi::hos_key_take_presses(out.as_mut_ptr());
    }
    #[cfg(feature = "fake")]
    for name in crate::fake::key_take_presses() {
        if let Some(vk) = key_vk(&name).filter(|v| *v < 256) {
            out[(vk >> 3) as usize] |= 1 << (vk & 7);
        }
    }
    KeyPresses(out)
}

/// The keys pressed since the last take ([`key_take_presses`]), by Windows virtual key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeyPresses(pub [u8; 32]);

impl KeyPresses {
    /// Whether the key of this name was pressed; false for a name that is no key's.
    #[must_use]
    pub fn has(&self, name: &str) -> bool {
        key_vk(name).filter(|v| *v < 256).is_some_and(|vk| self.0[(vk >> 3) as usize] & (1 << (vk & 7)) != 0)
    }
}

/// Whether the player's input is not the game's now (the Insert menu has it, or another window is in front).
#[must_use]
pub fn input_taken() -> bool {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: reads the host's flags.
        unsafe { crate::ffi::hos_input_taken() != 0 }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::input_taken()
    }
}

/// A rumble on the player's controller, strength 0 to 1 (held there; a value that is no number is none), for
/// `ms` (0 or less ends one), over the game's own, which resumes after it (`hos_rumble_mod`).
pub fn rumble(strength: f64, ms: i32) {
    let strength = if strength.is_nan() { 0.0 } else { strength.clamp(0.0, 1.0) };
    let ms = ms.max(0);
    #[cfg(not(feature = "fake"))]
    // SAFETY: a value call; the host stores one atomic word.
    unsafe {
        crate::ffi::hos_rumble_mod(strength, ms);
    }
    #[cfg(feature = "fake")]
    crate::fake::rumble(strength, ms);
}

/// The mouse's movement since the last call, the menu's sensitivity applied, while the window captures the mouse
/// (`hos_pointer_motion`); `None` while it does not (what moved meanwhile is dropped).
#[must_use]
pub fn pointer_take() -> Option<(f64, f64)> {
    let (mut dx, mut dy) = (0.0, 0.0);
    #[cfg(not(feature = "fake"))]
    // SAFETY: dx and dy are locals.
    let captured = unsafe { crate::ffi::hos_pointer_motion(&raw mut dx, &raw mut dy) } != 0;
    #[cfg(feature = "fake")]
    let captured = crate::fake::pointer_take(&mut dx, &mut dy);
    captured.then_some((dx, dy))
}

/// The Debug tools' flight input: its axes as signed 16-bit fields, right from bit 0, forward from 16, up from 32.
#[must_use]
pub fn flight_axes() -> u64 {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: reads the host's word.
        unsafe { crate::ffi::hos_flight_input() }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::input_state().flight
    }
}

/// The free camera's input: its axes as signed 16-bit fields (as [`flight_axes`]; turning from bit 32 and 48), and
/// its height keys (-1, 0 or 1).
#[must_use]
pub fn free_camera_axes() -> (u64, i32) {
    #[cfg(not(feature = "fake"))]
    {
        let mut height = 0;
        // SAFETY: height is a local.
        let axes = unsafe { crate::ffi::hos_free_camera_input(&raw mut height) };
        (axes, height)
    }
    #[cfg(feature = "fake")]
    {
        let s = crate::fake::input_state();
        (s.free_camera, s.free_camera_height)
    }
}

/// Whether the left stick, as the game got it, is pushed (the player steers Hero, not a scene's walk).
#[must_use]
pub fn move_stick_held() -> bool {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: reads the host's flag.
        unsafe { crate::ffi::hos_move_stick_held() != 0 }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::input_state().move_stick_held
    }
}

/// Sticks for the game from the host (left x, y, right x, y; each -32767 to 32767), held for `hold_ms`: the latest
/// call's.
pub fn stick(lx: i32, ly: i32, rx: i32, ry: i32, hold_ms: i32) {
    #[cfg(not(feature = "fake"))]
    // SAFETY: a value call.
    unsafe {
        crate::ffi::hos_hid_stick(lx, ly, rx, ry, hold_ms);
    }
    #[cfg(feature = "fake")]
    crate::fake::input_event(crate::fake::InputEvent::Stick([lx, ly, rx, ry], hold_ms));
}

/// A drag of the mouse in screen pixels for the game, as the camera's mouse turns a stick: the right stick when
/// `right`, else the left.
pub fn drag(dx: i32, dy: i32, right: bool) {
    #[cfg(not(feature = "fake"))]
    // SAFETY: a value call.
    unsafe {
        crate::ffi::hos_hid_drag(dx, dy, i32::from(right));
    }
    #[cfg(feature = "fake")]
    crate::fake::input_event(crate::fake::InputEvent::Drag(dx, dy, right));
}

/// Every held toggle (a button the player set to stay held) let go.
pub fn clear_toggles() {
    #[cfg(not(feature = "fake"))]
    // SAFETY: sets the host's flag.
    unsafe {
        crate::ffi::hos_input_clear_toggles();
    }
    #[cfg(feature = "fake")]
    crate::fake::input_event(crate::fake::InputEvent::ClearToggles);
}

/// A mod's pointer capture holds the mouse (`true`): the game's mouse look leaves its movement, for
/// [`pointer_take`]; or gives it back (`hos_pointer_hold`).
pub fn pointer_hold(on: bool) {
    #[cfg(not(feature = "fake"))]
    // SAFETY: a value call; the host stores a flag.
    unsafe {
        crate::ffi::hos_pointer_hold(i32::from(on));
    }
    #[cfg(feature = "fake")]
    crate::fake::pointer_hold(on);
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_map_both_ways() {
        assert_eq!(hid_from_api(1), 1, "A is bit 0 either way");
        // (L and R: API 4 and 5, HID 6 and 7; the sticks' presses: API 10 and 11, HID 4 and 5)
        assert_eq!(hid_from_api(1 << 4 | 1 << 5), 1 << 6 | 1 << 7);
        assert_eq!(hid_from_api(1 << 10 | 1 << 11), 1 << 4 | 1 << 5);
        assert_eq!(hid_from_api(1 << 15), 1 << 15);
        assert_eq!(hid_from_api(1 << 16), 0, "no button past the sixteenth");
        assert_eq!(api_from_hid(1 << 20), 0, "the stick directions' bits are none of the buttons");
        for b in 0..16 {
            assert_eq!(api_from_hid(hid_from_api(1 << b)), 1 << b);
        }
        assert_eq!(api_from_hid(0xffff), 0xffff);
    }

    #[test]
    fn sticks_scale_and_hold_in_range() {
        assert_eq!(axis_to_host(1.0), 32767);
        assert_eq!(axis_to_host(-2.0), -32767);
        assert_eq!(axis_to_host(f32::NAN), 0);
        assert_eq!(axis_to_host(0.5), 16383);
        assert!((axis_from_host(32767) - 1.0).abs() < f32::EPSILON);
        assert!((axis_from_host(-32768) + 1.0).abs() < f32::EPSILON, "the HID's -32768 held to -1");
        assert!((axis_from_host(16384) - 0.5).abs() < 1e-4);
    }

    #[cfg(feature = "fake")]
    #[test]
    fn the_players_read_comes_back_in_the_apis_order() {
        use crate::fake;
        fake::reset();
        assert_eq!(pad_read(), PadRead::NotYet);
        pad_watch(true);
        assert!(fake::pad_watching());
        fake::set_pad(Some(HosPad { connected: 1, buttons: 1 << 6 | 1 << 4, stick: [32767, 0, -32767, 0] }));
        let PadRead::Read(p) = pad_read() else { panic!("a read") };
        assert_eq!(p.connected, 1);
        assert_eq!(p.buttons, 1 << 4 | 1 << 10, "L and the left stick's press");
        assert_eq!(p.stick, [1.0, 0.0, -1.0, 0.0]);
        fake::set_pad_torn(true);
        assert_eq!(pad_read(), PadRead::Torn);
        fake::set_pad_torn(false);
        pad_watch(false);
        assert_eq!(pad_read(), PadRead::NotYet, "stopping forgets the last read");
    }

    #[cfg(feature = "fake")]
    #[test]
    fn a_replacement_and_its_consumed_buttons_reach_the_host_as_hid_bits() {
        use crate::fake;
        fake::reset();
        let p = Pad { connected: 1, buttons: 1 << 5, stick: [0.5, -1.0, 0.0, 0.0] };
        pad_publish(Some(&p), 1 << 11);
        let (pad, consume) = fake::published_pad().expect("set");
        assert_eq!(pad, Some(HosPad { connected: 1, buttons: 1 << 7, stick: [16383, -32767, 0, 0] }));
        assert_eq!(consume, 1 << 5, "the right stick's press");
        pad_publish(None, 0);
        assert_eq!(fake::published_pad(), Some((None, 0)));
    }

    #[cfg(feature = "fake")]
    #[test]
    fn presses_go_to_the_buttons_hid_bit() {
        use crate::fake;
        fake::reset();
        pad_press(4, 500, false); // (L: HID bit 6)
        pad_press(4, 300, false);
        assert_eq!(fake::pad_presses()[6], 500, "the later end kept");
        pad_press(4, 300, true);
        assert_eq!(fake::pad_presses()[6], 300, "set to exactly that");
        pad_press(4, -5, true);
        assert_eq!(fake::pad_presses()[6], 0, "let go");
        pad_press(16, 500, false);
        assert_eq!(fake::pad_presses(), [0; 16], "no button past the last");
    }

    #[cfg(feature = "fake")]
    #[test]
    fn the_pointer_and_rumble_reach_the_host() {
        use crate::fake;
        fake::reset();
        assert_eq!(pointer_take(), None, "the window does not capture the mouse");
        fake::set_pointer(Some((3.0, -2.0)));
        pointer_hold(true);
        assert!(fake::pointer_held());
        assert_eq!(pointer_take(), Some((3.0, -2.0)));
        assert_eq!(pointer_take(), Some((0.0, 0.0)), "taken once");
        pointer_hold(false);
        assert!(!fake::pointer_held());
        rumble(1.5, 200);
        rumble(f64::NAN, -1);
        assert_eq!(fake::rumbles(), vec![(1.0, 200), (0.0, 0)]);
    }
}
