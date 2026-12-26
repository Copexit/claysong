//! The game held still, and its 2D layer hidden, for mods: what `game.pause()` and the UI's `hideGameHud()` stand on.
//! docs/dev/reference/camera.md says how each was found; [`crate::layout::pause`] has the layouts.
//!
//! - **The pause** is the game's own pause manager (the one its pause menu, its loads and its events ask): a pause is
//!   asked for by its type's name hash and counted, and while a type's count is above 0 the systems its row of the
//!   table `System/CombinationDataTableData/Default_engine__system__PauseConfig` marks stop (actors, effects, timers,
//!   sound, events, the UI's update ...). The type taken is `DebugPause`, the developers' own: it stops the actors and
//!   the game's timers and keeps the 3D drawn. It also stops the game's camera, which would leave a mod's camera
//!   override nothing to write into: while a mod holds it, `DebugPause`'s row is given the camera back (its bit
//!   cleared in the manager's copy of the row, put back after the release), as the game's `ClickPause` already has it
//!   (actors stopped, the camera running).
//! - **The HUD** is the game's 2D UI layer (`Layer2D`, one of the layers `Main`, `UI_3D`, `Layer3D` and `Layer2D` its
//!   event action `OneShotSetLayerVisible` shows and hides): hidden through that action, and put back after as it was.
//!
//! Both are asked for and given back on the game's main thread at the acquire phase (a call into the game needs a
//! guest thread). With no mod holding either, nothing here runs.

use core::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use game_sites::{MainCell, MainThread};

use crate::call::{self, Caller, OwnThread};
use crate::layout::pause as layout;
use crate::locations::Location;
use crate::mem;

/// What this build provides (bits of [`features`]).
pub mod feature {
    /// [`hold`](super::hold): the pause manager's request and release.
    pub const HOLD: u32 = 1 << 0;
    /// [`hud_hide`](super::hud_hide): `OneShotSetLayerVisible`.
    pub const HUD: u32 = 1 << 1;
    /// [`types`](super::types): the pause manager read (its build: the request's).
    pub const READ: u32 = 1 << 2;
    /// [`hud_shown`](super::hud_shown): `Layer2D` read (its build: `OneShotSetLayerVisible`'s).
    pub const HUD_READ: u32 = 1 << 3;
}

/// What this build provides, as [`feature`] bits (`game_pause_features`).
#[must_use]
pub fn features() -> u32 {
    let hold = Location::pause_request.func().is_some() && Location::pause_release.func().is_some();
    let hud = Location::pause_layerSetVisible.func().is_some();
    (if hold { feature::HOLD | feature::READ } else { 0 }) | (if hud { feature::HUD | feature::HUD_READ } else { 0 })
}

// ---- the pause types ----

/// One of the game's pause types (the pause table's columns, docs/dev/reference/camera.md), in the order of their
/// bits in [`types`]' answer. The pause menu asks for `PreGamePause`, `GamePause` and `PostGamePause` in turn; the
/// game over screen `GameOverPause`; loads, warps and events the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "each is the game's own pause type of its name (PauseType::name)")]
pub enum PauseType {
    Click,
    Debug,
    EventBancChange,
    EventDisableController,
    EventDisableControllerCamera,
    EventPlayMovie,
    EventSetupOrRestore,
    GameOver,
    Game,
    Loading,
    PostGame,
    PreGame,
    ResetGimmick,
    ResetGimmickFromScript,
    SceneBeginning,
    SceneTransition,
    SystemWhileLoading,
    UpdateBancResource,
    UpdateResource,
    Warp,
}

impl PauseType {
    /// Every type, in their bits' order.
    pub const ALL: [PauseType; 20] = [
        PauseType::Click,
        PauseType::Debug,
        PauseType::EventBancChange,
        PauseType::EventDisableController,
        PauseType::EventDisableControllerCamera,
        PauseType::EventPlayMovie,
        PauseType::EventSetupOrRestore,
        PauseType::GameOver,
        PauseType::Game,
        PauseType::Loading,
        PauseType::PostGame,
        PauseType::PreGame,
        PauseType::ResetGimmick,
        PauseType::ResetGimmickFromScript,
        PauseType::SceneBeginning,
        PauseType::SceneTransition,
        PauseType::SystemWhileLoading,
        PauseType::UpdateBancResource,
        PauseType::UpdateResource,
        PauseType::Warp,
    ];

    /// Its name as the game's table names it (`"GamePause"`).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            PauseType::Click => "ClickPause",
            PauseType::Debug => "DebugPause",
            PauseType::EventBancChange => "EventBancChangePause",
            PauseType::EventDisableController => "EventDisableController",
            PauseType::EventDisableControllerCamera => "EventDisableController_Camera",
            PauseType::EventPlayMovie => "EventPlayMovie",
            PauseType::EventSetupOrRestore => "EventSetupOrRestore",
            PauseType::GameOver => "GameOverPause",
            PauseType::Game => "GamePause",
            PauseType::Loading => "LoadingPause",
            PauseType::PostGame => "PostGamePause",
            PauseType::PreGame => "PreGamePause",
            PauseType::ResetGimmick => "ResetGimmick",
            PauseType::ResetGimmickFromScript => "ResetGimmickFromScript",
            PauseType::SceneBeginning => "SceneBeginning",
            PauseType::SceneTransition => "SceneTransition",
            PauseType::SystemWhileLoading => "SystemPauseWhileLoading",
            PauseType::UpdateBancResource => "UpdateBancResource",
            PauseType::UpdateResource => "UpdateResourcePause",
            PauseType::Warp => "WarpPause",
        }
    }

    /// Its bit in [`types`]' answer.
    #[must_use]
    pub const fn bit(self) -> u32 {
        1 << self as u32
    }
}

/// The types that are the game's own pause as a player sees one: the pause menu's three and the game over screen's.
pub const MENU_TYPES: u32 =
    PauseType::PreGame.bit() | PauseType::Game.bit() | PauseType::PostGame.bit() | PauseType::GameOver.bit();

/// A type's name (`game_pause_type_name`).
#[must_use]
pub const fn type_name(t: PauseType) -> &'static str {
    t.name()
}

/// The types' names' hashes (the game's MurmurHash3), made at the first read.
fn type_hashes() -> &'static [u32; 20] {
    static HASHES: OnceLock<[u32; 20]> = OnceLock::new();
    HASHES.get_or_init(|| PauseType::ALL.map(|t| crate::flags::hash(t.name().as_bytes())))
}

/// The pause manager now, `None` before the game made it.
fn manager() -> Option<u64> {
    mem::read_ptr(Location::pause_manager.addr(), 0)
}

/// The types whose count in the pause manager is above 0 now, as [`PauseType::bit`]s (`game_pause_types`): `None`
/// when not read (no manager yet, a table past any size). `DebugPause` is counted too: a mod's `game.pause()` holds
/// it. Every read bounded, any thread; one pass over the manager's entries (20 in this build).
#[must_use]
pub fn types() -> Option<u32> {
    if features() & feature::READ == 0 {
        return None;
    }
    types_of(manager()?)
}

fn types_of(mgr: u64) -> Option<u32> {
    let hashes = type_hashes();
    let n = layout::MGR_COUNT.read(mgr)?;
    let entries = layout::MGR_ENTRIES.read_ptr(mgr)?;
    if n > layout::PAUSE_TYPES_MAX {
        return None;
    }
    let mut held = 0u32;
    for i in 0..u64::from(n) {
        // (an entry read whole, in one copy: its hash and its count)
        let mut e = [0u8; layout::ENTRY_SIZE as usize];
        if !mem::read_bytes(entries, layout::ENTRY_SIZE * i, &mut e) {
            return None;
        }
        let u32_at = |f: crate::mem::Field<u32>| {
            let o = f.offset() as usize;
            u32::from_le_bytes([e[o], e[o + 1], e[o + 2], e[o + 3]])
        };
        if u32_at(layout::ENTRY_COUNT) & layout::ENTRY_COUNT_MASK == 0 {
            continue;
        }
        let hash = u32_at(layout::ENTRY_HASH);
        for (t, h) in PauseType::ALL.iter().zip(hashes) {
            if *h == hash {
                held |= t.bit();
            }
        }
    }
    Some(held)
}

/// The pause manager's entry of a type, by its hash (`game_pause_entry`): its address, `None` when it has none.
#[must_use]
pub fn entry(mgr: u64, type_hash: u32) -> Option<u64> {
    let n = layout::MGR_COUNT.read(mgr)?;
    let entries = layout::MGR_ENTRIES.read_ptr(mgr)?;
    if n > layout::PAUSE_TYPES_MAX {
        return None;
    }
    for i in 0..u64::from(n) {
        let e = entries.checked_add(layout::ENTRY_SIZE * i)?;
        if layout::ENTRY_HASH.read(e)? == type_hash {
            return Some(e);
        }
    }
    None
}

/// The bit of a row of the pause table, by its hash (`game_pause_row_bit`): 0 to 127, `None` when it has none.
#[must_use]
pub fn row_bit(mgr: u64, row: u32) -> Option<u32> {
    let keys = layout::MGR_ROW_KEYS.read_ptr(mgr)?;
    let bits = layout::MGR_ROW_BITS.read_ptr(mgr)?;
    let cap = layout::MGR_ROW_CAP.read(mgr)?;
    if cap == 0 || cap > layout::PAUSE_TYPES_MAX || row == 0 {
        return None;
    }
    let mut i = row % cap;
    for _ in 0..cap {
        let key = mem::read::<u32>(keys, 4 * u64::from(i))?;
        if key == 0 {
            return None;
        }
        if key == row {
            let b = mem::read::<u8>(bits, u64::from(i))?;
            return (b < 128).then_some(u32::from(b));
        }
        i = if i + 1 < cap { i + 1 } else { 0 };
    }
    None
}

// ---- the pause ----

/// The pause a mod holds: `DebugPause`'s entry, and its camera bit when it was cleared for the hold.
#[derive(Debug, Default)]
struct Hold {
    held: bool,
    /// The mask's word that holds the camera's bit, and the bit, when it was cleared (to set again after).
    cleared: Option<(u64, u32)>,
}

static HOLD: MainCell<Hold> = MainCell::new(Hold { held: false, cleared: None });
static HELD: AtomicBool = AtomicBool::new(false);

/// Nothing held and the HUD not hidden, for a fake game's new world (the feature `fake`): what a game's start has.
#[cfg(feature = "fake")]
pub fn fake_reset(main: &MainThread) {
    *HOLD.borrow(main) = Hold::default();
    HELD.store(false, Ordering::Relaxed);
    HUD_HIDDEN.store(false, Ordering::Relaxed);
    HUD_WAS.store(false, Ordering::Relaxed);
}

/// Whether [`hold`] holds the game now (`game_pause_held`): any thread.
#[must_use]
pub fn held() -> bool {
    HELD.load(Ordering::Relaxed)
}

/// Sets or clears `bit` of the mask's word at `word`.
fn mask_set(word: u64, bit: u32, on: bool) {
    let Some(w) = mem::read::<u32>(word, 0) else { return };
    let _ = mem::write::<u32>(word, 0, if on { w | bit } else { w & !bit });
}

/// Whether this thread is a guest thread, which a call into the game needs.
fn on_guest_thread() -> bool {
    !host_sys::call::current_ctx().is_null()
}

/// The game held still (`on`) or let go (`game_pause_hold`). Called at the first hold and after the last: `true` done;
/// `false` when the game cannot now (no pause manager yet, no `DebugPause` in its table, not a guest thread: nothing
/// was changed).
pub fn hold(main: &MainThread, on: bool) -> bool {
    let mut h = HOLD.borrow(main);
    if on && !h.held && (features() & feature::HOLD == 0 || !on_guest_thread()) {
        return false;
    }
    let done = hold_with(&mut OwnThread, &mut h, on);
    HELD.store(h.held, Ordering::Relaxed);
    done
}

fn hold_with(caller: &mut impl Caller, h: &mut Hold, on: bool) -> bool {
    if !on {
        if !h.held {
            return true;
        }
        if call::pause::release(caller, layout::DEBUG_PAUSE).is_err() {
            return false;
        }
        // (the mask put back after the release: the manager sees the same rows go as it saw come)
        if let Some((word, bit)) = h.cleared {
            mask_set(word, bit, true);
        }
        *h = Hold::default();
        return true;
    }
    if h.held {
        return true;
    }
    let Some(mgr) = manager() else { return false };
    let Some(debug) = entry(mgr, layout::DEBUG_PAUSE) else { return false };
    // (the camera's row cleared from DebugPause's mask while held, when it is set there)
    let mut cleared = None;
    if let Some(row) = row_bit(mgr, layout::ROW_CAMERA) {
        let word = debug + layout::ENTRY_MASK_AT + 4 * u64::from(row >> 5);
        let bit = 1u32 << (row & 31);
        if mem::read::<u32>(word, 0).is_some_and(|w| w & bit != 0) {
            mask_set(word, bit, false);
            cleared = Some((word, bit));
        }
    }
    if call::pause::request(caller, layout::DEBUG_PAUSE).is_err() {
        if let Some((word, bit)) = cleared {
            mask_set(word, bit, true);
        }
        return false;
    }
    *h = Hold { held: true, cleared };
    true
}

// ---- the HUD ----

/// The render layer of a name hash (`game_layer_of`): its address, `None` when it has none.
#[must_use]
pub fn layer_of(name: u32) -> Option<u64> {
    let names = layout::NAMES.read_ptr(mem::read_ptr(Location::pause_layerNames.addr(), 0)?)?;
    let live = layout::NAMES_LIVE.read(names).unwrap_or(0);
    let index = (0..layout::NAMES_LISTS).filter(|i| (live >> i) & 1 != 0).find_map(|i| {
        let list = mem::read_ptr(names, layout::NAMES_LISTS_AT + 8 * u64::from(i))?;
        let n = layout::LIST_COUNT.read(list).unwrap_or(0);
        let cap = layout::LIST_CAP.read(list).unwrap_or(0);
        let hashes = layout::LIST_HASHES.read_ptr(list)?;
        // (as the action: 1 to cap names)
        if n < 1 || n > cap || n > layout::LAYER_NAMES_MAX {
            return None;
        }
        for k in 0..u64::from(n) {
            let h = mem::read::<u32>(hashes, 4 * k)?;
            if h == name {
                return Some(i64::from(layout::LIST_INDEX.read(list).unwrap_or(0)));
            }
        }
        None
    })?;
    if index < 0 {
        return None;
    }
    let layers = mem::read_ptr(Location::pause_layerList.addr(), 0)?;
    let count = layout::LAYERS_COUNT.read(layers)?;
    let array = layout::LAYERS_ARRAY.read_ptr(layers)?;
    if count == 0 {
        return None;
    }
    // (an index past the count reads the first layer, as the game's own action does)
    let at = if (index as u64) < u64::from(count) { index as u64 } else { 0 };
    mem::read_ptr(array, 8 * at)
}

/// Whether a layer is shown: its flags' bit 0, `None` when not read.
fn layer_shown(layer: Option<u64>) -> Option<bool> {
    layout::LAYER_FLAGS.read(layer?).map(|v| v & 1 != 0)
}

/// `Layer2D` shown or hidden by the game's own action, called as an event would: its parameters below the caller's
/// stack (at `sp`), read through pointers.
fn layer_set(caller: &mut impl Caller, sp: u64, shown: bool) -> bool {
    let Some(event) = sp.checked_sub(layout::EVENT_SIZE).map(|a| a & !0xf) else { return false };
    if mem::at(event, 0, layout::EVENT_SIZE).is_none() {
        return false;
    }
    let written = mem::write_bytes(event, 0, &[0u8; layout::EVENT_SIZE as usize])
        && layout::EVENT_LAYER_PTR.write(event, event + layout::EVENT_LAYER.offset())
        && layout::EVENT_VISIBLE_PTR.write(event, event + layout::EVENT_VISIBLE.offset())
        && layout::EVENT_LAYER.write(event, layout::LAYER_2D)
        && layout::EVENT_VISIBLE.write(event, u32::from(shown));
    written && call::pause::layer_set_visible(caller, event).is_ok()
}

/// The HUD as the mods hid it: whether hidden, and what it is put back to (shown when it was, or the game showed it
/// since). Atomics, so [`hud_shown`] reads them from any thread.
static HUD_HIDDEN: AtomicBool = AtomicBool::new(false);
static HUD_WAS: AtomicBool = AtomicBool::new(false);

/// The game's 2D layer hidden (`on`), or put back as it was (`game_hud_hide`): `true` done; `false` when it cannot
/// now (no such layer yet, not a guest thread).
pub fn hud_hide(_main: &MainThread, on: bool) -> bool {
    if !on {
        if !HUD_HIDDEN.load(Ordering::Relaxed) {
            return true;
        }
        if HUD_WAS.load(Ordering::Relaxed) && !own_layer_set(true) {
            return false;
        }
        HUD_HIDDEN.store(false, Ordering::Relaxed);
        HUD_WAS.store(false, Ordering::Relaxed);
        return true;
    }
    if HUD_HIDDEN.load(Ordering::Relaxed) {
        return true;
    }
    if features() & feature::HUD == 0 || !on_guest_thread() {
        return false;
    }
    let Some(shown) = layer_shown(layer_of(layout::LAYER_2D)) else { return false };
    if shown && !own_layer_set(false) {
        return false;
    }
    HUD_WAS.store(shown, Ordering::Relaxed);
    HUD_HIDDEN.store(true, Ordering::Relaxed);
    true
}

/// [`layer_set`] on the calling guest thread, below its own stack.
fn own_layer_set(shown: bool) -> bool {
    guest::own_thread_sp().is_some_and(|sp| layer_set(&mut OwnThread, sp, shown))
}

/// Whether the game shows its 2D layer, as the game itself last had it (`game_hud_shown`): `None` when not read (no
/// such layer yet). While [`hud_hide`] holds it hidden, what the game last asked for (the layer's bit is the mods'
/// then).
#[must_use]
pub fn hud_shown() -> Option<bool> {
    if features() & feature::HUD_READ == 0 {
        return None;
    }
    if HUD_HIDDEN.load(Ordering::Relaxed) {
        return Some(HUD_WAS.load(Ordering::Relaxed));
    }
    layer_shown(layer_of(layout::LAYER_2D))
}

/// Each frame while hidden, at the acquire phase (`game_hud_frame`): the layer hidden again if the game showed it (an
/// event's action), and what it is put back to after made what the game last asked.
pub fn hud_frame(_main: &MainThread) {
    if !HUD_HIDDEN.load(Ordering::Relaxed) {
        return;
    }
    if layer_shown(layer_of(layout::LAYER_2D)) == Some(true) {
        // (the game showed it: hidden again, and shown after)
        HUD_WAS.store(true, Ordering::Relaxed);
        let _ = own_layer_set(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locations::fake as locations;
    use host_sys::call::CallResult;
    use host_sys::fake;

    const MGR: u64 = 0x8000_0000;
    const ENTRIES: u64 = 0x8001_0000;
    const KEYS: u64 = 0x8002_0000;
    const BITS: u64 = 0x8003_0000;
    const SLOT: u64 = 0x8004_0000;

    /// A pause manager with `types` (hash, count) entries, and the Camera row at bit `camera_bit`.
    fn make_manager(types: &[(u32, u32)], camera_bit: u8) {
        fake::reset();
        locations::reset();
        for a in [MGR, ENTRIES, KEYS, BITS, SLOT] {
            fake::map(a, 0x1000);
        }
        fake::write_u64(SLOT, MGR);
        locations::set(Location::pause_manager, SLOT);
        fake::write_u32(MGR, types.len() as u32);
        fake::write_u64(MGR + 8, ENTRIES);
        for (i, &(hash, count)) in types.iter().enumerate() {
            let e = ENTRIES + 0x20 * i as u64;
            fake::write_u32(e + 8, hash);
            fake::write_u32(e + 0x1c, count);
        }
        let cap = 16u32;
        fake::write_u64(MGR + 0x10, KEYS);
        fake::write_u64(MGR + 0x18, BITS);
        fake::write_u32(MGR + 0x24, cap);
        let slot = u64::from(layout::ROW_CAMERA % cap);
        fake::write_u32(KEYS + 4 * slot, layout::ROW_CAMERA);
        fake::write(BITS + slot, &[camera_bit]);
    }

    #[test]
    fn the_held_types_are_those_counted() {
        let game = crate::flags::hash(b"GamePause");
        make_manager(&[(layout::DEBUG_PAUSE, 0), (game, 0x8000_0001), (0x1234, 5)], 40);
        assert_eq!(types_of(MGR), Some(PauseType::Game.bit()));
        assert_ne!(types_of(MGR).unwrap() & MENU_TYPES, 0);
        // (the count's top bit alone is no request)
        make_manager(&[(game, 0x8000_0000)], 40);
        assert_eq!(types_of(MGR), Some(0));
        fake::write_u32(MGR, layout::PAUSE_TYPES_MAX + 1);
        assert_eq!(types_of(MGR), None, "a table past any size");
    }

    #[test]
    fn entries_and_rows_are_found() {
        make_manager(&[(0x10, 0), (layout::DEBUG_PAUSE, 0)], 40);
        assert_eq!(entry(MGR, layout::DEBUG_PAUSE), Some(ENTRIES + 0x20));
        assert_eq!(entry(MGR, 0x99), None);
        assert_eq!(row_bit(MGR, layout::ROW_CAMERA), Some(40));
        assert_eq!(row_bit(MGR, 0x77), None, "an empty slot ends the walk");
        assert_eq!(row_bit(MGR, 0), None);
        make_manager(&[], 200);
        assert_eq!(row_bit(MGR, layout::ROW_CAMERA), None, "a bit past 127 is none");
    }

    #[test]
    fn a_hold_clears_the_camera_row_and_its_release_puts_it_back() {
        make_manager(&[(layout::DEBUG_PAUSE, 0)], 40);
        let word = ENTRIES + layout::ENTRY_MASK_AT + 4;
        fake::write_u32(word, (1 << 8) | 1);
        fake::add_function(0x8100_0000, |a| CallResult {
            x0: u64::from(a[0] == u64::from(layout::DEBUG_PAUSE)),
            ..CallResult::default()
        });
        fake::add_function(0x8100_0010, |_| CallResult::default());
        locations::set(Location::pause_request, 0x8100_0000);
        locations::set(Location::pause_release, 0x8100_0010);
        let mut raw = guest::Ctx::zeroed();
        let mut g = guest::GuestCtx::new(&mut raw);
        let mut h = Hold::default();
        assert!(hold_with(&mut g, &mut h, true));
        assert!(h.held);
        assert_eq!(fake::read(word, 4), 1u32.to_le_bytes(), "bit 40 (word 1, bit 8) cleared, the rest kept");
        assert!(hold_with(&mut g, &mut h, true), "held already");
        assert!(hold_with(&mut g, &mut h, false));
        assert!(!h.held);
        assert_eq!(fake::read(word, 4), ((1u32 << 8) | 1).to_le_bytes(), "put back after the release");
        assert!(hold_with(&mut g, &mut h, false), "nothing held: done");
    }

    #[test]
    fn a_refused_request_puts_the_row_back() {
        make_manager(&[(layout::DEBUG_PAUSE, 0)], 3);
        let word = ENTRIES + layout::ENTRY_MASK_AT;
        fake::write_u32(word, 1 << 3);
        let mut raw = guest::Ctx::zeroed();
        let mut g = guest::GuestCtx::new(&mut raw);
        let mut h = Hold::default();
        assert!(!hold_with(&mut g, &mut h, true), "no request in this build");
        assert_eq!(fake::read(word, 4), (1u32 << 3).to_le_bytes());
        assert!(!h.held);
    }

    #[test]
    fn the_2d_layer_is_found_by_its_name() {
        const NAMES_SLOT: u64 = 0x8100_0000;
        const NAMES: u64 = 0x8101_0000;
        const LIST: u64 = 0x8102_0000;
        const HASHES: u64 = 0x8103_0000;
        const LAYERS_SLOT: u64 = 0x8104_0000;
        const LAYERS: u64 = 0x8105_0000;
        const ARRAY: u64 = 0x8106_0000;
        const LAYER: u64 = 0x8107_0000;
        fake::reset();
        locations::reset();
        for a in [NAMES_SLOT, NAMES, LIST, HASHES, LAYERS_SLOT, LAYERS, ARRAY, LAYER] {
            fake::map(a, 0x1000);
        }
        locations::set(Location::pause_layerNames, NAMES_SLOT);
        locations::set(Location::pause_layerList, LAYERS_SLOT);
        // ([names slot] + 0x38 holds the names)
        fake::write_u64(NAMES_SLOT, NAMES);
        fake::write_u64(NAMES + 0x38, NAMES + 0x200);
        let names = NAMES + 0x200;
        fake::write_u32(names + 0x108, 1 << 3);
        fake::write_u64(names + 0x08 + 8 * 3, LIST);
        fake::write_u32(LIST, 4);
        fake::write_u64(LIST + 0x08, HASHES);
        fake::write_u32(LIST + 0x10, 2);
        fake::write_u32(LIST + 0x38, 1);
        fake::write_u32(HASHES, 0x11);
        fake::write_u32(HASHES + 4, layout::LAYER_2D);
        fake::write_u64(LAYERS_SLOT, LAYERS);
        fake::write_u32(LAYERS + 0x20, 2);
        fake::write_u64(LAYERS + 0x28, ARRAY);
        fake::write_u64(ARRAY + 8, LAYER);
        fake::write(LAYER + 0x88, &[1, 0]);
        assert_eq!(layer_of(layout::LAYER_2D), Some(LAYER));
        assert_eq!(layer_shown(layer_of(layout::LAYER_2D)), Some(true));
        assert_eq!(layer_of(0x99), None);
        fake::write_u32(names + 0x108, 0);
        assert_eq!(layer_of(layout::LAYER_2D), None, "a list that is not live");
    }

    #[test]
    fn the_layer_is_set_through_the_action_with_its_parameters() {
        const STACK: u64 = 0x8200_0000;
        fake::reset();
        locations::reset();
        fake::map(STACK, 0x1000);
        let sp = STACK + 0x800;
        fake::add_function(0x8300_0000, move |a| {
            let event = a[0];
            let layer_ptr = u64::from_le_bytes(fake::read(event + 0x20, 8).try_into().unwrap());
            let visible_ptr = u64::from_le_bytes(fake::read(event + 0x28, 8).try_into().unwrap());
            let layer = u32::from_le_bytes(fake::read(layer_ptr, 4).try_into().unwrap());
            let visible = u32::from_le_bytes(fake::read(visible_ptr, 4).try_into().unwrap());
            CallResult {
                x0: u64::from(layer == layout::LAYER_2D && visible == 0 && event < sp),
                ..CallResult::default()
            }
        });
        locations::set(Location::pause_layerSetVisible, 0x8300_0000);
        let mut raw = guest::Ctx::zeroed();
        let mut g = guest::GuestCtx::new(&mut raw);
        assert!(layer_set(&mut g, sp, false));
        assert!(!layer_set(&mut g, 0x10, false), "no stack to put the parameters on");
    }

    #[test]
    fn the_types_names_are_in_their_bits_order() {
        assert_eq!(type_name(PauseType::Debug), "DebugPause");
        assert_eq!(type_hashes()[PauseType::Debug as usize], layout::DEBUG_PAUSE);
        assert_eq!(PauseType::ALL.len(), 20);
        for (i, t) in PauseType::ALL.iter().enumerate() {
            assert_eq!(*t as usize, i);
        }
    }
}
