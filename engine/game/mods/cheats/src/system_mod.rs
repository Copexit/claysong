//! The system mod `system/cheats`: the crate's cheats and Debug rows on the game, through the native-only API
//! (`api::services::native`).
//!
//! **Its manifest.** The rows of [`crate::settings::settings`] and the permissions `memory.read` and `memory.write`
//! (the VM reads and writes the game's memory by address), `input.read` (opcode 8's buttons: the raw pad is read while
//! a running mod holds it) and `storage` (the cheats' switches).
//!
//! **Behind the crate's traits:**
//!
//! - [`crate::Memory`]: `memory_read_now` and `memory_write_now`, made at once and in the VM's order, so a read sees
//!   the run's own writes; `memory_bases` for main's and the heap's bases and the end of main's code.
//! - [`crate::Buttons`]: `pad_hid`, the controller as `HidNpadButton` bits; 0 while the Insert menu is open.
//! - [`crate::CheatSource`]: `cheat_files`, the other mods' `cheats/*.txt`, when mods were on at the start
//!   (`mods_on_at_start`: Safe start runs none). Each file is read here, at most 4 MiB.
//! - [`crate::SwitchStore`]: the mod's global storage, a key a cheat (`"cheat_2b566ca1"`: `true` or `false`). An older
//!   list's `"cheats"` is not read.
//! - [`crate::BuildId`]: the `build_id`.
//!
//! **Its life.**
//!
//! - `start`: the cheat rows put back to their defaults (they hold for the run: [`crate::settings::PER_RUN`]), the
//!   rows applied to the game's Debug knobs (`game_core::debug`), the cheats found and loaded, their log lines, the Mods
//!   tab's list published ([`crate::tab`]).
//! - `frame` (the acquire phase, once each frame the game presents): the switches the
//!   Mods tab asked for, then the cheats that are on, from the 60th frame.
//! - `setting_changed`: the rows applied again.
//! - `stop`: through the journal, the Debug knobs back to the game as shipped, the cheat action closed and the Mods
//!   tab's list emptied.
//!
//! **Stopping undoes the cheats' writes**, as every mod's: `memory_write_now` journals each write that changed
//! something, one entry an address however often a cheat writes it again (its first "before" kept), and the stop puts
//! each back where the game still holds the cheat's value. (The C left them; the game's next write of that memory was
//! its own.)

use std::cell::RefCell;
use std::io::Read as _;
use std::ops::Range;
use std::path::PathBuf;

use api::journal::Live;
use api::mods::{Mod, ModCx, ModError};
use api::services::native::CheatFile;
use api::services::{ModApi, ModStorage};
use api::settings::SettingValue;
use api::storage::Scope;

use crate::cheats::{BuildId, CheatSource, Cheats, MAX_FILE_BYTES, SwitchStore};
use crate::error::CheatError;
use crate::memory::{Memory, Region, Unmapped};
use crate::settings::{self, DEBUG_TOOLS, FREE_CAMERA, HEART_PROTECTION, MOVEMENT_SPEED, NO_CLIP_FLIGHT};
use crate::{command, debug_tab, tab};

/// The mod's id.
pub const ID: &str = "system/cheats";

/// The developer area's Autosave setting (the Debug tab's), turned off as the cheats are turned on.
const AUTOSAVE_ROW: &str = "autosave:";
/// The mod that declares it.
const AUTOSAVE_MOD: &str = "system/developer";

// ---- the rows on the game's Debug knobs ----

/// What the rows say, read once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rows {
    /// Enable cheats.
    pub tools: bool,
    /// Heart protection's row.
    pub hearts: bool,
    /// No-clip flight's row.
    pub flight: bool,
    /// Free camera's row.
    pub camera: bool,
    /// Movement speed's choice.
    pub speed: i64,
}

/// The Debug knobs the rows give: heart protection, flight, the free camera, Hero's speed and the hearts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Knobs {
    /// Hero takes no damage.
    pub hearts: bool,
    /// No-clip flight: its row (which the double-tap shortcut flips, host/nn_hid.c), while the tools are on.
    pub flight: bool,
    /// The free camera.
    pub camera: bool,
    /// Hero's speed in percent.
    pub speed: u16,
    /// The cheat action is taken.
    pub actions: bool,
}

impl Knobs {
    /// The game as shipped: what the mod's stop leaves.
    pub const OFF: Knobs = Knobs { hearts: false, flight: false, camera: false, speed: 100, actions: false };

    /// The knobs of `rows`: each the row's, while the tools are on (a test run sets the rows it needs with
    /// `LONGSHOT_SET`, as `system/cheats:debug_tools=1,system/cheats:heart_protection=1`).
    #[must_use]
    pub fn of(rows: Rows) -> Self {
        Knobs {
            hearts: rows.tools && rows.hearts,
            flight: rows.tools && rows.flight,
            camera: rows.tools && rows.camera,
            speed: if rows.tools { settings::speed_percent(rows.speed) } else { 100 },
            actions: rows.tools,
        }
    }

    /// Sets them in the game.
    pub fn apply(self) {
        game_core::debug::set_tools_on(self.actions);
        game_core::debug::set_heart_protection(self.hearts);
        game_core::debug::set_flight(self.flight);
        game_core::debug::set_free_camera(self.camera);
        game_core::debug::set_speed_percent(i32::from(self.speed));
        command::set_open(self.actions);
    }
}

// ---- the API behind the crate's traits ----

/// The game's memory through the API: read and written at once.
struct ApiMemory<'r, 'a> {
    api: RefCell<&'r mut ModApi<'a>>,
    bases: Bases,
}

/// Main's base, the end of its code, the heap's base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Bases {
    main: u64,
    code_end: u64,
    heap: u64,
}

impl Memory for ApiMemory<'_, '_> {
    fn read(&self, address: u64, buf: &mut [u8]) -> Result<(), Unmapped> {
        self.api.borrow_mut().memory_read_now(address, buf).map_err(|_| Unmapped)
    }

    fn write(&mut self, address: u64, bytes: &[u8]) -> Result<(), Unmapped> {
        self.api.get_mut().memory_write_now(address, bytes).map_err(|_| Unmapped)
    }

    fn region_base(&self, region: Region) -> u64 {
        match region {
            Region::Main => self.bases.main,
            Region::Heap => self.bases.heap,
        }
    }

    fn main_code(&self) -> Range<u64> {
        self.bases.main..self.bases.code_end
    }
}

/// The other mods' cheat files, as the API listed them.
struct Files {
    files: Vec<CheatFile>,
}

impl Files {
    fn path(&self, mod_folder: &str, file: &str) -> Option<&PathBuf> {
        self.files
            .iter()
            .find(|f| f.owner == mod_folder && f.path.file_name().is_some_and(|n| n.to_string_lossy() == file))
            .map(|f| &f.path)
    }
}

impl CheatSource for Files {
    fn mods(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for f in &self.files {
            if !out.contains(&f.owner) {
                out.push(f.owner.clone());
            }
        }
        out
    }

    fn cheat_files(&self, mod_folder: &str) -> Option<Vec<String>> {
        let names: Vec<String> = self
            .files
            .iter()
            .filter(|f| f.owner == mod_folder)
            .filter_map(|f| f.path.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        (!names.is_empty()).then_some(names)
    }

    fn read(&self, mod_folder: &str, file: &str) -> Result<Vec<u8>, CheatError> {
        let failed = |why: String| CheatError::Read { mod_folder: mod_folder.to_owned(), file: file.to_owned(), why };
        let path = self.path(mod_folder, file).ok_or_else(|| failed("it is no longer listed".into()))?;
        let f = std::fs::File::open(path).map_err(|e| failed(e.to_string()))?;
        let size = f.metadata().map_err(|e| failed(e.to_string()))?.len();
        if size > MAX_FILE_BYTES as u64 {
            return Err(CheatError::TooLarge {
                mod_folder: mod_folder.to_owned(),
                file: file.to_owned(),
                size: usize::try_from(size).unwrap_or(usize::MAX),
            });
        }
        let mut bytes = Vec::new();
        // (at most one byte more than a file may be: one that grew since is refused by the load)
        f.take(MAX_FILE_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(|e| failed(e.to_string()))?;
        Ok(bytes)
    }
}

/// The cheats' switches in the mod's global storage.
struct StoredSwitches<'s> {
    storage: ModStorage<'s>,
}

impl SwitchStore for StoredSwitches<'_> {
    fn get(&self, key: &str) -> Option<bool> {
        let kept = self.storage.get(key).ok()??;
        match &*kept {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        }
    }

    fn set(&mut self, key: &str, on: bool) {
        if let Err(e) = self.storage.set(key, if on { "true" } else { "false" }) {
            host_sys::log::warn(&format!("cheats: the switch {key} could not be kept: {e}"));
        }
    }
}

/// Whether the Insert menu is open now.
fn insert_menu_open() -> bool {
    host_sys::settings_connection::menu_open()
}

// ---- the mod ----

/// The Cheats mod.
pub struct CheatsMod {
    cheats: Option<(Cheats, Bases)>,
    /// Heart protection's row was set this run (by the player, a movie, the bridge).
    /// The start's own reset of heart protection's row: its change is not the player's.
    /// The inventory item and its count the Amount row was last set to from the game (`None`: not since the start).
    amount_shown: Option<(i64, i32)>,
    /// The inventory section whose row was chosen last: Amount is its item's.
    inventory_section: usize,
    /// The rows as last applied (at the start and each setting's change): read every frame without asking the
    /// settings five times.
    rows: Rows,
}

impl CheatsMod {
    pub(crate) fn new() -> Self {
        CheatsMod { cheats: None, amount_shown: None, inventory_section: 0, rows: Rows::default() }
    }

    fn rows(&self, cx: &mut ModCx<'_>) -> Rows {
        let s = cx.settings();
        Rows {
            tools: s.get_bool(DEBUG_TOOLS).unwrap_or(false),
            hearts: s.get_bool(HEART_PROTECTION).unwrap_or(false),
            flight: s.get_bool(NO_CLIP_FLIGHT).unwrap_or(false),
            camera: s.get_bool(FREE_CAMERA).unwrap_or(false),
            speed: match s.get(MOVEMENT_SPEED) {
                Ok(SettingValue::Int(i)) => i,
                _ => 0,
            },
        }
    }

    fn apply(&mut self, cx: &mut ModCx<'_>) {
        self.rows = self.rows(cx);
        Knobs::of(self.rows).apply();
    }

    /// The cheat rows back to their defaults: they hold for the run.
    fn reset_rows(&mut self, cx: &mut ModCx<'_>) {
        let Some(manifest) = cx.manifest() else { return };
        for d in manifest.settings.iter().filter(|d| settings::per_run(&d.key)) {
            let mut s = cx.settings();
            if s.get(&d.key).is_ok_and(|v| v != d.default)
                && let Err(e) = s.set(&d.key, &d.default)
            {
                host_sys::log::warn(&format!("cheats: the row {} could not be put back: {e}", d.key));
            }
        }
    }

    /// The cheats of the mods that were on at the start.
    fn load(cx: &mut ModCx<'_>) -> Result<Option<(Cheats, Bases)>, ModError> {
        if !cx.api.mods_on_at_start() {
            return Ok(None);
        }
        let files = Files { files: cx.api.cheat_files()? };
        if files.files.is_empty() {
            return Ok(None);
        }
        let build = match BuildId::from_hex(&cx.api.build_id()) {
            Ok(b) => b,
            Err(e) => {
                host_sys::log::warn(&format!("cheats: {e}: no cheats are read"));
                return Ok(None);
            }
        };
        let bases = match cx.api.memory_bases() {
            Ok((main, code_end, heap)) => Bases { main, code_end, heap },
            Err(e) => {
                host_sys::log::warn(&format!("cheats: the game's memory cannot be reached ({e}): no cheats run"));
                return Ok(None);
            }
        };
        let switches = StoredSwitches { storage: cx.storage(Scope::Global)? };
        let (cheats, report) = Cheats::load(&files, &build, bases.code_end.saturating_sub(bases.main), &switches);
        for line in report.log_lines(&cheats).to_string().lines() {
            host_sys::log::info(line);
        }
        Ok(Some((cheats, bases)))
    }

    /// The switches the Mods tab asked for since the last frame.
    fn switch_asked(&mut self, cx: &mut ModCx<'_>) {
        let asked = tab::take_asked();
        let Some((cheats, _)) = self.cheats.as_mut() else { return };
        if asked.is_empty() {
            return;
        }
        let mut switches = match cx.storage(Scope::Global) {
            Ok(storage) => StoredSwitches { storage },
            Err(e) => {
                host_sys::log::warn(&format!("cheats: the switches cannot be kept ({e})"));
                return;
            }
        };
        for (i, on) in asked {
            let Some(key) = cheats.cheats().get(i).map(|c| c.key().as_str().to_owned()) else { continue };
            match cheats.set(&key, on, &mut switches) {
                Ok(c) => host_sys::log::info(&format!(
                    "cheats: {}/{} {}",
                    c.mod_folder(),
                    c.name(),
                    if on { "on" } else { "off" }
                )),
                Err(e) => host_sys::log::info(&format!("cheats: {e}")),
            }
        }
        tab::publish(cheats);
    }
}

impl CheatsMod {
    /// A choice's index now (0 when it has none).
    fn choice(cx: &mut ModCx<'_>, key: &str) -> i64 {
        match cx.settings().get(key) {
            Ok(SettingValue::Int(i)) => i,
            _ => 0,
        }
    }

    /// One of the cheats' actions, taken at Hero's next update (refused, and logged, while the tools are off).
    fn act(code: i32) {
        if let Err(e) = command::run(i64::from(code), command::Origin::Menu) {
            host_sys::log::warn(&format!("cheats: the action {code} is refused: {e}"));
        }
    }

    /// The inventory item Amount is about (its place in `debug.json`'s items), `-1` none.
    fn inventory_item(&self, cx: &mut ModCx<'_>) -> i64 {
        let key = debug_tab::INVENTORY_SECTIONS.get(self.inventory_section).copied().unwrap_or_default();
        let choice = Self::choice(cx, key);
        debug_tab::item_at(debug_tab::data(), self.inventory_section, choice)
            .and_then(|i| i64::try_from(i).ok())
            .unwrap_or(-1)
    }

    /// The Amount row follows the chosen item's count as the game has it (when it moved, or another item was chosen).
    fn show_amount(&mut self, cx: &mut ModCx<'_>) {
        let item = self.inventory_item(cx);
        let counts = game_core::travel::inventory().counts;
        let have = usize::try_from(item).ok().and_then(|i| counts.get(i).copied().flatten()).unwrap_or(0);
        if self.amount_shown == Some((item, have)) {
            return;
        }
        self.amount_shown = Some((item, have));
        if let Err(e) = cx.settings().set(debug_tab::INVENTORY_AMOUNT, &SettingValue::Int(i64::from(have))) {
            host_sys::log::warn(&format!("cheats: the Amount row could not follow the game: {e}"));
        }
    }

    /// The player set the Amount row: the game's count of the chosen item set to it.
    fn set_amount(&mut self, cx: &mut ModCx<'_>) {
        let item = self.inventory_item(cx);
        let want = i32::try_from(Self::choice(cx, debug_tab::INVENTORY_AMOUNT)).unwrap_or(0);
        let Some(i) = usize::try_from(item).ok() else { return };
        let Some(have) = game_core::travel::inventory().counts.get(i).copied().flatten() else {
            host_sys::log::info("cheats: load a save to edit the inventory");
            return;
        };
        if self.amount_shown == Some((item, want)) {
            return; // (the row following the game, not the player)
        }
        let amount = debug_tab::data().items.get(i).is_some_and(|it| it.amount);
        for code in debug_tab::inventory_actions(i, amount, have, want) {
            Self::act(code);
        }
        self.amount_shown = Some((item, want));
    }
}

impl Mod for CheatsMod {
    fn start(&mut self, cx: &mut ModCx<'_>) -> Result<(), ModError> {
        self.reset_rows(cx);
        // (the knobs, the action and the list back to the game as shipped whenever the mod stops, a fault included)
        cx.journal().live(Live {
            what: "the cheats' knobs and the cheats' list".into(),
            undo: Box::new(|_, _| {
                Knobs::OFF.apply();
                tab::clear();
            }),
        });
        self.apply(cx);
        self.cheats = Self::load(cx)?;
        if let Some((cheats, _)) = &self.cheats {
            tab::publish(cheats);
        }
        Ok(())
    }

    fn frame(&mut self, cx: &mut ModCx<'_>) {
        self.switch_asked(cx);
        if self.rows.tools {
            self.show_amount(cx);
        }
        let Some((cheats, bases)) = self.cheats.as_mut() else { return };
        if !cheats.any_on() {
            return;
        }
        let held: u64 = if insert_menu_open() { 0 } else { cx.api.pad_hid().ok().flatten().unwrap_or(0) };
        let mut mem = ApiMemory { api: RefCell::new(&mut cx.api), bases: *bases };
        // (how each run ended is not logged: a cheat whose pointer is not there yet ends every frame until it is)
        let _ = cheats.frame(&mut mem, &held);
    }

    fn setting_changed(&mut self, cx: &mut ModCx<'_>, key: &str) {
        if let Some(code) = debug_tab::action_of(key, |k| Self::choice(cx, k)) {
            Self::act(code);
            return;
        }
        match key {
            debug_tab::INVENTORY_AMOUNT => return self.set_amount(cx),
            k if debug_tab::INVENTORY_SECTIONS.contains(&k) => {
                self.inventory_section = debug_tab::INVENTORY_SECTIONS.iter().position(|s| *s == k).unwrap_or(0);
                self.amount_shown = None;
                return self.show_amount(cx);
            }
            k if debug_tab::KEYS.contains(&k) => return,
            // (the tools can change progress: the Debug tab's Autosave, the developer area's setting, goes off with them)
            DEBUG_TOOLS
                if cx.settings().get_bool(DEBUG_TOOLS).unwrap_or(false)
                    && cx.settings().set_of(AUTOSAVE_MOD, AUTOSAVE_ROW, &SettingValue::Bool(false)).is_err() =>
            {
                host_sys::log::warn("cheats: the Autosave row could not be turned off with the cheats");
            }
            _ => {}
        }
        self.apply(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ON: Rows = Rows { tools: true, hearts: true, flight: true, camera: true, speed: 3 };

    #[test]
    fn the_knobs_need_the_tools() {
        let k = Knobs::of(ON);
        assert_eq!(k, Knobs { hearts: true, flight: true, camera: true, speed: 200, actions: true });
        let off = Knobs::of(Rows { tools: false, ..ON });
        assert_eq!(off, Knobs::OFF, "the tools off put everything away");
    }

    /// (one test sets the game's knobs: they are the process's)
    #[test]
    fn the_knobs_reach_the_game_flight_and_the_tools_too() {
        Knobs::of(ON).apply();
        assert!(game_core::debug::flight(), "the flight row on, the tools on: Hero flies");
        assert!(
            game_core::debug::tools_on() && game_core::debug::free_camera() && game_core::debug::hearts_protected()
        );
        assert_eq!(game_core::debug::speed_percent(), 200);
        Knobs::of(Rows { flight: false, ..ON }).apply();
        assert!(!game_core::debug::flight(), "the row off (the shortcut's landing): he lands");
        Knobs::OFF.apply();
        assert!(!game_core::debug::flight() && !game_core::debug::tools_on() && !game_core::debug::free_camera());
        assert_eq!(game_core::debug::speed_percent(), 100);
    }

    #[test]
    fn the_manifest() {
        let m = crate::manifest();
        assert_eq!(m.id, ID);
        for p in ["memory.read", "memory.write", "input.read", "storage"] {
            assert!(m.permissions.contains(&p), "{p}");
        }
        assert_eq!(m.settings.first().map(|s| s.key.as_ref()), Some(DEBUG_TOOLS));
    }

    #[test]
    fn files_are_grouped_by_their_mod() {
        let f = |owner: &str, name: &str| CheatFile {
            owner: owner.into(),
            path: PathBuf::from(format!("/m/{owner}/cheats/{name}")),
        };
        let files = Files { files: vec![f("A", "x.txt"), f("A", "y.txt"), f("B", "x.txt")] };
        assert_eq!(files.mods(), ["A", "B"]);
        assert_eq!(files.cheat_files("A"), Some(vec!["x.txt".to_owned(), "y.txt".to_owned()]));
        assert_eq!(files.cheat_files("C"), None);
        assert_eq!(files.read("C", "x.txt").map_err(|e| e.code()), Err("cheats.read"));
    }
}
