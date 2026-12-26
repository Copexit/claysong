//! Script mods' writes to the game's flags (writes.c): `game.flags.set` and `player.set`, checked at the call and
//! made after the frame's `update` listeners, in the order asked, each recorded in the undo journal.
//!
//! The rules are `game/modapi/schema/game.flags.toml`'s `[[writable]]`, `[[deny]]` and `[[range]]`, copied here as
//! consts ([`DENY`], [`RANGES`], the kinds' bounds); a test holds them to the generated bindings' `FLAG_DENY` and
//! `FLAG_RANGES` (the schema stays their one source: a change there changes these tables in the same commit). Every
//! write is checked in this order:
//!
//! | check | refused with |
//! |---|---|
//! | the acquire phase on the main thread | `ContextError` |
//! | a flag on the deny list, by hash | `WriteRefusedError` deny |
//! | the game in play | `false`, nothing written (not now, not for ever) |
//! | a flag the game has | `UnknownNameError` (`player.set`: false) |
//! | a switch or a counter | `WriteRefusedError` kind |
//! | the kind's values, then the flag's range (its bound read now) | `ArgumentError` |
//!
//! `player.set` checks every field before it queues any: all are written or none.
//!
//! Hero's life: the game copies his life component into `PlayerStatus.Life` before his update, where his component's
//! write is made, so for [`LIFE_HOLD_FRAMES`] frames after a write of his life the flag is set to his component's value
//! when that is the value written and the flag is not (the game's own copy came first).

use std::collections::VecDeque;

use game_sites::MainThread;

use crate::bindings::{GameMode, PlayerChanges};
use crate::call::{CallCx, ModId};
use crate::error::{ApiError, ApiResult, ErrorClass};
use crate::journal::{FlagKind, UndoGame, Write};

use super::Services;
use super::game::flag_hash;

/// Writes all mods may queue in one frame (`MODRT_WRITES_A_FRAME`).
pub const WRITES_A_FRAME: usize = 64;
/// Attempts kept for dev mode and the tests (`MODRT_WRITE_TRACE`).
pub const WRITE_TRACE: usize = 64;
/// Frames Hero's life is held to a write (the site's frames to make it, and one).
pub const LIFE_HOLD_FRAMES: u32 = 4;
const LIFE_HOLD_TOLD: u32 = 3;
const LIFE_FLAG: &str = "PlayerStatus.Life";

/// The flags no mod writes (game.flags.toml's `[[deny]]`), compared by hash.
pub const DENY: [&str; 5] = [
    "Sequence_IsChildhood",
    "Sequence_IsLoadingBanc",
    "MapIconDeactivateByAreaActor",
    "PlayerStatus.MaxLife",
    "OptionData.VoiceLanguage",
];

/// A flag bounded more than its kind (game.flags.toml's `[[range]]`).
#[derive(Debug, Clone, Copy)]
pub struct Range {
    /// The flag.
    pub flag: &'static str,
    /// The `PlayerChanges` field that writes it.
    pub field: &'static str,
    /// The least value.
    pub min: i64,
    /// The most value.
    pub max: i64,
    /// A flag bounding it from above, read at the call.
    pub max_flag: Option<&'static str>,
}

/// The ranges.
pub const RANGES: [Range; 2] = [
    Range { flag: LIFE_FLAG, field: "life", min: 0, max: 2_147_483_647, max_flag: Some("PlayerStatus.MaxLife") },
    Range { flag: "PlayerStatus.CurrentRupee", field: "rupees", min: 0, max: 999, max_flag: None },
];

/// What became of one write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteStatus {
    /// Taken (queued, or made).
    Ok,
    /// Not now: outside play.
    Later,
    /// Refused, with this class.
    Refused(ErrorClass),
}

/// One attempt, for the trace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteAttempt {
    /// The mod.
    pub mod_id: ModId,
    /// The call (`game.flags.set`).
    pub call: &'static str,
    /// The flag's name.
    pub flag: String,
    /// The value asked.
    pub value: i64,
    /// The value before.
    pub before: i64,
    /// What became of it.
    pub status: WriteStatus,
}

#[derive(Debug, Clone)]
struct Pending {
    attempt: WriteAttempt,
    hash: u32,
    kind: FlagKind,
    first: bool,
}

/// The writes' state: the frame's queue, the trace, Hero's life hold, each mod's count of writes taken.
#[derive(Default)]
pub(crate) struct Writes {
    queue: Vec<Pending>,
    trace: VecDeque<WriteAttempt>,
    taken: std::collections::BTreeMap<ModId, u64>,
    life: LifeHold,
}

#[derive(Default)]
struct LifeHold {
    frames: u32,
    step: u32,
    told: bool,
    writes: u32,
    value: i64,
}

impl Writes {
    fn record(&mut self, a: &WriteAttempt, why: &str) {
        if self.trace.len() == WRITE_TRACE {
            self.trace.pop_back();
        }
        self.trace.push_front(a.clone());
        match a.status {
            WriteStatus::Later => host_sys::log::debug(&format!(
                "mod runtime: {}: write not now (not in play): {} {} {}",
                a.mod_id, a.call, a.flag, a.value
            )),
            WriteStatus::Refused(c) => host_sys::log::debug(&format!(
                "mod runtime: {}: write refused: {} {} {} ({}: {why})",
                a.mod_id,
                a.call,
                a.flag,
                a.value,
                c.name()
            )),
            WriteStatus::Ok => {}
        }
    }

    /// A stopped mod's queued writes dropped.
    pub(crate) fn gone(&mut self, id: &ModId) {
        let (gone, keep): (Vec<Pending>, Vec<Pending>) =
            std::mem::take(&mut self.queue).into_iter().partition(|p| &p.attempt.mod_id == id);
        self.queue = keep;
        for mut p in gone {
            p.attempt.status = WriteStatus::Refused(ErrorClass::WriteRefused);
            self.record(&p.attempt, "its mod stopped before the write was made");
        }
    }
}

/// A flag of that hash the game has: its kind's name and its value (`Err`: the game's flags are not made yet).
fn find(hash: u32) -> Result<Option<(&'static str, i64)>, ()> {
    use game_core::flags::FlagKind as K;
    let mgr = game_core::flags::GameData::current().ok_or(())?;
    if let Some(b) = mgr.bool(hash) {
        return Ok(Some(("bool", i64::from(b))));
    }
    if let Some(v) = mgr.number(K::Int, hash) {
        return Ok(Some(("int", v)));
    }
    // (the kinds no mod writes, named for the refusal's message)
    for (k, name) in [(K::Enum, "enum"), (K::UInt, "uint"), (K::Float, "float"), (K::Text, "text")] {
        if mgr.entry(k, hash).is_some() {
            return Ok(Some((name, 0)));
        }
    }
    Ok(None)
}

fn kind_bounds(kind: &str) -> Option<(FlagKind, i64, i64)> {
    match kind {
        "bool" => Some((FlagKind::Bool, 0, 1)),
        "int" => Some((FlagKind::Int, i64::from(i32::MIN), i64::from(i32::MAX))),
        _ => None,
    }
}

/// A flag's value now, by its kind.
pub(crate) fn flag_now(hash: u32, kind: FlagKind) -> Option<i64> {
    let mgr = game_core::flags::GameData::current()?;
    match kind {
        FlagKind::Bool => mgr.bool(hash).map(i64::from),
        FlagKind::Int => mgr.number(game_core::flags::FlagKind::Int, hash),
    }
}

/// Writes a flag: a switch through the game's own Bool setter (which queues the save's copy), a counter in place.
pub(crate) fn flag_write(hash: u32, kind: FlagKind, value: i64) -> bool {
    let Some(mgr) = game_core::flags::GameData::current() else { return false };
    match kind {
        FlagKind::Bool => mgr.set_bool_queued(&mut game_core::call::OwnThread, hash, value != 0).is_ok(),
        FlagKind::Int => i32::try_from(value).is_ok_and(|v| mgr.set_int(hash, v).is_ok()),
    }
}

fn range_of(flag: &str) -> Option<&'static Range> {
    RANGES.iter().find(|r| r.flag == flag)
}

/// A range's bound now: the lesser of its max and its bounding flag's value; `None` when that cannot be read now.
fn bound_now(r: &Range) -> Option<i64> {
    match r.max_flag {
        None => Some(r.max),
        Some(f) => match find(flag_hash(f)) {
            Ok(Some((k, v))) if kind_bounds(k).is_some() => Some(v.min(r.max)),
            _ => None,
        },
    }
}

enum Checked {
    Take(Pending),
    Later(WriteAttempt),
}

impl Services {
    /// The checks of one write, without making it. A refusal is the attempt as recorded and its error (boxed: a refusal
    /// is rare, and both are large).
    fn write_check(
        &self,
        cx: &CallCx<'_>,
        call: &'static str,
        name: &str,
        value: i64,
        player: bool,
    ) -> Result<Checked, Box<(WriteAttempt, ApiError)>> {
        let flag: String = name.chars().take(80).map(|c| if (' '..='~').contains(&c) { c } else { '?' }).collect();
        let mut a = WriteAttempt { mod_id: cx.mod_id.clone(), call, flag, value, before: 0, status: WriteStatus::Ok };
        let fail = |mut a: WriteAttempt, e: ApiError| {
            a.status = WriteStatus::Refused(e.class);
            Err(Box::new((a, e)))
        };
        // (the token is made only by the acquire phase's run on the main thread)
        if cx.main().is_err() {
            return fail(
                a,
                ApiError::context("writes are made at the frame's acquire phase on the game's main thread only"),
            );
        }
        let hash = flag_hash(name);
        if let Some(d) = DENY.iter().find(|d| flag_hash(d) == hash) {
            let e = ApiError::new(
                ErrorClass::WriteRefused,
                format!("{name:?} is on the deny list ({d}): no mod writes it (docs/modding/writes.md)"),
            )
            .with_field(0, a.flag.clone())
            .with_field(1, "deny");
            return fail(a, e);
        }
        if self.game_mode() != GameMode::Play {
            a.status = WriteStatus::Later;
            return Ok(Checked::Later(a));
        }
        let (kind, before) = match find(hash) {
            Ok(Some(f)) => f,
            Err(()) => {
                a.status = WriteStatus::Later;
                return Ok(Checked::Later(a));
            }
            Ok(None) if player => {
                a.status = WriteStatus::Later;
                return Ok(Checked::Later(a));
            }
            Ok(None) => {
                return fail(
                    a,
                    ApiError::new(ErrorClass::UnknownName, format!("no flag named {name:?} in this game build")),
                );
            }
        };
        let Some((k, lo, hi)) = kind_bounds(kind) else {
            let e = ApiError::new(
                ErrorClass::WriteRefused,
                format!("{name:?} is a flag of a kind no mod writes ({kind}; only a switch or a counter)"),
            )
            .with_field(0, a.flag.clone())
            .with_field(1, "kind");
            return fail(a, e);
        };
        a.before = before;
        if !(lo..=hi).contains(&value) {
            let m = format!("{value} is outside the values of {}'s kind, {kind}: {lo} to {hi}", a.flag);
            return fail(a, ApiError::argument(m));
        }
        if let Some(r) = range_of(name) {
            let Some(max) = bound_now(r) else {
                a.status = WriteStatus::Later;
                return Ok(Checked::Later(a));
            };
            if !(r.min..=max).contains(&value) {
                let m = format!(
                    "{value} is outside {:?}'s range, {} to {max}{}",
                    r.flag,
                    r.min,
                    r.max_flag.map_or(String::new(), |f| format!(" ({f} now)"))
                );
                return fail(a, ApiError::argument(m));
            }
        }
        Ok(Checked::Take(Pending { attempt: a, hash, kind: k, first: false }))
    }

    fn enqueue(&self, cx: &CallCx<'_>, ps: Vec<Pending>) -> ApiResult<bool> {
        let mut w = self.writes.borrow_mut();
        if w.queue.len() + ps.len() > WRITES_A_FRAME {
            for mut p in ps {
                p.attempt.status = WriteStatus::Refused(ErrorClass::Limit);
                w.record(&p.attempt, "the frame's queue is full");
            }
            return Err(ApiError::limit(format!(
                "more than {WRITES_A_FRAME} writes in one frame (all mods together): nothing of this call was written"
            )));
        }
        for mut p in ps {
            let n = w.taken.entry(cx.mod_id.clone()).or_default();
            p.first = *n == 0;
            *n += 1;
            w.queue.push(p);
        }
        Ok(true)
    }

    /// `game.flags.set`.
    pub(crate) fn flag_set(&self, cx: &CallCx<'_>, name: &str, value: i64) -> ApiResult<bool> {
        match self.write_check(cx, "game.flags.set", name, value, false) {
            Ok(Checked::Later(a)) => {
                self.writes.borrow_mut().record(&a, "");
                Ok(false)
            }
            Ok(Checked::Take(p)) => self.enqueue(cx, vec![p]),
            Err(refused) => {
                let (a, e) = *refused;
                self.writes.borrow_mut().record(&a, &e.message);
                Err(e)
            }
        }
    }

    /// `player.set`: every field checked before any is queued.
    pub(crate) fn player_set(&self, cx: &CallCx<'_>, changes: &PlayerChanges) -> ApiResult<bool> {
        let mut ps = Vec::new();
        for (field, v) in [("life", changes.life), ("rupees", changes.rupees)] {
            let Some(v) = v else { continue };
            let flag = RANGES.iter().find(|r| r.field == field).map_or("", |r| r.flag);
            match self.write_check(cx, "player.set", flag, v, true) {
                Ok(Checked::Later(a)) => {
                    self.writes.borrow_mut().record(&a, "");
                    return Ok(false);
                }
                Ok(Checked::Take(p)) => ps.push(p),
                Err(refused) => {
                    let (a, e) = *refused;
                    self.writes.borrow_mut().record(&a, &e.message);
                    return Err(e);
                }
            }
        }
        if ps.is_empty() {
            return Err(ApiError::argument("player.set was given no field to change (PlayerChanges: life, rupees)"));
        }
        self.enqueue(cx, ps)
    }

    /// The last writes tried, newest first (dev mode, the tests).
    #[must_use]
    pub fn write_trace(&self) -> Vec<WriteAttempt> {
        self.writes.borrow().trace.iter().cloned().collect()
    }

    /// At the start of the acquire phase, before any script runs: Hero's life held to a write of it.
    pub(crate) fn writes_frame_step(&mut self, _main: &MainThread) {
        let running = !self.running.get_mut().is_empty();
        let w = self.writes.get_mut();
        if w.life.frames == 0 {
            return;
        }
        w.life.frames -= 1;
        w.life.step += 1;
        if !running {
            // (every mod gone: nothing of theirs is kept up)
            w.life.frames = 0;
            return;
        }
        let hash = flag_hash(LIFE_FLAG);
        let flag = flag_now(hash, FlagKind::Int);
        let life = game_core::player::actor().and_then(game_core::actors::life_now);
        let set = matches!((flag, life), (Some(f), Some(l)) if i64::from(l) == w.life.value && f != i64::from(l))
            && flag_write(hash, FlagKind::Int, i64::from(life.unwrap_or(0)));
        let line = format!(
            "mod runtime: Hero's life written {}, frame +{}: PlayerStatus.Life {}, his life component {}{}",
            w.life.value,
            w.life.step,
            flag.map_or("unread".into(), |f| f.to_string()),
            life.map_or("unread".into(), |l| l.to_string()),
            if set { " (the game's copy came first: the flag set to his component's)" } else { "" }
        );
        if w.life.told { host_sys::log::info(&line) } else { host_sys::log::debug(&line) }
    }

    /// After the frame's `update` listeners: the queued writes made, in the order asked, each journaled.
    pub(crate) fn writes_apply_step(&mut self, main: &MainThread) {
        let queue = std::mem::take(&mut self.writes.get_mut().queue);
        if self.running.get_mut().is_empty() {
            // (never a write with no mod running: what was queued goes with them)
            return;
        }
        let life_hash = flag_hash(LIFE_FLAG);
        for mut p in queue {
            let id = p.attempt.mod_id.clone();
            if !self.runs(&id) {
                p.attempt.status = WriteStatus::Refused(ErrorClass::WriteRefused);
                self.writes.get_mut().record(&p.attempt, "its mod stopped before the write was made");
                continue;
            }
            let in_range = range_of(&p.attempt.flag)
                .is_none_or(|r| bound_now(r).is_some_and(|max| (r.min..=max).contains(&p.attempt.value)));
            if !in_range {
                p.attempt.status = WriteStatus::Refused(ErrorClass::WriteRefused);
                host_sys::log::warn(&format!(
                    "mod runtime: {id}: {} {} {} not made: outside its range by the time it was made",
                    p.attempt.call, p.attempt.flag, p.attempt.value
                ));
                self.writes.get_mut().record(&p.attempt, "outside its range when it was made");
                continue;
            }
            if !flag_write(p.hash, p.kind, p.attempt.value) {
                p.attempt.status = WriteStatus::Refused(ErrorClass::WriteRefused);
                host_sys::log::warn(&format!(
                    "mod runtime: {id}: the game did not take the write of {} {} {} (its flag moved, or its setter is missing)",
                    p.attempt.call, p.attempt.flag, p.attempt.value
                ));
                self.writes.get_mut().record(&p.attempt, "the game did not take it");
                continue;
            }
            self.writes.get_mut().record(&p.attempt, "");
            self.journal.get_mut().write(
                main,
                &id,
                Write::Flag {
                    hash: p.hash,
                    kind: p.kind,
                    name: p.attempt.flag.clone(),
                    before: p.attempt.before,
                    after: p.attempt.value,
                },
            );
            if p.hash == life_hash {
                // (Hero's life: his life component too)
                self.actor_player_life(&id, p.attempt.value);
                let l = &mut self.writes.get_mut().life;
                l.value = p.attempt.value;
                l.frames = LIFE_HOLD_FRAMES;
                l.step = 0;
                l.told = l.writes < LIFE_HOLD_TOLD;
                l.writes += 1;
            }
            let line = format!(
                "mod runtime: {id}: {}{} {} {} -> {}",
                if p.first { "changed the game (state.write; later writes at debug): " } else { "write: " },
                p.attempt.call,
                p.attempt.flag,
                p.attempt.before,
                p.attempt.value
            );
            if p.first { host_sys::log::info(&line) } else { host_sys::log::debug(&line) }
        }
    }
}

/// The game's half of the journal's undo, over `game-core` (main thread, the acquire phase).
pub(crate) struct GameUndo<'a> {
    /// The main thread's token.
    pub main: &'a MainThread,
}

impl UndoGame for GameUndo<'_> {
    fn flag_value(&mut self, hash: u32, kind: FlagKind) -> Option<i64> {
        flag_now(hash, kind)
    }
    fn flag_write(&mut self, hash: u32, kind: FlagKind, value: i64) -> bool {
        flag_write(hash, kind, value)
    }
    fn items_ready(&mut self) -> bool {
        game_core::items::ready()
    }
    fn items_held(&mut self, item: &str) -> u32 {
        game_core::items::held(item).and_then(|n| u32::try_from(n).ok()).unwrap_or(0)
    }
    fn items_take(&mut self, item: &str, count: u32) -> bool {
        i32::try_from(count).is_ok_and(|c| game_core::items::take(self.main, item, c).is_ok())
    }
    fn items_give(&mut self, item: &str, count: u32) -> bool {
        i32::try_from(count).is_ok_and(|c| game_core::items::give(self.main, item, c, 0).is_ok())
    }
    fn placement_value(&mut self, id: u64) -> Option<bool> {
        let mgr = game_core::flags::GameData::current()?;
        mgr.bool64(id, &mut game_core::flags::Bool64Cursor::default())
    }
    fn placement_write(&mut self, id: u64, value: bool) -> bool {
        game_core::spawn::respawn_set(self.main, id, value)
    }
    fn memory_read(&mut self, addr: u64, len: usize) -> Option<Vec<u8>> {
        let mut buf = vec![0; len];
        game_core::mem::read_bytes(addr, 0, &mut buf).then_some(buf)
    }
    fn memory_write(&mut self, addr: u64, bytes: &[u8]) -> bool {
        game_core::mem::write_bytes(addr, 0, bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hand_tables_are_the_generated_ones() {
        // (the deny list and the ranges are kept here as consts; the schema's own are generated into the bindings:
        //  the two must say the same)
        let mut deny: Vec<&str> = DENY.to_vec();
        let mut generated: Vec<&str> = crate::bindings::FLAG_DENY.to_vec();
        deny.sort_unstable();
        generated.sort_unstable();
        assert_eq!(deny, generated);
        assert_eq!(RANGES.len(), crate::bindings::FLAG_RANGES.len());
        for g in &crate::bindings::FLAG_RANGES {
            let r = range_of(g.flag).unwrap_or_else(|| panic!("{} has no range here", g.flag));
            assert_eq!((r.min, r.max, r.max_flag), (g.min, g.max, g.max_flag), "{}", g.flag);
            assert_eq!(Some(r.field), g.field, "{}", g.flag);
        }
    }

    #[test]
    fn the_tables_are_the_schemas() {
        assert_eq!(DENY.len(), 5);
        assert!(range_of(LIFE_FLAG).is_some_and(|r| r.max_flag == Some("PlayerStatus.MaxLife")));
        assert_eq!(range_of("PlayerStatus.CurrentRupee").map(|r| r.max), Some(999));
        assert_eq!(kind_bounds("bool"), Some((FlagKind::Bool, 0, 1)));
        assert!(kind_bounds("float").is_none());
    }

    #[test]
    fn a_stopped_mods_queued_writes_are_dropped_and_traced() {
        let mut w = Writes::default();
        let id = ModId::new("a/x");
        let a = WriteAttempt {
            mod_id: id.clone(),
            call: "game.flags.set",
            flag: "F".into(),
            value: 1,
            before: 0,
            status: WriteStatus::Ok,
        };
        w.queue.push(Pending { attempt: a, hash: 1, kind: FlagKind::Bool, first: true });
        w.gone(&id);
        assert!(w.queue.is_empty());
        assert_eq!(w.trace[0].status, WriteStatus::Refused(ErrorClass::WriteRefused));
    }
}
