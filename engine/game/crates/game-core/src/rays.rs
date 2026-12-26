//! The mods' rays: a ray against the game's own collision, asked on the main thread at the acquire phase and cast on
//! the physics step's own thread, after its step. The mods' `world.ray` uses it. docs/dev/reference/world.md has what
//! was read of the game, and what a run must still show.
//!
//! Why not on the main thread: the game's query (its executor, `rays.execute`) takes the physics world's reader/writer
//! lock shared, and the physics step holds it exclusively for its whole step while it waits on job batches, which may
//! run on the main thread. A cast from the main thread could wait on a step that waits on the main thread. So the
//! cast is made by the step itself: the sites `physics.stepped` (the end of the step play runs, as it releases the
//! world's lock) and `physics.steppedOther` (after the manager's other, whole step) are where the step ends, with the
//! world stepped and the lock still the stepping thread's own (the lock's read side lets its own writer in, so the
//! executor's shared take does not wait). The world is the one the step just left, and nothing else writes it then.
//!
//! The hand-over is a fixed array of slots, no lock: the main thread writes a slot's ask and makes it asked (a release
//! store); the step takes each asked slot (a compare-and-swap to casting), casts, writes the answer and makes it done;
//! the main thread reads a done slot's answer (an acquire load) and frees it. An asker that gives up ([`cancel`]: its
//! ray waited too long) frees an asked slot at once, or marks a casting one dropped for the step to free. With no ray
//! asked the sites are off: a step costs its flag's load, and while they are on, a step with nothing asked reads one
//! word.
//!
//! The query is built as the game's own ground check (f_80e865e0) builds it on its stack ([`crate::layout::rays`]),
//! its filter set from the game's preset of every layer and then given the entity layers of the kinds asked ([`Kind`]:
//! the ground, objects, characters, Hero, water, each layer checked in a run), and an actor's collision group to pass
//! through. A hit's kind is found by casting again with one kind's layers at a time until the same body is hit.
//!
//! Every hit along a ray is the game's own every-hit ray query's (f_83010ac0's, built on the stack as the game's
//! f_83010540 builds it): the same query in its every-hit mode, Havok's all-hits collector, each hit made a record in
//! the query's own hit list; each hit's kind its body's own layer, an actor's several bodies one hit.
//! docs/dev/reference/world.md has what was read and run.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};

use game_sites::chain::{self, Handler};
use game_sites::{MainThread, SiteCx, SiteId};
use guest::GuestCtx;

use crate::call;
use crate::layout::rays as layout;
use crate::locations::Location;
use crate::mem;

/// Rays waiting or being cast at once, every asker's together.
pub const RAYS: usize = 256;

/// The hits of one ray that asks for every hit along it, at most.
pub const ALL_MAX: usize = 16;

/// The two step sites the rays are cast at.
const SITES: [&str; 2] = ["physics.stepped", "physics.steppedOther"];

/// What a ray hits, by kind (the API's `RayKind`, in its order): each a set of the filter's entity layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    /// The ground, floors, walls, buildings, trees, fixed furniture.
    #[default]
    Ground = 0,
    /// Doors, chests, pots, rocks.
    Object = 1,
    /// Enemies and people.
    Character = 2,
    /// Hero.
    Player = 3,
    /// Water's surface.
    Water = 4,
}

impl Kind {
    /// Every kind, in the API's order.
    pub const ALL: [Kind; 5] = [Kind::Ground, Kind::Object, Kind::Character, Kind::Player, Kind::Water];

    /// Its bit in a set of kinds.
    #[must_use]
    pub const fn bit(self) -> u8 {
        1 << self as u8
    }

    /// Its entity layers.
    #[must_use]
    pub const fn layers(self) -> u64 {
        match self {
            Kind::Ground => layout::LAYERS_GROUND,
            Kind::Object => layout::LAYERS_OBJECT,
            Kind::Character => layout::LAYERS_CHARACTER,
            Kind::Player => layout::LAYERS_PLAYER,
            Kind::Water => layout::LAYERS_WATER,
        }
    }
}

/// The scenery (the ground's kind alone): what a camera's ray stops at.
pub const KINDS_SCENERY: u8 = Kind::Ground.bit();
/// What a mod's ray hits unless it says otherwise: all but Hero (a ray from Hero stops not on him at 0).
pub const KINDS_DEFAULT: u8 = Kind::Ground.bit() | Kind::Object.bit() | Kind::Character.bit() | Kind::Water.bit();

/// The entity layers of a set of kinds.
#[must_use]
pub fn layers_of(kinds: u8) -> u64 {
    Kind::ALL.iter().filter(|k| kinds & k.bit() != 0).fold(0, |m, k| m | k.layers())
}

/// A collision group a ray passes through (an actor's bodies share one: `ignore`), as the game's helper reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Group {
    /// The group.
    pub group: u32,
    /// Its flag (the info's `+9 & 0xf0` set).
    pub flag: bool,
}

/// A shape swept from one place to another (a cast) or put at one (an overlap), in place of a ray: metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    /// A sphere.
    Sphere {
        /// Its radius.
        radius: f32,
    },
    /// An upright capsule (along the world's up, as Hero's body).
    Capsule {
        /// Its radius.
        radius: f32,
        /// Its centre to a cap's centre.
        half_height: f32,
    },
    /// A box along the world's axes.
    Box {
        /// Its half extents.
        half: [f32; 3],
    },
}

/// A ray asked: metres, the game's own axes.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Ask {
    /// Its start.
    pub from: [f32; 3],
    /// Its end.
    pub to: [f32; 3],
    /// What it hits: [`Kind`] bits.
    pub kinds: u8,
    /// A group it passes through.
    pub group: Option<Group>,
    /// Every hit along it (at most [`ALL_MAX`], nearest first, each body once), not the nearest alone.
    pub all: bool,
    /// A shape swept from `from` to `to` in place of a ray.
    pub shape: Option<Shape>,
    /// The shape put at `from` (what it touches there), not swept: every hit.
    pub overlap: bool,
}

impl Ask {
    /// A ray against the scenery alone, its nearest hit (a camera's).
    #[must_use]
    pub const fn scenery(from: [f32; 3], to: [f32; 3]) -> Self {
        Self { from, to, kinds: KINDS_SCENERY, group: None, all: false, shape: None, overlap: false }
    }
}

/// One hit of a ray.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Hit {
    /// Where.
    pub position: [f32; 3],
    /// The surface's direction there.
    pub normal: [f32; 3],
    /// Metres from the ray's start.
    pub distance: f32,
    /// What it hit.
    pub kind: Kind,
    /// The hit body's handle (0: none read), for the actor it belongs to ([`actor_handles`]).
    pub body: u64,
    /// The ray started inside it.
    pub inside: bool,
    /// A shape's centre when it touched (a ray's: `position`).
    pub center: [f32; 3],
}

/// A ray's answer: its nearest hit's fields, and an `all` ray's further hits.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Answer {
    /// It hit something before its end (`Some(true)`), or not; `None` when it was not cast (the build's query refused
    /// it: read as no world to ask).
    pub hit: Option<bool>,
    /// Where it hit (the ray's end when it hit nothing).
    pub position: [f32; 3],
    /// The surface's direction there (a hit only).
    pub normal: [f32; 3],
    /// Metres from the start to `position`.
    pub distance: f32,
    /// What it hit (a hit only).
    pub kind: Kind,
    /// The hit body's handle (a hit only; 0 none read).
    pub body: u64,
    /// The ray started inside what it hit.
    pub inside: bool,
    /// A shape's centre when it touched (a ray's: `position`; a miss: the sweep's end).
    pub center: [f32; 3],
    /// An `all` ray's hits after the nearest, nearest first.
    pub more: Vec<Hit>,
}

impl Answer {
    /// The answer of a cast's hits, nearest first: none, a miss.
    fn of(hits: Vec<Hit>) -> Self {
        let mut hits = hits.into_iter();
        let Some(h) = hits.next() else { return Self { hit: Some(false), ..Self::default() } };
        Self {
            hit: Some(true),
            position: h.position,
            normal: h.normal,
            distance: h.distance,
            kind: h.kind,
            body: h.body,
            inside: h.inside,
            center: h.center,
            more: hits.collect(),
        }
    }

    /// Every hit, nearest first (a miss or no cast: none).
    #[must_use]
    pub fn hits(&self) -> Vec<Hit> {
        if self.hit != Some(true) {
            return Vec::new();
        }
        let first = Hit {
            position: self.position,
            normal: self.normal,
            distance: self.distance,
            kind: self.kind,
            body: self.body,
            inside: self.inside,
            center: self.center,
        };
        core::iter::once(first).chain(self.more.iter().copied()).collect()
    }
}

/// This build has the query, its filter and the two step sites (the bit of [`features`]).
pub const ON: u32 = 1 << 0;
/// It has the every-hit query too: its constructor, and its hit list's vtable and clear.
pub const ALL: u32 = 1 << 1;
/// It has the shape query too: its constructor, its run, and each shape's class, builder and destructor.
pub const SHAPES: u32 = 1 << 2;

/// What this build provides (`game_rays_features`): [`ON`], [`ALL`] and [`SHAPES`], or less.
#[must_use]
pub fn features() -> u32 {
    let has = Location::rays_execute.func().is_some()
        && Location::rays_filterInit.func().is_some()
        && Location::rays_queryVtable.addr() != 0
        && Location::rays_filterVtableSlot.addr() != 0
        && SITES.iter().all(|s| SiteId::by_name(s).is_some());
    if !has {
        return 0;
    }
    let all = Location::rays_allInit.func().is_some()
        && Location::rays_hitsVtable.addr() != 0
        && Location::rays_hitsClear.func().is_some();
    let shapes = shapes_available();
    ON | if all { ALL } else { 0 } | if shapes { SHAPES } else { 0 }
}

// ---- the actors' bodies (the main thread's, for an ask's group and a hit's actor) ----

/// A rigid body's handle, as a hit reports a body (f_8121dd00's): 0 when none.
#[must_use]
pub fn body_handle(body: u64) -> u64 {
    let Some(h) = mem::read_ptr(body, layout::BODY_HANDLE) else { return 0 };
    mem::read::<u64>(h, 8).unwrap_or(0)
}

/// An actor's bodies: its main rigid body, its character controller's own, and the body the controller drives (Hero's,
/// found in a run by its handle).
fn actor_bodies(actor: u64) -> Vec<u64> {
    let mut out: Vec<u64> = crate::actors::body(actor).into_iter().collect();
    if let Some(c) = crate::actors::controller(actor) {
        out.extend(mem::read_ptr(c, layout::CONTROLLER_BODY));
        if let Some(driver) = mem::read_ptr(c, layout::CONTROLLER_DRIVER) {
            out.extend(mem::read_ptr(driver, layout::DRIVER_BODY));
        }
    }
    out
}

/// The handles of an actor's bodies (at its address), for the actor a hit belongs to: none read, none.
#[must_use]
pub fn actor_handles(actor: u64) -> Vec<u64> {
    actor_bodies(actor).into_iter().map(body_handle).filter(|h| *h != 0).collect()
}

/// The collision group an actor's bodies share, as the game's own helper reads it from a body (f_803f2dd0): a ray
/// asked with it passes through them (`ignore`). `None` when none could be read.
#[must_use]
pub fn actor_group(actor: u64) -> Option<Group> {
    actor_bodies(actor).into_iter().find_map(|b| {
        let info = mem::read_ptr(b, layout::BODY_GROUP_INFO)?;
        let group = mem::read::<u32>(info, layout::INFO_GROUP)?;
        let flag = mem::read::<u8>(info, layout::INFO_FLAG)?;
        Some(Group { group, flag: flag & 0xf0 != 0 })
    })
}

// ---- the cast (the stepping thread's) ----

/// Writes a number into the query: `None` when it may not be written.
fn put<T: mem::Scalar>(q: u64, off: u64, v: T) -> Option<()> {
    mem::write(q, off, v).then_some(())
}

fn put3(q: u64, off: u64, v: [f32; 3]) -> Option<()> {
    for (i, x) in v.iter().enumerate() {
        put(q, off + 4 * i as u64, *x)?;
    }
    Some(())
}

fn get3(q: u64, off: u64) -> Option<[f32; 3]> {
    Some([mem::read(q, off)?, mem::read(q, off + 4)?, mem::read(q, off + 8)?])
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2) + (b[2] - a[2]).powi(2)).sqrt()
}

/// A hit as the query gives it.
struct Raw {
    pos: [f32; 3],
    normal: [f32; 3],
    body: u64,
}

/// The game's nearest hit from `a` to `b`, on these layers: `Some(None)` when it hit nothing, `None` when the build's
/// query refused it (no filter's vtable, no stack to build it on, a call refused).
fn raw(g: &mut GuestCtx<'_>, a: [f32; 3], b: [f32; 3], layers: u64, group: Option<Group>) -> Option<Option<Raw>> {
    if layers == 0 {
        return Some(None);
    }
    let filter_vtable = mem::read_ptr(Location::rays_filterVtableSlot.addr(), 0)?;
    // (below the thread's own stack, as an event's parameters are put: the calls run under it)
    let q = g.sp().checked_sub(layout::QUERY_SIZE + layout::STACK_GAP)? & !0xf;
    mem::at(q, 0, layout::QUERY_SIZE)?;
    mem::write_bytes(q, 0, &[0u8; layout::QUERY_SIZE as usize]).then_some(())?;
    put(q, layout::Q_VTABLE, Location::rays_queryVtable.addr() + layout::VTABLE_PLUS)?;
    put3(q, layout::Q_FROM, a)?;
    put3(q, layout::Q_TO, b)?;
    put(q, layout::Q_FRACTION, -1.0f32)?;
    put(q, layout::Q_FILTER_PTR, q + layout::Q_FILTER)?;
    put(q, layout::Q_ONE_90, 1u32)?;
    put(q, layout::Q_ONE_114, 1u32)?;
    put(q, layout::Q_ONE_158, 1u64)?;
    put(q, layout::Q_BODY, u64::MAX)?;
    put(q, layout::Q_FILTER, filter_vtable + layout::VTABLE_PLUS)?;
    for at in [layout::Q_FILTER_MASK, layout::Q_FILTER_MASK2] {
        put(q, at, layout::MASK_INIT[0])?;
        put(q, at + 8, layout::MASK_INIT[1])?;
    }
    aim(g, q, layers, group)?;
    let hit = call::rays::execute(g, q, q).ok()?;
    if hit & 1 == 0 || mem::read::<u8>(q, layout::Q_HIT)? & 1 == 0 {
        return Some(None);
    }
    let (pos, normal) = (get3(q, layout::Q_POSITION)?, get3(q, layout::Q_NORMAL)?);
    if !pos.iter().chain(&normal).all(|v| v.is_finite()) {
        return Some(None);
    }
    let body = mem::read::<u64>(q, layout::Q_BODY)?;
    Some(Some(Raw { pos, normal, body: if body == u64::MAX { 0 } else { body } }))
}

/// A made query's filter set (the game's preset of every layer, then the entity layers of the kinds asked, the ray's
/// own layer, a group passed through) and the query made ready to cast: `None` when it may not be written or a call
/// refused.
fn aim(g: &mut GuestCtx<'_>, q: u64, layers: u64, group: Option<Group>) -> Option<()> {
    call::rays::filter_init(g, q, q + layout::Q_FILTER, layout::PRESET_ALL).ok()?;
    // (the entity layers by kind, bits 14 and 15 cleared as the game's own rays; the game's sub-layers)
    put(q, layout::Q_FILTER_MASK, layers & !layout::MASK_CLEARED)?;
    put(q, layout::Q_FILTER_MASK + 8, layout::SUBLAYERS)?;
    let mut layer = (mem::read::<u32>(q, layout::Q_FILTER_LAYER)? & !layout::LAYER_BITS) | layout::RAY_LAYER;
    if let Some(gr) = group {
        // (the group it passes through, as f_80e86ac0 puts it in a ray's filter)
        if gr.flag {
            layer |= layout::LAYER_GROUP_FLAG;
        }
        put(q, layout::Q_FILTER_GROUP, gr.group)?;
        put(q, layout::Q_GROUP, gr.group)?;
        put(q, layout::Q_GROUP_FLAG, u8::from(gr.flag))?;
    }
    put(q, layout::Q_FILTER_LAYER, layer)?;
    let flags = mem::read::<u8>(q, layout::Q_FLAGS)?;
    put(q, layout::Q_FLAGS, flags | layout::Q_FLAGS_CAST)
}

/// The same body hit again: by its handle, or without one at the same place.
fn same(h: &Raw, g: &Raw) -> bool {
    if h.body != 0 && g.body != 0 { h.body == g.body } else { dist(h.pos, g.pos) < 0.01 }
}

/// Which of the asked kinds a hit is: the ray again with one kind's layers at a time, the commonest first, until the
/// same body is hit (the last kind left needs no cast). `None`: a cast refused.
fn classify(g: &mut GuestCtx<'_>, a: [f32; 3], b: [f32; 3], kinds: u8, group: Option<Group>, h: &Raw) -> Option<Kind> {
    const ORDER: [Kind; 5] = [Kind::Ground, Kind::Character, Kind::Object, Kind::Water, Kind::Player];
    let mut left = kinds;
    for k in ORDER {
        if left & k.bit() == 0 {
            continue;
        }
        if left & !k.bit() == 0 {
            return Some(k);
        }
        if raw(g, a, b, k.layers(), group)?.is_some_and(|x| same(h, &x)) {
            return Some(k);
        }
        left &= !k.bit();
    }
    Some(Kind::Ground)
}

// ---- every hit along a ray (the stepping thread's) ----

/// One hit in the game's hit list: a record as f_804e9830 makes it.
#[derive(Debug, Clone, Copy)]
struct Contact {
    pos: [f32; 3],
    normal: [f32; 3],
    fraction: f32,
    /// The hit rigid body (0: none the game names).
    body: u64,
    /// Its own layer word (the layer in bits 0 to 5), `None` when none was read.
    layer: Option<u32>,
    /// Its collision group: an actor's bodies share one.
    group: u32,
}

/// The kind of a body's own layer.
fn layer_kind(word: u32) -> Option<Kind> {
    Kind::ALL.into_iter().find(|k| k.layers() >> (word & 0x3f) & 1 != 0)
}

/// The same thing hit: the same body, or another body of the same actor (its collision group; not the ground's or
/// the water's, whose bodies may share one).
fn same_thing(a: &Contact, b: &Contact) -> bool {
    if a.body != 0 && a.body == b.body {
        return true;
    }
    let k = a.layer.and_then(layer_kind);
    a.group != 0
        && a.group == b.group
        && !matches!(k, Some(Kind::Ground | Kind::Water) | None)
        && k == b.layer.and_then(layer_kind)
}

/// A hit list's hits (a mesh gives one a triangle), each thing's nearest kept, at most `max`: walked as the game's own
/// reader (f_83010540) walks them, the entries it skips skipped.
fn contacts_of(list: u64, max: usize) -> Vec<Contact> {
    let mut cs: Vec<Contact> = Vec::new();
    let count = mem::read::<u32>(list, layout::HITS_COUNT).unwrap_or(0).min(layout::HITS_READ_MAX);
    let Some(entries) = mem::read_ptr(list, layout::HITS_ENTRIES) else { return cs };
    for i in 0..u64::from(count) {
        let Some(rec) = mem::read_ptr(entries + 16 * i, 0) else { continue };
        let (Some(ef), Some(rf)) = (mem::read::<u8>(entries + 16 * i, 8), mem::read::<u16>(rec, layout::CT_FLAGS))
        else {
            continue;
        };
        // (the game's own reader skips these)
        if rf & 4 != 0 || ef & 2 != 0 {
            continue;
        }
        let (Some(mut pos), Some(normal), Some(fraction), Some(depth)) = (
            get3(rec, layout::CT_POINT),
            get3(rec, layout::CT_NORMAL),
            mem::read::<f32>(rec, layout::CT_FRACTION),
            mem::read::<f32>(rec, layout::CT_DEPTH),
        ) else {
            continue;
        };
        if ef & 1 == 0 {
            // (the point on what was hit, f_80aeb9e0's other side)
            for j in 0..3 {
                pos[j] += normal[j] * depth;
            }
        }
        if !pos.iter().chain(&normal).all(|v| v.is_finite()) || !(0.0..=1.0).contains(&fraction) {
            continue;
        }
        let body = if ef & 1 != 0 {
            mem::read::<u64>(rec, layout::CT_BODY_SIDE).unwrap_or(0)
        } else if rf & 0x800 != 0 {
            0
        } else {
            mem::read::<u64>(rec, layout::CT_BODY).unwrap_or(0)
        };
        let info = if body != 0 { mem::read_ptr(body, layout::BODY_GROUP_INFO) } else { None };
        let layer = info.and_then(|i| mem::read::<u32>(i, layout::INFO_LAYER));
        let group = info.and_then(|i| mem::read::<u32>(i, layout::INFO_GROUP)).unwrap_or(0);
        let c = Contact { pos, normal, fraction, body, layer, group };
        if let Some(j) = cs.iter().position(|x| same_thing(&c, x)) {
            if c.fraction < cs[j].fraction {
                cs[j] = c;
            }
        } else if cs.len() < max {
            cs.push(c);
        } else if let Some((far, _)) = cs.iter().enumerate().max_by(|a, b| a.1.fraction.total_cmp(&b.1.fraction))
            && c.fraction < cs[far].fraction
        {
            cs[far] = c;
        }
    }
    cs
}

/// Every hit from `a` to `b` on these layers, past a group: the game's every-hit ray query made below the stack (its
/// constructor, which makes its hit list), its filter and its ray set as a plain query's, cast by the same executor,
/// its hits read and its list cleared, as f_83010540 does. Each thing's nearest, at most [`ALL_MAX`]. `None`: a call
/// refused, or the query made is not the build's every-hit one.
fn raw_all(g: &mut GuestCtx<'_>, a: [f32; 3], b: [f32; 3], layers: u64, group: Option<Group>) -> Option<Vec<Contact>> {
    if layers == 0 {
        return Some(Vec::new());
    }
    let q = g.sp().checked_sub(layout::ALL_SIZE + layout::STACK_GAP)? & !0x3f;
    mem::at(q, 0, layout::ALL_SIZE)?;
    mem::write_bytes(q, 0, &vec![0u8; layout::ALL_SIZE as usize]).then_some(())?;
    call::rays::all_init(g, q, q, layout::RAY_LAYER).ok()?;
    let list = mem::read_ptr(q, layout::Q_HITS)?;
    if mem::read::<u64>(list, 0)? != Location::rays_hitsVtable.addr() {
        return None;
    }
    let hits = (|| {
        if mem::read::<u32>(q, layout::Q_MODE)? != layout::Q_MODE_ALL || mem::read::<u32>(list, layout::HITS_MODE)? == 2
        {
            return None;
        }
        put3(q, layout::Q_FROM, a)?;
        put3(q, layout::Q_TO, b)?;
        put(q, layout::Q_BODY, u64::MAX)?;
        aim(g, q, layers, group)?;
        call::rays::execute(g, q, q).ok()?;
        Some(contacts_of(list, ALL_MAX))
    })();
    // (the list's records let go, as the game's reader lets them go)
    let _ = call::rays::hits_clear(g, q, list);
    hits
}

/// One ray (or a shape: [`shape_cast`]) cast through the game's query, on the stepping thread (`g` its registers): its
/// nearest hit (its kind told
/// by [`classify`]), or every hit along it ([`raw_all`]: nearest first, each thing once, its kind its body's own
/// layer). `None` when the build's query refused it.
fn cast(g: &mut GuestCtx<'_>, ask: &Ask) -> Option<Answer> {
    if let Some(shape) = ask.shape {
        return shape_cast(g, ask, shape);
    }
    let len = dist(ask.from, ask.to);
    if ask.all {
        let mut cs = raw_all(g, ask.from, ask.to, layers_of(ask.kinds), ask.group)?;
        cs.sort_by(|a, b| a.fraction.total_cmp(&b.fraction));
        let hits = cs
            .iter()
            .map(|c| {
                let distance = len * c.fraction;
                Hit {
                    position: c.pos,
                    normal: c.normal,
                    distance,
                    kind: c.layer.and_then(layer_kind).unwrap_or(Kind::Ground),
                    body: if c.body != 0 { body_handle(c.body) } else { 0 },
                    inside: distance < 1e-3,
                    center: c.pos,
                }
            })
            .collect();
        return Some(Answer::of(hits));
    }
    let Some(h) = raw(g, ask.from, ask.to, layers_of(ask.kinds), ask.group)? else {
        return Some(Answer::of(Vec::new()));
    };
    let distance = dist(ask.from, h.pos);
    if distance >= len {
        return Some(Answer::of(Vec::new()));
    }
    let kind = classify(g, ask.from, ask.to, ask.kinds, ask.group, &h)?;
    let hit =
        Hit { position: h.pos, normal: h.normal, distance, kind, body: h.body, inside: distance < 1e-3, center: h.pos };
    Some(Answer::of(vec![hit]))
}

// ---- the shapes (the stepping thread's) ----

/// A shape's query class: the slot of its class, its builder and its destructor.
struct ShapeClass {
    slot: Location,
    build: Location,
    free: Location,
}

const SHAPE_CLASSES: [ShapeClass; 3] = [
    ShapeClass {
        slot: Location::shapes_sphereClassSlot,
        build: Location::shapes_sphereBuild,
        free: Location::shapes_sphereFree,
    },
    ShapeClass {
        slot: Location::shapes_capsuleClassSlot,
        build: Location::shapes_capsuleBuild,
        free: Location::shapes_capsuleFree,
    },
    ShapeClass {
        slot: Location::shapes_boxClassSlot,
        build: Location::shapes_boxBuild,
        free: Location::shapes_boxFree,
    },
];

impl ShapeClass {
    /// The class only belongs to this build if its destructor matches the named one.
    fn validated(&self) -> Option<u64> {
        let free = self.free.func()?;
        let cls = mem::read_ptr(self.slot.addr(), 0)?;
        let vtable = cls.checked_add(layout::VTABLE_PLUS)?;
        (mem::read::<u64>(vtable, layout::SQ_CLASS_FREE)? == free.0).then_some(cls)
    }
}

fn shapes_available() -> bool {
    Location::shapes_queryInit.func().is_some()
        && Location::shapes_execute.func().is_some()
        && SHAPE_CLASSES.iter().all(|c| c.build.func().is_some() && c.validated().is_some())
}

/// One query of the shape (the game's constructor, the shape's builder, its run, its destructor), on the stepping
/// thread below its stack: each touched thing's nearest contact, at most `max`. `None`: a call refused, or the build's
/// class not its own.
fn shape_query(g: &mut GuestCtx<'_>, ask: &Ask, shape: Shape, layers: u64, all: bool) -> Option<Vec<Contact>> {
    let max = if all { ALL_MAX } else { 1 };
    let (class, radius) = match shape {
        Shape::Sphere { radius } => (&SHAPE_CLASSES[0], Some(radius)),
        Shape::Capsule { radius, .. } => (&SHAPE_CLASSES[1], Some(radius)),
        Shape::Box { .. } => (&SHAPE_CLASSES[2], None),
    };
    let cls = class.validated()?;
    // (the builders' vectors at `base`, the query above them; the calls run below `base`)
    let base = g.sp().checked_sub(layout::STACK_GAP + layout::SQ_ARGS + layout::SQ_SIZE)? & !0x3f;
    let q = base + layout::SQ_ARGS;
    mem::at(base, 0, layout::SQ_ARGS + layout::SQ_SIZE)?;
    mem::write_bytes(base, 0, &vec![0u8; (layout::SQ_ARGS + layout::SQ_SIZE) as usize]).then_some(())?;
    let mode = if all { layout::SQ_MODE_ALL } else { layout::SQ_MODE_NEAREST };
    call::rays::shape_init(g, base, q, mode, u64::from(layout::RAY_LAYER)).ok()?;
    put(q, 0, cls + layout::VTABLE_PLUS)?;
    let mut args = vec![q + layout::SQ_HOLDER];
    match shape {
        Shape::Sphere { .. } => {}
        Shape::Capsule { half_height, .. } => {
            // (its caps' centres, straight down and up from its own)
            put3(base, 0, [0.0, -half_height, 0.0])?;
            put3(base, 0x10, [0.0, half_height, 0.0])?;
            args.extend([base, base + 0x10]);
        }
        Shape::Box { half } => {
            put3(base, 0, half)?;
            args.extend([base, base + 0x10]);
        }
    }
    // (the radius in s0, as the game passes it; the site's own s0 put back after)
    let kept = g.vreg(0);
    if let Some(r) = radius {
        g.set_vreg_f32(0, r);
    }
    let built = call::rays::shape_build(g, class.build, base, &args);
    g.set_vreg(0, kept);
    built.ok()?;
    let shape_at = mem::read_ptr(q + layout::SQ_HOLDER, 8)?;
    let ran = (|| {
        put(q, layout::SQ_SHAPE, shape_at)?;
        put3(q, layout::SQ_FROM, ask.from)?;
        put3(q, layout::SQ_TO, if ask.overlap { ask.from } else { ask.to })?;
        let mut own = layout::RAY_LAYER;
        if let Some(gr) = ask.group {
            if gr.flag {
                own |= layout::LAYER_GROUP_FLAG;
            }
            put(q, layout::SQ_GROUP, gr.group)?;
            // (as f_8387ad90 adds a group passed through)
            let passes = mem::read::<u32>(q, layout::SQ_PASS_COUNT)?;
            if passes < layout::SQ_PASS_MAX {
                put(q, layout::SQ_PASS + 8 * u64::from(passes), gr.group)?;
                put(q, layout::SQ_PASS + 8 * u64::from(passes) + 4, u8::from(gr.flag))?;
                put(q, layout::SQ_PASS_COUNT, passes + 1)?;
            }
        }
        put(q, layout::SQ_OWN_LAYER, own)?;
        put(q, layout::SQ_LAYERS, layers & !layout::MASK_CLEARED)?;
        let flags = mem::read::<u16>(q, layout::SQ_FLAGS)?;
        let closest = if ask.overlap { layout::SQ_FLAG_CLOSEST } else { 0 };
        put(q, layout::SQ_FLAGS, flags | layout::SQ_FLAGS_GAME | closest)?;
        put(q, layout::SQ_REACH, 0.0f32)?;
        call::rays::shape_execute(g, base, q).ok()
    })();
    let contacts =
        ran.map(|_| mem::read_ptr(q, layout::SQ_COLLECTOR).map_or_else(Vec::new, |list| contacts_of(list, max)));
    // (the class's destructor, the shape's too)
    let _ = call::rays::shape_free(g, class.free, base, q);
    contacts
}

/// A shape swept (or put at `from`), on the stepping thread: its nearest touch, or every one (an `all` ask's, an
/// overlap's), nearest first, each thing once. A hit's kind is its body's own layer, with no second query.
fn shape_cast(g: &mut GuestCtx<'_>, ask: &Ask, shape: Shape) -> Option<Answer> {
    let layers = layers_of(ask.kinds);
    if layers == 0 {
        return Some(Answer::of(Vec::new()));
    }
    let mut cs = shape_query(g, ask, shape, layers, ask.all || ask.overlap)?;
    cs.sort_by(|a, b| a.fraction.total_cmp(&b.fraction));
    let len = if ask.overlap { 0.0 } else { dist(ask.from, ask.to) };
    let hits = cs
        .iter()
        .map(|c| {
            let f = if ask.overlap { 0.0 } else { c.fraction };
            let distance = len * f;
            Hit {
                position: c.pos,
                normal: c.normal,
                distance,
                kind: c.layer.and_then(layer_kind).unwrap_or(Kind::Ground),
                body: if c.body != 0 { body_handle(c.body) } else { 0 },
                inside: ask.overlap || distance < 1e-3,
                center: core::array::from_fn(|i| ask.from[i] + (ask.to[i] - ask.from[i]) * f),
            }
        })
        .collect();
    Some(Answer::of(hits))
}

// ---- the slots ----

/// A slot's state.
const FREE: u32 = 0;
const ASKED: u32 = 1;
const CASTING: u32 = 2;
const DONE: u32 = 3;
const DROPPED: u32 = 4;

/// One slot: its state, the ask (the main thread's, before it is asked) and the answer (the step's, before it is
/// done). Which side may touch the ask and the answer is the state's: their locks are never contended.
struct Slot {
    state: AtomicU32,
    ask: Mutex<Ask>,
    /// The answer, `None` while not cast.
    answer: Mutex<Option<Answer>>,
}

impl Slot {
    const fn new() -> Self {
        Self {
            state: AtomicU32::new(FREE),
            ask: Mutex::new(Ask::scenery([0.0; 3], [0.0; 3])),
            answer: Mutex::new(None),
        }
    }

    fn put_ask(&self, a: &Ask) {
        *self.ask.lock().unwrap_or_else(PoisonError::into_inner) = *a;
    }

    fn get_ask(&self) -> Ask {
        *self.ask.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn put_answer(&self, a: Answer) {
        *self.answer.lock().unwrap_or_else(PoisonError::into_inner) = Some(a);
    }

    fn get_answer(&self) -> Answer {
        self.answer.lock().unwrap_or_else(PoisonError::into_inner).take().unwrap_or_default()
    }
}

/// Every slot, and how many are asked and not yet taken by a step.
struct Rays {
    slots: [Slot; RAYS],
    waiting: AtomicU32,
    /// (the main thread's: whether the step sites are on)
    sites_on: AtomicBool,
}

static RAYS_NOW: Rays = Rays::new();

impl Rays {
    const fn new() -> Self {
        Self { slots: [const { Slot::new() }; RAYS], waiting: AtomicU32::new(0), sites_on: AtomicBool::new(false) }
    }

    /// The main thread: a free slot asked, its number; `None` when every slot is taken.
    fn ask(&self, a: &Ask) -> Option<usize> {
        let (i, slot) = self.slots.iter().enumerate().find(|(_, s)| s.state.load(Ordering::Acquire) == FREE)?;
        slot.put_ask(a);
        self.waiting.fetch_add(1, Ordering::AcqRel);
        slot.state.store(ASKED, Ordering::Release);
        Some(i)
    }

    /// The stepping thread: every asked slot taken, cast and made done (or freed, when its asker gave it up).
    fn step(&self, g: &mut GuestCtx<'_>, mut cast: impl FnMut(&mut GuestCtx<'_>, &Ask) -> Option<Answer>) {
        if self.waiting.load(Ordering::Acquire) == 0 {
            return;
        }
        for slot in &self.slots {
            if slot.state.compare_exchange(ASKED, CASTING, Ordering::AcqRel, Ordering::Acquire).is_err() {
                continue;
            }
            self.waiting.fetch_sub(1, Ordering::AcqRel);
            let answer = cast(g, &slot.get_ask()).unwrap_or_default();
            slot.put_answer(answer);
            if slot.state.compare_exchange(CASTING, DONE, Ordering::Release, Ordering::Acquire).is_err() {
                // (dropped: its asker gave up)
                slot.state.store(FREE, Ordering::Release);
            }
        }
    }

    /// The main thread: a done slot's answer, and the slot freed; `None` while it waits or is being cast.
    fn take(&self, i: usize) -> Option<Answer> {
        let slot = self.slots.get(i)?;
        if slot.state.load(Ordering::Acquire) != DONE {
            return None;
        }
        let mut out = slot.get_answer();
        if out.hit == Some(false) {
            // (a miss: the ray's end, the whole length)
            let a = slot.get_ask();
            let d: [f32; 3] = core::array::from_fn(|k| a.to[k] - a.from[k]);
            out.position = a.to;
            out.normal = [0.0; 3];
            out.distance = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        }
        slot.state.store(FREE, Ordering::Release);
        Some(out)
    }

    /// The main thread: the slot given up, freed now or by the step that casts it.
    fn cancel(&self, i: usize) {
        let Some(slot) = self.slots.get(i) else { return };
        match slot.state.compare_exchange(ASKED, FREE, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => {
                self.waiting.fetch_sub(1, Ordering::AcqRel);
            }
            Err(CASTING) => {
                if let Err(DONE) = slot.state.compare_exchange(CASTING, DROPPED, Ordering::AcqRel, Ordering::Acquire) {
                    slot.state.store(FREE, Ordering::Release);
                }
            }
            Err(DONE) => slot.state.store(FREE, Ordering::Release),
            Err(_) => {}
        }
    }

    fn waiting(&self) -> u32 {
        self.waiting.load(Ordering::Acquire)
    }
}

/// Turns the step sites on or off.
fn sites(on: bool) {
    for name in SITES {
        let Some(site) = SiteId::by_name(name) else { continue };
        let handler = on.then_some(Handler::Fn(on_physics_stepped));
        if let Err(e) = chain::set_owner(site, handler) {
            host_sys::log::warn(&format!("mods: rays: {e}"));
        }
    }
}

/// A ray asked, on the main thread (`game_rays_ask`): its slot, or `None` when every slot is taken or the build has
/// no rays. The first ask turns the step sites on.
pub fn ask(_main: &MainThread, ask: &Ask) -> Option<usize> {
    if features() & ON == 0 {
        return None;
    }
    let slot = RAYS_NOW.ask(ask)?;
    if !RAYS_NOW.sites_on.swap(true, Ordering::Relaxed) {
        sites(true);
    }
    Some(slot)
}

/// The slot's answer, on the main thread (`game_rays_take`): when it was cast, the answer (the slot freed); `None`
/// while it waits or is being cast.
#[must_use]
pub fn take(_main: &MainThread, slot: usize) -> Option<Answer> {
    RAYS_NOW.take(slot)
}

/// The asker gives the slot up, on the main thread (`game_rays_cancel`): freed now, or by the step that casts it.
pub fn cancel(_main: &MainThread, slot: usize) {
    RAYS_NOW.cancel(slot);
}

/// Rays asked and not yet taken by a step (`game_rays_waiting`): any thread, one load.
#[must_use]
pub fn waiting() -> u32 {
    RAYS_NOW.waiting()
}

/// The step sites off, on the main thread, once nothing waits (`game_rays_idle`): the asker calls it when it has no
/// ray left.
pub fn idle(_main: &MainThread) {
    if !RAYS_NOW.sites_on.load(Ordering::Relaxed) || RAYS_NOW.waiting() != 0 {
        return;
    }
    RAYS_NOW.sites_on.store(false, Ordering::Relaxed);
    sites(false);
}

/// `physics.stepped` and `physics.steppedOther`, while rays are asked: every ray asked, cast on the stepping thread
/// (every register kept).
pub(crate) fn on_physics_stepped(cx: &mut SiteCx<'_, '_>) -> i32 {
    RAYS_NOW.step(cx.guest(), cast);
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locations::fake as locations;
    use host_sys::call::CallResult;
    use host_sys::fake;

    const ASK: Ask = Ask::scenery([0.0, 10.0, 0.0], [0.0, 6.0, 3.0]);

    fn ctx() -> guest::Ctx {
        guest::Ctx::zeroed()
    }

    #[test]
    fn a_ray_is_asked_cast_and_taken() {
        let r = Rays::new();
        let i = r.ask(&ASK).unwrap();
        assert_eq!(r.waiting(), 1);
        assert_eq!(r.take(i), None, "waits");
        let mut raw = ctx();
        let mut g = GuestCtx::new(&mut raw);
        r.step(&mut g, |_, a| {
            assert_eq!(*a, ASK);
            Some(Answer {
                hit: Some(true),
                position: [0.0, 8.0, 1.5],
                normal: [0.0, 1.0, 0.0],
                distance: 2.5,
                ..Answer::default()
            })
        });
        assert_eq!(r.waiting(), 0);
        let a = r.take(i).unwrap();
        assert_eq!((a.hit, a.position, a.distance), (Some(true), [0.0, 8.0, 1.5], 2.5));
        assert_eq!(r.take(i), None, "taken once");
        assert_eq!(r.ask(&ASK), Some(i), "the slot is free again");
    }

    #[test]
    fn a_miss_reads_as_the_whole_ray_and_a_refused_cast_as_no_world() {
        let r = Rays::new();
        let miss = r.ask(&ASK).unwrap();
        let refused = r.ask(&ASK).unwrap();
        let mut raw = ctx();
        let mut g = GuestCtx::new(&mut raw);
        let mut n = 0;
        r.step(&mut g, |_, _| {
            n += 1;
            (n == 1).then_some(Answer { hit: Some(false), normal: [9.0; 3], ..Answer::default() })
        });
        let a = r.take(miss).unwrap();
        assert_eq!((a.hit, a.position, a.normal, a.distance), (Some(false), ASK.to, [0.0; 3], 5.0));
        assert_eq!(r.take(refused).unwrap().hit, None);
    }

    #[test]
    fn a_cancelled_ray_is_freed_or_dropped_for_the_step() {
        let r = Rays::new();
        let i = r.ask(&ASK).unwrap();
        r.cancel(i);
        assert_eq!(r.waiting(), 0);
        assert_eq!(r.slots[i].state.load(Ordering::Relaxed), FREE);
        // (given up while the step casts it: the step frees it)
        let i = r.ask(&ASK).unwrap();
        let mut raw = ctx();
        let mut g = GuestCtx::new(&mut raw);
        r.step(&mut g, |_, _| {
            r.cancel(i);
            assert_eq!(r.slots[i].state.load(Ordering::Relaxed), DROPPED);
            Some(Answer::default())
        });
        assert_eq!(r.slots[i].state.load(Ordering::Relaxed), FREE);
        assert_eq!(r.take(i), None);
    }

    #[test]
    fn every_slot_taken_refuses_an_ask() {
        let r = Rays::new();
        for _ in 0..RAYS {
            assert!(r.ask(&ASK).is_some());
        }
        assert_eq!(r.ask(&ASK), None);
    }

    /// A made-up world straight down x 0, z 0: a Keese (a character) from y 8 down to 7.9, Hero from 7.5 down to the
    /// floor at 6 as two overlapping bodies (as the game's Hero is), the floor a one-sided surface at 6. The executor
    /// answers as the game's: a cast that starts inside a body meets it at once, else the nearest top below the start,
    /// on the entity layers it asks for, past a group it passes through.
    fn world_below(stack: u64) -> std::rc::Rc<std::cell::RefCell<Vec<u32>>> {
        const SLOT: u64 = 0x8100_0000;
        fake::reset();
        locations::reset();
        fake::map(stack, 0x2000);
        fake::map(SLOT, 0x100);
        fake::write_u64(SLOT, 0x8300_0000);
        locations::set(Location::rays_filterVtableSlot, SLOT);
        locations::set(Location::rays_queryVtable, 0x8200_0000);
        locations::set(Location::rays_filterInit, 0x8400_0000);
        locations::set(Location::rays_execute, 0x8400_0100);
        fake::add_function(0x8400_0000, |_| CallResult::default());
        let groups = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = std::rc::Rc::clone(&groups);
        fake::add_function(0x8400_0100, move |a| {
            let q = a[0];
            let f32_at = |o: u64| f32::from_le_bytes(fake::read(q + o, 4).try_into().unwrap());
            let u64_at = |o: u64| u64::from_le_bytes(fake::read(q + o, 8).try_into().unwrap());
            let u32_at = |o: u64| u32::from_le_bytes(fake::read(q + o, 4).try_into().unwrap());
            seen.borrow_mut().push(u32_at(0x134));
            let (y0, mask, group) = (f32_at(0x0c), u64_at(0x138), u32_at(0x134));
            // (each: its top, its bottom, its layer, its handle, its group; the floor has no inside)
            let bodies = [
                (8.0f32, 7.9f32, layout::LAYERS_CHARACTER, 5u64, 0u32),
                (7.5, 6.0, layout::LAYERS_PLAYER, 6, 7),
                (7.49, 6.0, layout::LAYERS_PLAYER, 16, 7),
                (6.0, 6.0, 1 << 6, 9, 0),
            ];
            let met = bodies
                .iter()
                .filter(|(_, _, l, _, g)| mask & l != 0 && (*g == 0 || group != *g))
                .filter_map(|(top, bottom, _, h, _)| match () {
                    () if y0 < *top && y0 > *bottom => Some((y0, *h)),
                    () if *top <= y0 => Some((*top, *h)),
                    () => None,
                })
                .max_by(|a, b| a.0.total_cmp(&b.0));
            let Some((y, h)) = met else { return CallResult::default() };
            fake::write(q + 0x20, &[1]);
            fake::write_u32(q + 0x28, y.to_bits());
            fake::write_u32(q + 0x34, 1.0f32.to_bits());
            fake::write_u64(q + 0x120, h);
            CallResult { x0: 1, ..CallResult::default() }
        });
        groups
    }

    #[test]
    fn a_hits_kind_its_body_and_an_actor_passed_through() {
        const STACK: u64 = 0x8000_0000;
        let groups = world_below(STACK);
        let mut raw = ctx();
        raw.x[31] = STACK + 0x1000;
        let mut g = GuestCtx::new(&mut raw);
        let down = |kinds, group| Ask {
            from: [0.0, 10.0, 0.0],
            to: [0.0, 0.0, 0.0],
            kinds,
            group,
            all: false,
            ..Ask::default()
        };
        // (the default kinds: the Keese first, told a character by a cast with the characters' layers alone)
        let a = cast(&mut g, &down(KINDS_DEFAULT, None)).unwrap();
        assert_eq!((a.hit, a.kind, a.body, a.position[1], a.inside), (Some(true), Kind::Character, 5, 8.0, false));
        assert!((a.distance - 2.0).abs() < 1e-6 && a.more.is_empty());
        // (the characters off: Hero is not asked for, so the floor below him)
        let a = cast(&mut g, &down(KINDS_DEFAULT & !Kind::Character.bit(), None)).unwrap();
        assert_eq!((a.kind, a.body, a.position[1]), (Kind::Ground, 9, 6.0));
        // (Hero asked for: him, told from the ground)
        let a = cast(&mut g, &down(Kind::Player.bit() | KINDS_SCENERY, None)).unwrap();
        assert_eq!((a.kind, a.body, a.position[1]), (Kind::Player, 6, 7.5));
        // (from inside Hero: him at once, inside)
        let from_chest = Ask { from: [0.0, 7.0, 0.0], ..down(Kind::Player.bit(), None) };
        let a = cast(&mut g, &from_chest).unwrap();
        assert_eq!((a.kind, a.inside, a.distance), (Kind::Player, true, 0.0));
        // (his group passed through: the floor)
        let a = cast(&mut g, &down(Kind::Player.bit() | KINDS_SCENERY, Some(Group { group: 7, flag: true }))).unwrap();
        assert_eq!((a.kind, a.body), (Kind::Ground, 9));
        assert!(groups.borrow().contains(&7), "the group is in the filter");
        // (a hit past the ray's end is a miss)
        let short = Ask { to: [0.0, 9.0, 0.0], ..down(KINDS_DEFAULT, None) };
        assert_eq!(cast(&mut g, &short).unwrap().hit, Some(false));
        // (nothing asked: a miss, with no cast)
        let n = groups.borrow().len();
        assert_eq!(cast(&mut g, &down(0, None)).unwrap().hit, Some(false));
        assert_eq!(groups.borrow().len(), n);
    }

    /// The game's every-hit query, faked as the build has it: its constructor makes a hit list (the build's vtable,
    /// mode 1, 16-byte entries) in the query's own buffer and sets the query's every-hit mode; the executor, in that
    /// mode, adds a record for every body on the layers asked and past the group passed through, in no order, as
    /// Havok's all-hits collector gives them (a Keese from y 8 to 7.9; Hero's two overlapping bodies from 7.5 and 7.49
    /// to 6, his group 7; the floor at 6 as two triangles, the second met farther; a pot at 3, below the ray's end);
    /// the clear is called with the list. Each body has its collision info (its layer, its group) and its handle.
    fn world_all(stack: u64, cleared: std::rc::Rc<std::cell::RefCell<Vec<u64>>>) {
        const SLOT: u64 = 0x8100_0000;
        const HEAP: u64 = 0x8800_0000;
        const VTABLE: u64 = 0x8500_0010;
        fake::reset();
        locations::reset();
        fake::map(stack, 0x4000);
        fake::map(SLOT, 0x100);
        fake::map(HEAP, 0x10000);
        fake::write_u64(SLOT, 0x8300_0000);
        locations::set(Location::rays_filterVtableSlot, SLOT);
        locations::set(Location::rays_queryVtable, 0x8200_0000);
        locations::set(Location::rays_filterInit, 0x8400_0000);
        locations::set(Location::rays_execute, 0x8400_0100);
        locations::set(Location::rays_allInit, 0x8400_0200);
        locations::set(Location::rays_hitsVtable, VTABLE);
        locations::set(Location::rays_hitsClear, 0x8400_0300);
        fake::add_function(0x8400_0000, |_| CallResult::default());
        // (each body: its top, its bottom, its layer, its handle, its group)
        let bodies: [(f32, f32, u32, u64, u32); 5] = [
            (8.0, 7.9, 4, 5, 3),
            (7.5, 6.0, 3, 6, 7),
            (7.49, 6.0, 3, 16, 7),
            (6.0, 6.0, 6, 9, 0),
            (3.0, 3.0, 0, 11, 0),
        ];
        for (i, (_, _, layer, handle, group)) in bodies.iter().enumerate() {
            let body = HEAP + 0x200 * i as u64;
            let info = HEAP + 0x8000 + 0x20 * i as u64;
            let h = HEAP + 0x9000 + 0x10 * i as u64;
            fake::write_u64(body + layout::BODY_GROUP_INFO, info);
            fake::write_u32(info + layout::INFO_LAYER, *layer);
            fake::write_u32(info + layout::INFO_GROUP, *group);
            fake::write_u64(body + layout::BODY_HANDLE, h);
            fake::write_u64(h + 8, *handle);
        }
        fake::add_function(0x8400_0200, |a| {
            let q = a[0];
            assert_eq!(a[1], 3, "the ray's own layer");
            let list = q + 0x190;
            fake::write_u64(list, VTABLE);
            fake::write_u32(list + 0xa0, 1);
            fake::write_u64(list + 0x28, list + 0x140);
            fake::write_u32(list + 0x20, 128);
            fake::write_u64(q + 0x68, list);
            fake::write_u32(q + 0x8c, 1);
            fake::write_u32(q + 0x3c, (-1.0f32).to_bits());
            CallResult::default()
        });
        fake::add_function(0x8400_0100, move |a| {
            let q = a[0];
            let f32_at = |o: u64| f32::from_le_bytes(fake::read(q + o, 4).try_into().unwrap());
            let u64_at = |o: u64| u64::from_le_bytes(fake::read(q + o, 8).try_into().unwrap());
            let u32_at = |o: u64| u32::from_le_bytes(fake::read(q + o, 4).try_into().unwrap());
            assert_eq!(u32_at(0x8c), 1, "the every-hit mode");
            let (y0, y1, mask, group) = (f32_at(0x0c), f32_at(0x18), u64_at(0x138), u32_at(0x134));
            let list = u64_at(0x68);
            let entries = u64::from_le_bytes(fake::read(list + 0x28, 8).try_into().unwrap());
            let mut n = 0u64;
            let mut add = |y: f32, body: u64| {
                let rec = HEAP + 0x4000 + 0xa0 * n;
                fake::write_u32(rec + 4, y.to_bits());
                fake::write_u32(rec + 0x1c, 1.0f32.to_bits());
                fake::write_u32(rec + 0x50, ((y0 - y) / (y0 - y1)).to_bits());
                fake::write_u32(rec + 0x54, (y0 - y).to_bits());
                fake::write(rec + 0x5c, &0x20u16.to_le_bytes());
                fake::write_u64(rec + 0x68, body);
                fake::write_u64(entries + 16 * n, rec);
                fake::write(entries + 16 * n + 8, &[1]);
                n += 1;
            };
            // (in no order: the far triangle of the floor first, Hero's bodies the other way round)
            for (k, i) in [3usize, 2, 0, 1, 4, 3].into_iter().enumerate() {
                let (top, bottom, layer, _, g) = bodies[i];
                if mask >> layer & 1 == 0 || (g != 0 && g == group) {
                    continue;
                }
                let y = if y0 < top && y0 > bottom { y0 } else { top };
                if y > y0 || y < y1 {
                    continue;
                }
                let far = if k == 0 { 0.5 } else { 0.0 };
                add(y - far, HEAP + 0x200 * i as u64);
            }
            fake::write_u32(list + 8, n as u32);
            fake::write(q + 0x20, &[u8::from(n > 0)]);
            CallResult { x0: u64::from(n > 0), ..CallResult::default() }
        });
        fake::add_function(0x8400_0300, move |a| {
            cleared.borrow_mut().push(a[0]);
            CallResult::default()
        });
    }

    #[test]
    fn every_hit_is_the_games_every_hit_query_each_thing_once_nearest_first() {
        const STACK: u64 = 0x8000_0000;
        let cleared = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        world_all(STACK, std::rc::Rc::clone(&cleared));
        let mut raw = ctx();
        raw.x[31] = STACK + 0x2000;
        let mut g = GuestCtx::new(&mut raw);
        let down = |kinds, group| Ask {
            from: [0.0, 10.0, 0.0],
            to: [0.0, 4.0, 0.0],
            kinds,
            group,
            all: true,
            ..Ask::default()
        };
        let ys = |a: &Answer| a.hits().iter().map(|h| (h.kind, h.body, h.position[1])).collect::<Vec<_>>();
        // (the default kinds: the Keese, then the floor's nearer triangle once; the pot is past the ray's end)
        let a = cast(&mut g, &down(KINDS_DEFAULT, None)).unwrap();
        assert_eq!(ys(&a), [(Kind::Character, 5, 8.0), (Kind::Ground, 9, 6.0)]);
        assert!((a.distance - 2.0).abs() < 1e-5 && (a.more[0].distance - 4.0).abs() < 1e-5);
        let q = (STACK + 0x2000 - layout::ALL_SIZE - layout::STACK_GAP) & !0x3f;
        assert_eq!(cleared.borrow().as_slice(), [q + 0x190], "the list cleared");
        // (Hero asked for: him once, though two bodies, his nearer one; kinds from the bodies' own layers)
        let a = cast(&mut g, &down(KINDS_DEFAULT | Kind::Player.bit(), None)).unwrap();
        assert_eq!(ys(&a), [(Kind::Character, 5, 8.0), (Kind::Player, 6, 7.5), (Kind::Ground, 9, 6.0)]);
        // (his group passed through: not him)
        let a = cast(&mut g, &down(Kind::Player.bit() | KINDS_SCENERY, Some(Group { group: 7, flag: true }))).unwrap();
        assert_eq!(ys(&a), [(Kind::Ground, 9, 6.0)]);
        // (from inside him: him at once, inside, then the floor)
        let from_chest = Ask { from: [0.0, 7.0, 0.0], ..down(Kind::Player.bit() | KINDS_SCENERY, None) };
        let a = cast(&mut g, &from_chest).unwrap();
        assert_eq!((a.kind, a.inside, a.distance, a.more.len()), (Kind::Player, true, 0.0, 1));
        // (nothing hit: a miss; nothing asked: no query made)
        let n = cleared.borrow().len();
        assert_eq!(cast(&mut g, &down(Kind::Water.bit(), None)).unwrap().hit, Some(false));
        assert_eq!(cast(&mut g, &down(0, None)).unwrap().hit, Some(false));
        assert_eq!(cleared.borrow().len(), n + 1, "every query made is cleared");
        // (a list that is not the build's hit list: no hits read, and not cleared)
        locations::set(Location::rays_hitsVtable, 0x8500_0020);
        assert_eq!(cast(&mut g, &down(KINDS_DEFAULT, None)), None);
        assert_eq!(cleared.borrow().len(), n + 1);
    }

    /// The shape query's functions faked: the constructor, a builder that leaves a shape, a run whose collector holds
    /// Hero's two bodies (one group, the player's layer) and the floor, and the destructor. What each call saw is kept.
    fn shapes_world(stack: u64) -> std::rc::Rc<std::cell::RefCell<Vec<String>>> {
        const SLOTS: u64 = 0x8100_0000;
        const HEAP: u64 = 0x8600_0000;
        const BODIES: u64 = 0x8700_0000;
        fake::reset();
        locations::reset();
        fake::map(stack, 0x4000);
        fake::map(SLOTS, 0x100);
        fake::map(HEAP, 0x1000);
        fake::map(BODIES, 0x1000);
        let class = 0x8300_0000u64;
        fake::map(class, 0x100);
        fake::write_u64(SLOTS, class);
        fake::write_u64(class + 0x10 + 0x58, 0x8400_0300);
        for (l, a) in [
            (Location::rays_filterVtableSlot, SLOTS + 0x40),
            (Location::rays_queryVtable, 0x8200_0000),
            (Location::rays_filterInit, 0x8400_0000),
            (Location::rays_execute, 0x8400_0100),
            (Location::shapes_queryInit, 0x8400_0200),
            (Location::shapes_execute, 0x8400_0210),
            (Location::shapes_sphereBuild, 0x8400_0220),
            (Location::shapes_sphereClassSlot, SLOTS),
            (Location::shapes_sphereFree, 0x8400_0300),
        ] {
            locations::set(l, a);
        }
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let s = std::rc::Rc::clone(&seen);
        fake::add_function(0x8400_0200, move |a| {
            s.borrow_mut().push(format!("init mode {} layer {}", a[2], a[3]));
            CallResult::default()
        });
        let s = std::rc::Rc::clone(&seen);
        fake::add_function(0x8400_0220, move |a| {
            s.borrow_mut().push("build".into());
            fake::write_u64(a[0] + 8, HEAP + 0x800);
            CallResult::default()
        });
        let s = std::rc::Rc::clone(&seen);
        fake::add_function(0x8400_0210, move |a| {
            let q = a[0];
            let u16_at = |o: u64| u16::from_le_bytes(fake::read(q + o, 2).try_into().unwrap());
            s.borrow_mut().push(format!("run flags {:#x}", u16_at(0x110)));
            // (the collector: three contacts, Hero's two bodies nearest, the floor beyond)
            let coll = HEAP;
            fake::write_u64(q + 0x70, coll);
            fake::write_u32(coll + 8, 3);
            fake::write_u64(coll + 0x28, HEAP + 0x100);
            // (each: the sweep's fraction, the contact's y, its body's layer and group; body i at BODIES + 0x200 i, its
            // collision info at + 0x180, its handle record at + 0x1c0 holding 100 + i)
            let contacts = [(0.25f32, 0.40f32, 3u32, 7u32), (0.20, 0.45, 3, 7), (0.80, 0.0, 6, 0)];
            for (i, (fraction, y, layer, group)) in contacts.into_iter().enumerate() {
                let i = i as u64;
                let (rec, body) = (HEAP + 0x200 + 0x80 * i, BODIES + 0x200 * i);
                fake::write_u64(HEAP + 0x100 + 16 * i, rec);
                fake::write(HEAP + 0x100 + 16 * i + 8, &[1]);
                fake::write_u32(rec + 4, y.to_bits());
                fake::write_u32(rec + 0x1c, 1.0f32.to_bits());
                fake::write_u32(rec + 0x50, fraction.to_bits());
                fake::write_u64(rec + 0x68, body);
                fake::write_u64(body + 0x150, body + 0x180);
                fake::write_u32(body + 0x180 + 8, layer);
                fake::write_u32(body + 0x180 + 0xc, group);
                fake::write_u64(body + 0x78, body + 0x1c0);
                fake::write_u64(body + 0x1c0 + 8, 100 + i);
            }
            CallResult { x0: 1, ..CallResult::default() }
        });
        let s = std::rc::Rc::clone(&seen);
        fake::add_function(0x8400_0300, move |_| {
            s.borrow_mut().push("free".into());
            CallResult::default()
        });
        seen
    }

    #[test]
    fn a_sphere_cast_and_overlap_through_the_games_shape_query() {
        const STACK: u64 = 0x8000_0000;
        let seen = shapes_world(STACK);
        let mut raw = ctx();
        raw.x[31] = STACK + 0x3000;
        let mut g = GuestCtx::new(&mut raw);
        g.set_vreg(0, [0x1234, 0]);
        let sphere = Ask {
            from: [0.0, 2.0, 0.0],
            to: [0.0, -2.0, 0.0],
            kinds: KINDS_DEFAULT | Kind::Player.bit(),
            all: true,
            shape: Some(Shape::Sphere { radius: 0.5 }),
            ..Ask::default()
        };
        let a = cast(&mut g, &sphere).unwrap();
        let hits: Vec<(Kind, u64, f32)> = a.hits().iter().map(|h| (h.kind, h.body, h.distance)).collect();
        // (Hero once, his nearer body; the floor; each a kind by its body's own layer, a distance along the sweep)
        assert_eq!(hits.len(), 2, "{hits:?}");
        assert_eq!((hits[0].0, hits[0].1), (Kind::Player, 101));
        assert!((hits[0].2 - 0.8).abs() < 1e-6 && (a.center[1] - 1.2).abs() < 1e-6, "{hits:?} {:?}", a.center);
        assert_eq!((hits[1].0, hits[1].1), (Kind::Ground, 102));
        assert_eq!(g.vreg(0), [0x1234, 0], "the site's own s0 put back");
        assert_eq!(*seen.borrow(), ["init mode 2 layer 3", "build", "run flags 0xc", "free"]);
        // (an overlap: every hit, the closest points' flag, nothing swept: distance 0, inside)
        seen.borrow_mut().clear();
        let at = Ask { overlap: true, all: false, ..sphere };
        let o = cast(&mut g, &at).unwrap();
        assert!(o.hits().iter().all(|h| h.distance == 0.0 && h.inside), "{:?}", o.hits());
        assert_eq!(seen.borrow()[2], "run flags 0x8c");
        // (a class that is not the build's own: no query)
        fake::write_u64(0x8300_0000 + 0x10 + 0x58, 0x1);
        assert_eq!(cast(&mut g, &sphere), None);
    }

    #[test]
    fn shape_availability_requires_each_builds_class_and_destructor() {
        shapes_world(0x8000_0000);
        for class in &SHAPE_CLASSES {
            locations::set(class.slot, 0x8100_0000);
            locations::set(class.build, 0x8400_0220);
            locations::set(class.free, 0x8400_0300);
        }
        assert!(shapes_available());
        fake::write_u64(0x8300_0000 + 0x10 + 0x58, 1);
        assert!(!shapes_available(), "a mismatched destructor disables shapes");
        fake::write_u64(0x8100_0000, 0);
        assert!(!shapes_available(), "a null class disables shapes");
    }

    #[test]
    fn the_query_is_built_as_the_ground_check_builds_it() {
        const STACK: u64 = 0x8000_0000;
        const SLOT: u64 = 0x8100_0000;
        const QUERY_VTABLE: u64 = 0x8200_0000;
        fake::reset();
        locations::reset();
        fake::map(STACK, 0x2000);
        fake::map(SLOT, 0x100);
        fake::write_u64(SLOT, 0x8300_0000);
        locations::set(Location::rays_filterVtableSlot, SLOT);
        locations::set(Location::rays_queryVtable, QUERY_VTABLE);
        locations::set(Location::rays_filterInit, 0x8400_0000);
        locations::set(Location::rays_execute, 0x8400_0100);
        let sp = STACK + 0x1000;
        let q = (sp - 0x180 - 0x40) & !0xf;
        fake::add_function(0x8400_0000, move |a| {
            assert_eq!(a, [q + 0x128, 48], "the preset of every layer");
            // (the preset fills the masks and the layer)
            fake::write_u64(q + 0x138, u64::MAX);
            fake::write_u32(q + 0x130, 0xffff_ffff);
            CallResult::default()
        });
        fake::add_function(0x8400_0100, move |a| {
            assert_eq!(a, [q]);
            let u64_at = |o: u64| u64::from_le_bytes(fake::read(q + o, 8).try_into().unwrap());
            assert_eq!(u64_at(0), QUERY_VTABLE + 0x10);
            assert_eq!(u64_at(0x60), q + 0x128);
            assert_eq!(u64_at(0x128), 0x8300_0010);
            assert_eq!(u64_at(0x138), layout::LAYERS_GROUND, "the scenery's layers in place of the preset's");
            assert_eq!(u64_at(0x140), layout::SUBLAYERS);
            assert_eq!(u64_at(0x120), u64::MAX, "no body before a hit");
            assert_eq!(u64_at(0x148), 0x3f_ffff);
            assert_eq!(fake::read(q + 0x130, 4), 0xffff_ffc3u32.to_le_bytes(), "the ray's layer, 3");
            assert_eq!(fake::read(q + 0x118, 1), [4]);
            assert_eq!(fake::read(q + 0x3c, 4), (-1.0f32).to_le_bytes());
            assert_eq!(fake::read(q + 0x18, 4), 6.0f32.to_le_bytes(), "the end's y");
            fake::write_u32(q + 0x28, 7.5f32.to_bits());
            fake::write_u32(q + 0x34, 1.0f32.to_bits());
            fake::write_u32(q + 0x40, 2.5f32.to_bits());
            fake::write(q + 0x20, &[1]);
            fake::write_u64(q + 0x120, 0x77);
            CallResult { x0: 1, ..CallResult::default() }
        });
        let mut raw = ctx();
        raw.x[31] = sp;
        let mut g = GuestCtx::new(&mut raw);
        let a = cast(&mut g, &ASK).unwrap();
        assert_eq!(a.hit, Some(true));
        assert_eq!(a.position, [0.0, 7.5, 0.0]);
        assert_eq!(a.normal, [0.0, 1.0, 0.0]);
        assert!((a.distance - 2.5).abs() < 1e-6, "from the ray's start: {}", a.distance);
        assert_eq!((a.kind, a.body, a.inside), (Kind::Ground, 0x77, false), "one kind asked: no cast to tell it");
        raw.x[31] = 0x100;
        let mut g = GuestCtx::new(&mut raw);
        assert_eq!(cast(&mut g, &ASK), None, "no stack to build it on");
    }
}
