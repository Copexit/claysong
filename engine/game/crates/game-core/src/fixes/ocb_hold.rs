//! The neighbouring map the OptimizeChangeBank thread preloads, kept while the game's choice only flickers.
//!
//! OptimizeChangeBancMgr (vtable 0x84bc1a28) preloads one neighbouring map at a time: its layouts, then every actor
//! pack and model in them, set up on its own thread (f_8002f7a0). Its per-frame update (f_832b9880) picks that map among
//! up to 16 units the current map lists, from Hero's position (+0x1ce8) and velocity (+0x1cf4): of the units whose
//! radius he is in, the one he moves towards while he moves faster than 4 or for a while after (+0x1d38), else the
//! nearest. Then it asks for that unit (f_832ba540) and lets go of every other one asked for before (f_832ba400).
//! Asking for another map than the one loading or loaded cancels it (state +0x2c = 5): the thread lets go of
//! everything it set up, and then loads the new one from the start. When the choice flips back, the first map is
//! read, decompressed and set up again. So a choice that flickers between two neighbours, or in and out of a radius,
//! reloads them over and over with Hero standing or circling on one spot: the loaders' ~0.8 of a core in the 4-core
//! fountain basin.
//!
//! With a hold, a choice that names another map than the one held (the one asked for: the next one, else the one
//! loading or loaded) is taken only once it has stayed the choice that long; until then the update sees the held map
//! chosen (asked for again: nothing happens; the others let go as before). Another unit naming the held map is the
//! same preload and taken at once, and a choice held back goes on with the unit that asked for the held map
//! ([`held_unit`]). A first choice (nothing held), a direct request (+0x28) and the game's other mode (+0x1d42, two
//! units in turn) are the game's own.
//!
//! "Stayed the choice" means the same manager, the same unit and the same map in it (its layout's path), seen by every
//! update without a gap longer than [`GAP_NS`]. A unit whose slot now holds another map, another manager, or a pause in
//! the updates (a loading screen, a freeze) starts its time again: a choice never inherits the time of the slot's
//! earlier occupant.
//!
//! Every string read here is the manager's own: the constructor (f_80d32c00) points each path at a buffer inside the
//! manager and nothing repoints them. Before reading, [`layout_ok`] checks that this is so (with the vtable, which
//! names the build and the class); the reads then stay inside the manager the update is running on, and follow no
//! pointer the game could have freed. Any mismatch: the game's own choice at that update.
//!
//! **The hold is a setting**: [`set_hold_ms`], which the API sets (the system mod "OCB hold's switch"); 2000 ms until
//! it does, as the C's `HOS_OCB_HOLD_MS` default; 0, the game's own choice at every frame. Another build than the one
//! the manager's layout comes from: the game's own too.
//!
//! **No neighbour is preloaded during play** unless the hidden setting `system/host-settings:ocb_preload` (the
//! switch `HOS_OCB_PRELOAD=1`) is on: then the game's preload, with the hold. The preload costs more during play
//! than it saves at an entry: every map the game reads, unpacks and writes during play is copied for the renderer,
//! and its threads take the game's cores, while an entry loads behind a fade ([`none`]).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicI64, Ordering};

use game_sites::{SiteCx, SiteFn};
use guest::GuestCtx;

use crate::fixes::high_fps::{MovieTime, SpinCell, hex};
use crate::layout::fixes::ocb as layout;
use crate::mem;

/// The hold until the API sets one, in ms (the C's `OCB_HOLD_DEFAULT_MS`).
pub const DEFAULT_HOLD_MS: i64 = 2000;
/// The longest hold, in ms.
pub const HOLD_MAX_MS: i64 = 100_000_000;
/// Updates further apart than this: a break in the choice.
pub const GAP_NS: i64 = 500_000_000;

/// The hold the API set, in ms (0: off).
static HOLD_MS: AtomicI64 = AtomicI64::new(DEFAULT_HOLD_MS);

/// Sets the hold (the setting; any thread): 0 or less, the game's own choice at every frame; at most [`HOLD_MAX_MS`].
pub fn set_hold_ms(ms: i64) {
    HOLD_MS.store(ms.clamp(0, HOLD_MAX_MS), Ordering::Relaxed);
}

/// The hold now, in ms.
#[must_use]
pub fn hold_ms() -> i64 {
    HOLD_MS.load(Ordering::Relaxed)
}

/// A hold's text in ms (`game_ocb_hold_ms`), written as the gone switch `HOS_OCB_HOLD_MS` took it: not set or
/// empty, `default_ms`; a whole number of ms (at most [`HOLD_MAX_MS`]); 0, a negative whole number or `off`: 0;
/// anything else, `default_ms`. Never below 0.
#[must_use]
pub fn parse_hold_ms(value: Option<&str>, default_ms: i64) -> i64 {
    if let Some(v) = value.filter(|v| !v.is_empty()) {
        if v == "off" {
            return 0;
        }
        let neg = v.starts_with('-');
        let digits = if neg { &v[1..] } else { v };
        let mut n: i64 = 0;
        for b in digits.bytes().take_while(u8::is_ascii_digit) {
            if n < HOLD_MAX_MS {
                n = n * 10 + i64::from(b - b'0');
            }
        }
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            return if neg { 0 } else { n.min(HOLD_MAX_MS) };
        }
    }
    default_ms.max(0)
}

/// The hold's state between updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hold {
    /// The choice that differs from the held map (-2: none).
    pub cand: i32,
    /// Its identity: the manager, the unit and the map in it ([`key`]).
    pub cand_key: u64,
    /// Since when it has been the choice.
    pub since_ns: i64,
    /// The last update that saw it.
    pub seen_ns: i64,
    /// Other choices held back.
    pub held_back: u64,
    /// Taken after the hold.
    pub taken: u64,
    /// Updates refused (a manager not laid out as known).
    pub refused: u64,
}

impl Default for Hold {
    fn default() -> Self {
        Self { cand: -2, cand_key: 0, since_ns: 0, seen_ns: 0, held_back: 0, taken: 0, refused: 0 }
    }
}

impl Hold {
    fn to_words(self) -> [u64; 7] {
        // (cand stored plus 2, so a word of 0 is "none")
        [
            (i64::from(self.cand) + 2) as u64,
            self.cand_key,
            self.since_ns as u64,
            self.seen_ns as u64,
            self.held_back,
            self.taken,
            self.refused,
        ]
    }

    fn from_words(w: &[u64]) -> Self {
        Self {
            cand: (w[0] as i64 - 2) as i32,
            cand_key: w[1],
            since_ns: w[2] as i64,
            seen_ns: w[3] as i64,
            held_back: w[4],
            taken: w[5],
            refused: w[6],
        }
    }
}

/// The unit the update goes on with (`game_ocb_pick`): `chosen` (-1: none in range; `key` its identity) or `held` (-1:
/// nothing held).
pub fn pick(s: &mut Hold, chosen: i32, key: u64, held: i32, hold_ns: i64, now_ns: i64) -> i32 {
    if hold_ns <= 0 || held < 0 || chosen == held {
        s.cand = -2;
        return chosen;
    }
    if s.cand != chosen || s.cand_key != key || now_ns - s.seen_ns > GAP_NS {
        s.cand = chosen;
        s.cand_key = key;
        s.since_ns = now_ns;
        s.held_back += 1;
    }
    s.seen_ns = now_ns;
    if now_ns - s.since_ns >= hold_ns {
        s.cand = -2;
        s.taken += 1;
        return chosen;
    }
    held
}

/// Guest reads (1, 4 or 8 bytes) for the functions below: the game's memory, a buffer in a test.
pub trait Load {
    /// The `size` bytes at `addr`, little-endian; 0 when they cannot be read.
    fn load(&self, addr: u64, size: u8) -> u64;
}

/// The game's memory, by bounded reads.
struct Guest;

impl Load for Guest {
    fn load(&self, addr: u64, size: u8) -> u64 {
        match size {
            1 => mem::read::<u8>(addr, 0).map(u64::from),
            4 => mem::read::<u32>(addr, 0).map(u64::from),
            _ => mem::read::<u64>(addr, 0),
        }
        .unwrap_or(0)
    }
}

fn slot(mgr: u64, k: i32) -> u64 {
    mgr + layout::SLOTS + layout::SLOT_SIZE * k as u64
}

/// Whether `mgr` is the manager as this file knows it (`game_ocb_layout`): its vtable, each path pointing at the
/// manager's own buffer of 0x100 bytes, a state the game has, in-use flags of 0 or 1. `false`: the game's own choice.
pub fn layout_ok(ld: &impl Load, mgr: u64) -> bool {
    if mgr == 0 || mgr & 7 != 0 || ld.load(mgr, 8) != layout::VTABLE {
        return false;
    }
    if ld.load(mgr + layout::CURRENT, 8) != mgr + layout::CURRENT_BUF
        || ld.load(mgr + layout::CURRENT_CAP, 4) != layout::PATH_MAX
        || ld.load(mgr + layout::CURRENT_LEN, 4) >= layout::PATH_MAX
    {
        return false;
    }
    if ld.load(mgr + layout::PENDING, 8) != mgr + layout::PENDING_BUF
        || ld.load(mgr + layout::PENDING_CAP, 4) != layout::PATH_MAX
    {
        return false;
    }
    if ld.load(mgr + layout::STATE, 4) > layout::STATE_MAX {
        return false;
    }
    (0..layout::UNITS).all(|k| {
        let s = slot(mgr, k);
        match ld.load(s, 1) {
            0 => true,
            1 => {
                ld.load(s + layout::SLOT_PATH, 8) == s + layout::SLOT_BUF
                    && ld.load(s + layout::SLOT_CAP, 4) == layout::PATH_MAX
            }
            _ => false,
        }
    })
}

/// Whether the two paths at `a` and `b` are the same (up to their NUL, at most [`layout::PATH_MAX`] bytes).
fn same(ld: &impl Load, a: u64, b: u64) -> bool {
    for i in 0..layout::PATH_MAX {
        let x = ld.load(a + i, 1);
        if x != ld.load(b + i, 1) {
            return false;
        }
        if x == 0 {
            return true;
        }
    }
    true
}

/// The unit (0-15) whose map the manager goes on with (`game_ocb_held`): the one asked for next (+0x1e8), else, while
/// it loads or is loaded (state 1-4), the current one (+0x70); -1 when none, or a direct request (+0x28) is in. Read
/// from the manager's own buffers: [`layout_ok`] first.
///
/// A map can be listed by more than one unit (Overworld Field lists DesertClan Valley twice: the GreatLake side and the
/// valley's gate), and the update lets go of every unit it did not choose whose +1 is set (f_832ba400, by the unit's
/// path): letting go of any unit naming the held map cancels its load. So of the units in use naming it: `chosen` when
/// it is one, the same preload; else the one asked for (+1), whose request the load is; else the first. (Taking the
/// first one where the choice names the map held that choice back for another unit of the same map, and the update
/// then cancelled the very load it had asked for, at every other update: DesertClan Valley's ~250 files read again every
/// ~76 ms at MeadowRanch Ranch.)
pub fn held_unit(ld: &impl Load, mgr: u64, chosen: i32) -> i32 {
    if ld.load(mgr + layout::DIRECT, 1) & 1 != 0 {
        return -1;
    }
    let state = ld.load(mgr + layout::STATE, 4) as u32;
    let want = if ld.load(mgr + layout::PENDING_BUF, 1) != 0 {
        mgr + layout::PENDING_BUF
    } else if (1..=4).contains(&state) && ld.load(mgr + layout::CURRENT_BUF, 1) != 0 {
        mgr + layout::CURRENT_BUF
    } else {
        return -1;
    };
    let (mut first, mut asked) = (-1, -1);
    for k in 0..layout::UNITS {
        let s = slot(mgr, k);
        if ld.load(s, 1) != 1 || !same(ld, s + layout::SLOT_BUF, want) {
            continue;
        }
        if k == chosen {
            return k;
        }
        if first < 0 {
            first = k;
        }
        if asked < 0 && ld.load(s + layout::SLOT_ASKED, 1) == 1 {
            asked = k;
        }
    }
    if asked >= 0 { asked } else { first }
}

/// The identity of the update's choice (`game_ocb_key`; 0-15, or negative: none): the manager, the unit and the map in
/// it (FNV-1a of its path).
pub fn key(ld: &impl Load, mgr: u64, chosen: i32) -> u64 {
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    h = (h ^ mgr).wrapping_mul(PRIME);
    h = (h ^ u64::from(chosen as u32)).wrapping_mul(PRIME);
    if chosen < 0 {
        return h;
    }
    let path = slot(mgr, chosen) + layout::SLOT_BUF;
    for i in 0..layout::PATH_MAX {
        let x = ld.load(path + i, 1);
        if x == 0 {
            break;
        }
        h = (h ^ x).wrapping_mul(PRIME);
    }
    h
}

/// What the manager's memory says of an update's choice: refused (not laid out as known, or a choice that is not an
/// in-use unit), or its key and the unit holding the held map.
fn classify(ld: &impl Load, mgr: u64, chosen: i32) -> Option<(u64, i32)> {
    if chosen >= layout::UNITS || !layout_ok(ld, mgr) || (chosen >= 0 && ld.load(slot(mgr, chosen), 1) != 1) {
        return None;
    }
    Some((key(ld, mgr, chosen), held_unit(ld, mgr, chosen)))
}

/// One update of the manager (`game_ocb_step`): the unit it goes on with. `chosen`: the update's own unit (0-15), any
/// negative value none. A manager this file does not know, or a choice that is not an in-use unit: the game's own,
/// counted in `refused`.
pub fn step(s: &mut Hold, ld: &impl Load, mgr: u64, chosen: i32, hold_ns: i64, now_ns: i64) -> i32 {
    if hold_ns <= 0 {
        s.cand = -2;
        return chosen;
    }
    match classify(ld, mgr, chosen) {
        None => {
            s.cand = -2;
            s.refused += 1;
            chosen
        }
        Some((key, held)) => pick(s, chosen, key, held, hold_ns, now_ns),
    }
}

/// The update's unit with no neighbour preloaded: none (-1), so the update asks for no map and lets go of the ones
/// asked for before. A manager this file does not know ([`layout_ok`]) or a direct request in: the game's own choice.
#[must_use]
pub fn none(ld: &impl Load, mgr: u64, chosen: i32) -> i32 {
    if !layout_ok(ld, mgr) || ld.load(mgr + layout::DIRECT, 1) & 1 != 0 {
        return chosen;
    }
    -1
}

/// Whether no neighbour is preloaded during play (the `ocb_preload` setting off, its default; read once, said once).
/// Another build than the one the manager's layout comes from: the game's preload (the hold's line says so).
fn no_preload() -> bool {
    static NO: OnceLock<bool> = OnceLock::new();
    *NO.get_or_init(|| {
        let on = host_sys::settings_connection::now().is_some_and(|s| s.ocb_preload != 0);
        let no = !on && build_ok();
        if no {
            host_sys::log::info(
                "ocb: no neighbouring map preloaded during play: an area loads when it is entered (the ocb_preload \
                 setting, HOS_OCB_PRELOAD=1: the game's preload)",
            );
        }
        no
    })
}

/// Whether this build is the one the manager's layout comes from (read once, said once when it is not).
fn build_ok() -> bool {
    static OK: OnceLock<bool> = OnceLock::new();
    *OK.get_or_init(|| host_sys::info::build_id() == layout::BUILD)
}

/// The state: [`Hold`] (7 words), its [`MovieTime`] (3), the updates seen with a hold, and the hold last said in the
/// log (plus 1; 0 none yet).
static STATE: SpinCell<12> = SpinCell::new();

/// preload.choice's rule (`hos_game_ocb_pick`): `chosen` the update's unit (x21, its low 32 bits; bit 31: none), `mgr`
/// the manager (x19). The unit it goes on with.
#[must_use]
pub fn ocb_pick(mgr: u64, chosen: u64) -> u64 {
    let want = chosen as u32 as i32;
    if no_preload() {
        let out = none(&Guest, mgr, want);
        return if out == want { chosen } else { u64::from(out as u32) };
    }
    let ms = hold_ms();
    let build = ms <= 0 || build_ok();
    let hold_ns = if build { ms * 1_000_000 } else { 0 };
    // (the manager's memory read before the state is taken: one update a frame, on one thread)
    let verdict = if hold_ns > 0 { Some(classify(&Guest, mgr, want)) } else { None };
    let wall = if hold_ns > 0 { host_sys::time::now_ns() } else { 0 };
    let mut lines: [Option<String>; 3] = [None, None, None];
    let out = STATE.with(|w| {
        // (the hold said in the log when it is first used and whenever the setting changes it)
        let said = (ms + 1) as u64;
        if w[11] != said {
            w[11] = said;
            lines[0] = Some(if ms > 0 && !build {
                let id = host_sys::info::build_id();
                format!(
                    "ocb: build {:.8} is not the one the preload manager's layout comes from ({:.8}): the game's own \
                     choice",
                    id,
                    layout::BUILD
                )
            } else if hold_ns > 0 {
                format!(
                    "ocb: a new neighbour to preload is taken once it stays the choice {} ms (the OCB hold setting; 0: \
                     the game's own at every frame)",
                    hold_ns / 1_000_000
                )
            } else {
                "ocb: off (the OCB hold setting): the game's own choice of a neighbour to preload at every frame"
                    .to_owned()
            });
        }
        let mut s = Hold::from_words(&w[..7]);
        let Some(verdict) = verdict else {
            s.cand = -2;
            w[..7].copy_from_slice(&s.to_words());
            return want;
        };
        let mut time = MovieTime::from_words([w[7], w[8], w[9]]);
        let now = time.now(wall);
        [w[7], w[8], w[9]] = time.to_words();
        let refused = s.refused;
        let out = match verdict {
            None => {
                s.cand = -2;
                s.refused += 1;
                want
            }
            Some((key, held)) => pick(&mut s, want, key, held, hold_ns, now),
        };
        if s.refused != refused && refused == 0 {
            lines[1] = Some(format!(
                "ocb: the preload manager at {} is not laid out as fixes/ocb_hold.rs knows it: the game's own choice \
                 at each such update",
                hex(mgr)
            ));
        }
        w[10] += 1;
        if w[10] % 18000 == 0 {
            lines[2] = Some(format!(
                "ocb: {} choices of another neighbour held back, {} taken, {} updates refused, in {} updates",
                s.held_back, s.taken, s.refused, w[10]
            ));
        }
        w[..7].copy_from_slice(&s.to_words());
        out
    });
    for line in lines.iter().flatten() {
        host_sys::log::info(line);
    }
    if out == want { chosen } else { u64::from(out as u32) }
}

/// preload.choice (before the update's test of its choice, `tbnz w21, #31`): x21 = the unit the update goes on with,
/// the held neighbour while another choice has not lasted the hold (the game's own with the hold at 0); x19 the
/// manager.
fn preload_choice_site(g: &mut GuestCtx<'_>) {
    let v = ocb_pick(g.x(layout::MANAGER_REG), g.x(layout::CHOSEN_REG));
    g.set_x(layout::CHOSEN_REG, v);
}

pub(crate) fn on_preload_choice(cx: &mut SiteCx<'_, '_>) -> i32 {
    preload_choice_site(cx.guest());
    0
}

/// This module's engine callbacks, by site (for `engine::install`).
pub(crate) const ENGINE_CALLBACKS: &[(&str, SiteFn)] = &[("preload.choice", on_preload_choice)];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// A manager in a test's memory: bytes by address, little-endian.
    #[derive(Default)]
    struct Mem(HashMap<u64, u8>);

    impl Mem {
        fn put(&mut self, at: u64, v: u64, size: u8) {
            for i in 0..u64::from(size) {
                self.0.insert(at + i, (v >> (8 * i)) as u8);
            }
        }
        fn text(&mut self, at: u64, s: &str) {
            for (i, b) in s.bytes().chain([0]).enumerate() {
                self.0.insert(at + i as u64, b);
            }
        }
    }

    impl Load for Mem {
        fn load(&self, addr: u64, size: u8) -> u64 {
            (0..u64::from(size)).map(|i| u64::from(*self.0.get(&(addr + i)).unwrap_or(&0)) << (8 * i)).sum()
        }
    }

    const MGR: u64 = 0x9000_0000;

    /// A manager as the game builds it, with units `maps` in use (their layout paths), the one pending `pending`.
    fn manager(maps: &[&str], pending: &str) -> Mem {
        let mut m = Mem::default();
        m.put(MGR, layout::VTABLE, 8);
        m.put(MGR + layout::CURRENT, MGR + layout::CURRENT_BUF, 8);
        m.put(MGR + layout::CURRENT_CAP, layout::PATH_MAX, 4);
        m.put(MGR + layout::PENDING, MGR + layout::PENDING_BUF, 8);
        m.put(MGR + layout::PENDING_CAP, layout::PATH_MAX, 4);
        m.text(MGR + layout::PENDING_BUF, pending);
        for (k, map) in maps.iter().enumerate() {
            let s = slot(MGR, k as i32);
            m.put(s, 1, 1);
            m.put(s + layout::SLOT_PATH, s + layout::SLOT_BUF, 8);
            m.put(s + layout::SLOT_CAP, layout::PATH_MAX, 4);
            m.text(s + layout::SLOT_BUF, map);
        }
        m
    }

    #[test]
    fn the_manager_is_known_by_its_vtable_and_its_own_buffers() {
        let mut m = manager(&["Field", "Lake"], "Field");
        assert!(layout_ok(&m, MGR));
        assert!(!layout_ok(&m, MGR + 8), "another address");
        m.put(slot(MGR, 1) + layout::SLOT_PATH, 0x1234, 8);
        assert!(!layout_ok(&m, MGR), "a path pointing elsewhere");
        let mut m = manager(&[], "");
        m.put(MGR + layout::STATE, 8, 4);
        assert!(!layout_ok(&m, MGR), "a state the game has not");
    }

    #[test]
    fn a_flickering_choice_is_held_until_it_lasts() {
        let m = manager(&["Field", "Lake"], "Field");
        let mut s = Hold::default();
        let hold = 2_000_000_000;
        // (unit 1 chosen while unit 0's map is the one asked for: held back)
        assert_eq!(step(&mut s, &m, MGR, 1, hold, 0), 0);
        assert_eq!(step(&mut s, &m, MGR, 1, hold, 100_000_000), 0);
        assert_eq!(step(&mut s, &m, MGR, 0, hold, 200_000_000), 0, "back to the held one");
        assert_eq!(s.cand, -2);
        let mut t = 300_000_000;
        assert_eq!(step(&mut s, &m, MGR, 1, hold, t), 0);
        while t < 300_000_000 + hold {
            t += 400_000_000;
            let _ = step(&mut s, &m, MGR, 1, hold, t);
        }
        assert_eq!(s.taken, 1, "taken once it stayed the choice the hold");
        assert_eq!(s.held_back, 2);
    }

    #[test]
    fn a_pause_in_the_updates_starts_the_time_again() {
        let m = manager(&["Field", "Lake"], "Field");
        let mut s = Hold::default();
        let hold = 1_000_000_000;
        assert_eq!(step(&mut s, &m, MGR, 1, hold, 0), 0);
        assert_eq!(step(&mut s, &m, MGR, 1, hold, 900_000_000), 0, "a gap over 0.5 s: again from here");
        assert_eq!(step(&mut s, &m, MGR, 1, hold, 1_300_000_000), 0);
        assert_eq!(step(&mut s, &m, MGR, 1, hold, 1_800_000_000), 0);
        assert_eq!(step(&mut s, &m, MGR, 1, hold, 1_900_000_000), 1);
    }

    #[test]
    fn another_unit_of_the_held_map_is_the_same_preload() {
        // (DesertClan Valley listed twice: the second unit chosen, the first asked for)
        let mut m = manager(&["Valley", "Lake", "Valley"], "Valley");
        m.put(slot(MGR, 0) + layout::SLOT_ASKED, 1, 1);
        assert_eq!(held_unit(&m, MGR, 2), 2, "the choice names the held map: itself");
        assert_eq!(held_unit(&m, MGR, 1), 0, "the one asked for");
        let mut s = Hold::default();
        assert_eq!(step(&mut s, &m, MGR, 2, 2_000_000_000, 0), 2, "taken at once");
        m.put(MGR + layout::DIRECT, 1, 1);
        assert_eq!(held_unit(&m, MGR, 1), -1, "a direct request: the game's");
    }

    #[test]
    fn a_manager_not_known_is_the_games_own_choice_and_counted() {
        let m = Mem::default();
        let mut s = Hold::default();
        assert_eq!(step(&mut s, &m, MGR, 3, 2_000_000_000, 0), 3);
        assert_eq!(s.refused, 1);
        assert_eq!(step(&mut s, &m, MGR, 3, 0, 0), 3, "no hold");
        assert_eq!(s.refused, 1);
    }

    #[test]
    fn the_key_is_the_map_in_the_slot_not_the_slot() {
        let a = manager(&["Field", "Lake"], "");
        let b = manager(&["Field", "HillVillage"], "");
        assert_eq!(key(&a, MGR, 0), key(&b, MGR, 0));
        assert_ne!(key(&a, MGR, 1), key(&b, MGR, 1));
        assert_ne!(key(&a, MGR, -1), key(&a, MGR + 0x1000, -1));
    }

    #[test]
    fn the_old_switch_reads_as_the_c_read_it() {
        assert_eq!(parse_hold_ms(None, 2000), 2000);
        assert_eq!(parse_hold_ms(Some(""), 2000), 2000);
        assert_eq!(parse_hold_ms(Some("500"), 2000), 500);
        assert_eq!(parse_hold_ms(Some("off"), 2000), 0);
        assert_eq!(parse_hold_ms(Some("-3"), 2000), 0);
        assert_eq!(parse_hold_ms(Some("9999999999999"), 2000), HOLD_MAX_MS);
        assert_eq!(parse_hold_ms(Some("5s"), 2000), 2000);
        assert_eq!(parse_hold_ms(Some("-"), 2000), 2000);
    }

    #[test]
    fn with_no_preload_the_update_asks_for_no_map() {
        // (main's #2900: the game's choice flickering between two units, one asked for before: none each time)
        let mut m = manager(&["Field", "Lake"], "");
        m.put(slot(MGR, 0) + layout::SLOT_ASKED, 1, 1);
        for i in 0..100 {
            assert_eq!(none(&m, MGR, i % 2), -1);
        }
        m.put(MGR + layout::DIRECT, 1, 1);
        assert_eq!(none(&m, MGR, 1), 1, "a direct request in: the game's");
        m.put(MGR + layout::DIRECT, 0, 1);
        m.put(MGR, 8, 8);
        assert_eq!(none(&m, MGR, 1), 1, "another vtable: another build or class");
        assert_eq!(none(&Mem::default(), MGR, 3), 3, "a manager not known");
    }

    #[test]
    fn the_state_survives_its_words() {
        let s = Hold { cand: -2, cand_key: 7, since_ns: 5, seen_ns: 6, held_back: 1, taken: 2, refused: 3 };
        assert_eq!(Hold::from_words(&s.to_words()), s);
        assert_eq!(Hold::from_words(&[0; 7]), Hold::default());
        let t = Hold { cand: 15, ..s };
        assert_eq!(Hold::from_words(&t.to_words()), t);
    }
}
