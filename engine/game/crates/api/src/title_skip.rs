//! The title skip (`storage.saves.titleSkip`): a run that starts in a save, with no title screen, file list or check
//! and no presses. Ported from #2464 (the Skip title row's direct load) and #1577 (`HOS_BOOT_SAVE`), as one mechanism
//! for players and tests.
//!
//! 1. **The save** ([`arm`], at `game_init`, before the game reads its title: a system mod's `system.titleSkip`
//!    toggle on; the launcher's slot alone arms nothing): the launcher's slot (`HOS_START_SLOT`, a test's too), else the
//!    newest save the file list can load: a `slot_00` to `slot_05` folder with its `progress.sav` and `caption.sav`,
//!    the newest by `progress.sav`'s time. (A slot with no `caption.sav` has no record on the list, so the pick would
//!    fail with the title already gone; slot_06 and up are Master Quest's, which the list's six records do not hold.)
//!    None: `refused`, and nothing changes.
//! 2. **The graph** ([`served`], on the game's open of `Sequence/NormalTitle.module.ainb`, any loader thread): the file
//!    the layers would serve, changed by [`content::ainb::title::skip_title`], written to `modcache/title-skip/` and
//!    served in its place. A graph of another shape: `refused`, the game's file served, the title as always. Opens
//!    after the pick get the game's file.
//! 3. **The pick** ([`step`], once a frame on the main thread): once the title's graph has started, the save list's
//!    pick of the slot ([`game_core::title::pick`]); the game then loads the save its own way. A pick that cannot be
//!    made, or none within [`GIVE_UP`] of the changed graph's serving: `failed` (the title is gone by then: the game loads what
//!    its list last held).
//!
//! On a game build other than the one the pick's addresses are of ([`game_core::title::this_build`]): `refused`.
//!
//! The title's graph started unchanged while a skip waited (it was read before the mod asked): `refused`, the title
//! shows.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::bindings::{TitleSkip, TitleSkipState};
use crate::save_start;

/// The title's graph, as [`content::layers::key`] spells a path.
pub const GRAPH: &str = "sequence/normaltitle.module.ainb";
/// The slots the save list's six records hold.
pub const SLOTS: u32 = 6;
/// How long the pick may wait, from the changed graph's serving, for the title to start and its list's records to load.
pub const GIVE_UP: Duration = Duration::from_secs(90);

#[derive(Debug, Default)]
struct Skip {
    state: Option<TitleSkipState>,
    slot: Option<u32>,
    save: Option<PathBuf>,
    why: Option<String>,
    /// The changed graph, once written.
    file: Option<PathBuf>,
    /// When the changed graph was first served.
    since: Option<Instant>,
}

static SKIP: Mutex<Skip> = Mutex::new(Skip { state: None, slot: None, save: None, why: None, file: None, since: None });
/// A skip is waiting or changed: what [`served`] and [`step`] cost one load for otherwise.
static LIVE: AtomicBool = AtomicBool::new(false);

fn lock() -> std::sync::MutexGuard<'static, Skip> {
    SKIP.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Skip {
    fn record(&self) -> TitleSkip {
        TitleSkip {
            state: self.state.unwrap_or(TitleSkipState::None),
            slot: self.slot.map(i64::from),
            save: self.save.as_ref().map(|p| p.display().to_string()),
            why: self.why.clone(),
        }
    }

    fn end(&mut self, state: TitleSkipState, why: impl Into<String>) {
        let why = why.into();
        host_sys::log::info(&format!(
            "skip title: {why}: {}",
            match state {
                TitleSkipState::Failed => "the game loads the save its list last held",
                _ => "the title screen stays",
            }
        ));
        self.state = Some(state);
        self.why = Some(why);
        LIVE.store(false, Ordering::Release);
    }
}

/// A slot folder the save list can load: its number (0 to 5) when it holds a `progress.sav` that is not empty and a
/// `caption.sav`.
#[must_use]
pub fn loadable(slot: &Path) -> Option<u32> {
    let n = save_start::slot_number(slot.file_name()?.to_str()?)?;
    let file = |name| std::fs::metadata(slot.join(name)).is_ok_and(|m| m.is_file() && m.len() > 0);
    (n < SLOTS && file("progress.sav") && file("caption.sav")).then_some(n)
}

/// The save to start in: `asked` (a slot in the newest save's profile), else the newest loadable one under `saves`.
/// `Err` says why there is none.
pub fn choose(saves: &Path, asked: Option<u32>) -> Result<(u32, PathBuf), String> {
    let newest = save_start::newest_save(saves).ok_or("there is no saved game")?;
    let profile = newest.path.parent().and_then(Path::parent).ok_or("the newest save is not in a slot folder")?;
    let slots: Vec<PathBuf> = std::fs::read_dir(profile)
        .map_err(|_| "the save folder cannot be read")?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    let time = |p: &Path| std::fs::metadata(p.join("progress.sav")).and_then(|m| m.modified()).ok();
    let found = slots
        .iter()
        .filter_map(|p| loadable(p).map(|n| (n, p)))
        .filter(|(n, _)| asked.is_none_or(|a| a == *n))
        .max_by_key(|(_, p)| time(p));
    match (found, asked) {
        (Some((n, p)), _) => Ok((n, p.join("progress.sav"))),
        (None, Some(a)) => Err(format!(
            "slot_{a:02} has no save the file list can load (progress.sav and caption.sav, slot_00 to slot_05)"
        )),
        (None, None) => {
            Err("no save the file list can load (slot_00 to slot_05, with progress.sav and caption.sav)".into())
        }
    }
}

/// Arms this run's skip at the start (`game_init`, and the fake game's mod start) when `on` (a system mod's
/// `system.titleSkip` toggle). The launcher's slot (`HOS_START_SLOT`) only says which save the skip starts in: the
/// launcher keeps the save a player last picked in the profile for every run, so a slot alone, with the toggle off,
/// leaves the title screen as it was before the Mod API.
pub fn arm(on: bool) {
    if on {
        skip();
    }
}

/// Asks for this run's skip: the launcher's slot, else the newest. One a run: a later call gives the first one's
/// state.
pub fn skip() -> TitleSkip {
    let mut s = lock();
    if s.state.is_some() {
        return s.record();
    }
    if !game_core::title::this_build() {
        s.end(TitleSkipState::Refused, "this is not the game build the save list's addresses are of");
        return s.record();
    }
    let asked = match save_start::parse(host_sys::paths::switch(save_start::SWITCH).as_deref()) {
        Ok(n) => n,
        Err(why) => {
            s.end(TitleSkipState::Refused, format!("{}: {why}", save_start::SWITCH));
            return s.record();
        }
    };
    let saves = host_sys::paths::dir(host_sys::paths::Dir::Saves).unwrap_or_default();
    match choose(&saves, asked) {
        Ok((n, save)) => {
            host_sys::log::info(&format!(
                "skip title: starting in slot_{n:02} ({}), past the title screen",
                save.display()
            ));
            s.state = Some(TitleSkipState::Waiting);
            s.slot = Some(n);
            s.save = Some(save);
            LIVE.store(true, Ordering::Release);
        }
        Err(why) => {
            s.slot = asked;
            s.end(TitleSkipState::Refused, why);
        }
    }
    s.record()
}

/// This run's skip (`storage.saves.titleSkip`).
#[must_use]
pub fn state() -> TitleSkip {
    lock().record()
}

/// The host file to serve for the RomFS path `rel` in the layers' place: the changed title graph while a skip waits
/// for it. `source` is the file the layers would serve (`None`: the game's own). Any thread; the file's reading and
/// writing done with the lock let go.
pub fn served(rel: &str, source: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
    if !LIVE.load(Ordering::Acquire) || !rel.eq_ignore_ascii_case(GRAPH) {
        return None;
    }
    {
        let s = lock();
        match s.state {
            Some(TitleSkipState::Waiting | TitleSkipState::Changed) => {}
            _ => return None,
        }
        if let Some(f) = &s.file {
            return Some(f.clone());
        }
    }
    let made = change_graph(rel, source);
    let mut s = lock();
    // (another thread's open may have ended the skip, or served its own copy, meanwhile)
    match s.state {
        Some(TitleSkipState::Waiting | TitleSkipState::Changed) => {}
        _ => return None,
    }
    if let Some(f) = &s.file {
        return Some(f.clone());
    }
    match made {
        Ok((file, from)) => {
            host_sys::log::info(&format!(
                "skip title: the title graph ({from}) now goes from its setup straight to the saved-game load"
            ));
            s.state = Some(TitleSkipState::Changed);
            s.file = Some(file.clone());
            s.since = Some(Instant::now());
            Some(file)
        }
        Err(why) => {
            s.end(TitleSkipState::Refused, why);
            None
        }
    }
}

/// The title graph read, changed and written to `modcache/title-skip/`: its path and where it was read from (a mod's
/// file, or the game's, and its size), or why not.
fn change_graph(rel: &str, source: impl FnOnce() -> Option<PathBuf>) -> Result<(PathBuf, String), String> {
    let (bytes, from) = match source() {
        Some(p) => (std::fs::read(&p).ok(), p.display().to_string()),
        None => (host_sys::romfs::read(rel, content::ainb::MAX), "the game's".to_owned()),
    };
    let mut bytes = bytes.ok_or("the title graph could not be read")?;
    let from = format!("{from}, {} bytes", bytes.len());
    content::ainb::title::skip_title(&mut bytes).map_err(|why| format!("the title graph was left as it is ({why})"))?;
    let dir = host_sys::paths::dir(host_sys::paths::Dir::Game)
        .map(|g| g.join("modcache").join("title-skip"))
        .ok_or("there is no cache folder for the changed title graph")?;
    let file = dir.join("NormalTitle.module.ainb");
    std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(&file, &bytes))
        .map_err(|_| format!("{} could not be written", file.display()))?;
    Ok((file, from))
}

/// Once a frame on the main thread: the pick, once the title has started; the game's code called with the lock let go.
pub fn step(caller: &mut impl game_core::call::Caller) {
    if !LIVE.load(Ordering::Acquire) {
        return;
    }
    let (state, slot, since) = {
        let s = lock();
        (s.state, s.slot.unwrap_or_default(), s.since)
    };
    let opened = game_core::title::opened();
    match state {
        Some(TitleSkipState::Waiting) if opened => {
            let mut s = lock();
            if s.state == Some(TitleSkipState::Waiting) {
                s.end(TitleSkipState::Refused, "the title started without its graph read through the mods' files");
            }
        }
        Some(TitleSkipState::Changed) => {
            let late = since.is_some_and(|t| t.elapsed() >= GIVE_UP);
            let pick = if opened { game_core::title::pick(caller, slot) } else { game_core::title::Pick::NotYet };
            let mut s = lock();
            if s.state != Some(TitleSkipState::Changed) {
                return;
            }
            match pick {
                game_core::title::Pick::Picked => {
                    host_sys::log::info(&format!("skip title: slot_{slot:02} is picked: the game loads it"));
                    s.state = Some(TitleSkipState::Picked);
                    LIVE.store(false, Ordering::Release);
                }
                game_core::title::Pick::Cannot(why) => s.end(TitleSkipState::Failed, why),
                game_core::title::Pick::NotYet if late => s.end(
                    TitleSkipState::Failed,
                    if opened {
                        "the save list's records did not load within 90 s of the changed title graph"
                    } else {
                        "the title did not start within 90 s of the changed title graph"
                    },
                ),
                game_core::title::Pick::NotYet => {}
            }
        }
        _ => {}
    }
}

/// Back to no skip (the tests').
pub fn reset() {
    *lock() = Skip::default();
    LIVE.store(false, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The skip is one for the process and the tests run side by side: held by each test that asks for or resets it.
    static SKIP_TESTS: Mutex<()> = Mutex::new(());

    fn saves(name: &str, slots: &[(&str, bool)]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("claysong-title-skip-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let p = root.join("save").join("0123");
        for (i, (slot, caption)) in slots.iter().enumerate() {
            std::fs::create_dir_all(p.join(slot)).unwrap();
            std::fs::write(p.join(slot).join("progress.sav"), b"x").unwrap();
            if *caption {
                std::fs::write(p.join(slot).join("caption.sav"), b"x").unwrap();
            }
            // (each later slot of the list the newer: its time set a second on)
            let t = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 + i as u64);
            std::fs::File::options()
                .write(true)
                .open(p.join(slot).join("progress.sav"))
                .unwrap()
                .set_modified(t)
                .unwrap();
        }
        root
    }

    #[test]
    fn the_newest_loadable_save_is_chosen() {
        let root = saves("newest", &[("slot_01", true), ("slot_03", true), ("slot_04", false), ("slot_07", true)]);
        let (n, path) = choose(&root, None).unwrap();
        assert_eq!(n, 3, "slot_04 has no caption, slot_07 is Master Quest's");
        assert!(path.ends_with("slot_03/progress.sav"));
        assert_eq!(choose(&root, Some(1)).unwrap().0, 1, "a slot asked for");
        assert!(choose(&root, Some(4)).unwrap_err().contains("slot_04"));
        assert!(choose(&root, Some(2)).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn another_build_or_no_save_is_refused_and_a_later_ask_keeps_the_first() {
        let _skip = SKIP_TESTS.lock().unwrap_or_else(PoisonError::into_inner);
        let root = saves("none", &[]);
        assert!(choose(&root, None).is_err());
        let _ = std::fs::remove_dir_all(&root);
        reset();
        host_sys::fake::reset();
        // (another game build: refused, whatever the saves)
        host_sys::fake::set_build("test", "0000000000000000000000000000000000000000");
        assert!(skip().why.unwrap().contains("game build"), "another build");
        reset();
        host_sys::fake::set_build("test", game_core::layout::title::BUILD);
        let first = skip();
        assert_eq!(first.state, TitleSkipState::Refused);
        assert!(first.why.is_some());
        assert_eq!(skip().state, TitleSkipState::Refused, "one skip a run");
        assert_eq!(served("Sequence/NormalTitle.module.ainb", || None), None, "nothing served");
        reset();
        assert_eq!(state().state, TitleSkipState::None);
    }

    /// The launcher's slot with Skip title screen off starts no skip: the profile keeps the save a player last picked
    /// for every run, and a player with the row off sees the title screen.
    #[test]
    fn a_launcher_slot_with_the_toggle_off_arms_no_skip() {
        let _skip = SKIP_TESTS.lock().unwrap_or_else(PoisonError::into_inner);
        reset();
        host_sys::fake::reset();
        host_sys::fake::set_build("test", game_core::layout::title::BUILD);
        host_sys::fake::set_switch(save_start::SWITCH, "2");
        arm(false);
        assert_eq!(state().state, TitleSkipState::None, "the row off: no skip, whatever the launcher's slot");
        arm(true);
        assert_ne!(state().state, TitleSkipState::None, "the row on: the skip is asked for");
        reset();
        host_sys::fake::reset();
    }
}
