//! The fake game's world: the game's own records in the stand-in host's guest memory, laid out as `game-core` reads them
//! (`game_core::layout`), so the API's services read the game through the same code they do in the game.
//!
//! What is there: GameDataMgr's flag containers (Bool, Int, Float and String64, hashed as the game hashes a flag's
//! name), which hold the map, Hero's age, a map's load, Hero's life, rupees and facing and every flag a test sets;
//! Hero's actor (his class, his movement pointing back at him, his position), updated each frame of play as his own
//! update tells `game_core::player::seen`; the world's clock (the time of day); the event manager (a cutscene). The host's
//! clock moves on a frame at a time.
//!
//! Every address here is the fake game's own; nothing comes from the game.

use std::collections::HashMap;

use host_sys::call::CallResult;
use std::sync::atomic::{AtomicI64, Ordering};

use game_core::flags::{FlagKind, hash};
use game_core::layout::{actors as la, flags as lf, player as lp, state as ls};
use game_core::locations::{Location, fake as locations};
use serde_json::{Value as J, json};

/// The first address the fake game maps (above the guest's null page).
const BASE: u64 = 0x10_0000_0000;
/// Flags of one kind a fake game holds.
pub const FLAGS: u32 = 1024;
/// A container's table's slots (twice the flags: a probe ends soon).
const SLOTS: u32 = 2 * FLAGS;
/// The places a fake game can have checked.
const BOOL64: u32 = 256;
/// A String64 flag's text: 63 bytes and its NUL.
const TEXT: u64 = 64;
/// Nanoseconds of one frame of the fake game (60 a second).
pub const FRAME_NS: i64 = 16_666_667;
/// A fake vtable's methods, at most (a method the services compare is one of its slots).
const VTABLE: u64 = 0x200;
/// An actor's file name's bytes, its NUL included.
const NAME: u64 = 64;

/// A name as the game keeps it: its bytes and a NUL, [`NAME`] at most.
fn name_bytes(name: &str) -> Vec<u8> {
    let mut b: Vec<u8> = name.bytes().take(NAME as usize - 1).collect();
    b.push(0);
    b
}

/// Floats as the game keeps them, little-endian.
fn floats(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|f| f.to_le_bytes()).collect()
}

/// What the game is doing, as a test sets it (`setState`'s `mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The title screen: no map, no Hero.
    Title,
    /// A map loads.
    Loading,
    /// Hero plays.
    Play,
    /// The game is paused: Hero is there, his update stopped.
    Paused,
    /// A cutscene plays.
    Movie,
}

impl Mode {
    /// The mode of a `GameState`'s name.
    pub fn by_name(s: &str) -> Option<Self> {
        Some(match s {
            "title" => Mode::Title,
            "loading" => Mode::Loading,
            "play" => Mode::Play,
            "paused" => Mode::Paused,
            "movie" => Mode::Movie,
            _ => return None,
        })
    }
}

/// A flag's value as a test sets it.
#[derive(Debug, Clone, PartialEq)]
pub enum FlagValue {
    /// A Bool flag.
    Bool(bool),
    /// An Int flag.
    Int(i32),
    /// A Float flag.
    Float(f32),
    /// A String64 flag (63 bytes at most are kept).
    Text(String),
    /// An enum's value.
    Enum(u32),
    /// An unsigned 32-bit number.
    UInt(u32),
}

/// A spawn request the game took: its record, the actor file asked for, and its place.
#[derive(Debug, Clone)]
struct SpawnAsk {
    request: u64,
    name: String,
    pos: [f32; 3],
    rot: [f32; 9],
}

/// Spawn requests a fake game keeps at once.
const REQUESTS: u64 = 64;

thread_local! {
    /// The spawner's create requests since the game's last update, and the actors its delete was asked for.
    static SPAWN_ASKS: std::cell::RefCell<Vec<SpawnAsk>> = const { std::cell::RefCell::new(Vec::new()) };
    static SPAWN_DELETES: std::cell::RefCell<Vec<u64>> = const { std::cell::RefCell::new(Vec::new()) };
    /// The actor files whose create requests the game refuses (`game.refuseSpawn`), and the next request's number.
    static SPAWN_REFUSE: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    static SPAWN_NEXT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The game's Bool setter's calls (`flags.setBool`, which queues the value for the game's next update): each flag's
    /// hash and value, made at the end of the frame.
    static BOOL_SETS: std::cell::RefCell<Vec<(u32, bool)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// One of GameDataMgr's containers, as the fake game made it.
#[derive(Debug, Clone)]
struct Container {
    kind: FlagKind,
    head: u64,
    entries: u64,
    table: u64,
    /// A String64's texts: [`TEXT`] bytes each, by entry.
    texts: u64,
    count: u32,
    /// Each flag's entry, by its hash.
    index: HashMap<u32, u32>,
}

/// A save slot's copy of the game's flags (what the game's save file holds of them): their memory, and the fake
/// game's own records of them.
#[derive(Debug, Clone)]
struct Saved {
    mem: Vec<(u64, Vec<u8>)>,
    containers: Vec<Container>,
    bool64_used: u32,
}

/// The fake game's records.
#[derive(Debug)]
pub struct World {
    next: u64,
    containers: Vec<Container>,
    hero: u64,
    clock_record: u64,
    events: u64,
    /// What the game is doing.
    pub mode: Mode,
    /// Hero is in the game (play, paused, a cutscene).
    pub hero_here: bool,
    /// Hero's position, metres.
    pub position: [f32; 3],
    /// The frames stepped.
    pub frame: u64,
    /// The game's nanoseconds since its start: each frame's dt added, as the host's clock is (`game.time`).
    pub ns: i64,
    /// GameDataMgr's Bool64bitKey entries (the places checked, by their placement's id), and how many are used.
    bool64: u64,
    bool64_used: u32,
    /// The actors a test placed, by its key, in the order placed.
    actors: Vec<(String, Actor)>,
    /// The next actor's serial (the game's own number for an actor, never reused).
    serial: u32,
    /// The writes the game made to the actors (`game.actorWrites`): each its key and the fields written.
    pub actor_writes: Vec<serde_json::Value>,
    /// The damage rules' table last seen, and how many tables the game was given (`game.rulesPublished`).
    life_table: usize,
    pub rules_published: u32,
    /// Hero's life component.
    hero_life: u64,
    /// Hero's skeleton, and whether his last update was skipped.
    hero_skeleton: u64,
    hero_held: bool,
    /// Hero's animation controller.
    hero_controller: u64,
    /// The actor links' ids handed out.
    hero_ids: u32,
    /// The actors' ids handed out (the engine's, in their handles).
    actor_ids: u32,
    /// The ModelBind component's class (`attach.modelBindVtable`).
    model_bind_class: u64,
    /// What the spawner made (`game.spawned`): each its actor's key of the test's, its file, and why it ended
    /// (`None`: live).
    pub spawns: Vec<(String, String, Option<&'static str>)>,
    /// The texts a test showed, waiting for the game's update; opened, waiting for their set-text; and shown.
    texts_waiting: Vec<String>,
    texts_opened: Vec<(String, u64)>,
    pub texts: Vec<serde_json::Value>,
    /// The pause manager's entries and the HUD's layer.
    pause_entries: u64,
    hud_layer: u64,
    /// The stack Hero's update calls the game on.
    hero_sp: u64,
    /// The time played, as the play clock counts it.
    play_ns: i64,
    /// Scratch for the pouch's site calls (the name's pointer, a name).
    cell: u64,
    /// Each save slot's flags, as the game saved them.
    saves: HashMap<i32, Saved>,
    /// The slot the playthrough is in.
    pub slot: Option<i32>,
    /// The map played before the title screen.
    title_from: String,
    /// The pickups a test made, added at the game's next update: each its item, count and reason.
    pickups: Vec<(String, i32, game_core::items::Reason)>,
}

/// An actor a test placed, in the game's memory.
#[derive(Debug, Clone)]
pub struct Actor {
    /// The GameActor.
    pub address: u64,
    components: u64,
    /// Its life component's parameters (0: none).
    life: u64,
    max: u64,
    /// In the map: updated each frame of play.
    pub here: bool,
    /// Its model's skeleton (three bones: Root, Spine_2, Head), whose local transforms the pose site writes.
    skeleton: u64,
    /// Its last update was skipped: a mod held it (`actors.freeze`).
    held: bool,
    /// Its animation controller.
    controller: u64,
}

/// What a test gives of an actor (`setActor`'s spec): each field left out is kept (or its default, for a new one).
#[derive(Debug, Clone, Default)]
pub struct ActorSpec {
    /// Its life parameters' name ("Enemy_Octorok"): the life component's resource.
    pub type_name: Option<String>,
    /// Its actor file's name.
    pub file: Option<String>,
    /// Its life (`Some(None)`: none).
    pub life: Option<Option<i32>>,
    /// Its most life (`Some(None)`: none).
    pub max_life: Option<Option<i32>>,
    /// Its position, metres.
    pub position: Option<[f32; 3]>,
    /// Its rotation: yaw, pitch and roll, degrees.
    pub rotation: Option<[f64; 3]>,
    /// Its scale.
    pub scale: Option<[f32; 3]>,
    /// Shown (`Some(None)`: it has no model).
    pub visible: Option<Option<bool>>,
    /// It has a character controller (moved, turned and pushed by the game's methods); a new actor has one unless
    /// `Some(false)`.
    pub movable: Option<bool>,
    /// It has a main rigid body (an actor without a character controller is moved through it).
    pub body: Option<bool>,
    /// Its main rigid body's linear velocity, metres a second.
    pub velocity: Option<[f32; 3]>,
    /// What it is doing as a liftable (`"free"`, `"carried"`...: the schema's LiftState); a liftable from then on.
    pub lift: Option<game_core::actors::Lift>,
    /// The velocity it was last thrown with.
    pub thrown_velocity: Option<[f32; 3]>,
}

/// Hero's id among the engine's actors.
const HERO_ACTOR_ID: u32 = 1;

/// A bind the game made: the bone, the bind type and the offset's translation.
type Bind = (String, u32, [f32; 3]);

thread_local! {
    /// The model binds the game made (`attach.modelBindSet`), by the ModelBind component: the bone, the bind type and
    /// the offset's translation, as the request named them; and the components a clear emptied, in order.
    static BINDS: std::cell::RefCell<HashMap<u64, Bind>> = std::cell::RefCell::new(HashMap::new());
    static UNBOUND: std::cell::RefCell<Vec<(u64, u32)>> = const { std::cell::RefCell::new(Vec::new()) };
    /// The animation controllers' time in each slot (the sum of its speeds over the updates that played it), by
    /// controller and slot; the variables the game was asked to set, by controller; and the pool of names' texts.
    static PHASE: std::cell::RefCell<HashMap<(u64, u32), f32>> = std::cell::RefCell::new(HashMap::new());
    static VARS: std::cell::RefCell<HashMap<u64, Vec<(String, serde_json::Value)>>> = std::cell::RefCell::new(HashMap::new());
    static ANIM_POOL: std::cell::Cell<(u64, u64)> = const { std::cell::Cell::new((0, 0)) };
    /// The pouch's counts by item name (this thread's fake game).
    static POUCH: std::cell::RefCell<HashMap<String, i32>> = std::cell::RefCell::new(HashMap::new());
}

fn held(name: &str) -> i32 {
    POUCH.with_borrow(|p| p.get(name).copied().unwrap_or(0))
}

fn read_u64(at: u64) -> u64 {
    let b = host_sys::fake::read(at, 8);
    u64::from_le_bytes(b.try_into().unwrap_or_default())
}

/// A spawn's actor file name, from its text.
fn spawn_text(at: u64) -> String {
    let b = host_sys::fake::read(at, 64);
    let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..n]).into_owned()
}

/// A NUL-ended text in the fake game's memory.
fn mem_text(at: u64) -> String {
    let b = host_sys::fake::read(at, game_core::layout::items::POUCH_NAME_MAX);
    let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..n]).into_owned()
}

/// The pouch's add (`delta` > 0, its sites hit: x1 the cell holding the name's pointer, w3 the count, w4 the game's
/// reason) or remove (down to none).
fn pouch_add(cell: u64, text: u64, name: &str, delta: i32, reason: game_core::items::Reason) {
    let n = held(name);
    POUCH.with_borrow_mut(|p| p.insert(name.to_owned(), (n + delta).clamp(0, game_core::layout::items::COUNT_MAX)));
    if delta <= 0 {
        return;
    }
    host_sys::fake::write_u64(cell, text);
    let mut c = host_sys::Ctx::zeroed();
    c.x[1] = cell;
    c.x[3] = u64::from(delta as u32);
    c.x[4] = u64::from(reason.game_value().unwrap_or(0));
    if let Some(s) = game_sites::SiteId::by_name("items.pouchAdd") {
        game_sites::chain::fake_hit(s, &mut c);
    }
    let mut c = host_sys::Ctx::zeroed();
    c.x[0] = 1;
    if let Some(s) = game_sites::SiteId::by_name("items.pouchAdded") {
        game_sites::chain::fake_hit(s, &mut c);
    }
}

/// Each new world's clock starts here, a day later than the one before in this process: game-core keeps Hero's last update
/// in a global, which must never read as recent in a new world.
static CLOCK: AtomicI64 = AtomicI64::new(1_000_000_000_000);

impl World {
    /// A new world on this thread's stand-in host (emptied first): the title screen, the game's flags made.
    pub fn new() -> Self {
        host_sys::fake::reset();
        locations::reset();
        BOOL_SETS.with_borrow_mut(Vec::clear);
        SPAWN_ASKS.with_borrow_mut(Vec::clear);
        SPAWN_DELETES.with_borrow_mut(Vec::clear);
        SPAWN_REFUSE.with_borrow_mut(Vec::clear);
        SPAWN_NEXT.set(0);
        game_core::spawn::fake_reset();
        // (game-core keeps Hero's tokens and pieces of heart in globals: none counted yet in a new world)
        game_core::player::progress(None, None);
        game_core::texts::fake_reset();
        let start = CLOCK.fetch_add(86_400_000_000_000, Ordering::Relaxed);
        host_sys::fake::set_now(start);
        // (each read of the clock moves it on a microsecond: a script that never returns reaches its deadline, as the
        // CPU time it spends would take it there in the game)
        host_sys::fake::set_tick(1_000);
        // (the game's start, as claysong/time's gameStarted() gives it: a fixed one, as the fake game has always had)
        api::services::time::set_game_started(1_700_000_000);
        let mut w = World {
            next: BASE,
            containers: Vec::new(),
            hero: 0,
            clock_record: 0,
            events: 0,
            mode: Mode::Title,
            hero_here: false,
            position: [0.0; 3],
            frame: 0,
            ns: 0,
            actors: Vec::new(),
            serial: 1,
            actor_writes: Vec::new(),
            bool64: 0,
            bool64_used: 0,
            cell: 0,
            hero_life: 0,
            hero_skeleton: 0,
            hero_controller: 0,
            hero_held: false,
            hero_ids: 0,
            actor_ids: 1000,
            model_bind_class: 0,
            hero_sp: 0,
            pause_entries: 0,
            texts_waiting: Vec::new(),
            texts_opened: Vec::new(),
            texts: Vec::new(),
            hud_layer: 0,
            spawns: Vec::new(),
            play_ns: 0,
            life_table: 0,
            rules_published: 0,
            pickups: Vec::new(),
            saves: HashMap::new(),
            slot: None,
            title_from: String::new(),
        };
        // (every hook site of the game's build placed, so a feature is here when the fake game has what it reads)
        host_sys::fake::set_build("fake", game_core::layout::queries::BUILD);
        w.make_flags();
        w.make_hero();
        w.make_clock();
        w.make_events();
        w.make_items();
        super::net::Net::start();
        w.set_mode(Mode::Title);
        w
    }

    /// `len` bytes of zeroed guest memory at an address of the fake game's own (page aligned, a page apart).
    fn alloc(&mut self, len: u64) -> u64 {
        let at = self.next;
        let len = len.max(8).next_multiple_of(0x1000);
        host_sys::fake::map(at, usize::try_from(len).unwrap_or(usize::MAX));
        self.next = at + len + 0x1000;
        at
    }

    /// A pointer-sized global of the game's, named by `loc`, holding `value`.
    fn global(&mut self, loc: Location, value: u64) {
        let at = self.alloc(8);
        host_sys::fake::write_u64(at, value);
        locations::set(loc, at);
    }

    /// A fake function's address for `loc` (a method a service compares, never called).
    fn method(&mut self, loc: Location) -> u64 {
        let at = self.alloc(8);
        locations::set(loc, at);
        at
    }

    fn make_flags(&mut self) {
        let mgr = self.alloc(lf::BOOL64_AT + 16);
        // (the global holds a holder, the holder the manager: game_core::flags::GameData::current)
        let holder = self.alloc(8);
        host_sys::fake::write_u64(holder, mgr);
        self.global(Location::flags_manager, holder);
        self.make_bool64(mgr);
        for kind in [FlagKind::Bool, FlagKind::Int, FlagKind::Float, FlagKind::Enum, FlagKind::Text, FlagKind::UInt] {
            let c = kind.container();
            let entries = self.alloc(u64::from(FLAGS) * c.stride);
            let table = self.alloc(u64::from(SLOTS) * lf::SLOT_SIZE);
            let texts = if kind == FlagKind::Text { self.alloc(u64::from(FLAGS) * TEXT) } else { 0 };
            let head = mgr + c.at;
            host_sys::fake::write_u64(head + lf::HEADER_ENTRIES.offset(), entries);
            host_sys::fake::write_u64(head + lf::HEADER_TABLE.offset(), table);
            host_sys::fake::write_u32(head + lf::HEADER_SIZE.offset(), SLOTS);
            host_sys::fake::write_u32(head + lf::HEADER_COUNT.offset(), 0);
            self.containers.push(Container { kind, head, entries, table, texts, count: 0, index: HashMap::new() });
        }
    }

    /// A function of the game's for `loc` that does nothing: what tells a feature the game has it.
    fn function(&mut self, loc: Location) {
        let at = self.alloc(8);
        host_sys::fake::add_function(at, |_| host_sys::call::CallResult::default());
        locations::set(loc, at);
    }

    /// The Bool64bitKey container: a fixed number of entries (a size that changes reads as a save loaded), unused
    /// ones with no id.
    fn make_bool64(&mut self, mgr: u64) {
        let entries = self.alloc(u64::from(BOOL64) * lf::BOOL64_STRIDE);
        host_sys::fake::write_u32(mgr + lf::BOOL64_AT, BOOL64);
        host_sys::fake::write_u64(mgr + lf::BOOL64_AT + 8, entries);
        self.bool64 = entries;
    }

    /// A place checked (a chest opened, a heart taken): its placement's Bool64bitKey flag set, as the game sets it;
    /// `resets` a flag the game clears by itself. `false` when the container is full.
    pub fn check_place(&mut self, id: u64, resets: bool) -> bool {
        let stride = lf::BOOL64_STRIDE;
        let mut at = None;
        for i in 0..self.bool64_used {
            let e = self.bool64 + u64::from(i) * stride;
            let b = host_sys::fake::read(e + lf::BOOL64_ID, 8);
            if u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]) == id {
                at = Some(e);
            }
        }
        let e = match at {
            Some(e) => e,
            None if self.bool64_used < BOOL64 => {
                let e = self.bool64 + u64::from(self.bool64_used) * stride;
                self.bool64_used += 1;
                host_sys::fake::write_u64(e + lf::BOOL64_ID, id);
                e
            }
            None => return false,
        };
        host_sys::fake::write(e + game_core::layout::items::BOOL64_RESETS as u64, &[u8::from(resets)]);
        host_sys::fake::write(e + lf::BOOL64_VALUE, &[1]);
        true
    }

    fn make_hero(&mut self) {
        // (the animations' memory: a region of its own, mapped with the world's first record)
        host_sys::fake::map(ANIM_BASE, 0x40_0000);
        ANIM_MEM.set(ANIM_BASE);
        // (his class's vtable, his components, his movement pointing back at him: game_core::player::is_hero; GameActor's
        // update, which the actors' list is made from, and the life apply, by which an actor's life is read)
        let vtable = self.alloc(VTABLE);
        locations::set(Location::actors_vtable, vtable);
        self.function(Location::actors_update);
        self.function(Location::rules_lifeApply);
        // (a character controller's methods: what moves, turns and pushes an actor, compared at its vtable's slots)
        self.function(Location::actors_cctChangePosition);
        self.function(Location::actors_cctChangeRotation);
        self.function(Location::actors_cctSetVelocity);
        self.function(Location::actors_bodySetVelocity);
        // (the placements' drop reader, after which the rewards' sites write a reward's item)
        self.function(Location::rewards_dropRead);
        // (the behaviour trees' queries the mods may answer: their sites read the answers' tables)
        for q in game_core::queries::Query::ALL {
            self.function(q.location());
        }
        // (the game's Bool setter: the value queued for its next update, made at the frame's end)
        let set_bool = self.alloc(8);
        host_sys::fake::add_function(set_bool, |a| {
            if let Ok(hash) = u32::try_from(a[2]) {
                BOOL_SETS.with_borrow_mut(|q| q.push((hash, a[1] & 1 != 0)));
            }
            host_sys::call::CallResult::default()
        });
        locations::set(Location::flags_setBool, set_bool);
        let hero = self.alloc(0x1000);
        let components = self.alloc(0x400);
        let movement = self.alloc(0x100);
        host_sys::fake::write_u64(hero + lp::COMPONENTS.offset(), components);
        host_sys::fake::write_u64(components + lp::COMPONENTS_MOVEMENT.offset(), movement);
        host_sys::fake::write_u64(movement + lp::MOVEMENT_ACTOR.offset(), hero);
        self.hero = hero;
        // (a live GameActor as the engine's handles name him, as any actor: his id, his state, his handle object)
        {
            use game_core::layout::attach as lt;
            let handle = self.alloc(0x100);
            host_sys::fake::write_u32(hero + lt::ACTOR_ID.offset(), HERO_ACTOR_ID);
            host_sys::fake::write_u32(hero + lt::ACTOR_STATE.offset(), 4);
            host_sys::fake::write_u64(hero + lt::ACTOR_HANDLE.offset(), handle);
            host_sys::fake::write_u64(handle + lt::HANDLE_ACTOR.offset(), hero);
            host_sys::fake::write_u32(handle + lt::HANDLE_ID.offset(), HERO_ACTOR_ID);
        }
        // (his life component: the life components' class, its resource named "Player", its life and maximum
        // parameters, which the game keeps in step with his save's flags)
        let lc = self.alloc(la::LIFE_MAX.offset() + 8);
        let resource = self.alloc(la::RESOURCE_NAME + la::RESOURCE_NAME_SIZE as u64);
        let class = self.method(Location::rules_lifeVtable);
        host_sys::fake::write_u64(lc, class);
        host_sys::fake::write(resource + la::RESOURCE_NAME, b"Player\0");
        host_sys::fake::write_u64(lc + la::LIFE_RESOURCE.offset(), resource);
        let (life, max) = (self.alloc(0x10), self.alloc(0x10));
        host_sys::fake::write_u64(lc + la::LIFE_CURRENT.offset(), life);
        host_sys::fake::write_u64(lc + la::LIFE_MAX.offset(), max);
        host_sys::fake::write_u64(lc + game_core::layout::rules::LIFE_ACTOR.offset(), hero);
        self.hero_life = lc;
        self.hero_skeleton = self.make_skeleton(components);
        let components = read_u64(hero + lp::COMPONENTS.offset());
        host_sys::fake::write_u64(components + la::LIFE_COMPONENT.offset(), lc);
        self.hero_controller = self.make_controller(components);
    }

    /// A hit as the game deals it where it writes a life (the site rules.lifeHit, played): the hit the game would
    /// make, through the rules the game was given (the table "rules.life", when one is published), the life written at
    /// most the maximum and at least 0. `component` is the life component; `from_player` whether Hero dealt it. The
    /// life written.
    fn hit_life(component: u64, old: i32, max: Option<i32>, hit: i32, from_player: bool) -> i32 {
        use game_core::layout::rules as lr;
        host_sys::fake::write(component + lr::LIFE_FROM_PLAYER.offset(), &[u8::from(from_player)]);
        let next = (old - hit).max(0);
        let at = read_u64(component + lr::LIFE_CURRENT.offset()) + lr::PARAM_VALUE_AT;
        let to_u = |n: i32| u32::try_from(n.max(0)).unwrap_or(0);
        let ruled = game_sites::rules::TableId::by_name("rules.life").and_then(|id| {
            game_sites::rules::with_published::<game_core::rules::LifeTable, _>(id, |t| {
                t.map(|t| game_core::rules::life(t, component, at, to_u(old), to_u(next), to_u(hit)))
            })
        });
        let life = ruled.map_or(next, |l| i32::try_from(l).unwrap_or(i32::MAX));
        max.map_or(life, |m| life.min(m)).max(0)
    }

    /// Who dealt the next hit, as the game's life component records it: its last attacker hero names `source` (the
    /// key of what hit, `None` nothing), and that actor's creator connection names `owner` (who threw it; `None`: none, a
    /// blow by the source itself). Each an actor hero to the actor's handle, as the game's links are.
    pub fn hit_by(&mut self, component: u64, source: Option<&str>, owner: Option<&str>) {
        use game_core::layout::rules as lr;
        let src = source.and_then(|k| self.actor(k)).map(|a| a.address);
        let own = owner.and_then(|k| self.actor(k)).map(|a| a.address);
        self.hero_to(component + lr::LIFE_ATTACKER_AT, src);
        if let Some(s) = src {
            self.hero_to(s + lr::ACTOR_CREATOR_AT, own.filter(|o| *o != s));
        }
    }

    /// An actor hero at `at` naming `actor` (`None`: empty): a handle of its own, id and actor, as the game's.
    fn hero_to(&mut self, at: u64, actor: Option<u64>) {
        use game_core::layout::rules as lr;
        let Some(actor) = actor else {
            host_sys::fake::write_u32(at + lr::CONNECTION_ID.offset(), u32::MAX);
            return;
        };
        self.hero_ids += 1;
        let id = self.hero_ids;
        let handle = self.alloc(lr::HANDLE_ID.offset() + 8);
        host_sys::fake::write_u64(handle + lr::HANDLE_ACTOR.offset(), actor);
        host_sys::fake::write_u32(handle + lr::HANDLE_ID.offset(), id);
        host_sys::fake::write_u64(at + lr::CONNECTION_HANDLE.offset(), handle);
        host_sys::fake::write_u32(at + lr::CONNECTION_ID.offset(), id);
    }

    /// Hero's life component.
    pub fn hero_life(&self) -> u64 {
        self.hero_life
    }

    /// An actor's life component, `None` when it has none.
    pub fn life_component_of(&self, key: &str) -> Option<u64> {
        let a = self.actor(key)?.clone();
        Some(self.life_of(&a))
    }

    /// Hero hit (`game.damage`): his life lowered as the game lowers it, through the rules. His life before and
    /// after, `None` when he has none.
    pub fn damage_hero(&mut self, hit: i32, from_player: bool) -> Option<(i32, i32)> {
        let old = i32::try_from(self.number(Self::LIFE)?).ok()?;
        let max = self.number(Self::MAX_LIFE).and_then(|m| i32::try_from(m).ok());
        let lc = self.hero_life;
        // (the component's parameters as his flags have them)
        host_sys::fake::write(read_u64(lc + la::LIFE_CURRENT.offset()) + 8, &old.to_le_bytes());
        host_sys::fake::write(read_u64(lc + la::LIFE_MAX.offset()) + 8, &max.unwrap_or(old).to_le_bytes());
        let life = Self::hit_life(lc, old, max, hit, from_player);
        self.set_number(Self::LIFE, i64::from(life));
        Some((old, life))
    }

    /// An actor hit (`game.damage({ target })`), as [`World::damage_hero`]. `None` when it has no life.
    pub fn damage_actor(&mut self, key: &str, hit: i32, from_player: bool) -> Option<(i32, i32)> {
        let old = self.actor_life(key)?;
        let a = self.actor(key)?.clone();
        let lc = self.life_of(&a);
        let mp = read_u64(lc + la::LIFE_MAX.offset());
        let max = (mp != 0).then(|| {
            let b = host_sys::fake::read(mp + 8, 4);
            i32::from_le_bytes([b[0], b[1], b[2], b[3]])
        });
        let life = Self::hit_life(lc, old, max, hit, from_player);
        self.set_actor(key, &ActorSpec { life: Some(Some(life)), ..ActorSpec::default() });
        Some((old, life))
    }

    fn make_clock(&mut self) {
        // (the world's clock, as QueryWorldGetCurrentTime reads it: game_core::state::hours)
        let world = self.alloc(ls::WORLD_CLOCK.offset() + 8);
        let holder = self.alloc(8);
        host_sys::fake::write_u64(holder, world);
        self.global(Location::state_world, holder);
        let clock = self.alloc(ls::CLOCK_RECORD.offset() + 8);
        let vtable = self.alloc(VTABLE);
        let time = self.method(Location::state_worldClockTime);
        host_sys::fake::write_u64(world + ls::WORLD_CLOCK.offset(), clock);
        host_sys::fake::write_u64(clock + ls::CLOCK_VTABLE.offset(), vtable);
        host_sys::fake::write_u64(vtable + ls::CLOCK_TIME_METHOD.offset(), time);
        let record = self.alloc(0x100);
        host_sys::fake::write_u64(clock + ls::CLOCK_RECORD.offset(), record);
        self.clock_record = record;
    }

    fn make_events(&mut self) {
        let events = self.alloc(ls::EVENTMGR_EVENT.offset() + 8);
        let holder = self.alloc(8);
        host_sys::fake::write_u64(holder, events);
        self.global(Location::state_eventMgr, holder);
        self.events = events;
    }

    /// The pouch: its slots (non-null singletons, as `game_core::items::pouch_change` checks them), the pouch's count and the
    /// event action that adds or removes a content as fake functions over `POUCH`, and a guest stack for the calls.
    /// An add hits the items.pouchAdd and items.pouchAdded sites, as the game's add does. (The pouch is recorded at
    /// game-core's game-call boundary: its counts by name, not the game's pouch in memory.)
    fn make_items(&mut self) {
        POUCH.with_borrow_mut(HashMap::clear);
        for loc in [Location::items_pouch, Location::items_pouchState] {
            let inner = self.alloc(8);
            host_sys::fake::write_u64(inner, inner);
            self.global(loc, inner);
        }
        for loc in [Location::items_actorDb, Location::items_actorInfo, Location::items_pouchManager] {
            let thing = self.alloc(8);
            self.global(loc, thing);
        }
        let script = self.alloc(8);
        host_sys::fake::write(script, b"Script\0");
        locations::set(Location::items_reasonScript, script);
        self.function(Location::items_pouchAdd);
        let cell = self.alloc(0x1000);
        let count = self.alloc(8);
        host_sys::fake::add_function(count, |a| {
            let name = mem_text(read_u64(a[1]));
            host_sys::call::CallResult { x0: u64::from(held(&name) as u32), ..Default::default() }
        });
        locations::set(Location::items_pouchCount, count);
        let change = self.alloc(8);
        host_sys::fake::add_function(change, move |a| {
            use game_core::layout::items as li;
            let event = a[0];
            let name = mem_text(event + li::EVENT_NAME);
            let delta = read_u64(event + li::EVENT_DELTA.offset()) as u32 as i32;
            pouch_add(cell, event + li::EVENT_NAME, &name, delta, game_core::items::Reason::Script);
            let s = event + li::EVENT_STATUS.offset();
            host_sys::fake::write_u32(s, (li::STATUS_DONE as u32) << li::EVENT_STATUS_SHIFT);
            host_sys::call::CallResult::default()
        });
        locations::set(Location::items_addOrRemove, change);
        self.cell = cell;
        let stack = self.alloc(0x10000);
        host_sys::fake::set_own_sp(Some(stack + 0x10000 - 0x100));
        // (Hero's update calls the game on a stack of its own)
        let hero_stack = self.alloc(0x10000);
        self.hero_sp = hero_stack + 0x10000 - 0x100;
        self.make_spawn();
        self.make_pause();
        self.make_attach();
        self.make_anim();
    }

    /// The game's model bind (`actors.attach`): the ModelBind class, the hero setter, the bind's set and clear, as
    /// fake functions recorded at game-core's call boundary (the request's hero copied into the component, as the game's set
    /// does; the bone, the type and the offset kept for `game.attached`).
    fn make_attach(&mut self) {
        use game_core::layout::attach as lt;
        BINDS.with_borrow_mut(HashMap::clear);
        UNBOUND.with_borrow_mut(Vec::clear);
        self.model_bind_class = self.method(Location::attach_modelBindVtable);
        let connection_set = self.alloc(8);
        host_sys::fake::add_function(connection_set, |a| {
            let (hero, actor) = (a[0], a[1]);
            host_sys::fake::write_u64(hero + lt::CONNECTION_HANDLE as u64, read_u64(actor + lt::ACTOR_HANDLE.offset()));
            host_sys::fake::write(hero + lt::CONNECTION_ID.offset(), &host_sys::fake::read(actor + lt::ACTOR_ID.offset(), 4));
            host_sys::call::CallResult { x0: 1, ..Default::default() }
        });
        locations::set(Location::attach_connectionSet, connection_set);
        let set = self.alloc(8);
        host_sys::fake::add_function(set, |a| {
            let (mb, req) = (a[0], a[1]);
            let hero = read_u64(req + lt::REQ_CONNECTION as u64);
            host_sys::fake::write(
                mb + lt::MODELBIND_HANDLE.offset(),
                &host_sys::fake::read(hero + lt::CONNECTION_HANDLE as u64, 8),
            );
            host_sys::fake::write(
                mb + lt::MODELBIND_ID.offset(),
                &host_sys::fake::read(hero + lt::CONNECTION_ID.offset(), 4),
            );
            let bone = mem_text(read_u64(req + lt::REQ_BONE as u64));
            let ty =
                u32::from_le_bytes(host_sys::fake::read(req + lt::REQ_TYPE as u64, 4).try_into().unwrap_or_default());
            let f = |i: u64| {
                f32::from_le_bytes(
                    host_sys::fake::read(req + lt::REQ_OFFSET as u64 + 4 * i, 4).try_into().unwrap_or_default(),
                )
            };
            BINDS.with_borrow_mut(|b| b.insert(mb, (bone, ty, [f(3), f(7), f(11)])));
            host_sys::call::CallResult::default()
        });
        locations::set(Location::attach_modelBindSet, set);
        let clear = self.alloc(8);
        host_sys::fake::add_function(clear, |a| {
            let mb = a[0];
            let parent = u32::from_le_bytes(
                host_sys::fake::read(mb + lt::MODELBIND_ID.offset(), 4).try_into().unwrap_or_default(),
            );
            host_sys::fake::write_u32(mb + lt::MODELBIND_ID.offset(), u32::MAX);
            UNBOUND.with_borrow_mut(|u| u.push((mb, parent)));
            host_sys::call::CallResult::default()
        });
        locations::set(Location::attach_modelBindClear, clear);
    }

    /// An actor's ModelBind component.
    fn model_bind_of(a: &Actor) -> u64 {
        read_u64(a.components + game_core::layout::attach::MODELBIND.offset())
    }

    /// The game holds the actor bound itself (`game.holdActor`): its ModelBind names a parent of the game's.
    pub fn hold_actor(&mut self, key: &str) -> bool {
        let Some(a) = self.actor(key) else { return false };
        host_sys::fake::write_u32(Self::model_bind_of(a) + game_core::layout::attach::MODELBIND_ID.offset(), 1);
        true
    }

    /// `game.attached`: the binds the game has now, and those cleared, by the test's actor keys.
    pub fn attached(&self) -> J {
        use game_core::layout::attach as lt;
        const MODES: [&str; 6] = ["follow", "upright", "position", "modelTurn", "scaled", "positionScaled"];
        // (Hero himself is named by the test's actor of type Player, the one it gave for him, else "Player")
        let player_key = || {
            self.actors
                .iter()
                .find(|(_, a)| {
                    let lc = self.life_of(a);
                    lc != 0 && mem_text(read_u64(lc + la::LIFE_RESOURCE.offset()) + la::RESOURCE_NAME) == "Player"
                })
                .map_or_else(|| "Player".to_owned(), |(k, _)| k.clone())
        };
        let key_of_id = |id: u32| {
            if id == HERO_ACTOR_ID {
                return Some(player_key());
            }
            self.actors
                .iter()
                .find(|(_, a)| host_sys::fake::read(a.address + lt::ACTOR_ID.offset(), 4) == id.to_le_bytes())
                .map(|(k, _)| k.clone())
        };
        let key_of_mb =
            |mb: u64| self.actors.iter().find(|(_, a)| Self::model_bind_of(a) == mb).map(|(k, _)| k.clone());
        let mode = |t: u32| {
            game_core::attach::AttachMode::ALL.iter().position(|m| m.game_value() == t).map_or("follow", |i| MODES[i])
        };
        let mut live = Vec::new();
        for (key, a) in &self.actors {
            let mb = Self::model_bind_of(a);
            let id = u32::from_le_bytes(
                host_sys::fake::read(mb + lt::MODELBIND_ID.offset(), 4).try_into().unwrap_or_default(),
            );
            let Some((bone, ty, off)) = BINDS.with_borrow(|b| b.get(&mb).cloned()) else { continue };
            if id == u32::MAX {
                continue;
            }
            live.push(json!({ "child": key, "parent": key_of_id(id), "bone": bone, "mode": mode(ty),
                "offset": { "x": off[0], "y": off[1], "z": off[2] }, "state": "made" }));
        }
        let ended: Vec<J> = UNBOUND.with_borrow(|u| {
            u.iter()
                .map(|(mb, parent)| {
                    let bone = BINDS.with_borrow(|b| b.get(mb).map(|x| x.0.clone()));
                    json!({ "child": key_of_mb(*mb), "parent": key_of_id(*parent), "bone": bone, "why": "detached" })
                })
                .collect()
        });
        json!({ "live": live, "ended": ended })
    }

    /// The game's pause manager (its entries, one a pause type, each with its count) and its 2D layer (`Layer2D`,
    /// found by name as the game's action finds it), with the pause's request and release and the layer's
    /// `OneShotSetLayerVisible` as fake functions: what `game.pause()` and `hideGameHud()` stand on.
    fn make_pause(&mut self) {
        use game_core::layout::pause as lp2;
        let types = game_core::pause::PauseType::ALL;
        let mgr = self.alloc(0x40);
        let entries = self.alloc(lp2::ENTRY_SIZE * types.len() as u64);
        for (i, t) in types.iter().enumerate() {
            let e = entries + lp2::ENTRY_SIZE * i as u64;
            host_sys::fake::write_u32(e + lp2::ENTRY_HASH.offset(), hash(t.name().as_bytes()));
        }
        host_sys::fake::write_u32(mgr + lp2::MGR_COUNT.offset(), types.len() as u32);
        host_sys::fake::write_u64(mgr + lp2::MGR_ENTRIES.offset(), entries);
        self.global(Location::pause_manager, mgr);
        self.pause_entries = entries;
        // (request and release: the type's count, by its hash)
        let count = move |a: &[u64], d: i32| {
            for i in 0..types.len() as u64 {
                let e = entries + lp2::ENTRY_SIZE * i;
                let h = u32::from_le_bytes(
                    host_sys::fake::read(e + lp2::ENTRY_HASH.offset(), 4).try_into().unwrap_or_default(),
                );
                if u64::from(h) == a[0] & 0xffff_ffff {
                    let at = e + lp2::ENTRY_COUNT.offset();
                    let n = u32::from_le_bytes(host_sys::fake::read(at, 4).try_into().unwrap_or_default()) as i32;
                    host_sys::fake::write_u32(at, (n + d).max(0) as u32);
                }
            }
        };
        let req = self.alloc(8);
        host_sys::fake::add_function(req, move |a| {
            count(a, 1);
            host_sys::call::CallResult::default()
        });
        locations::set(Location::pause_request, req);
        let rel = self.alloc(8);
        host_sys::fake::add_function(rel, move |a| {
            count(a, -1);
            host_sys::call::CallResult::default()
        });
        locations::set(Location::pause_release, rel);
        // (the 2D layer: one name list holding its hash at index 0, and the layer list's first layer, shown)
        let layer = self.alloc(0x100);
        host_sys::fake::write(layer + lp2::LAYER_FLAGS.offset(), &1u16.to_le_bytes());
        let hashes = self.alloc(8);
        host_sys::fake::write_u32(hashes, lp2::LAYER_2D);
        let list = self.alloc(0x40);
        host_sys::fake::write_u32(list + lp2::LIST_CAP.offset(), 1);
        host_sys::fake::write_u64(list + lp2::LIST_HASHES.offset(), hashes);
        host_sys::fake::write_u32(list + lp2::LIST_COUNT.offset(), 1);
        let names = self.alloc(0x110);
        host_sys::fake::write_u64(names + lp2::NAMES_LISTS_AT, list);
        host_sys::fake::write_u32(names + lp2::NAMES_LIVE.offset(), 1);
        let names_holder = self.alloc(0x40);
        host_sys::fake::write_u64(names_holder + lp2::NAMES.offset(), names);
        self.global(Location::pause_layerNames, names_holder);
        let array = self.alloc(8);
        host_sys::fake::write_u64(array, layer);
        let layers = self.alloc(0x40);
        host_sys::fake::write_u32(layers + lp2::LAYERS_COUNT.offset(), 1);
        host_sys::fake::write_u64(layers + lp2::LAYERS_ARRAY.offset(), array);
        self.global(Location::pause_layerList, layers);
        let set = self.alloc(8);
        host_sys::fake::add_function(set, move |a| {
            let shown = host_sys::fake::read(a[0] + lp2::EVENT_VISIBLE.offset(), 1)[0] & 1;
            host_sys::fake::write(layer + lp2::LAYER_FLAGS.offset(), &u16::from(shown).to_le_bytes());
            host_sys::call::CallResult::default()
        });
        locations::set(Location::pause_layerSetVisible, set);
        self.hud_layer = layer;
    }

    /// A message box opens a text (`game.showText`): the game takes it from its message file at its next update.
    pub fn show_text(&mut self, text: &str) {
        self.texts_waiting.push(text.to_owned());
    }

    /// The texts opened since: the site `text.opened` reached as the game reaches it, the text at the screen's
    /// fields, its file and label named.
    fn texts_open(&mut self) {
        use game_core::layout::texts as lt;
        for text in std::mem::take(&mut self.texts_waiting) {
            let at = self.alloc(text.len() as u64 + 1);
            host_sys::fake::write(at, text.as_bytes());
            let screen = self.alloc(0x400);
            host_sys::fake::write_u64(screen + lt::SCREEN_TEXT.offset(), at);
            host_sys::fake::write_u32(screen + lt::SCREEN_TEXT_LEN.offset(), text.len() as u32);
            let names = self.alloc(0x100);
            host_sys::fake::write(names + 0x20, b"Fake/Msg.msbt\0");
            host_sys::fake::write(names + 0x60, b"Fake_Label\0");
            host_sys::fake::write_u64(names, names + 0x20);
            host_sys::fake::write_u64(names + 8, names + 0x60);
            let mut c = host_sys::Ctx::zeroed();
            c.x[19] = screen;
            c.x[20] = names;
            c.x[21] = names + 8;
            if let Some(site) = game_sites::SiteId::by_name("text.opened") {
                game_sites::chain::fake_hit(site, &mut c);
            }
            self.texts_opened.push((text, at));
        }
    }

    /// The texts opened handed to their panes' letter animation (`text.set`, after the mods' phase): what each shows,
    /// a mod's text when one was swapped in.
    fn texts_set(&mut self) {
        for (text, at) in std::mem::take(&mut self.texts_opened) {
            let mut c = host_sys::Ctx::zeroed();
            c.x[0] = self.alloc(0x100);
            c.x[1] = at;
            c.x[2] = text.len() as u64;
            if let Some(site) = game_sites::SiteId::by_name("text.set") {
                game_sites::chain::fake_hit(site, &mut c);
            }
            let n = usize::try_from(c.x[2] & 0xffff_ffff).unwrap_or(0);
            let shown = String::from_utf8_lossy(&host_sys::fake::read(c.x[1], n)).into_owned();
            self.texts.push(serde_json::json!({ "text": text, "shown": shown, "frame": self.frame }));
        }
    }

    /// The game's own pause menu open or shut (`game.setGamePaused`): its pause types counted as the menu asks them.
    pub fn set_game_paused(&mut self, on: bool) {
        use game_core::layout::pause as lp2;
        for (i, t) in game_core::pause::PauseType::ALL.iter().enumerate() {
            if t.bit() & game_core::pause::MENU_TYPES != 0 {
                let at = self.pause_entries + lp2::ENTRY_SIZE * i as u64 + lp2::ENTRY_COUNT.offset();
                host_sys::fake::write_u32(at, u32::from(on));
            }
        }
    }

    /// The game shows or hides its own HUD (`game.setGameHudShown`: a cutscene hides it).
    pub fn set_hud_shown(&mut self, on: bool) {
        host_sys::fake::write(
            self.hud_layer + game_core::layout::pause::LAYER_FLAGS.offset(),
            &u16::from(on).to_le_bytes(),
        );
    }

    /// The HUD shown now (its layer's bit).
    pub fn hud_shown(&self) -> bool {
        host_sys::fake::read(self.hud_layer + game_core::layout::pause::LAYER_FLAGS.offset(), 1)[0] & 1 != 0
    }

    /// A build without the pause's request (`allowPause(false)`) or the HUD's action (`allowHideHud(false)`).
    pub fn lack(loc: Location) {
        locations::set(loc, 0);
    }

    /// The spawner's routines (`game_core::spawn`, #68's): a create request the game takes is made into an actor at the
    /// game's next update (the request then made, state 3), taken, placed by the transform setter, and deleted. Played
    /// at game-core's game-call boundary: the requests and actors are the fake game's own records.
    fn make_spawn(&mut self) {
        use game_core::layout::spawn as ls2;
        let mgr = self.alloc(8);
        self.global(Location::spawn_actorMgr, mgr);
        let sys = self.alloc(ls2::ACTOR_SYS_QUEUE.offset() + 8);
        let queue = self.alloc(8);
        host_sys::fake::write_u64(sys + ls2::ACTOR_SYS_QUEUE.offset(), queue);
        self.global(Location::spawn_actorSys, sys);
        let empty = self.alloc(8);
        locations::set(Location::spawn_emptyText, empty);
        self.method(Location::spawn_matchVtable);
        let requests = self.alloc(REQUESTS * ls2::REQUEST_SIZE);
        let f = |w: &mut World, loc: Location, run: fn(&[u64]) -> u64| {
            let at = w.alloc(8);
            host_sys::fake::add_function(at, move |a| host_sys::call::CallResult { x0: run(a), ..Default::default() });
            locations::set(loc, at);
        };
        // (create: manager, the name's pointer's cell, the place, where the request goes; x0 bit 0 taken)
        let create_at = self.alloc(8);
        host_sys::fake::add_function(create_at, move |a| {
            let name = spawn_text(read_u64(a[1]));
            if SPAWN_REFUSE.with_borrow(|r| r.contains(&name)) {
                return host_sys::call::CallResult::default();
            }
            let n = SPAWN_NEXT.get();
            SPAWN_NEXT.set((n + 1) % REQUESTS);
            let request = requests + n * ls2::REQUEST_SIZE;
            host_sys::fake::write(request, &[0; ls2::REQUEST_SIZE as usize]);
            host_sys::fake::write_u64(a[3], request);
            let fl = |at: u64, n: usize| -> Vec<f32> {
                let b = host_sys::fake::read(at, 4 * n);
                b.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect()
            };
            let p = fl(a[2] + ls2::PLACE_POS, 3);
            let r = fl(a[2] + ls2::PLACE_ROT, 9);
            let ask = SpawnAsk {
                request,
                name,
                pos: [p[0], p[1], p[2]],
                rot: r.try_into().unwrap_or([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]),
            };
            SPAWN_ASKS.with_borrow_mut(|q| q.push(ask));
            host_sys::call::CallResult { x0: 1, ..Default::default() }
        });
        locations::set(Location::spawn_create, create_at);
        // (take: the made actor, the request's own)
        f(self, Location::spawn_take, |a| read_u64(a[0] + 0x20));
        f(self, Location::spawn_drop, |_| 0);
        f(self, Location::spawn_queueFind, |_| 0);
        f(self, Location::spawn_requestFree, |_| 0);
        f(self, Location::spawn_requestDelete, |_| 0);
        f(self, Location::spawn_actorDelete, |a| {
            SPAWN_DELETES.with_borrow_mut(|q| q.push(a[0]));
            0
        });
        // (the transform setter: 3 rows of 4, the rotation then the position)
        f(self, Location::spawn_setMatrix, |a| {
            let b = host_sys::fake::read(a[1], 48);
            let m: Vec<f32> = b.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect();
            let pos = [m[3], m[7], m[11]];
            let bytes: Vec<u8> = pos.iter().flat_map(|v| v.to_le_bytes()).collect();
            host_sys::fake::write(a[0] + la::POS.offset(), &bytes);
            0
        });
    }

    /// The game's update of the spawner's work, each frame of play: the requests taken since made into actors, the
    /// play clock ticked, Hero's update run (it asks, takes, places and removes), and the deletes it asked made.
    fn spawn_step(&mut self) {
        use game_core::layout::spawn as ls2;
        for ask in SPAWN_ASKS.with_borrow_mut(std::mem::take) {
            let key = format!("$spawned-{}", self.serial);
            let spec = ActorSpec {
                type_name: Some(ask.name.clone()),
                file: Some(ask.name.clone()),
                position: Some(ask.pos),
                ..ActorSpec::default()
            };
            self.set_actor(&key, &spec);
            let Some(a) = self.actor(&key).cloned() else { continue };
            let rot: Vec<u8> = ask.rot.iter().flat_map(|v| v.to_le_bytes()).collect();
            host_sys::fake::write(a.address + la::ROT.offset(), &rot);
            host_sys::fake::write_u32(a.address + ls2::ACTOR_STATE.offset(), ls2::STATE_IN_MAP);
            host_sys::fake::write_u32(a.address + ls2::ACTOR_ID.offset(), self.serial);
            host_sys::fake::write_u64(ask.request + 0x20, a.address);
            host_sys::fake::write_u32(ask.request + ls2::REQUEST_STATE.offset(), ls2::REQUEST_MADE);
            self.spawns.push((key, ask.name.clone(), None));
        }
        // (the play clock, whole seconds of play, as the game's own counts them)
        self.play_ns += FRAME_NS;
        self.set_flag_hash(
            ls2::F_PLAY_CLOCK,
            &FlagValue::UInt(u32::try_from(self.play_ns / 1_000_000_000).unwrap_or(0)),
        );
        game_core::spawn::fake_hero_update(self.hero_sp);
        for actor in SPAWN_DELETES.with_borrow_mut(std::mem::take) {
            if let Some((key, _)) = self.actors.iter().find(|(_, a)| a.address == actor).cloned() {
                self.remove_actor(&key);
                self.spawn_ended(&key, "removed");
            }
        }
    }

    /// A spawned actor's end, noted once.
    pub fn spawn_ended(&mut self, key: &str, why: &'static str) {
        if let Some(s) = self.spawns.iter_mut().find(|(k, _, w)| k == key && w.is_none()) {
            s.2 = Some(why);
        }
    }

    /// What a placement whose own drop is `item` drops when the game sets it up now (`game.dropFor`): the site
    /// rewards.drop played after the drop reader, with the rewards the game was given. `id` is its placement id.
    pub fn drop_for(&mut self, id: u64, item: &str) -> String {
        use game_core::layout::{flags as lf2, rewards as lr};
        let actor = self.alloc(0x1000);
        let record = self.alloc(0x100);
        host_sys::fake::write_u64(actor + lf2::ACTOR_PLACEMENT.offset(), record);
        host_sys::fake::write_u32(record + lf2::PLACEMENT_FLAGS.offset(), lf2::PLACEMENT_SAVED);
        host_sys::fake::write_u64(record + lf2::PLACEMENT_ID.offset(), id);
        let info = self.alloc(0x100);
        host_sys::fake::write_u64(info + lr::DROP_INFO_ACTOR.offset(), actor);
        let (drop, name) = (self.alloc(0x100), self.alloc(0x100));
        let mut b = item.as_bytes().to_vec();
        b.push(0);
        host_sys::fake::write(name, &b);
        host_sys::fake::write_u64(drop + lr::DROP_NAME.offset(), name);
        host_sys::fake::write_u32(drop + lr::DROP_NAME_CAP.offset(), 0x100);
        if let Some(t) = game_sites::rules::TableId::by_name("rewards.drop") {
            game_sites::rules::with_published::<game_core::rewards::RewardTable, _>(t, |t| {
                if let Some(t) = t {
                    game_core::rewards::drop(t, drop, info);
                }
            });
        }
        spawn_text(name)
    }

    /// The game refuses to make the actor file `name` from now on (`game.refuseSpawn`): its packs are not there.
    pub fn refuse_spawn(name: &str) {
        SPAWN_REFUSE.with_borrow_mut(|r| r.push(name.to_owned()));
    }

    /// Hero picks up `count` of an item for `reason` (`game.takeItem`): the game's add at its next update, its sites
    /// hit.
    pub fn take_item(&mut self, name: &str, count: i32, reason: game_core::items::Reason) {
        self.pickups.push((name.to_owned(), count, reason));
    }

    /// The pickups waiting, added now.
    fn pick_up(&mut self) {
        for (name, count, reason) in std::mem::take(&mut self.pickups) {
            self.add_item(&name, count, reason);
        }
    }

    fn add_item(&mut self, name: &str, count: i32, reason: game_core::items::Reason) {
        let text = self.cell + 0x800;
        let mut b = name.as_bytes().to_vec();
        b.push(0);
        host_sys::fake::write(text, &b);
        pouch_add(self.cell, text, name, count, reason);
    }

    /// How many of an item Hero holds, set without an event (`game.setHeld`).
    pub fn set_held(name: &str, count: i32) {
        POUCH.with_borrow_mut(|p| p.insert(name.to_owned(), count));
    }

    fn container(&mut self, kind: FlagKind) -> Option<&mut Container> {
        self.containers.iter_mut().find(|c| c.kind == kind)
    }

    /// The entry of flag `hash` in its kind's container, made when it is not there: `None` when the container is full.
    fn entry(&mut self, kind: FlagKind, hash: u32) -> Option<(u64, &mut Container)> {
        let c = self.container(kind)?;
        let stride = kind.container().stride;
        if let Some(&i) = c.index.get(&hash) {
            return Some((c.entries + u64::from(i) * stride, c));
        }
        if c.count >= FLAGS || hash == 0 {
            return None;
        }
        let i = c.count;
        let mut slot = hash % SLOTS;
        loop {
            let at = c.table + u64::from(slot) * lf::SLOT_SIZE;
            let taken = host_sys::fake::read(at, 4);
            if taken == [0, 0, 0, 0] {
                host_sys::fake::write_u32(at, hash);
                host_sys::fake::write_u32(at + 4, i);
                break;
            }
            slot = (slot + 1) % SLOTS;
        }
        c.count += 1;
        c.index.insert(hash, i);
        host_sys::fake::write_u32(c.head + lf::HEADER_COUNT.offset(), c.count);
        if kind == FlagKind::Text {
            let text = c.texts + u64::from(i) * TEXT;
            host_sys::fake::write_u64(c.entries + u64::from(i) * stride + kind.container().value, text);
        }
        Some((c.entries + u64::from(i) * stride, c))
    }

    /// A flag set by its hash (made when it is not there): `false` when its kind's container is full.
    pub fn set_flag_hash(&mut self, hash: u32, value: &FlagValue) -> bool {
        let kind = match value {
            FlagValue::Bool(_) => FlagKind::Bool,
            FlagValue::Int(_) => FlagKind::Int,
            FlagValue::Float(_) => FlagKind::Float,
            FlagValue::Text(_) => FlagKind::Text,
            FlagValue::Enum(_) => FlagKind::Enum,
            FlagValue::UInt(_) => FlagKind::UInt,
        };
        let at = kind.container().value;
        let Some((entry, c)) = self.entry(kind, hash) else { return false };
        match value {
            FlagValue::Bool(b) => host_sys::fake::write(entry + at, &[u8::from(*b)]),
            FlagValue::Int(n) => host_sys::fake::write(entry + at, &n.to_le_bytes()),
            FlagValue::Float(f) => host_sys::fake::write(entry + at, &f.to_le_bytes()),
            FlagValue::Enum(n) | FlagValue::UInt(n) => host_sys::fake::write(entry + at, &n.to_le_bytes()),
            FlagValue::Text(t) => {
                let i = c.index.get(&hash).copied().unwrap_or(0);
                let text = c.texts + u64::from(i) * TEXT;
                let mut buf = [0u8; TEXT as usize];
                let mut n = t.len().min(TEXT as usize - 1);
                while !t.is_char_boundary(n) {
                    n -= 1;
                }
                buf[..n].copy_from_slice(&t.as_bytes()[..n]);
                host_sys::fake::write(text, &buf);
            }
        }
        true
    }

    /// A flag set by its name.
    pub fn set_flag(&mut self, name: &str, value: &FlagValue) -> bool {
        self.set_flag_hash(hash(name.as_bytes()), value)
    }

    /// A flag's value by its hash (see [`World::flag`]).
    fn flag_hash(&self, h: u32) -> Option<FlagValue> {
        self.flag_of(h)
    }

    /// A flag's value by its name, as the game holds it now (a mod's write included): `None` when there is none.
    pub fn flag(&self, name: &str) -> Option<FlagValue> {
        self.flag_of(hash(name.as_bytes()))
    }

    fn flag_of(&self, h: u32) -> Option<FlagValue> {
        for c in &self.containers {
            let Some(&i) = c.index.get(&h) else { continue };
            let lay = c.kind.container();
            let at = c.entries + u64::from(i) * lay.stride + lay.value;
            return Some(match c.kind {
                FlagKind::Bool => FlagValue::Bool(host_sys::fake::read(at, 1)[0] & 1 != 0),
                FlagKind::Float => {
                    let b = host_sys::fake::read(at, 4);
                    FlagValue::Float(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                }
                FlagKind::Text => {
                    let b = host_sys::fake::read(c.texts + u64::from(i) * TEXT, TEXT as usize);
                    let end = b.iter().position(|&x| x == 0).unwrap_or(b.len());
                    FlagValue::Text(String::from_utf8_lossy(&b[..end]).into_owned())
                }
                FlagKind::Enum | FlagKind::UInt => {
                    let b = host_sys::fake::read(at, 4);
                    let n = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                    if c.kind == FlagKind::Enum { FlagValue::Enum(n) } else { FlagValue::UInt(n) }
                }
                FlagKind::Int => {
                    let b = host_sys::fake::read(at, 4);
                    FlagValue::Int(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                }
            });
        }
        None
    }

    // ---- the state ----

    /// The map set (`""`: none).
    /// The game's flags now, as a save keeps them.
    fn saved(&self) -> Saved {
        let mut ranges = Vec::new();
        for c in &self.containers {
            let stride = c.kind.container().stride;
            ranges.push((c.entries, u64::from(FLAGS) * stride));
            ranges.push((c.table, u64::from(SLOTS) * lf::SLOT_SIZE));
            ranges.push((c.head + lf::HEADER_COUNT.offset(), 4));
            if c.texts != 0 {
                ranges.push((c.texts, u64::from(FLAGS) * TEXT));
            }
        }
        ranges.push((self.bool64, u64::from(BOOL64) * lf::BOOL64_STRIDE));
        let mem = ranges.into_iter().map(|(at, n)| (at, host_sys::fake::read(at, n as usize))).collect();
        Saved { mem, containers: self.containers.clone(), bool64_used: self.bool64_used }
    }

    /// The game saved to `slot`: its flags as they are now are that slot's.
    pub fn save_slot(&mut self, slot: i32) {
        let s = self.saved();
        self.saves.insert(slot, s);
        self.slot = Some(slot);
    }

    /// The game loaded `slot`: its flags are the slot's save's (a slot never saved keeps them as they are, a new
    /// playthrough's). `false` when the slot has no save.
    pub fn load_slot(&mut self, slot: i32) -> bool {
        self.slot = Some(slot);
        let Some(s) = self.saves.get(&slot).cloned() else {
            // (a slot with no save: a new playthrough there, which begins in a map: the one played before the title
            // stands for the game's start)
            if self.title_from.is_empty() {
                return false;
            }
            let m = self.title_from.clone();
            self.set_map(&m);
            return false;
        };
        for (at, bytes) in &s.mem {
            host_sys::fake::write(*at, bytes);
        }
        self.containers = s.containers;
        self.bool64_used = s.bool64_used;
        true
    }

    /// A slot's save copied to another.
    pub fn copy_slot(&mut self, from: i32, to: i32) {
        match self.saves.get(&from).cloned() {
            Some(s) => self.saves.insert(to, s),
            None => self.saves.remove(&to),
        };
    }

    /// A slot's save deleted.
    pub fn delete_slot(&mut self, slot: i32) {
        self.saves.remove(&slot);
    }

    pub fn set_map(&mut self, map: &str) {
        self.set_flag_hash(ls::FLAG_CURRENT_BANC, &FlagValue::Text(map.to_owned()));
    }

    /// Hero's age: the child (`true`) or the adult.
    pub fn set_child(&mut self, child: bool) {
        self.set_flag_hash(ls::FLAG_CHILDHOOD, &FlagValue::Bool(child));
    }

    /// The time of day, 0 up to 24.
    pub fn set_hours(&mut self, hours: f64) {
        let seconds = (hours.clamp(0.0, 24.0) * 3600.0) as i32;
        host_sys::fake::write(self.clock_record + ls::RECORD_FLAGS.offset(), &[0]);
        host_sys::fake::write_u32(self.clock_record + ls::RECORD_SECONDS.offset(), seconds as u32);
    }

    /// What the game does from now on: the load flag, the event, the map left on the title screen; a pause stops
    /// Hero's update (it reads paused at once: his last update a second ago).
    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        self.set_flag_hash(ls::FLAG_LOADING_BANC, &FlagValue::Bool(mode == Mode::Loading));
        host_sys::fake::write_u64(self.events + ls::EVENTMGR_EVENT.offset(), u64::from(mode == Mode::Movie));
        if mode == Mode::Title {
            if let Some(FlagValue::Text(m)) = self.flag_hash(ls::FLAG_CURRENT_BANC)
                && !m.is_empty()
            {
                self.title_from = m;
            }
            self.set_map("");
        }
        self.seen();
    }

    /// The game's load flag alone (`GameState.loading`), the mode left as it is: a save's load from the title's file
    /// list sets it while there is no map yet.
    pub fn set_loading(&mut self, loading: bool) {
        self.set_flag_hash(ls::FLAG_LOADING_BANC, &FlagValue::Bool(loading));
    }

    /// Hero in the game or not: his actor's class (gone, he reads absent at once), and his update.
    pub fn set_connection(&mut self, here: bool) {
        self.hero_here = here;
        let vtable = if here { Location::actors_vtable.addr() } else { 0 };
        host_sys::fake::write_u64(self.hero + lp::ACTOR_VTABLE.offset(), vtable);
        self.write_position();
        self.seen();
    }

    /// Hero's update as the mode has it: now while he plays, a second ago while paused.
    fn seen(&self) {
        if !self.hero_here {
            return;
        }
        if self.mode == Mode::Paused {
            let now = host_sys::time::now_ns();
            host_sys::fake::set_now(now - 1_000_000_000);
            game_core::player::seen(self.hero);
            host_sys::fake::set_now(now);
        } else {
            game_core::player::seen(self.hero);
        }
    }

    /// Hero's position set.
    pub fn set_position(&mut self, p: [f32; 3]) {
        self.position = p;
        self.write_position();
    }

    fn write_position(&self) {
        let mut b = [0u8; 12];
        for (i, v) in self.position.iter().enumerate() {
            b[4 * i..4 * i + 4].copy_from_slice(&v.to_le_bytes());
        }
        host_sys::fake::write(self.hero + lp::POS_AT, &b);
    }

    /// Hero's position as the game holds it (a mod's write included).
    pub fn position(&self) -> [f32; 3] {
        let b = host_sys::fake::read(self.hero + lp::POS_AT, 12);
        core::array::from_fn(|i| f32::from_le_bytes([b[4 * i], b[4 * i + 1], b[4 * i + 2], b[4 * i + 3]]))
    }

    /// One of Hero's numbers (`life`, `maxLife`, `rupees`, `maxRupees`) set, quarter hearts for life.
    pub fn set_number(&mut self, flag: u32, value: i64) {
        let v = i32::try_from(value).unwrap_or(if value < 0 { i32::MIN } else { i32::MAX });
        self.set_flag_hash(flag, &FlagValue::Int(v));
    }

    /// One of Hero's numbers as the game holds it now.
    pub fn number(&self, flag: u32) -> Option<i64> {
        let c = self.containers.iter().find(|c| c.kind == FlagKind::Int)?;
        let &i = c.index.get(&flag)?;
        let lay = FlagKind::Int.container();
        let b = host_sys::fake::read(c.entries + u64::from(i) * lay.stride + lay.value, 4);
        Some(i64::from(i32::from_le_bytes([b[0], b[1], b[2], b[3]])))
    }

    /// The flags of Hero's numbers.
    pub const LIFE: u32 = lp::FLAG_LIFE;
    /// His most life.
    pub const MAX_LIFE: u32 = lp::FLAG_MAX_LIFE;
    /// His rupees.
    pub const RUPEES: u32 = lp::FLAG_RUPEES;
    /// His wallet.
    pub const MAX_RUPEES: u32 = lp::FLAG_MAX_RUPEES;

    // ---- the actors ----

    /// The actor a test placed under `key`.
    pub fn actor(&self, key: &str) -> Option<&Actor> {
        self.actors.iter().find(|(k, _)| k == key).map(|(_, a)| a)
    }

    /// An actor placed, or changed: a new one is in the game from the next frame on (the list spawns it at its poll).
    pub fn set_actor(&mut self, key: &str, spec: &ActorSpec) {
        if self.actor(key).is_none() {
            let a = self.make_actor();
            self.actors.push((key.to_owned(), a));
        }
        let Some(a) = self.actor(key).cloned() else { return };
        if let Some(name) = &spec.file {
            let at = host_sys::fake::read(a.address + la::FILE.offset(), 8);
            let p = u64::from_le_bytes([at[0], at[1], at[2], at[3], at[4], at[5], at[6], at[7]]);
            host_sys::fake::write(p, &name_bytes(name));
        }
        if let Some(name) = &spec.type_name {
            let lc = self.life_component(&a);
            let resource = host_sys::fake::read(lc + la::LIFE_RESOURCE.offset(), 8);
            let r = u64::from_le_bytes([
                resource[0],
                resource[1],
                resource[2],
                resource[3],
                resource[4],
                resource[5],
                resource[6],
                resource[7],
            ]);
            host_sys::fake::write(r + la::RESOURCE_NAME, &name_bytes(name));
        }
        if let Some(life) = spec.life {
            self.life_component(&a);
            let p = if life.is_some() { a.life } else { 0 };
            let lc = self.life_of(&a);
            host_sys::fake::write_u64(lc + la::LIFE_CURRENT.offset(), p);
            if let Some(v) = life {
                host_sys::fake::write(a.life + la::LIFE_PARAM_VALUE.offset(), &v.to_le_bytes());
            }
        }
        if let Some(max) = spec.max_life {
            self.life_component(&a);
            let p = if max.is_some() { a.max } else { 0 };
            let lc = self.life_of(&a);
            host_sys::fake::write_u64(lc + la::LIFE_MAX.offset(), p);
            if let Some(v) = max {
                host_sys::fake::write(a.max + la::LIFE_PARAM_VALUE.offset(), &v.to_le_bytes());
            }
        }
        if let Some(p) = spec.position {
            host_sys::fake::write(a.address + la::POS.offset(), &floats(&p));
        }
        if let Some([yaw, pitch, roll]) = spec.rotation {
            host_sys::fake::write(
                a.address + la::ROT.offset(),
                &floats(&game_core::actors::rotation_from_angles(yaw, pitch, roll)),
            );
        }
        if let Some(s) = spec.scale {
            host_sys::fake::write(a.address + la::SCALE.offset(), &floats(&s));
        }
        if let Some(v) = spec.visible {
            let m = match v {
                Some(_) => self.alloc(la::MODEL_DIRTY.offset() + 8),
                None => 0,
            };
            host_sys::fake::write_u64(a.components + la::MODEL.offset(), m);
            if let Some(shown) = v {
                host_sys::fake::write(m + la::MODEL_SHOWN.offset(), &[u8::from(shown)]);
            }
        }
        if spec.movable == Some(false) {
            host_sys::fake::write_u64(a.components + la::CONTROLLER_CHAIN[0], 0);
        }
        if spec.body == Some(true) && game_core::actors::body(a.address).is_none() {
            // (its physics' rigid bodies, the main one among them; with no controller down the chain when it has none)
            let mut physics = read_u64(a.components + la::PHYSICS.offset());
            if physics == 0 {
                physics = self.alloc(0x100);
                host_sys::fake::write_u64(a.components + la::PHYSICS.offset(), physics);
            }
            let mut bodies = read_u64(physics + la::PHYSICS_BODIES.offset());
            if bodies == 0 {
                bodies = self.alloc(0x200);
                host_sys::fake::write_u64(physics + la::PHYSICS_BODIES.offset(), bodies);
            }
            let body = self.alloc(0x200);
            host_sys::fake::write_u64(bodies + la::BODIES_MAIN.offset(), body);
        }
        if let (Some(v), Some(body)) = (spec.velocity, game_core::actors::body(a.address)) {
            host_sys::fake::write(body + la::BODY_LINEAR_VELOCITY.offset(), &floats(&v));
        }
        if spec.lift.is_some() || spec.thrown_velocity.is_some() {
            let mut l = read_u64(a.components + la::LIFTABLE.offset());
            if l == 0 {
                l = self.alloc(0x200);
                host_sys::fake::write_u64(a.components + la::LIFTABLE.offset(), l);
            }
            if let Some(lift) = spec.lift {
                // (free: the state not valid, as the game's own when nothing holds it)
                let state = lift.game_value();
                host_sys::fake::write(l + la::LIFTABLE_ACTIVE.offset(), &[u8::from(state.is_some())]);
                host_sys::fake::write_u32(l + la::LIFTABLE_STATE.offset(), state.unwrap_or(0));
            }
            if let Some(v) = spec.thrown_velocity {
                host_sys::fake::write(l + la::LIFTABLE_THROWN.offset(), &floats(&v));
            }
        }
    }

    /// A new GameActor: its page, its components, its file's name (empty), no rotation, scale 1, its serial.
    fn make_actor(&mut self) -> Actor {
        let address = self.alloc(0x1000);
        let components = self.alloc(0x400);
        let file = self.alloc(NAME);
        let life = self.alloc(0x10);
        let max = self.alloc(0x10);
        host_sys::fake::write_u64(address + la::VTABLE.offset(), Location::actors_vtable.addr());
        host_sys::fake::write_u64(address + la::COMPONENTS.offset(), components);
        host_sys::fake::write_u64(address + la::FILE.offset(), file);
        // (a live GameActor as the engine's handles name it: its id, its state, its handle object; and a ModelBind
        // component, free, which the game's bind action fills)
        {
            use game_core::layout::attach as lt;
            self.actor_ids += 1;
            let id = self.actor_ids;
            let handle = self.alloc(0x100);
            host_sys::fake::write_u32(address + lt::ACTOR_ID.offset(), id);
            host_sys::fake::write_u32(address + lt::ACTOR_STATE.offset(), 4);
            host_sys::fake::write_u64(address + lt::ACTOR_HANDLE.offset(), handle);
            host_sys::fake::write_u64(handle + lt::HANDLE_ACTOR.offset(), address);
            host_sys::fake::write_u32(handle + lt::HANDLE_ID.offset(), id);
            let mb = self.alloc(0x200);
            host_sys::fake::write_u64(components + lt::MODELBIND.offset(), mb);
            host_sys::fake::write_u64(mb + lt::MODELBIND_VTABLE.offset(), self.model_bind_class);
            host_sys::fake::write_u32(mb + lt::MODELBIND_ID.offset(), u32::MAX);
            host_sys::fake::write(mb + lt::MODELBIND_BONE.offset(), &0xffffu16.to_le_bytes());
        }
        host_sys::fake::write(
            address + la::ROT.offset(),
            &floats(&game_core::actors::rotation_from_angles(0.0, 0.0, 0.0)),
        );
        host_sys::fake::write(address + la::SCALE.offset(), &floats(&[1.0, 1.0, 1.0]));
        host_sys::fake::write_u32(address + la::SERIAL.offset(), self.serial);
        self.serial += 1;
        // (its character controller, down the chain from its components, its vtable's slots the game's methods)
        let mut at = components;
        for off in la::CONTROLLER_CHAIN {
            let next = self.alloc(0x100);
            host_sys::fake::write_u64(at + off, next);
            at = next;
        }
        let vtable = self.alloc(VTABLE);
        host_sys::fake::write_u64(at, vtable);
        for (slot, loc) in [
            (la::CCT_CHANGE_POSITION_SLOT, Location::actors_cctChangePosition),
            (la::CCT_CHANGE_ROTATION_SLOT, Location::actors_cctChangeRotation),
            (la::CCT_SET_VELOCITY_SLOT, Location::actors_cctSetVelocity),
        ] {
            host_sys::fake::write_u64(vtable + slot, loc.addr());
        }
        let skeleton = self.make_skeleton(components);
        let controller = self.make_controller(components);
        Actor { address, components, life, max, here: true, skeleton, held: false, controller }
    }

    /// An actor's model and its skeleton, as the pose site finds them (game_core::layout::pose): the components'
    /// model component, its model naming the skeleton's world matrices, and the skeleton's resource with three bones
    /// (`Root`, `Spine_2` its child, `Head` the spine's), their local transforms none (the game's identity flags).
    fn make_skeleton(&mut self, components: u64) -> u64 {
        use game_core::layout::pose as lpose;
        const BONES: [(&str, u16); 3] = [("Root", lpose::NO_PARENT), ("Spine_2", 0), ("Head", 1)];
        let block = self.alloc(0x1000);
        let (part, model, world, local) = (block, block + 0x100, block + 0x500, block + 0x600);
        let (resource, records, skeleton, names) = (block + 0x780, block + 0x800, block + 0x940, block + 0xa00);
        host_sys::fake::write_u64(components + lpose::COMPONENTS_MODEL.offset(), part);
        host_sys::fake::write_u64(part + lpose::MODEL_OBJECT.offset(), model);
        host_sys::fake::write_u64(model + lpose::MODEL_WORLD.offset(), world);
        host_sys::fake::write_u64(skeleton + lpose::SKELETON_RESOURCE.offset(), resource);
        host_sys::fake::write_u64(skeleton + lpose::SKELETON_LOCAL.offset(), local);
        host_sys::fake::write_u64(skeleton + lpose::SKELETON_WORLD.offset(), world);
        host_sys::fake::write_u64(resource + lpose::RESOURCE_BONES.offset(), records);
        host_sys::fake::write(resource + lpose::RESOURCE_COUNT.offset(), &(BONES.len() as u16).to_le_bytes());
        for (i, (name, parent)) in BONES.iter().enumerate() {
            let i = i as u64;
            let text = names + 0x20 * i;
            host_sys::fake::write(text, &(name.len() as u16).to_le_bytes());
            host_sys::fake::write(text + 2, name.as_bytes());
            let record = records + lpose::BONE_SIZE * i;
            host_sys::fake::write_u64(record + lpose::BONE_NAME.offset(), text);
            host_sys::fake::write(record + lpose::BONE_PARENT.offset(), &parent.to_le_bytes());
            let flags = lpose::FLAGS_IDENTITY | lpose::FLAGS_SCALE_ONE;
            host_sys::fake::write(local + lpose::LOCAL_SIZE as u64 * i, &flags.to_le_bytes());
        }
        skeleton
    }

    /// `game.bones(key)`: the actor's bones' local transforms as the game has them now, by name; and whether its last
    /// update was skipped (`held`). `None` for no such actor.
    pub fn bones(&self, key: &str) -> Option<J> {
        use game_core::layout::pose as lpose;
        // (Hero himself is named by the test's actor of type Player, or "Player")
        let player = |a: &Actor| {
            let lc = self.life_of(a);
            lc != 0 && mem_text(read_u64(lc + la::LIFE_RESOURCE.offset()) + la::RESOURCE_NAME) == "Player"
        };
        let (skeleton, held) = match self.actor(key) {
            Some(a) if player(a) => (self.hero_skeleton, self.hero_held),
            Some(a) => (a.skeleton, a.held),
            None if key == "Player" => (self.hero_skeleton, self.hero_held),
            None => return None,
        };
        let local = read_u64(skeleton + lpose::SKELETON_LOCAL.offset());
        let mut out = serde_json::Map::new();
        for (i, name) in ["Root", "Spine_2", "Head"].iter().enumerate() {
            let b = host_sys::fake::read(local + (lpose::LOCAL_SIZE * i) as u64, lpose::LOCAL_SIZE);
            let l = game_core::pose::Local::read(&b.try_into().ok()?);
            let r = game_core::actors::rotation_to_angles(&l.rotation()).unwrap_or_default();
            let v3 = |v: [f32; 3]| serde_json::json!({ "x": v[0], "y": v[1], "z": v[2] });
            out.insert(
                (*name).to_owned(),
                serde_json::json!({
                    "rotation": { "yaw": r.yaw, "pitch": r.pitch, "roll": r.roll },
                    "translation": v3(l.translation),
                    "scale": v3(l.scale),
                }),
            );
        }
        Some(serde_json::json!({ "bones": out, "held": held }))
    }

    /// The actor's life component, made at its first use (a resource, named as its type, and no parameters yet).
    fn life_component(&mut self, a: &Actor) -> u64 {
        let lc = self.life_of(a);
        if lc != 0 {
            return lc;
        }
        let lc = self.alloc(la::LIFE_MAX.offset() + 8);
        let resource = self.alloc(la::RESOURCE_NAME + la::RESOURCE_NAME_SIZE as u64);
        host_sys::fake::write_u64(lc + la::LIFE_RESOURCE.offset(), resource);
        host_sys::fake::write_u64(a.components + la::LIFE_COMPONENT.offset(), lc);
        lc
    }

    fn life_of(&self, a: &Actor) -> u64 {
        let b = host_sys::fake::read(a.components + la::LIFE_COMPONENT.offset(), 8);
        u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
    }

    /// The actor's life now (a mod's write included), `None` when it has none.
    pub fn actor_life(&self, key: &str) -> Option<i32> {
        let a = self.actor(key)?;
        let lc = self.life_of(a);
        if lc == 0 {
            return None;
        }
        let p = host_sys::fake::read(lc + la::LIFE_CURRENT.offset(), 8);
        if p.iter().all(|&b| b == 0) {
            return None;
        }
        let v = host_sys::fake::read(a.life + la::LIFE_PARAM_VALUE.offset(), 4);
        Some(i32::from_le_bytes([v[0], v[1], v[2], v[3]]))
    }

    /// The test's key of the actor at `address`.
    pub fn actor_key(&self, address: u64) -> Option<String> {
        self.actors.iter().find(|(_, a)| a.address == address).map(|(k, _)| k.clone())
    }

    /// The actor gone from the game (deleted: its class is gone at once, the list removes it at its next poll).
    pub fn remove_actor(&mut self, key: &str) -> bool {
        let Some(i) = self.actors.iter().position(|(k, _)| k == key) else { return false };
        let (_, a) = self.actors.remove(i);
        host_sys::fake::write_u64(a.address + la::VTABLE.offset(), 0);
        true
    }

    /// One write made the game's way, as far as the fake game keeps the actor: its life, place, rotation and shown
    /// written, a hit taken from its life, a push recorded; and noted for `game.actorWrites`.
    fn make_write(&mut self, key: &str, a: &Actor, e: &game_core::actors::WriteEntry) {
        use game_core::actors::WriteKinds as K;
        let has = |k: K| e.what & k.bits() == k.bits();
        let mut rec = serde_json::Map::new();
        rec.insert("key".into(), key.into());
        let v3 = |v: &[f32; 3]| serde_json::json!({ "x": v[0], "y": v[1], "z": v[2] });
        if has(K::LIFE) {
            let max = Self::param(a.max).unwrap_or(i32::MAX).max(1);
            let life = e.value.clamp(1, max);
            host_sys::fake::write(a.life + la::LIFE_PARAM_VALUE.offset(), &life.to_le_bytes());
            rec.insert("life".into(), life.into());
        }
        if has(K::DAMAGE) {
            let now = Self::param(a.life).unwrap_or(0);
            let life = now.saturating_sub(e.damage).max(0);
            host_sys::fake::write(a.life + la::LIFE_PARAM_VALUE.offset(), &life.to_le_bytes());
            rec.insert("damage".into(), e.damage.into());
        }
        if has(K::POS) {
            host_sys::fake::write(a.address + la::POS.offset(), &floats(&e.pos));
            rec.insert("position".into(), v3(&e.pos));
        }
        if has(K::ROT) {
            host_sys::fake::write(a.address + la::ROT.offset(), &floats(&e.rot));
            if let Some(r) = game_core::actors::rotation_to_angles(&e.rot) {
                rec.insert("rotation".into(), serde_json::json!({ "yaw": r.yaw, "pitch": r.pitch, "roll": r.roll }));
            }
        }
        if has(K::VEL) {
            rec.insert("velocity".into(), v3(&e.vel));
        }
        if has(K::SHOWN) {
            let b = host_sys::fake::read(a.components + la::MODEL.offset(), 8);
            let m = u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
            if m != 0 {
                host_sys::fake::write(m + la::MODEL_SHOWN.offset(), &[u8::from(e.shown != 0)]);
            }
            rec.insert("visible".into(), (e.shown != 0).into());
        }
        self.actor_writes.push(serde_json::Value::Object(rec));
    }

    fn param(p: u64) -> Option<i32> {
        let v = host_sys::fake::read(p + la::LIFE_PARAM_VALUE.offset(), 4);
        Some(i32::from_le_bytes([v[0], v[1], v[2], v[3]]))
    }

    /// The rest of the frame, after the mods' phase: each actor's update in play makes the writes published for it
    /// (the site actors.write, played here), seen at the next frame's poll.
    /// What the mods answer the game's query `name` ("isDead") for now, the table its site reads: each answered actor's
    /// key and answer. `None` for no such query.
    pub fn answers(&self, name: &str) -> Option<serde_json::Map<String, serde_json::Value>> {
        let q = game_core::queries::Query::ALL.into_iter().find(|q| q.name() == name)?;
        let id = game_sites::rules::TableId::by_name(q.table_name())?;
        let entries: Vec<(u64, u32)> =
            game_sites::rules::with_published::<game_core::queries::AnswerTable, _>(id, |t| {
                t.map_or_else(Vec::new, |t| t.entries().iter().map(|e| (e.actor, e.value)).collect())
            });
        let mut out = serde_json::Map::new();
        for (actor, value) in entries {
            if let Some((key, _)) = self.actors.iter().find(|(_, a)| a.address == actor) {
                out.insert(key.clone(), serde_json::Value::Bool(value != 0));
            }
        }
        Some(out)
    }

    /// The damage rules the game was given now ("rules.life"), as text each, in their order.
    pub fn life_rules() -> Vec<String> {
        let Some(id) = game_sites::rules::TableId::by_name("rules.life") else { return Vec::new() };
        game_sites::rules::with_published::<game_core::rules::LifeTable, _>(id, |t| {
            t.map_or_else(Vec::new, |t| t.rules().iter().map(|r| format!("{r:?}")).collect())
        })
    }

    /// The tables the game was given at this frame's end that it had not before: counted (`game.rulesPublished`).
    fn count_published(&mut self) {
        let Some(id) = game_sites::rules::TableId::by_name("rules.life") else { return };
        let at = game_sites::rules::with_published::<game_core::rules::LifeTable, _>(id, |t| {
            t.map_or(0, |t| core::ptr::from_ref(t) as usize)
        });
        if at != 0 && at != self.life_table {
            self.rules_published += 1;
        }
        self.life_table = at;
    }

    pub fn after_phase(&mut self) {
        self.count_published();
        self.pick_up();
        self.texts_set();
        for (hash, v) in BOOL_SETS.with_borrow_mut(std::mem::take) {
            self.set_flag_hash(hash, &FlagValue::Bool(v));
        }
        if matches!(self.mode, Mode::Play | Mode::Movie) {
            // (each actor's update makes the writes published for it: the site actors.write, played here)
            if self.hero_here {
                use game_core::layout::pose as lpose;
                host_sys::fake::write_u32(self.hero + lpose::FRAME_FLAGS.offset(), 0);
                self.hero_held = game_core::pose::fake_hold(self.hero);
                if !self.hero_held {
                    game_core::pose::fake_pose(self.hero_skeleton);
                }
                self.anim_update(self.hero, self.hero_controller, true);
            }
            let actors: Vec<(String, Actor)> = self.actors.iter().filter(|(_, a)| a.here).cloned().collect();
            for (key, a) in actors {
                let mut made = Vec::new();
                game_core::actors::fake_writes(a.address, &mut |e| {
                    made.push(*e);
                    true
                });
                for e in made {
                    self.make_write(&key, &a, &e);
                }
                // (then the site actors.bind, at the entry of its frame: the binds and clears asked for it)
                game_core::attach::fake_binds(a.address, self.hero_sp);
                // (its frame flags rebuilt, the site actors.hold right after: a held actor skips the rest of its
                // update, its skeleton too; else the site actors.pose as its skeleton makes its matrices)
                use game_core::layout::pose as lpose;
                let flags = lpose::FRAME_FLAGS.offset();
                host_sys::fake::write_u32(a.address + flags, 0);
                let held = game_core::pose::fake_hold(a.address);
                if !held {
                    game_core::pose::fake_pose(a.skeleton);
                }
                if !held {
                    self.anim_update(a.address, a.controller, false);
                }
                if let Some((_, x)) = self.actors.iter_mut().find(|(k, _)| *k == key) {
                    x.held = held;
                }
            }
        }
    }

    /// A frame of `dt` seconds, before the mods' phase: the clock moved on, and Hero's update (while he plays).
    pub fn frame(&mut self, dt: f64) {
        self.frame += 1;
        // (at most an hour: a test's dt is checked by the caller's range)
        let ns = (dt.clamp(0.0, 3600.0) * 1e9).round();
        self.ns = self.ns.saturating_add(ns as i64);
        host_sys::fake::advance(ns as i64);
        if self.hero_here && self.mode != Mode::Paused {
            game_core::player::seen(self.hero);
        }
        self.texts_open();
        // (a pickup made between frames is the game's update's: seen at this frame's poll once the items are watched;
        // before then, added after the mods' phase, as the watch starts at the first poll)
        if game_core::items::watching() {
            self.pick_up();
        }
        // (each actor's update, while the game plays: what the site `actors.update` records; Hero is a GameActor too,
        // updated each frame he plays)
        if matches!(self.mode, Mode::Play | Mode::Movie) {
            if self.hero_here {
                game_core::actors::fake_update(self.hero);
                self.spawn_step();
            }
            for (_, a) in &self.actors {
                if a.here {
                    game_core::actors::fake_update(a.address);
                }
            }
        }
    }
}

// ---- animations: every actor has a controller of nine slots (the face the fifth) and a graph of states ----

/// The animation slots of a fake actor's controller.
const ANIM_SLOTS: u64 = 9;
/// The states every fake actor's graph has before a test gives it faces.
const BASE_STATES: [&str; 3] = ["Idle", "Walk", "Roll"];

/// Where the animation controllers and their texts live: a region of their own, so that no other fake address moves.
const ANIM_BASE: u64 = 0x20_0000_0000;

thread_local! {
    static ANIM_MEM: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// `len` bytes of the animation region, 16 aligned, with a gap after.
fn anim_alloc(len: u64) -> u64 {
    let at = ANIM_MEM.get();
    ANIM_MEM.set(at + len.max(8).next_multiple_of(16) + 16);
    assert!(at + len < ANIM_BASE + 0x40_0000, "the fake game's animation region is used up");
    at
}

fn f32_at(at: u64) -> f32 {
    f32::from_le_bytes(host_sys::fake::read(at, 4).try_into().unwrap_or_default())
}

fn put_f32(at: u64, v: f32) {
    host_sys::fake::write(at, &v.to_le_bytes());
}

/// A text kept in the animation pool: its address.
fn anim_text(s: &str) -> u64 {
    let (at, end) = ANIM_POOL.get();
    let n = (s.len() as u64 + 8) & !7;
    assert!(at + n <= end, "the fake game's animation names are used up");
    host_sys::fake::write(at, s.as_bytes());
    host_sys::fake::write(at + s.len() as u64, &[0]);
    ANIM_POOL.set((at + n, end));
    at
}

/// The slot object of a controller's slot.
fn anim_slot(controller: u64, slot: u64) -> u64 {
    use game_core::layout::anim as la_;
    read_u64(read_u64(controller + la_::CONTROLLER_SLOTS.offset()) + slot * la_::SLOT_STRIDE)
}

/// The game's own play, as its central function runs it: the mods' rules and noting at the site, then the slot's state
/// (the name at the holder), its speed, its cross-fade. Whether it played.
fn central_play(actor: u64, controller: u64, holder: u64, slot: u32, blend: Option<f32>, rate: Option<f32>) -> bool {
    use game_core::layout::anim as la_;
    if u64::from(slot) >= ANIM_SLOTS {
        return false;
    }
    let Some((holder, blend)) = game_core::anim::fake_play(controller, holder, slot, blend, 0) else { return false };
    let text = read_u64(holder);
    let name = mem_text(text);
    let found = game_core::anim::names(actor).is_some_and(|n| n.contains(&name));
    let object = anim_slot(controller, u64::from(slot));
    if !found {
        // (the direct path: the slot's state and name cleared)
        host_sys::fake::write_u64(object + la_::SLOT_NAME.offset(), 0);
        return false;
    }
    host_sys::fake::write_u64(object + la_::SLOT_NAME.offset(), text);
    if let Some(r) = rate {
        put_f32(object + la_::SLOT_RATE.offset(), r);
    }
    put_f32(object + la_::SLOT_BLEND.offset(), blend.unwrap_or(-1.0));
    PHASE.with_borrow_mut(|p| p.insert((controller, slot), 0.0));
    true
}

impl World {
    /// The game's animation functions, as fake functions at game-core's call boundary: the request that plays a state
    /// (as the game's own request record names it), the removal, and the variable setters (recorded).
    fn make_anim(&mut self) {
        use game_core::layout::anim as la_;
        PHASE.with_borrow_mut(HashMap::clear);
        VARS.with_borrow_mut(HashMap::clear);
        let pool = anim_alloc(0x1_0000);
        ANIM_POOL.set((pool, pool + 0x1_0000));
        for loc in [Location::anim_graph, Location::anim_graphParts] {
            locations::set(loc, anim_alloc(8));
        }
        let request = anim_alloc(8);
        host_sys::fake::add_function(request, |a| {
            let r = a[0];
            let (actor, text) = (read_u64(r), read_u64(r + 8));
            let slot = u32::from_le_bytes(host_sys::fake::read(r + 16, 4).try_into().unwrap_or_default());
            let (rate, blend) = (f32_at(r + 20), f32_at(r + 28));
            let skip = host_sys::fake::read(r + 32, 1)[0] != 0;
            let Some(controller) = game_core::anim::controller(actor) else { return CallResult::default() };
            let object = anim_slot(controller, u64::from(slot));
            if skip
                && read_u64(object + la_::SLOT_NAME.offset()) != 0
                && mem_text(read_u64(object + la_::SLOT_NAME.offset())) == mem_text(text)
            {
                return CallResult { x0: 1, ..Default::default() };
            }
            let ok = central_play(actor, controller, r + 8, slot, (blend >= 0.0).then_some(blend), Some(rate));
            CallResult { x0: u64::from(ok), ..Default::default() }
        });
        locations::set(Location::anim_request, request);
        let remove = anim_alloc(8);
        host_sys::fake::add_function(remove, |a| {
            let (controller, slot) = (a[0], a[1]);
            if slot >= ANIM_SLOTS {
                return CallResult::default();
            }
            host_sys::fake::write_u64(anim_slot(controller, slot) + la_::SLOT_NAME.offset(), 0);
            CallResult { x0: 1, ..Default::default() }
        });
        locations::set(Location::anim_remove, remove);
        for (loc, kind) in [(Location::anim_setInt, 0), (Location::anim_setFloat, 1), (Location::anim_setBool, 2)] {
            let at = anim_alloc(8);
            host_sys::fake::add_function(at, move |a| {
                // (the variables' record: x0 the variables, which hold their controller's address at +0)
                let (vars, name) = (a[0], mem_text(read_u64(a[1])));
                let controller = read_u64(vars);
                let value = match kind {
                    0 => serde_json::json!(a[2] as u32 as i32),
                    1 => serde_json::json!(0.0),
                    _ => serde_json::json!(a[2] & 1 != 0),
                };
                // (a variable the controller has: a name beginning "Var", of the kind the setter sets)
                let has = name.starts_with("Var")
                    && (kind != 1 || name.starts_with("VarF"))
                    && (kind != 0 || name.starts_with("VarI"));
                if has {
                    VARS.with_borrow_mut(|v| {
                        let list = v.entry(controller).or_default();
                        list.retain(|(n, _)| *n != name);
                        list.push((name, value));
                    });
                }
                CallResult { x0: u64::from(has), ..Default::default() }
            });
            locations::set(loc, at);
        }
    }

    /// A controller as the game keeps one (game_core::layout::anim): nine slots, a graph of the base states.
    fn make_controller(&mut self, components: u64) -> u64 {
        use game_core::layout::anim as la_;
        let (sequence, info, w) = (anim_alloc(0x100), anim_alloc(0x100), anim_alloc(0x400));
        let (records, list) = (anim_alloc(ANIM_SLOTS * la_::SLOT_STRIDE), anim_alloc(0x100));
        host_sys::fake::write_u64(components + la_::COMPONENTS_ANIMATION.offset(), sequence);
        host_sys::fake::write_u64(sequence + la_::COMPONENT_INFO.offset(), info);
        host_sys::fake::write_u64(info + la_::INFO_CONTROLLER.offset(), w);
        host_sys::fake::write_u32(info + la_::INFO_COUNT.offset(), 1);
        host_sys::fake::write_u64(info + la_::INFO_CONTROLLERS.offset(), list);
        host_sys::fake::write_u64(list, w);
        host_sys::fake::write_u32(w + la_::CONTROLLER_SLOT_COUNT.offset(), ANIM_SLOTS as u32);
        host_sys::fake::write_u64(w + la_::CONTROLLER_SLOTS.offset(), records);
        // (the variables record names its controller first: the fake setters read it)
        let vars = anim_alloc(0x100);
        host_sys::fake::write_u64(vars, w);
        host_sys::fake::write_u64(w + la_::CONTROLLER_VARIABLES.offset(), vars);
        for i in 0..ANIM_SLOTS {
            let object = anim_alloc(0x100);
            host_sys::fake::write_u64(records + i * la_::SLOT_STRIDE, object);
            put_f32(object + la_::SLOT_RATE.offset(), 1.0);
            put_f32(object + la_::SLOT_BLEND.offset(), -1.0);
        }
        self.anim_graph(w, &[]);
        w
    }

    /// A controller's graph: the base states and `more`, sorted as the game keeps them.
    fn anim_graph(&mut self, w: u64, more: &[String]) {
        use game_core::layout::anim as la_;
        let mut names: Vec<String> = BASE_STATES.iter().map(|s| (*s).to_owned()).chain(more.iter().cloned()).collect();
        names.sort();
        names.dedup();
        let (graph, blob, header, states) = (
            anim_alloc(0x100),
            anim_alloc(0x100),
            anim_alloc(0x100 + 0x40 * names.len() as u64),
            anim_alloc(192 * (names.len() as u64 + 1)),
        );
        host_sys::fake::write_u64(graph, Location::anim_graph.addr());
        host_sys::fake::write_u64(graph + la_::GRAPH_BLOB.offset(), blob);
        host_sys::fake::write_u64(blob + la_::BLOB_HEADER.offset(), header);
        host_sys::fake::write_u64(blob + la_::BLOB_STATES.offset(), states);
        host_sys::fake::write_u32(header + la_::HEADER_COUNT.offset(), names.len() as u32);
        host_sys::fake::write_u32(header + la_::HEADER_POOL.offset(), 0x100);
        let mut at = 0u32;
        for (i, n) in names.iter().enumerate() {
            host_sys::fake::write_u32(states + i as u64 * la_::STATE_STRIDE, at);
            host_sys::fake::write(header + 0x100 + u64::from(at), n.as_bytes());
            host_sys::fake::write(header + 0x100 + u64::from(at) + n.len() as u64, &[0]);
            at += n.len() as u32 + 1;
        }
        host_sys::fake::write_u64(w + la_::CONTROLLER_GRAPH.offset(), graph);
    }

    /// The controller of the actor of that key (Hero's too: `Player` or an actor of that type).
    fn controller_of(&self, key: &str) -> Option<(u64, u64)> {
        let player = |a: &Actor| {
            let lc = self.life_of(a);
            lc != 0 && mem_text(read_u64(lc + la::LIFE_RESOURCE.offset()) + la::RESOURCE_NAME) == "Player"
        };
        match self.actor(key) {
            Some(a) if player(a) => Some((self.hero, self.hero_controller)),
            Some(a) => Some((a.address, a.controller)),
            None if key == "Player" => Some((self.hero, self.hero_controller)),
            None => None,
        }
    }

    /// `game.setFaces(key, names)`: the actor's graph gets these states too (the face animations among them).
    pub fn set_faces(&mut self, key: &str, names: &[String]) -> bool {
        let Some((_, w)) = self.controller_of(key) else { return false };
        self.anim_graph(w, names);
        true
    }

    /// `game.playAnimation(key, slot, name, blend)`: the game asks the actor's controller to play a state, as its own
    /// animation nodes do (the central play: the mods' rules and the `animated` event, then the slot's state).
    pub fn play_animation(&mut self, key: &str, slot: u32, name: &str, blend: Option<f32>) -> Option<bool> {
        let (actor, w) = self.controller_of(key)?;
        let holder = anim_text(name);
        let cell = anim_text("........");
        host_sys::fake::write_u64(cell, holder);
        Some(central_play(actor, w, cell, slot, blend, None))
    }

    /// `game.animation(key)`: each slot's state, speed, cross-fade and the time it has played (the sum of its speeds).
    pub fn animation(&self, key: &str) -> Option<J> {
        use game_core::layout::anim as la_;
        let (_, w) = self.controller_of(key)?;
        let slots: Vec<J> = (0..ANIM_SLOTS)
            .map(|i| {
                let object = anim_slot(w, i);
                let name = read_u64(object + la_::SLOT_NAME.offset());
                serde_json::json!({
                    "slot": i,
                    "name": (name != 0).then(|| mem_text(name)),
                    "rate": f32_at(object + la_::SLOT_RATE.offset()),
                    "blend": f32_at(object + la_::SLOT_BLEND.offset()),
                    "time": PHASE.with_borrow(|p| p.get(&(w, i as u32)).copied().unwrap_or(0.0)),
                })
            })
            .collect();
        let vars: serde_json::Map<String, J> =
            VARS.with_borrow(|v| v.get(&w).cloned().unwrap_or_default()).into_iter().collect();
        Some(serde_json::json!({ "slots": slots, "variables": vars }))
    }

    /// One actor's update of its animations, in the game's order: the asks made at its entry, the player's reset of its
    /// first slots' speeds, the controller's advance (the site `actors.animAdvance`, then the time stepped by each
    /// slot's speed).
    fn anim_update(&self, actor: u64, controller: u64, player: bool) {
        use game_core::layout::anim as la_;
        game_core::anim::fake_animate(actor, self.hero_sp);
        if player {
            for i in 0..5 {
                let rate = anim_slot(controller, i) + la_::SLOT_RATE.offset();
                if f32_at(rate) >= 0.1 {
                    put_f32(rate, 1.0);
                }
            }
        }
        game_core::anim::fake_advance(controller);
        for i in 0..ANIM_SLOTS {
            let object = anim_slot(controller, i);
            if read_u64(object + la_::SLOT_NAME.offset()) != 0 {
                let r = f32_at(object + la_::SLOT_RATE.offset());
                PHASE.with_borrow_mut(|p| *p.entry((controller, i as u32)).or_insert(0.0) += r);
            }
        }
    }
}
