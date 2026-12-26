//! What `claysong/mods`' `inspect()` reads (the loader's rows and the engine's numbers, [`view`]) and what its
//! `restart`, `setEnabled` and `reload` asked of the loader ([`apply`]), for `api::services::inspect`.

use api::ModId;
use api::loader::{Loader, State};
use api::services::Services;
use api::services::inspect::{ControlAsk, InspectBudget, InspectRow, InspectView, ScriptNumbers};
use game_sites::MainThread;
use script::QuickJsHost;
use script::limits::{ALL_FRAME_WARN_NS, CALLBACK_NS, HEAP_LIMIT, MOD_FRAME_FAULT_NS, MOD_FRAME_WARN_NS};
use serde_json::json;

fn state_name(s: State) -> &'static str {
    match s {
        State::Pending => "starting",
        State::Running => "running",
        State::Waits => "waiting",
        State::Stopped => "stopped",
        State::Failed => "failed",
        State::NotLoaded => "not-loaded",
        State::Cannot => "cannot",
        State::Content => "files",
        State::Off | State::Broken | State::Held => "off",
    }
}

/// Nanoseconds as milliseconds.
#[allow(clippy::cast_precision_loss)]
pub(crate) fn ms(ns: i64) -> f64 {
    ns as f64 / 1e6
}

/// The view of every row, after the loader's frame.
#[must_use]
pub fn view(loader: &Loader, scripts: &QuickJsHost) -> InspectView {
    let rows = loader
        .rows()
        .iter()
        .map(|row| {
            let id = ModId::new(row.id.as_str());
            let m = loader.manifest(&row.id);
            let control = loader.control_row(&row.id);
            let script_mod = m.as_ref().is_some_and(|m| m.runtime.is_some());
            let script = scripts.stats(&id).map(|st| {
                let n = scripts.inspect(&id).unwrap_or_default();
                let s = &n.slow;
                let last_slow = (s.frame != 0).then(|| {
                    json!({
                        "frame": s.frame, "faulted": s.faulted, "cpuMs": ms(s.cpu_ns), "wallMs": ms(s.wall_ns),
                        "apiMs": ms(s.host_ns), "apiCpuMs": ms(s.host_cpu_ns), "kernelMs": ms(s.sys_ns), "apiCalls": s.host_calls,
                        "calls": s.calls.iter().map(|c| json!({"name": c.name, "ms": ms(c.ns), "cpuMs": ms(c.cpu_ns), "count": c.calls})).collect::<Vec<_>>(),
                        "gcMs": ms(s.gc_ns), "gcRuns": s.gcs, "ownMs": ms(s.own_ns),
                        "pageFaults": if s.major_faults < 0 { serde_json::Value::Null } else { json!(s.major_faults) },
                    })
                });
                ScriptNumbers {
                    history: n.history,
                    max_ns: st.frame_max_ns,
                    faults: st.faults,
                    warnings: n.warnings,
                    last_fault: st.last_error,
                    last_breakdown: n.last_cost,
                    last_slow,
                    heap: st.heap,
                    heap_limit: HEAP_LIMIT,
                    gc_last_ns: n.gc_last_ns,
                    gc_runs: n.gcs,
                    subscriptions: st.subs,
                }
            });
            InspectRow {
                id: row.id.clone(),
                name: m.as_ref().map_or_else(|| row.id.clone(), |m| m.name.clone()),
                version: row.version.clone().or_else(|| m.as_ref().map(|m| m.version.to_string())).unwrap_or_default(),
                system: row.system,
                required: row.required,
                state: state_name(row.state),
                why: row.why.clone(),
                live: row.live,
                can_restart: control.as_ref().is_some_and(|c| c.stopped && c.chosen),
                can_reload: script_mod && control.as_ref().is_some_and(|c| c.folder && !c.system),
                script,
                given: None,
            }
        })
        .collect();
    InspectView {
        budget: InspectBudget {
            callback_ms: ms(CALLBACK_NS),
            frame_warn_ms: ms(MOD_FRAME_WARN_NS),
            frame_fault_ms: ms(MOD_FRAME_FAULT_NS),
            all_warn_ms: ms(ALL_FRAME_WARN_NS),
            heap_bytes: HEAP_LIMIT,
        },
        rows,
    }
}

/// One ask of a system mod's, made of the loader (after the services' frame).
pub fn apply(main: &MainThread, ask: ControlAsk, loader: &mut Loader, services: &mut Services) {
    match ask {
        ControlAsk::Restart(id) => {
            if !loader.restart(&id) {
                host_sys::log::info(&format!("mods: {id}: a restart asked, but it is not stopped or failed now"));
            }
        }
        ControlAsk::SetEnabled(id, on) => {
            loader.control_set(main, services, &id, on);
        }
        ControlAsk::Reload(id) => reload(loader, &id),
    }
}

/// `reload(id)`: hot reload's watch asked to reload the mod at the next frame's end (`Watch::request`); a refusal is
/// said in the log.
fn reload(loader: &api::loader::Loader, id: &str) {
    if let Err(e) = loader.watch().request(id) {
        host_sys::log::info(&format!("mods: {id}: a reload asked: {e}"));
    }
}
