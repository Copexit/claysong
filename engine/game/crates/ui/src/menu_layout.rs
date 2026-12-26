//! Where the Insert menu's parts are, pixels of the window: its banner, the card its page is in, the help card beside
//! it and the controller bar, in the full size and in compact. One place for the menu's frame (`longshot-game`
//! `screens/menu_frame.rs` draws it), the hosted page's rects (`longshot-game` `ui.rs`) and the tests' fake game.

use crate::core::COMPACT_DENSITY;

/// What the layout is worked out from.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Screen {
    /// The window, pixels.
    pub w: f32,
    /// Its height.
    pub h: f32,
    /// The menu's unit (pixels per point of a 720-line window, at its Menu size).
    pub unit: f32,
    /// The edge kept clear, pixels.
    pub safe: f32,
    /// The compact menu.
    pub compact: bool,
    /// The controller bar shows.
    pub bar: bool,
}

/// Design px (virtual px of a 1080-line screen at the Medium Menu size) in pixels: the unit over its 1080p Medium
/// value (`ui::unit`, vk_ui_theme.h: 1080 / 720 x 0.9).
#[must_use]
pub fn dp(unit: f32) -> f32 {
    unit.max(0.1) / 1.35
}

/// The controller bar's height when it shows, pixels (vk_ui_theme.h `prompt_bar_top`).
#[must_use]
pub fn bar_h(unit: f32) -> f32 {
    (48.0 * dp(unit)).round()
}

/// The least height a text of the frame is drawn at in compact, pixels (what it would be at the full size when that is
/// less): the page's own, [`crate::text::LEGIBLE_PX`].
#[must_use]
pub fn text_px(full: f32, compact: bool) -> f32 {
    if compact { (full * COMPACT_DENSITY).max(full.min(crate::text::LEGIBLE_PX)) } else { full }
}

impl Screen {
    /// What everything is scaled by: 1, or compact's.
    #[must_use]
    pub fn density(&self) -> f32 {
        if self.compact { COMPACT_DENSITY } else { 1.0 }
    }

    fn s(&self) -> f32 {
        self.unit.max(0.1)
    }

    /// The banner's height.
    #[must_use]
    pub fn banner_h(&self) -> f32 {
        let k = self.density();
        (52.0 * self.s() * k).max(self.safe.max(0.0) + 36.0 * self.s() * k).round()
    }

    /// The room between the screen's edges (its left, its bottom, the banner, the controller bar) and the card.
    #[must_use]
    pub fn edge(&self) -> f32 {
        (24.0 * dp(self.unit)).max(self.safe).floor()
    }

    /// The card's width: two fifths of the window, at least 640 design px, at most 60% of it; compact: a quarter.
    #[must_use]
    pub fn card_w(&self) -> f32 {
        if self.compact {
            return (self.w * 0.25).floor();
        }
        (self.w * 0.4).max(640.0 * dp(self.unit)).min(self.w * 0.6).floor()
    }

    /// The card the page is in, `[left, top, width, height]`: under the banner at the left, to the controller bar or
    /// the screen's bottom; compact: half the screen high, at the bottom left, its bottom margin the left one's, pushed
    /// up above the controller bar while the bar shows (the frame eases it there and back).
    #[must_use]
    pub fn card(&self) -> [f32; 4] {
        let w = self.card_w();
        if self.compact {
            let tall = (self.h * 0.5).floor();
            return [self.edge(), self.h - self.bar_now() - self.edge() - tall, w, tall];
        }
        let top = self.banner_h() + (24.0 * dp(self.unit)).floor();
        [self.edge(), top, w, (self.h - self.bar_now() - self.edge() - top).max(0.0)]
    }

    /// The hosted page's rect in the card (left, top, right, bottom), the controller bar not shown (the UI makes room
    /// for the bar itself, eased with its slide: `Host::hint_bar`; compact, by moving the page up with its card,
    /// `Host::lift`).
    #[must_use]
    pub fn page(&self) -> [f32; 4] {
        let [x, y, w, h] = Screen { bar: false, ..*self }.card();
        let k = dp(self.unit) * self.density();
        let (px, py) = ((16.0 * k).floor(), (10.0 * k).floor());
        [x + px, y + py, x + w - px, y + h - py]
    }

    /// The help card's room `[left, top, width, height]`: at the card's right, their bottoms level;
    /// its height is its text's, up to this one, drawn from its bottom.
    #[must_use]
    pub fn help(&self) -> [f32; 4] {
        let (d, k) = (dp(self.unit), self.density());
        let [x, y, w, h] = self.card();
        let gap = (16.0 * d).floor();
        let left = x + w + gap;
        let width = (720.0 * d * k).min(self.w - self.edge() - left).max(0.0);
        let bottom = y + h;
        let tall = (self.h * 0.4).min(bottom - y).max(0.0);
        [left, bottom - tall, width, tall]
    }

    fn bar_now(&self) -> f32 {
        if self.bar { bar_h(self.unit) } else { 0.0 }
    }

    /// The controller bar `[left, top, width, height]` (0 high when it does not show).
    #[must_use]
    pub fn bar(&self) -> [f32; 4] {
        [0.0, self.h - self.bar_now(), self.w, self.bar_now()]
    }

    /// The page's hint bar's height as it takes room from the page (`Host::hint_bar`): the full size's page ends at its
    /// top; compact's moves up by it, with its card (`Host::lift`).
    #[must_use]
    pub fn hint_bar(&self) -> f32 {
        bar_h(self.unit)
    }

    /// The banner's room for the page's top Tabs' titles and their keys' caps (left, top, right, bottom): its middle
    /// half, so neither the logo nor the build's name is under them.
    #[must_use]
    pub fn tabs(&self) -> [f32; 4] {
        [self.w * 0.25, 0.0, self.w * 0.75, self.banner_h()]
    }

    /// The banner's action's place (left, top, right, bottom): a square 70% of the banner's height, in its middle at its
    /// right end inside the safe margin. A hosted page's `banner` Choice is drawn there (`Host::action`: the Insert
    /// menu's power menu).
    #[must_use]
    pub fn action(&self) -> [f32; 4] {
        let hh = self.banner_h();
        let side = (hh * 0.7).round();
        let x1 = self.w.max(1.0) - self.safe.max(0.0);
        let y0 = ((hh - side) * 0.5).round();
        [x1 - side, y0, x1, y0 + side]
    }

    /// The room between the build's name and the banner's action.
    #[must_use]
    pub fn action_gap(&self) -> f32 {
        20.0 * dp(self.unit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screens() -> impl Iterator<Item = Screen> {
        let sizes =
            [(1280.0, 720.0), (1280.0, 800.0), (1920.0, 1080.0), (2560.0, 1080.0), (2560.0, 1440.0), (3440.0, 1440.0)];
        sizes.into_iter().flat_map(|(w, h)| {
            [(0.78, 0.025), (0.9, 0.025), (1.2, 0.05)].into_iter().flat_map(move |(k, safe)| {
                [(false, false), (false, true), (true, false), (true, true)]
                    .into_iter()
                    .map(move |(compact, bar)| Screen { w, h, unit: h / 720.0 * k, safe: h * safe, compact, bar })
            })
        })
    }

    #[test]
    fn nothing_overlaps_on_any_screen_and_menu_size() {
        for m in screens() {
            let at = format!("{m:?}");
            let [cx, cy, cw, ch] = m.card();
            assert!(cx >= m.edge() && cy > m.banner_h() && cw > 0.0 && ch > 0.0, "{at}");
            let [hx, hy, hw, hh] = m.help();
            let gap = hx - (cx + cw);
            assert!(gap > 0.0 && gap <= 24.0 * dp(m.unit), "the help card right beside the card: {at}");
            assert!(hw > 150.0 * dp(m.unit) && hx >= m.edge() - 0.5 && hx + hw <= m.w - m.edge() + 0.5, "{at}");
            assert!((hy + hh - (cy + ch)).abs() < 0.5, "their bottoms level: {at}");
            assert!(hy >= m.banner_h(), "{at}");
            let by = m.h - if m.bar { bar_h(m.unit) } else { 0.0 };
            assert!(cy + ch < by && hy + hh < by, "the controller bar over neither: {at}");
            let p = m.page();
            assert!(p[0] > cx && p[2] < cx + cw && p[1] >= cy, "the page inside the card: {at}");
            // (compact: the page moved up with its card by the bar; the full size's ends at the bar's top)
            let lift = if m.bar && m.compact { m.hint_bar() } else { 0.0 };
            let bottom = p[3] - if m.bar { m.hint_bar() } else { 0.0 };
            assert!(p[1] - lift >= cy && bottom <= cy + ch, "the page inside the card: {at}");
            let t = m.action();
            assert!(t[3] <= m.banner_h() && t[2] <= m.w, "{at}");
        }
    }

    #[test]
    fn compact_is_half_the_height_and_a_quarter_of_the_width() {
        for m in screens().filter(|m| m.compact) {
            let [_, _, w, h] = m.card();
            assert!((w - m.w * 0.25).abs() < 1.0 && (h - m.h * 0.5).abs() < 1.0, "{m:?}");
            let [x, y, w2, h2] = m.card();
            assert!((x - m.edge()).abs() < 0.5 && x + w2 < m.w, "at the left, its margin kept: {m:?}");
            let bar = if m.bar { bar_h(m.unit) } else { 0.0 };
            assert!((y + h2 + m.edge() + bar - m.h).abs() < 0.5, "at the bottom margin, or above the bar: {m:?}");
            let other = Screen { bar: !m.bar, ..m }.card();
            assert!(((other[1] - y).abs() - bar_h(m.unit)).abs() < 0.5, "the bar pushes it up: {m:?}");
            assert!(other[0] == x && other[2] == w2 && other[3] == h2, "only its place moves: {m:?}");
            let full = Screen { compact: false, ..m };
            assert!(m.banner_h() < full.banner_h() && m.help()[2] < full.help()[2] + 0.5, "{m:?}");
        }
    }

    #[test]
    fn compacts_text_never_goes_under_the_readable_size() {
        assert!((text_px(21.0 * 720.0 / 1080.0, true) - crate::text::LEGIBLE_PX).abs() < 0.01, "720 lines");
        assert!((text_px(21.0, true) - 21.0 * COMPACT_DENSITY).abs() < 0.01, "1080 lines: scaled");
        assert!((text_px(9.0, true) - 9.0).abs() < 0.01, "never more than at the full size");
        assert!((text_px(21.0, false) - 21.0).abs() < 0.01);
    }
}
