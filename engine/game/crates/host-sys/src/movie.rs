/// A menu choice of the mouse's, as a recording keeps it and gives it again in a replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuChoice {
    /// The focus handed to a button (its guest address).
    Focus(u64),
    /// An item chosen on the Items page, by its key.
    ItemKey(String),
}

/// Whether a recording is recorded or played now: with none, nothing is read or copied for one.
#[must_use]
pub fn active() -> bool {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: reads the host's mode.
        unsafe { crate::ffi::hos_input_movie_active() != 0 }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::movie_state().active
    }
}

/// Whether a recording is played now.
#[must_use]
pub fn playing() -> bool {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: reads the host's mode.
        unsafe { crate::ffi::hos_input_movie_playing() != 0 }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::movie_state().playing
    }
}

/// The Debug tools' action to take at Hero's update, given the one the game would take (`live`, 0 none): `live`
/// unless a recording plays, which gives its own; and whether the live one was dropped for it.
#[must_use]
pub fn action(live: i32) -> (i32, bool) {
    #[cfg(not(feature = "fake"))]
    {
        let mut dropped = 0;
        // SAFETY: dropped is a local.
        let a = unsafe { crate::ffi::hos_input_movie_action(live, &raw mut dropped) };
        (a, dropped != 0)
    }
    #[cfg(feature = "fake")]
    {
        (live, false)
    }
}

/// The action the game took at Hero's update, for a recording (0 none).
pub fn action_taken(action: i32) {
    #[cfg(not(feature = "fake"))]
    // SAFETY: a value call.
    unsafe {
        crate::ffi::hos_input_movie_action_taken(action);
    }
    #[cfg(feature = "fake")]
    let _ = action;
}

/// Hero's position after his update, recorded as a mark or held to the recording's: where to put him back, when a
/// replay asks for it.
#[must_use]
pub fn hero(pos: [f32; 3]) -> Option<[f32; 3]> {
    #[cfg(not(feature = "fake"))]
    {
        let mut to = [0f32; 3];
        // SAFETY: both point at three floats of ours.
        (unsafe { crate::ffi::hos_input_movie_hero(pos.as_ptr(), to.as_mut_ptr()) } != 0).then_some(to)
    }
    #[cfg(feature = "fake")]
    {
        let _ = pos;
        None
    }
}

/// The game clock in 60ths of a second while a recording is recorded or played (decisions by time then fall on the
/// same game frame in a replay); `None` with none.
#[must_use]
pub fn clock() -> Option<f64> {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: a value call; the host reads the game's clock with its own checks.
        let c = unsafe { crate::ffi::hos_input_movie_clock() };
        (c >= 0.0).then_some(c)
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::movie_state().clock
    }
}

/// A menu choice the mouse made on this screen, recorded.
pub fn menu(screen: u64, choice: &MenuChoice) {
    #[cfg(not(feature = "fake"))]
    {
        match choice {
            MenuChoice::Focus(button) => {
                // SAFETY: a value call; no key.
                unsafe { crate::ffi::hos_input_movie_menu(1, screen, *button, core::ptr::null()) };
            }
            MenuChoice::ItemKey(key) => {
                let k = crate::c_string(key);
                // SAFETY: a NUL-terminated key, copied by the host.
                unsafe { crate::ffi::hos_input_movie_menu(2, screen, 0, k.as_ptr()) };
            }
        }
    }
    #[cfg(feature = "fake")]
    crate::fake::movie_menu(screen, choice.clone());
}

/// The next of a playing recording's menu choices for this screen at this frame; answer each with [`menu_done`].
#[must_use]
pub fn menu_take(screen: u64) -> Option<MenuChoice> {
    #[cfg(not(feature = "fake"))]
    {
        let mut m = crate::ffi::MovieMenu { f: 0, kind: 0, used: 0, screen: 0, button: 0, key: [0; 64] };
        // SAFETY: m is ours; the host fills it.
        if unsafe { crate::ffi::hos_input_movie_menu_take(screen, &raw mut m) } == 0 {
            return None;
        }
        m.key[63] = 0;
        Some(if m.kind == 1 {
            MenuChoice::Focus(m.button)
        } else {
            // SAFETY: key ends in a NUL (set above).
            MenuChoice::ItemKey(unsafe { core::ffi::CStr::from_ptr(m.key.as_ptr()) }.to_string_lossy().into_owned())
        })
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::movie_menu_take(screen)
    }
}

/// One player camera update's decisions (`MovieCam`): filled by [`cam_begin`], given back to [`cam_end`].
pub use crate::ffi::MovieCam as Cam;

/// At each player camera update, before it decides: -1 nothing recorded or played; 0 recording (`c.n` set: fill
/// the rest and give it to [`cam_end`]); 1 playing (`c` the recording's: on or not, free, held and the turn).
/// `block` the guest address of the camera's state block (14 words from +0x178), which a replay may put back;
/// `inputs` that of its inputs (13 words), `None` when their object is not there.
pub fn cam_begin(c: &mut Cam, block: u64, inputs: Option<u64>) -> i32 {
    #[cfg(not(feature = "fake"))]
    {
        let Some(b) = crate::mem::range(block, 14 * 4) else { return -1 };
        let i = inputs.and_then(|a| crate::mem::range(a, 13 * 4)).map_or(core::ptr::null_mut(), |p| p.as_ptr().cast());
        // SAFETY: c is ours; block and inputs point at as many words of the guest window (or inputs is null), which
        // lives for the whole run; the host reads and may write them, on the game's thread, as the guest does.
        unsafe { crate::ffi::hos_input_movie_cam_begin(c, b.as_ptr().cast(), i) }
    }
    #[cfg(feature = "fake")]
    {
        let _ = (c, block, inputs);
        -1
    }
}

/// The camera update's decisions, recorded (after a [`cam_begin`] that gave 0 or 1).
pub fn cam_end(c: &Cam) {
    #[cfg(not(feature = "fake"))]
    // SAFETY: c is ours, read by the host.
    unsafe {
        crate::ffi::hos_input_movie_cam_end(c);
    }
    #[cfg(feature = "fake")]
    let _ = c;
}

/// Whether the choice [`menu_take`] gave was met (given to the game) or not.
pub fn menu_done(met: bool) {
    #[cfg(not(feature = "fake"))]
    // SAFETY: a value call.
    unsafe {
        crate::ffi::hos_input_movie_menu_done(i32::from(met));
    }
    #[cfg(feature = "fake")]
    let _ = met;
}
