//! The named locations: a function or a datum of the game's by its name, its guest address in this build.
//!
//! The core's `game/sites/sites.toml` (its `[[location]]` tables beside its sites, each with an entry a supported game
//! build) gives the address of each name below; the lift checks every one a build names (a function the lift found, a datum
//! in main's data, a name of this list: builder/crates/sites, `named`) and writes them into `gen/locations.c`, the
//! host's `hos_locations_resolved`. A build that does not name one has 0 for it, and what needs it is off there:
//! [`Location::func`] is `None`, and a datum's reads are refused (nothing below the guest's first megabyte is read). No
//! address of the game's is written in the game side's code for these. (This is the C's `host/game/locations.c` and
//! `locations.def`; docs/dev/reference/hooks.md#named-locations.)
//!
//! The builder reads the list below by its lines (`<ident> = "<name>",`, the ident the name with each dot an
//! underscore): keep one a line.
//!
//! The table is read once, at the first ask; after that each ask is a load.

use guest::GameFn;

macro_rules! locations {
    ($( $(#[$m:meta])* $id:ident = $name:literal, )*) => {
        /// A named location of the game's (host/game/locations.def's lines, in their order).
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[allow(non_camel_case_types)]
        pub enum Location {
            $( $(#[$m])* $id, )*
        }

        impl Location {
            /// Every location, in `locations.def`'s order.
            pub const ALL: &'static [Location] = &[$(Location::$id),*];

            /// Its name as `game/sites/sites.toml`'s `[[location]]` tables write it (`"items.pouchAdd"`).
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self {
                    $(Location::$id => $name,)*
                }
            }
        }
    };
}

locations! {
    // ---- the items (crate::items) ----
    /// The pouch's add (`PouchContent::add`), at whose entry the pouch watch records what is added.
    items_pouchAdd = "items.pouchAdd",
    /// The event function that adds or removes an item (what the Debug tab's give called).
    items_addOrRemove = "items.addOrRemove",
    /// The pouch's count of an item (the manager, a frame, 0, 0).
    items_pouchCount = "items.pouchCount",
    /// The pouch itself.
    items_pouch = "items.pouch",
    /// The pouch's state.
    items_pouchState = "items.pouchState",
    /// The actor database (item names to actors).
    items_actorDb = "items.actorDb",
    /// An actor's info in the database.
    items_actorInfo = "items.actorInfo",
    /// The pouch's manager.
    items_pouchManager = "items.pouchManager",
    /// The script that names why an item was given.
    items_reasonScript = "items.reasonScript",

    // ---- the actors (crate::actors) and Hero (crate::player) ----
    /// The GameActor method the game calls once per actor each frame (the actors.update site's function).
    actors_update = "actors.update",
    /// The request that plays an animation state on an actor (a record: actor, name, slot, speed, cross-fade).
    anim_request = "anim.request",
    /// A slot's animation removed with a cross-fade.
    anim_remove = "anim.remove",
    /// An animation variable set by name: a whole number.
    anim_setInt = "anim.setInt",
    /// The same, a float.
    anim_setFloat = "anim.setFloat",
    /// The same, a boolean.
    anim_setBool = "anim.setBool",
    /// A simple state graph's class.
    anim_graph = "anim.graph",
    /// A composite state graph's class.
    anim_graphParts = "anim.graphParts",
    /// GameActor's vtable: an actor is a GameActor when its first word is this.
    actors_vtable = "actors.vtable",
    /// The character controller's position change.
    actors_cctChangePosition = "actors.cctChangePosition",
    /// The character controller's rotation change.
    actors_cctChangeRotation = "actors.cctChangeRotation",
    /// The character controller's velocity set.
    actors_cctSetVelocity = "actors.cctSetVelocity",
    /// A physics body's velocity set.
    actors_bodySetVelocity = "actors.bodySetVelocity",
    /// A physics body's transform set.
    actors_bodySetTransform = "actors.bodySetTransform",
    /// An actor's damage registration.
    actors_registerDamage = "actors.registerDamage",
    /// The shootable state.
    actors_shootableState = "actors.shootableState",
    /// The behaviour-tree node's verb name.
    actors_bsaVerbName = "actors.bsaVerbName",

    // ---- attaching (crate::attach) ----
    /// The model bind's vtable.
    attach_modelBindVtable = "attach.modelBindVtable",
    /// The model bind's set.
    attach_modelBindSet = "attach.modelBindSet",
    /// The model bind's clear.
    attach_modelBindClear = "attach.modelBindClear",
    /// The hero's set.
    attach_connectionSet = "attach.connectionSet",
    /// The hero's class.
    attach_connectionClass = "attach.connectionClass",

    // ---- the answered queries (crate::queries) ----
    /// The behaviour-tree query "is dead".
    queries_dead = "queries.dead",
    /// The behaviour-tree query "is thrown".
    queries_thrown = "queries.thrown",
    /// The behaviour-tree query "is put away".
    queries_put = "queries.put",

    // ---- pausing and the layers (crate::pause) ----
    /// The game's pause request.
    pause_request = "pause.request",
    /// The game's pause release.
    pause_release = "pause.release",
    /// The pause manager.
    pause_manager = "pause.manager",
    /// A UI layer's visibility set.
    pause_layerSetVisible = "pause.layerSetVisible",
    /// The UI layers' names.
    pause_layerNames = "pause.layerNames",
    /// The UI layers' list.
    pause_layerList = "pause.layerList",

    // ---- the game's state (crate::state) and flags (crate::flags) ----
    /// The event manager.
    state_eventMgr = "state.eventMgr",
    /// The world.
    state_world = "state.world",
    /// The world clock's time.
    state_worldClockTime = "state.worldClockTime",
    /// GameDataMgr's holder, as ReserveBancChange's readers load it.
    flags_manager = "flags.manager",
    /// The game's own Bool setter (GameDataMgr, value, hash).
    flags_setBool = "flags.setBool",
    /// The game's own Enum setter (GameDataMgr, the hash of the value's name, hash): the Bool one's queue, in the Enum
    /// container.
    flags_setEnum = "flags.setEnum",
    /// The game's own Int adder (GameDataMgr, delta, hash): what the game calls with 1 for each bottle given.
    flags_addInt = "flags.addInt",

    // ---- the rewards and the rules (crate::rewards, crate::rules) ----
    /// Where a placement's drop is read.
    rewards_dropRead = "rewards.dropRead",
    /// The life component's apply.
    rules_lifeApply = "rules.lifeApply",
    /// The life component's vtable.
    rules_lifeVtable = "rules.lifeVtable",
    /// The life component's init.
    rules_lifeInit = "rules.lifeInit",
    /// Where a shop's price is read.
    rules_priceRead = "rules.priceRead",
    /// A heal pickup.
    rules_healPickup = "rules.healPickup",
    /// Fall damage.
    rules_fallDamage = "rules.fallDamage",
    /// OneShotPushToEmptyBottle.
    rules_bottlePush = "rules.bottlePush",
    /// A bottle's content.
    rules_bottleContent = "rules.bottleContent",

    // ---- spawning (crate::spawn) ----
    /// The actor manager.
    spawn_actorMgr = "spawn.actorMgr",
    /// The actor system.
    spawn_actorSys = "spawn.actorSys",
    /// The vtable a spawn matches its actor by.
    spawn_matchVtable = "spawn.matchVtable",
    /// An empty text.
    spawn_emptyText = "spawn.emptyText",
    /// The actor create.
    spawn_create = "spawn.create",
    /// A request taken.
    spawn_take = "spawn.take",
    /// A request dropped.
    spawn_drop = "spawn.drop",
    /// The queue's find.
    spawn_queueFind = "spawn.queueFind",
    /// A request freed.
    spawn_requestFree = "spawn.requestFree",
    /// A delete requested.
    spawn_requestDelete = "spawn.requestDelete",
    /// An actor deleted.
    spawn_actorDelete = "spawn.actorDelete",
    /// An actor's matrix set.
    spawn_setMatrix = "spawn.setMatrix",
    /// An actor faded out and deleted.
    spawn_fadeDelete = "spawn.fadeDelete",
    /// A placement's respawn flag set.
    spawn_respawnSet = "spawn.respawnSet",

    // ---- the mods' navmesh queries (crate::nav) ----
    /// The closest point on the navmesh to a position.
    nav_closest = "nav.closest",
    /// The variable holding the navmesh manager.
    nav_manager = "nav.manager",

    // ---- the mods' rays (crate::rays) ----
    /// The ray query's execute.
    rays_execute = "rays.execute",
    /// The ray query's filter init.
    rays_filterInit = "rays.filterInit",
    /// The ray query's vtable.
    rays_queryVtable = "rays.queryVtable",
    /// The ray filter's vtable slot.
    rays_filterVtableSlot = "rays.filterVtableSlot",
    /// The every-hit ray query's constructor.
    rays_allInit = "rays.allInit",
    /// A hit list's vtable.
    rays_hitsVtable = "rays.hitsVtable",
    /// A hit list's clear.
    rays_hitsClear = "rays.hitsClear",
    /// The shape query's constructor.
    shapes_queryInit = "shapes.queryInit",
    /// The shape query's run.
    shapes_execute = "shapes.execute",
    /// A sphere built in a shape query.
    shapes_sphereBuild = "shapes.sphereBuild",
    /// A capsule built in a shape query.
    shapes_capsuleBuild = "shapes.capsuleBuild",
    /// A box built in a shape query.
    shapes_boxBuild = "shapes.boxBuild",
    /// The sphere query class's slot.
    shapes_sphereClassSlot = "shapes.sphereClassSlot",
    /// The capsule query class's slot.
    shapes_capsuleClassSlot = "shapes.capsuleClassSlot",
    /// The box query class's slot.
    shapes_boxClassSlot = "shapes.boxClassSlot",
    /// The sphere query's destructor.
    shapes_sphereFree = "shapes.sphereFree",
    /// The capsule query's destructor.
    shapes_capsuleFree = "shapes.capsuleFree",
    /// The box query's destructor.
    shapes_boxFree = "shapes.boxFree",

    // ---- the player camera's mouse look (crate::camera::mouse) ----
    /// The guest word holding the object the player camera's inputs are in (what it eases to is made from): an input
    /// recording keeps them and a replay holds them to it.
    camera_viewInputs = "camera.viewInputs",

    // ---- the game's thread wrapper and its core cache (host/hos_thread.c reads them, by their names) ----
    /// The entry of the game's thread wrapper: its argument's +0xb0 is the thread's core mask, +0xb8 the thread.
    thread_wrapperEntry = "thread.wrapperEntry",
    /// The TLS slot of the game's core cache, where the trampoline writes the core + 1.
    thread_coreTlsKey = "thread.coreTlsKey",
    /// The slot of the object whose +0x48 is the core cache's TLS slot.
    thread_coreTlsOwner = "thread.coreTlsOwner",

    // ---- the engine's sites' callbacks (crate::engine, and the widescreen mod's access) ----
    /// The time slot.
    time_slot = "time.slot",
    /// The cloth's clock.
    cloth_clock = "cloth.clock",
    /// Widescreen: the shortcut background kept.
    wide_keepShortcutBg = "wide.keepShortcutBg",
    /// Widescreen: the common layout kept.
    wide_keepCommon = "wide.keepCommon",
    /// Widescreen: the event fade kept.
    wide_keepEventFade = "wide.keepEventFade",
    /// Widescreen: the loading fade kept.
    wide_keepLoadingFade = "wide.keepLoadingFade",
    /// Widescreen: the system overlay kept.
    wide_keepSystemOverlay = "wide.keepSystemOverlay",

    // ---- the present and the output preview (host/nvn_native.c reads it, by its name) ----
    /// The slot of the game's framework object (its graphics at +0xd8), whose flag the preview's window swap sets.
    present_framework = "present.framework",

    // ---- the simulated turf (the grass system mod, game/mods/grass) ----
    /// The slot of the scene manager, whose native scene's turf holder has the area's turf resource.
    turf_sceneManager = "turf.sceneManager",
    /// The turf resource's class: a resource is the turf when its first word is this.
    turf_resourceVtable = "turf.resourceVtable",
}

/// How many named locations there are.
pub const COUNT: usize = Location::ALL.len();

impl Location {
    /// Its guest address in this build, 0 when this build names none.
    #[must_use]
    pub fn addr(self) -> u64 {
        #[cfg(any(test, feature = "fake"))]
        {
            fake::get(self)
        }
        #[cfg(not(any(test, feature = "fake")))]
        {
            resolved()[self as usize]
        }
    }

    /// The location as a function of the game's: `None` when this build names none, or has no function there.
    #[must_use]
    pub fn func(self) -> Option<GameFn> {
        let a = self.addr();
        let f = GameFn(a);
        (a != 0 && f.exists()).then_some(f)
    }

    /// The location by its name, `None` for a name `locations.def` has not.
    #[must_use]
    pub fn by_name(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|l| l.name() == name)
    }
}

/// The host's table, read once: one address each, by [`Location`]'s order.
#[cfg(not(any(test, feature = "fake")))]
fn resolved() -> &'static [u64; COUNT] {
    static TABLE: std::sync::OnceLock<[u64; COUNT]> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut out = [0u64; COUNT];
        // (the host's pairs of name and address, as the lift wrote them; a name not ours is another build's)
        for (name, addr) in host_sys::locations::resolved() {
            if let Some(l) = Location::by_name(&name) {
                out[l as usize] = addr;
            }
        }
        out
    })
}

/// Named locations a test sets: each test thread has its own, empty (every location 0) until set.
#[cfg(any(test, feature = "fake"))]
pub mod fake {
    use std::cell::RefCell;

    use super::{COUNT, Location};

    thread_local! {
        static TABLE: RefCell<[u64; COUNT]> = const { RefCell::new([0; COUNT]) };
    }

    pub(super) fn get(at: Location) -> u64 {
        TABLE.with(|t| t.borrow()[at as usize])
    }

    /// Sets a location's address for this test thread.
    pub fn set(at: Location, addr: u64) {
        TABLE.with(|t| t.borrow_mut()[at as usize] = addr);
    }

    /// Every location back to 0 for this test thread.
    pub fn reset() {
        TABLE.with(|t| *t.borrow_mut() = [0; COUNT]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_the_defs_and_unique() {
        assert_eq!(Location::flags_manager.name(), "flags.manager");
        assert_eq!(Location::by_name("spawn.respawnSet"), Some(Location::spawn_respawnSet));
        let mut names: Vec<_> = Location::ALL.iter().map(|l| l.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), COUNT);
        // (the builder checks a build's names against this list by the ident: the name with each dot an underscore)
        for l in Location::ALL {
            assert_eq!(format!("{l:?}"), l.name().replace('.', "_"));
        }
    }

    #[test]
    fn an_unnamed_location_is_zero_and_no_function() {
        fake::reset();
        host_sys::fake::reset();
        assert_eq!(Location::pause_request.addr(), 0);
        assert_eq!(Location::pause_request.func(), None);
        fake::set(Location::pause_request, 0x8100_0000);
        assert_eq!(Location::pause_request.addr(), 0x8100_0000);
        assert_eq!(Location::pause_request.func(), None, "named, but the build has no function there");
        host_sys::fake::add_function(0x8100_0000, |_| host_sys::call::CallResult::default());
        assert_eq!(Location::pause_request.func(), Some(GameFn(0x8100_0000)));
    }
}
