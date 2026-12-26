//! The actor spawner: an actor of the game asked for by its file name at a place, taken into the map once the game
//! has made it, and removed again, the game's own way; and despawns, an actor of the game's taken away. The mod API's
//! `actors.spawn`, `actors.remove` and `actors.despawn` use it, and co-op's world events can use the same calls.
//!
//! Taken from pull request #68 (co-op, by mooki: where the other players' bodies are made this way and the calls were
//! proven in two-game runs), cut down to the create, the take, the drop, the cancel of a pending create, the delete
//! and the placement, and #68's gating, with the same routines called in the same order with the same arguments
//! ([`crate::call::spawn`]; docs/dev/reference/actors.md#spawning):
//!
//! - the create request: the game loads `Pack/Actor/<name>.pack` and makes the actor over the next frames;
//! - the request's state (the low 16 bits of its first word): 3 made, then taken; 4 given up (dropped); 5 and 6
//!   failed (cancelled);
//! - a request whose actor is not taken yet is cancelled: found in the queue of pending creates and freed, else its
//!   actor deleted;
//! - a taken actor is placed once, with the engine's transform setter and its own copies of the place, and removed
//!   with the generic delete, only while it is still the one made (its number and file name as at the take, its state
//!   3 or 4: the engine's own stale-handle test, made on the actor itself).
//!
//! **Where it runs.** Every call into the game is made from Hero's own update ([`hero_update`], on the guest worker
//! that updates him), as #68 makes its bodies and as the game's own actors ask for actors from their updates. The main
//! thread only fills a slot and flips its state; Hero's update does the rest and says what came of it. A slot's state
//! is the hand-over: the main thread owns a free or ended slot (fills its request, reads its outcome), Hero's update a
//! wanted, asked or made one; each side stores the next state with release after writing the fields, and the other
//! reads it with acquire before reading them. A removal is a flag the main thread sets on a slot Hero's update owns.
//! Hero's update runs on whichever worker updates Hero this frame: one at a time (a lock tried, never waited for), and
//! never at all while no slot is in use (one load).
//!
//! **The gate** (#68's), read in Hero's update ([`gate`]):
//! - closed: the caller says no save is played ([`play`]), a save is loading, a scene change is in progress, or the
//!   play clock has not ticked since it was first read or since it jumped (a save loaded): what was asked or made is
//!   removed at once, as #68 removes its bodies at a map change or a load, and nothing new is asked;
//! - held: the play clock stood for [`CLOCK_MS`] (a menu, a pause), or an event plays, or there is no event manager
//!   to ask: nothing is asked, taken, placed or removed; what exists stays;
//! - active: everything else.
//!
//! On another build of the game than the one #68 read, or with one of the routines missing, nothing is offered.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI8, AtomicI64, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};

use game_sites::MainThread;
use guest::GuestCtx;

use crate::actors::{has_actor_vtable, held, put_floats};
use crate::call::{self, OwnThread};
use crate::flags::{self, Bool64Cursor, FlagKind, GameData};
use crate::layout::spawn as layout;
use crate::locations::Location;
use crate::mem;

/// Requests and actors at once, every user's together.
pub const SLOTS: usize = 128;
/// An actor file's name holds 1 to this many letters, digits and `_` less one (#68's name length).
pub const NAME_MAX: usize = 64;
/// The play clock stood this long: held (a menu, a pause).
pub const CLOCK_MS: i64 = 2500;
/// A request not made in this long is cancelled; a despawn waits at most this long (#68's).
pub const ASK_MS: i64 = 20_000;
/// A slot's cells are not asked with again for this long after its release (#68's).
pub const AGAIN_MS: i64 = 2000;
/// Despawns waiting at once, every mod's together.
pub const DESPAWNS: usize = 32;
/// Respawn writes kept for the main thread to take.
const RESPAWN_RING: usize = 64;

const MS: i64 = 1_000_000;

/// The routines a spawn needs (named locations).
const ROUTINES: [Location; 8] = [
    Location::spawn_create,
    Location::spawn_take,
    Location::spawn_drop,
    Location::spawn_queueFind,
    Location::spawn_requestFree,
    Location::spawn_requestDelete,
    Location::spawn_actorDelete,
    Location::spawn_setMatrix,
];

/// What this build offers (`game_spawn_features`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SpawnFeatures {
    /// Spawning: the build and every routine are #68's.
    pub spawn: bool,
    /// Despawns: the spawner's build and its delete (the fade and the respawn are optional).
    pub despawn: bool,
}

/// What this build offers.
#[must_use]
pub fn features() -> SpawnFeatures {
    let on = host_sys::info::build_id() == layout::BUILD && ROUTINES.iter().all(|l| l.func().is_some());
    SpawnFeatures { spawn: on, despawn: on }
}

/// Why a slot ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SpawnWhy {
    /// The create request was not taken (its answer's bit 0).
    Refused = 1,
    /// The game gave the request up (state 4: dropped).
    GivenUp,
    /// The request failed (state 5 or 6: cancelled).
    Failed,
    /// Not made within [`ASK_MS`] of the ask (cancelled).
    Timeout,
    /// Removed before it was made (cancelled, or never asked of the game).
    Cancelled,
    /// Removed as asked: deleted.
    Removed,
    /// Play stopped (a map change, a load, the title screen): cancelled or deleted.
    Closed,
    /// The game removed the actor itself (killed, or gone with its map).
    Gone,
    /// The request cells could not be allocated.
    NoMemory,
}

impl SpawnWhy {
    const ALL: [SpawnWhy; 9] = [
        SpawnWhy::Refused,
        SpawnWhy::GivenUp,
        SpawnWhy::Failed,
        SpawnWhy::Timeout,
        SpawnWhy::Cancelled,
        SpawnWhy::Removed,
        SpawnWhy::Closed,
        SpawnWhy::Gone,
        SpawnWhy::NoMemory,
    ];

    fn from_code(c: u8) -> Option<Self> {
        Self::ALL.iter().copied().find(|w| *w as u8 == c)
    }
}

/// What a slot is now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SpawnState {
    /// Free, or not a slot.
    None,
    /// Asked of the spawner: not made yet (or not asked of the game yet: the gate is shut).
    Waiting,
    /// The game made the actor and it was taken: in the map.
    Made,
    /// Over: [`release`] frees the slot.
    Ended(SpawnWhy),
}

/// A slot's state and its actor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpawnInfo {
    /// Its state.
    pub state: SpawnState,
    /// (made, and kept after it ends) its address: the host's own, never a script's.
    pub actor: u64,
    /// Its number at the take.
    pub actor_id: u32,
}

/// Whether a despawned actor's placement comes back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Respawn {
    /// Left to the placement's own rule: no call.
    Game,
    /// Asked to come back.
    Back,
    /// Asked not to come back.
    Never,
}

impl Respawn {
    fn code(self) -> i8 {
        match self {
            Respawn::Game => -1,
            Respawn::Never => 0,
            Respawn::Back => 1,
        }
    }

    fn from_code(c: i8) -> Self {
        match c {
            -1 => Respawn::Game,
            0 => Respawn::Never,
            _ => Respawn::Back,
        }
    }
}

/// A respawn a despawn asked of the game: the placement's Bool64bitKey flag (the one the game's setter queues a write
/// of), its value before (read at Hero's update, just before the call) and the value asked. Only one whose flag the
/// game has and whose value changes is told: the setter writes nothing for a key its table lacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RespawnWrite {
    /// The despawned actor.
    pub actor: u64,
    /// Its serial.
    pub serial: u32,
    /// The placement's key.
    pub placement: u64,
    /// The flag before.
    pub before: bool,
    /// The flag asked (the game applies its queue of such writes later, so it is not read back).
    pub after: bool,
}

/// Counts since the start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SpawnCounts {
    /// Asked of the game.
    pub asked: u32,
    /// Made.
    pub made: u32,
    /// Removed by request.
    pub removed: u32,
    /// Removed at a close.
    pub closed: u32,
    /// Found gone.
    pub gone: u32,
    /// Failed.
    pub failed: u32,
    /// The game's actors taken away.
    pub despawned: u32,
    /// Despawns dropped (the actor another, held or gone, or play closed first).
    pub despawns_dropped: u32,
}

// ---- the gate (#68's) ----

/// The gate, as Hero's update reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Gate {
    /// No play: what was asked or made is removed, nothing new is asked.
    Closed,
    /// A menu, a pause or an event: nothing is done, what exists stays.
    Held,
    /// Everything is done.
    Active,
}

/// What the gate is worked out from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GateIn {
    /// [`play`]'s.
    pub played: bool,
    /// A save is loading.
    pub loading: bool,
    /// The scene-change Bools set, a bit each.
    pub moving: u32,
    /// The play clock ticked since it was first read, or since it last jumped.
    pub clock_seen: bool,
    /// Milliseconds since that tick.
    pub clock_age_ms: i64,
    /// Whether an event plays; `None`: no event manager to ask.
    pub event: Option<bool>,
}

/// The gate of what was read (`game_spawn_gate`).
#[must_use]
pub fn gate(i: &GateIn) -> Gate {
    let scene = i.played && !i.loading && i.moving == 0 && i.clock_seen;
    if !scene {
        return Gate::Closed;
    }
    // (no event manager: nothing known, nothing done)
    if i.clock_age_ms >= CLOCK_MS || i.event != Some(false) {
        return Gate::Held;
    }
    Gate::Active
}

// ---- the slots, shared with Hero's update ----

const S_FREE: u8 = 0;
const S_WANT: u8 = 1;
const S_ASKED: u8 = 2;
const S_MADE: u8 = 3;
const S_ENDED: u8 = 4;

const D_FREE: u8 = 0;
const D_WANT: u8 = 1;

/// What a slot was asked for: written by the main thread while the slot is free, read by Hero's update once it is
/// wanted.
#[derive(Debug, Clone, Copy)]
struct Ask {
    /// The actor file's name, NUL-ended.
    name: [u8; NAME_MAX],
    pos: [f32; 3],
    rot: [f32; 9],
    /// When it was asked of the spawner.
    want_ns: i64,
}

impl Ask {
    const EMPTY: Self = Self { name: [0; NAME_MAX], pos: [0.0; 3], rot: [0.0; 9], want_ns: 0 };

    fn name(&self) -> &str {
        let n = self.name.iter().position(|&c| c == 0).unwrap_or(NAME_MAX);
        core::str::from_utf8(&self.name[..n]).unwrap_or("")
    }
}

#[derive(Debug)]
struct SpawnSlot {
    state: AtomicU8,
    /// The main thread asks for its removal.
    remove: AtomicBool,
    ask: Mutex<Ask>,
    actor: AtomicU64,
    actor_id: AtomicU32,
    /// Why it ended ([`SpawnWhy`]'s code; 0 none).
    why: AtomicU8,
    /// (the main thread's) its cells are not asked with again before this.
    again_ns: AtomicI64,
}

impl SpawnSlot {
    const fn new() -> Self {
        Self {
            state: AtomicU8::new(S_FREE),
            remove: AtomicBool::new(false),
            ask: Mutex::new(Ask::EMPTY),
            actor: AtomicU64::new(0),
            actor_id: AtomicU32::new(0),
            why: AtomicU8::new(0),
            again_ns: AtomicI64::new(0),
        }
    }

    fn state(&self) -> u8 {
        self.state.load(Ordering::Acquire)
    }

    fn ask(&self) -> Ask {
        *self.ask.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn end(&self, why: SpawnWhy) {
        self.why.store(why as u8, Ordering::Relaxed);
        self.state.store(S_ENDED, Ordering::Release);
    }
}

/// A despawn: free the main thread's, wanted Hero's update's (each side stores the next state with release after its
/// fields).
#[derive(Debug)]
struct DespawnSlot {
    state: AtomicU8,
    actor: AtomicU64,
    serial: AtomicU32,
    fade: AtomicBool,
    respawn: AtomicI8,
    want_ns: AtomicI64,
}

impl DespawnSlot {
    const fn new() -> Self {
        Self {
            state: AtomicU8::new(D_FREE),
            actor: AtomicU64::new(0),
            serial: AtomicU32::new(0),
            fade: AtomicBool::new(false),
            respawn: AtomicI8::new(-1),
            want_ns: AtomicI64::new(0),
        }
    }
}

/// Hero's update's own (under its lock: one Hero's update at a time).
#[derive(Debug)]
pub(crate) struct HeroSide {
    /// The slots' cells and the placement's matrix: the host's block of the guest's system region (the game keeps
    /// their addresses over frames: never freed).
    blocks: u64,
    scratch: u64,
    storage_failed: bool,
    /// The gate was open at an update since it last closed (#68's was_playing).
    was_active: bool,
    clock_last: u64,
    clock_read: bool,
    /// When the clock last ticked; 0 when not since it was first read or jumped.
    clock_at: i64,
    /// When each slot was asked of the game.
    asked_ns: [i64; SLOTS],
}

impl HeroSide {
    pub(crate) const fn new() -> Self {
        Self {
            blocks: 0,
            scratch: 0,
            storage_failed: false,
            was_active: false,
            clock_last: 0,
            clock_read: false,
            clock_at: 0,
            asked_ns: [0; SLOTS],
        }
    }

    fn block_of(&self, i: usize) -> u64 {
        self.blocks + layout::BLOCK_SIZE * i as u64
    }
}

#[derive(Debug)]
struct Counts([AtomicU32; 8]);

const C_ASKED: usize = 0;
const C_MADE: usize = 1;
const C_REMOVED: usize = 2;
const C_CLOSED: usize = 3;
const C_GONE: usize = 4;
const C_FAILED: usize = 5;
const C_DESPAWNED: usize = 6;
const C_DESPAWNS_DROPPED: usize = 7;

impl Counts {
    fn bump(&self, i: usize) {
        self.0[i].fetch_add(1, Ordering::Relaxed);
    }

    fn get(&self) -> SpawnCounts {
        let c = |i: usize| self.0[i].load(Ordering::Relaxed);
        SpawnCounts {
            asked: c(C_ASKED),
            made: c(C_MADE),
            removed: c(C_REMOVED),
            closed: c(C_CLOSED),
            gone: c(C_GONE),
            failed: c(C_FAILED),
            despawned: c(C_DESPAWNED),
            despawns_dropped: c(C_DESPAWNS_DROPPED),
        }
    }
}

/// The spawner: its slots and despawns, shared by the main thread and Hero's update.
#[derive(Debug)]
pub struct Spawner {
    slots: [SpawnSlot; SLOTS],
    despawns: [DespawnSlot; DESPAWNS],
    /// Slots not free and despawns waiting: the one load Hero's update makes while there are none.
    busy: AtomicU32,
    played: AtomicBool,
    hero: Mutex<HeroSide>,
    /// The respawns asked, for the main thread's undo journal (Hero's update adds, the main thread takes).
    respawns: Mutex<VecDeque<RespawnWrite>>,
    told_ring_full: AtomicBool,
    counts: Counts,
}

/// The text at `a` while it is printable ASCII, at most 63 bytes (an unreadable byte ends it), `""` when it holds any
/// other byte (#68's text_at).
fn text_at(a: u64) -> String {
    let mut out = Vec::with_capacity(NAME_MAX);
    for i in 0..(NAME_MAX - 1) as u64 {
        match mem::read::<u8>(a, i) {
            None | Some(0) => break,
            Some(c @ 0x20..=0x7e) => out.push(c),
            Some(_) => return String::new(),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn rd64(a: u64) -> u64 {
    mem::read::<u64>(a, 0).unwrap_or(0)
}

fn rd32(a: u64) -> u32 {
    mem::read::<u32>(a, 0).unwrap_or(0)
}

fn mapped(a: u64, len: u64) -> bool {
    mem::at(a, 0, len).is_some()
}

/// The stack Hero's update calls the game on: below what the hook's function holds under its stack pointer (#68).
fn call_sp(g: &GuestCtx<'_>) -> u64 {
    g.sp().wrapping_sub(layout::CALL_BELOW_STACK) & !0xf
}

/// A request followed.
enum Take {
    Wait,
    Made,
    Failed(SpawnWhy),
}

/// The name of a slot: 1 to 63 letters, digits and `_`.
fn name_ok(s: &str) -> bool {
    !s.is_empty() && s.len() < NAME_MAX && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

impl Spawner {
    /// Every slot free.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: [const { SpawnSlot::new() }; SLOTS],
            despawns: [const { DespawnSlot::new() }; DESPAWNS],
            busy: AtomicU32::new(0),
            played: AtomicBool::new(false),
            hero: Mutex::new(HeroSide::new()),
            respawns: Mutex::new(VecDeque::new()),
            told_ring_full: AtomicBool::new(false),
            counts: Counts([const { AtomicU32::new(0) }; 8]),
        }
    }

    fn slot(&self, slot: usize) -> Option<&SpawnSlot> {
        self.slots.get(slot.checked_sub(1)?)
    }

    fn respawns(&self) -> MutexGuard<'_, VecDeque<RespawnWrite>> {
        self.respawns.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // ---- an actor asked for, taken, placed and removed (#68's) ----

    /// Asks the game for the slot's actor file at its place: whether the game took the request.
    fn actor_ask(&self, g: &mut GuestCtx<'_>, hero: &HeroSide, i: usize, ask: &Ask) -> bool {
        let manager = rd64(Location::spawn_actorMgr.addr());
        let b = hero.block_of(i);
        if manager == 0 || !mapped(b, layout::BLOCK_SIZE) {
            return false;
        }
        let mut block = [0u8; layout::BLOCK_SIZE as usize];
        let name = ask.name();
        let text = layout::BLOCK_TEXT as usize;
        block[text..text + name.len()].copy_from_slice(name.as_bytes());
        block[layout::BLOCK_NAME as usize..][..8].copy_from_slice(&(b + layout::BLOCK_TEXT).to_le_bytes());
        let place = layout::BLOCK_PLACE as usize;
        put_floats(&mut block[place + layout::PLACE_POS as usize..], &ask.pos);
        put_floats(&mut block[place + layout::PLACE_ROT as usize..], &ask.rot);
        put_floats(&mut block[place + layout::PLACE_SCALE as usize..], &[1.0; 3]);
        block[place + layout::PLACE_TEXT as usize..][..8]
            .copy_from_slice(&Location::spawn_emptyText.addr().to_le_bytes());
        // (as the game's own node that makes an actor in play sets it)
        block[place + layout::PLACE_IN_PLAY as usize] = 1;
        if !mem::write_bytes(b, 0, &block) {
            return false;
        }
        // (on the stack: a byte 0, a pointer to the outcome word, 0)
        let sp = call_sp(g);
        let mut stack = [0u8; 24];
        stack[8..16].copy_from_slice(&(b + layout::BLOCK_OUTCOME).to_le_bytes());
        let taken = mem::write_bytes(sp, 0, &stack)
            && call::spawn::create(
                g,
                sp,
                manager,
                b + layout::BLOCK_NAME,
                b + layout::BLOCK_PLACE,
                b + layout::BLOCK_REQUEST,
            )
            .is_ok_and(|x0| x0 & 1 != 0);
        let request = rd64(b + layout::BLOCK_REQUEST);
        self.counts.bump(C_ASKED);
        host_sys::log::info(&format!(
            "spawn: asked the game for {name} at {:.2} {:.2} {:.2}: {} (outcome {})",
            ask.pos[0],
            ask.pos[1],
            ask.pos[2],
            if taken && request != 0 { "taken" } else { "refused" },
            rd32(b + layout::BLOCK_OUTCOME)
        ));
        taken && request != 0
    }

    /// Whether the actor is still the one made for the request and alive: its number and file name the ones noted at
    /// the take (a removed actor's memory may hold another), its state made (3) or in the map (4). Checked before
    /// every later access and before the delete: the address alone is never trusted. It is the engine's own
    /// stale-handle test (an id that must still match, and a state not 7 to 11, being torn down), made on the actor
    /// itself, as the take hands over the actor and no connection: only the two live states pass.
    fn actor_alive(s: &SpawnSlot, ask: &Ask) -> bool {
        let a = s.actor.load(Ordering::Relaxed);
        if a == 0 || !mapped(a, layout::ACTOR_SIZE) {
            return false;
        }
        let st = layout::ACTOR_STATE.read(a).unwrap_or(0);
        (st == layout::STATE_MADE || st == layout::STATE_IN_MAP)
            && layout::ACTOR_ID.read(a).unwrap_or(0) == s.actor_id.load(Ordering::Relaxed)
            && text_at(layout::ACTOR_FILE.read(a).unwrap_or(0)) == ask.name()
    }

    /// Cancels a request whose actor was not taken: out of the pending queue and freed, or its actor deleted.
    fn request_cancel(g: &mut GuestCtx<'_>, b: u64) {
        let request = rd64(b + layout::BLOCK_REQUEST);
        let system = rd64(Location::spawn_actorSys.addr());
        let queue = if system == 0 { 0 } else { layout::ACTOR_SYS_QUEUE.read(system).unwrap_or(0) };
        if request == 0 || !mapped(request, layout::REQUEST_SIZE) {
            return;
        }
        let mut matcher = [0u8; 16];
        matcher[..8].copy_from_slice(&Location::spawn_matchVtable.addr().to_le_bytes());
        matcher[8..].copy_from_slice(&(b + layout::BLOCK_REQUEST).to_le_bytes());
        let _ = mem::write_bytes(b, layout::BLOCK_MATCHER, &matcher);
        let sp = call_sp(g);
        let pending =
            queue != 0 && call::spawn::queue_find(g, sp, queue, b + layout::BLOCK_MATCHER).is_ok_and(|x0| x0 & 1 != 0);
        let _ = if pending {
            call::spawn::request_free(g, sp, request)
        } else {
            call::spawn::request_delete(g, sp, request)
        };
        let _ = mem::write::<u64>(b, layout::BLOCK_REQUEST, 0);
    }

    /// Follows a request: once the actor is made (state 3) it is taken, as the game's own askers take theirs.
    fn actor_take(g: &mut GuestCtx<'_>, s: &SpawnSlot, b: u64) -> Take {
        let request = rd64(b + layout::BLOCK_REQUEST);
        if request == 0 || !mapped(request, layout::REQUEST_SIZE) {
            return Take::Failed(SpawnWhy::Failed);
        }
        let sp = call_sp(g);
        match layout::REQUEST_STATE.read(request).unwrap_or(0) & 0xffff {
            layout::REQUEST_MADE => {
                let a = call::spawn::take(g, sp, request).unwrap_or(0);
                let _ = mem::write::<u64>(b, layout::BLOCK_REQUEST, 0);
                if !mapped(a, layout::ACTOR_SIZE) {
                    return Take::Failed(SpawnWhy::Failed);
                }
                s.actor.store(a, Ordering::Relaxed);
                s.actor_id.store(layout::ACTOR_ID.read(a).unwrap_or(0), Ordering::Relaxed);
                Take::Made
            }
            layout::REQUEST_GIVEN_UP => {
                // (the game gave the request up)
                let _ = call::spawn::drop_request(g, sp, request);
                let _ = mem::write::<u64>(b, layout::BLOCK_REQUEST, 0);
                Take::Failed(SpawnWhy::GivenUp)
            }
            st if layout::REQUEST_FAILED.contains(&st) => {
                Self::request_cancel(g, b);
                Take::Failed(SpawnWhy::Failed)
            }
            _ => Take::Wait,
        }
    }

    /// The taken actor placed, once: the engine's transform setter, and its own copies of the place.
    fn actor_place(g: &mut GuestCtx<'_>, hero: &HeroSide, actor: u64, ask: &Ask) {
        let mut m = [0f32; 12];
        for r in 0..3 {
            m[4 * r..4 * r + 3].copy_from_slice(&ask.rot[3 * r..3 * r + 3]);
            m[4 * r + 3] = ask.pos[r];
        }
        let mut bytes = [0u8; 48];
        put_floats(&mut bytes, &m);
        if mem::write_bytes(hero.scratch, 0, &bytes) {
            let _ = call::spawn::set_matrix(g, call_sp(g), actor, hero.scratch);
        }
        let (mut pos, mut rot) = ([0u8; 12], [0u8; 36]);
        put_floats(&mut pos, &ask.pos);
        put_floats(&mut rot, &ask.rot);
        let _ = mem::write_bytes(actor, layout::ACTOR_POS, &pos)
            && mem::write_bytes(actor, layout::ACTOR_ROT, &rot)
            && mem::write_bytes(actor, layout::ACTOR_POS2, &pos)
            && mem::write_bytes(actor, layout::ACTOR_ROT2, &rot);
    }

    fn fail(&self, s: &SpawnSlot, why: SpawnWhy) {
        self.counts.bump(C_FAILED);
        s.end(why);
    }

    /// Removes what was asked or made for the slot: nothing of it is left in the game (#68's puppet_remove).
    fn slot_remove(&self, g: &mut GuestCtx<'_>, hero: &HeroSide, i: usize, why: SpawnWhy) {
        let s = &self.slots[i];
        let ask = s.ask();
        let stopped = why == SpawnWhy::Closed;
        match s.state() {
            S_WANT => s.end(SpawnWhy::Cancelled), // (never asked of the game: nothing to undo)
            S_ASKED => {
                Self::request_cancel(g, hero.block_of(i));
                self.counts.bump(C_FAILED);
                host_sys::log::info(&format!(
                    "spawn: the request for {} is cancelled ({})",
                    ask.name(),
                    if stopped { "play stopped" } else { "removed" }
                ));
                s.end(if stopped { SpawnWhy::Closed } else { SpawnWhy::Cancelled });
            }
            S_MADE if Self::actor_alive(s, &ask) => {
                let _ = call::spawn::actor_delete(g, call_sp(g), s.actor.load(Ordering::Relaxed));
                self.counts.bump(if stopped { C_CLOSED } else { C_REMOVED });
                host_sys::log::info(&format!(
                    "spawn: {} is removed ({})",
                    ask.name(),
                    if stopped { "play stopped" } else { "as asked" }
                ));
                s.end(why);
            }
            S_MADE => {
                // (the game removed it: its map went; no longer this file's to delete)
                self.counts.bump(C_GONE);
                s.end(SpawnWhy::Gone);
            }
            _ => {}
        }
    }

    /// A slot not asked of the game yet, at any update: its removal or its time up need no call (true: it ended).
    fn want_kept(&self, s: &SpawnSlot, now: i64) -> bool {
        if s.state() != S_WANT {
            return false;
        }
        if s.remove.load(Ordering::Acquire) {
            s.end(SpawnWhy::Cancelled);
            return true;
        }
        if now - s.ask().want_ns >= ASK_MS * MS {
            self.fail(s, SpawnWhy::Timeout);
            return true;
        }
        false
    }

    /// One active update of a slot: asked, followed, taken and placed, or removed.
    fn slot_step(&self, g: &mut GuestCtx<'_>, hero: &mut HeroSide, i: usize, now: i64) {
        let s = &self.slots[i];
        if s.remove.load(Ordering::Acquire) {
            self.slot_remove(g, hero, i, SpawnWhy::Removed);
            return;
        }
        if self.want_kept(s, now) {
            return;
        }
        let ask = s.ask();
        let mut st = s.state();
        if st == S_WANT {
            if !self.actor_ask(g, hero, i, &ask) {
                self.fail(s, SpawnWhy::Refused);
                return;
            }
            hero.asked_ns[i] = now;
            st = S_ASKED;
            s.state.store(S_ASKED, Ordering::Release);
        }
        if st == S_ASKED {
            let mut take = Self::actor_take(g, s, hero.block_of(i));
            if matches!(take, Take::Wait) {
                if now - hero.asked_ns[i] < ASK_MS * MS {
                    return;
                }
                Self::request_cancel(g, hero.block_of(i));
                take = Take::Failed(SpawnWhy::Timeout);
                host_sys::log::info(&format!("spawn: {} was not made (not after 20 s)", ask.name()));
            } else if matches!(take, Take::Failed(_)) {
                host_sys::log::info(&format!("spawn: {} was not made (the game gave it up)", ask.name()));
            }
            if let Take::Failed(why) = take {
                self.fail(s, why);
                return;
            }
            self.counts.bump(C_MADE);
            host_sys::log::info(&format!(
                "spawn: {} is made at {:.2} {:.2} {:.2} (in {} ms)",
                ask.name(),
                ask.pos[0],
                ask.pos[1],
                ask.pos[2],
                (now - hero.asked_ns[i]) / MS
            ));
            if !Self::actor_alive(s, &ask) {
                self.counts.bump(C_GONE);
                s.end(SpawnWhy::Gone);
                return;
            }
            // (once: at the take, as #68's first frame of a body)
            Self::actor_place(g, hero, s.actor.load(Ordering::Relaxed), &ask);
            s.state.store(S_MADE, Ordering::Release);
            return;
        }
        if st == S_MADE && !Self::actor_alive(s, &ask) {
            // (the game removed it: no longer this file's to delete)
            host_sys::log::info(&format!("spawn: {} is gone (the game removed it)", ask.name()));
            self.counts.bump(C_GONE);
            s.end(SpawnWhy::Gone);
        }
    }

    // ---- despawns ----

    fn despawn_done(&self, d: &DespawnSlot, made: bool) {
        self.counts.bump(if made { C_DESPAWNED } else { C_DESPAWNS_DROPPED });
        d.state.store(D_FREE, Ordering::Release);
        self.busy.fetch_sub(1, Ordering::Release);
    }

    fn respawn_told(&self, w: RespawnWrite) {
        let mut ring = self.respawns();
        if ring.len() >= RESPAWN_RING {
            // (full: the main thread takes them each frame, so only a stalled one; said once)
            if !self.told_ring_full.swap(true, Ordering::Relaxed) {
                host_sys::log::info("spawn: respawn writes not taken for undo: the ring is full");
            }
            return;
        }
        ring.push_back(w);
    }

    /// The despawn's actor, still the one named (a GameActor there, its serial the same, in the map) and not held:
    /// its respawn asked (when asked, and the actor has a respawn record), then its delete, with the fade first when
    /// asked (the plain delete when the fade is not taken), as OneShotGenericDeleteThisActor's.
    fn despawn_step(&self, g: &mut GuestCtx<'_>, d: &DespawnSlot) {
        let a = d.actor.load(Ordering::Relaxed);
        let serial = d.serial.load(Ordering::Relaxed);
        let st = layout::ACTOR_STATE.read(a).unwrap_or(0);
        let same = mapped(a, layout::ACTOR_SIZE)
            && has_actor_vtable(a)
            && layout::ACTOR_SERIAL.read(a) == Some(serial)
            && (st == layout::STATE_MADE || st == layout::STATE_IN_MAP);
        if !same {
            host_sys::log::info("spawn: a despawn's actor is gone or another now: not deleted");
            return self.despawn_done(d, false);
        }
        if held(a) {
            host_sys::log::info("spawn: a despawn's actor is held by the game (carried or bound): not deleted");
            return self.despawn_done(d, false);
        }
        let respawn = Respawn::from_code(d.respawn.load(Ordering::Relaxed));
        let sp = call_sp(g);
        if respawn != Respawn::Game
            && Location::spawn_respawnSet.func().is_some()
            && let Some(key) = flags::actor_placement_id(a).filter(|&k| k != 0)
            && let Some(manager) = GameData::current()
        {
            // (its flag before, for the undo journal: told only when the game has it and it changes)
            let before = manager.bool64(key, &mut Bool64Cursor::default());
            let after = respawn == Respawn::Never;
            let _ = call::spawn::respawn_set(g, sp, manager.addr(), after, key);
            if let Some(before) = before
                && before != after
            {
                self.respawn_told(RespawnWrite { actor: a, serial, placement: key, before, after });
            }
        }
        let fade = d.fade.load(Ordering::Relaxed);
        let faded = fade
            && Location::spawn_fadeDelete.func().is_some()
            && call::spawn::fade_delete(g, sp, a).is_ok_and(|x0| x0 & 1 != 0);
        if !faded {
            let _ = call::spawn::actor_delete(g, sp, a);
        }
        host_sys::log::info(&format!(
            "spawn: a game's actor is despawned ({}{})",
            if faded { "faded" } else { "deleted" },
            match respawn {
                Respawn::Game => "",
                Respawn::Back => ", to come back",
                Respawn::Never => ", not to come back",
            }
        ));
        self.despawn_done(d, true);
    }

    /// The despawns at an update: made when active; dropped when closed, or waiting past [`ASK_MS`].
    fn despawns_step(&self, g: &mut GuestCtx<'_>, gate: Gate, now: i64) {
        for d in &self.despawns {
            if d.state.load(Ordering::Acquire) != D_WANT {
                continue;
            }
            if gate == Gate::Active {
                self.despawn_step(g, d);
            } else if gate == Gate::Closed || now - d.want_ns.load(Ordering::Relaxed) >= ASK_MS * MS {
                self.despawn_done(d, false);
            }
        }
    }

    // ---- Hero's update ----

    /// The gate now, from the game's flags and its event manager.
    fn gate_now(&self, hero: &mut HeroSide, now: i64) -> Gate {
        let played = self.played.load(Ordering::Acquire);
        let manager = GameData::current();
        let clock = manager.and_then(|m| m.number(FlagKind::UInt, layout::F_PLAY_CLOCK));
        let (Some(manager), Some(clock)) = (manager, clock) else {
            // (no clock: as #68 with no entry, closed)
            hero.clock_read = false;
            hero.clock_at = 0;
            return Gate::Closed;
        };
        let clock = clock.cast_unsigned();
        if !hero.clock_read {
            hero.clock_read = true;
            hero.clock_last = clock;
            hero.clock_at = 0;
        } else if clock != hero.clock_last {
            // the clock counts seconds one by one; any other change is a save being loaded: closed until it ticks again
            let tick = clock > hero.clock_last && clock - hero.clock_last <= 5;
            hero.clock_last = clock;
            hero.clock_at = if tick { now } else { 0 };
        }
        let moving = layout::F_TRANSITIONS
            .iter()
            .enumerate()
            .fold(0, |m, (i, &f)| if manager.bool(f) == Some(true) { m | 1 << i } else { m });
        gate(&GateIn {
            played,
            loading: manager.bool(layout::F_LOADING) == Some(true),
            moving,
            clock_seen: hero.clock_at != 0,
            clock_age_ms: if hero.clock_at != 0 { (now - hero.clock_at) / MS } else { 0 },
            // (EventMgr behind its holder, as the state line reads it; None before it is made)
            event: crate::state::event(),
        })
    }

    /// Hero's update (`game_spawn_hero_update`): see [`hero_update`].
    pub fn hero_update(&self, g: &mut GuestCtx<'_>) {
        if self.busy.load(Ordering::Relaxed) == 0 {
            return; // (nothing asked: one load)
        }
        let mut hero = match self.hero.try_lock() {
            Ok(l) => l,
            Err(TryLockError::Poisoned(p)) => p.into_inner(),
            Err(TryLockError::WouldBlock) => return, // (another worker updates Hero now)
        };
        let now = host_sys::time::now_ns();
        let gate = self.gate_now(&mut hero, now);
        self.step(g, &mut hero, gate, now);
    }

    /// One update at that gate.
    pub(crate) fn step(&self, g: &mut GuestCtx<'_>, hero: &mut HeroSide, gate: Gate, now: i64) {
        self.despawns_step(g, gate, now);
        if gate != Gate::Active {
            // (what was never asked of the game ends without a call: removed, or its time up)
            for s in &self.slots {
                self.want_kept(s, now);
            }
        }
        match gate {
            Gate::Closed => {
                if hero.was_active {
                    // (a map change, a load, the title screen: nothing of it is left in the game, #68's remove_all)
                    for i in 0..SLOTS {
                        if matches!(self.slots[i].state(), S_ASKED | S_MADE) {
                            self.slot_remove(g, hero, i, SpawnWhy::Closed);
                        }
                    }
                }
                hero.was_active = false;
            }
            Gate::Held => {}
            Gate::Active => {
                hero.was_active = true;
                if hero.blocks == 0 && !hero.storage_failed {
                    match host_sys::mem::sys_alloc(layout::BLOCK_SIZE * SLOTS as u64 + layout::SCRATCH_SIZE, 16) {
                        Some(b) => {
                            hero.blocks = b;
                            hero.scratch = b + layout::BLOCK_SIZE * SLOTS as u64;
                        }
                        None => {
                            hero.storage_failed = true;
                            host_sys::log::info(
                                "spawn: the request cells could not be allocated: no actor is spawned this start",
                            );
                        }
                    }
                }
                for i in 0..SLOTS {
                    let s = &self.slots[i];
                    let st = s.state();
                    if st == S_FREE || st == S_ENDED {
                        continue;
                    }
                    if hero.storage_failed {
                        if st == S_WANT {
                            s.end(SpawnWhy::NoMemory);
                        }
                        continue;
                    }
                    self.slot_step(g, hero, i, now);
                }
            }
        }
    }

    // ---- the main thread's side ----

    /// Asks for an actor: see [`ask`].
    pub fn ask(&self, _main: &MainThread, name: &str, pos: &[f32; 3], rot: &[f32; 9]) -> Option<usize> {
        if !features().spawn || !name_ok(name) || !pos.iter().chain(rot).all(|v| v.is_finite()) {
            return None;
        }
        let now = host_sys::time::now_ns();
        let i = (0..SLOTS)
            .find(|&i| self.slots[i].state() == S_FREE && now >= self.slots[i].again_ns.load(Ordering::Relaxed))?;
        let s = &self.slots[i];
        {
            let mut a = s.ask.lock().unwrap_or_else(PoisonError::into_inner);
            *a = Ask { pos: *pos, rot: *rot, want_ns: now, ..Ask::EMPTY };
            a.name[..name.len()].copy_from_slice(name.as_bytes());
        }
        s.actor.store(0, Ordering::Relaxed);
        s.actor_id.store(0, Ordering::Relaxed);
        s.why.store(0, Ordering::Relaxed);
        s.remove.store(false, Ordering::Relaxed);
        self.busy.fetch_add(1, Ordering::Release);
        s.state.store(S_WANT, Ordering::Release);
        Some(i + 1)
    }

    /// Asks for the slot's removal: see [`remove`].
    pub fn remove(&self, slot: usize) {
        if let Some(s) = self.slot(slot) {
            s.remove.store(true, Ordering::Release);
        }
    }

    /// What the slot is now: see [`poll`].
    #[must_use]
    pub fn poll(&self, slot: usize) -> SpawnInfo {
        let Some(s) = self.slot(slot) else { return SpawnInfo { state: SpawnState::None, actor: 0, actor_id: 0 } };
        let st = s.state();
        let state = match st {
            S_FREE => SpawnState::None,
            S_MADE => SpawnState::Made,
            S_ENDED => {
                SpawnState::Ended(SpawnWhy::from_code(s.why.load(Ordering::Relaxed)).unwrap_or(SpawnWhy::Failed))
            }
            _ => SpawnState::Waiting,
        };
        let (actor, actor_id) = if st == S_MADE || st == S_ENDED {
            (s.actor.load(Ordering::Relaxed), s.actor_id.load(Ordering::Relaxed))
        } else {
            (0, 0)
        };
        SpawnInfo { state, actor, actor_id }
    }

    /// An ended slot freed: see [`release`].
    pub fn release(&self, _main: &MainThread, slot: usize) {
        let Some(s) = self.slot(slot) else { return };
        if s.state() != S_ENDED {
            return;
        }
        s.again_ns.store(host_sys::time::now_ns() + AGAIN_MS * MS, Ordering::Relaxed);
        s.state.store(S_FREE, Ordering::Release);
        self.busy.fetch_sub(1, Ordering::Release);
    }

    /// Asks for a despawn: see [`despawn`].
    pub fn despawn(&self, _main: &MainThread, actor: u64, serial: u32, fade: bool, respawn: Respawn) -> bool {
        if !features().despawn || actor == 0 {
            return false;
        }
        let mut free = None;
        for (i, d) in self.despawns.iter().enumerate() {
            if d.state.load(Ordering::Acquire) == D_FREE {
                free = free.or(Some(i));
            } else if d.actor.load(Ordering::Relaxed) == actor && d.serial.load(Ordering::Relaxed) == serial {
                return true; // (asked already: the first ask's fade and respawn stand)
            }
        }
        let Some(i) = free else { return false };
        let d = &self.despawns[i];
        d.actor.store(actor, Ordering::Relaxed);
        d.serial.store(serial, Ordering::Relaxed);
        d.fade.store(fade, Ordering::Relaxed);
        d.respawn.store(respawn.code(), Ordering::Relaxed);
        d.want_ns.store(host_sys::time::now_ns(), Ordering::Relaxed);
        self.busy.fetch_add(1, Ordering::Release);
        d.state.store(D_WANT, Ordering::Release);
        true
    }

    /// Despawns waiting.
    #[must_use]
    pub fn despawns_waiting(&self) -> usize {
        self.despawns.iter().filter(|d| d.state.load(Ordering::Acquire) == D_WANT).count()
    }

    /// The respawns asked since the last call, taken.
    pub fn respawn_writes(&self, _main: &MainThread) -> Vec<RespawnWrite> {
        self.respawns().drain(..).collect()
    }

    /// Whether a save is played: see [`play`].
    pub fn play(&self, played: bool) {
        self.played.store(played, Ordering::Release);
    }

    /// Slots in use and despawns waiting.
    #[must_use]
    pub fn busy(&self) -> u32 {
        self.busy.load(Ordering::Acquire)
    }

    /// Counts since the start.
    #[must_use]
    pub fn counts(&self) -> SpawnCounts {
        self.counts.get()
    }
}

impl Default for Spawner {
    fn default() -> Self {
        Self::new()
    }
}

static SPAWNER: Spawner = Spawner::new();

/// Asks for an actor of file name `name` (1 to 63 letters, digits and `_`) at `pos` (metres) turned by `rot` (a 3x3 by
/// rows, as [`crate::actors::rotation_from_angles`] makes it) (`game_spawn_ask`): the slot (1 to [`SLOTS`]), or
/// `None` (no spawner in this build, not a name, no slot free). Asked of the game at Hero's next active update.
pub fn ask(main: &MainThread, name: &str, pos: &[f32; 3], rot: &[f32; 9]) -> Option<usize> {
    SPAWNER.ask(main, name, pos, rot)
}

/// The slot's request cancelled or its actor deleted at Hero's next active update (`game_spawn_remove`; while play is
/// closed, the next one after it opens again: by then the game removed it, and the slot ends gone or closed). Once a
/// slot. Any thread.
pub fn remove(slot: usize) {
    SPAWNER.remove(slot);
}

/// What the slot is now (`game_spawn_poll`). Any thread.
#[must_use]
pub fn poll(slot: usize) -> SpawnInfo {
    SPAWNER.poll(slot)
}

/// An ended slot freed (`game_spawn_release`): its cells are asked with again only after [`AGAIN_MS`]. Nothing for
/// another state.
pub fn release(main: &MainThread, slot: usize) {
    SPAWNER.release(main, slot);
}

/// Whether a save is played, as the caller tells it each frame while it has slots (`game_spawn_play`; the gate's
/// first input): false closes the gate. Co-op passes its own presence gate here when it lands. Any thread.
pub fn play(played: bool) {
    SPAWNER.play(played);
}

/// Slots in use (not free), and despawns waiting (`game_spawn_busy`). Any thread.
#[must_use]
pub fn busy() -> u32 {
    SPAWNER.busy()
}

/// Asks for the actor at that address with that serial to be taken away at Hero's next active update
/// (`game_spawn_despawn`): with the fade when `fade`; `respawn` asks the game to bring it back or not
/// ([`Respawn::Game`]: neither). True when asked (or asked already), false when the build has no despawn or
/// [`DESPAWNS`] wait.
pub fn despawn(main: &MainThread, actor: u64, serial: u32, fade: bool, respawn: Respawn) -> bool {
    SPAWNER.despawn(main, actor, serial, fade, respawn)
}

/// Despawns waiting (`game_spawn_despawns`; while any does, the caller keeps telling [`play`]). Any thread.
#[must_use]
pub fn despawns() -> usize {
    SPAWNER.despawns_waiting()
}

/// The respawns asked since the last call, taken (`game_spawn_respawn_writes`; the mod API's undo journal). Each is
/// told before its despawn stops waiting, so a caller that sees [`despawns`] 0 after taking has them all.
pub fn respawn_writes(main: &MainThread) -> Vec<RespawnWrite> {
    SPAWNER.respawn_writes(main)
}

/// The placement's flag asked to be `value` through the game's own setter, as a despawn asks it: an undo's
/// (`game_spawn_respawn_set`). On the main thread at the acquire phase (a guest thread): whether it was asked.
pub fn respawn_set(_main: &MainThread, placement: u64, value: bool) -> bool {
    let Some(manager) = GameData::current() else { return false };
    if !features().despawn || placement == 0 {
        return false;
    }
    call::spawn::respawn_set_own(&mut OwnThread, manager.addr(), value, placement).is_ok()
}

/// Hero's update (`game_spawn_hero_update`; host/hos_main.c's Hero lift calls it, on the guest worker that updates
/// him, `g` its context): the despawns, then each slot asked, followed, taken, placed or removed, as the gate allows.
/// One load while no slot is in use.
pub fn hero_update(g: &mut GuestCtx<'_>) {
    SPAWNER.hero_update(g);
}

/// Every slot free and Hero's side made anew, for a fake game's new world (the feature `fake`): what a game's start has.
#[cfg(feature = "fake")]
pub fn fake_reset() {
    for s in &SPAWNER.slots {
        s.state.store(S_FREE, Ordering::Relaxed);
        s.again_ns.store(0, Ordering::Relaxed);
    }
    for d in &SPAWNER.despawns {
        d.state.store(D_FREE, Ordering::Relaxed);
    }
    SPAWNER.busy.store(0, Ordering::Relaxed);
    SPAWNER.played.store(false, Ordering::Relaxed);
    *SPAWNER.hero.lock().unwrap_or_else(PoisonError::into_inner) = HeroSide::new();
    SPAWNER.respawns().clear();
}

/// Hero's update as a fake game plays it (the feature `fake`: `Longshot.exe mod test`), on a context of its own whose
/// stack is at `sp`: what [`hero_update`] does on the guest worker that updates him.
#[cfg(feature = "fake")]
pub fn fake_hero_update(sp: u64) {
    let mut raw = guest::Ctx::zeroed();
    raw.x[31] = sp;
    let mut g = GuestCtx::new(&mut raw);
    SPAWNER.hero_update(&mut g);
}

/// Counts since the start (`game_spawn_counts`). Any thread.
#[must_use]
pub fn counts() -> SpawnCounts {
    SPAWNER.counts()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actors::testing::*;
    use crate::locations::fake as locations;
    use host_sys::call::CallResult;
    use host_sys::fake;
    use std::cell::RefCell;
    use std::rc::Rc;

    const MADE_ACTOR: u64 = ACTORS + 0x8_0000;
    const REQUEST: u64 = MISC + 0x6_0000;

    /// The routines' calls, in order: each one's name and arguments.
    type CallLog = Rc<RefCell<Vec<(&'static str, Vec<u64>)>>>;

    /// A spawner build: the routines, each call written down (its name and arguments); the create puts a request in
    /// its cell, the take hands over `MADE_ACTOR`.
    fn spawn_world() -> CallLog {
        world();
        fake::set_build("t", layout::BUILD);
        let calls = Rc::new(RefCell::new(Vec::new()));
        let names = ["create", "take", "drop", "find", "free", "delete_req", "delete", "matrix"];
        for (k, (at, name)) in ROUTINES.iter().zip(names).enumerate() {
            let f = 0x8e60_0000 + 0x1000 * k as u64;
            locations::set(*at, f);
            let c = calls.clone();
            fake::add_function(f, move |a| {
                c.borrow_mut().push((name, a.to_vec()));
                let x0 = match name {
                    "create" => {
                        fake::write_u64(a[3], REQUEST);
                        1
                    }
                    "take" => MADE_ACTOR,
                    _ => 0,
                };
                CallResult { x0, ..CallResult::default() }
            });
        }
        let holder = MISC + 0x40;
        fake::write_u64(holder, MISC + 0x80);
        locations::set(Location::spawn_actorMgr, holder);
        locations::set(Location::spawn_emptyText, MISC + 0xc0);
        calls
    }

    /// The made actor: alive (state 4, its number), its file the name asked.
    fn make_actor(name: &[u8]) {
        fake::write_u32(MADE_ACTOR + layout::ACTOR_STATE.offset(), 4);
        fake::write_u32(MADE_ACTOR + layout::ACTOR_ID.offset(), 55);
        let text = MISC + 0x7_0000;
        fake::write(text, name);
        fake::write_u64(MADE_ACTOR + layout::ACTOR_FILE.offset(), text);
    }

    fn update(sp: &Spawner, hero: &mut HeroSide, gate: Gate) {
        let mut raw = guest::Ctx::zeroed();
        raw.x[31] = MISC + 0xf_0000;
        sp.step(&mut GuestCtx::new(&mut raw), hero, gate, host_sys::time::now_ns());
    }

    const ROT: [f32; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];

    #[test]
    fn the_gate_is_68s() {
        let open = GateIn { played: true, clock_seen: true, event: Some(false), ..GateIn::default() };
        assert_eq!(gate(&open), Gate::Active);
        assert_eq!(gate(&GateIn { played: false, ..open }), Gate::Closed);
        assert_eq!(gate(&GateIn { loading: true, ..open }), Gate::Closed);
        assert_eq!(gate(&GateIn { moving: 4, ..open }), Gate::Closed);
        assert_eq!(gate(&GateIn { clock_seen: false, ..open }), Gate::Closed);
        assert_eq!(gate(&GateIn { clock_age_ms: CLOCK_MS, ..open }), Gate::Held);
        assert_eq!(gate(&GateIn { event: Some(true), ..open }), Gate::Held);
        assert_eq!(gate(&GateIn { event: None, ..open }), Gate::Held, "no event manager: nothing done");
    }

    /// The gate as Hero's update reads it: the play clock (a UInt flag of GameDataMgr) ticking, and EventMgr's event
    /// word, behind the named location's holder as the game keeps it; `event` is the manager's word, `holder_word` an
    /// unrelated word of the holder at the same offset.
    fn gate_read(event: u64, holder_word: u64) -> Gate {
        world();
        let (slot, mgr, table, entries) = (MISC + 0x9_0000, MISC + 0x9_1000, MISC + 0x9_2000, MISC + 0x9_3000);
        // (GameDataMgr behind two pointers, as flags::GameData::current reads it: the location, its holder, the manager)
        fake::write_u64(slot, slot + 8);
        fake::write_u64(slot + 8, mgr);
        locations::set(Location::flags_manager, slot);
        let c = crate::flags::FlagKind::UInt.container();
        fake::write_u32(mgr + c.at + 8, 1);
        fake::write_u64(mgr + c.at + 16, entries);
        fake::write_u64(mgr + c.at + 24, table);
        fake::write_u32(mgr + c.at + 36, 1);
        fake::write_u32(table, layout::F_PLAY_CLOCK);
        // (the location is a slot holding the holder, which holds EventMgr: state::event reads through both)
        let (at, holder, events) = (MISC + 0x9_6000, MISC + 0x9_4000, MISC + 0x9_5000);
        fake::write_u64(at, holder);
        fake::write_u64(holder, events);
        fake::write_u64(holder + 104, holder_word);
        fake::write_u64(events + 104, event);
        locations::set(Location::state_eventMgr, at);
        let sp = Spawner::new();
        sp.play(true);
        let mut hero = HeroSide::new();
        // (a time past 0: the stand-in's clock stands at 0, and a clock seen at 0 is a clock never seen)
        let now = 1_000_000_000;
        fake::write_u32(entries + c.value, 10);
        assert_eq!(sp.gate_now(&mut hero, now), Gate::Closed, "the clock's first read: not yet seen ticking");
        fake::write_u32(entries + c.value, 11);
        sp.gate_now(&mut hero, now)
    }

    #[test]
    fn the_gate_reads_eventmgrs_event_behind_its_holder() {
        assert_eq!(gate_read(0, 0), Gate::Active, "no event: open");
        assert_eq!(gate_read(1, 0), Gate::Held, "an event plays: held, whatever the holder's own word");
        assert_eq!(gate_read(0, 1), Gate::Active, "the holder's word is not the event");
    }

    #[test]
    fn an_actor_is_asked_taken_placed_and_removed() {
        let calls = spawn_world();
        let sp: &'static Spawner = Box::leak(Box::new(Spawner::new()));
        let main = MainThread::for_tests();
        let slot = sp.ask(&main, "Obj_Pot_A_01", &[1.0, 2.0, 3.0], &ROT).expect("a slot");
        assert_eq!(sp.busy(), 1);
        assert_eq!(sp.poll(slot).state, SpawnState::Waiting);
        let mut hero = HeroSide::new();
        update(sp, &mut hero, Gate::Held);
        assert!(calls.borrow().is_empty(), "held: nothing asked");
        update(sp, &mut hero, Gate::Active);
        assert_eq!(calls.borrow()[0].0, "create");
        let b = hero.block_of(0);
        assert_eq!(calls.borrow()[0].1[..5], [MISC + 0x80, b, b + layout::BLOCK_PLACE, b + layout::BLOCK_REQUEST, 1]);
        assert_eq!(fake::read(b + layout::BLOCK_TEXT, 13), b"Obj_Pot_A_01\0");
        assert_eq!(fake::read(b + layout::BLOCK_PLACE + layout::PLACE_POS + 8, 4), 3.0f32.to_le_bytes());
        // not made yet: it waits
        update(sp, &mut hero, Gate::Active);
        assert_eq!(sp.poll(slot).state, SpawnState::Waiting);
        // made: taken, checked alive, placed once
        fake::write_u32(REQUEST, 3);
        make_actor(b"Obj_Pot_A_01\0");
        update(sp, &mut hero, Gate::Active);
        let info = sp.poll(slot);
        assert_eq!((info.state, info.actor, info.actor_id), (SpawnState::Made, MADE_ACTOR, 55));
        assert!(calls.borrow().iter().any(|(n, a)| *n == "matrix" && a[0] == MADE_ACTOR));
        assert_eq!(fake::read(MADE_ACTOR + layout::ACTOR_POS + 4, 4), 2.0f32.to_le_bytes());
        // removed as asked: the generic delete
        sp.remove(slot);
        update(sp, &mut hero, Gate::Active);
        assert_eq!(sp.poll(slot).state, SpawnState::Ended(SpawnWhy::Removed));
        assert!(calls.borrow().iter().any(|(n, a)| *n == "delete" && a[..2] == [MADE_ACTOR, 0]));
        sp.release(&main, slot);
        assert_eq!(sp.busy(), 0);
        assert_eq!(sp.poll(slot).state, SpawnState::None);
        assert_ne!(sp.ask(&main, "Obj_Pot_A_01", &[0.0; 3], &ROT), Some(slot), "its cells wait AGAIN_MS");
        assert_eq!(sp.counts().removed, 1);
    }

    #[test]
    fn closed_play_removes_what_was_made_and_an_unasked_slot_ends_without_a_call() {
        let calls = spawn_world();
        let sp: &'static Spawner = Box::leak(Box::new(Spawner::new()));
        let main = MainThread::for_tests();
        let slot = sp.ask(&main, "Enemy_Octorok", &[0.0; 3], &ROT).unwrap();
        let mut hero = HeroSide::new();
        update(sp, &mut hero, Gate::Active);
        fake::write_u32(REQUEST, 3);
        make_actor(b"Enemy_Octorok\0");
        update(sp, &mut hero, Gate::Active);
        assert_eq!(sp.poll(slot).state, SpawnState::Made);
        update(sp, &mut hero, Gate::Closed);
        assert_eq!(sp.poll(slot).state, SpawnState::Ended(SpawnWhy::Closed));
        assert_eq!(sp.counts().closed, 1);
        // the game removed it itself: another file's actor in its memory
        let other = sp.ask(&main, "Enemy_Keese", &[0.0; 3], &ROT).unwrap();
        sp.remove(other);
        let before = calls.borrow().len();
        update(sp, &mut hero, Gate::Held);
        assert_eq!(sp.poll(other).state, SpawnState::Ended(SpawnWhy::Cancelled));
        assert_eq!(calls.borrow().len(), before, "never asked of the game: no call");
    }

    #[test]
    fn a_made_actor_another_file_now_is_gone() {
        spawn_world();
        let sp: &'static Spawner = Box::leak(Box::new(Spawner::new()));
        let main = MainThread::for_tests();
        let slot = sp.ask(&main, "Obj_Pot_A_01", &[0.0; 3], &ROT).unwrap();
        let mut hero = HeroSide::new();
        update(sp, &mut hero, Gate::Active);
        fake::write_u32(REQUEST, 3);
        make_actor(b"Obj_Pot_A_01\0");
        update(sp, &mut hero, Gate::Active);
        make_actor(b"Obj_Rock\0");
        update(sp, &mut hero, Gate::Active);
        assert_eq!(sp.poll(slot).state, SpawnState::Ended(SpawnWhy::Gone));
    }

    #[test]
    fn a_request_the_game_gives_up_is_dropped() {
        let calls = spawn_world();
        let sp: &'static Spawner = Box::leak(Box::new(Spawner::new()));
        let main = MainThread::for_tests();
        let slot = sp.ask(&main, "Obj_Pot_A_01", &[0.0; 3], &ROT).unwrap();
        let mut hero = HeroSide::new();
        update(sp, &mut hero, Gate::Active);
        fake::write_u32(REQUEST, 4);
        update(sp, &mut hero, Gate::Active);
        assert_eq!(sp.poll(slot).state, SpawnState::Ended(SpawnWhy::GivenUp));
        assert!(calls.borrow().iter().any(|(n, a)| *n == "drop" && a[0] == REQUEST));
    }

    #[test]
    fn a_bad_ask_is_refused() {
        spawn_world();
        let sp: &'static Spawner = Box::leak(Box::new(Spawner::new()));
        let main = MainThread::for_tests();
        assert_eq!(sp.ask(&main, "", &[0.0; 3], &ROT), None);
        assert_eq!(sp.ask(&main, "Pack/Actor/x", &[0.0; 3], &ROT), None);
        assert_eq!(sp.ask(&main, "Pot", &[f32::INFINITY, 0.0, 0.0], &ROT), None);
        fake::set_build("t", "another");
        assert_eq!(sp.ask(&main, "Pot", &[0.0; 3], &ROT), None);
        assert!(name_ok("Obj_Pot_A_01") && !name_ok(&"a".repeat(64)));
    }

    #[test]
    fn a_despawn_deletes_the_same_actor_only() {
        let calls = spawn_world();
        let sp: &'static Spawner = Box::leak(Box::new(Spawner::new()));
        let main = MainThread::for_tests();
        put_actor(0, 9);
        fake::write_u32(actor(0) + layout::ACTOR_STATE.offset(), 4);
        put_actor(1, 10);
        fake::write_u32(actor(1) + layout::ACTOR_STATE.offset(), 4);
        assert!(sp.despawn(&main, actor(0), 9, false, Respawn::Game));
        assert!(sp.despawn(&main, actor(0), 9, true, Respawn::Back), "asked already");
        assert!(sp.despawn(&main, actor(1), 99, false, Respawn::Game));
        assert_eq!((sp.busy(), sp.despawns_waiting()), (2, 2));
        let mut hero = HeroSide::new();
        update(sp, &mut hero, Gate::Active);
        let deleted: Vec<u64> = calls.borrow().iter().filter(|(n, _)| *n == "delete").map(|(_, a)| a[0]).collect();
        assert_eq!(deleted, [actor(0)], "the other's serial is not the one named");
        assert_eq!((sp.counts().despawned, sp.counts().despawns_dropped), (1, 1));
        assert_eq!(sp.busy(), 0);
        assert!(sp.respawn_writes(&main).is_empty(), "no respawn asked");
    }

    #[test]
    fn a_despawn_waits_while_held_and_drops_when_closed() {
        spawn_world();
        let sp: &'static Spawner = Box::leak(Box::new(Spawner::new()));
        let main = MainThread::for_tests();
        put_actor(0, 9);
        assert!(sp.despawn(&main, actor(0), 9, false, Respawn::Game));
        let mut hero = HeroSide::new();
        update(sp, &mut hero, Gate::Held);
        assert_eq!(sp.despawns_waiting(), 1);
        update(sp, &mut hero, Gate::Closed);
        assert_eq!((sp.despawns_waiting(), sp.counts().despawns_dropped), (0, 1));
    }
}
