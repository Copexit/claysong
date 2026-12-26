//! The mod at its hook sites: each after one of the game's instructions, over
//! [`crate::wide`]'s register logic, with the values the picture and the planner publish. Every value is
//! 0 for a 16:9 picture, so the game runs as shipped then.
//!
//! The sites and what each does come from NX2guidewisp's recomp/patches-v111.txt, where they are credited to Ivan0xFF (MIT,
//! "The matrix-update, UI and movie sites: Copyright (c) 2026 Ivan0xFF"); the picture and scene size sites are the
//! same constants that file names; the save picture's site is Claysong's own. The HUD's layout sites are from
//! <https://upstream.invalid/NotRexed/Upstream/pull/2843>.

use std::cell::Cell;

use crate::layout as at;
use crate::wide;
use game_sites::{SiteCx, SiteFn};

use crate::panes::GameMem;
use crate::state::{forced, ui_scales, with_ui};
use crate::{bg, picture, screen, title};

thread_local! {
    /// The parent the pane whose transform this thread is making multiplies by (0: none), from `ui.paneParent` or
    /// `ui.paneNoParent` to `ui.panePlaced` in the same function.
    static PARENT: Cell<u64> = const { Cell::new(0) };
}

/// `wide.outSize`, `wide.outSizeOther`: the picture's size.
fn out_size(cx: &mut SiteCx<'_, '_>) -> i32 {
    wide::size(cx.guest(), picture::out_word());
    cx.next()
}

/// `wide.sceneSize`: the scene the game's upscaler takes in.
fn scene_size(cx: &mut SiteCx<'_, '_>) -> i32 {
    wide::size(cx.guest(), picture::scene_word());
    cx.next()
}

/// A ratio site: a 16:9 ratio just loaded becomes the picture's.
fn ratio_at(cx: &mut SiteCx<'_, '_>, site: at::RatioSite) -> i32 {
    wide::ratio(cx.guest(), site, picture::ratio());
    cx.next()
}

/// `wide.cameraRatio`: the camera's ratio, copied into the projection the renderer reads.
fn camera_ratio(cx: &mut SiteCx<'_, '_>) -> i32 {
    ratio_at(cx, at::CAMERA_RATIO)
}

/// `wide.projectionRatio`: sead's perspective projection's matrix update.
fn projection_ratio(cx: &mut SiteCx<'_, '_>) -> i32 {
    ratio_at(cx, at::PROJECTION_RATIO_SITE)
}

/// `wide.projectionRatioCopy`: its first inlined copy.
fn projection_ratio_copy(cx: &mut SiteCx<'_, '_>) -> i32 {
    ratio_at(cx, at::PROJECTION_RATIO_COPY)
}

/// `wide.projectionRatioCopy2`.
fn projection_ratio_copy2(cx: &mut SiteCx<'_, '_>) -> i32 {
    ratio_at(cx, at::PROJECTION_RATIO_COPY2)
}

/// `wide.projectionRatioCopy3`.
fn projection_ratio_copy3(cx: &mut SiteCx<'_, '_>) -> i32 {
    ratio_at(cx, at::PROJECTION_RATIO_COPY3)
}

/// `wide.clearance`: the camera's near-plane clearance keeps the game's ratio (issue 1703).
fn clearance(cx: &mut SiteCx<'_, '_>) -> i32 {
    wide::clearance(cx.guest(), at::CLEARANCE, picture::ratio());
    cx.next()
}

/// `wide.clearanceFollow`: its follow-up branch's.
fn clearance_follow(cx: &mut SiteCx<'_, '_>) -> i32 {
    wide::clearance(cx.guest(), at::CLEARANCE_FOLLOW, picture::ratio());
    cx.next()
}

/// `wide.hud`: every 2D screen not kept whole drawn with the UI projection scaled for the picture's shape.
fn hud(cx: &mut SiteCx<'_, '_>) -> i32 {
    let (qx, qy) = ui_scales();
    wide::hud(cx.guest(), picture::squeeze(), qx, qy, picture::keep_mask());
    cx.next()
}

/// `wide.bubble`: the speech bubble over a talking NPC lands over its speaker.
fn bubble(cx: &mut SiteCx<'_, '_>) -> i32 {
    let (qx, qy) = ui_scales();
    wide::bubble(cx.guest(), qx, qy);
    cx.next()
}

/// `wide.movie`: pre-rendered movies in the middle 16:9.
fn movie(cx: &mut SiteCx<'_, '_>) -> i32 {
    wide::movie(cx.guest(), picture::margin(), picture::ratio());
    cx.next()
}

/// `wide.savePicture`: the picture a save keeps shows the middle 16:9.
fn save_picture(cx: &mut SiteCx<'_, '_>) -> i32 {
    wide::save_picture(cx.guest(), picture::ratio());
    cx.next()
}

/// `ui.calcDirty`: while forced, a pane with no dirty bits still reaches its transform's remake.
fn calc_dirty(cx: &mut SiteCx<'_, '_>) -> i32 {
    wide::calc_dirty(cx.guest(), forced());
    cx.next()
}

/// `ui.paneDirty`: while forced, every pane remakes its transform.
fn pane_dirty(cx: &mut SiteCx<'_, '_>) -> i32 {
    wide::pane_dirty(cx.guest(), forced());
    cx.next()
}

/// `ui.paneNoParent`: the transform being made has no parent.
fn pane_no_parent(cx: &mut SiteCx<'_, '_>) -> i32 {
    PARENT.with(|p| p.set(0));
    cx.next()
}

/// `ui.paneParent`: the parent it multiplies by.
fn pane_parent(cx: &mut SiteCx<'_, '_>) -> i32 {
    let parent = wide::site_parent(cx.guest()).0;
    PARENT.with(|p| p.set(parent));
    cx.next()
}

/// `ui.panePlaced`: the pane's translation stored: noted, and moved by the plan.
fn pane_placed(cx: &mut SiteCx<'_, '_>) -> i32 {
    let pane = wide::site_placed(cx.guest()).0;
    let parent = PARENT.with(|p| p.replace(0));
    let scope = screen::scope();
    with_ui(|ui| ui.placed(&mut GameMem, pane, parent, scope));
    cx.next()
}

/// `ui.paneSize`: a pane the plan widens drawn the screen's width.
fn pane_size(cx: &mut SiteCx<'_, '_>) -> i32 {
    let (pane, _, _) = wide::site_size(cx.guest());
    let (w, h) = with_ui(|ui| ui.size(pane.0));
    if w.is_some() || h.is_some() {
        wide::scale_drawn_size(cx.guest(), w, h);
    }
    cx.next()
}

/// `ui.pictureConstants`: the area title card's frame packed in strips, the pause menu's background in pieces.
fn picture_constants(cx: &mut SiteCx<'_, '_>) -> i32 {
    if !title::constants(cx.guest()) {
        bg::constants(cx.guest());
    }
    cx.next()
}

/// `ui.pictureDraw`: their strips and pieces drawn before the drawer's own.
fn picture_draw(cx: &mut SiteCx<'_, '_>) -> i32 {
    if !title::draw(cx.guest()) {
        bg::draw(cx.guest());
    }
    cx.next()
}

/// `ui.layoutBuilt`: a list widened as it is built.
fn layout_built(cx: &mut SiteCx<'_, '_>) -> i32 {
    let layout = wide::site_built(cx.guest()).0;
    if crate::state::MENUS_FAST.load(std::sync::atomic::Ordering::Acquire) {
        with_ui(|ui| ui.built(&mut GameMem, layout));
    }
    cx.next()
}

/// `ui.listSetup`: a list kept at the screen's width widened before its engine counts its item slots.
fn list_setup(cx: &mut SiteCx<'_, '_>) -> i32 {
    if crate::state::MENUS_FAST.load(std::sync::atomic::Ordering::Acquire)
        && let Some((l, i)) = wide::site_list_setup(cx.guest())
        && let Some(pane) = l.pane(i)
    {
        with_ui(|ui| ui.list_setup(&mut GameMem, l.0, pane.0));
    }
    cx.next()
}

/// Every site the mod handles, and its handler.
pub const HANDLERS: [(&str, SiteFn); 24] = [
    ("wide.outSize", out_size),
    ("wide.outSizeOther", out_size),
    ("wide.sceneSize", scene_size),
    ("wide.cameraRatio", camera_ratio),
    ("wide.projectionRatio", projection_ratio),
    ("wide.projectionRatioCopy", projection_ratio_copy),
    ("wide.projectionRatioCopy2", projection_ratio_copy2),
    ("wide.projectionRatioCopy3", projection_ratio_copy3),
    ("wide.clearance", clearance),
    ("wide.clearanceFollow", clearance_follow),
    ("wide.hud", hud),
    ("wide.bubble", bubble),
    ("wide.movie", movie),
    ("wide.savePicture", save_picture),
    ("ui.calcDirty", calc_dirty),
    ("ui.paneDirty", pane_dirty),
    ("ui.paneNoParent", pane_no_parent),
    ("ui.paneParent", pane_parent),
    ("ui.panePlaced", pane_placed),
    ("ui.paneSize", pane_size),
    ("ui.pictureConstants", picture_constants),
    ("ui.pictureDraw", picture_draw),
    ("ui.layoutBuilt", layout_built),
    ("ui.listSetup", list_setup),
];

/// The sites' names, as the manifest lists them.
pub const SITES: [&str; 24] = {
    let mut out = [""; 24];
    let mut i = 0;
    while i < HANDLERS.len() {
        out[i] = HANDLERS[i].0;
        i += 1;
    }
    out
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_wide_and_ui_site_of_the_list_is_handled() {
        let mut wanted: Vec<&str> = game_sites::SiteId::all()
            .map(game_sites::SiteId::name)
            .filter(|n| n.starts_with("wide.") || n.starts_with("ui."))
            .collect();
        wanted.sort_unstable();
        let mut handled: Vec<&str> = SITES.to_vec();
        handled.sort_unstable();
        assert_eq!(handled, wanted);
    }
}
