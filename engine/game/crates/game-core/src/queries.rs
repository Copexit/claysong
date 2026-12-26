//! The answers mods give to the game's behaviour-tree queries: a table per query, built whole by the main thread and
//! published with one exchange, read where the query stores its answer. The mod API's `actors.answer` fills it. What
//! was read of each query and how sure it is: docs/dev/reference/actors.md#answers; the queries:
//! [`crate::layout::queries`].
//!
//! The site of each query is an inline table rule just before the query's store of its answer, the generalised form
//! of the bombs' `actors.lights` ([`crate::actors::site_lights`]): with no table, one relaxed load; with one,
//! [`site_answer`] finds the node's actor in it and answers the mod's value, the game's own for every other actor.
//! Never a mod's callback on the game's thread: the mods' functions ran at the frame's serial point, and the table
//! holds what they answered.
//!
//! Not answered, and why (each read): QueryActorLife sets three outputs through shared setters and works its ratio out
//! from the component again, so no one store is its answer; QueryLiftableIsBindState stores false itself but answers
//! true through the shared setter on another path, so one site cannot answer both ways; QueryIsPlayerChild reads a game
//! flag, not its actor.

use std::sync::atomic::{AtomicU32, Ordering};

use game_sites::{MainCell, MainThread};

use crate::actors::{is_game_actor, ptr, publish_rule};
use crate::layout::queries as layout;
use crate::locations::Location;

/// Answers a query takes at once, every mod's together.
pub const ANSWERS_MAX: usize = 256;

/// A query mods can answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Query {
    /// QueryDeathIsDead.
    Dead = 0,
    /// QueryLiftableIsThrownState.
    Thrown = 1,
    /// QueryLiftableIsPutState.
    Put = 2,
}

impl Query {
    /// Every query, in the C's order.
    pub const ALL: [Query; 3] = [Query::Dead, Query::Thrown, Query::Put];

    /// The query's name in the mod API ("isDead").
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Query::Dead => "isDead",
            Query::Thrown => "isThrown",
            Query::Put => "isPutAway",
        }
    }

    /// Its data rule's table.
    #[must_use]
    pub const fn table_name(self) -> &'static str {
        match self {
            Query::Dead => "actors.answers.isDead",
            Query::Thrown => "actors.answers.isThrown",
            Query::Put => "actors.answers.isPutAway",
        }
    }

    /// Its function's named location.
    #[must_use]
    pub const fn location(self) -> Location {
        match self {
            Query::Dead => Location::queries_dead,
            Query::Thrown => Location::queries_thrown,
            Query::Put => Location::queries_put,
        }
    }

    /// Its bit in [`features`].
    #[must_use]
    pub const fn bit(self) -> u32 {
        1 << self as u32
    }

    /// The query of that number (the C's `GAME_QUERY_*`), `None` past the last.
    #[must_use]
    pub fn from_index(i: usize) -> Option<Self> {
        Self::ALL.get(i).copied()
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// The queries this build has (`game_queries_features`): bit [`Query::bit`] each. None but on the build the queries
/// were read from.
#[must_use]
pub fn features() -> u32 {
    if host_sys::info::build_id() != layout::BUILD {
        return 0;
    }
    Query::ALL.iter().filter(|q| q.location().func().is_some()).fold(0, |f, q| f | q.bit())
}

/// Whether this build has the query.
#[must_use]
pub fn has(query: Query) -> bool {
    features() & query.bit() != 0
}

/// One answer: an actor (its address, the host's own) and the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueryAnswer {
    /// The actor's address.
    pub actor: u64,
    /// The answer.
    pub value: bool,
}

/// One answered actor, as the site reads it: exactly the C's `AnswerEntry`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AnswerEntry {
    /// The actor.
    pub actor: u64,
    /// Its components when answered (an actor whose memory holds another later is not answered).
    pub components: u64,
    /// The answer: 0 or 1.
    pub value: u32,
    pad: u32,
}

/// What a query's site met while a table of it was up, since the start (the log's, to say whether a tree asked it of
/// an answered actor at all).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct QueryCounts {
    /// The site run with a table.
    pub reached: u32,
    /// Its node's actor unreadable.
    pub no_actor: u32,
    /// The actor one answered for (its components where they were).
    pub found: u32,
    /// Of those, the mod's answer not the game's.
    pub changed: u32,
}

/// A query's site counts, kept on the game's threads (relaxed).
#[derive(Debug)]
pub struct SiteCounts {
    reached: AtomicU32,
    no_actor: AtomicU32,
    found: AtomicU32,
    changed: AtomicU32,
}

impl SiteCounts {
    /// Every count 0.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            reached: AtomicU32::new(0),
            no_actor: AtomicU32::new(0),
            found: AtomicU32::new(0),
            changed: AtomicU32::new(0),
        }
    }

    fn get(&self) -> QueryCounts {
        QueryCounts {
            reached: self.reached.load(Ordering::Relaxed),
            no_actor: self.no_actor.load(Ordering::Relaxed),
            found: self.found.load(Ordering::Relaxed),
            changed: self.changed.load(Ordering::Relaxed),
        }
    }
}

impl Default for SiteCounts {
    fn default() -> Self {
        Self::new()
    }
}

/// The table a query's site reads: its header and entries exactly the C's `AnswerTable { u32 n, query; AnswerEntry
/// e[]; }` (sorted by actor), with room for every answer, then the query's counts (which only the Rust side reads: the
/// lifted C hands the table back to [`site_answer`] whole).
#[repr(C)]
#[derive(Debug)]
pub struct AnswerTable {
    /// Entries in use.
    pub n: u32,
    /// The query (its number).
    pub query: u32,
    /// The entries (the first `n`).
    pub e: [AnswerEntry; ANSWERS_MAX],
    counts: &'static SiteCounts,
}

const _: () = {
    use core::mem::{offset_of, size_of};
    assert!(size_of::<AnswerEntry>() == 24);
    assert!(offset_of!(AnswerEntry, value) == 16);
    assert!(offset_of!(AnswerTable, query) == 4);
    assert!(offset_of!(AnswerTable, e) == 8);
};

impl AnswerTable {
    /// The entries in use.
    #[must_use]
    pub fn entries(&self) -> &[AnswerEntry] {
        &self.e[..(self.n as usize).min(ANSWERS_MAX)]
    }
}

/// The node's actor, as the queries read it (node +8 -> +8 -> +0x1f0), with bounded reads (`game_query_node_actor`).
#[must_use]
pub fn node_actor(node: u64) -> Option<u64> {
    if node == 0 {
        return None;
    }
    let p = ptr(node, layout::NODE_OWNER)?;
    let p = ptr(p, layout::NODE_OWNER)?;
    ptr(p, layout::OWNER_ACTOR)
}

/// The site of a query (`hos_query_answer`, the inline C's call): `node` the query's node, `answer` the game's; the
/// answer to store. (`longshot-game` exports `hos_query_answer` around this, with the table the lifted code hands it.)
#[must_use]
pub fn site_answer(table: &AnswerTable, node: u64, answer: u32) -> u32 {
    let entries = table.entries();
    if entries.is_empty() {
        return answer;
    }
    let k = table.counts;
    k.reached.fetch_add(1, Ordering::Relaxed);
    let Some(actor) = node_actor(node) else {
        k.no_actor.fetch_add(1, Ordering::Relaxed);
        return answer;
    };
    let lo = entries.partition_point(|e| e.actor < actor);
    // (still the actor it was answered for: its components where they were)
    let same = |e: &&AnswerEntry| e.actor == actor && ptr(actor, layout::ACTOR_COMPONENTS) == Some(e.components);
    let Some(e) = entries.get(lo).filter(same) else { return answer };
    k.found.fetch_add(1, Ordering::Relaxed);
    if e.value != answer {
        k.changed.fetch_add(1, Ordering::Relaxed);
    }
    e.value
}

/// The main thread's answers of one query, to publish nothing when a frame answers as the last did.
pub(crate) struct Answers {
    counts: &'static SiteCounts,
    last: Vec<AnswerEntry>,
    published: bool,
}

impl Answers {
    pub(crate) const fn new(counts: &'static SiteCounts) -> Self {
        Self { counts, last: Vec::new(), published: false }
    }

    /// The answers from now: see [`set`]. `publish` puts a table up (`None`: takes it back) and says whether it did.
    pub(crate) fn set(
        &mut self,
        query: Query,
        answers: &[QueryAnswer],
        publish: &mut dyn FnMut(Option<Box<AnswerTable>>) -> bool,
    ) -> usize {
        let mut made: Vec<AnswerEntry> = Vec::with_capacity(answers.len().min(ANSWERS_MAX));
        for a in answers.iter().take(ANSWERS_MAX) {
            if !is_game_actor(a.actor) {
                continue;
            }
            let Some(components) = ptr(a.actor, layout::ACTOR_COMPONENTS) else { continue };
            // (an actor answered twice: the first answer stands)
            if made.iter().any(|e| e.actor == a.actor) {
                continue;
            }
            made.push(AnswerEntry { actor: a.actor, components, value: u32::from(a.value), pad: 0 });
        }
        made.sort_by_key(|e| e.actor);
        let m = made.len();
        if made == self.last && (m > 0) == self.published {
            return m; // (as published: nothing to do)
        }
        if m == 0 {
            if self.published && !publish(None) {
                return 0;
            }
            self.published = false;
            self.last.clear();
            return 0;
        }
        let mut t = Box::new(AnswerTable {
            n: u32::try_from(m).expect("at most ANSWERS_MAX"),
            query: query as u32,
            e: [AnswerEntry::default(); ANSWERS_MAX],
            counts: self.counts,
        });
        t.e[..m].copy_from_slice(&made);
        if !publish(Some(t)) {
            return 0;
        }
        self.last = made;
        self.published = true;
        m
    }
}

static SITE_COUNTS: [SiteCounts; 3] = [const { SiteCounts::new() }; 3];
static ANSWERS: MainCell<[Answers; 3]> =
    MainCell::new([Answers::new(&SITE_COUNTS[0]), Answers::new(&SITE_COUNTS[1]), Answers::new(&SITE_COUNTS[2])]);

/// The answers to one query from now (`game_queries_set`; main thread, once a frame after the mods' update): each
/// actor's components read now (an actor whose memory holds another later is not answered), at most
/// [`ANSWERS_MAX`]. None: the table taken back (the site one load again). Nothing published or changed when the
/// answers are the ones published already. How many were published (0 when the build lacks the query).
pub fn set(main: &MainThread, query: Query, answers: &[QueryAnswer]) -> usize {
    if !has(query) {
        return 0;
    }
    ANSWERS.borrow(main)[query.index()].set(query, answers, &mut |t| publish_rule(query.table_name(), t))
}

/// What the query's site met while a table of it was up, since the start (`game_queries_counts`). Any thread.
#[must_use]
pub fn counts(query: Query) -> QueryCounts {
    SITE_COUNTS[query.index()].get()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actors::testing::*;
    use host_sys::fake;

    fn node_of(a: u64) -> u64 {
        let (node, p, q) = (MISC + 0x1000, MISC + 0x1100, MISC + 0x1200);
        fake::write_u64(node + 8, p);
        fake::write_u64(p + 8, q);
        fake::write_u64(q + 0x1f0, a);
        node
    }

    #[test]
    fn the_queries_are_this_builds_only() {
        world();
        crate::locations::fake::set(Location::queries_thrown, 0x8e50_0000);
        fake::add_function(0x8e50_0000, |_| host_sys::call::CallResult::default());
        fake::set_build("t", "another");
        assert_eq!(features(), 0);
        fake::set_build("t", layout::BUILD);
        assert_eq!(features(), Query::Thrown.bit());
        assert!(has(Query::Thrown) && !has(Query::Dead));
    }

    #[test]
    fn an_answered_actor_gets_the_mods_answer_and_another_the_games() {
        world();
        put_actor(0, 1);
        put_actor(1, 2);
        let counts: &'static SiteCounts = Box::leak(Box::new(SiteCounts::new()));
        let mut answers = Answers::new(counts);
        let mut tables: Vec<Option<Box<AnswerTable>>> = Vec::new();
        let given = [
            QueryAnswer { actor: actor(1), value: true },
            QueryAnswer { actor: actor(0), value: true },
            QueryAnswer { actor: actor(1), value: false },
            QueryAnswer { actor: MISC, value: true },
        ];
        let n = answers.set(Query::Dead, &given, &mut |t| {
            tables.push(t);
            true
        });
        assert_eq!(n, 2, "the first answer of an actor stands; not a GameActor is left out");
        let t = tables[0].as_deref().unwrap();
        assert_eq!(t.entries().iter().map(|e| (e.actor, e.value)).collect::<Vec<_>>(), [(actor(0), 1), (actor(1), 1)]);
        assert_eq!(site_answer(t, node_of(actor(1)), 0), 1);
        assert_eq!(site_answer(t, node_of(actor(2)), 0), 0, "not answered: the game's own");
        assert_eq!(site_answer(t, MISC + 0x9000, 0), 0, "a node without an actor");
        fake::write_u64(actor(0) + 0x270, components(0) + 8);
        assert_eq!(site_answer(t, node_of(actor(0)), 0), 0, "another actor in its memory");
        assert_eq!(counts.get(), QueryCounts { reached: 4, no_actor: 1, found: 1, changed: 1 });
        // the same answers again: nothing published
        fake::write_u64(actor(0) + 0x270, components(0));
        assert_eq!(answers.set(Query::Dead, &given, &mut |_| panic!("as published")), 2);
        // none: taken back, once
        assert_eq!(
            answers.set(Query::Dead, &[], &mut |t| {
                tables.push(t);
                true
            }),
            0
        );
        assert!(tables.last().unwrap().is_none());
        assert_eq!(answers.set(Query::Dead, &[], &mut |_| panic!("nothing up")), 0);
    }
}
