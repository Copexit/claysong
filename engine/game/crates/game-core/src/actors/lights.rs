//! Lights: a bomb's fuse lit by its own behaviour.
//!
//! Writing a bomb's Shootable component froze its logic; answering its behaviour tree's query QueryShootableGetState
//! with 2 for a few frames makes the tree light the fuse itself, and the countdown and the blast are the game's
//! ("confirmed on screen", on the build of the notes). The main thread queues a light ([`super::light`]) and
//! publishes the lit actors as one table, `actors.lights`, for [`LIGHT_FRAMES`] frames; the inline site
//! `actors.light`, at the query's store of its answer, answers 2 for an actor in it ([`site_lights`]) and the game's
//! own answer for every other. Nothing published: the site is one relaxed load. docs/dev/reference/actors.md#bombs.

use super::{ActorList, Features, Handle, has_actor_vtable, layout, ptr};

/// Frames a light is answered for.
pub const LIGHT_FRAMES: i32 = 4;
/// Actors lit at once.
pub const LIGHTS_MAX: usize = 64;
/// The data rule's table.
pub(crate) const TABLE: &str = "actors.lights";

/// A lit actor, as the site reads it: exactly the C's `LightEntry`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LightEntry {
    /// The actor.
    pub actor: u64,
    /// Its components when it was lit (another actor in its memory has others).
    pub components: u64,
}

/// The table the site reads: exactly the C's `LightTable { u32 n, pad; LightEntry e[]; }` (sorted by actor), with room
/// for every light.
#[repr(C)]
#[derive(Debug, Clone)]
pub struct LightTable {
    /// Entries in use.
    pub n: u32,
    pad: u32,
    /// The entries (the first `n`).
    pub e: [LightEntry; LIGHTS_MAX],
}

const _: () = {
    use core::mem::{offset_of, size_of};
    assert!(size_of::<LightEntry>() == 16);
    assert!(offset_of!(LightTable, n) == 0);
    assert!(offset_of!(LightTable, e) == 8);
};

impl LightTable {
    /// The entries in use.
    #[must_use]
    pub fn entries(&self) -> &[LightEntry] {
        &self.e[..(self.n as usize).min(LIGHTS_MAX)]
    }
}

/// The main thread's lit actors, each with the frames it has left.
pub(crate) struct Lights {
    lit: Vec<(LightEntry, i32)>,
    dirty: bool,
    published: bool,
}

impl Lights {
    pub(crate) const fn new() -> Self {
        Self { lit: Vec::new(), dirty: false, published: false }
    }

    /// Lights the listed actor: see [`super::light`].
    pub(crate) fn light(&mut self, list: &ActorList, handle: Handle, features: Features) -> bool {
        if !list.can_light(handle, features) {
            return false;
        }
        let Some(address) = list.find(handle).map(|a| a.address) else { return false };
        let Some(components) = ptr(address, layout::COMPONENTS) else { return false };
        let entry = LightEntry { actor: address, components };
        let k = match self.lit.iter().position(|(e, _)| *e == entry) {
            Some(k) => k,
            None => {
                if self.lit.len() >= LIGHTS_MAX {
                    return false;
                }
                self.lit.push((entry, 0));
                self.lit.len() - 1
            }
        };
        // (this frame's age is taken by the frame below)
        self.lit[k].1 = LIGHT_FRAMES + 1;
        self.dirty = true;
        true
    }

    /// Publishes the lights queued, ages them, takes the table back when the last is done: see
    /// [`super::lights_frame`].
    pub(crate) fn frame(&mut self, publish: &mut dyn FnMut(Option<Box<LightTable>>) -> bool) {
        if self.lit.is_empty() && !self.published {
            return;
        }
        let before = self.lit.len();
        self.lit.retain_mut(|(_, frames)| {
            *frames -= 1;
            *frames > 0
        });
        if self.lit.len() != before {
            self.dirty = true;
        }
        if !self.dirty {
            return;
        }
        if self.lit.is_empty() {
            if self.published && publish(None) {
                self.published = false;
                self.dirty = false;
            }
            return;
        }
        let mut t = Box::new(LightTable { n: 0, pad: 0, e: [LightEntry::default(); LIGHTS_MAX] });
        for (i, (e, _)) in self.lit.iter().enumerate() {
            t.e[i] = *e;
        }
        let n = self.lit.len();
        t.e[..n].sort_by_key(|e| e.actor);
        t.n = u32::try_from(n).expect("at most LIGHTS_MAX");
        if publish(Some(t)) {
            self.published = true;
            self.dirty = false;
        }
    }
}

impl ActorList {
    /// Whether the listed actor can be lit now: a GameActor with a Shootable component (bombs; the query is in their
    /// trees), in a build with the query.
    #[must_use]
    pub fn can_light(&self, handle: Handle, features: Features) -> bool {
        let Some(a) = self.find(handle) else { return false };
        if !features.contains(Features::LIGHT) || !has_actor_vtable(a.address) {
            return false;
        }
        ptr(a.address, layout::COMPONENTS).and_then(|c| ptr(c, layout::SHOOTABLE)).is_some()
    }
}

/// The site `actors.light`'s answer (`hos_actor_lights`, the inline C's call): `slot` is the query node's address
/// plus its answer's offset, `state` the game's answer; the answer to store. Lit for an actor in the table that is
/// still the one lit (its components where they were), the game's own for every other. Bounded reads: any thread.
/// (`longshot-game` exports `hos_actor_lights` around this, with the table the lifted code hands it.)
#[must_use]
pub fn site_lights(table: &LightTable, slot: u64, state: u32) -> u32 {
    let entries = table.entries();
    if entries.is_empty() {
        return state;
    }
    let Some(node) = slot.checked_sub(layout::QUERY_ANSWER) else { return state };
    // (the node's actor, as the query reads it: node +8 -> +8 -> +0x1f0)
    let actor = ptr(node, layout::QUERY_NODE_OWNER)
        .and_then(|p| ptr(p, layout::QUERY_NODE_OWNER))
        .and_then(|p| ptr(p, layout::QUERY_OWNER_ACTOR));
    let Some(actor) = actor else { return state };
    let lo = entries.partition_point(|e| e.actor < actor);
    match entries.get(lo) {
        Some(e) if e.actor == actor && ptr(actor, layout::COMPONENTS) == Some(e.components) => layout::SHOOTABLE_LIT,
        _ => state,
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::*;
    use super::super::{SeenSets, features};
    use super::*;
    use crate::locations::{Location, fake as locations};
    use host_sys::fake;

    /// A bomb: the `k`-th actor with a Shootable component, listed, in a build with the query.
    fn bomb_world() -> ActorList {
        world();
        locations::set(Location::actors_shootableState, 0x8e30_0000);
        fake::add_function(0x8e30_0000, |_| host_sys::call::CallResult::default());
        put_actor(0, 1);
        fake::write_u64(components(0) + layout::SHOOTABLE.offset(), MISC + 0x100);
        put_actor(1, 2);
        let seen = Box::new(SeenSets::new());
        seen.record(actor(0));
        seen.record(actor(1));
        let mut list = ActorList::new();
        list.poll(&seen, features(), 1);
        list
    }

    /// A query node whose actor is `a`: node +8 -> +8 -> +0x1f0.
    fn node_of(a: u64) -> u64 {
        let (node, p, q) = (MISC + 0x1000, MISC + 0x1100, MISC + 0x1200);
        fake::write_u64(node + 8, p);
        fake::write_u64(p + 8, q);
        fake::write_u64(q + 0x1f0, a);
        node
    }

    #[test]
    fn a_bomb_is_answered_lit_for_its_frames_then_the_table_is_taken_back() {
        let list = bomb_world();
        let bomb = list.iter().find(|a| a.address == actor(0)).unwrap().handle;
        let other = list.iter().find(|a| a.address == actor(1)).unwrap().handle;
        assert!(!list.can_light(other, features()), "no Shootable component");
        let mut lights = Lights::new();
        assert!(lights.light(&list, bomb, features()));
        let mut published: Vec<Option<Box<LightTable>>> = Vec::new();
        for _ in 0..LIGHT_FRAMES {
            lights.frame(&mut |t| {
                published.push(t);
                true
            });
        }
        assert_eq!(published.len(), 1, "published once, then only aged");
        let t = published[0].as_deref().unwrap();
        let node = node_of(actor(0));
        assert_eq!(site_lights(t, node + layout::QUERY_ANSWER, 0), layout::SHOOTABLE_LIT);
        assert_eq!(site_lights(t, node_of(actor(1)) + layout::QUERY_ANSWER, 5), 5, "the game's own for another");
        assert_eq!(site_lights(t, 4, 5), 5, "a slot below the answer's offset");
        // another actor in the bomb's memory now: its components are others
        fake::write_u64(actor(0) + layout::COMPONENTS.offset(), components(0) + 8);
        assert_eq!(site_lights(t, node_of(actor(0)) + layout::QUERY_ANSWER, 0), 0);
        lights.frame(&mut |t| {
            published.push(t);
            true
        });
        assert!(published.last().unwrap().is_none(), "the last light done: taken back");
        lights.frame(&mut |_| panic!("nothing lit: nothing done"));
    }
}
