//! The HUD screens' update (`host/hos_wide_ui.c`'s `hos_gameplay_hud_screen`, which the builder wraps around the
//! game's 0x802f1380): the map screen tells the planner which map it draws and where the custom placement puts the
//! minimap, and the HUD toggle hides the gameplay HUD by collapsing its draw.
//!
//! The host's wrap calls [`hud_update_begin`] before the game's update and [`hud_update_end`] after it, on the same
//! thread. The update both draws and runs the HUD's animation and input: hidden, only its draw is collapsed, and the
//! game's values are back after it, so the next draw can show the HUD.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::layout::{CANVAS_HALF, CANVAS_HALF_Y};
use crate::wide::{collapse_projection, is_gameplay_hud_screen, is_map_screen, is_minimap, restore_projection};

use crate::hud::{DEFAULT_PLACEMENT, IDENTITY, hud_transform};
use crate::panes::Scope;
use crate::state::{RUNNING, ui_scales, with_ui};
use crate::ui::MapMode;

/// The gameplay HUD is hidden (the HUD toggle's key, `hos_gameplay_hud_hidden`).
static HUD_HIDDEN: AtomicBool = AtomicBool::new(false);

/// An object's vtable: its first word.
const VTABLE: u64 = 0;

/// The minimap's frame at 16:9, across (left, right) and up (bottom, top), its labels and direction marker just
/// outside it: what its custom placement moves.
const MINIMAP_FRAME: [f32; 4] = [1200.0, 1860.0, -1040.0, -360.0];

thread_local! {
    /// The map screen's scope on this thread, while its update runs (the panes it places read it).
    static SCOPE: Cell<Scope> = const { Cell::new(Scope { map: MapMode::Unscoped, minimap: IDENTITY }) };
    /// The map screens this thread updated last, and the map each drew (`refresh_map_mode`'s ring).
    static SEEN: Cell<([(u64, MapMode); 4], usize)> = const { Cell::new(([(0, MapMode::Unscoped); 4], 0)) };
}

/// The scope the panes placed on this thread are in.
#[must_use]
pub fn scope() -> Scope {
    SCOPE.with(Cell::get)
}

/// The HUD toggle's key was pressed (`hos_gameplay_hud_toggle`): whether the gameplay HUD is hidden now. Nothing
/// while the mod is off.
pub fn toggle_hud() -> bool {
    if !RUNNING.load(Ordering::Acquire) {
        return false;
    }
    let was = HUD_HIDDEN.fetch_xor(true, Ordering::Relaxed);
    crate::log::say(format!("hud: gameplay HUD {}", if was { "visible" } else { "hidden" }));
    !was
}

/// The HUD shown again (the mod stopped).
pub(crate) fn show_hud() {
    HUD_HIDDEN.store(false, Ordering::Relaxed);
}

/// What [`hud_update_begin`] changed, for [`hud_update_end`] to put back.
#[derive(Debug, Clone, Copy, Default)]
#[must_use = "the update's end puts back what its begin changed"]
pub struct HudUpdate {
    collapsed: Option<(u64, [u32; 4])>,
    previous: Option<Scope>,
}

/// A map screen's mode changed on this thread: its panes' cached transforms are made again. One thread may update
/// both the minimap's and the pause map's screens in a frame, without making both dirty at every draw.
fn refresh_map_mode(screen: u64, mode: MapMode) {
    let (mut seen, next) = SEEN.with(Cell::get);
    let force = if let Some(s) = seen.iter_mut().find(|s| s.0 == screen) {
        let changed = s.1 != mode;
        s.1 = mode;
        SEEN.with(|c| c.set((seen, next)));
        changed
    } else {
        seen[next] = (screen, mode);
        SEEN.with(|c| c.set((seen, (next + 1) % seen.len())));
        true
    };
    if force {
        with_ui(|ui| ui.force = 3);
    }
}

/// Before a HUD screen's update (`screen`, the update's x0).
pub fn hud_update_begin(screen: u64) -> HudUpdate {
    let mut u = HudUpdate::default();
    if screen == 0 || !RUNNING.load(Ordering::Acquire) {
        return u;
    }
    let hidden = HUD_HIDDEN.load(Ordering::Relaxed);
    if !is_map_screen(screen) {
        let vtable = game_core::mem::read::<u64>(screen, VTABLE).unwrap_or(0);
        if hidden && is_gameplay_hud_screen(vtable) {
            u.collapsed = collapse_projection(screen).map(|saved| (screen, saved));
        }
        return u;
    }
    // (UIMapMenuScreen runs both maps: IsMiniMap scopes the minimap's clip, contents and small-key counter to their
    // shared transform; the full map's badges stay in its equipment strip)
    let mini = is_minimap(screen);
    let (packed, ex, ey) = with_ui(|ui| (ui.minimap_placement, ui.shape.ex, ui.shape.ey));
    let mode = if mini { MapMode::Minimap } else { MapMode::Page };
    let previous = scope();
    refresh_map_mode(screen, mode);
    let minimap = if mini && packed != DEFAULT_PLACEMENT {
        let (qx, qy) = ui_scales();
        let [x0, x1, y0, y1] = MINIMAP_FRAME;
        hud_transform(
            packed,
            x0 + ex,
            x1 + ex,
            y0 - ey,
            y1 - ey,
            CANVAS_HALF / if qx > 0.0 { qx } else { 1.0 },
            CANVAS_HALF_Y / if qy > 0.0 { qy } else { 1.0 },
        )
    } else {
        IDENTITY
    };
    SCOPE.with(|c| c.set(Scope { map: mode, minimap }));
    u.previous = Some(previous);
    if mini && hidden {
        u.collapsed = collapse_projection(screen).map(|saved| (screen, saved));
    }
    u
}

/// After the update: what its begin changed put back.
pub fn hud_update_end(u: HudUpdate) {
    if let Some((screen, saved)) = u.collapsed {
        restore_projection(screen, saved);
    }
    if let Some(previous) = u.previous {
        SCOPE.with(|c| c.set(previous));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn while_the_mod_is_off_an_update_changes_nothing() {
        let u = hud_update_begin(0x9000_0000);
        assert!(u.collapsed.is_none() && u.previous.is_none());
        hud_update_end(u);
        assert_eq!(scope(), Scope { map: MapMode::Unscoped, minimap: IDENTITY });
        assert!(!toggle_hud(), "no toggle while off");
    }

    #[test]
    fn a_map_screen_seen_again_in_the_same_mode_forces_nothing_new() {
        refresh_map_mode(0x1234, MapMode::Minimap);
        let (seen, _) = SEEN.with(Cell::get);
        assert!(seen.contains(&(0x1234, MapMode::Minimap)));
        refresh_map_mode(0x1234, MapMode::Page);
        let (seen, _) = SEEN.with(Cell::get);
        assert!(seen.contains(&(0x1234, MapMode::Page)), "its mode noted again");
    }
}
