//! The system mod `system/sprint-walk`: its manifest, its start and stop, and its rows' values published to the
//! threads that read them.

use std::sync::atomic::Ordering;

use api::journal::Live;
use api::services::LogLevel;
use api::settings::{Publish, SettingValue};
use api::{Mod, ModCx, ModError};
use game_sites::{Handler, SiteFn, SiteId, chain};

use crate::log;
use crate::settings::{WALK_MODE, WALK_SPEED, WALK_SPEED_DEFAULT};
use crate::sites::{self, RUNNING, SPRINT, WALK};

/// The mod's id.
pub const ID: &str = "system/sprint-walk";

/// The game's sites its handlers use.
pub const SITES: [&str; 2] = ["sprint.hero", "sprint.stance"];

/// Its handlers' place among a site's handlers (lowest first; the game's own callback runs last, innermost).
const PRIORITY: i32 = 0;

/// Why the mod did not start.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SprintError {
    /// A site refused its handler.
    #[error("the sprint's handler on {site}: {source}")]
    Site {
        /// The site.
        site: &'static str,
        /// Why.
        source: game_sites::SiteError,
    },
}

impl SprintError {
    /// A stable number for the error.
    #[must_use]
    pub fn code(&self) -> u32 {
        match self {
            SprintError::Site { source, .. } => 100 + source.code(),
        }
    }
}

/// Sprint and walk, as a native system mod.
pub struct SprintWalk;

/// Adds `f` to the site named `site`, taken off again when the mod stops (its journal's live effect). A site this
/// game build does not have is skipped, logged.
fn hook(cx: &mut ModCx<'_>, site: &'static str, f: SiteFn) -> Result<(), SprintError> {
    let Some(id) = SiteId::by_name(site) else {
        log::say(format!("sprint: this build has no hook site {site}: the sprint does nothing there"));
        return Ok(());
    };
    let handle = chain::add(id, PRIORITY, Handler::Fn(f)).map_err(|source| SprintError::Site { site, source })?;
    cx.journal().live(Live {
        what: format!("the sprint's handler on {site}"),
        undo: Box::new(move |_, _| {
            chain::remove(handle);
        }),
    });
    Ok(())
}

/// A setting's value as a number, `otherwise` when it cannot be read.
fn setting_i64(cx: &mut ModCx<'_>, key: &str, otherwise: i64) -> i64 {
    cx.settings().get(key).map_or(otherwise, |v: SettingValue| i64::of_value(&v))
}

/// The lines the reads and the handlers kept, written to the game's log under the mod's id.
fn write_log(cx: &mut ModCx<'_>) {
    for line in log::take() {
        cx.api.log(LogLevel::Info, &line);
    }
}

/// Publishes the walk rows' values to the keyboard's thread.
fn publish_rows(cx: &mut ModCx<'_>) {
    let mode = setting_i64(cx, WALK_MODE, 0);
    let speed = setting_i64(cx, WALK_SPEED, WALK_SPEED_DEFAULT);
    sites::WALK_MODE.store(mode, Ordering::Relaxed);
    sites::WALK_SPEED.store(speed, Ordering::Relaxed);
}

impl Mod for SprintWalk {
    fn start(&mut self, cx: &mut ModCx<'_>) -> Result<(), ModError> {
        cx.api.require(api::bindings::Permission::HooksUnsafe)?;
        SPRINT.reset();
        // (a fresh Walk key: one held as the mod starts counts only after its release)
        WALK.read(true, false, false);
        publish_rows(cx);
        let hooks: [(&'static str, SiteFn); 2] = [(SITES[0], sites::on_hero), (SITES[1], sites::on_stance)];
        for (site, f) in hooks {
            hook(cx, site, f).map_err(|e| ModError::Refused(e.to_string()))?;
        }
        RUNNING.store(true, Ordering::Release);
        cx.journal().live(Live {
            what: "the sprint's and the Walk key's reads".to_owned(),
            undo: Box::new(|_, _| {
                RUNNING.store(false, Ordering::Release);
                SPRINT.reset();
            }),
        });
        Ok(())
    }

    fn frame(&mut self, cx: &mut ModCx<'_>) {
        write_log(cx);
    }

    fn setting_changed(&mut self, cx: &mut ModCx<'_>, key: &str) {
        if key == WALK_MODE || key == WALK_SPEED {
            publish_rows(cx);
        }
    }

    fn stop(&mut self, cx: &mut ModCx<'_>) {
        // (the journal takes the handlers off and resets the sprint after this; the reads stop counting at once)
        RUNNING.store(false, Ordering::Release);
        write_log(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manifest_names_its_sites_and_rows() {
        let m = crate::manifest();
        assert_eq!(m.id, "system/sprint-walk");
        assert_eq!(m.permissions.as_ref(), ["hooks.unsafe"]);
        assert_eq!(m.sites.as_ref(), ["sprint.hero", "sprint.stance"]);
        let keys: Vec<&str> = m.settings.iter().map(|s| s.key.as_ref()).collect();
        assert_eq!(keys, ["walk_mode", "walk_speed", "sprint"]);
        assert_eq!(m.enabled, api::mods::Enabled::Always);
    }

    #[test]
    fn an_error_has_a_stable_code() {
        let e = SprintError::Site { site: "sprint.hero", source: game_sites::SiteError::Full("sprint.hero") };
        assert_eq!(e.code(), 103);
    }
}
