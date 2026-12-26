//! The mods' writes to actors: queued on the main thread, made by the site `actors.write` on the actor's own thread.
//!
//! A write is never made from the main thread: the actor's own update runs on the game's job threads through the
//! acquire phase, so a store from there would race it. The main thread queues the frame's writes ([`super::writes`],
//! after every mod's update) and publishes them as one table, `actors.writes` (a `[[table]]` of game/sites/sites.toml); the
//! inline site `actors.write`, at the entry of GameActor's per-frame method (the instruction `actors.update` records
//! at), looks the actor up in it and makes the write there ([`site_writes`]), on the thread about to update it, before
//! anything of that frame's update (the frame's hits are applied on top later in the same method). With no table
//! published the site costs one relaxed load.
//!
//! - life: the life component's life parameter, with a compare-and-swap (the game's own writes of it are
//!   compare-and-swaps), held to the maximum read then;
//! - position, rotation and velocity: the character controller's own methods, called on the actor's thread; an actor
//!   without a controller has its main rigid body's transform or velocity set instead;
//! - shown: the model controller's byte and its change bit, as OneShotSetModelVisible sets them;
//! - a hit: a one-shot internal hit registered with the life component, which the life apply later in the update
//!   makes (with the game's own death processing).
//!
//! A write its actor's update has not taken within [`WRITE_FRAMES`] frames (the actor frozen, or gone) is dropped.
//! Each is taken at most once, by one thread: a ticket per pending write, compare-and-swapped. A ticket is
//! `(epoch << 2) | state`: a site takes a waiting ticket of its own table's epoch, so a site still holding an older
//! table (whose epoch the ticket no longer has) never takes a write the main thread handed on or dropped, and two sites
//! never take one.

use std::sync::atomic::{AtomicU32, Ordering};

use guest::{GuestCtx, GuestPtr};

use super::{
    ActorList, Features, Handle, finite_within, floats, has_actor_vtable, is_rotation, layout, life_now, mem, ptr,
    ptr_at, put_floats,
};
use crate::call;
use crate::locations::Location;

/// Writes pending at once, every mod's together.
pub const WRITES_MAX: usize = 256;
/// Frames a write waits for its actor's update before it is dropped.
pub const WRITE_FRAMES: i32 = 3;
/// The data rule's table.
pub(crate) const TABLE: &str = "actors.writes";

/// Which fields a write sets (`GameActorWrite.what`'s bits, as the C numbered them).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct WriteKinds(u32);

impl WriteKinds {
    /// None.
    pub const NONE: Self = Self(0);
    /// The life.
    pub const LIFE: Self = Self(1 << 0);
    /// The position.
    pub const POS: Self = Self(1 << 1);
    /// The rotation.
    pub const ROT: Self = Self(1 << 2);
    /// The velocity.
    pub const VEL: Self = Self(1 << 3);
    /// Shown.
    pub const SHOWN: Self = Self(1 << 4);
    /// A hit: a separate, one-shot request, never merged with a setter or another hit.
    pub const DAMAGE: Self = Self(1 << 5);
    /// Every kind.
    pub const ALL: Self = Self(0x3f);

    /// The bits.
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Whether every kind of `other` is here.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Whether any kind of `other` is here.
    #[must_use]
    pub const fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    /// Whether none is.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl core::ops::BitOr for WriteKinds {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl core::ops::BitOrAssign for WriteKinds {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

/// The actor a write is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteTarget {
    /// The actor of that handle in the list (a script's).
    Listed(Handle),
    /// The actor at this address: host code that holds it (Hero's, from `crate::player`), checked a GameActor when
    /// queued and again at its site. Never a script's.
    Address(u64),
}

/// A scripted hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    /// Quarter hearts, 1 to [`layout::DAMAGE_MAX`].
    pub amount: i32,
    /// The live actor declared as the hit's source.
    pub source: Handle,
}

/// One write to an actor: each field set or not.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActorWrite {
    /// The actor.
    pub target: WriteTarget,
    /// Its life, quarter hearts, 1 to its maximum.
    pub life: Option<i32>,
    /// A hit: alone in its write (with any other field the write is refused), and for a listed actor only.
    pub damage: Option<Hit>,
    /// Its position, metres, finite.
    pub pos: Option<[f32; 3]>,
    /// Its rotation, by rows.
    pub rot: Option<[f32; 9]>,
    /// Its velocity, metres a second, finite.
    pub vel: Option<[f32; 3]>,
    /// Shown.
    pub shown: Option<bool>,
}

impl ActorWrite {
    /// A write of nothing yet, to `target`.
    #[must_use]
    pub const fn new(target: WriteTarget) -> Self {
        Self { target, life: None, damage: None, pos: None, rot: None, vel: None, shown: None }
    }

    /// The fields it sets.
    #[must_use]
    pub fn kinds(&self) -> WriteKinds {
        let mut k = WriteKinds::NONE;
        let mut set = |on: bool, what| {
            if on {
                k |= what;
            }
        };
        set(self.life.is_some(), WriteKinds::LIFE);
        set(self.pos.is_some(), WriteKinds::POS);
        set(self.rot.is_some(), WriteKinds::ROT);
        set(self.vel.is_some(), WriteKinds::VEL);
        set(self.shown.is_some(), WriteKinds::SHOWN);
        set(self.damage.is_some(), WriteKinds::DAMAGE);
        k
    }
}

/// One pending write, as the site reads it: exactly the C's `WriteEntry`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WriteEntry {
    /// The actor.
    pub actor: u64,
    /// Its components when it was queued.
    pub components: u64,
    /// Its life component when it was queued.
    pub life: u64,
    /// A hit's declared source ...
    pub damage_source: u64,
    /// ... and its components.
    pub damage_source_components: u64,
    /// [`WriteKinds`]' bits.
    pub what: u32,
    /// Its ticket (an index of [`Tickets`]).
    pub ticket: u32,
    /// The life.
    pub value: i32,
    /// A hit.
    pub damage: i32,
    /// The position.
    pub pos: [f32; 3],
    /// The rotation.
    pub rot: [f32; 9],
    /// The velocity.
    pub vel: [f32; 3],
    /// Shown (0 or 1).
    pub shown: i32,
}

impl WriteEntry {
    /// An empty entry.
    pub const ZERO: Self = Self {
        actor: 0,
        components: 0,
        life: 0,
        damage_source: 0,
        damage_source_components: 0,
        what: 0,
        ticket: 0,
        value: 0,
        damage: 0,
        pos: [0.0; 3],
        rot: [0.0; 9],
        vel: [0.0; 3],
        shown: 0,
    };
}

const _: () = {
    use core::mem::{offset_of, size_of};
    assert!(size_of::<WriteEntry>() == 120);
    assert!(offset_of!(WriteEntry, damage_source) == 24);
    assert!(offset_of!(WriteEntry, what) == 40);
    assert!(offset_of!(WriteEntry, ticket) == 44);
    assert!(offset_of!(WriteEntry, value) == 48);
    assert!(offset_of!(WriteEntry, damage) == 52);
    assert!(offset_of!(WriteEntry, pos) == 56);
    assert!(offset_of!(WriteEntry, rot) == 68);
    assert!(offset_of!(WriteEntry, vel) == 104);
    assert!(offset_of!(WriteEntry, shown) == 116);
};

/// Each pending write's ticket: `(epoch << 2) | state`. Shared by the main thread and the sites.
#[derive(Debug)]
pub struct Tickets([AtomicU32; WRITES_MAX]);

impl Tickets {
    /// Every ticket 0.
    #[must_use]
    pub const fn new() -> Self {
        Self([const { AtomicU32::new(0) }; WRITES_MAX])
    }

    fn at(&self, i: usize) -> &AtomicU32 {
        &self.0[i]
    }
}

impl Default for Tickets {
    fn default() -> Self {
        Self::new()
    }
}

/// A ticket's states.
const T_WAITING: u32 = 0;
const T_TAKEN: u32 = 1;
const T_MADE: u32 = 2;
const T_DROPPED: u32 = 3;
const EPOCH_MASK: u32 = 0x3fff_ffff;

/// The table the site reads: its header and entries exactly the C's `WriteTable { u32 n, epoch; WriteEntry e[]; }`
/// (sorted by actor, for the site's binary search), with room for every pending write, then the tickets (which only
/// the Rust side reads: the lifted C hands the table back to [`site_writes`] whole).
#[repr(C)]
#[derive(Debug)]
pub struct WriteTable {
    /// Entries in use.
    pub n: u32,
    /// The epoch its tickets were armed for.
    pub epoch: u32,
    /// The entries (the first `n`).
    pub e: [WriteEntry; WRITES_MAX],
    tickets: &'static Tickets,
}

const _: () = {
    use core::mem::offset_of;
    assert!(offset_of!(WriteTable, n) == 0);
    assert!(offset_of!(WriteTable, epoch) == 4);
    assert!(offset_of!(WriteTable, e) == 8);
};

impl WriteTable {
    /// The entries in use.
    #[must_use]
    pub fn entries(&self) -> &[WriteEntry] {
        &self.e[..(self.n as usize).min(WRITES_MAX)]
    }
}

#[derive(Debug, Clone, Copy)]
struct Pending {
    e: WriteEntry,
    used: bool,
    /// The tables it was in without being taken (-1: new, not armed yet).
    age: i32,
}

const FREE: Pending = Pending { e: WriteEntry::ZERO, used: false, age: 0 };

/// Writes made and dropped since the start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WriteCounts {
    /// Made by their actors' updates.
    pub made: u32,
    /// Dropped: not taken in time, or not made (the actor another, or a field the game's way refused).
    pub dropped: u32,
}

/// The main thread's queue of writes (slot `i` holds ticket `i`).
pub(crate) struct WriteQueue {
    tickets: &'static Tickets,
    pending: [Pending; WRITES_MAX],
    npending: usize,
    published: bool,
    epoch: u32,
    counts: WriteCounts,
    told_drop: bool,
}

impl WriteQueue {
    pub(crate) const fn new(tickets: &'static Tickets) -> Self {
        Self {
            tickets,
            pending: [FREE; WRITES_MAX],
            npending: 0,
            published: false,
            epoch: 0,
            counts: WriteCounts { made: 0, dropped: 0 },
            told_drop: false,
        }
    }

    pub(crate) fn counts(&self) -> WriteCounts {
        self.counts
    }

    /// Counts a write its site finished (made or dropped there), by its ticket's state.
    fn count_done(&mut self, state: u32) {
        if state == T_DROPPED {
            self.counts.dropped += 1;
        } else {
            self.counts.made += 1;
        }
    }

    fn free(&mut self, i: usize) {
        self.pending[i].used = false;
        self.npending -= 1;
    }

    /// The slots the next call can give new writes: free, or done and about to be reaped. A slot waiting for its
    /// actor, or held by a game thread in its update, is not.
    pub(crate) fn room(&self) -> usize {
        (0..WRITES_MAX)
            .filter(|&i| {
                let p = &self.pending[i];
                if !p.used {
                    return true;
                }
                if p.age < 0 {
                    return false; // (new last time, not armed yet: it waits)
                }
                let s = self.tickets.at(i).load(Ordering::Acquire) & 3;
                s == T_MADE || s == T_DROPPED
            })
            .count()
    }

    /// Reaps what the last table's sites did: made, dropped by its site, being made, or still waiting (kept for a few
    /// frames, then dropped with a compare-and-swap, so that a site that loads it late cannot take it after).
    fn reap(&mut self) {
        for i in 0..WRITES_MAX {
            let p = &mut self.pending[i];
            if !p.used || p.age < 0 {
                continue; // (not armed yet: its table could not be made last time)
            }
            let ticket = self.tickets.at(i);
            let s = ticket.load(Ordering::Acquire);
            if s & 3 == T_TAKEN {
                continue; // (the worker still owns this ticket: never recycled under its game call)
            }
            if s >> 2 == self.epoch && s & 3 == T_WAITING {
                p.age += 1;
                if p.age < WRITE_FRAMES {
                    continue;
                }
                match ticket.compare_exchange(s, (self.epoch << 2) | T_DROPPED, Ordering::AcqRel, Ordering::Acquire) {
                    Ok(_) => {
                        if !self.told_drop {
                            self.told_drop = true;
                            host_sys::log::info(&format!(
                                "actors: a write was not taken by its actor within {WRITE_FRAMES} frames (frozen out \
                                 of range, or gone): dropped"
                            ));
                        }
                        self.counts.dropped += 1;
                    }
                    Err(now) if now & 3 == T_TAKEN => continue,
                    Err(now) => self.count_done(now & 3),
                }
            } else {
                self.count_done(s & 3);
            }
            self.free(i);
        }
    }

    /// The frame's writes queued and the pending ones published again: see [`super::writes`]. `publish` puts a table
    /// up (`None`: takes it back) and says whether it did.
    pub(crate) fn writes(
        &mut self,
        list: &ActorList,
        features: Features,
        w: &[ActorWrite],
        publish: &mut dyn FnMut(Option<Box<WriteTable>>) -> bool,
    ) -> usize {
        if w.is_empty() && self.npending == 0 {
            return 0;
        }
        self.reap();
        let queued = w.iter().filter(|w| self.queue(list, features, w)).count();
        if self.npending == 0 {
            self.unpublish(publish);
            return queued;
        }
        let was = self.epoch;
        self.epoch = (self.epoch + 1) & EPOCH_MASK;
        if self.epoch == 0 {
            self.epoch = 1;
        }
        let mut t =
            Box::new(WriteTable { n: 0, epoch: self.epoch, e: [WriteEntry::ZERO; WRITES_MAX], tickets: self.tickets });
        let mut n = 0;
        for i in 0..WRITES_MAX {
            if !self.pending[i].used {
                continue;
            }
            let ticket = self.tickets.at(i);
            if self.pending[i].age >= 0 && ticket.load(Ordering::Acquire) & 3 == T_TAKEN {
                continue;
            }
            if self.pending[i].age < 0 {
                // (new: no site holds a table with this ticket in this epoch)
                self.pending[i].age = 0;
                ticket.store((self.epoch << 2) | T_WAITING, Ordering::Release);
            } else if let Err(now) = ticket.compare_exchange(
                (was << 2) | T_WAITING,
                (self.epoch << 2) | T_WAITING,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                // (handed on, unless a site took it since the look above)
                if now & 3 == T_TAKEN {
                    continue;
                }
                self.count_done(now & 3);
                self.free(i);
                continue;
            }
            t.e[n] = self.pending[i].e;
            n += 1;
        }
        t.e[..n].sort_by_key(|e| e.actor);
        t.n = u32::try_from(n).expect("at most WRITES_MAX");
        if n == 0 {
            // (every one taken since the look above)
            self.unpublish(publish);
            return queued;
        }
        if publish(Some(t)) {
            self.published = true;
        }
        queued
    }

    fn unpublish(&mut self, publish: &mut dyn FnMut(Option<Box<WriteTable>>) -> bool) {
        if self.published {
            publish(None);
        }
        self.published = false;
    }

    /// One write resolved to its actor now (by its handle in the list, or the address host code holds: a GameActor
    /// there now) and merged into a pending write of the same actor (the later field wins): whether it was queued.
    fn queue(&mut self, list: &ActorList, features: Features, w: &ActorWrite) -> bool {
        let what = w.kinds();
        if what.is_empty() {
            return false;
        }
        let address = match w.target {
            WriteTarget::Listed(h) => list.find(h).map(|a| a.address),
            WriteTarget::Address(a) => (a != 0 && a & 7 == 0 && has_actor_vtable(a)).then_some(a),
        };
        let Some(address) = address else { return false };
        let Some(components) = ptr(address, layout::COMPONENTS) else { return false };
        let mut source = None;
        if let Some(hit) = w.damage {
            // (a hit alone, in range, of a listed actor that can take one, from a live listed source)
            let WriteTarget::Listed(h) = w.target else { return false };
            if what != WriteKinds::DAMAGE || !(1..=layout::DAMAGE_MAX).contains(&hit.amount) {
                return false;
            }
            let Some(src) = list.find(hit.source) else { return false };
            let Some(src_components) = ptr(src.address, layout::COMPONENTS) else { return false };
            if !list.can_write(h, WriteKinds::DAMAGE, features) {
                return false;
            }
            source = Some((src.address, src_components));
        }
        let life = ptr(components, layout::LIFE_COMPONENT).unwrap_or(0);
        let mergeable = |i: usize, p: &Pending| {
            p.used
                && !(WriteKinds(p.e.what) | what).intersects(WriteKinds::DAMAGE)
                && (p.age < 0 || self.tickets.at(i).load(Ordering::Acquire) & 3 == T_WAITING)
                && p.e.actor == address
                && p.e.components == components
        };
        let slot = match (0..WRITES_MAX).find(|&i| mergeable(i, &self.pending[i])) {
            Some(i) => i,
            None => {
                // (WRITES_MAX pending: the API limits a frame's writes below it)
                let Some(i) = self.pending.iter().position(|p| !p.used) else { return false };
                self.pending[i] = Pending {
                    e: WriteEntry {
                        actor: address,
                        components,
                        life,
                        ticket: u32::try_from(i).expect("at most WRITES_MAX"),
                        ..WriteEntry::ZERO
                    },
                    used: true,
                    age: -1,
                };
                self.npending += 1;
                i
            }
        };
        let e = &mut self.pending[slot].e;
        e.what |= what.bits();
        if let Some(v) = w.life {
            e.value = v;
        }
        if let (Some(hit), Some((src, src_components))) = (w.damage, source) {
            e.damage = hit.amount;
            e.damage_source = src;
            e.damage_source_components = src_components;
        }
        if let Some(v) = w.pos {
            e.pos = v;
        }
        if let Some(v) = w.rot {
            e.rot = v;
        }
        if let Some(v) = w.vel {
            e.vel = v;
        }
        if let Some(v) = w.shown {
            e.shown = i32::from(v);
        }
        true
    }
}

impl ActorList {
    /// Whether the listed actor can take that write now (`game_actor_can_write`): it is in the list and a GameActor;
    /// for life (and a hit) it has a life component with a life above 0 and a maximum (a defeated actor is the
    /// game's), and it is not Hero (his life is `player.set`'s, the game's own flag); for position and rotation a
    /// character controller, or a main rigid body and a rotation and position read this poll (the body's transform is
    /// set whole); for velocity a controller or a main rigid body; for shown a model controller.
    #[must_use]
    pub fn can_write(&self, handle: Handle, what: WriteKinds, features: Features) -> bool {
        let Some(a) = self.find(handle) else { return false };
        if what.is_empty() || !WriteKinds::ALL.contains(what) || !has_actor_vtable(a.address) {
            return false;
        }
        let lives = matches!((a.life, a.max_life), (Some(l), Some(m)) if l >= 1 && m >= 1) && a.type_name != "Player";
        if what.contains(WriteKinds::DAMAGE) && !(features.contains(Features::DAMAGE) && lives) {
            return false;
        }
        if what.contains(WriteKinds::LIFE) && !(features.contains(Features::WRITE_LIFE) && lives) {
            return false;
        }
        let controller = super::controller(a.address);
        let body = super::body(a.address);
        // (a rigid body's transform is set whole: its rotation and position as this poll read them complete it)
        let whole = a.pos.is_some() && a.rot.is_some() && super::has(Location::actors_bodySetTransform);
        if what.contains(WriteKinds::POS)
            && !(features.contains(Features::WRITE_POS) && (controller.is_some() || (body.is_some() && whole)))
        {
            return false;
        }
        let turner =
            super::controller_with(a.address, layout::CCT_CHANGE_ROTATION_SLOT, Location::actors_cctChangeRotation);
        if what.contains(WriteKinds::ROT)
            && !(features.contains(Features::WRITE_ROT)
                && (turner.is_some() || (controller.is_none() && body.is_some() && whole)))
        {
            return false;
        }
        let mover = super::controller_with(a.address, layout::CCT_SET_VELOCITY_SLOT, Location::actors_cctSetVelocity);
        let body_vel = controller.is_none() && body.is_some() && super::has(Location::actors_bodySetVelocity);
        let vel_ok = features.contains(Features::WRITE_VEL) && (mover.is_some() || body_vel);
        if what.contains(WriteKinds::VEL) && !vel_ok {
            return false;
        }
        if what.contains(WriteKinds::SHOWN)
            && !(features.contains(Features::WRITE_SHOWN) && super::model(a.address).is_some())
        {
            return false;
        }
        true
    }
}

// ---- the site: the actor entering its frame, while a table is published ----

/// The site `actors.write`'s work (`hos_actor_writes`, the inline C's call): the writes of the table for `actor`, each
/// taken by its ticket and made the game's own way on this thread. (`longshot-game` exports `hos_actor_writes` around
/// this, with the table the lifted code hands it.)
pub fn site_writes(g: &mut GuestCtx<'_>, table: &WriteTable, actor: u64) {
    let entries = table.entries();
    let lo = entries.partition_point(|e| e.actor < actor);
    for e in entries[lo..].iter().take_while(|e| e.actor == actor) {
        let Some(ticket) = table.tickets.0.get(e.ticket as usize) else { continue };
        let want = (table.epoch << 2) | T_WAITING;
        if ticket.compare_exchange(want, (table.epoch << 2) | T_TAKEN, Ordering::AcqRel, Ordering::Relaxed).is_err() {
            continue;
        }
        let ok = make(g, e, actor);
        ticket.store((table.epoch << 2) | if ok { T_MADE } else { T_DROPPED }, Ordering::Release);
    }
}

/// The site `actors.write` as a fake game reaches it (the feature `fake`): the writes of the table for `actor`, each
/// taken by its ticket and handed to `made`, the fake game's own way of making it (`false`: dropped).
#[cfg(feature = "fake")]
pub fn fake_site_writes(table: &WriteTable, actor: u64, made: &mut dyn FnMut(&WriteEntry) -> bool) {
    let entries = table.entries();
    let lo = entries.partition_point(|e| e.actor < actor);
    for e in entries[lo..].iter().take_while(|e| e.actor == actor) {
        let Some(ticket) = table.tickets.0.get(e.ticket as usize) else { continue };
        let want = (table.epoch << 2) | T_WAITING;
        if ticket.compare_exchange(want, (table.epoch << 2) | T_TAKEN, Ordering::AcqRel, Ordering::Relaxed).is_err() {
            continue;
        }
        let ok = has_actor_vtable(actor) && ptr(actor, layout::COMPONENTS) == Some(e.components) && made(e);
        ticket.store((table.epoch << 2) | if ok { T_MADE } else { T_DROPPED }, Ordering::Release);
    }
}

/// One write made: when it is still the actor it was queued for (its class, and its components where they were:
/// another actor in a deleted one's memory has others), each field the game's own way; made when every field asked
/// for was.
fn make(g: &mut GuestCtx<'_>, e: &WriteEntry, actor: u64) -> bool {
    let what = WriteKinds(e.what);
    let mut ok = has_actor_vtable(actor) && ptr(actor, layout::COMPONENTS) == Some(e.components);
    if ok && what.contains(WriteKinds::LIFE) {
        ok = write_life(e);
    }
    if ok && what.contains(WriteKinds::POS) {
        ok = write_pos(g, e);
    }
    if ok && what.contains(WriteKinds::ROT) {
        ok = write_rot(g, e);
    }
    if ok && what.contains(WriteKinds::VEL) {
        ok = write_vel(g, e);
    }
    if ok && what.contains(WriteKinds::SHOWN) {
        ok = write_shown(e);
    }
    if ok && what.contains(WriteKinds::DAMAGE) {
        ok = write_damage(g, e);
    }
    ok
}

/// The life, held to the maximum now, with a compare-and-swap as the game's own writes of it.
fn write_life(e: &WriteEntry) -> bool {
    let Some(lc) = ptr(e.components, layout::LIFE_COMPONENT).filter(|&lc| lc == e.life) else { return false };
    let (Some(at), Some(maxp)) = (ptr(lc, layout::LIFE_CURRENT), ptr(lc, layout::LIFE_MAX)) else { return false };
    let Some(max) = layout::LIFE_PARAM_VALUE.read(maxp).filter(|&m| m >= 1) else { return false };
    let Some(addr) = layout::LIFE_PARAM_VALUE.addr(at) else { return false };
    let cell = GuestPtr::<u32>::new(addr);
    // (1 to the actor's most: 0 would be a defeat, the game's to make; the API refused it only when it knew the most)
    let v = e.value.clamp(1, max).cast_unsigned();
    let Ok(mut old) = cell.load_atomic() else { return false };
    while old != v {
        match cell.compare_exchange(old, v) {
            Ok(Ok(_)) => break,
            Ok(Err(now)) => old = now,
            Err(_) => return false,
        }
    }
    host_sys::mem::mark(addr, 4);
    true
}

/// Floats below the caller's stack (at most 16, the rest of 64 bytes zeroed), as game_call's callers put what a
/// function reads through a pointer: its address.
fn below_stack(g: &GuestCtx<'_>, v: &[f32]) -> Option<u64> {
    if v.len() > layout::BELOW_STACK_SIZE / 4 {
        return None;
    }
    let arg = g.sp().checked_sub(layout::BELOW_STACK)? & !0xf;
    let mut buf = [0u8; layout::BELOW_STACK_SIZE];
    put_floats(&mut buf, v);
    mem::write_bytes(arg, 0, &buf).then_some(arg)
}

/// A rigid body's transform, set whole through its setter (it takes the body's lock): rot and pos, a 3x4 by rows.
fn write_body(g: &mut GuestCtx<'_>, body: u64, rot: &[f32; 9], pos: &[f32; 3]) -> bool {
    let m = [rot[0], rot[1], rot[2], pos[0], rot[3], rot[4], rot[5], pos[1], rot[6], rot[7], rot[8], pos[2]];
    let Some(arg) = below_stack(g, &m) else { return false };
    call::actors::body_set_transform(g, body, arg).is_ok()
}

/// The actor's rotation and position now (its frame's copy, at the entry of its update), for a body's whole transform.
fn frame_transform(actor: u64) -> Option<([f32; 9], [f32; 3])> {
    let rot = floats(actor, layout::ROT).filter(is_rotation)?;
    let pos = floats(actor, layout::POS).filter(|p| finite_within(p, 1e6))?;
    Some((rot, pos))
}

/// The controller moved by its own method, called on this thread (the Debug tab's flight calls it so); without one,
/// the main rigid body's transform with the actor's rotation now.
fn write_pos(g: &mut GuestCtx<'_>, e: &WriteEntry) -> bool {
    if let Some(c) = super::controller(e.actor) {
        let Some(arg) = below_stack(g, &[e.pos[0], e.pos[1], e.pos[2], 0.0]) else { return false };
        return call::actors::cct_change_position(g, c, arg).is_ok();
    }
    let Some(body) = super::body(e.actor) else { return false };
    let Some((rot, _)) = frame_transform(e.actor) else { return false };
    write_body(g, body, &rot, &e.pos)
}

/// The controller's rotation method (OneShotCctChangeRotation's); without a controller, the body's transform.
fn write_rot(g: &mut GuestCtx<'_>, e: &WriteEntry) -> bool {
    let turner = super::controller_with(e.actor, layout::CCT_CHANGE_ROTATION_SLOT, Location::actors_cctChangeRotation);
    if let Some(t) = turner {
        let Some(arg) = below_stack(g, &e.rot) else { return false };
        return call::actors::cct_change_rotation(g, t, arg).is_ok();
    }
    if super::controller(e.actor).is_some() {
        return false; // (a controller of another class: not set)
    }
    let Some(body) = super::body(e.actor) else { return false };
    let Some((_, now)) = frame_transform(e.actor) else { return false };
    // (moved in the same write: where it went)
    let pos = if WriteKinds(e.what).contains(WriteKinds::POS) { e.pos } else { now };
    write_body(g, body, &e.rot, &pos)
}

/// The controller's velocity method (ExecutePhysicsCctSetLinearVelocityMps's), or the main rigid body's setter
/// (OneShotPhysicsRigidBodySetVelocityMps's) for an actor without a controller.
fn write_vel(g: &mut GuestCtx<'_>, e: &WriteEntry) -> bool {
    let v = [e.vel[0], e.vel[1], e.vel[2], 0.0];
    let mover = super::controller_with(e.actor, layout::CCT_SET_VELOCITY_SLOT, Location::actors_cctSetVelocity);
    if let Some(m) = mover {
        let Some(arg) = below_stack(g, &v) else { return false };
        return call::actors::cct_set_velocity(g, m, arg).is_ok();
    }
    if super::controller(e.actor).is_some() {
        return false;
    }
    let Some(body) = super::body(e.actor) else { return false };
    let Some(arg) = below_stack(g, &v) else { return false };
    call::actors::body_set_velocity(g, body, arg).is_ok()
}

/// Shown, as OneShotSetModelVisible sets it: the model controller's byte, and its change bit when it changed.
fn write_shown(e: &WriteEntry) -> bool {
    let Some(model) = super::model(e.actor) else { return false };
    let (Some(b), Some(d)) = (layout::MODEL_SHOWN.addr(model), layout::MODEL_DIRTY.addr(model)) else { return false };
    let (byte, dirty) = (GuestPtr::<u8>::new(b), GuestPtr::<u32>::new(d));
    // (both readable, the change word aligned, before anything is written)
    let (Ok(now), Ok(_)) = (byte.load_atomic(), dirty.load_atomic()) else { return false };
    let v = u8::from(e.shown != 0);
    if now == v {
        return true;
    }
    byte.store_atomic(v).is_ok() && dirty.fetch_or(layout::MODEL_DIRTY_SHOWN).is_ok()
}

/// A complete internal hit record, passed synchronously to the game's registrar: type 9 is the internal hit the life
/// component itself uses; attribute 1, credited to a player (flag 1, which also means the registrar needs no collision
/// context in x1). No guest pointer to this stack record escapes the call. The life apply later in this actor's update
/// makes the subtraction and the game's death processing.
fn write_damage(g: &mut GuestCtx<'_>, e: &WriteEntry) -> bool {
    if !(1..=layout::DAMAGE_MAX).contains(&e.damage) {
        return false;
    }
    let Some(arg) = g.sp().checked_sub(layout::BELOW_STACK).map(|a| a & !0xf) else { return false };
    let Some(lc) = ptr(e.components, layout::LIFE_COMPONENT).filter(|&lc| lc == e.life) else { return false };
    let life_vtable = Location::rules_lifeVtable.addr();
    let ok = e.damage_source != 0
        && has_actor_vtable(e.damage_source)
        && ptr(e.damage_source, layout::COMPONENTS) == Some(e.damage_source_components)
        && life_now(e.actor).is_some_and(|l| l >= 1)
        && life_vtable != 0
        && ptr_at(lc, layout::LIFE_VTABLE.offset()) == Some(life_vtable)
        && ptr(lc, layout::INTERNAL_DAMAGE_OWNER) == Some(e.actor)
        && mem::at(lc, layout::INTERNAL_DAMAGE, layout::INTERNAL_DAMAGE_SIZE).is_some();
    if !ok {
        return false;
    }
    let mut record = [0u8; layout::HIT_RECORD_SIZE];
    let mut put = |at: usize, v: u32| record[at..at + 4].copy_from_slice(&v.to_le_bytes());
    put(layout::HIT_RECORD_DAMAGE, e.damage.cast_unsigned());
    put(layout::HIT_RECORD_TYPE, layout::HIT_TYPE_INTERNAL);
    put(layout::HIT_RECORD_ATTRIBUTE, 1);
    put(layout::HIT_RECORD_FROM_PLAYER, 1);
    if !mem::write_bytes(arg, 0, &record) {
        return false;
    }
    call::actors::register_damage(g, lc + layout::INTERNAL_DAMAGE, arg).is_ok()
}

#[cfg(test)]
mod tests {
    use super::super::testing::*;
    use super::super::{SeenSets, features};
    use super::*;
    use host_sys::fake;

    /// A list holding the actors 0.. given, polled once.
    fn listed(actors: &[u64]) -> ActorList {
        let seen = Box::new(SeenSets::new());
        for &k in actors {
            seen.record(actor(k));
        }
        let mut list = ActorList::new();
        list.poll(&seen, features(), 1);
        list
    }

    /// The tables a queue published, `None` for a take back.
    #[derive(Default)]
    struct Published(Vec<Option<Box<WriteTable>>>);

    impl Published {
        fn last(&self) -> &WriteTable {
            self.0.last().and_then(|t| t.as_deref()).expect("a table up")
        }
    }

    fn queue() -> WriteQueue {
        WriteQueue::new(Box::leak(Box::new(Tickets::new())))
    }

    fn life_write(id: u32, life: i32) -> ActorWrite {
        ActorWrite { life: Some(life), ..ActorWrite::new(WriteTarget::Listed(Handle { id, generation: 1 })) }
    }

    fn site(table: &WriteTable, actor: u64) {
        let mut raw = guest::Ctx::zeroed();
        raw.x[31] = MISC + 0xf_0000;
        site_writes(&mut GuestCtx::new(&mut raw), table, actor);
    }

    #[test]
    fn a_life_write_is_made_at_its_actors_update_held_to_the_maximum() {
        world();
        put_actor(0, 1);
        put_life(0, "Enemy_Keese", 2, 8);
        let list = listed(&[0]);
        assert!(list.can_write(Handle { id: 1, generation: 1 }, WriteKinds::LIFE, features()));
        let mut q = queue();
        let mut published = Published::default();
        assert_eq!(
            q.writes(&list, features(), &[life_write(1, 99)], &mut |t| {
                published.0.push(t);
                true
            }),
            1
        );
        let t = published.last();
        assert_eq!((t.n, t.epoch), (1, 1));
        assert_eq!(t.entries()[0].actor, actor(0));
        site(t, actor(1));
        assert_eq!(life_now(actor(0)), Some(2), "another actor's update takes nothing");
        site(t, actor(0));
        assert_eq!(life_now(actor(0)), Some(8), "held to the maximum");
        site(t, actor(0));
        // the next frame reaps it: made, nothing pending, the table taken back
        assert_eq!(
            q.writes(&list, features(), &[], &mut |t| {
                published.0.push(t);
                true
            }),
            0
        );
        assert_eq!(q.counts(), WriteCounts { made: 1, dropped: 0 });
        assert!(published.0.last().unwrap().is_none(), "taken back");
        assert_eq!(q.writes(&list, features(), &[], &mut |_| panic!("nothing to do")), 0);
    }

    #[test]
    fn hero_is_never_written_and_a_defeated_actor_is_the_games() {
        world();
        put_actor(0, 1);
        put_life(0, "Player", 12, 12);
        put_actor(1, 2);
        put_life(1, "Enemy_Keese", 0, 4);
        let list = listed(&[0, 1]);
        assert!(!list.can_write(Handle { id: 1, generation: 1 }, WriteKinds::LIFE, features()));
        assert!(!list.can_write(Handle { id: 2, generation: 1 }, WriteKinds::LIFE, features()));
        assert!(!list.can_write(Handle { id: 2, generation: 1 }, WriteKinds::NONE, features()));
    }

    #[test]
    fn a_write_not_taken_in_three_frames_is_dropped() {
        world();
        put_actor(0, 1);
        put_life(0, "Enemy_Keese", 2, 8);
        let list = listed(&[0]);
        let mut q = queue();
        let mut published = Published::default();
        q.writes(&list, features(), &[life_write(1, 4)], &mut |t| {
            published.0.push(t);
            true
        });
        let first_epoch = published.last().epoch;
        q.writes(&list, features(), &[], &mut |t| {
            published.0.push(t);
            true
        });
        assert_eq!(published.last().epoch, first_epoch + 1, "handed on in a new table");
        // a site still holding the first table takes nothing: its epoch is the ticket's no longer
        site(published.0[0].as_deref().unwrap(), actor(0));
        assert_eq!(life_now(actor(0)), Some(2));
        q.writes(&list, features(), &[], &mut |t| {
            published.0.push(t);
            true
        });
        q.writes(&list, features(), &[], &mut |t| {
            published.0.push(t);
            true
        });
        assert_eq!(q.counts(), WriteCounts { made: 0, dropped: 1 });
        assert!(published.0.last().unwrap().is_none());
        assert_eq!(q.room(), WRITES_MAX);
    }

    #[test]
    fn writes_of_one_actor_merge_but_a_hit_stays_alone() {
        world();
        put_actor(0, 1);
        put_life(0, "Enemy_Keese", 2, 8);
        put_actor(1, 2);
        let list = listed(&[0, 1]);
        let mut q = queue();
        let mut published = Published::default();
        let h = Handle { id: 1, generation: 1 };
        let pos = ActorWrite { pos: Some([1.0, 2.0, 3.0]), ..ActorWrite::new(WriteTarget::Listed(h)) };
        let shown = ActorWrite { shown: Some(false), ..ActorWrite::new(WriteTarget::Listed(h)) };
        let three = [pos, life_write(1, 5), shown];
        assert_eq!(
            q.writes(&list, features(), &three, &mut |t| {
                published.0.push(t);
                true
            }),
            3
        );
        let t = published.last();
        assert_eq!(t.n, 1, "one entry");
        let e = t.entries()[0];
        assert_eq!(WriteKinds(e.what), WriteKinds::POS | WriteKinds::LIFE | WriteKinds::SHOWN);
        assert_eq!((e.value, e.pos, e.shown), (5, [1.0, 2.0, 3.0], 0));
        // a hit with another field, or by address, or from a source not listed, is refused
        let hit = Hit { amount: 2, source: Handle { id: 2, generation: 1 } };
        let with_life = ActorWrite { damage: Some(hit), life: Some(1), ..ActorWrite::new(WriteTarget::Listed(h)) };
        let by_address = ActorWrite { damage: Some(hit), ..ActorWrite::new(WriteTarget::Address(actor(0))) };
        let no_source = ActorWrite {
            damage: Some(Hit { amount: 2, source: Handle { id: 9, generation: 1 } }),
            ..ActorWrite::new(WriteTarget::Listed(h))
        };
        assert_eq!(q.writes(&list, features(), &[with_life, by_address, no_source], &mut |_| true), 0);
    }

    #[test]
    fn a_ticket_a_site_holds_is_never_recycled() {
        world();
        put_actor(0, 1);
        put_life(0, "Enemy_Keese", 2, 8);
        let list = listed(&[0]);
        let tickets: &'static Tickets = Box::leak(Box::new(Tickets::new()));
        let mut q = WriteQueue::new(tickets);
        let mut published = Published::default();
        q.writes(&list, features(), &[life_write(1, 4)], &mut |t| {
            published.0.push(t);
            true
        });
        let e = published.last().entries()[0];
        let epoch = published.last().epoch;
        // a site takes it and is still in its game call
        tickets.at(e.ticket as usize).store((epoch << 2) | T_TAKEN, Ordering::Release);
        assert_eq!(q.room(), WRITES_MAX - 1);
        for _ in 0..5 {
            q.writes(&list, features(), &[], &mut |t| {
                published.0.push(t);
                true
            });
        }
        assert_eq!(q.counts(), WriteCounts::default(), "neither made nor dropped while taken");
        assert_eq!(q.room(), WRITES_MAX - 1);
        // its write is not merged into either: a new one gets its own slot
        q.writes(&list, features(), &[life_write(1, 6)], &mut |t| {
            published.0.push(t);
            true
        });
        assert_eq!(published.last().n, 1, "the taken one is left out of the table, the new one in");
        assert_ne!(published.last().entries()[0].ticket, e.ticket);
        tickets.at(e.ticket as usize).store((epoch << 2) | T_MADE, Ordering::Release);
        q.writes(&list, features(), &[], &mut |t| {
            published.0.push(t);
            true
        });
        assert_eq!(q.counts().made, 1);
    }

    #[test]
    fn a_position_write_calls_the_controllers_method_with_the_vector_below_the_stack() {
        world();
        put_actor(0, 1);
        let (phys, a, b, cct, vt) = (MISC + 0x100, MISC + 0x200, MISC + 0x300, MISC + 0x400, MISC + 0x500);
        fake::write_u64(components(0) + layout::PHYSICS.offset(), phys);
        fake::write_u64(phys + 0x20, a);
        fake::write_u64(a + 0x10, b);
        fake::write_u64(b + 0x08, cct);
        fake::write_u64(cct, vt);
        let method = 0x8e20_0000;
        crate::locations::fake::set(Location::actors_cctChangePosition, method);
        fake::write_u64(vt + layout::CCT_CHANGE_POSITION_SLOT, method);
        let got = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let g2 = got.clone();
        fake::add_function(method, move |args| {
            g2.borrow_mut().push((args[0], fake::read(args[1], 16)));
            host_sys::call::CallResult::default()
        });
        let list = listed(&[0]);
        assert!(list.can_write(Handle { id: 1, generation: 1 }, WriteKinds::POS, features()));
        let mut q = queue();
        let mut published = Published::default();
        let w = ActorWrite {
            pos: Some([1.0, 2.0, 3.0]),
            ..ActorWrite::new(WriteTarget::Listed(Handle { id: 1, generation: 1 }))
        };
        q.writes(&list, features(), &[w], &mut |t| {
            published.0.push(t);
            true
        });
        site(published.last(), actor(0));
        let mut want = [0u8; 16];
        put_floats(&mut want, &[1.0, 2.0, 3.0, 0.0]);
        assert_eq!(*got.borrow(), [(cct, want.to_vec())]);
    }
}
