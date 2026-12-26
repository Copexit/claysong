//! Attaching an actor to a bone of another: the game's own model bind, asked for on the main thread and made at the
//! child's own update, as the game's behaviour-tree action OneShotModelBindSetModelBind (f_829108c0) makes it from the
//! child's tree. The mod API's `actors.attach` and `actors.detach` use it. What was read of the game and how sure it
//! is: docs/dev/reference/actors.md#attaching; the layout: [`crate::layout::attach`].
//!
//! **Where it runs.** Every call into the game is made at the child's own update (the site `actors.bind`, at the
//! entry of GameActor's per-frame method, after `actors.write`: an inline table rule), on the thread about to update
//! it, as the game's action runs from the child's own tree. The main thread fills a slot and flips its state; the
//! child's update does the rest and says what came of it ([`site_binds`]). With no slot asking for a bind or a clear,
//! no table is published and the site is one relaxed load.
//!
//! **The hand-over.** A slot's state word is the hand-over between the threads: the main thread owns a free or ended
//! slot (fills its ask, reads its outcome) and moves an asked or unbinding one only with a compare-and-swap; the
//! child's update takes an asked or unbinding slot with a compare-and-swap to busy, makes the game's call, and stores
//! made or ended with release. A detach is a flag the main thread sets; the frame turns it into a cancel (not made
//! yet) or an unbinding slot (made). Each frame that has asks or clears, the main thread publishes one table of them,
//! by child, a clear before a bind of the same child, so that attaching an actor again is its old bind cleared and the
//! new one made in the same update.
//!
//! **Generations.** A slot's state word carries its generation, counted once more by each ask the slot takes, and
//! each entry of a table names the generation it was published for: a child's update may still hold a table the frame
//! has taken back (the site loaded it before), and the main thread may have cancelled, released and given the slot to
//! another ask since. The update's compare-and-swap expects the entry's generation with the state, so an old entry
//! takes nothing of a new ask.
//!
//! Not offered: a bind type of 5 (several bones: a list of sub-binds at +0x1a8/+0x1b0), and a physics joint between
//! two rigid bodies (the Liftable's constraint): the joint's create needs a heap that lives as long as the constraint,
//! and what a constraint in the world does when one of its bodies is deleted was not read.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use game_sites::{MainCell, MainThread};
use guest::GuestCtx;

use crate::actors::{is_game_actor, ptr, ptr_at, publish_rule, put_floats};
use crate::call;
use crate::layout::actors as actor_layout;
use crate::layout::attach as layout;
use crate::locations::Location;
use crate::mem;

/// Binds at once, every user's together.
pub const SLOTS: usize = 64;
/// A bone's name holds 1 to this many bytes less one (printable ASCII, no space).
pub const BONE_MAX: usize = 64;
/// A bind or a clear the child's update has not taken in this many frames (frozen out of range, or gone) is given up.
pub const ASK_FRAMES: u32 = 30;
/// The data rule's table.
const TABLE: &str = "actors.binds";

/// Whether this build offers attaching (`game_attach_features`' one bit): it is the build of the model bind's layout,
/// and has GameActor's update, the bind's set and clear and the connection setter.
#[must_use]
pub fn features() -> bool {
    host_sys::info::build_id() == layout::BUILD
        && [
            Location::actors_update,
            Location::attach_modelBindSet,
            Location::attach_modelBindClear,
            Location::attach_connectionSet,
        ]
        .iter()
        .all(|l| l.func().is_some())
}

/// How a bound child follows the bone, in Claysong's own words and order (modapi/schema/types.toml's AttachMode).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AttachMode {
    /// The bone's position and rotation.
    #[default]
    Follow,
    /// The bone's position, and its turn about the up axis only.
    Upright,
    /// The bone's position only.
    Position,
    /// The bone's position, the parent model's rotation.
    ModelTurn,
    /// The bone's position, rotation and scale.
    Scaled,
    /// The bone's position and scale.
    PositionScaled,
}

/// The game's bind types by their number (the request's +0x38), each mapped to Claysong's mode: keyed by the game's
/// number, listed in Claysong's order.
const BINDS: [(u32, AttachMode); 6] = [
    (0, AttachMode::Follow),
    (1, AttachMode::Upright),
    (3, AttachMode::Position),
    (4, AttachMode::ModelTurn),
    (2, AttachMode::Scaled),
    (6, AttachMode::PositionScaled),
];

impl AttachMode {
    /// Every mode, in Claysong's order.
    pub const ALL: [AttachMode; 6] = [
        AttachMode::Follow,
        AttachMode::Upright,
        AttachMode::Position,
        AttachMode::ModelTurn,
        AttachMode::Scaled,
        AttachMode::PositionScaled,
    ];

    /// The mode of that number in Claysong's order, `None` past the end.
    #[must_use]
    pub fn from_index(i: usize) -> Option<Self> {
        Self::ALL.get(i).copied()
    }

    /// The game's bind type number of the mode (`game_attach_bind_value`).
    #[must_use]
    pub fn game_value(self) -> u32 {
        BINDS.iter().find(|(_, m)| *m == self).map_or(0, |(g, _)| *g)
    }
}

/// `game_attach_bind_value`: see [`AttachMode::game_value`].
#[must_use]
pub fn bind_value(mode: AttachMode) -> u32 {
    mode.game_value()
}

/// Why a slot ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AttachWhy {
    /// Cleared as asked.
    Detached,
    /// The child was bound already when its update came (the game's own bind): not made.
    Busy,
    /// The parent was gone or torn down when the child's update came: not made.
    Parent,
    /// The game's bind did not take (the child is not a GameActor with a model bind now, or the component did not
    /// keep the parent).
    Refused,
    /// The game bound the child to something else since: its bind stands, nothing cleared.
    Replaced,
    /// The child's update did not come within [`ASK_FRAMES`].
    Timeout,
    /// Given up before the child's update took it.
    Cancelled,
    /// The child went ([`forget`]): nothing of it to clear.
    Gone,
    /// The request's cells could not be allocated.
    NoMemory,
}

/// What a slot is now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AttachState {
    /// Free, or not a slot.
    None,
    /// The bind is asked of the child's next update.
    Asked,
    /// The child is bound to the parent's bone.
    Made,
    /// The clear is asked of the child's next update.
    Unbinding,
    /// Over: [`release`] frees the slot.
    Ended(AttachWhy),
}

/// A bind asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct AttachAsk {
    /// The child's address (the host's own, never a script's).
    pub child: u64,
    /// The parent's address.
    pub parent: u64,
    /// The bone: 1 to 63 bytes of printable ASCII, no space.
    pub bone: String,
    /// How the child follows it.
    pub mode: AttachMode,
    /// From the bone: a 3x4 by rows, the rotation and the translation (metres).
    pub offset: [f32; 12],
}

/// A made bind's bone, as the parent's model resolved it (the component's +0x38).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Bone {
    /// The slot is not made, or the component unreadable.
    Unknown,
    /// Not resolved: the calc has not found a bone of that name, or not run yet.
    Unresolved,
    /// The bone's index.
    Index(u16),
}

/// Counts since the start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AttachCounts {
    /// Binds made.
    pub made: u32,
    /// Clears made.
    pub cleared: u32,
    /// Refused: busy, parent, refused.
    pub refused: u32,
    /// Replaced by the game.
    pub replaced: u32,
    /// Given up.
    pub timeouts: u32,
}

// ---- the slots, shared with the children's updates ----

const S_FREE: u32 = 0;
const S_ASKED: u32 = 1;
const S_MADE: u32 = 2;
const S_UNBINDING: u32 = 3;
const S_BUSY: u32 = 4;
const S_ENDED: u32 = 5;
/// A state word: the generation above these bits, the state below.
const S_BITS: u32 = 8;
const S_MASK: u32 = (1 << S_BITS) - 1;

/// A slot's ask and outcome: written by the main thread while the slot is free or ended, and by the child's update
/// while it holds the slot busy; each side reads it after the state word's acquire. The lock is never contended by
/// that hand-over, and never held across a call into the game.
#[derive(Debug, Clone, Copy)]
struct SlotData {
    child: u64,
    parent: u64,
    /// The bone's name, NUL-ended.
    bone: [u8; BONE_MAX],
    mode: AttachMode,
    offset: [f32; 12],
    /// The child's components at the ask (another actor in its memory has others).
    components: u64,
    /// (made) the parent's handle object and id, as the component keeps them.
    parent_handle: u64,
    parent_id: u32,
    why: Option<AttachWhy>,
}

const EMPTY: SlotData = SlotData {
    child: 0,
    parent: 0,
    bone: [0; BONE_MAX],
    mode: AttachMode::Follow,
    offset: [0.0; 12],
    components: 0,
    parent_handle: 0,
    parent_id: 0,
    why: None,
};

/// One slot: its state word (atomic) and its data.
#[derive(Debug)]
struct Slot {
    word: AtomicU32,
    data: Mutex<SlotData>,
}

impl Slot {
    const fn new() -> Self {
        Self { word: AtomicU32::new(0), data: Mutex::new(EMPTY) }
    }

    fn data(&self) -> std::sync::MutexGuard<'_, SlotData> {
        self.data.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn state(&self) -> u32 {
        self.word.load(Ordering::Acquire) & S_MASK
    }

    /// The holder's next state (the main thread for a free or ended slot, the child's update for a busy one), the
    /// generation kept.
    fn set_state(&self, to: u32) {
        let w = self.word.load(Ordering::Relaxed);
        self.word.store((w & !S_MASK) | to, Ordering::Release);
    }

    /// From state `from` to `to`, whatever its generation: whether it was in `from`.
    fn cas_state(&self, from: u32, to: u32) -> bool {
        let mut w = self.word.load(Ordering::Acquire);
        while w & S_MASK == from {
            match self.word.compare_exchange(w, (w & !S_MASK) | to, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return true,
                Err(now) => w = now,
            }
        }
        false
    }

    /// Ended, for that reason.
    fn end(&self, why: AttachWhy) {
        self.data().why = Some(why);
        self.set_state(S_ENDED);
    }
}

/// The counts, kept on the children's threads too.
#[derive(Debug)]
struct Counts {
    made: AtomicU32,
    cleared: AtomicU32,
    refused: AtomicU32,
    replaced: AtomicU32,
    timeouts: AtomicU32,
}

fn bump(c: &AtomicU32) {
    c.fetch_add(1, Ordering::Relaxed);
}

/// Every slot, shared by the main thread and the children's updates.
#[derive(Debug)]
pub struct Slots {
    slots: [Slot; SLOTS],
    counts: Counts,
}

impl Slots {
    /// Every slot free.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: [const { Slot::new() }; SLOTS],
            counts: Counts {
                made: AtomicU32::new(0),
                cleared: AtomicU32::new(0),
                refused: AtomicU32::new(0),
                replaced: AtomicU32::new(0),
                timeouts: AtomicU32::new(0),
            },
        }
    }

    fn counts(&self) -> AttachCounts {
        let c = &self.counts;
        AttachCounts {
            made: c.made.load(Ordering::Relaxed),
            cleared: c.cleared.load(Ordering::Relaxed),
            refused: c.refused.load(Ordering::Relaxed),
            replaced: c.replaced.load(Ordering::Relaxed),
            timeouts: c.timeouts.load(Ordering::Relaxed),
        }
    }
}

impl Default for Slots {
    fn default() -> Self {
        Self::new()
    }
}

/// One ask or clear of the table, by child: exactly the C's `BindEntry`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BindEntry {
    /// The child.
    pub actor: u64,
    /// Its components at the ask.
    pub components: u64,
    /// The slot, from 1.
    pub slot: u32,
    /// 0 a clear, 1 a bind.
    pub op: u32,
    /// The slot's generation when published.
    pub generation: u32,
    pad: u32,
}

/// The table the site reads: its header and entries exactly the C's `BindTable { u32 n, pad; BindEntry e[]; }`
/// (sorted by child, a clear before a bind, then by slot), with room for every slot, then what only the Rust side
/// reads (the lifted C hands the table back to [`site_binds`] whole): the slots and their cells.
#[repr(C)]
#[derive(Debug)]
pub struct BindTable {
    /// Entries in use.
    pub n: u32,
    pad: u32,
    /// The entries (the first `n`).
    pub e: [BindEntry; SLOTS],
    slots: &'static Slots,
    /// The slots' cells in guest memory, one [`layout::BLOCK_SIZE`] each.
    blocks: u64,
}

const _: () = {
    use core::mem::{offset_of, size_of};
    assert!(size_of::<BindEntry>() == 32);
    assert!(offset_of!(BindEntry, slot) == 16);
    assert!(offset_of!(BindEntry, generation) == 24);
    assert!(offset_of!(BindTable, e) == 8);
};

impl BindTable {
    /// The entries in use.
    #[must_use]
    pub fn entries(&self) -> &[BindEntry] {
        &self.e[..(self.n as usize).min(SLOTS)]
    }
}

// ---- reading the game (bounded) ----

/// The actor's ModelBind component (of the class the named location gives: a subclass is not taken) and its
/// components.
fn model_bind(actor: u64) -> Option<(u64, u64)> {
    let components = ptr(actor, actor_layout::COMPONENTS)?;
    let mb = ptr(components, layout::MODELBIND)?;
    let class = Location::attach_modelBindVtable.addr();
    (class != 0 && layout::MODELBIND_VTABLE.read(mb) == Some(class)).then_some((mb, components))
}

/// The engine's stale-handle test, on the actor itself: its handle object names it and its id, and it is not torn
/// down. Its id and handle object.
fn alive(actor: u64) -> Option<(u32, u64)> {
    if !is_game_actor(actor) {
        return None;
    }
    let handle = ptr(actor, layout::ACTOR_HANDLE)?;
    let id = layout::ACTOR_ID.read(actor).unwrap_or(u32::MAX);
    let state = layout::ACTOR_STATE.read(actor).unwrap_or(actor_layout::STATE_TEARDOWN_FIRST);
    let torn = (actor_layout::STATE_TEARDOWN_FIRST..=actor_layout::STATE_TEARDOWN_LAST).contains(&state);
    let ok = id != u32::MAX
        && !torn
        && ptr(handle, layout::HANDLE_ACTOR) == Some(actor)
        && layout::HANDLE_ID.read(handle).unwrap_or(u32::MAX) == id;
    ok.then_some((id, handle))
}

/// Whether the actor can be bound now (`game_attach_free`): a GameActor with a ModelBind component that is not bound
/// (by the game or anyone). Bounded reads: any thread.
#[must_use]
pub fn free(child: u64) -> bool {
    features()
        && alive(child).is_some()
        && model_bind(child).is_some_and(|(mb, _)| layout::MODELBIND_ID.read(mb).unwrap_or(0) == u32::MAX)
}

/// Whether the actor can be a parent now (`game_attach_parent_ok`): a GameActor whose handle object names it, not torn
/// down.
#[must_use]
pub fn parent_ok(parent: u64) -> bool {
    features() && alive(parent).is_some()
}

/// Why the actor cannot be bound now, in words (for the log), `None` when it can (`game_attach_why_not`).
#[must_use]
pub fn why_not(child: u64) -> Option<String> {
    if !features() {
        return Some("this build has no model bind to make".into());
    }
    if alive(child).is_none() {
        return Some("it is not a live GameActor now".into());
    }
    let Some(components) = ptr(child, actor_layout::COMPONENTS) else { return Some("it has no components".into()) };
    let Some(mb) = ptr(components, layout::MODELBIND) else {
        return Some("it has no ModelBind component (its components' +0x18 is 0)".into());
    };
    let class = layout::MODELBIND_VTABLE.read(mb);
    if class.is_none() || class != Some(Location::attach_modelBindVtable.addr()) {
        return Some(format!("its components' +0x18 is not a ModelBind (class {:#x})", class.unwrap_or(0)));
    }
    let id = layout::MODELBIND_ID.read(mb).unwrap_or(0);
    (id != u32::MAX).then(|| format!("its ModelBind is bound already (to the actor of id {id})"))
}

/// A bone's name: 1 to 63 bytes of printable ASCII, no space.
fn bone_ok(s: &str) -> bool {
    !s.is_empty() && s.len() < BONE_MAX && s.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

// ---- the child's update ----

/// The site `actors.bind`'s work (`hos_actor_binds`, the inline C's call): the clears and the bind of the table for
/// `actor`, each taken by its slot's word (the generation the entry was published for, in its state) and made the
/// game's own way on this thread. (`longshot-game` exports `hos_actor_binds` around this, with the table the lifted
/// code hands it.)
pub fn site_binds(g: &mut GuestCtx<'_>, table: &BindTable, actor: u64) {
    let entries = table.entries();
    let lo = entries.partition_point(|e| e.actor < actor);
    // (still the actor it was asked for: its class, and its components where they were)
    let Some(first) = entries.get(lo) else { return };
    if first.actor != actor || !is_game_actor(actor) || ptr(actor, actor_layout::COMPONENTS) != Some(first.components) {
        return;
    }
    // (its clears first, then its bind)
    for e in entries[lo..].iter().take_while(|e| e.actor == actor) {
        let Some(i) = (e.slot as usize).checked_sub(1).filter(|&i| i < SLOTS) else { continue };
        let s = &table.slots.slots[i];
        let want = (e.generation << S_BITS) | if e.op != 0 { S_ASKED } else { S_UNBINDING };
        let busy = (e.generation << S_BITS) | S_BUSY;
        if s.word.compare_exchange(want, busy, Ordering::AcqRel, Ordering::Relaxed).is_err() {
            continue;
        }
        if e.op != 0 {
            make_bind(g, table.slots, s, table.blocks + layout::BLOCK_SIZE * i as u64);
        } else {
            make_clear(g, table.slots, s);
        }
    }
}

/// The stack the child's update calls the game on: below what the site's function holds on its stack.
fn call_sp(g: &GuestCtx<'_>) -> u64 {
    g.sp().wrapping_sub(layout::CALL_BELOW_STACK) & !0xf
}

/// The bind, as the game's action asks it: the request in the slot's cells, then the game's bind.
fn make_bind(g: &mut GuestCtx<'_>, slots: &Slots, s: &Slot, b: u64) {
    let d = *s.data();
    let refused = |why| {
        bump(&slots.counts.refused);
        s.end(why);
    };
    let Some((mb, _)) = model_bind(d.child).filter(|&(_, c)| c == d.components) else {
        return refused(AttachWhy::Refused);
    };
    if layout::MODELBIND_ID.read(mb).unwrap_or(0) != u32::MAX {
        return refused(AttachWhy::Busy); // (the game's own bind, or another's: it stands)
    }
    let Some((parent_id, parent_handle)) = alive(d.parent) else { return refused(AttachWhy::Parent) };
    let connection_class = ptr_at(Location::attach_connectionClass.addr(), 0);
    // the parent's connection: empty (as the action's own empty one), then pointed at the parent by the engine's setter
    let mut block = [0u8; layout::BLOCK_SIZE as usize];
    let connection = layout::BLOCK_CONNECTION as usize;
    if let Some(class) = connection_class {
        block[connection + layout::CONNECTION_CLASS..][..8].copy_from_slice(&(class + layout::CONNECTION_CLASS_OFFSET).to_le_bytes());
    }
    block[connection + layout::CONNECTION_ID.offset() as usize..][..4].copy_from_slice(&u32::MAX.to_le_bytes());
    if !mem::write_bytes(b, 0, &block) {
        return refused(AttachWhy::Refused);
    }
    let sp = call_sp(g);
    let connection_at = b + layout::BLOCK_CONNECTION;
    let set = call::attach::connection_set(g, sp, connection_at, d.parent);
    if !set.is_ok_and(|x0| x0 & 1 != 0) || layout::CONNECTION_ID.read(connection_at) != Some(parent_id) {
        return refused(AttachWhy::Parent);
    }
    let bone_len = d.bone.iter().position(|&c| c == 0).unwrap_or(BONE_MAX - 1);
    if !mem::write_bytes(b, layout::BLOCK_BONE, &d.bone[..=bone_len]) {
        return refused(AttachWhy::Refused);
    }
    let mut req = [0u8; layout::REQ_SIZE];
    let mut put = |at: usize, v: &[u8]| req[at..at + v.len()].copy_from_slice(v);
    put(layout::REQ_HOLDER, &0u64.to_le_bytes());
    put(layout::REQ_CONNECTION, &connection_at.to_le_bytes());
    if let Some(class) = connection_class {
        put(layout::REQ_EMPTY, &(class + layout::CONNECTION_CLASS_OFFSET).to_le_bytes());
    }
    put(layout::REQ_EMPTY_ACTOR, &0u64.to_le_bytes());
    put(layout::REQ_EMPTY_ID, &u32::MAX.to_le_bytes());
    put(layout::REQ_EMPTY_FLAG, &1u32.to_le_bytes());
    put(layout::REQ_BONE, &(b + layout::BLOCK_BONE).to_le_bytes());
    put(layout::REQ_SET_BONE, &[1]);
    put(layout::REQ_TYPE, &d.mode.game_value().to_le_bytes());
    put(layout::REQ_FLAG, &[1]);
    put(layout::REQ_SET_FLAG, &[1]);
    let mut offset = [0u8; 48];
    put_floats(&mut offset, &d.offset);
    put(layout::REQ_OFFSET, &offset);
    put(layout::REQ_ROT, &f32::NAN.to_le_bytes());
    put(layout::REQ_TRANS, &f32::NAN.to_le_bytes());
    put(layout::REQ_CHECK, &[1]);
    put(layout::REQ_SCALE, &f32::NAN.to_le_bytes());
    if !mem::write_bytes(b, layout::BLOCK_REQUEST, &req) {
        return refused(AttachWhy::Refused);
    }
    let _ = call::attach::model_bind_set(g, sp, mb, b + layout::BLOCK_REQUEST);
    // (made when the component keeps the parent now)
    if layout::MODELBIND_ID.read(mb).unwrap_or(u32::MAX) != parent_id
        || ptr(mb, layout::MODELBIND_HANDLE) != Some(parent_handle)
    {
        return refused(AttachWhy::Refused);
    }
    {
        let mut data = s.data();
        data.parent_id = parent_id;
        data.parent_handle = parent_handle;
    }
    bump(&slots.counts.made);
    s.set_state(S_MADE);
}

/// The clear, only while the component still names the parent this slot bound.
fn make_clear(g: &mut GuestCtx<'_>, slots: &Slots, s: &Slot) {
    let d = *s.data();
    let mb = model_bind(d.child).filter(|&(mb, c)| {
        c == d.components
            && layout::MODELBIND_ID.read(mb).unwrap_or(u32::MAX) == d.parent_id
            && ptr(mb, layout::MODELBIND_HANDLE) == Some(d.parent_handle)
    });
    let Some((mb, _)) = mb else {
        bump(&slots.counts.replaced);
        return s.end(AttachWhy::Replaced);
    };
    let _ = call::attach::model_bind_clear(g, call_sp(g), mb);
    bump(&slots.counts.cleared);
    s.end(AttachWhy::Detached);
}

// ---- the main thread's side ----

/// The main thread's own of the slots.
pub(crate) struct Attacher {
    slots: &'static Slots,
    /// A detach asked, a slot.
    unbind: [bool; SLOTS],
    /// Frames an ask or a clear has waited, a slot.
    waited: [u32; SLOTS],
    /// Slots not free.
    busy: usize,
    dirty: bool,
    published: bool,
    /// The slots' cells (the host's block of the guest's system region: never freed).
    blocks: Option<u64>,
    storage_failed: bool,
    told_timeout: bool,
}

impl Attacher {
    pub(crate) const fn new(slots: &'static Slots) -> Self {
        Self {
            slots,
            unbind: [false; SLOTS],
            waited: [0; SLOTS],
            busy: 0,
            dirty: false,
            published: false,
            blocks: None,
            storage_failed: false,
            told_timeout: false,
        }
    }

    fn slot(&self, slot: usize) -> Option<(usize, &'static Slot)> {
        let i = slot.checked_sub(1).filter(|&i| i < SLOTS)?;
        let slots: &'static Slots = self.slots;
        Some((i, &slots.slots[i]))
    }

    /// Asks for a bind: see [`bind`].
    pub(crate) fn bind(&mut self, ask: &AttachAsk) -> Option<usize> {
        if !features()
            || !bone_ok(&ask.bone)
            || !is_game_actor(ask.child)
            || !is_game_actor(ask.parent)
            || ask.child == ask.parent
            || !ask.offset.iter().all(|v| v.is_finite())
        {
            return None;
        }
        if self.blocks.is_none() && !self.storage_failed {
            self.blocks = host_sys::mem::sys_alloc(layout::BLOCK_SIZE * SLOTS as u64, 16);
            self.storage_failed = self.blocks.is_none();
        }
        if self.storage_failed {
            return None;
        }
        let (_, components) = model_bind(ask.child)?;
        let slots: &'static Slots = self.slots;
        let i = (0..SLOTS).find(|&i| slots.slots[i].state() == S_FREE)?;
        let s = &slots.slots[i];
        let w = s.word.load(Ordering::Acquire);
        {
            // (all but the word: a child's update holding an old table reads only the word)
            let mut d = s.data();
            *d = EMPTY;
            d.child = ask.child;
            d.parent = ask.parent;
            d.bone[..ask.bone.len()].copy_from_slice(ask.bone.as_bytes());
            d.mode = ask.mode;
            d.offset = ask.offset;
            d.components = components;
        }
        self.unbind[i] = false;
        self.waited[i] = 0;
        self.busy += 1;
        self.dirty = true;
        // (a new generation)
        s.word.store(((w >> S_BITS).wrapping_add(1) << S_BITS) | S_ASKED, Ordering::Release);
        Some(i + 1)
    }

    pub(crate) fn unbind(&mut self, slot: usize) {
        if let Some((i, _)) = self.slot(slot)
            && !self.unbind[i]
        {
            self.unbind[i] = true;
            self.dirty = true;
        }
    }

    pub(crate) fn forget(&mut self, slot: usize) {
        let Some((_, s)) = self.slot(slot) else { return };
        // (a slot the child's update holds now ends on its own)
        let mut w = s.word.load(Ordering::Acquire);
        loop {
            if matches!(w & S_MASK, S_FREE | S_ENDED | S_BUSY) {
                return;
            }
            match s.word.compare_exchange(w, (w & !S_MASK) | S_ENDED, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => {
                    s.data().why = Some(AttachWhy::Gone);
                    self.dirty = true;
                    return;
                }
                Err(now) => w = now,
            }
        }
    }

    pub(crate) fn poll(&self, slot: usize) -> AttachState {
        let Some((i, s)) = self.slot(slot) else { return AttachState::None };
        match s.state() {
            S_ASKED => AttachState::Asked,
            S_MADE => AttachState::Made,
            S_UNBINDING => AttachState::Unbinding,
            S_BUSY if self.unbind[i] => AttachState::Unbinding,
            S_BUSY => AttachState::Asked,
            S_ENDED => AttachState::Ended(s.data().why.unwrap_or(AttachWhy::Refused)),
            _ => AttachState::None,
        }
    }

    pub(crate) fn release(&mut self, slot: usize) {
        let Some((_, s)) = self.slot(slot) else { return };
        if s.state() == S_ENDED {
            s.set_state(S_FREE);
            self.busy -= 1;
        }
    }

    pub(crate) fn bone_index(&self, slot: usize) -> Bone {
        let Some((_, s)) = self.slot(slot) else { return Bone::Unknown };
        if s.state() != S_MADE {
            return Bone::Unknown;
        }
        let child = s.data().child;
        match model_bind(child).and_then(|(mb, _)| layout::MODELBIND_BONE.read(mb)) {
            None => Bone::Unknown,
            Some(layout::BONE_UNRESOLVED) => Bone::Unresolved,
            Some(i) => Bone::Index(i),
        }
    }

    /// A move of the main thread's: from `from` to `to` with a compare-and-swap, the reason kept when it ends it.
    fn moved(&mut self, i: usize, from: u32, to: u32, why: AttachWhy) -> bool {
        let slots: &'static Slots = self.slots;
        let s = &slots.slots[i];
        if !s.cas_state(from, to) {
            return false;
        }
        if to == S_ENDED {
            s.data().why = Some(why);
        }
        self.waited[i] = 0;
        self.dirty = true;
        true
    }

    /// Once a frame: see [`frame`]. `publish` puts a table up (`None`: takes it back) and says whether it did.
    pub(crate) fn frame(&mut self, publish: &mut dyn FnMut(Option<Box<BindTable>>) -> bool) {
        if self.busy == 0 && !self.published {
            return; // (nothing attached or asked: one load)
        }
        let slots: &'static Slots = self.slots;
        let mut pending = 0;
        for (i, s) in slots.slots.iter().enumerate() {
            let st = s.state();
            if st == S_ASKED && self.unbind[i] {
                self.moved(i, S_ASKED, S_ENDED, AttachWhy::Cancelled);
            } else if st == S_MADE && self.unbind[i] {
                self.moved(i, S_MADE, S_UNBINDING, AttachWhy::Detached);
            } else if st == S_MADE {
                // (the game bound the child to something else since: its bind stands, this one is over)
                let d = *s.data();
                let replaced = model_bind(d.child).is_some_and(|(mb, _)| {
                    layout::MODELBIND_ID.read(mb).unwrap_or(u32::MAX) != d.parent_id
                        || ptr(mb, layout::MODELBIND_HANDLE) != Some(d.parent_handle)
                });
                if replaced && self.moved(i, S_MADE, S_ENDED, AttachWhy::Replaced) {
                    bump(&self.slots.counts.replaced);
                }
            } else if st == S_ASKED || st == S_UNBINDING {
                self.waited[i] += 1;
                if self.waited[i] > ASK_FRAMES && self.moved(i, st, S_ENDED, AttachWhy::Timeout) {
                    bump(&self.slots.counts.timeouts);
                    if !self.told_timeout {
                        self.told_timeout = true;
                        host_sys::log::info(&format!(
                            "attach: a bind or a clear was not taken by its actor within {ASK_FRAMES} frames (frozen \
                             out of range, or gone): given up"
                        ));
                    }
                }
            }
            let now = s.state();
            if now == S_ASKED || now == S_UNBINDING {
                pending += 1;
            }
            if now != st {
                self.dirty = true;
            }
        }
        if !self.dirty && (pending != 0) == self.published {
            return;
        }
        self.dirty = false;
        if pending == 0 {
            if self.published && publish(None) {
                self.published = false;
            }
            return;
        }
        let mut t = Box::new(BindTable {
            n: 0,
            pad: 0,
            e: [BindEntry::default(); SLOTS],
            slots: self.slots,
            blocks: self.blocks.unwrap_or(0),
        });
        let mut n = 0;
        for (i, s) in slots.slots.iter().enumerate() {
            let w = s.word.load(Ordering::Acquire);
            let st = w & S_MASK;
            if st != S_ASKED && st != S_UNBINDING {
                continue;
            }
            let d = *s.data();
            t.e[n] = BindEntry {
                actor: d.child,
                components: d.components,
                slot: u32::try_from(i + 1).expect("at most SLOTS"),
                op: u32::from(st == S_ASKED),
                generation: w >> S_BITS,
                pad: 0,
            };
            n += 1;
        }
        t.e[..n].sort_by_key(|e| (e.actor, e.op, e.slot));
        t.n = u32::try_from(n).expect("at most SLOTS");
        if publish(Some(t)) {
            self.published = true;
        } else {
            self.dirty = true; // (the table before stays: tried again next frame)
        }
    }
}

static SLOT_STATE: Slots = Slots::new();
static ATTACHER: MainCell<Attacher> = MainCell::new(Attacher::new(&SLOT_STATE));

/// Asks for a bind (`game_attach_bind`): the slot (1 to [`SLOTS`]), or `None` (no such build, a bad ask, no slot free,
/// no cells). Made at the child's next update after the next [`frame`].
pub fn bind(main: &MainThread, ask: &AttachAsk) -> Option<usize> {
    ATTACHER.borrow(main).bind(ask)
}

/// The slot's bind undone at the child's next update (`game_attach_unbind`): cancelled when not made yet, cleared when
/// it is (only if the component still names the parent bound: else replaced). Once a slot.
pub fn unbind(main: &MainThread, slot: usize) {
    ATTACHER.borrow(main).unbind(slot);
}

/// The slot's child is gone (the list removed it) (`game_attach_forget`): nothing of it is read or cleared again; the
/// slot ends [`AttachWhy::Gone`].
pub fn forget(main: &MainThread, slot: usize) {
    ATTACHER.borrow(main).forget(slot);
}

/// What the slot is now (`game_attach_poll`).
#[must_use]
pub fn poll(main: &MainThread, slot: usize) -> AttachState {
    ATTACHER.borrow(main).poll(slot)
}

/// An ended slot freed (`game_attach_release`). Nothing for another state.
pub fn release(main: &MainThread, slot: usize) {
    ATTACHER.borrow(main).release(slot);
}

/// A made bind's bone as the parent's model resolved it (`game_attach_bone_index`).
#[must_use]
pub fn bone_index(main: &MainThread, slot: usize) -> Bone {
    ATTACHER.borrow(main).bone_index(slot)
}

/// Once a frame after the mods' update (`game_attach_frame`): the asks and clears published for the children's
/// updates (the table taken back when none is left), the waits aged, and a made bind the game replaced ended. One
/// load with no slot in use.
pub fn frame(main: &MainThread) {
    ATTACHER.borrow(main).frame(&mut |t| publish_rule(TABLE, t));
}

/// Slots in use (`game_attach_busy`).
#[must_use]
pub fn busy(main: &MainThread) -> usize {
    ATTACHER.borrow(main).busy
}

/// Counts since the start (`game_attach_counts`). Any thread.
#[must_use]
pub fn counts() -> AttachCounts {
    SLOT_STATE.counts()
}

/// No slot asked or held, and no cells, for a fake game's new world (the feature `fake`): its memory is new, and
/// the slots and their cells are the process's.
#[cfg(feature = "fake")]
pub fn fake_reset(main: &MainThread) {
    for s in &SLOT_STATE.slots {
        s.set_state(S_FREE);
    }
    *ATTACHER.borrow(main) = Attacher::new(&SLOT_STATE);
}

/// The site `actors.bind` as a fake game reaches it (the feature `fake`): the published table's clears and bind for
/// `actor`, made at its update on a stack at `sp`, as [`site_binds`] makes them.
#[cfg(feature = "fake")]
pub fn fake_binds(actor: u64, sp: u64) {
    let Some(id) = game_sites::TableId::by_name(TABLE) else { return };
    game_sites::rules::with_published::<BindTable, _>(id, |t| {
        if let Some(t) = t {
            let mut raw = guest::Ctx::zeroed();
            raw.x[31] = sp;
            site_binds(&mut GuestCtx::new(&mut raw), t, actor);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actors::testing::*;
    use crate::locations::fake as locations;
    use host_sys::call::CallResult;
    use host_sys::fake;

    const CLASS: u64 = 0x8f40_0000;
    const SET: u64 = 0x8e40_0000;
    const CLEAR: u64 = 0x8e40_1000;
    const CONNECTION_SET: u64 = 0x8e40_2000;

    /// A live GameActor: its handle object names it, its id `id`, in the map; `bindable`: a free ModelBind.
    fn put_live(k: u64, id: u32, bindable: bool) {
        put_actor(k, id);
        let a = actor(k);
        let handle = MISC + 0x2_0000 + k * 0x100;
        fake::write_u32(a + layout::ACTOR_ID.offset(), id);
        fake::write_u32(a + layout::ACTOR_STATE.offset(), 4);
        fake::write_u64(a + layout::ACTOR_HANDLE.offset(), handle);
        fake::write_u64(handle + layout::HANDLE_ACTOR.offset(), a);
        fake::write_u32(handle + layout::HANDLE_ID.offset(), id);
        if bindable {
            let mb = MISC + 0x3_0000 + k * 0x200;
            fake::write_u64(components(k) + layout::MODELBIND.offset(), mb);
            fake::write_u64(mb, CLASS);
            fake::write_u32(mb + layout::MODELBIND_ID.offset(), u32::MAX);
            fake::write(mb + layout::MODELBIND_BONE.offset(), &0xffffu16.to_le_bytes());
        }
    }

    fn mb_of(k: u64) -> u64 {
        MISC + 0x3_0000 + k * 0x200
    }

    /// A build that attaches: its id, the routines (the connection setter points a connection at its actor; the bind's set copies
    /// the request's connection into the component; the clear empties it).
    fn attach_world() {
        world();
        fake::set_build("test", layout::BUILD);
        locations::set(Location::attach_modelBindVtable, CLASS);
        locations::set(Location::attach_modelBindSet, SET);
        locations::set(Location::attach_modelBindClear, CLEAR);
        locations::set(Location::attach_connectionSet, CONNECTION_SET);
        fake::add_function(CONNECTION_SET, |a| {
            let (connection, actor) = (a[0], a[1]);
            let handle = u64::from_le_bytes(fake::read(actor + 0x1b0, 8).try_into().unwrap());
            fake::write_u64(connection + 8, handle);
            fake::write(connection + 0x10, &fake::read(actor + 0x18, 4));
            CallResult { x0: 1, ..CallResult::default() }
        });
        fake::add_function(SET, |a| {
            let (mb, req) = (a[0], a[1]);
            let connection = u64::from_le_bytes(fake::read(req + 8, 8).try_into().unwrap());
            fake::write(mb + 0x78, &fake::read(connection + 8, 8));
            fake::write(mb + 0x80, &fake::read(connection + 0x10, 4));
            CallResult::default()
        });
        fake::add_function(CLEAR, |a| {
            fake::write_u32(a[0] + 0x80, u32::MAX);
            CallResult::default()
        });
        put_live(0, 100, true); // the child
        put_live(1, 101, false); // the parent
    }

    fn ask() -> AttachAsk {
        AttachAsk {
            child: actor(0),
            parent: actor(1),
            bone: "Hand_R".into(),
            mode: AttachMode::Scaled,
            offset: [1.0, 0.0, 0.0, 0.5, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        }
    }

    fn attacher() -> Attacher {
        Attacher::new(Box::leak(Box::new(Slots::new())))
    }

    fn child_update(table: &BindTable, actor: u64) {
        let mut raw = guest::Ctx::zeroed();
        raw.x[31] = MISC + 0xf_0000;
        site_binds(&mut GuestCtx::new(&mut raw), table, actor);
    }

    #[test]
    fn modes_map_to_the_games_numbers() {
        assert_eq!(AttachMode::Scaled.game_value(), 2);
        assert_eq!(AttachMode::PositionScaled.game_value(), 6);
        assert_eq!(AttachMode::from_index(3), Some(AttachMode::ModelTurn));
        assert_eq!(AttachMode::from_index(6), None);
        assert!(bone_ok("Hand_R") && !bone_ok("") && !bone_ok("Hand R") && !bone_ok(&"a".repeat(64)));
    }

    #[test]
    fn a_bind_is_made_at_the_childs_update_and_cleared_on_unbind() {
        attach_world();
        assert!(free(actor(0)) && parent_ok(actor(1)) && why_not(actor(0)).is_none());
        let mut a = attacher();
        let slot = a.bind(&ask()).expect("a slot");
        assert_eq!(a.poll(slot), AttachState::Asked);
        let mut tables: Vec<Option<Box<BindTable>>> = Vec::new();
        a.frame(&mut |t| {
            tables.push(t);
            true
        });
        let t = tables.last().unwrap().as_deref().unwrap();
        let want = BindEntry { actor: actor(0), components: components(0), slot: 1, op: 1, generation: 1, pad: 0 };
        assert_eq!(t.entries(), [want]);
        child_update(t, actor(1));
        assert_eq!(a.poll(slot), AttachState::Asked, "another actor's update takes nothing");
        child_update(t, actor(0));
        assert_eq!(a.poll(slot), AttachState::Made);
        assert_eq!(fake::read(mb_of(0) + 0x80, 4), 101u32.to_le_bytes(), "bound to the parent");
        assert_eq!(a.bone_index(slot), Bone::Unresolved);
        assert!(why_not(actor(0)).is_some_and(|w| w.contains("bound already")));
        // the request as the game's action fills it
        let b = t.blocks;
        assert_eq!(fake::read(b + layout::BLOCK_BONE, 7), b"Hand_R\0");
        assert_eq!(fake::read(b + layout::REQ_TYPE as u64, 4), 2u32.to_le_bytes());
        assert_eq!(fake::read(b + layout::REQ_OFFSET as u64 + 12, 4), 0.5f32.to_le_bytes());
        // nothing asked now: the table is taken back
        a.frame(&mut |t| {
            tables.push(t);
            true
        });
        assert!(tables.last().unwrap().is_none());
        a.unbind(slot);
        a.frame(&mut |t| {
            tables.push(t);
            true
        });
        assert_eq!(a.poll(slot), AttachState::Unbinding);
        let t = tables.last().unwrap().as_deref().unwrap();
        assert_eq!(t.entries()[0].op, 0, "a clear");
        child_update(t, actor(0));
        assert_eq!(a.poll(slot), AttachState::Ended(AttachWhy::Detached));
        assert_eq!(fake::read(mb_of(0) + 0x80, 4), u32::MAX.to_le_bytes());
        a.release(slot);
        assert_eq!(a.poll(slot), AttachState::None);
        assert_eq!(a.busy, 0);
    }

    #[test]
    fn an_old_tables_entry_takes_nothing_of_a_later_ask() {
        attach_world();
        let mut a = attacher();
        let slot = a.bind(&ask()).unwrap();
        let mut tables: Vec<Option<Box<BindTable>>> = Vec::new();
        a.frame(&mut |t| {
            tables.push(t);
            true
        });
        // cancelled before the child's update came, released, and the slot given to a new ask
        a.unbind(slot);
        a.frame(&mut |t| {
            tables.push(t);
            true
        });
        assert_eq!(a.poll(slot), AttachState::Ended(AttachWhy::Cancelled));
        a.release(slot);
        assert_eq!(a.bind(&ask()), Some(slot), "the same slot, a new generation");
        // a child's update still holding the first table
        child_update(tables[0].as_deref().unwrap(), actor(0));
        assert_eq!(a.poll(slot), AttachState::Asked, "the old entry's generation is not the slot's");
        a.frame(&mut |t| {
            tables.push(t);
            true
        });
        let t = tables.last().unwrap().as_deref().unwrap();
        assert_eq!(t.entries()[0].generation, 2);
        child_update(t, actor(0));
        assert_eq!(a.poll(slot), AttachState::Made);
    }

    #[test]
    fn a_bound_child_is_busy_and_a_wait_times_out() {
        attach_world();
        let mut a = attacher();
        let slot = a.bind(&ask()).unwrap();
        let mut tables: Vec<Option<Box<BindTable>>> = Vec::new();
        a.frame(&mut |t| {
            tables.push(t);
            true
        });
        // the game binds the child itself before its update takes the ask
        fake::write_u32(mb_of(0) + 0x80, 7);
        child_update(tables[0].as_deref().unwrap(), actor(0));
        assert_eq!(a.poll(slot), AttachState::Ended(AttachWhy::Busy));
        a.release(slot);
        fake::write_u32(mb_of(0) + 0x80, u32::MAX);
        let slot = a.bind(&ask()).unwrap();
        for _ in 0..=ASK_FRAMES {
            a.frame(&mut |_| true);
        }
        assert_eq!(a.poll(slot), AttachState::Ended(AttachWhy::Timeout));
    }

    #[test]
    fn a_bad_ask_is_refused() {
        attach_world();
        let mut a = attacher();
        assert_eq!(a.bind(&AttachAsk { bone: "a b".into(), ..ask() }), None);
        assert_eq!(a.bind(&AttachAsk { parent: actor(0), ..ask() }), None, "its own parent");
        assert_eq!(a.bind(&AttachAsk { offset: [f32::NAN; 12], ..ask() }), None);
        assert_eq!(a.bind(&AttachAsk { child: actor(1), parent: actor(0), ..ask() }), None, "no ModelBind");
        fake::set_build("test", "another build");
        assert_eq!(a.bind(&ask()), None);
        assert_eq!(why_not(actor(0)).as_deref(), Some("this build has no model bind to make"));
    }
}
