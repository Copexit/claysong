//! The Output resolution's live preview (`host/nvn_native.c` `nvn_output_preview_request`): the game's window asked to
//! show the 1024x576 output from the 1280x720 one before the player keeps it. The host takes the request at the guest's
//! next applet poll; the renderer stages the new targets and counts down while the player decides.

/// The one size the preview takes (from the game's 1280x720).
pub const SIZE: (u32, u32) = (1024, 576);

/// The preview of `width` x `height` asked for: true when taken (none under way and the size [`SIZE`]).
#[must_use]
pub fn request(width: u32, height: u32) -> bool {
    #[cfg(not(feature = "fake"))]
    {
        unsafe extern "C" {
            fn nvn_output_preview_request(width: u32, height: u32) -> i32;
        }
        // SAFETY: the host's own entry, any size allowed (another than SIZE: refused).
        unsafe { nvn_output_preview_request(width, height) != 0 }
    }
    #[cfg(feature = "fake")]
    {
        let taken = (width, height) == SIZE;
        if taken {
            fake::REQUESTS.with(|r| r.borrow_mut().push((width, height)));
        }
        taken
    }
}

/// (the stand-in host) The previews asked for.
#[cfg(feature = "fake")]
pub mod fake {
    use std::cell::RefCell;

    thread_local! {
        pub(super) static REQUESTS: RefCell<Vec<(u32, u32)>> = const { RefCell::new(Vec::new()) };
    }

    /// The previews asked for since the last look, taken.
    #[must_use]
    pub fn take() -> Vec<(u32, u32)> {
        REQUESTS.with(|r| std::mem::take(&mut *r.borrow_mut()))
    }
}

#[cfg(all(test, feature = "fake"))]
mod tests {
    #[test]
    fn only_the_previews_size_is_taken() {
        assert!(super::request(1024, 576));
        assert!(!super::request(1280, 720));
        assert_eq!(super::fake::take(), [(1024, 576)]);
    }
}
