//! The input recordings (`host/input_movie.c`): what is recorded or played now, the recordings folder's files, and a
//! recording or a playback started or stopped. What the Insert menu's Play recording page reads and does.

/// `HosInputMovieStatus` (`host/input_movie.h`).
#[repr(C)]
#[cfg_attr(feature = "fake", allow(dead_code, reason = "the stand-in host keeps a Status of its own"))]
struct Raw {
    mode: i32,
    started: i32,
    held: i32,
    diverged: i32,
    frame: u32,
    end: u32,
    hero_apart: u32,
    hero_checked: u32,
    syncs: u32,
    anchors: u32,
    anchors_wanted: u32,
    largest: f32,
    path: [u8; 512],
    why: [u8; 128],
}

/// What is recorded or played now.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    /// 0 nothing, 1 recording, 2 playing.
    pub mode: i32,
    /// The recording or the playback has started (Hero's first update reached).
    pub started: bool,
    /// The playback waits on a load.
    pub held: bool,
    /// The playback went its own way: nothing is put back since.
    pub diverged: bool,
    /// The frame it is at.
    pub frame: u32,
    /// A playback's last frame.
    pub end: u32,
    /// The corrections a playback made.
    pub syncs: u32,
    /// Its largest, in metres.
    pub largest: f32,
    /// The file recorded or played; with nothing, the last recording made (`""` none).
    pub path: String,
    /// Why the last playback was given up before its start (`""` none).
    pub why: String,
}

/// Mode: recording.
pub const RECORDING: i32 = 1;
/// Mode: playing.
pub const PLAYING: i32 = 2;

fn text_of(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

impl From<&Raw> for Status {
    fn from(r: &Raw) -> Self {
        Self {
            mode: r.mode,
            started: r.started != 0,
            held: r.held != 0,
            diverged: r.diverged != 0,
            frame: r.frame,
            end: r.end,
            syncs: r.syncs,
            largest: r.largest,
            path: text_of(&r.path),
            why: text_of(&r.why),
        }
    }
}

/// What is recorded or played now.
#[must_use]
pub fn status() -> Status {
    #[cfg(not(feature = "fake"))]
    {
        let mut raw = std::mem::MaybeUninit::<Raw>::zeroed();
        // SAFETY: the host fills a whole HosInputMovieStatus; zeroed first, so every byte is set either way.
        unsafe {
            ffi::hos_input_movie_status(raw.as_mut_ptr());
            Status::from(&raw.assume_init())
        }
    }
    #[cfg(feature = "fake")]
    {
        fake::with(|f| f.status.clone())
    }
}

/// The `i`-th newest of the recordings folder's files (its path), `None` past the last.
#[must_use]
pub fn recording_at(i: usize) -> Option<String> {
    #[cfg(not(feature = "fake"))]
    {
        let i = i32::try_from(i).ok()?;
        let mut out = [0u8; 1024];
        // SAFETY: out is `out.len()` bytes the host writes a NUL-ended path into.
        let found = unsafe { ffi::hos_input_recording_at(i, out.as_mut_ptr().cast(), out.len()) } != 0;
        found.then(|| text_of(&out))
    }
    #[cfg(feature = "fake")]
    {
        fake::with(|f| f.files.get(i).cloned())
    }
}

/// A recording to the player's recordings folder started from Hero's next update (`start`), or the one under way
/// stopped. False: something is recorded or played already.
pub fn record(start: bool) -> bool {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: the host's own entries; a NULL path is the folder's new file.
        unsafe {
            if start {
                return ffi::hos_input_record_start(std::ptr::null(), 0) != 0;
            }
            ffi::hos_input_record_stop();
        }
        true
    }
    #[cfg(feature = "fake")]
    {
        fake::with(|f| f.asked.push(format!("record {}", u8::from(start))));
        true
    }
}

/// A playback started (`path`: that file; `None` the last recording), putting Hero back every `sync` updates (0
/// never), or the one under way stopped (`start` false). 1 playing, 0 busy, -1 no such recording, -2 it starts on a map
/// no teleport goes to; a stop is always 1.
pub fn play(start: bool, sync: i32, path: Option<&str>) -> i32 {
    #[cfg(not(feature = "fake"))]
    {
        if !start {
            // SAFETY: the host's own entry.
            unsafe { ffi::hos_input_play_stop() };
            return 1;
        }
        let path = match path.map(std::ffi::CString::new) {
            Some(Ok(p)) => Some(p),
            Some(Err(_)) => return -1,
            None => None,
        };
        // SAFETY: the path lives for the call, NULL the last recording.
        unsafe { ffi::hos_input_play_start(path.as_ref().map_or(std::ptr::null(), |p| p.as_ptr()), sync, 1.0) }
    }
    #[cfg(feature = "fake")]
    {
        fake::with(|f| {
            f.asked.push(match (start, path) {
                (false, _) => "stop".to_owned(),
                (true, Some(p)) => format!("play {p} {sync}"),
                (true, None) => format!("play last {sync}"),
            });
            if start { f.play_answer } else { 1 }
        })
    }
}

#[cfg(not(feature = "fake"))]
mod ffi {
    unsafe extern "C" {
        pub fn hos_input_movie_status(out: *mut super::Raw);
        pub fn hos_input_recording_at(i: i32, out: *mut core::ffi::c_char, cap: usize) -> i32;
        pub fn hos_input_record_start(path: *const core::ffi::c_char, route: i32) -> i32;
        pub fn hos_input_record_stop();
        pub fn hos_input_play_start(path: *const core::ffi::c_char, sync: i32, sync_max: f32) -> i32;
        pub fn hos_input_play_stop();
    }
}

/// (the stand-in host) The recordings a test gives, and what was asked of them.
#[cfg(feature = "fake")]
pub mod fake {
    use std::cell::RefCell;

    use super::Status;

    pub(super) struct Movies {
        pub(super) status: Status,
        pub(super) files: Vec<String>,
        pub(super) asked: Vec<String>,
        pub(super) play_answer: i32,
    }

    impl Default for Movies {
        fn default() -> Self {
            Self { status: Status::default(), files: Vec::new(), asked: Vec::new(), play_answer: 1 }
        }
    }

    thread_local! {
        static MOVIES: RefCell<Movies> = RefCell::new(Movies::default());
    }

    pub(super) fn with<R>(f: impl FnOnce(&mut Movies) -> R) -> R {
        MOVIES.with(|m| f(&mut m.borrow_mut()))
    }

    /// Nothing recorded or played, no files.
    pub fn reset() {
        with(|m| *m = Movies::default());
    }

    /// What is recorded or played now.
    pub fn set_status(s: Status) {
        with(|m| m.status = s);
    }

    /// The recordings folder's files, newest first.
    pub fn set_files(files: Vec<String>) {
        with(|m| m.files = files);
    }

    /// What a playback's start answers (1 playing, 0 busy, -1 none, -2 no teleport).
    pub fn set_play_answer(r: i32) {
        with(|m| m.play_answer = r);
    }

    /// What was asked since the last look (`record 1`, `play <path> <sync>`, `play last <sync>`, `stop`), taken.
    #[must_use]
    pub fn take_asked() -> Vec<String> {
        with(|m| std::mem::take(&mut m.asked))
    }
}
