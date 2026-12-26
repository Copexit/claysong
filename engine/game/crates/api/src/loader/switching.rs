//! The Mods tab's switches taking effect while the game runs ([`Loader::switch_frame`]).

use game_sites::MainThread;

use super::resolve::{ListEntry, Resolution};
use super::{Loader, RowKind, State, log, off_why, warn};
use crate::call::ModId;
use crate::script::ScriptHost;
use crate::services::Services;

impl Loader {
    fn resolve_rows(&self, on: &[bool]) -> (Vec<usize>, Resolution) {
        let entries: Vec<ListEntry<'_>> = (0..self.rows.len())
            .filter(|&i| on[i] && self.rows[i].is_manifest())
            .map(|i| ListEntry { id: &self.rows[i].id, enabled: true, version: self.rows[i].version.as_deref() })
            .collect();
        self.resolve_with(&entries, false)
    }

    fn order_has(&self, idx: &[usize], out: &Resolution, id: &str) -> bool {
        out.order.iter().any(|&o| self.found[idx[o]].id == id)
    }

    /// Why a row turned on does not load beside the mods that run.
    fn not_loaded_why(&mut self, i: usize, out: &Resolution, was: &[bool]) -> String {
        if let Some(off) = out.off_of(&self.rows[i].id) {
            self.rows[i].reason = Some(off.reason);
            return off_why(off.reason, off.other.as_deref());
        }
        for (j, w) in was.iter().enumerate() {
            if *w && let Some(lost) = out.off_of(&self.rows[j].id) {
                self.rows[i].reason = Some(lost.reason);
                return format!("it cannot load beside {}, which runs ({})", self.rows[j].id, lost.reason.code());
            }
        }
        "the resolver does not load it now".into()
    }

    /// What the Mods tab asked since the last frame: restarts, then the switches. A running mod that is off now (or
    /// needs one that is) gets `stopping` and is stopped, the mods that need others first; a mod turned on
    /// that the resolver loads beside every mod that runs starts at a next frame.
    pub(super) fn switch_frame(&mut self, main: &MainThread, services: &mut Services, scripts: &mut dyn ScriptHost) {
        for i in 0..self.rows.len() {
            if !std::mem::take(&mut self.rows[i].restart_asked) || (self.rows[i].live && !self.rows[i].switch_on) {
                continue;
            }
            if self.rows_restart(i) {
                log(&format!("script runtime: {}: starting again (its page in the Mods tab)", self.rows[i].id));
            }
        }
        let n = self.rows.len();
        // 1. what stays: every row that is not live as the start made it, the live ones that are on and loaded
        let mut keep: Vec<bool> = (0..n)
            .map(|i| {
                let r = &self.rows[i];
                r.state != State::Broken && if r.live { r.switch_on && r.active() } else { r.start_enabled }
            })
            .collect();
        let (idx, out) = self.resolve_rows(&keep);
        let mut stops: Vec<(usize, String)> = Vec::new();
        for i in 0..n {
            let r = &self.rows[i];
            if !r.live || !r.active() || r.turning_off {
                continue;
            }
            let on = r.switch_on;
            if on && self.order_has(&idx, &out, &r.id) {
                continue;
            }
            // (off, or on and a mod it needs is off now: the one the player turned off is named, the root of a chain)
            let off = if on { out.off_of(&r.id) } else { None };
            let mut by =
                if on { off.and_then(|o| o.other.clone()).unwrap_or_else(|| "?".into()) } else { r.id.clone() };
            let mut hops = 0;
            while let Some(j) = self.row(&by) {
                if !(self.rows[j].live && self.rows[j].switch_on) || hops >= n {
                    break;
                }
                let Some(up) = out.off_of(&self.rows[j].id).and_then(|o| o.other.clone()) else { break };
                by = up;
                hops += 1;
            }
            let why = if on { self.not_loaded_why(i, &out, &keep) } else { String::new() };
            self.rows[i].off_why = why;
            keep[i] = false;
            stops.push((i, by));
        }
        let was: Vec<bool> = (0..n).map(|i| keep[i] && self.order_has(&idx, &out, &self.rows[i].id)).collect();
        // (the mods that need others first: the reverse of the load order)
        stops.sort_by(|a, b| self.rows[b.0].load_order.cmp(&self.rows[a.0].load_order));
        for (i, by) in stops {
            let id = ModId::new(self.rows[i].id.as_str());
            if self.rows[i].running {
                let own = by == self.rows[i].id;
                let why = if self.rows[i].gone {
                    "its files were removed from the mods folder".to_owned()
                } else if own {
                    "turned off in the Mods tab".to_owned()
                } else {
                    format!("turned off: {by}, which it needs, was turned off")
                };
                if let Some(n) = crate::services::event_number("stopping") {
                    let payload = crate::value::Value::Record(vec![
                        (
                            "reason".into(),
                            crate::value::Value::String(if own { "disabled" } else { "dependency" }.into()),
                        ),
                        ("mod".into(), crate::value::Value::String(by.clone())),
                    ]);
                    scripts.fire(main, services, n, &payload, Some(&id));
                }
                self.rows[i].turning_off = true;
                log(&format!("script runtime: {id} {why}"));
                if matches!(self.rows[i].kind, RowKind::NativeSystem(_)) {
                    self.stop_native(main, services, i);
                    self.gone(main, services, &id, &crate::script::Stop::plain(why.clone()));
                } else {
                    scripts.stop(main, &id, &why);
                }
            } else {
                let on = self.rows[i].switch_on;
                if self.rows[i].state == State::Waits {
                    services.perms.get_mut().withdraw(id.as_str());
                }
                services.claims.get_mut().undeclare(id.as_str());
                if on {
                    let w = self.rows[i].off_why.clone();
                    self.rows[i].set(State::NotLoaded, w);
                } else {
                    self.rows[i].set(State::Off, "");
                }
                log(&format!("mods: {id}: {}", if on { "not loaded now" } else { "turned off in the Mods tab" }));
            }
        }
        // 2. what starts: each live row turned on that is not loaded, when the resolver loads it beside every mod that
        // stays (again until none is added: a mod and the one it needs, turned on in either order)
        let mut was = was;
        let mut why: Vec<String> = vec![String::new(); n];
        loop {
            let mut added = false;
            for i in 0..n {
                let r = &self.rows[i];
                if !r.live || keep[i] || r.turning_off || !r.switch_on || r.active() {
                    continue;
                }
                let runs = self.manifest(&r.id).is_some_and(|m| m.has_script() || m.content.is_some());
                if runs && !r.system && !(self.cfg.confined)() {
                    if !r.confine_wait {
                        let why = self.held_text();
                        warn(&format!("mods: {}: turned on while the game runs, not started: {why}", r.id));
                        self.rows[i].confine_wait = true;
                        self.rows[i].set(State::Cannot, &why);
                    }
                    continue;
                }
                keep[i] = true;
                let (idx, out) = self.resolve_rows(&keep);
                let fits = self.order_has(&idx, &out, &self.rows[i].id)
                    && (0..n).all(|j| !was[j] || self.order_has(&idx, &out, &self.rows[j].id));
                if !fits {
                    why[i] = self.not_loaded_why(i, &out, &was);
                    keep[i] = false;
                    continue;
                }
                for (k, &o) in out.order.iter().enumerate() {
                    let fid = idx[o];
                    if let Some(j) = self.row(&self.found[fid].id) {
                        self.rows[j].load_order = k;
                        if j == i && self.rows[i].chosen.is_none() {
                            self.rows[i].chosen = Some(fid);
                        }
                    }
                }
                was[i] = true;
                added = true;
                why[i].clear();
                let Some(c) = self.rows[i].chosen else { continue };
                let man = self.found[c].manifest.clone().expect("chosen");
                if man.runtime.is_none() && self.found[c].native.is_none() {
                    log(&format!("mods: {}: turned on in the Mods tab: loads (no script)", self.rows[i].id));
                    self.rows[i].set(State::Content, "");
                } else {
                    log(&format!("mods: {}: turned on in the Mods tab", self.rows[i].id));
                    self.prepare(main, services, i);
                }
            }
            if !added {
                break;
            }
        }
        for (r, reason) in self.rows.iter_mut().zip(&why) {
            if !r.live || r.turning_off || r.active() {
                continue;
            }
            if !r.switch_on {
                r.confine_wait = false;
                if r.state != State::Off {
                    r.set(State::Off, "");
                }
            } else if !reason.is_empty() && (r.state != State::NotLoaded || r.why != *reason) {
                warn(&format!("mods: {}: turned on, not loaded: {reason}", r.id));
                r.set(State::NotLoaded, reason.clone());
            }
        }
    }
}
