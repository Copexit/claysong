//! The game's cursor held in its window for it (build_driver::channel's `clip_cursor`). Windows confines the cursor to a
//! rectangle with `ClipCursor`, which needs the window station's `WINSTA_WRITEATTRIBUTES`: an AppContainer has none, so
//! the confined game's own call is refused (error 5) and the cursor runs onto the player's other monitors. The builder
//! clips it for the game, to the client area of the game's own window in front ([`crate::sys::clip_cursor_to_front`]):
//! the game names no rectangle, so a game that was taken over can hold the cursor nowhere but over itself.
//!
//! The clip lasts only while the game is in front: a watch of the builder's own looks every [`WATCH`] and lets the clip
//! go once another window is in front, whatever the game asks. It is let go too when the game asks and when its channel
//! ends (the game gone, crashed or not). The builder lets go only its own clip: the clip now still the rectangle it set,
//! so a clip another program made since stays.

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

/// How often the watch looks at the window in front while the builder holds a clip.
pub const WATCH: Duration = Duration::from_millis(100);

/// The clip the builder made: whose window (its process id) and the rectangle, `[left, top, right, bottom]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Held {
    pid: u32,
    rect: [i32; 4],
}

/// The clip the builder holds now, if any.
static HELD: Mutex<Option<Held>> = Mutex::new(None);

/// The system's cursor calls, [`crate::sys`]'s; a test's stand-in in the tests.
trait Desk: Sync {
    fn clip_to_front(&self, pid: u32) -> Result<[i32; 4], String>;
    fn clip_now(&self) -> Option<[i32; 4]>;
    fn unclip(&self);
    fn front_pid(&self) -> u32;
}

struct System;
impl Desk for System {
    fn clip_to_front(&self, pid: u32) -> Result<[i32; 4], String> {
        crate::sys::clip_cursor_to_front(pid)
    }
    fn clip_now(&self) -> Option<[i32; 4]> {
        crate::sys::cursor_clip_now()
    }
    fn unclip(&self) {
        crate::sys::cursor_unclip();
    }
    fn front_pid(&self) -> u32 {
        crate::sys::front_window_pid()
    }
}

/// The cursor clipped to the client area of process `pid`'s window in front (`on`), or the builder's clip let go
/// (`!on`): whether the builder holds a clip now.
///
/// # Errors
///
/// The game not started, its window not in front, an empty client area or Windows' refusal, as a sentence.
pub fn clip(pid: u32, on: bool) -> Result<bool, String> {
    clip_with(&System, &HELD, pid, on, true)
}

/// The builder's clip let go (the game's channel ended), when the clip now is still its own.
pub fn release() {
    release_with(&System, &HELD);
}

fn held(state: &Mutex<Option<Held>>) -> std::sync::MutexGuard<'_, Option<Held>> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

fn clip_with(
    desk: &'static dyn Desk,
    state: &'static Mutex<Option<Held>>,
    pid: u32,
    on: bool,
    watch: bool,
) -> Result<bool, String> {
    if !on {
        release_with(desk, state);
        return Ok(false);
    }
    if pid == 0 {
        return Err("the game has not started".into());
    }
    let rect = desk.clip_to_front(pid)?;
    let was = held(state).replace(Held { pid, rect });
    // (one watch while a clip is held: started with the first, ended when none is held any more)
    if watch && was.is_none() {
        let started = std::thread::Builder::new().name("cursor-clip".into()).spawn(move || {
            loop {
                std::thread::sleep(WATCH);
                if !watch_once(desk, state) {
                    break;
                }
            }
        });
        if started.is_err() {
            // (no watch: no clip, so none outlives the game's time in front)
            release_with(desk, state);
            return Err("the clip's watch could not be started".into());
        }
    }
    Ok(true)
}

/// One look of the watch: the clip let go when the game's window is no longer in front. Whether a clip is still held.
fn watch_once(desk: &dyn Desk, state: &Mutex<Option<Held>>) -> bool {
    let Some(h) = *held(state) else { return false };
    if desk.front_pid() != h.pid {
        release_with(desk, state);
        return false;
    }
    true
}

fn release_with(desk: &dyn Desk, state: &Mutex<Option<Held>>) {
    let Some(h) = held(state).take() else { return };
    // (only the builder's own clip: another program's made since stays)
    if desk.clip_now() == Some(h.rect) {
        desk.unclip();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A desktop of the test's: the window in front's process, the clip now, how often it was let go.
    struct Fake {
        front: AtomicU32,
        clip: Mutex<Option<[i32; 4]>>,
        unclips: AtomicU32,
    }
    impl Fake {
        const fn new() -> Self {
            Self { front: AtomicU32::new(0), clip: Mutex::new(None), unclips: AtomicU32::new(0) }
        }
        fn set_clip(&self, r: Option<[i32; 4]>) {
            *self.clip.lock().unwrap() = r;
        }
    }
    const GAME: u32 = 42;
    const WINDOW: [i32; 4] = [0, 0, 2560, 1440];
    impl Desk for Fake {
        fn clip_to_front(&self, pid: u32) -> Result<[i32; 4], String> {
            if self.front.load(Ordering::SeqCst) != pid {
                return Err("not in front".into());
            }
            self.set_clip(Some(WINDOW));
            Ok(WINDOW)
        }
        fn clip_now(&self) -> Option<[i32; 4]> {
            *self.clip.lock().unwrap()
        }
        fn unclip(&self) {
            self.unclips.fetch_add(1, Ordering::SeqCst);
            self.set_clip(None);
        }
        fn front_pid(&self) -> u32 {
            self.front.load(Ordering::SeqCst)
        }
    }

    #[test]
    fn a_game_not_started_or_not_in_front_is_clipped_nowhere() {
        static D: Fake = Fake::new();
        static S: Mutex<Option<Held>> = Mutex::new(None);
        assert!(clip_with(&D, &S, 0, true, false).is_err());
        D.front.store(7, Ordering::SeqCst);
        assert!(clip_with(&D, &S, GAME, true, false).is_err(), "another program's window in front");
        assert!(held(&S).is_none() && D.clip_now().is_none());
    }

    #[test]
    fn the_game_in_front_is_clipped_and_let_go_when_it_asks() {
        static D: Fake = Fake::new();
        static S: Mutex<Option<Held>> = Mutex::new(None);
        D.front.store(GAME, Ordering::SeqCst);
        assert_eq!(clip_with(&D, &S, GAME, true, false), Ok(true));
        assert_eq!(D.clip_now(), Some(WINDOW));
        assert_eq!(clip_with(&D, &S, GAME, false, false), Ok(false));
        assert_eq!(D.clip_now(), None);
        assert_eq!(D.unclips.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_clip_another_program_made_since_is_never_let_go() {
        static D: Fake = Fake::new();
        static S: Mutex<Option<Held>> = Mutex::new(None);
        D.front.store(GAME, Ordering::SeqCst);
        clip_with(&D, &S, GAME, true, false).unwrap();
        D.set_clip(Some([100, 100, 900, 700])); // (another program's, after the player switched to it)
        release_with(&D, &S);
        assert_eq!(D.clip_now(), Some([100, 100, 900, 700]), "theirs stays");
        assert_eq!(D.unclips.load(Ordering::SeqCst), 0);
        assert!(held(&S).is_none(), "the builder holds none of its own any more");
    }

    #[test]
    fn the_watch_lets_the_clip_go_once_the_game_is_not_in_front() {
        static D: Fake = Fake::new();
        static S: Mutex<Option<Held>> = Mutex::new(None);
        D.front.store(GAME, Ordering::SeqCst);
        clip_with(&D, &S, GAME, true, false).unwrap();
        assert!(watch_once(&D, &S), "still in front: still held");
        assert_eq!(D.clip_now(), Some(WINDOW));
        D.front.store(7, Ordering::SeqCst); // (a game that does not ask to let go when it loses the front)
        assert!(!watch_once(&D, &S), "not in front: let go");
        assert_eq!(D.clip_now(), None);
        assert!(held(&S).is_none());
    }

    #[test]
    fn the_watch_runs_while_a_clip_is_held_and_ends_after() {
        static D: Fake = Fake::new();
        static S: Mutex<Option<Held>> = Mutex::new(None);
        D.front.store(GAME, Ordering::SeqCst);
        clip_with(&D, &S, GAME, true, true).unwrap();
        D.front.store(7, Ordering::SeqCst);
        let until = std::time::Instant::now() + WATCH * 20;
        while held(&S).is_some() && std::time::Instant::now() < until {
            std::thread::sleep(WATCH / 4);
        }
        assert!(held(&S).is_none(), "the watch let it go by itself");
        assert_eq!(D.clip_now(), None);
    }
}
