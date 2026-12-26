//! `claysong/actors`' poses and holds: an actor's bones read (`pose`) and posed (`poseBone`, `clearPose`), and an actor
//! held still (`freeze`), over `game_core::pose`. Each pose and hold is a live effect in the journal: a mod that stops
//! takes its poses and holds with it. One mod poses an actor at once; holds of several mods stand together, and the
//! actor moves again when none is left. An actor the list removes ends every pose and hold of it.

use game_sites::MainThread;

use crate::bindings::{BonePose, BoneState, GameMode, PoseMode, Rotation, Vec3};
use crate::call::{CallCx, ModId};
use crate::error::{ApiError, ApiResult};
use crate::journal::LiveKey;
use crate::value::Handle;

use super::Services;
use super::actors::{ANGLE_LIMIT, OFFSET_LIMIT};

/// A mod's actors posed at once.
pub const POSES_PER_MOD: usize = 16;
/// A mod's actors held at once.
pub const HOLDS_PER_MOD: usize = 64;
/// A pose's scale, each axis, at least ...
pub const SCALE_MIN: f64 = 0.01;
/// ... and at most.
pub const SCALE_MAX: f64 = 100.0;
/// The highest bone index a pose may name.
pub const INDEX_MAX: i64 = 1023;

/// One mod's pose of one actor.
pub(crate) struct Posing {
    owner: ModId,
    actor: Handle,
    address: u64,
    live: LiveKey,
}

/// One mod's hold of one actor.
pub(crate) struct Holding {
    owner: ModId,
    actor: Handle,
    address: u64,
    live: LiveKey,
}

fn v3(v: [f32; 3]) -> Vec3 {
    Vec3 { x: f64::from(v[0]), y: f64::from(v[1]), z: f64::from(v[2]) }
}

fn finite_within(v: f64, limit: f64) -> bool {
    v.is_finite() && v.abs() <= limit
}

#[allow(clippy::cast_possible_truncation, reason = "checked within their limits: the game's f32")]
fn three(p: &crate::bindings::ActorPoint, def: f64) -> [f32; 3] {
    [p.x.unwrap_or(def) as f32, p.y.unwrap_or(def) as f32, p.z.unwrap_or(def) as f32]
}

/// A bone's pose checked and made the game side's.
pub(crate) fn check_bone(b: &BonePose) -> ApiResult<game_core::pose::BonePose> {
    let bone = match (&b.bone, b.index) {
        (Some(name), None) => {
            if !game_core::pose::name_ok(name) {
                return Err(ApiError::argument(format!(
                    "pose.bone is the bone's name, 1 to {} bytes of printable ASCII with no space",
                    game_core::pose::NAME_MAX - 1
                )));
            }
            game_core::pose::BoneRef::Name(name.clone())
        }
        (None, Some(n)) if (0..=INDEX_MAX).contains(&n) => {
            game_core::pose::BoneRef::Index(u16::try_from(n).unwrap_or(0))
        }
        (None, Some(_)) => {
            return Err(ApiError::argument(format!("pose.index is 0 to {INDEX_MAX}")));
        }
        _ => {
            return Err(ApiError::argument("pose names its bone by `bone` or by `index`: one of the two"));
        }
    };
    let rotation = match &b.rotation {
        None => None,
        Some(r) => {
            let (yaw, pitch, roll) = (r.yaw.unwrap_or(0.0), r.pitch.unwrap_or(0.0), r.roll.unwrap_or(0.0));
            if ![yaw, pitch, roll].iter().all(|v| finite_within(*v, ANGLE_LIMIT)) {
                return Err(ApiError::argument(format!(
                    "pose.rotation's angles are finite and within {ANGLE_LIMIT:.0} degrees"
                )));
            }
            Some(game_core::actors::rotation_from_angles(yaw, pitch, roll))
        }
    };
    let translation = match &b.translation {
        None => None,
        Some(p) => {
            if ![p.x, p.y, p.z].iter().all(|v| finite_within(v.unwrap_or(0.0), OFFSET_LIMIT)) {
                return Err(ApiError::argument(format!(
                    "pose.translation is {{ x, y, z }}, each finite and within {OFFSET_LIMIT:.0}"
                )));
            }
            Some(three(p, 0.0))
        }
    };
    let scale = match &b.scale {
        None => None,
        Some(p) => {
            if ![p.x, p.y, p.z]
                .iter()
                .all(|v| v.unwrap_or(1.0).is_finite() && (SCALE_MIN..=SCALE_MAX).contains(&v.unwrap_or(1.0)))
            {
                return Err(ApiError::argument(format!(
                    "pose.scale is {{ x, y, z }}, each {SCALE_MIN} to {SCALE_MAX:.0}"
                )));
            }
            Some(three(p, 1.0))
        }
    };
    let mode = match b.mode.unwrap_or(PoseMode::Add) {
        PoseMode::Add => game_core::pose::PoseMode::Add,
        PoseMode::Set => game_core::pose::PoseMode::Set,
    };
    Ok(game_core::pose::BonePose { bone, mode, rotation, translation, scale })
}

/// A bone named by one of Hero's aliases (`head`) as his model names it, for Hero's actor; any other name as it is.
fn hero_names(hero: bool, mut b: game_core::pose::BonePose) -> game_core::pose::BonePose {
    if hero
        && let game_core::pose::BoneRef::Name(n) = &b.bone
        && let Some(real) = game_core::pose::hero_bone(n)
    {
        b.bone = game_core::pose::BoneRef::Name(real.to_owned());
    }
    b
}

fn bone_state(b: &game_core::pose::BoneState, hero: bool) -> BoneState {
    let a = game_core::actors::rotation_to_angles(&b.rotation).unwrap_or_default();
    BoneState {
        alias: if hero { game_core::pose::hero_alias(&b.name).map(str::to_owned) } else { None },
        name: b.name.clone(),
        index: i64::from(b.index),
        parent: b.parent.map_or(-1, i64::from),
        rotation: Rotation { yaw: a.yaw, pitch: a.pitch, roll: a.roll },
        translation: v3(b.translation),
        scale: v3(b.scale),
    }
}

impl Services {
    /// The listed actor of that handle: its address and its type, `None` when it is gone.
    pub(super) fn pose_actor(main: &MainThread, actor: Handle) -> Option<game_core::actors::Actor> {
        game_core::actors::find(main, game_core::actors::Handle { id: actor.id, generation: actor.generation })
    }

    pub(crate) fn pose_read(&self, cx: &mut CallCx<'_>, actor: Handle) -> ApiResult<Option<Vec<BoneState>>> {
        let main = cx.main()?;
        let Some(a) = Self::pose_actor(main, actor) else { return Ok(None) };
        let hero = a.type_name == "Player";
        Ok(game_core::pose::bones(main, a.address).map(|bones| bones.iter().map(|b| bone_state(b, hero)).collect()))
    }

    pub(crate) fn pose_bone(&self, cx: &mut CallCx<'_>, actor: Handle, pose: &BonePose) -> ApiResult<bool> {
        let pose = check_bone(pose)?;
        self.pose_apply(cx, actor, Some(pose), &[])
    }

    pub(crate) fn pose_set(&self, cx: &mut CallCx<'_>, actor: Handle, bones: &[BonePose]) -> ApiResult<bool> {
        if bones.len() > game_core::pose::BONES {
            return Err(ApiError::limit(format!("a pose sets at most {} bones", game_core::pose::BONES)));
        }
        let all = bones.iter().map(check_bone).collect::<ApiResult<Vec<_>>>()?;
        if all.is_empty() {
            return self.pose_clear(cx, actor);
        }
        self.pose_apply(cx, actor, None, &all)
    }

    /// One bone (`one`), or the whole pose (`all`), taken for the actor as the mod's.
    fn pose_apply(
        &self,
        cx: &mut CallCx<'_>,
        actor: Handle,
        one: Option<game_core::pose::BonePose>,
        all: &[game_core::pose::BonePose],
    ) -> ApiResult<bool> {
        let main = cx.main()?;
        let id = cx.mod_id.clone();
        {
            let s = self.actors.borrow();
            if let Some(o) = s.posings.iter().find(|p| p.owner != id && p.actor == actor) {
                return Err(ApiError::argument(format!(
                    "the actor is posed by another mod ({}): it stays as that mod posed it",
                    o.owner
                )));
            }
            let again = s.posings.iter().any(|p| p.owner == id && p.actor == actor);
            if !again && s.posings.iter().filter(|p| p.owner == id).count() >= POSES_PER_MOD {
                return Err(ApiError::limit(format!(
                    "a mod poses at most {POSES_PER_MOD} actors at once (clear one first)"
                )));
            }
            if !again && s.posings.len() >= game_core::pose::ACTORS {
                return Err(ApiError::limit(format!(
                    "the mods together pose {} actors, the most there may be",
                    game_core::pose::ACTORS
                )));
            }
        }
        let Some(a) = Self::pose_actor(main, actor) else { return Ok(false) };
        let hero = a.type_name == "Player";
        let one = one.map(|b| hero_names(hero, b));
        let all: Vec<_> = all.iter().cloned().map(|b| hero_names(hero, b)).collect();
        if let Some(why) = game_core::pose::limit(main, a.address, one.as_ref().map(|b| &b.bone)) {
            return Err(ApiError::limit(why));
        }
        if self.game_mode() != GameMode::Play {
            return Ok(false);
        }
        let taken = match &one {
            Some(b) => game_core::pose::pose_bone(main, a.address, b),
            None => game_core::pose::set_pose(main, a.address, &all),
        };
        if !taken {
            return Ok(false);
        }
        if self.actors.borrow().posings.iter().any(|p| p.owner == id && p.actor == actor) {
            return Ok(true); // (the same mod's pose again: its live effect stands)
        }
        let what = if a.type_name.is_empty() { "an actor".to_owned() } else { a.type_name.clone() };
        let owner = id.clone();
        let live = self.live_add(main, &id, format!("a pose of {what}"), move |s, main| {
            s.pose_drop(main, &owner, actor);
        });
        self.actors.borrow_mut().posings.push(Posing { owner: id, actor, address: a.address, live });
        Ok(true)
    }

    /// This mod's pose of the actor ended: its live effect's key, `None` when it had none.
    fn pose_drop(&self, main: &MainThread, id: &ModId, actor: Handle) -> Option<LiveKey> {
        let mut s = self.actors.borrow_mut();
        let i = s.posings.iter().position(|p| &p.owner == id && p.actor == actor)?;
        let p = s.posings.remove(i);
        game_core::pose::clear_pose(main, p.address);
        Some(p.live)
    }

    pub(crate) fn pose_clear(&self, cx: &mut CallCx<'_>, actor: Handle) -> ApiResult<bool> {
        let main = cx.main()?;
        match self.pose_drop(main, cx.mod_id, actor) {
            Some(k) => {
                self.live_end(k);
                Ok(true)
            }
            None => Ok(false),
        }
    }

    pub(crate) fn pose_freeze(&self, cx: &mut CallCx<'_>, actor: Handle, frozen: bool) -> ApiResult<bool> {
        let main = cx.main()?;
        let id = cx.mod_id.clone();
        let a = Self::pose_actor(main, actor);
        if a.as_ref().is_some_and(|a| a.type_name == "Player") {
            return Err(ApiError::argument("Hero is never frozen: his update is the game's and the player's"));
        }
        if !frozen {
            return Ok(match self.hold_drop(main, &id, actor) {
                Some(k) => {
                    self.live_end(k);
                    true
                }
                None => false,
            });
        }
        {
            let s = self.actors.borrow();
            if s.holdings.iter().any(|h| h.owner == id && h.actor == actor) {
                return Ok(true);
            }
            if s.holdings.iter().filter(|h| h.owner == id).count() >= HOLDS_PER_MOD {
                return Err(ApiError::limit(format!(
                    "a mod holds at most {HOLDS_PER_MOD} actors at once (let one go first)"
                )));
            }
        }
        let Some(a) = a else { return Ok(false) };
        if let Some(why) = game_core::pose::limit(main, a.address, None) {
            return Err(ApiError::limit(why));
        }
        if self.game_mode() != GameMode::Play || !game_core::pose::hold(main, a.address, true) {
            return Ok(false);
        }
        let what = if a.type_name.is_empty() { "an actor".to_owned() } else { a.type_name.clone() };
        let owner = id.clone();
        let live = self.live_add(main, &id, format!("{what} held still"), move |s, main| {
            s.hold_drop(main, &owner, actor);
        });
        self.actors.borrow_mut().holdings.push(Holding { owner: id, actor, address: a.address, live });
        Ok(true)
    }

    /// This mod's hold of the actor ended (the actor let go when no other mod holds it).
    fn hold_drop(&self, main: &MainThread, id: &ModId, actor: Handle) -> Option<LiveKey> {
        let mut s = self.actors.borrow_mut();
        let i = s.holdings.iter().position(|h| &h.owner == id && h.actor == actor)?;
        let h = s.holdings.remove(i);
        if !s.holdings.iter().any(|o| o.actor == actor) {
            game_core::pose::hold(main, h.address, false);
        }
        Some(h.live)
    }

    /// The list removed the actor: every pose and hold of it ends.
    pub(crate) fn poses_actor_gone(&self, main: &MainThread, actor: Handle) {
        let gone: Vec<(LiveKey, u64)> = {
            let mut s = self.actors.borrow_mut();
            let mut gone = Vec::new();
            s.posings.retain(|p| {
                let keep = p.actor != actor;
                if !keep {
                    gone.push((p.live, p.address));
                }
                keep
            });
            s.holdings.retain(|h| {
                let keep = h.actor != actor;
                if !keep {
                    gone.push((h.live, h.address));
                }
                keep
            });
            gone
        };
        for (k, address) in gone {
            game_core::pose::forget(main, address);
            self.live_end(k);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::{ActorAngles, ActorPoint};

    fn named(bone: &str) -> BonePose {
        BonePose { bone: Some(bone.into()), ..BonePose::default() }
    }

    #[test]
    fn a_pose_names_its_bone_by_name_or_index() {
        let head = check_bone(&BonePose {
            rotation: Some(ActorAngles { yaw: Some(30.0), ..ActorAngles::default() }),
            ..named("Head")
        })
        .unwrap();
        assert_eq!(head.bone, game_core::pose::BoneRef::Name("Head".into()));
        assert_eq!(head.mode, game_core::pose::PoseMode::Add);
        assert!(head.rotation.is_some() && head.translation.is_none());
        let third = check_bone(&BonePose { index: Some(3), mode: Some(PoseMode::Set), ..BonePose::default() }).unwrap();
        assert_eq!((third.bone, third.mode), (game_core::pose::BoneRef::Index(3), game_core::pose::PoseMode::Set));
        assert!(check_bone(&BonePose::default()).is_err(), "no bone");
        assert!(check_bone(&BonePose { index: Some(1), ..named("Head") }).is_err(), "both");
        assert!(check_bone(&named("a b")).is_err());
        assert!(check_bone(&BonePose { index: Some(INDEX_MAX + 1), ..BonePose::default() }).is_err());
    }

    #[test]
    fn a_poses_numbers_are_checked() {
        let angle =
            |v| BonePose { rotation: Some(ActorAngles { pitch: Some(v), ..ActorAngles::default() }), ..named("A") };
        assert!(check_bone(&angle(f64::NAN)).is_err() && check_bone(&angle(ANGLE_LIMIT + 1.0)).is_err());
        let scale = |v| BonePose { scale: Some(ActorPoint { x: Some(v), y: None, z: None }), ..named("A") };
        assert!(check_bone(&scale(0.0)).is_err() && check_bone(&scale(101.0)).is_err());
        assert_eq!(check_bone(&scale(2.0)).unwrap().scale, Some([2.0, 1.0, 1.0]), "an axis left out is 1");
        let moved = BonePose { translation: Some(ActorPoint { x: None, y: Some(0.5), z: None }), ..named("A") };
        assert_eq!(check_bone(&moved).unwrap().translation, Some([0.0, 0.5, 0.0]));
        let far =
            BonePose { translation: Some(ActorPoint { x: Some(OFFSET_LIMIT * 2.0), y: None, z: None }), ..named("A") };
        assert!(check_bone(&far).is_err());
    }
}
