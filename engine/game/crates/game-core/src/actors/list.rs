//! The list of live actors the poll makes of the site's record, and the events of each poll.

use std::collections::BTreeMap;

use super::{
    ACTORS_MAX, ActorRef, Features, GONE_FRAMES, Handle, Lift, NAME_MAX, SeenSets, finite_within, floats,
    has_actor_vtable, is_rotation, layout, life_type_name, liftable_of, lifter_of, mem, ptr, target_of, verb_name,
    verb_of,
};

/// A BSA action's verb and the game's name for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Behaviour {
    /// The verb, a number the game names itself.
    pub verb: u32,
    /// The game's name for it (kept for the run).
    pub name: &'static str,
}

/// A live actor, as the last poll read it. A field the poll could not read (or the actor has not) is `None`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Actor {
    /// Its handle: the slot (from 1) and its use. Never its address.
    pub handle: Handle,
    /// Its guest address (the host's own: never handed to a script).
    pub address: u64,
    /// Its type: its life component's resource name, else its actor file's name; empty when neither could be read.
    pub type_name: String,
    /// Its actor file's name ("Obj_Pot_A_01"); empty when it could not be read.
    pub file: String,
    /// The pointer `file` was read from, so it is read again only when it changes.
    pub(crate) file_at: u64,
    /// Its position, metres.
    pub pos: Option<[f32; 3]>,
    /// Its life, quarter hearts (an actor without a life component has none).
    pub life: Option<i32>,
    /// Its maximum life.
    pub max_life: Option<i32>,
    /// Its rotation, a 3x3 by rows (a rotation: each column of unit length, at right angles, within 1e-2).
    pub rot: Option<[f32; 9]>,
    /// Its scale (each above 0).
    pub scale: Option<[f32; 3]>,
    /// Its main rigid body's linear velocity, metres a second.
    pub vel: Option<[f32; 3]>,
    /// On the ground, as its character controller says.
    pub on_ground: Option<bool>,
    /// Shown, as its model controller says.
    pub shown: Option<bool>,
    /// What its liftable component is doing (`None`: it has none).
    pub lift: Option<Lift>,
    /// When thrown: the velocity it was thrown with; all 0 otherwise, or when not read.
    pub thrown: [f32; 3],
    /// Its lift at the poll before (the lifted, thrown and dropped events tell the change).
    pub lift_from: Lift,
    /// The poll (game frame) it was first seen at.
    pub first_frame: i64,
    /// The game's own number for it, never reused; 0 when unread.
    pub serial: u32,
    /// The live actor its liftable's lifter hero names (the list names it: [`ActorList::by_address`]).
    pub lifter: Option<ActorRef>,
    /// The live actor its target component's slot 0 names.
    pub target: Option<ActorRef>,
    /// Its BSA component's action's verb, named by the game.
    pub behaviour: Option<Behaviour>,
}

/// What a poll tells, once its list is whole (each a copy of the actor as the poll left it). Each method has a
/// default that does nothing.
///
/// A liftable's change is its component's state since the last poll: lifted when it is bound to its lifter and was
/// not, thrown when it is thrown and was not, dropped when it was bound and is neither bound nor thrown now (`fell`:
/// the game dropped it; otherwise it was put down or away).
pub trait ActorsSink {
    /// An actor was seen for the first time (or another one is at a known address).
    fn spawned(&mut self, _actor: &Actor) {}
    /// An actor went (not seen for a few frames, no longer a GameActor, or another one is in its memory).
    fn removed(&mut self, _actor: &Actor) {}
    /// An actor's life went from above 0 to 0.
    fn died(&mut self, _actor: &Actor) {}
    /// A liftable was lifted.
    fn lifted(&mut self, _actor: &Actor) {}
    /// A liftable was thrown.
    fn thrown(&mut self, _actor: &Actor) {}
    /// A liftable was dropped.
    fn dropped(&mut self, _actor: &Actor, _fell: bool) {}
}

/// A poll's events, kept until its list is whole.
#[derive(Debug, Default, Clone)]
pub struct PollEvents {
    /// The removed, in the order seen.
    pub removed: Vec<Actor>,
    /// The spawned.
    pub spawned: Vec<Actor>,
    /// Those that died.
    pub died: Vec<Actor>,
    /// The liftables lifted.
    pub lifted: Vec<Actor>,
    /// The liftables thrown.
    pub thrown: Vec<Actor>,
    /// The liftables dropped.
    pub dropped: Vec<Actor>,
}

/// A poll keeps at most this many removed, spawned or died events (an actor can be removed and spawned in one poll).
const EVENTS_MAX: usize = 2 * ACTORS_MAX;
/// ... and this many of each liftable change (one an actor a poll at most).
const LIFT_EVENTS_MAX: usize = ACTORS_MAX;

fn note(list: &mut Vec<Actor>, cap: usize, a: &Actor) {
    if list.len() < cap {
        list.push(a.clone());
    }
}

impl PollEvents {
    /// Tells the sink every event, in their order: removed first, then spawned, then died, then lifted, thrown and
    /// dropped.
    pub fn fire(&self, sink: &mut dyn ActorsSink) {
        for a in &self.removed {
            sink.removed(a);
        }
        for a in &self.spawned {
            sink.spawned(a);
        }
        for a in &self.died {
            sink.died(a);
        }
        for a in &self.lifted {
            sink.lifted(a);
        }
        for a in &self.thrown {
            sink.thrown(a);
        }
        for a in &self.dropped {
            sink.dropped(a, a.lift == Some(Lift::Fell));
        }
    }

    /// Whether the poll had nothing to tell.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.removed.is_empty()
            && self.spawned.is_empty()
            && self.died.is_empty()
            && self.lifted.is_empty()
            && self.thrown.is_empty()
            && self.dropped.is_empty()
    }
}

/// One slot of the list.
#[derive(Debug, Clone)]
struct Entry {
    actor: Actor,
    /// Polls that saw actors but not this one.
    missed: u32,
    /// Died was told (once an actor: its life must come back above 0 first, and then it is another actor).
    dead: bool,
    /// Its components and its life component when last read: another actor at the same address has others (the old
    /// one deleted and its memory reused).
    components: u64,
    life: u64,
}

/// The list of live actors, as the last poll made it.
#[derive(Debug, Default)]
pub struct ActorList {
    /// The slots (slot `i` is id `i + 1`), grown as needed up to [`ACTORS_MAX`].
    slots: Vec<Option<Entry>>,
    /// Each slot's last generation: never given twice, kept when the list is emptied.
    generations: Vec<u32>,
    /// The used slots, in the order their actors were first seen.
    order: Vec<usize>,
    /// The listed actors by address.
    by_address: BTreeMap<u64, usize>,
    told_full: bool,
    told_lost: bool,
    /// The poll's scratch: the addresses the site recorded.
    seen: Vec<u64>,
}

impl ActorList {
    /// An empty list.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: Vec::new(),
            generations: Vec::new(),
            order: Vec::new(),
            by_address: BTreeMap::new(),
            told_full: false,
            told_lost: false,
            seen: Vec::new(),
        }
    }

    /// Every actor out of the list (no events); the generations are kept, so no handle is given twice.
    pub fn clear(&mut self) {
        for slot in self.order.drain(..) {
            self.slots[slot] = None;
        }
        self.by_address.clear();
    }

    /// How many actors it holds.
    #[must_use]
    pub fn count(&self) -> usize {
        self.order.len()
    }

    /// The `i`-th actor, in the order they were first seen.
    #[must_use]
    pub fn at(&self, i: usize) -> Option<&Actor> {
        let slot = *self.order.get(i)?;
        self.slots[slot].as_ref().map(|e| &e.actor)
    }

    /// Every actor, in the order they were first seen.
    pub fn iter(&self) -> impl Iterator<Item = &Actor> {
        self.order.iter().filter_map(|&s| self.slots[s].as_ref().map(|e| &e.actor))
    }

    /// The actor of that handle while it is in the list.
    #[must_use]
    pub fn find(&self, handle: Handle) -> Option<&Actor> {
        let i = usize::try_from(handle.id).ok()?.checked_sub(1)?;
        if i >= ACTORS_MAX {
            return None;
        }
        let e = self.slots.get(i)?.as_ref()?;
        (e.actor.handle.generation == handle.generation).then_some(&e.actor)
    }

    /// The listed actor whose life component that is, as the last poll read it. (A hit or two a frame: a walk of the
    /// list, no index.)
    #[must_use]
    pub fn by_life(&self, life_component: u64) -> Option<&Actor> {
        if life_component == 0 {
            return None;
        }
        self.order.iter().filter_map(|&s| self.slots[s].as_ref()).find(|e| e.life == life_component).map(|e| &e.actor)
    }

    /// The listed actor at this address with this serial: a serial of 0 (asked, or as read) matches any.
    #[must_use]
    pub fn by_address(&self, address: u64, serial: u32) -> Option<&Actor> {
        if address == 0 {
            return None;
        }
        let e = self.slots[*self.by_address.get(&address)?].as_ref()?;
        (serial == 0 || e.actor.serial == 0 || e.actor.serial == serial).then_some(&e.actor)
    }

    /// The first free slot, grown into when every slot so far is used; `None` past [`ACTORS_MAX`].
    fn free_slot(&mut self) -> Option<usize> {
        if let Some(i) = self.slots.iter().position(Option::is_none) {
            return Some(i);
        }
        if self.slots.len() >= ACTORS_MAX {
            return None;
        }
        self.slots.push(None);
        if self.generations.len() < self.slots.len() {
            self.generations.push(0);
        }
        Some(self.slots.len() - 1)
    }

    /// A new actor in the slot: its generation (never given twice), its values, dead when seen dead (it did not die
    /// now), told as spawned.
    fn begin(&mut self, slot: usize, frame: i64, components: u64, life: u64, events: &mut PollEvents) {
        let generation = self.generations[slot].wrapping_add(1).max(1);
        self.generations[slot] = generation;
        let e = self.slots[slot].as_mut().expect("begin is given a used slot");
        e.actor.handle.generation = generation;
        e.actor.first_frame = frame;
        e.components = components;
        e.life = life;
        e.missed = 0;
        e.dead = e.actor.life == Some(0);
        e.actor.lift_from = e.actor.lift.unwrap_or_default();
        note(&mut events.spawned, EVENTS_MAX, &e.actor);
    }

    /// What the site recorded since the last poll, made into the list (the acquire phase): see [`super::poll`].
    pub fn poll(&mut self, seen: &SeenSets, features: Features, frame: i64) -> PollEvents {
        let mut events = PollEvents::default();
        let mut addresses = core::mem::take(&mut self.seen);
        addresses.clear();
        // (an actor the set had no room for is not in it: this frame's misses are not counted, so none is removed)
        let whole = seen.take(&mut addresses);
        if !whole && !self.told_lost {
            self.told_lost = true;
            host_sys::log::info(
                "actors: more actors updated in a frame than the record holds: such a frame removes none",
            );
        }
        // (a frame where no actor was updated (paused, loading, a menu) changes nothing: no actor is removed for it)
        if !addresses.is_empty() {
            self.poll_seen(&addresses, whole, features, frame, &mut events);
        }
        self.seen = addresses;
        events
    }

    #[allow(clippy::needless_range_loop, reason = "the walk of the order calls begin, which needs the whole list")]
    fn poll_seen(&mut self, seen: &[u64], whole: bool, features: Features, frame: i64, events: &mut PollEvents) {
        // the removed: not seen for GONE_FRAMES whole frames that saw actors, or no longer a GameActor
        let mut marked = vec![false; self.slots.len()];
        for a in seen {
            if let Some(&slot) = self.by_address.get(a) {
                marked[slot] = true;
            }
        }
        let mut k = 0;
        while k < self.order.len() {
            let slot = self.order[k];
            let e = self.slots[slot].as_mut().expect("an ordered slot is used");
            let gone = !has_actor_vtable(e.actor.address);
            if marked[slot] {
                e.missed = 0;
            } else if whole {
                e.missed += 1;
            }
            if gone || e.missed >= GONE_FRAMES {
                note(&mut events.removed, EVENTS_MAX, &e.actor);
                let address = e.actor.address;
                self.slots[slot] = None;
                self.order.remove(k);
                self.by_address.remove(&address);
                // (order[k] is the next one now)
                continue;
            }
            k += 1;
        }
        // the spawned. Past ACTORS_MAX the rest are left out (said once), and the list keeps the ones it has
        for &a in seen {
            if self.by_address.contains_key(&a) || !has_actor_vtable(a) {
                continue;
            }
            let Some(slot) = self.free_slot() else {
                if !self.told_full {
                    self.told_full = true;
                    host_sys::log::info(&format!(
                        "actors: the list is full ({ACTORS_MAX} actors): later ones are left out"
                    ));
                }
                break;
            };
            let id = u32::try_from(slot + 1).expect("at most ACTORS_MAX slots");
            let mut actor = Actor { handle: Handle { id, generation: 0 }, address: a, ..Actor::default() };
            let (components, life) = read_actor(&mut actor, features);
            self.slots[slot] = Some(Entry { actor, missed: 0, dead: false, components: 0, life: 0 });
            self.order.push(slot);
            self.by_address.insert(a, slot);
            self.begin(slot, frame, components, life, events);
        }
        // each one's values now; another actor at a known address is the old one removed and a new one spawned; died
        for k in 0..self.order.len() {
            let slot = self.order[k];
            let e = self.slots[slot].as_mut().expect("an ordered slot is used");
            if e.actor.first_frame == frame {
                continue; // (read just above)
            }
            let before = e.actor.clone();
            let (components, life) = read_actor(&mut e.actor, features);
            let a = &mut e.actor;
            // (a name unreadable now keeps the one read before)
            if a.type_name.is_empty() && !before.type_name.is_empty() {
                a.type_name.clone_from(&before.type_name);
            }
            if a.file.is_empty() && !before.file.is_empty() {
                a.file.clone_from(&before.file);
                a.file_at = before.file_at;
            }
            // Another actor here when: its components or its life component are others (the game makes them with each
            // actor); its type is another, or it has one now and had none (so a filter by type hears of it); or it was
            // dead and lives (a dead actor's memory reused for one of the same type, or the game reviving it: a new
            // actor either way, so a handle never reaches another actor and died fires for each). The same for its
            // file.
            let other = (!before.type_name.is_empty() && !a.type_name.is_empty() && before.type_name != a.type_name)
                || (before.type_name.is_empty() && !a.type_name.is_empty())
                || (!before.file.is_empty() && !a.file.is_empty() && before.file != a.file)
                || (before.file.is_empty() && !a.file.is_empty())
                || (components != 0 && e.components != 0 && components != e.components)
                || (life != 0 && e.life != 0 && life != e.life)
                || (e.dead && a.life.is_some_and(|l| l > 0));
            if other {
                note(&mut events.removed, EVENTS_MAX, &before);
                self.begin(slot, frame, components, life, events);
                continue;
            }
            if components != 0 {
                e.components = components;
            }
            if life != 0 {
                e.life = life;
            }
            let a = &mut e.actor;
            a.lift_from = before.lift.or(a.lift).unwrap_or_default();
            note_lift(a, &before, events);
            let Some(l) = a.life else { continue };
            if l > 0 {
                e.dead = false;
            } else if !e.dead {
                e.dead = true;
                note(&mut events.died, EVENTS_MAX, &e.actor);
            }
        }
    }
}

/// A liftable's change since the poll before: the actor's copy carries both states.
fn note_lift(a: &mut Actor, before: &Actor, events: &mut PollEvents) {
    let (Some(to), Some(from)) = (a.lift, before.lift) else { return };
    a.lift_from = from;
    if !from.is_bound() && to.is_bound() {
        note(&mut events.lifted, LIFT_EVENTS_MAX, a);
    } else if to == Lift::Thrown && from != Lift::Thrown {
        note(&mut events.thrown, LIFT_EVENTS_MAX, a);
    } else if from.is_bound() && !to.is_bound() {
        note(&mut events.dropped, LIFT_EVENTS_MAX, a);
    }
}

/// The actor's file name into `a.file` when it is a word of letters, digits and `_` (a torn record's bytes are not).
/// The text is read only when the pointer is not the one it was read from last (an actor's file never changes): a poll
/// after the first costs the pointer's one load.
fn read_file(a: &mut Actor) {
    let Some(p) = layout::FILE.read(a.address).filter(|&p| p != 0) else {
        a.file.clear();
        a.file_at = 0;
        return;
    };
    if p == a.file_at && !a.file.is_empty() {
        return;
    }
    a.file.clear();
    a.file_at = p;
    let mut name = Vec::with_capacity(NAME_MAX);
    for i in 0..NAME_MAX as u64 {
        let Some(ch) = mem::read::<u8>(p, i) else { return };
        if ch == 0 {
            break;
        }
        if !(ch.is_ascii_alphanumeric() || ch == b'_') {
            return;
        }
        name.push(ch);
    }
    if name.is_empty() || name.len() == NAME_MAX {
        return;
    }
    a.file = String::from_utf8_lossy(&name).into_owned();
}

/// The actor's type, position, life and the rest, read now (bounded reads; a value that cannot be one is left out),
/// and its components' and life component's addresses (0 when unread). Every pointer read from the actor is offset
/// with the bounded reads: an actor caught half built or half torn down has garbage there (0xFFFF_FFFF_FFFF_FFFF),
/// which must not wrap round to a low address.
fn read_actor(a: &mut Actor, features: Features) -> (u64, u64) {
    let actor = a.address;
    let components = mem::read_ptr(actor, layout::COMPONENTS.offset()).unwrap_or(0);
    let life =
        if components == 0 { 0 } else { mem::read_ptr(components, layout::LIFE_COMPONENT.offset()).unwrap_or(0) };
    a.type_name = if life == 0 { String::new() } else { life_type_name(life).unwrap_or_default() };
    read_file(a);
    if a.type_name.is_empty() && !a.file.is_empty() {
        // (no life component, or its name unreadable)
        a.type_name.clone_from(&a.file);
    }
    a.serial = layout::SERIAL.read(actor).unwrap_or(0);
    a.pos = floats(actor, layout::POS).filter(|p| finite_within(p, 1e6));
    a.life = None;
    a.max_life = None;
    if life != 0 && features.contains(Features::LIFE) {
        let param = |f: crate::mem::Field<u64>| {
            mem::read_ptr(life, f.offset()).and_then(|p| layout::LIFE_PARAM_VALUE.read(p)).filter(|&v| v >= 0)
        };
        a.life = param(layout::LIFE_CURRENT);
        a.max_life = param(layout::LIFE_MAX);
    }
    read_more(a, (components != 0).then_some(components), features);
    (components, life)
}

/// Rotation, scale, velocity, ground, shown, lift and its lifter, target and behaviour: each read whole and checked.
fn read_more(a: &mut Actor, components: Option<u64>, features: Features) {
    let actor = a.address;
    a.rot = floats(actor, layout::ROT).filter(is_rotation);
    a.scale = floats(actor, layout::SCALE).filter(|s| finite_within(s, 1e4) && s.iter().all(|&v| v > 0.0));
    let controller = super::controller(actor);
    // (the controller's own body when the actor has no main one: its +0x120 getter's)
    let body = super::body(actor).or_else(|| controller.and_then(|c| ptr(c, layout::CONTROLLER_BODY)));
    a.vel = body.and_then(|b| floats(b, layout::BODY_LINEAR_VELOCITY)).filter(|v| finite_within(v, 1e4));
    a.on_ground = controller.and_then(super::ground_of);
    a.shown = super::model(actor).and_then(|m| layout::MODEL_SHOWN.read(m)).filter(|&s| s <= 1).map(|s| s == 1);
    match components.and_then(liftable_of) {
        Some((lift, thrown)) => {
            a.lift = Some(lift);
            a.thrown = thrown;
        }
        None => {
            a.lift = None;
            a.thrown = [0.0; 3];
        }
    }
    a.lifter = if a.lift.is_some() { components.and_then(lifter_of) } else { None };
    a.target = if features.contains(Features::TARGET) { components.and_then(target_of) } else { None };
    let verb = if features.contains(Features::BEHAVIOUR) { components.and_then(verb_of) } else { None };
    a.behaviour = verb.and_then(|v| verb_name(v).map(|name| Behaviour { verb: v, name }));
}

#[cfg(test)]
mod tests {
    use super::super::testing::*;
    use super::*;
    use host_sys::fake;

    /// What a sink heard: (event, id, generation).
    #[derive(Default)]
    struct Heard(Vec<(&'static str, u32, u32)>);

    impl ActorsSink for Heard {
        fn spawned(&mut self, a: &Actor) {
            self.0.push(("spawned", a.handle.id, a.handle.generation));
        }
        fn removed(&mut self, a: &Actor) {
            self.0.push(("removed", a.handle.id, a.handle.generation));
        }
        fn died(&mut self, a: &Actor) {
            self.0.push(("died", a.handle.id, a.handle.generation));
        }
        fn lifted(&mut self, a: &Actor) {
            self.0.push(("lifted", a.handle.id, a.handle.generation));
        }
        fn thrown(&mut self, a: &Actor) {
            self.0.push(("thrown", a.handle.id, a.handle.generation));
        }
        fn dropped(&mut self, a: &Actor, fell: bool) {
            self.0.push((if fell { "fell" } else { "dropped" }, a.handle.id, a.handle.generation));
        }
    }

    /// One frame: the site saw these actors, then the poll.
    fn frame(list: &mut ActorList, seen: &SeenSets, n: i64, actors: &[u64]) -> Vec<(&'static str, u32, u32)> {
        for &a in actors {
            seen.record(a);
        }
        let mut heard = Heard::default();
        list.poll(seen, super::super::features(), n).fire(&mut heard);
        heard.0
    }

    fn put_file(k: u64, name: &[u8]) {
        let text = MISC + 0x10_000 / 2 + k * 0x80;
        fake::write(text, name);
        fake::write_u64(actor(k) + layout::FILE.offset(), text);
    }

    #[test]
    fn an_actor_spawns_then_goes_after_three_frames_unseen() {
        world();
        put_actor(0, 11);
        put_life(0, "Enemy_Octorok", 8, 8);
        put_pos(0, [1.0, 2.0, 3.0]);
        put_file(0, b"Enemy_Octorok_A\0");
        let seen = Box::new(SeenSets::new());
        let mut list = ActorList::new();
        assert_eq!(frame(&mut list, &seen, 1, &[actor(0)]), [("spawned", 1, 1)]);
        let a = list.at(0).unwrap();
        assert_eq!((a.type_name.as_str(), a.file.as_str()), ("Enemy_Octorok", "Enemy_Octorok_A"));
        assert_eq!((a.pos, a.life, a.max_life), (Some([1.0, 2.0, 3.0]), Some(8), Some(8)));
        assert_eq!((a.serial, a.first_frame), (11, 1));
        assert_eq!(list.find(Handle { id: 1, generation: 1 }).map(|a| a.address), Some(actor(0)));
        assert_eq!(list.by_life(life(0)).map(|a| a.handle.id), Some(1));
        assert_eq!(list.by_address(actor(0), 11).map(|a| a.handle.id), Some(1));
        assert_eq!(list.by_address(actor(0), 12), None, "another serial");
        assert_eq!(list.by_address(actor(0), 0).map(|a| a.handle.id), Some(1), "serial 0 matches any");
        // another actor keeps frames "seen": this one is missed twice, then removed at the third
        put_actor(1, 12);
        assert_eq!(frame(&mut list, &seen, 2, &[actor(1)]), [("spawned", 2, 1)]);
        assert!(frame(&mut list, &seen, 3, &[actor(1)]).is_empty());
        assert_eq!(frame(&mut list, &seen, 4, &[actor(1)]), [("removed", 1, 1)]);
        assert_eq!(list.find(Handle { id: 1, generation: 1 }), None);
        assert_eq!(list.count(), 1);
    }

    #[test]
    fn a_frame_without_actors_or_not_whole_removes_none() {
        world();
        put_actor(0, 1);
        let seen = Box::new(SeenSets::new());
        let mut list = ActorList::new();
        frame(&mut list, &seen, 1, &[actor(0)]);
        for n in 2..10 {
            assert!(frame(&mut list, &seen, n, &[]).is_empty(), "paused: nothing changes");
        }
        assert_eq!(list.count(), 1);
    }

    #[test]
    fn an_actor_no_longer_a_game_actor_goes_at_once_and_a_new_one_gets_a_new_generation() {
        world();
        put_actor(0, 1);
        let seen = Box::new(SeenSets::new());
        let mut list = ActorList::new();
        frame(&mut list, &seen, 1, &[actor(0)]);
        fake::write_u64(actor(0), 0x1234);
        assert_eq!(frame(&mut list, &seen, 2, &[actor(0)]), [("removed", 1, 1)]);
        put_actor(0, 2);
        assert_eq!(frame(&mut list, &seen, 3, &[actor(0)]), [("spawned", 1, 2)], "the slot again, a new generation");
        list.clear();
        assert_eq!(list.count(), 0);
        assert_eq!(frame(&mut list, &seen, 4, &[actor(0)]), [("spawned", 1, 3)], "generations kept across a clear");
    }

    #[test]
    fn death_is_told_once_and_a_revival_is_another_actor() {
        world();
        put_actor(0, 1);
        put_life(0, "Enemy_Keese", 4, 4);
        let seen = Box::new(SeenSets::new());
        let mut list = ActorList::new();
        frame(&mut list, &seen, 1, &[actor(0)]);
        set_life(0, 0);
        assert_eq!(frame(&mut list, &seen, 2, &[actor(0)]), [("died", 1, 1)]);
        assert!(frame(&mut list, &seen, 3, &[actor(0)]).is_empty(), "once");
        set_life(0, 4);
        assert_eq!(frame(&mut list, &seen, 4, &[actor(0)]), [("removed", 1, 1), ("spawned", 1, 2)]);
    }

    #[test]
    fn other_components_at_a_known_address_are_another_actor() {
        world();
        put_actor(0, 1);
        let seen = Box::new(SeenSets::new());
        let mut list = ActorList::new();
        frame(&mut list, &seen, 1, &[actor(0)]);
        fake::write_u64(actor(0) + layout::COMPONENTS.offset(), components(0) + 0x100);
        assert_eq!(frame(&mut list, &seen, 2, &[actor(0)]), [("removed", 1, 1), ("spawned", 1, 2)]);
        assert_eq!(list.find(Handle { id: 1, generation: 1 }), None, "the old handle reaches nothing");
        // a type read for the first time is another actor too, so a filter by type hears of it
        put_file(0, b"Obj_Pot_A_01\0");
        assert_eq!(frame(&mut list, &seen, 3, &[actor(0)]), [("removed", 1, 2), ("spawned", 1, 3)]);
        assert_eq!(list.at(0).unwrap().type_name, "Obj_Pot_A_01", "no life component: the file's name");
    }

    #[test]
    fn a_liftable_tells_lifted_thrown_and_dropped() {
        world();
        put_actor(0, 1);
        let l = MISC + 0x7000;
        fake::write_u64(components(0) + layout::LIFTABLE.offset(), l);
        fake::write(l + layout::LIFTABLE_ACTIVE.offset(), &[1]);
        let state = |s: u32| fake::write_u32(l + layout::LIFTABLE_STATE.offset(), s);
        state(0);
        let seen = Box::new(SeenSets::new());
        let mut list = ActorList::new();
        frame(&mut list, &seen, 1, &[actor(0)]);
        assert_eq!(list.at(0).unwrap().lift, Some(Lift::Free));
        state(2);
        assert_eq!(frame(&mut list, &seen, 2, &[actor(0)]), [("lifted", 1, 1)]);
        state(3);
        assert!(frame(&mut list, &seen, 3, &[actor(0)]).is_empty(), "lifting to carried: bound both");
        state(6);
        let mut b = [0u8; 12];
        super::super::put_floats(&mut b, &[1.0, 2.0, 3.0]);
        fake::write(l + layout::LIFTABLE_THROWN.offset(), &b);
        assert_eq!(frame(&mut list, &seen, 4, &[actor(0)]), [("thrown", 1, 1)]);
        let a = list.at(0).unwrap();
        assert_eq!((a.thrown, a.lift_from), ([1.0, 2.0, 3.0], Lift::Carried));
        state(2);
        frame(&mut list, &seen, 5, &[actor(0)]);
        state(7);
        assert_eq!(frame(&mut list, &seen, 6, &[actor(0)]), [("fell", 1, 1)]);
        state(4);
        frame(&mut list, &seen, 7, &[actor(0)]);
        state(5);
        assert_eq!(frame(&mut list, &seen, 8, &[actor(0)]), [("dropped", 1, 1)], "put down");
    }

    #[test]
    fn values_that_cannot_be_are_left_out() {
        world();
        put_actor(0, 1);
        put_pos(0, [f32::NAN, 0.0, 0.0]);
        let mut b = [0u8; 36];
        super::super::put_floats(&mut b, &[2.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
        fake::write(actor(0) + layout::ROT.offset(), &b);
        let seen = Box::new(SeenSets::new());
        let mut list = ActorList::new();
        frame(&mut list, &seen, 1, &[actor(0)]);
        let a = list.at(0).unwrap();
        assert_eq!((a.pos, a.rot, a.life, a.lift), (None, None, None, None));
        put_pos(0, [2e6, 0.0, 0.0]);
        frame(&mut list, &seen, 2, &[actor(0)]);
        assert_eq!(list.at(0).unwrap().pos, None, "farther than 1e6 m");
    }
}
