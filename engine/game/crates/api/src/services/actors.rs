//! `claysong/actors` (actors.c, attach.c, spawn.c): the game's live actors through game-core's actor list, their events,
//! the writes made at each actor's next update, lighting bombs, attaching one actor to another's bone, the mods'
//! answers to the game's behaviour queries, spawning and despawning; posing and holding actors (poses.rs); animations
//! and faces (animations.rs).
//!
//! While a running mod holds `actors.read` (or the service needs the list: a spawn waiting for its key, an attachment,
//! an answer hook), the list is watched and polled after the items' events: `removed`, `spawned`, `died`, then
//! `lifted`, `thrown`, `dropped`, then the frame's hits (`damaged`). With nothing of the kind nothing is read.
//!
//! An actor's handle is the list's (slot, generation): an actor that is gone stays stale. Its key is the same as text,
//! `"<slot>.<generation>"`. A list query's answer is kept for the frame by its fields, so a second call is a lookup
//! (`CallCx::result_key` lets the engine keep the array it made).
//!
//! Writes, lights and despawns are checked at the call and handed to the game after `update`; a stopped mod's queued
//! ones are dropped. Attachments, spawned actors and answer hooks are live effects in the journal.

use std::collections::BTreeMap;
use std::rc::Rc;

use game_sites::MainThread;

use crate::bindings::{
    ActorDamage, ActorEvent, ActorInfo, ActorLiftEvent, ActorQuery, ActorSpawn, ActorsApi, AnimPlayOptions,
    AnimRateOptions, AnimSlots, AnimationRule, AnimationSlot, AnswerFilter, AttachMode, AttachOptions, BehaviourQuery,
    BonePose, BoneState, DamageSourceKind, DespawnOptions, DropKind, EventId, GameMode, HandleType, LiftState,
    Permission, Rotation, Vec3,
};
use crate::call::{CallCx, ModId, Promise};
use crate::error::{ApiError, ApiResult, ErrorClass};
use crate::journal::{LiveKey, Write};
use crate::script::ScriptHost;
use crate::value::{CallbackId, Handle, Json, ToValue, Value};

use game_core::actors::{Actor, ActorWrite, Hit, WriteTarget};

use super::Services;

/// List answers kept a frame.
pub const QUERIES: usize = 16;
/// Writes one mod queues a frame.
pub const WRITES_PER_MOD: usize = 64;
/// Metres from the origin a position may be, on each axis.
pub const POSITION_LIMIT: f64 = 1e6;
/// Degrees an angle may be.
pub const ANGLE_LIMIT: f64 = 3600.0;
/// Metres a second a velocity may be, on each axis.
pub const VELOCITY_LIMIT: f64 = 100.0;
/// A mod's actors attached at once.
pub const ATTACH_PER_MOD: usize = 16;
/// Metres from the bone an offset may be, on each axis.
pub const OFFSET_LIMIT: f64 = 1000.0;
/// A mod's answer hooks at once.
pub const HOOKS_PER_MOD: usize = 8;
/// Every mod's together.
pub const HOOKS_MAX: usize = 64;
/// Actors a hook is asked about a frame.
pub const ANSWER_ACTORS: usize = 32;
/// A mod's actors spawned or waiting at once.
pub const SPAWN_PER_MOD: usize = 64;
/// Spawns a mod asks for ...
pub const SPAWN_RATE: usize = 32;
/// ... in this many frames.
pub const SPAWN_RATE_FRAMES: i64 = 60;
/// Frames a made actor may go unlisted before it is removed and its Promise settles null.
pub const SPAWN_LIST_FRAMES: i64 = 120;
const TOLD_MAX: u32 = 32;
const TEXT_CAP: usize = 64;

pub(crate) fn handle_of(a: &Actor) -> Handle {
    Handle { ty: HandleType::Actor as u16, id: a.handle.id, generation: a.handle.generation }
}

fn game_handle(h: Handle) -> game_core::actors::Handle {
    game_core::actors::Handle { id: h.id, generation: h.generation }
}

/// An actor's key: its handle as text.
pub(crate) fn key_of(a: &Actor) -> String {
    format!("{}.{}", a.handle.id, a.handle.generation)
}

fn v3f(v: [f32; 3]) -> Vec3 {
    Vec3 { x: f64::from(v[0]), y: f64::from(v[1]), z: f64::from(v[2]) }
}

fn lift_state(l: game_core::actors::Lift) -> LiftState {
    use game_core::actors::Lift as L;
    match l {
        L::Free => LiftState::Free,
        L::Lifting => LiftState::Lifting,
        L::Carried => LiftState::Carried,
        L::Thrown => LiftState::Thrown,
        L::Fell => LiftState::Fell,
        L::PuttingDown => LiftState::PuttingDown,
        L::PutDown => LiftState::PutDown,
        L::PuttingAway => LiftState::PuttingAway,
        L::PutAway => LiftState::PutAway,
    }
}

fn finite_within(v: f64, limit: f64) -> bool {
    v.is_finite() && v.abs() <= limit
}

struct Queued {
    owner: ModId,
    /// The permission the write needs when it is made: `actors.write`, or `state.write` for Hero's own.
    perm: &'static str,
    w: ActorWrite,
}

struct Attachment {
    owner: ModId,
    slot: usize,
    child: Handle,
    parent: Handle,
    ending: bool,
    what: String,
    live: LiveKey,
}

struct Hook {
    owner: ModId,
    cb: CallbackId,
    query: game_core::queries::Query,
    filter: AnswerFilter,
    live: LiveKey,
}

struct Spawned {
    owner: Option<ModId>,
    slot: usize,
    promise: Option<Promise>,
    made_frame: Option<i64>,
    key: Option<String>,
    removing: bool,
    live: LiveKey,
}

/// The actors service's state.
#[derive(Default)]
pub(crate) struct ActorsService {
    snapshots: Vec<ActorInfo>,
    snap_frame: i64,
    snap_poll: u64,
    polls: u64,
    answers: Vec<(ActorQuery, u64, Vec<ActorInfo>)>,
    answer_no: u64,
    queued: Vec<Queued>,
    lights: Vec<(ModId, Handle)>,
    attachments: Vec<Attachment>,
    attach_told: u32,
    hooks: Vec<Hook>,
    answering: bool,
    answer_lines: u32,
    spawned: Vec<Spawned>,
    spawn_asked: BTreeMap<ModId, Vec<i64>>,
    despawned: Vec<(ModId, u64, u32)>,
    told_writes: bool,
    told_despawn: bool,
    pub(crate) posings: Vec<super::poses::Posing>,
    pub(crate) holdings: Vec<super::poses::Holding>,
    pub(crate) anims: super::animations::Anims,
}

/// What a poll saw, gathered so the events fire with no borrow held.
#[derive(Default)]
struct Seen {
    out: Vec<(EventId, Actor, Option<DropKind>)>,
}

impl game_core::actors::ActorsSink for Seen {
    fn spawned(&mut self, a: &Actor) {
        self.out.push((EventId::ActorsSpawned, a.clone(), None));
    }
    fn removed(&mut self, a: &Actor) {
        self.out.push((EventId::ActorsRemoved, a.clone(), None));
    }
    fn died(&mut self, a: &Actor) {
        self.out.push((EventId::ActorsDied, a.clone(), None));
    }
    fn lifted(&mut self, a: &Actor) {
        self.out.push((EventId::ActorsLifted, a.clone(), None));
    }
    fn thrown(&mut self, a: &Actor) {
        self.out.push((EventId::ActorsThrown, a.clone(), None));
    }
    fn dropped(&mut self, a: &Actor, fell: bool) {
        self.out.push((EventId::ActorsDropped, a.clone(), Some(if fell { DropKind::Fell } else { DropKind::Put })));
    }
}

fn query_matches(a: &ActorInfo, q: &ActorQuery) -> bool {
    q.r#type.as_ref().is_none_or(|t| &a.r#type == t)
        && q.type_prefix.as_ref().is_none_or(|p| a.r#type.starts_with(p.as_str()))
        && q.file.as_ref().is_none_or(|f| &a.file == f)
        && q.key.as_ref().is_none_or(|k| &a.key == k)
        && q.near.as_ref().is_none_or(|n| match (&a.position, &n.position, n.within) {
            (Some(p), Some(c), Some(w)) => dist2(p, c) <= w * w,
            _ => false,
        })
}

fn dist2(p: &Vec3, c: &crate::bindings::ActorPoint) -> f64 {
    let (x, y, z) = (p.x - c.x.unwrap_or(0.0), p.y - c.y.unwrap_or(0.0), p.z - c.z.unwrap_or(0.0));
    x * x + y * y + z * z
}

impl Services {
    fn actor_info(&self, main: &MainThread, a: &Actor) -> ActorInfo {
        let by = |r: Option<game_core::actors::ActorRef>| {
            r.and_then(|r| game_core::actors::by_address(main, r.address, r.serial)).map(|t| handle_of(&t))
        };
        ActorInfo {
            actor: handle_of(a),
            key: key_of(a),
            r#type: a.type_name.clone(),
            file: a.file.clone(),
            position: a.pos.map(v3f),
            life: a.life.map(i64::from),
            max_life: a.max_life.map(i64::from),
            rotation: a.rot.as_ref().and_then(game_core::actors::rotation_to_angles).map(|g| Rotation {
                yaw: g.yaw,
                pitch: g.pitch,
                roll: g.roll,
            }),
            scale: a.scale.map(v3f),
            velocity: a.vel.map(v3f),
            speed: a.vel.map(|v| v.iter().map(|c| f64::from(*c).powi(2)).sum::<f64>().sqrt()),
            on_ground: a.on_ground,
            visible: a.shown,
            lift: a.lift.map(lift_state),
            target: by(a.target),
            behaviour: a.behaviour.map(|b| b.name.to_owned()),
            frame: self.frame_no(),
        }
    }

    fn lift_event(&self, main: &MainThread, a: &Actor) -> ActorLiftEvent {
        let lifter =
            a.lifter.and_then(|r| game_core::actors::by_address(main, r.address, r.serial)).map(|t| handle_of(&t));
        ActorLiftEvent {
            actor: handle_of(a),
            key: key_of(a),
            r#type: a.type_name.clone(),
            file: a.file.clone(),
            lift: lift_state(a.lift.unwrap_or_default()),
            velocity: None,
            how: None,
            lifter,
            position: a.pos.map(v3f),
            frame: self.frame_no(),
        }
    }

    /// The frame's snapshots of every listed actor, made once (or again after a poll).
    fn snapshots(&self, main: &MainThread) {
        let frame = self.frame_no();
        {
            let s = self.actors.borrow();
            if s.snap_frame == frame && s.snap_poll == s.polls && frame != 0 {
                return;
            }
        }
        let n = game_core::actors::count(main);
        let infos: Vec<ActorInfo> =
            (0..n).filter_map(|i| game_core::actors::at(main, i)).map(|a| self.actor_info(main, &a)).collect();
        let mut s = self.actors.borrow_mut();
        s.snapshots = infos;
        s.snap_frame = frame;
        s.snap_poll = s.polls;
        s.answers.clear();
    }

    /// Hero's life written by `player.set` or `game.flags.set`: the same value to his life component, at his next
    /// update (the flag alone does not hold: the game copies his component into it each frame).
    pub(crate) fn actor_player_life(&self, id: &ModId, life: i64) {
        let Some(hero) = game_core::player::actor() else { return };
        if !game_core::actors::features().contains(game_core::actors::Features::LIFE) {
            return;
        }
        let mut s = self.actors.borrow_mut();
        if s.queued.len() >= game_core::actors::WRITES_MAX / 2 {
            return;
        }
        let mut w = ActorWrite::new(WriteTarget::Address(hero));
        w.life = Some(life.clamp(0, i64::from(i32::MAX)) as i32);
        s.queued.push(Queued { owner: id.clone(), perm: "state.write", w });
    }

    /// `player.setPosition`: Hero moved by his character controller at his next update.
    pub(crate) fn actor_write_position(&self, cx: &CallCx<'_>, hero: u64, p: &Vec3) -> ApiResult<bool> {
        let main = cx.main()?;
        if ![p.x, p.y, p.z].iter().all(|v| finite_within(*v, POSITION_LIMIT)) {
            return Err(ApiError::argument(format!(
                "a position is finite and within {POSITION_LIMIT:.0} m of the origin on each axis"
            )));
        }
        if self.game_mode() != GameMode::Play
            || !game_core::actors::features().contains(game_core::actors::Features::WRITE_POS)
            || game_core::actors::controller(hero).is_none()
        {
            return Ok(false);
        }
        let mut w = ActorWrite::new(WriteTarget::Address(hero));
        w.pos = Some([p.x as f32, p.y as f32, p.z as f32]);
        self.queue_write(main, cx.mod_id, "state.write", w)
    }

    /// A write queued for the frame, merged into one queued before for the same actor by the same mod (never a hit).
    fn queue_write(&self, main: &MainThread, id: &ModId, perm: &'static str, w: ActorWrite) -> ApiResult<bool> {
        let mut s = self.actors.borrow_mut();
        let frame_max = game_core::actors::WRITES_MAX / 2;
        let mine = s.queued.iter().filter(|q| &q.owner == id).count();
        if let Some(q) = s.queued.iter_mut().find(|q| {
            &q.owner == id && q.perm == perm && q.w.target == w.target && q.w.damage.is_none() && w.damage.is_none()
        }) {
            q.w.life = w.life.or(q.w.life);
            q.w.pos = w.pos.or(q.w.pos);
            q.w.rot = w.rot.or(q.w.rot);
            q.w.vel = w.vel.or(q.w.vel);
            q.w.shown = w.shown.or(q.w.shown);
            return Ok(true);
        }
        if mine >= WRITES_PER_MOD || s.queued.len() >= frame_max {
            return Err(ApiError::limit(format!(
                "a mod may write to {WRITES_PER_MOD} actors a frame, and the mods together to {frame_max}"
            )));
        }
        if s.queued.len() >= game_core::actors::writes_room(main) {
            return Err(ApiError::limit(
                "the game's table of writes waiting for their actors is full: try again at a later frame",
            ));
        }
        s.queued.push(Queued { owner: id.clone(), perm, w });
        Ok(true)
    }

    /// The common checks of a listed actor's write: in play, listed and able to take it now; then queued.
    fn queue_checked(&self, cx: &CallCx<'_>, actor: Handle, w: ActorWrite) -> ApiResult<bool> {
        let main = cx.main()?;
        let h = game_handle(actor);
        if game_core::actors::find(main, h).is_none()
            || self.game_mode() != GameMode::Play
            || !game_core::actors::can_write(main, h, w.kinds())
        {
            return Ok(false);
        }
        self.queue_write(main, cx.mod_id, "actors.write", w)
    }

    /// The actors' frame, after the items' events: the list watched and polled, its events fired; spawns followed.
    pub(crate) fn actors_step(&mut self, main: &MainThread, scripts: &mut dyn ScriptHost) {
        let mut read = self.held_by_any_p(Permission::ActorsRead);
        {
            let s = self.actors.get_mut();
            read |= s.spawned.iter().any(|x| x.owner.is_some() && x.key.is_none() && !x.removing);
            read |= !s.attachments.is_empty() || !s.hooks.is_empty();
            read |= !s.posings.is_empty() || !s.holdings.is_empty();
            read |= !s.anims.is_empty();
        }
        let f = game_core::actors::features();
        let watch = read && f.contains(game_core::actors::Features::LIST);
        if watch != game_core::actors::watching() {
            game_core::actors::watch(main, watch);
        }
        // (the subscriptions looked at only while a running mod may read: a frame with none makes no list)
        let damage_listened = self.perms.borrow().running_bits() & Permission::ActorsRead.bit() != 0
            && scripts
                .subscriptions(EventId::ActorsDamaged as u16)
                .iter()
                .any(|(id, _)| self.holds_p(id, Permission::ActorsRead));
        let damage = watch && game_core::rules::features().damage && damage_listened;
        if damage != game_core::rules::damage_watching() {
            let _ = game_core::rules::damage_watch(main, damage);
        }
        let noting = watch && game_core::anim::features().hook && self.animated_listened(scripts);
        if noting != game_core::anim::watching() {
            game_core::anim::watch(main, noting);
        }
        if watch {
            let mut seen = Seen::default();
            game_core::actors::poll(main, &mut seen, self.frame_no());
            self.actors.get_mut().polls += 1;
            for (ev, a, how) in seen.out {
                match ev {
                    EventId::ActorsRemoved => {
                        self.attach_actor_gone(main, handle_of(&a), false);
                        self.poses_actor_gone(main, handle_of(&a));
                        self.anims_actor_gone(main, handle_of(&a));
                    }
                    EventId::ActorsDied => self.attach_actor_gone(main, handle_of(&a), true),
                    _ => {}
                }
                let payload = match ev {
                    EventId::ActorsLifted | EventId::ActorsThrown | EventId::ActorsDropped => {
                        let mut e = self.lift_event(main, &a);
                        if ev == EventId::ActorsThrown && a.thrown != [0.0; 3] {
                            e.velocity = Some(v3f(a.thrown));
                        }
                        e.how = how;
                        e.to_value()
                    }
                    _ => ActorEvent {
                        actor: handle_of(&a),
                        key: key_of(&a),
                        r#type: a.type_name.clone(),
                        file: a.file.clone(),
                        frame: self.frame_no(),
                    }
                    .to_value(),
                };
                scripts.fire(main, self, ev as u16, &payload, None);
            }
            if game_core::rules::damage_watching() {
                self.fire_damage(main, scripts);
            }
            if game_core::anim::watching() {
                self.fire_animated(main, scripts);
            }
        }
        self.spawn_step(main);
        self.answers_step(main, scripts);
        game_core::attach::frame(main);
        game_core::pose::frame(main);
        self.anims_frame(main);
    }

    fn fire_damage(&mut self, main: &MainThread, scripts: &mut dyn ScriptHost) {
        loop {
            let d = game_core::rules::damage_take(main, 64);
            let n = d.len();
            for hit in d {
                let Some(a) = game_core::actors::by_life(main, hit.target) else { continue };
                let src = game_core::actors::by_address(main, hit.source.source, hit.source.source_serial);
                let own = game_core::actors::by_address(main, hit.source.owner, hit.source.owner_serial);
                let e = ActorDamage {
                    actor: handle_of(&a),
                    key: key_of(&a),
                    r#type: a.type_name.clone(),
                    file: a.file.clone(),
                    amount: i64::from(hit.hit),
                    life: i64::from(hit.life),
                    source_kind: hit.from.map(|k| match k {
                        game_core::rules::SourceKind::Player => DamageSourceKind::Player,
                        game_core::rules::SourceKind::Other => DamageSourceKind::Other,
                    }),
                    source_key: src.as_ref().map(key_of),
                    source_type: src.as_ref().map(|s| s.type_name.clone()),
                    owner_key: own.as_ref().map(key_of),
                    owner_type: own.as_ref().map(|s| s.type_name.clone()),
                    frame: self.frame_no(),
                };
                scripts.fire(main, self, EventId::ActorsDamaged as u16, &e.to_value(), None);
            }
            if n < 64 {
                break;
            }
        }
    }

    /// After every update listener (and the flags' writes): the lights and the queued writes handed to the game.
    pub(crate) fn actor_writes_step(&mut self, main: &MainThread) {
        let lights = std::mem::take(&mut self.actors.get_mut().lights);
        for (id, h) in lights {
            if self.runs(&id) && self.holds_p(&id, Permission::ActorsWrite) {
                game_core::actors::light(main, game_handle(h));
            }
        }
        game_core::actors::lights_frame(main);
        let queued = std::mem::take(&mut self.actors.get_mut().queued);
        let w: Vec<ActorWrite> =
            queued.into_iter().filter(|q| self.runs(&q.owner) && self.holds(&q.owner, q.perm)).map(|q| q.w).collect();
        let s = self.actors.get_mut();
        if !w.is_empty() && !s.told_writes {
            s.told_writes = true;
            host_sys::log::info("script runtime: a mod wrote to an actor: made at the actor's next update");
        }
        game_core::actors::writes(main, &w);
        // (the despawns' respawn writes are their mods' writes: the journal's)
        let respawns = game_core::spawn::respawn_writes(main);
        for r in respawns {
            let who = self
                .actors
                .get_mut()
                .despawned
                .iter()
                .find(|(_, a, s)| *a == r.actor && *s == r.serial)
                .map(|(m, _, _)| m.clone());
            if let Some(id) = who {
                self.journal.get_mut().write(
                    main,
                    &id,
                    Write::Placement { id: r.placement, before: r.before, after: r.after },
                );
            }
        }
        if game_core::spawn::despawns() == 0 {
            self.actors.get_mut().despawned.clear();
        }
    }

    /// A stopped mod's queued writes and lights dropped.
    pub(crate) fn actors_gone(&self, id: &ModId) {
        let mut s = self.actors.borrow_mut();
        s.queued.retain(|q| &q.owner != id);
        s.lights.retain(|(m, _)| m != id);
        s.spawn_asked.remove(id);
    }

    // ---- attachments ----

    fn attach_refused(&self, id: &ModId, ty: &str, why: &str) {
        let mut s = self.actors.borrow_mut();
        if s.attach_told >= TOLD_MAX {
            return;
        }
        s.attach_told += 1;
        host_sys::log::info(&format!(
            "mods: {id}: actors.attach of {}: false ({why}){}",
            if ty.is_empty() { "an actor" } else { ty },
            if s.attach_told == TOLD_MAX { "; later attach lines not logged" } else { "" }
        ));
    }

    fn attach_undo(main: &MainThread, a: &mut Attachment) {
        if !a.ending {
            game_core::attach::unbind(main, a.slot);
            a.ending = true;
        }
    }

    fn attach_actor_gone(&self, main: &MainThread, h: Handle, died: bool) {
        let mut s = self.actors.borrow_mut();
        let mut lines = Vec::new();
        for a in &mut s.attachments {
            if a.ending {
                continue;
            }
            if a.child == h {
                if died {
                    lines.push((a.owner.clone(), "the child died: a breakable actor bound into its parent's body may break there; bind it with an offset that keeps it clear, or bind one that does not break", a.what.clone()));
                    Self::attach_undo(main, a);
                } else {
                    lines.push((a.owner.clone(), "the child went", a.what.clone()));
                    game_core::attach::forget(main, a.slot);
                    a.ending = true;
                }
            } else if a.parent == h {
                lines.push((a.owner.clone(), if died { "the parent died" } else { "the parent went" }, a.what.clone()));
                Self::attach_undo(main, a);
            }
        }
        for (id, why, what) in lines {
            if s.attach_told < TOLD_MAX {
                s.attach_told += 1;
                host_sys::log::info(&format!("mods: {id}: an attachment ended ({why}): {what}"));
            }
        }
        // (an ended one's slot is freed once the game is done with it)
        s.attachments.retain(|a| {
            !(a.ending
                && matches!(
                    game_core::attach::poll(main, a.slot),
                    game_core::attach::AttachState::None | game_core::attach::AttachState::Ended(_)
                ))
        });
    }

    fn attach_drop(&self, main: &MainThread, id: &ModId, child: Handle) -> Option<LiveKey> {
        let mut s = self.actors.borrow_mut();
        let a = s.attachments.iter_mut().find(|a| &a.owner == id && !a.ending && a.child == child)?;
        Self::attach_undo(main, a);
        Some(a.live)
    }

    // ---- answers ----

    fn answers_step(&mut self, main: &MainThread, scripts: &mut dyn ScriptHost) {
        let (empty, answering) = {
            let s = self.actors.get_mut();
            (s.hooks.is_empty(), s.answering)
        };
        if empty && !answering {
            return;
        }
        // (hooks whose subscription ended, or whose mod stopped or lost actors.write: gone)
        let hooks = std::mem::take(&mut self.actors.get_mut().hooks);
        let keep: Vec<Hook> = hooks
            .into_iter()
            .filter(|h| {
                self.runs(&h.owner)
                    && self.holds_p(&h.owner, Permission::ActorsWrite)
                    && scripts.callback_live(&h.owner, h.cb)
            })
            .collect();
        self.actors.get_mut().hooks = keep;
        let order = Rc::clone(self.load_order.get_mut());
        let n = game_core::actors::count(main);
        let mut any = false;
        for q in game_core::queries::Query::ALL {
            let mut got: Vec<game_core::queries::QueryAnswer> = Vec::new();
            let mut hooked = 0;
            let hooks: Vec<(ModId, CallbackId, AnswerFilter)> = order
                .iter()
                .flat_map(|id| {
                    self.actors
                        .get_mut()
                        .hooks
                        .iter()
                        .filter(|h| &h.owner == id && h.query == q)
                        .map(|h| (h.owner.clone(), h.cb, h.filter.clone()))
                        .collect::<Vec<_>>()
                })
                .collect();
            for (owner, cb, f) in hooks {
                hooked += 1;
                let mut asked = 0;
                for i in 0..n {
                    if asked >= ANSWER_ACTORS || got.len() >= game_core::queries::ANSWERS_MAX {
                        break;
                    }
                    let Some(a) = game_core::actors::at(main, i) else { continue };
                    let info = self.actor_info(main, &a);
                    let fq = ActorQuery {
                        r#type: f.r#type.clone(),
                        type_prefix: f.type_prefix.clone(),
                        file: f.file.clone(),
                        key: f.key.clone(),
                        ..ActorQuery::default()
                    };
                    if !query_matches(&info, &fq) || got.iter().any(|g| g.actor == a.address) {
                        continue;
                    }
                    asked += 1;
                    let at = format!("claysong/actors answer() hook ({})", query_name(q));
                    match scripts.call_kept(main, self, &owner, cb, &[info.to_value()], &at) {
                        Some(Value::Bool(v)) => {
                            got.push(game_core::queries::QueryAnswer { actor: a.address, value: v })
                        }
                        Some(Value::Null) | None => {}
                        Some(_) => host_sys::log::warn(&format!(
                            "mod runtime: {owner}: {at}: its answer is true or false, or null or undefined for the game's own: nothing answered"
                        )),
                    }
                    if !self.runs(&owner) {
                        break;
                    }
                }
            }
            let published = game_core::queries::set(main, q, &got);
            any |= published > 0;
            let s = self.actors.get_mut();
            if hooked > 0 && s.answer_lines < TOLD_MAX && !got.is_empty() {
                s.answer_lines += 1;
                host_sys::log::info(&format!(
                    "mods: answers: {}: {hooked} hook(s): {} answered ({} true), {published} published for the game's threads",
                    query_name(q),
                    got.len(),
                    got.iter().filter(|g| g.value).count()
                ));
            }
        }
        self.actors.get_mut().answering = any;
    }

    fn actor_hook_drop(&self, id: &ModId, cb: CallbackId) -> Option<LiveKey> {
        let mut s = self.actors.borrow_mut();
        let i = s.hooks.iter().position(|h| &h.owner == id && h.cb == cb)?;
        Some(s.hooks.remove(i).live)
    }

    // ---- spawns ----

    fn spawn_step(&mut self, main: &MainThread) {
        let (none, despawns) = (self.actors.get_mut().spawned.is_empty(), game_core::spawn::despawns());
        if none && despawns == 0 {
            return;
        }
        let mode = self.game_mode();
        let played =
            matches!(mode, GameMode::Play | GameMode::Paused | GameMode::Movie) && self.storage.get_mut().save_open();
        game_core::spawn::play(played);
        let frame = self.frame_no();
        let running: Vec<ModId> = self.running_ids();
        let s = self.actors.get_mut();
        let mut i = 0;
        while i < s.spawned.len() {
            let x = &mut s.spawned[i];
            if x.owner.as_ref().is_some_and(|o| !running.contains(o)) && !x.removing {
                game_core::spawn::remove(x.slot);
                x.removing = true;
                x.promise = None;
            }
            let info = game_core::spawn::poll(x.slot);
            match info.state {
                game_core::spawn::SpawnState::Ended(_) | game_core::spawn::SpawnState::None => {
                    if let Some(p) = x.promise.take() {
                        crate::bindings::resolve::actors_spawn(p, Json::null());
                    }
                    game_core::spawn::release(main, x.slot);
                    s.spawned.swap_remove(i);
                    continue;
                }
                game_core::spawn::SpawnState::Made if x.key.is_none() && !x.removing => {
                    let made = *x.made_frame.get_or_insert(frame);
                    let listed = (0..game_core::actors::count(main))
                        .filter_map(|k| game_core::actors::at(main, k))
                        .find(|a| a.address == info.actor);
                    if let Some(a) = listed {
                        let key = key_of(&a);
                        if let Some(p) = x.promise.take() {
                            crate::bindings::resolve::actors_spawn(
                                p,
                                Json::parse(&format!("{key:?}")).unwrap_or_else(|_| Json::null()),
                            );
                        }
                        x.key = Some(key);
                    } else if frame - made >= SPAWN_LIST_FRAMES {
                        host_sys::log::warn(&format!(
                            "mods: actors.spawn: an actor {} asked for was made but never listed: removed",
                            x.owner.as_ref().map_or("a gone mod".into(), ToString::to_string)
                        ));
                        game_core::spawn::remove(x.slot);
                        x.removing = true;
                        if let Some(p) = x.promise.take() {
                            crate::bindings::resolve::actors_spawn(p, Json::null());
                        }
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }

    fn spawn_drop(&self, id: &ModId, slot: usize) {
        let mut s = self.actors.borrow_mut();
        if let Some(x) = s.spawned.iter_mut().find(|x| x.owner.as_ref() == Some(id) && x.slot == slot) {
            x.owner = None;
            x.promise = None;
            if !x.removing {
                game_core::spawn::remove(x.slot);
                x.removing = true;
            }
        }
    }
}

fn query_name(q: game_core::queries::Query) -> &'static str {
    match q {
        game_core::queries::Query::Dead => "isDead",
        game_core::queries::Query::Thrown => "isThrown",
        game_core::queries::Query::Put => "isPutAway",
    }
}

fn text_ok(s: &str) -> bool {
    !s.is_empty() && s.len() < TEXT_CAP && !s.contains('\0')
}

impl ActorsApi for Services {
    fn list(&self, cx: &mut CallCx<'_>, filter: &ActorQuery) -> ApiResult<Vec<ActorInfo>> {
        let main = cx.main()?;
        let mut q = filter.clone();
        // (a mod's own actor by its id, as its type or its file: its game name)
        if let Some(t) = &q.r#type
            && t.contains(':')
            && let Some(n) = self.content_resolve(cx.mod_id, t)
        {
            q.r#type = Some(n);
        }
        if let Some(f) = &q.file
            && f.contains(':')
            && let Some(n) = self.content_resolve(cx.mod_id, f)
        {
            q.file = Some(n);
        }
        if let Some(n) = &q.near {
            let p = n.position.as_ref();
            if p.is_none_or(|p| p.x.is_none() || p.y.is_none() || p.z.is_none()) || n.within.is_none() {
                return Err(ApiError::argument("near is { position: { x, y, z }, within }, every field given"));
            }
            let w = n.within.unwrap_or(0.0);
            if !(0.0..=100_000.0).contains(&w) {
                return Err(ApiError::argument(format!("near.within is 0 to 100,000 metres, not {w}")));
            }
        }
        if q.nearest == Some(true) && q.near.is_none() {
            return Err(ApiError::argument("nearest needs near: the point to be nearest to"));
        }
        if let Some(l) = q.limit
            && !(1..=game_core::actors::ACTORS_MAX as i64).contains(&l)
        {
            return Err(ApiError::argument(format!("limit is 1 to {}, not {l}", game_core::actors::ACTORS_MAX)));
        }
        self.snapshots(main);
        let mut s = self.actors.borrow_mut();
        if let Some((_, n, items)) = s.answers.iter().find(|(k, _, _)| k == &q) {
            cx.result_key = *n;
            return Ok(items.clone());
        }
        let limit = q.limit.map_or(usize::MAX, |l| l as usize);
        let mut out: Vec<ActorInfo> = s.snapshots.iter().filter(|a| query_matches(a, &q)).cloned().collect();
        if q.nearest == Some(true)
            && let Some(c) = q.near.as_ref().and_then(|n| n.position.clone())
        {
            // (a stable sort: the list's order where two are as near)
            out.sort_by(|a, b| {
                let (da, db) = (
                    a.position.as_ref().map_or(f64::MAX, |p| dist2(p, &c)),
                    b.position.as_ref().map_or(f64::MAX, |p| dist2(p, &c)),
                );
                da.total_cmp(&db)
            });
        }
        out.truncate(limit);
        if s.answers.len() == QUERIES {
            s.answers.remove(0);
        }
        s.answer_no += 1;
        let n = s.answer_no;
        s.answers.push((q, n, out.clone()));
        cx.result_key = n;
        Ok(out)
    }

    fn info(&self, cx: &mut CallCx<'_>, actor: Handle) -> ApiResult<Option<ActorInfo>> {
        let main = cx.main()?;
        Ok(game_core::actors::find(main, game_handle(actor)).map(|a| self.actor_info(main, &a)))
    }

    fn alive(&self, cx: &mut CallCx<'_>, actor: Handle) -> ApiResult<bool> {
        let main = cx.main()?;
        Ok(game_core::actors::find(main, game_handle(actor)).is_some())
    }

    fn damage(&self, cx: &mut CallCx<'_>, actor: Handle, amount: i64, source: Handle) -> ApiResult<bool> {
        let main = cx.main()?;
        let max = game_core::layout::actors::DAMAGE_MAX;
        if !(1..=i64::from(max)).contains(&amount) {
            return Err(ApiError::argument(format!("damage is 1 to {max} quarter hearts")));
        }
        if game_core::actors::find(main, game_handle(source)).is_none() {
            return Ok(false);
        }
        let mut w = ActorWrite::new(WriteTarget::Listed(game_handle(actor)));
        w.damage = Some(Hit { amount: amount as i32, source: game_handle(source) });
        self.queue_checked(cx, actor, w)
    }

    fn set_life(&self, cx: &mut CallCx<'_>, actor: Handle, life: i64) -> ApiResult<bool> {
        let main = cx.main()?;
        let a = game_core::actors::find(main, game_handle(actor));
        if let Some(max) = a.as_ref().and_then(|a| a.max_life)
            && !(1..=i64::from(max)).contains(&life)
        {
            return Err(ApiError::argument(format!(
                "an actor's life is 1 to its maxLife ({max}), not {life} (0 is not set: a defeat is the game's)"
            )));
        }
        let mut w = ActorWrite::new(WriteTarget::Listed(game_handle(actor)));
        w.life = Some(life.clamp(0, i64::from(i32::MAX)) as i32);
        self.queue_checked(cx, actor, w)
    }

    fn set_position(&self, cx: &mut CallCx<'_>, actor: Handle, position: &Vec3) -> ApiResult<bool> {
        let p = [position.x, position.y, position.z];
        if !p.iter().all(|v| finite_within(*v, POSITION_LIMIT)) {
            return Err(ApiError::argument(format!(
                "a position is finite and within {POSITION_LIMIT:.0} m of the origin on each axis"
            )));
        }
        let mut w = ActorWrite::new(WriteTarget::Listed(game_handle(actor)));
        w.pos = Some(p.map(|v| v as f32));
        self.queue_checked(cx, actor, w)
    }

    fn set_rotation(&self, cx: &mut CallCx<'_>, actor: Handle, rotation: &Rotation) -> ApiResult<bool> {
        if ![rotation.yaw, rotation.pitch, rotation.roll].iter().all(|v| finite_within(*v, ANGLE_LIMIT)) {
            return Err(ApiError::argument(format!(
                "a rotation's angles are finite and within {ANGLE_LIMIT:.0} degrees"
            )));
        }
        let mut w = ActorWrite::new(WriteTarget::Listed(game_handle(actor)));
        w.rot = Some(game_core::actors::rotation_from_angles(rotation.yaw, rotation.pitch, rotation.roll));
        self.queue_checked(cx, actor, w)
    }

    fn set_velocity(&self, cx: &mut CallCx<'_>, actor: Handle, velocity: &Vec3) -> ApiResult<bool> {
        let v = [velocity.x, velocity.y, velocity.z];
        if !v.iter().all(|c| finite_within(*c, VELOCITY_LIMIT)) {
            return Err(ApiError::argument(format!(
                "a velocity is finite and within {VELOCITY_LIMIT:.0} m/s on each axis"
            )));
        }
        let mut w = ActorWrite::new(WriteTarget::Listed(game_handle(actor)));
        w.vel = Some(v.map(|c| c as f32));
        self.queue_checked(cx, actor, w)
    }

    fn set_visible(&self, cx: &mut CallCx<'_>, actor: Handle, visible: bool) -> ApiResult<bool> {
        let mut w = ActorWrite::new(WriteTarget::Listed(game_handle(actor)));
        w.shown = Some(visible);
        self.queue_checked(cx, actor, w)
    }

    fn light(&self, cx: &mut CallCx<'_>, actor: Handle) -> ApiResult<bool> {
        let main = cx.main()?;
        if self.game_mode() != GameMode::Play || !game_core::actors::can_light(main, game_handle(actor)) {
            return Ok(false);
        }
        let mut s = self.actors.borrow_mut();
        if s.lights.iter().any(|(_, h)| *h == actor) {
            return Ok(true);
        }
        if s.lights.len() >= game_core::actors::LIGHTS_MAX {
            return Ok(false);
        }
        s.lights.push((cx.mod_id.clone(), actor));
        Ok(true)
    }

    fn spawn(&self, cx: &mut CallCx<'_>, actor: &ActorSpawn, promise: Promise) -> ApiResult<()> {
        let main = cx.main()?;
        let shape = || {
            ApiError::argument(
                "an actor to spawn is { type, position: { x, y, z }, rotation? }: type and position given",
            )
        };
        let t = actor.r#type.as_deref().ok_or_else(shape)?;
        let p = actor.position.as_ref().ok_or_else(shape)?;
        let (Some(x), Some(y), Some(z)) = (p.x, p.y, p.z) else { return Err(shape()) };
        let ty = if t.contains(':') {
            self.content_resolve(cx.mod_id, t)
                .ok_or_else(|| ApiError::argument(format!("{t:?} is not an actor of this mod's content")))?
        } else {
            t.to_owned()
        };
        let cap = game_core::spawn::NAME_MAX;
        if ty.is_empty() || ty.len() >= cap || !ty.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
            return Err(ApiError::argument(format!(
                "an actor's type is 1 to {} letters, digits and _ (the game's own name of its actor file, as Obj_Pot_Middle), or :id for the mod's own",
                cap - 1
            )));
        }
        if ![x, y, z].iter().all(|v| finite_within(*v, POSITION_LIMIT)) {
            return Err(ApiError::argument(format!(
                "a position is finite and within {POSITION_LIMIT:.0} m of the origin on each axis"
            )));
        }
        let r = actor.rotation.clone().unwrap_or_default();
        let (yaw, pitch, roll) = (r.yaw.unwrap_or(0.0), r.pitch.unwrap_or(0.0), r.roll.unwrap_or(0.0));
        if ![yaw, pitch, roll].iter().all(|v| finite_within(*v, ANGLE_LIMIT)) {
            return Err(ApiError::argument(format!(
                "a rotation's angles are finite and within {ANGLE_LIMIT:.0} degrees"
            )));
        }
        let id = cx.mod_id.clone();
        let frame = self.frame_no();
        {
            let s = self.actors.borrow();
            if s.spawned.iter().filter(|x| x.owner.as_ref() == Some(&id)).count() >= SPAWN_PER_MOD {
                return Err(ApiError::limit(format!(
                    "a mod has at most {SPAWN_PER_MOD} actors spawned or waiting at once (remove one first)"
                )));
            }
            let asked =
                s.spawn_asked.get(&id).map_or(0, |v| v.iter().filter(|f| frame - **f < SPAWN_RATE_FRAMES).count());
            if asked >= SPAWN_RATE {
                return Err(ApiError::limit(format!(
                    "a mod asks for at most {SPAWN_RATE} actors in {SPAWN_RATE_FRAMES} frames"
                )));
            }
        }
        let played = matches!(self.game_mode(), GameMode::Play | GameMode::Paused | GameMode::Movie);
        let slot = if played {
            let rot = game_core::actors::rotation_from_angles(yaw, pitch, roll);
            Some(game_core::spawn::ask(main, &ty, &[x as f32, y as f32, z as f32], &rot).ok_or_else(|| {
                ApiError::limit(format!(
                    "the mods together have {} actors spawned or waiting, the most there may be",
                    game_core::spawn::SLOTS
                ))
            })?)
        } else {
            None
        };
        {
            let mut s = self.actors.borrow_mut();
            let v = s.spawn_asked.entry(id.clone()).or_default();
            v.retain(|f| frame - *f < SPAWN_RATE_FRAMES);
            v.push(frame);
        }
        // (outside play nothing is asked: the Promise settles null)
        let Some(slot) = slot else {
            crate::bindings::resolve::actors_spawn(promise, Json::null());
            return Ok(());
        };
        let owner = id.clone();
        let live = self.live_add(main, &id, format!("a spawned {ty}"), move |s, _| s.spawn_drop(&owner, slot));
        self.actors.borrow_mut().spawned.push(Spawned {
            owner: Some(id),
            slot,
            promise: Some(promise),
            made_frame: None,
            key: None,
            removing: false,
            live,
        });
        Ok(())
    }

    fn remove(&self, cx: &mut CallCx<'_>, key: &str) -> ApiResult<bool> {
        let live = {
            let mut s = self.actors.borrow_mut();
            let Some(x) = s
                .spawned
                .iter_mut()
                .find(|x| x.owner.as_ref() == Some(cx.mod_id) && !x.removing && x.key.as_deref() == Some(key))
            else {
                return Ok(false);
            };
            game_core::spawn::remove(x.slot);
            x.removing = true;
            x.live
        };
        self.live_end(live);
        Ok(true)
    }

    fn despawn(&self, cx: &mut CallCx<'_>, actor: Handle, options: &DespawnOptions) -> ApiResult<bool> {
        let main = cx.main()?;
        let a = game_core::actors::find(main, game_handle(actor));
        if a.as_ref().is_some_and(|a| a.type_name == "Player") {
            return Err(ApiError::argument("Hero is never despawned: he is the game's"));
        }
        let Some(a) = a else { return Ok(false) };
        if self.game_mode() != GameMode::Play || Some(a.address) == game_core::player::actor() {
            return Ok(false);
        }
        if a.lift.is_some_and(game_core::actors::Lift::is_bound) || game_core::actors::held(a.address) {
            return Ok(false);
        }
        let respawn = match options.respawn {
            None => game_core::spawn::Respawn::Game,
            Some(true) => game_core::spawn::Respawn::Back,
            Some(false) => game_core::spawn::Respawn::Never,
        };
        let done = game_core::spawn::despawn(main, a.address, a.serial, options.fade == Some(true), respawn);
        if done {
            let mut s = self.actors.borrow_mut();
            if respawn != game_core::spawn::Respawn::Game
                && !s.despawned.iter().any(|(_, ad, se)| *ad == a.address && *se == a.serial)
            {
                if s.despawned.len() >= game_core::spawn::DESPAWNS {
                    s.despawned.remove(0);
                }
                s.despawned.push((cx.mod_id.clone(), a.address, a.serial));
            }
            if !s.told_despawn {
                s.told_despawn = true;
                host_sys::log::info(&format!(
                    "mods: {}: an actor of the game's is despawned: deleted at Hero's next update",
                    cx.mod_id
                ));
            }
            drop(s);
            game_core::spawn::play(self.storage.borrow().save_open());
        }
        Ok(done)
    }

    fn attach(&self, cx: &mut CallCx<'_>, child: Handle, parent: Handle, options: &AttachOptions) -> ApiResult<bool> {
        let main = cx.main()?;
        let id = cx.mod_id.clone();
        let bone = options.bone.as_deref().unwrap_or_default();
        if bone.is_empty() || bone.len() >= game_core::attach::BONE_MAX {
            return Err(ApiError::argument(format!(
                "options.bone is the bone's name, 1 to {} bytes: it must be given",
                game_core::attach::BONE_MAX - 1
            )));
        }
        if !bone.bytes().all(|c| (0x21..=0x7e).contains(&c)) {
            return Err(ApiError::argument(
                "options.bone is printable ASCII with no space, as the game's models name their bones",
            ));
        }
        let off = options.offset.clone();
        if let Some(p) = &off
            && ![p.x, p.y, p.z].iter().all(|v| v.is_some_and(|v| finite_within(v, OFFSET_LIMIT)))
        {
            return Err(ApiError::argument(format!(
                "options.offset is {{ x, y, z }}, each finite and within {OFFSET_LIMIT:.0} m"
            )));
        }
        let r = options.rotation.clone().unwrap_or_default();
        let (yaw, pitch, roll) = (r.yaw.unwrap_or(0.0), r.pitch.unwrap_or(0.0), r.roll.unwrap_or(0.0));
        if ![yaw, pitch, roll].iter().all(|v| finite_within(*v, ANGLE_LIMIT)) {
            return Err(ApiError::argument(format!(
                "options.rotation's angles are finite and within {ANGLE_LIMIT:.0} degrees"
            )));
        }
        if child == parent {
            return Err(ApiError::argument("an actor is not attached to itself"));
        }
        let c = game_core::actors::find(main, game_handle(child));
        let pa = game_core::actors::find(main, game_handle(parent));
        if c.as_ref().is_some_and(|c| c.type_name == "Player") {
            return Err(ApiError::argument(
                "Hero is never attached: his place is the game's and player.setPosition's (he can be a parent)",
            ));
        }
        {
            let s = self.actors.borrow();
            if let Some(o) = s.attachments.iter().find(|a| a.owner != id && !a.ending && a.child == child) {
                return Err(ApiError::argument(format!(
                    "the actor is attached by another mod ({}): it stays as that mod attached it",
                    o.owner
                )));
            }
        }
        let (Some(c), Some(pa)) = (c, pa) else {
            self.attach_refused(&id, "", "the child or the parent is not listed now");
            return Ok(false);
        };
        if self.game_mode() != GameMode::Play {
            self.attach_refused(&id, &c.type_name, "not in play");
            return Ok(false);
        }
        let again = self.actors.borrow().attachments.iter().any(|a| a.owner == id && !a.ending && a.child == child);
        if !again && c.lift.is_some_and(game_core::actors::Lift::is_bound) {
            self.attach_refused(&id, &c.type_name, "its lifter holds it");
            return Ok(false);
        }
        if !again && let Some(why) = game_core::attach::why_not(c.address) {
            self.attach_refused(&id, &c.type_name, &why);
            return Ok(false);
        }
        if !game_core::attach::parent_ok(pa.address) {
            self.attach_refused(&id, &c.type_name, "the parent is not a live GameActor now");
            return Ok(false);
        }
        {
            let s = self.actors.borrow();
            let count = s.attachments.iter().filter(|a| a.owner == id && !a.ending).count();
            if !again && count >= ATTACH_PER_MOD {
                return Err(ApiError::limit(format!(
                    "a mod has at most {ATTACH_PER_MOD} actors attached at once (detach one first)"
                )));
            }
            if s.attachments.len() >= game_core::attach::SLOTS {
                return Err(ApiError::limit(format!(
                    "the mods together have {} actors attached, the most there may be",
                    game_core::attach::SLOTS
                )));
            }
        }
        let rot = game_core::actors::rotation_from_angles(yaw, pitch, roll);
        let t =
            off.map_or([0.0; 3], |p| [p.x.unwrap_or(0.0) as f32, p.y.unwrap_or(0.0) as f32, p.z.unwrap_or(0.0) as f32]);
        let mut offset = [0f32; 12];
        for row in 0..3 {
            offset[4 * row..4 * row + 3].copy_from_slice(&rot[3 * row..3 * row + 3]);
            offset[4 * row + 3] = t[row];
        }
        let mode = match options.mode.unwrap_or(AttachMode::Follow) {
            AttachMode::Follow => game_core::attach::AttachMode::Follow,
            AttachMode::Upright => game_core::attach::AttachMode::Upright,
            AttachMode::Position => game_core::attach::AttachMode::Position,
            AttachMode::ModelTurn => game_core::attach::AttachMode::ModelTurn,
            AttachMode::Scaled => game_core::attach::AttachMode::Scaled,
            AttachMode::PositionScaled => game_core::attach::AttachMode::PositionScaled,
        };
        if again && let Some(k) = self.attach_drop(main, &id, child) {
            self.live_end(k);
        }
        let ask =
            game_core::attach::AttachAsk { child: c.address, parent: pa.address, bone: bone.to_owned(), mode, offset };
        let Some(slot) = game_core::attach::bind(main, &ask) else {
            self.attach_refused(
                &id,
                &c.type_name,
                "the game's side took no slot (no model bind now, or no memory for the request)",
            );
            return Ok(false);
        };
        let what = format!(
            "{} to {}'s {bone}",
            if c.type_name.is_empty() { "an actor" } else { &c.type_name },
            if pa.type_name.is_empty() { "actor" } else { &pa.type_name }
        );
        let owner = id.clone();
        let live = self.live_add(main, &id, format!("an attachment: {what}"), move |s, main| {
            s.attach_drop(main, &owner, child);
        });
        self.actors.borrow_mut().attachments.push(Attachment {
            owner: id,
            slot,
            child,
            parent,
            ending: false,
            what,
            live,
        });
        Ok(true)
    }

    fn detach(&self, cx: &mut CallCx<'_>, child: Handle) -> ApiResult<bool> {
        let main = cx.main()?;
        match self.attach_drop(main, cx.mod_id, child) {
            Some(k) => {
                self.live_end(k);
                Ok(true)
            }
            None => Ok(false),
        }
    }

    fn attached(&self, cx: &mut CallCx<'_>, child: Handle) -> ApiResult<bool> {
        let main = cx.main()?;
        let s = self.actors.borrow();
        let Some(a) = s.attachments.iter().find(|a| &a.owner == cx.mod_id && !a.ending && a.child == child) else {
            return Ok(false);
        };
        Ok(matches!(
            game_core::attach::poll(main, a.slot),
            game_core::attach::AttachState::Asked | game_core::attach::AttachState::Made
        ))
    }

    fn pose(&self, cx: &mut CallCx<'_>, actor: Handle) -> ApiResult<Option<Vec<BoneState>>> {
        self.pose_read(cx, actor)
    }

    fn pose_bone(&self, cx: &mut CallCx<'_>, actor: Handle, pose: &BonePose) -> ApiResult<bool> {
        Services::pose_bone(self, cx, actor, pose)
    }

    fn set_pose(&self, cx: &mut CallCx<'_>, actor: Handle, bones: &[BonePose]) -> ApiResult<bool> {
        self.pose_set(cx, actor, bones)
    }

    fn clear_pose(&self, cx: &mut CallCx<'_>, actor: Handle) -> ApiResult<bool> {
        self.pose_clear(cx, actor)
    }

    fn freeze(&self, cx: &mut CallCx<'_>, actor: Handle, frozen: bool) -> ApiResult<bool> {
        self.pose_freeze(cx, actor, frozen)
    }

    fn anim_slots(&self, _cx: &mut CallCx<'_>) -> ApiResult<AnimSlots> {
        Ok(Self::anim_slots_value())
    }

    fn animation(&self, cx: &mut CallCx<'_>, actor: Handle) -> ApiResult<Option<Vec<AnimationSlot>>> {
        self.animation_read(cx, actor)
    }

    fn face_names(&self, cx: &mut CallCx<'_>, actor: Handle) -> ApiResult<Option<Vec<String>>> {
        self.anim_face_names(cx, actor)
    }

    fn play(
        &self,
        cx: &mut CallCx<'_>,
        actor: Handle,
        slot: i64,
        name: &str,
        options: &AnimPlayOptions,
    ) -> ApiResult<bool> {
        self.anim_play(cx, actor, slot, name, options)
    }

    fn stop_animation(
        &self,
        cx: &mut CallCx<'_>,
        actor: Handle,
        slot: i64,
        options: &AnimPlayOptions,
    ) -> ApiResult<bool> {
        self.anim_stop(cx, actor, slot, options)
    }

    fn expression(&self, cx: &mut CallCx<'_>, actor: Handle, name: &str, options: &AnimPlayOptions) -> ApiResult<bool> {
        self.anim_expression(cx, actor, name, options)
    }

    fn set_anim_rate(&self, cx: &mut CallCx<'_>, actor: Handle, slot: i64, rate: f64) -> ApiResult<bool> {
        self.anim_set_rate(cx, actor, slot, rate)
    }

    fn clear_anim_rate(&self, cx: &mut CallCx<'_>, actor: Handle, options: &AnimRateOptions) -> ApiResult<bool> {
        self.anim_clear_rate(cx, actor, options)
    }

    fn set_anim_var(&self, cx: &mut CallCx<'_>, actor: Handle, name: &str, value: &Json) -> ApiResult<bool> {
        self.anim_set_var(cx, actor, name, value)
    }

    fn set_animation_rules(&self, cx: &mut CallCx<'_>, rules: &[AnimationRule]) -> ApiResult<bool> {
        self.anim_set_rules(cx, rules)
    }

    fn clear_animation_rules(&self, cx: &mut CallCx<'_>) -> ApiResult<bool> {
        self.anim_clear_rules(cx)
    }

    fn answer(
        &self,
        cx: &mut CallCx<'_>,
        query: BehaviourQuery,
        filter: &AnswerFilter,
        r#fn: CallbackId,
    ) -> ApiResult<()> {
        let main = cx.main()?;
        let id = cx.mod_id.clone();
        if filter.r#type.is_none() && filter.type_prefix.is_none() && filter.file.is_none() && filter.key.is_none() {
            return Err(ApiError::argument(
                "the filter names a type, a typePrefix, a file or a key: a hook is called only for the actors it is about",
            ));
        }
        let mut f = filter.clone();
        if let Some(t) = &filter.r#type {
            f.r#type = Some(
                if t.contains(':') { self.content_resolve(&id, t) } else { text_ok(t).then(|| t.clone()) }.ok_or_else(
                    || {
                        ApiError::argument(format!(
                            "filter.type is an actor's type of 1 to {} bytes, or :id for one of the mod's own",
                            TEXT_CAP - 1
                        ))
                    },
                )?,
            );
        }
        if let Some(t) = &filter.file {
            f.file = Some(
                if t.contains(':') { self.content_resolve(&id, t) } else { text_ok(t).then(|| t.clone()) }.ok_or_else(
                    || {
                        ApiError::argument(format!(
                            "filter.file is an actor file's name of 1 to {} bytes, or :id for one of the mod's own",
                            TEXT_CAP - 1
                        ))
                    },
                )?,
            );
        }
        if filter.type_prefix.as_deref().is_some_and(|p| !text_ok(p)) {
            return Err(ApiError::argument(format!("filter.typePrefix is 1 to {} bytes", TEXT_CAP - 1)));
        }
        if filter.key.as_deref().is_some_and(|k| !text_ok(k)) {
            return Err(ApiError::argument("filter.key is an actor's key (ActorInfo.key)"));
        }
        let q = match query {
            BehaviourQuery::IsDead => game_core::queries::Query::Dead,
            BehaviourQuery::IsThrown => game_core::queries::Query::Thrown,
            BehaviourQuery::IsPutAway => game_core::queries::Query::Put,
        };
        if !game_core::queries::has(q) {
            return Err(ApiError::new(
                ErrorClass::NotAvailable,
                format!("this game build has no query {} to answer", query.name()),
            ));
        }
        {
            let s = self.actors.borrow();
            if s.hooks.iter().filter(|h| h.owner == id).count() >= HOOKS_PER_MOD || s.hooks.len() >= HOOKS_MAX {
                return Err(ApiError::limit(format!(
                    "a mod has at most {HOOKS_PER_MOD} answer hooks at once, the mods together {HOOKS_MAX} (stop one first)"
                )));
            }
        }
        let owner = id.clone();
        let live = self.live_add(main, &id, format!("an answer hook ({})", query.name()), move |s, _| {
            s.actor_hook_drop(&owner, r#fn);
        });
        self.actors.borrow_mut().hooks.push(Hook { owner: id, cb: r#fn, query: q, filter: f, live });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(ty: &str, x: f64) -> ActorInfo {
        ActorInfo {
            actor: Handle { ty: HandleType::Actor as u16, id: 1, generation: 1 },
            key: "1.1".into(),
            r#type: ty.into(),
            file: "F".into(),
            position: Some(Vec3 { x, y: 0.0, z: 0.0 }),
            life: None,
            max_life: None,
            rotation: None,
            scale: None,
            velocity: None,
            speed: None,
            on_ground: None,
            visible: None,
            lift: None,
            target: None,
            behaviour: None,
            frame: 0,
        }
    }

    #[test]
    fn a_query_matches_by_type_prefix_and_distance() {
        let a = info("Enemy_Octorok", 3.0);
        let mut q = ActorQuery { type_prefix: Some("Enemy_".into()), ..ActorQuery::default() };
        assert!(query_matches(&a, &q));
        q.near = Some(crate::bindings::ActorNear {
            position: Some(crate::bindings::ActorPoint { x: Some(0.0), y: Some(0.0), z: Some(0.0) }),
            within: Some(2.0),
        });
        assert!(!query_matches(&a, &q), "3 m away, within 2");
        q.near.as_mut().unwrap().within = Some(3.0);
        assert!(query_matches(&a, &q));
    }
}
