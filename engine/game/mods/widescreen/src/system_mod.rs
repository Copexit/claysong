//! The system mod `system/widescreen`: its manifest, its start and stop, and its rows' values published to the
//! threads that read them.

use std::sync::atomic::Ordering;

use api::journal::Live;
use api::services::LogLevel;
use api::settings::{Publish, SettingValue};
use api::{Mod, ModCx, ModError};
use game_sites::{Handler, SiteFn, SiteId, chain};

use crate::settings::{self, BUTTONS, HEALTH, HUD_LAYOUT, MINIMAP, RESET_HUD_PLACEMENT, ULTRAWIDE_MENUS, packed};
use crate::sides::{self, GRACE, WHEEL};
use crate::sites::HANDLERS;
use crate::state::{self, HUD_LAYOUT as HUD_LAYOUT_NOW, PLACEMENTS, RUNNING, WIDE_MENUS};
use crate::{log, screen};

/// The mod's id.
pub const ID: &str = "system/widescreen";

/// Its handlers' place among a site's handlers (lowest first; the game's own callback runs last, innermost).
const PRIORITY: i32 = 0;

/// Why the mod did not start.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WideError {
    /// A site refused its handler.
    #[error("the widescreen handler on {site}: {source}")]
    Site {
        /// The site.
        site: &'static str,
        /// Why.
        source: game_sites::SiteError,
    },
}

impl WideError {
    /// A stable number for the error.
    #[must_use]
    pub fn code(&self) -> u32 {
        match self {
            WideError::Site { source, .. } => 100 + source.code(),
        }
    }
}

/// Widescreen UI, as a native system mod.
pub struct Widescreen;

/// Adds `f` to the site named `site`, taken off again when the mod stops (its journal's live effect). A site this
/// game build does not have is skipped, logged.
fn hook(cx: &mut ModCx<'_>, site: &'static str, f: SiteFn) -> Result<(), WideError> {
    let Some(id) = SiteId::by_name(site) else {
        log::say(format!("wide ui: this build has no hook site {site}"));
        return Ok(());
    };
    let handle = chain::add(id, PRIORITY, Handler::Fn(f)).map_err(|source| WideError::Site { site, source })?;
    cx.journal().live(Live {
        what: format!("the widescreen handler on {site}"),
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

/// The lines the present, the sites and the toggle kept, written to the game's log under the mod's id.
fn write_log(cx: &mut ModCx<'_>) {
    for line in log::take() {
        cx.api.log(LogLevel::Info, &line);
    }
}

/// Watches the programs the menu sides are told by. Without a renderer that takes program hooks there are no sides
/// (logged once), and the mod runs on.
fn watch_programs(cx: &mut ModCx<'_>) {
    let mut gfx = cx.api.gfx();
    match gfx.watch(WHEEL) {
        Ok(_) => sides::set_watching(true),
        Err(e) => log::say(format!("wide ui: no ultrawide menu sides: {e}")),
    }
}

/// What the watches saw, for the present's menu sides.
fn note_seen(cx: &mut ModCx<'_>) {
    if !sides::watching() {
        return;
    }
    let gfx = cx.api.gfx();
    if let Ok(wheel) = gfx.seen(WHEEL, GRACE) {
        sides::note_wheel(wheel);
    }
}

/// Publishes the rows' values to the presenting thread.
fn publish_rows(cx: &mut ModCx<'_>) {
    let layout = setting_i64(cx, HUD_LAYOUT, 0);
    let menus = setting_i64(cx, ULTRAWIDE_MENUS, 1);
    HUD_LAYOUT_NOW.store(layout, Ordering::Relaxed);
    WIDE_MENUS.store(menus, Ordering::Relaxed);
    for (k, group) in [HEALTH, BUTTONS, MINIMAP].into_iter().enumerate() {
        let p = packed(setting_i64(cx, group[0], 0), setting_i64(cx, group[1], 0), setting_i64(cx, group[2], 100));
        PLACEMENTS[k].store(p, Ordering::Relaxed);
    }
}

impl Mod for Widescreen {
    fn start(&mut self, cx: &mut ModCx<'_>) -> Result<(), ModError> {
        cx.api.require(api::bindings::Permission::HooksUnsafe)?;
        publish_rows(cx);
        for (site, f) in HANDLERS {
            hook(cx, site, f).map_err(|e| ModError::Refused(e.to_string()))?;
        }
        watch_programs(cx);
        RUNNING.store(true, Ordering::Release);
        cx.journal().live(Live {
            what: "the HUD's plan, the screens kept whole and the HUD toggle".to_owned(),
            undo: Box::new(|_, _| {
                RUNNING.store(false, Ordering::Release);
                sides::set_watching(false);
                screen::show_hud();
                state::release();
            }),
        });
        Ok(())
    }

    fn frame(&mut self, cx: &mut ModCx<'_>) {
        note_seen(cx);
        write_log(cx);
    }

    fn setting_changed(&mut self, cx: &mut ModCx<'_>, key: &str) {
        if key == RESET_HUD_PLACEMENT {
            // (Reset HUD placement: the three groups back at their places and sizes)
            for (k, v) in settings::reset_values() {
                let set = cx.settings().set(k, &v);
                if let Err(e) = set {
                    cx.api.log(LogLevel::Warn, &format!("wide ui: Reset HUD placement could not set {k}: {e}"));
                }
            }
        }
        publish_rows(cx);
    }

    fn stop(&mut self, cx: &mut ModCx<'_>) {
        // (the journal takes the handlers off and puts the panes back after this; the present stops planning now)
        RUNNING.store(false, Ordering::Release);
        write_log(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manifest_names_every_site_and_row() {
        let m = crate::manifest();
        assert_eq!(m.id, "system/widescreen");
        // (gfx.seen: the ring wheel's drawing, which the menu sides follow)
        assert_eq!(m.permissions.as_ref(), ["hooks.unsafe", "gfx.seen"]);
        assert_eq!(m.sites.len(), 24);
        assert!(m.sites.iter().all(|s| s.starts_with("wide.") || s.starts_with("ui.")));
        assert_eq!(m.settings.len(), 12);
        assert_eq!(m.enabled, api::mods::Enabled::Always);
    }

    #[test]
    fn an_error_has_a_stable_code() {
        let e = WideError::Site { site: "wide.hud", source: game_sites::SiteError::Outcome("wide.hud") };
        assert_eq!(e.code(), 102);
    }
}
