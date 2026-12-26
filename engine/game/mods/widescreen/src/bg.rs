//! The pause menu's background in pieces (`host/hos_wide_ui.c`'s `hos_wide_ui_bg` and `hos_wide_ui_bg_draw`), with
//! Ultrawide menus at Extended: its pages are spaced wider apart, so the background is drawn as three pieces, its
//! left half the extra further left, a column at its centre over the gap between, its right half the extra further
//! right.
//!
//! A picture's draw is made in two steps: its record is packed into the frame's constants, which its drawer keeps,
//! and the drawer draws with them later (`crate::wide::PictureSite`, `draw_piece`). For the background
//! the record is packed three times here, each with a piece; the drawer keeps the left half's, and the other two are
//! drawn just before it, at its draw.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::wide::has_draw_picture;
use crate::wide::{PictureRecord, PictureSite, draw_piece, drawer_packed};
use guest::GuestCtx;

use crate::names::Rule;
use crate::state::{MENUS_FAST, with_ui};
use crate::ui::Ui;

/// The drawers split at once at most.
pub const SPLITS: usize = 8;
/// The cut, in widths from the picture's left: its centre, the Equipment page's.
const SPLIT_AT: f32 = 0.5;

/// One drawer's pieces.
#[derive(Debug, Clone, Copy, Default)]
struct Split {
    drawer: u64,
    pane: u64,
    layout: u64,
    /// What the drawer keeps: the left half's pack.
    left: [u64; 3],
    /// The right half's and the centre's packs.
    out: [[u64; 3]; 2],
    generation: u32,
    /// Its pieces were drawn since the pack.
    drawn: bool,
    /// Its pieces are being drawn now (their draw reaches the site again: it is left alone).
    drawing: bool,
}

static SPLITS_NOW: Mutex<[Split; SPLITS]> = Mutex::new(
    [Split {
        drawer: 0,
        pane: 0,
        layout: 0,
        left: [0; 3],
        out: [[0; 3]; 2],
        generation: 0,
        drawn: false,
        drawing: false,
    }; SPLITS],
);

/// The pieces were told in the log once.
static TOLD: AtomicBool = AtomicBool::new(false);

fn splits() -> std::sync::MutexGuard<'static, [Split; SPLITS]> {
    SPLITS_NOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn find(s: &[Split; SPLITS], drawer: u64) -> Option<usize> {
    s.iter().position(|x| x.drawer != 0 && x.drawer == drawer)
}

/// A slot for `drawer`: its own, else one free, stale (another generation, or its pane gone), else one whose pieces
/// were drawn already. A completed draw is kept for repeated passes until its slot is needed.
fn slot(s: &[Split; SPLITS], ui: &Ui, drawer: u64, generation: u32) -> Option<usize> {
    if let Some(i) = find(s, drawer) {
        return Some(i);
    }
    let mut completed = None;
    for (i, x) in s.iter().enumerate() {
        if x.drawer == 0 || x.generation != generation {
            return Some(i);
        }
        if !ui.node(x.pane).is_some_and(|n| !n.dead && n.layout == x.layout) {
            return Some(i);
        }
        if x.drawn && completed.is_none() {
            completed = Some(i);
        }
    }
    completed
}

/// At `ui.pictureConstants`, after a picture's record was packed, before the drawer keeps what it returned.
pub(crate) fn constants(g: &mut GuestCtx<'_>) {
    if !MENUS_FAST.load(Ordering::Acquire) {
        return;
    }
    let site = PictureSite::of(g);
    // (how far the pages are apart: the background's only, spaced as a page)
    let (e, layout, generation) = with_ui(|ui| {
        let n = if ui.shape.menus { ui.node(site.pane.0) } else { None };
        let e = n.filter(|n| n.class.rule == Rule::Split && n.space > 0.0).map_or(0.0, |_| ui.shape.mex);
        (e, n.map_or(0, |n| n.layout), ui.menu_generation)
    });
    let drop_own = || {
        let mut s = splits();
        if let Some(i) = find(&s, site.drawer) {
            s[i].drawer = 0;
        }
    };
    if e <= 0.0 {
        drop_own();
        return;
    }
    // (no slot free: the background drawn whole, as the game packed it)
    // (the locks in one order everywhere: the splits', then the planner's)
    let free = {
        let s = splits();
        with_ui(|ui| slot(&s, ui, site.drawer, generation)).is_some()
    };
    if !free {
        return;
    }
    let Some(o) = PictureRecord::read(site.record).filter(|o| o.w > 1.0 && o.m0[0] > 1e-3) else {
        drop_own();
        return;
    };
    let half = o.w * SPLIT_AT;
    let gap = 2.0 * e / o.m0[0];
    // (the right half, the centre column between, then the left half: the drawer's own)
    let pieces = [(SPLIT_AT, 1.0, o.w - half, e), (SPLIT_AT, SPLIT_AT, gap, -e), (0.0, SPLIT_AT, half, -e)];
    let mut made = [[0u64; 3]; 3];
    for (k, (t0, t1, wide, d)) in pieces.into_iter().enumerate() {
        o.write_piece(site.record, t0, t1, wide, d);
        match site.pack(g) {
            Ok(Some(p)) => made[k] = p,
            _ => {
                drop_own();
                return;
            }
        }
    }
    {
        let mut s = splits();
        let Some(i) = with_ui(|ui| slot(&s, ui, site.drawer, generation)) else { return };
        s[i] = Split {
            drawer: site.drawer,
            pane: site.pane.0,
            layout,
            left: made[2],
            out: [made[0], made[1]],
            generation,
            drawn: false,
            drawing: false,
        };
    }
    // (the drawer keeps the left half's)
    PictureSite::set_packed_regs(g, made[2]);
    if !TOLD.swap(true, Ordering::Relaxed) {
        crate::log::say(format!(
            "wide ui: the pause menu's background drawn in three pieces, {:.0} units apart",
            2.0 * e
        ));
    }
}

/// At `ui.pictureDraw`, the start of a picture's draw (the drawer x0, what it draws with x1): the pieces before the
/// drawer's own.
pub(crate) fn draw(g: &mut GuestCtx<'_>) {
    if !MENUS_FAST.load(Ordering::Acquire) {
        return;
    }
    let (drawer, with) = crate::wide::draw_site(g);
    let (menus, generation) = with_ui(|ui| (ui.shape.menus, ui.menu_generation));
    if !menus {
        return;
    }
    let pieces = {
        let mut s = splits();
        let Some(i) = find(&s, drawer) else { return };
        if s[i].generation != generation || s[i].drawing {
            return;
        }
        // (the drawer can have been let go and made again at the same address)
        if drawer_packed(drawer) != Some(s[i].left) {
            s[i].drawer = 0;
            return;
        }
        if !has_draw_picture() {
            return;
        }
        s[i].drawing = true;
        s[i].out
    };
    for packed in pieces {
        // (a piece's own draw failing leaves the drawer's constants its own: the next piece is tried as well)
        let _ = draw_piece(g, drawer, with, packed);
    }
    let mut s = splits();
    if let Some(i) = find(&s, drawer) {
        s[i].drawing = false;
        s[i].drawn = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slot_is_the_drawers_own_else_a_free_one_else_a_drawn_one() {
        let ui = Ui::new();
        let mut s = [Split::default(); SPLITS];
        assert_eq!(slot(&s, &ui, 0x10, 0), Some(0), "a free one");
        s[3] = Split { drawer: 0x10, ..Split::default() };
        assert_eq!(slot(&s, &ui, 0x10, 0), Some(3), "its own");
        for (i, x) in s.iter_mut().enumerate() {
            *x = Split { drawer: 0x100 + i as u64, generation: 1, ..Split::default() };
        }
        assert_eq!(slot(&s, &ui, 0x10, 0), Some(0), "another generation's: stale");
        // (every slot of this generation, their panes gone: stale too)
        assert_eq!(slot(&s, &ui, 0x10, 1), Some(0));
    }
}
