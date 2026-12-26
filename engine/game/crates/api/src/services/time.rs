//! Timers (timers.c): `claysong/time`'s `after` and `every`, in real time, and `game.after`, in game time (the frames'
//! dt while the game is in play). Each holds one callback of the mod's, which its Subscription cancels; a stopped mod's
//! timers go with it.
//!
//! At the acquire phase after `frame` and `storage.save.loaded` and before `update`, each timer that is due is called,
//! mods in load order and each mod's in the order they were made. A timer made during that round waits for the next
//! frame; a late `every` does not make up for the calls it missed.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI64, Ordering};

use game_sites::MainThread;

use crate::bindings::{GameMode, TimeApi};
use crate::call::{CallCx, ModId};
use crate::error::{ApiError, ApiResult};
use crate::script::ScriptHost;
use crate::value::CallbackId;

use super::Services;

/// The longest a timer waits: a year, in seconds.
pub const TIMER_MAX_S: f64 = 31_536_000.0;

#[derive(Debug, Clone, Copy)]
struct Timer {
    cb: CallbackId,
    game: bool,
    due: f64,
    period: f64,
    round: u64,
    done: bool,
}

/// The timers of every mod, and the game clock.
#[derive(Default)]
pub(crate) struct Timers {
    by_mod: BTreeMap<ModId, Vec<Timer>>,
    game_clock: f64,
    round: u64,
}

impl Timers {
    pub(crate) fn gone(&mut self, id: &ModId) {
        self.by_mod.remove(id);
    }
}

/// When the game started, in Unix seconds (0: not noted yet).
static GAME_STARTED: AtomicI64 = AtomicI64::new(0);

/// The game's start noted (once; the host calls it as it starts, any thread).
pub fn note_game_start() {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    let _ = GAME_STARTED.compare_exchange(0, now, Ordering::SeqCst, Ordering::SeqCst);
}

/// The game's start set (Unix seconds): a fake game's (`Longshot.exe mod test`: 1700000000, so a test's times are
/// the same each run). Not for the game, whose start is noted once as it starts.
pub fn set_game_started(unix_s: i64) {
    GAME_STARTED.store(unix_s, Ordering::SeqCst);
}

fn real_now() -> f64 {
    host_sys::time::now_ns() as f64 / 1e9
}

impl Services {
    /// A timer added for the calling mod.
    pub(crate) fn timer_add(
        &self,
        cx: &CallCx<'_>,
        seconds: f64,
        cb: CallbackId,
        game: bool,
        every: bool,
    ) -> ApiResult<()> {
        if !(0.0..=TIMER_MAX_S).contains(&seconds) || (every && seconds <= 0.0) {
            return Err(ApiError::argument(if every {
                format!("seconds is more than 0, up to {TIMER_MAX_S:.0} (a year), not {seconds}")
            } else {
                format!("seconds is 0 to {TIMER_MAX_S:.0} (a year), not {seconds}")
            }));
        }
        let mut t = self.timers.borrow_mut();
        let start = if game { t.game_clock } else { real_now() };
        let round = t.round;
        t.by_mod.entry(cx.mod_id.clone()).or_default().push(Timer {
            cb,
            game,
            due: start + seconds,
            period: if every { seconds } else { 0.0 },
            round,
            done: false,
        });
        Ok(())
    }

    /// The timers due, called (after `frame` and `storage.save.loaded`, before `update`). `dt`: the frame's seconds.
    pub(crate) fn timers_step(&mut self, main: &MainThread, dt: f64, scripts: &mut dyn ScriptHost) {
        let in_play = self.game_mode() == GameMode::Play;
        let round = {
            let t = self.timers.get_mut();
            t.round += 1;
            // (a stall is not game time)
            if in_play && dt > 0.0 && dt < 10.0 {
                t.game_clock += dt;
            }
            t.round
        };
        let now = real_now();
        // (the mods with timers alone, in load order: most frames have none, and most mods never set one)
        let ids: Vec<ModId> = {
            let t = self.timers.get_mut();
            if t.by_mod.is_empty() {
                return;
            }
            self.load_order.get_mut().iter().filter(|id| t.by_mod.contains_key(*id)).cloned().collect()
        };
        for id in ids {
            let n = self.timers.get_mut().by_mod.get(&id).map_or(0, Vec::len);
            for i in 0..n {
                // (by index: a callback may add timers, which wait for the next round)
                let (t, clock) = {
                    let ts = self.timers.get_mut();
                    let clock = ts.game_clock;
                    let Some(t) = ts.by_mod.get(&id).and_then(|v| v.get(i)).copied() else { break };
                    (t, clock)
                };
                if t.done || t.round == round || t.due > if t.game { clock } else { now } {
                    continue;
                }
                if !scripts.callback_live(&id, t.cb) {
                    self.timer_mark(&id, i, |t| t.done = true);
                    continue;
                }
                if t.period > 0.0 {
                    // (the next one from its due time, or from now when it is a whole period late)
                    let mut next = t.due + t.period;
                    if next <= now {
                        next = now + t.period;
                    }
                    self.timer_mark(&id, i, |t| t.due = next);
                    if scripts.call_kept(main, self, &id, t.cb, &[], "claysong/time every() callback").is_none() {
                        self.timer_mark(&id, i, |t| t.done = true);
                    }
                } else {
                    self.timer_mark(&id, i, |t| t.done = true);
                    let at = if t.game { "claysong/game after() callback" } else { "claysong/time after() callback" };
                    let _ = scripts.call_kept(main, self, &id, t.cb, &[], at);
                    scripts.release_callback(&id, t.cb);
                }
            }
            // (the ones done or cancelled taken out, the rest kept in order)
            let live: Vec<CallbackId> =
                self.timers.get_mut().by_mod.get(&id).map(|v| v.iter().map(|t| t.cb).collect()).unwrap_or_default();
            let alive: Vec<bool> = live.iter().map(|cb| scripts.callback_live(&id, *cb)).collect();
            let by_mod = &mut self.timers.get_mut().by_mod;
            if let Some(v) = by_mod.get_mut(&id) {
                let mut k = 0;
                v.retain(|t| {
                    let keep = !t.done && alive.get(k).copied().unwrap_or(false);
                    k += 1;
                    keep
                });
                if v.is_empty() {
                    by_mod.remove(&id);
                }
            }
        }
    }

    fn timer_mark(&mut self, id: &ModId, i: usize, f: impl FnOnce(&mut Timer)) {
        if let Some(t) = self.timers.get_mut().by_mod.get_mut(id).and_then(|v| v.get_mut(i)) {
            f(t);
        }
    }
}

impl TimeApi for Services {
    fn after(&self, cx: &mut CallCx<'_>, seconds: f64, r#fn: CallbackId) -> ApiResult<()> {
        self.timer_add(cx, seconds, r#fn, false, false)
    }

    fn every(&self, cx: &mut CallCx<'_>, seconds: f64, r#fn: CallbackId) -> ApiResult<()> {
        self.timer_add(cx, seconds, r#fn, false, true)
    }

    fn now(&self, _cx: &mut CallCx<'_>) -> ApiResult<f64> {
        // (the host's monotonic clock, ms: the UI's presents', so a style's drift `since` is one of these)
        #[allow(clippy::cast_precision_loss, reason = "ns of a run, far under 2^52")]
        Ok(host_sys::time::now_ns() as f64 / 1e6)
    }

    fn game_started(&self, _cx: &mut CallCx<'_>) -> ApiResult<i64> {
        // (a host that never noted one, as a test: the first ask's time, kept)
        note_game_start();
        Ok(GAME_STARTED.load(Ordering::SeqCst))
    }
}
