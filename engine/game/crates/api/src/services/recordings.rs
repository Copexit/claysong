//! The Insert menu's input recordings, for `claysong/settings-host` (`host_sys::movies`, `host/input_movie.c`): Record
//! input's value and its line, and the Play recording page's rows (Stop playback while one plays, the last recording,
//! the folder's newest first), their declarations, states and presses. Their texts are keys and values
//! (`{ key, vars }`), as the old page's said them (`gpu/vk/menu/input_recording.cpp`).

use host_sys::movies::{self, PLAYING, RECORDING, Status};
use serde_json::{Value as J, json};

/// The folder's recordings the page lists, newest first.
pub const LISTED: usize = 16;
/// Record input's key (a button the settings service declares; its value and line are the host's).
pub const RECORD: &str = "record_input";
/// Stop playback's key.
pub const STOP: &str = "stop_playback";
/// The last recording's key.
pub const LAST: &str = "last_recording";

/// Why a recording or a playback was refused, said once.
const BUSY: &str = "A recording or a playback is running: stop it first.";

/// The page's rows' keys: Stop playback, the last recording, then `recording_1` to `recording_16`.
#[must_use]
pub fn keys() -> Vec<String> {
    let mut k = vec![STOP.to_owned(), LAST.to_owned()];
    k.extend((1..=LISTED).map(|i| format!("recording_{i}")));
    k
}

/// A folder recording's index (`recording_3`: 2), `None` for another key.
fn listed_index(key: &str) -> Option<usize> {
    key.strip_prefix("recording_")
        .and_then(|n| n.parse::<usize>().ok())
        .filter(|n| (1..=LISTED).contains(n))
        .map(|n| n - 1)
}

/// Whether `key` is one of the rows this module answers (Record input's state too).
#[must_use]
pub fn owns(key: &str) -> bool {
    key == RECORD || key == STOP || key == LAST || listed_index(key).is_some()
}

fn lit(t: &str) -> J {
    json!({ "key": t, "vars": [] })
}

/// A time as minutes and seconds (`%u:%02u`), from frames at 60 a second.
fn clock(frames: u32) -> J {
    json!({ "key": "%u:%02u", "vars": [frames / 3600, frames / 60 % 60] })
}

/// A recording's file as the page names it: `21 Nov 13:13 · OverworldField Child` from
/// `20261121-131333-OverworldField_Child.jsonl`; a file named otherwise by its name, without `.jsonl`.
#[must_use]
pub fn recording_text(path: &str) -> J {
    if path.is_empty() {
        return lit("");
    }
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let stem = name.strip_suffix(".jsonl").unwrap_or(name);
    let num = |s: Option<&str>| s.filter(|t| t.bytes().all(|b| b.is_ascii_digit())).and_then(|t| t.parse::<i64>().ok());
    let mut parts = stem.splitn(3, '-');
    let (date, time, place) = (parts.next(), parts.next(), parts.next());
    let at = |s: Option<&str>, a: usize, b: usize| num(s.and_then(|t| t.get(a..b)));
    let fields = (date.filter(|d| d.len() == 8), time.filter(|t| t.len() == 6));
    if let (Some(d), Some(t)) = fields
        && let (Some(mo), Some(day), Some(h), Some(mi)) =
            (at(Some(d), 4, 6), at(Some(d), 6, 8), at(Some(t), 0, 2), at(Some(t), 2, 4))
        && let Some(month) = usize::try_from(mo).ok().and_then(|m| m.checked_sub(1)).and_then(|m| MONTHS.get(m))
    {
        let place = place.map(|p| p.replace('_', " ")).filter(|p| !p.is_empty());
        return match place {
            Some(p) => json!({ "key": "%d %s %02d:%02d \u{b7} %s", "vars": [day, lit(month), h, mi, p] }),
            None => json!({ "key": "%d %s %02d:%02d", "vars": [day, lit(month), h, mi] }),
        };
    }
    json!({ "key": "%s", "vars": [stem] })
}

/// The page's state between frames: the folder's files (asked of the host at most once a second), why the last press
/// was refused, and which row it was.
#[derive(Debug)]
pub struct Recordings {
    files: Vec<String>,
    files_at: Option<std::time::Instant>,
    refused: Option<&'static str>,
    /// The recording row pressed last: -1 the last recording, else its index; -2 none.
    pressed: i64,
}

impl Default for Recordings {
    fn default() -> Self {
        Self { files: Vec::new(), files_at: None, refused: None, pressed: -2 }
    }
}

impl Recordings {
    /// The folder's files, newest first (read again after a second).
    fn files(&mut self) -> &[String] {
        // (the fake host's at every read: a test's files are there at once)
        let stale = host_sys::FAKE || self.files_at.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(1));
        if stale {
            self.files = (0..32).map_while(movies::recording_at).collect();
            self.files_at = Some(std::time::Instant::now());
        }
        &self.files
    }

    /// Why the last press did not play, or why the host gave the last playback up (`""` neither).
    fn refused(&self, s: &Status) -> J {
        self.refused.map_or_else(|| lit(&s.why), lit)
    }

    /// A row's state as `settingsHost.rows` gives it (`None`: not one of these rows).
    pub fn state(&mut self, key: &str) -> Option<J> {
        let s = movies::status();
        let playing = s.mode == PLAYING;
        let last = if s.mode == 0 { s.path.clone() } else { String::new() };
        let row = |shown: bool, text: J, hint: J| json!({ "value": 0, "shown": shown, "fixed": false, "text": text, "hint": hint, "locked": lit("") });
        Some(match key {
            RECORD => {
                let text = match s.mode {
                    RECORDING if s.started => json!({ "key": "Recording %s", "vars": [clock(s.frame)] }),
                    RECORDING => lit("Starting..."),
                    PLAYING => lit("Playing"),
                    _ => lit("Start"),
                };
                let hint = if s.mode == RECORDING && !s.path.is_empty() {
                    json!({ "key": "Recording to %s", "vars": [s.path] })
                } else {
                    self.refused(&s)
                };
                row(true, text, hint)
            }
            STOP => {
                let text = if !s.started {
                    lit("Starting...")
                } else if s.held {
                    lit("Waiting for the load")
                } else {
                    let k = if s.diverged { "Diverged %s / %s" } else { "%s / %s" };
                    json!({ "key": k, "vars": [clock(s.frame), clock(s.end)] })
                };
                let k = if s.diverged {
                    "Diverged: nothing put back since. %u corrections, the largest %.3f m"
                } else {
                    "%u corrections, the largest %.3f m"
                };
                let hint = if playing { json!({ "key": k, "vars": [s.syncs, f64::from(s.largest)] }) } else { lit("") };
                row(playing, text, hint)
            }
            LAST => {
                let hint = if self.pressed == -1 { self.refused(&s) } else { lit("") };
                let text = recording_text(if playing { &s.path } else { &last });
                row(playing || !last.is_empty(), text, hint)
            }
            _ => {
                let i = listed_index(key)?;
                let pressed = self.pressed == i64::try_from(i).unwrap_or(-2);
                let hint = if pressed { self.refused(&s) } else { lit("") };
                let file = self.files().get(i).cloned();
                row(file.is_some(), recording_text(file.as_deref().unwrap_or("")), hint)
            }
        })
    }

    /// A press of one of these rows (`sync`: Drift correction's updates between corrections, 0 never): true when it was
    /// one of them.
    pub fn press(&mut self, key: &str, sync: i32) -> bool {
        let s = movies::status();
        match key {
            RECORD => {
                let start = s.mode != RECORDING;
                self.refused = (!movies::record(start) && start).then_some(BUSY);
            }
            STOP => {
                let _ = movies::play(false, sync, None);
                self.refused = None;
            }
            _ => {
                let index = if key == LAST {
                    -1
                } else if let Some(i) = listed_index(key) {
                    i64::try_from(i).unwrap_or(-2)
                } else {
                    return false;
                };
                if s.mode == PLAYING {
                    let _ = movies::play(false, sync, None);
                    return true;
                }
                self.pressed = index;
                let path = usize::try_from(index).ok().map(|i| self.files().get(i).cloned());
                if path.as_ref().is_some_and(Option::is_none) {
                    return true; // (a row of a file gone since: nothing to play)
                }
                let r = movies::play(true, sync, path.flatten().as_deref());
                // (on 1 the menu closes so the game is in view while it plays, as the renderer's page did)
                if r == 1 {
                    let _ = host_sys::settings_connection::action(host_sys::settings_connection::Action::Close);
                }
                self.refused = match r {
                    1 => None,
                    -1 => Some("That recording could not be played (made from the game's start, or not a recording)."),
                    -2 => Some("That recording starts on a map no teleport goes to: go there first."),
                    _ => Some(BUSY),
                };
            }
        }
        true
    }
}

/// Drift correction's choice (0 to 3) as updates between corrections: Off, every update, every second, every 5 s.
#[must_use]
pub fn sync_of(choice: i64) -> i32 {
    [0, 1, 60, 300][usize::try_from(choice.clamp(0, 3)).unwrap_or(1)]
}

/// The page's rows' declarations, as `settingsHost.decls` gives them (`Stop playback`, `Last recording`, each
/// recording's).
#[must_use]
pub fn decls() -> Vec<J> {
    let decl = |key: &str, label: &str, help: &str, verb: &str| {
        json!({
            "key": key, "page": "recordings", "section": "", "kind": "button", "label": lit(label), "help": lit(help),
            "lo": 0, "hi": 0, "step": 1, "default": 0, "choices": [], "opens": "", "verb": lit(verb), "confirm": lit(""),
            "unit": J::Null, "displayScale": J::Null, "mod": "", "after": J::Null, "before": J::Null, "order": 0,
            "notPickable": [],
            "flags": { "restart": false, "presetExempt": false, "stopsAtEnds": false, "wraps": false,
                "commitOnRelease": false, "hints": true, "game": false },
        })
    };
    let mut out = vec![
        decl(
            STOP,
            "Stop playback",
            "Stops the recording playing now: the game is yours again from the next frame.",
            "Stop",
        ),
        decl(
            LAST,
            "Last recording",
            "The recording made last (this run's, or after a restart your folder's newest), from where it started.",
            "Play",
        ),
    ];
    for i in 1..=LISTED {
        out.push(decl(
            &format!("recording_{i}"),
            "Recording",
            "A recording in your folder, recordings, by when it was made and the map it starts in: Hero is taken there \
             and put where it started first.",
            "Play",
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_sys::movies::fake;

    #[test]
    fn a_files_name_is_its_date_and_map() {
        assert_eq!(
            recording_text("user/recordings/20261121-131333-OverworldField_Child.jsonl"),
            json!({ "key": "%d %s %02d:%02d \u{b7} %s", "vars": [21, { "key": "Nov", "vars": [] }, 13, 13, "OverworldField Child"] })
        );
        assert_eq!(recording_text("a\\mine.jsonl"), json!({ "key": "%s", "vars": ["mine"] }));
        assert_eq!(recording_text("20261321-131333-X.jsonl")["key"], "%s", "no 13th month");
        assert_eq!(recording_text(""), lit(""));
    }

    #[test]
    fn the_page_plays_stops_and_says_why_not() {
        host_sys::fake::reset();
        fake::set_files(vec!["r/20261121-131333-A.jsonl".into()]);
        let mut r = Recordings::default();
        assert_eq!(r.state("recording_1").expect("a row")["shown"], true);
        assert_eq!(r.state("recording_2").expect("a row")["shown"], false);
        assert_eq!(r.state(LAST).expect("a row")["shown"], false, "no last recording");
        assert_eq!(r.state(RECORD).expect("a row")["text"], lit("Start"));
        fake::set_play_answer(-2);
        assert!(r.press("recording_1", 60));
        assert_eq!(fake::take_asked(), ["play r/20261121-131333-A.jsonl 60"]);
        assert_eq!(
            r.state("recording_1").expect("a row")["hint"],
            lit("That recording starts on a map no teleport goes to: go there first.")
        );
        fake::set_status(Status { mode: PLAYING, started: true, frame: 3600, end: 7260, ..Status::default() });
        assert_eq!(
            r.state(STOP).expect("a row")["text"],
            json!({ "key": "%s / %s", "vars": [{ "key": "%u:%02u", "vars": [1, 0] }, { "key": "%u:%02u", "vars": [2, 1] }] })
        );
        assert!(r.press("recording_1", 60));
        assert_eq!(fake::take_asked(), ["stop"], "a press while one plays stops it");
        assert!(!r.press("vsync", 0));
        assert_eq!(sync_of(2), 60);
    }
}
