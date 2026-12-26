/// The free mouse over the game's menus, as [`game_pointer`] reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pointer {
    /// Its position, in the window's client pixels.
    pub x: i32,
    /// Its position, in the window's client pixels.
    pub y: i32,
    /// The window's width.
    pub width: i32,
    /// The window's height.
    pub height: i32,
    /// The buttons pressed since the last read (`HOS_MOUSE_*`: 1 left, 2 right, 4 middle); none while hidden.
    pub pressed: u32,
    /// The wheel's notches since the last read.
    pub wheel: i32,
    /// The cursor is hidden (the pad is in use): the wheel only, the position is not one to point with.
    pub hidden: bool,
}

/// The native mouse camera's host half (host/mouse_native.c): its switches and rows, the mouse's motion, and the
/// handshake with the controller's reads. The game side's mouse look (game-core's `camera::mouse`) turns the camera.
pub mod camera {
    /// Whether the native mouse camera is on (the menu's Mouse camera).
    #[must_use]
    pub fn on() -> bool {
        #[cfg(not(feature = "fake"))]
        // SAFETY: a value call.
        unsafe {
            crate::ffi::hos_mouse_cam_on() != 0
        }
        #[cfg(feature = "fake")]
        false
    }

    /// Whether the mouse's left and right (`vertical` false) or up and down motion is inverted.
    #[must_use]
    pub fn inverted(vertical: bool) -> bool {
        #[cfg(not(feature = "fake"))]
        // SAFETY: a value call.
        unsafe {
            crate::ffi::hos_mouse_cam_invert(i32::from(vertical)) != 0
        }
        #[cfg(feature = "fake")]
        {
            let _ = vertical;
            false
        }
    }

    /// The menu's Mouse sensitivity (1 the default).
    #[must_use]
    pub fn sensitivity() -> f64 {
        #[cfg(not(feature = "fake"))]
        // SAFETY: a value call.
        unsafe {
            crate::ffi::hos_mouse_sensitivity()
        }
        #[cfg(feature = "fake")]
        1.0
    }

    /// The player camera is not the view now: the stick takes the mouse's next motion at once.
    pub fn away() {
        #[cfg(not(feature = "fake"))]
        // SAFETY: a value call.
        unsafe {
            crate::ffi::hos_mouse_cam_away();
        }
    }

    /// The player camera is the view and ran now, in `state`: `true` when it had not for 150 ms.
    #[must_use]
    pub fn ran(state: u32) -> bool {
        #[cfg(not(feature = "fake"))]
        // SAFETY: a value call.
        #[allow(clippy::cast_possible_wrap, reason = "the C keeps the state as the guest's 32-bit word")]
        unsafe {
            crate::ffi::hos_mouse_cam_ran(state as i32) != 0
        }
        #[cfg(feature = "fake")]
        {
            let _ = state;
            false
        }
    }

    /// Whether the game gives the camera free control now (no menu, item wheel, lock-on or aim).
    #[must_use]
    pub fn free() -> bool {
        #[cfg(not(feature = "fake"))]
        // SAFETY: a value call.
        unsafe {
            crate::ffi::hos_mouse_cam_free() != 0
        }
        #[cfg(feature = "fake")]
        false
    }

    /// Whether the player's own right stick (the camera's keys, a pad) turns the camera this frame.
    #[must_use]
    pub fn stick_held() -> bool {
        #[cfg(not(feature = "fake"))]
        // SAFETY: a value call.
        unsafe {
            crate::ffi::hos_mouse_cam_held() != 0
        }
        #[cfg(feature = "fake")]
        false
    }

    /// The mouse's motion in counts since the last take (a test script's `MX=`, `MY=` added), when it is captured;
    /// `None` while it is not captured, or a mod's pointer capture holds it (its motion then left alone).
    #[must_use]
    pub fn take() -> Option<(i32, i32)> {
        #[cfg(not(feature = "fake"))]
        {
            let (mut dx, mut dy) = (0, 0);
            // SAFETY: both point at locals.
            (unsafe { crate::ffi::hos_mouse_cam_take(&raw mut dx, &raw mut dy) } != 0).then_some((dx, dy))
        }
        #[cfg(feature = "fake")]
        None
    }
}

/// One of the game's menus is open this frame: the free mouse is its.
pub fn game_menu() {
    #[cfg(all(windows, not(feature = "fake")))]
    // SAFETY: a value call.
    unsafe {
        crate::ffi::hos_mouse_game_menu();
    }
}

/// The item carousel ran a frame: the captured mouse's motion steers nothing meanwhile (host/nn_hid.c), as a pointing
/// right stick held over it ran its choice to the row's end.
pub fn item_choice_shown() {
    #[cfg(all(windows, not(feature = "fake")))]
    // SAFETY: a value call.
    unsafe {
        crate::ffi::hos_mouse_item_choice_shown();
    }
}

/// The frames go on with none of the game's menus open: the mouse goes back.
pub fn game_menu_gone() {
    #[cfg(all(windows, not(feature = "fake")))]
    // SAFETY: a value call.
    unsafe {
        crate::ffi::hos_mouse_game_menu_gone();
    }
}

/// The free mouse over the game's menus; `None` while the Insert menu has it or it is outside the window.
#[must_use]
pub fn game_pointer() -> Option<Pointer> {
    #[cfg(all(not(windows), not(feature = "fake")))]
    {
        None
    }
    #[cfg(all(windows, not(feature = "fake")))]
    {
        let (mut x, mut y, mut width, mut height, mut pressed, mut wheel) = (0, 0, 0, 0, 0u32, 0);
        // SAFETY: every pointer is to a local.
        let got = unsafe {
            crate::ffi::hos_mouse_game_pointer(
                &raw mut x,
                &raw mut y,
                &raw mut width,
                &raw mut height,
                &raw mut pressed,
                &raw mut wheel,
            )
        };
        (got != 0).then_some(Pointer { x, y, width, height, pressed, wheel, hidden: got == 2 })
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::mouse_state().pointer
    }
}

/// The wheel's notches since the last call (positive away from the player), for a screen that takes only the wheel.
#[must_use]
pub fn wheel_take() -> i32 {
    #[cfg(all(not(windows), not(feature = "fake")))]
    {
        0
    }
    #[cfg(all(windows, not(feature = "fake")))]
    {
        // SAFETY: a value call.
        unsafe { crate::ffi::hos_mouse_wheel_take() }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::mouse_wheel_take()
    }
}

/// Whether the left button is held now.
#[must_use]
pub fn left_held() -> bool {
    #[cfg(all(not(windows), not(feature = "fake")))]
    {
        false
    }
    #[cfg(all(windows, not(feature = "fake")))]
    {
        // SAFETY: a value call.
        unsafe { crate::ffi::hos_mouse_left_held() != 0 }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::mouse_state().left_held
    }
}
