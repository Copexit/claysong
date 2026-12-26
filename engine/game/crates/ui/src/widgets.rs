//! The behaviour primitives' own state, the UI thread's, by (mod, node): what the player does that the mod has not
//! answered yet (a scroll's offset, a Tabs' tab, a List's selection, a window's place and size while dragged, a text
//! being typed, a Keybind waiting), and the rules that turn input into a value. The value shown is always the mod's
//! (its props) but for a text being typed and a window being dragged, as in the old UI.

use std::collections::HashMap;

use crate::ops::{Kind, NodeProps};

/// A node's key: its mod's serial and its id.
pub type Key = (u32, u32);

/// A window's place as the player left it: its frame's top-left and size, virtual px.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Place {
    /// Its frame's top-left.
    pub x: f32,
    /// Likewise.
    pub y: f32,
    /// Its width (0: its own).
    pub w: f32,
    /// Its body's height (0: its own).
    pub h: f32,
    /// The props it was dropped against (x, y, width, height): when the mod gives others, its own win again.
    pub against: [Option<f32>; 4],
}

/// What the player drags.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Drag {
    /// A window by its title bar, from where the pointer took it (its offset into the frame).
    Move(Key, [f32; 2]),
    /// A window by its grip.
    Resize(Key, [f32; 2]),
    /// A Slider's thumb.
    Slider(Key),
    /// A Compare's divider.
    Compare(Key),
    /// A Scroll's or List's scrollbar thumb: from where the pointer took it (target px) and the offset then.
    Scroll(Key, f32, f32),
    /// The open dropdown's scrollbar thumb, likewise.
    PopupBar(f32, f32),
}

/// Every behaviour state.
#[derive(Debug, Default)]
pub struct Widgets {
    /// Scroll and List offsets, virtual px (x, y).
    pub scroll: HashMap<Key, [f32; 2]>,
    /// A Scroll or List was at its end (for `follow="end"`).
    pub at_end: HashMap<Key, bool>,
    /// An uncontrolled Tabs' tab.
    pub tab: HashMap<Key, u32>,
    /// A Tabs' titles' scroll when they pass their strip, virtual px (kept while its tab shows whole).
    pub tab_off: HashMap<Key, f32>,
    /// A List's selection since the player moved it (until the mod's `selected` changes).
    pub list: HashMap<Key, (u32, Option<u32>)>,
    /// A List's items that show, as told to the mod.
    pub range: HashMap<Key, (u32, u32)>,
    /// Windows' places as the player left them.
    pub places: HashMap<Key, Place>,
    /// Windows the player closed (hidden at once; open again when the mod mounts them again).
    pub closed: HashMap<Key, bool>,
    /// The drag in progress.
    pub drag: Option<Drag>,
    /// The Keybind waiting for a key.
    pub listening: Option<Key>,
    /// The laid-out sizes told to the mods (onLayout).
    pub sizes: HashMap<Key, [f32; 2]>,
    /// A Slider's value while dragged with `commitOnRelease` (sent as the drag ends).
    pub pending: HashMap<Key, f64>,
    /// Scroll and List offsets moving (y): a reveal's spring, a fling's glide, an end's pull back ([`crate::scroll`]).
    pub easing: HashMap<Key, crate::scroll::ScrollMotion>,
    /// The Choice open as a dropdown (the pointer's), and its list.
    pub popup: Option<Popup>,
}

/// A Choice opened as a dropdown: its control, how far its list is scrolled (virtual px) and where that eases to, and
/// its cursor (the keys' and the pad's row, the pointer's under it: one).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Popup {
    /// The Choice.
    pub key: Key,
    /// The list's scroll, virtual px.
    pub scroll: f32,
    /// Its scroll's motion, the shared one ([`crate::scroll`]): the cursor revealed by its spring, the wheel's glide.
    pub motion: crate::scroll::ScrollMotion,
    /// The most it scrolls, virtual px.
    pub most: f32,
    /// The row the cursor is on.
    pub cursor: usize,
}

impl Popup {
    /// Its scroll `dt` seconds on, as every Scroll's ([`crate::scroll::ScrollMotion::step`]); whether it moved.
    pub fn ease(&mut self, dt: f32) -> bool {
        if self.motion == crate::scroll::ScrollMotion::default() {
            return false;
        }
        let (x, done) = self.motion.step(self.scroll, dt, self.most);
        self.scroll = x;
        if done {
            self.motion = crate::scroll::ScrollMotion::default();
        }
        true
    }

    /// Whether its scroll is moving.
    #[must_use]
    pub fn moving(&self) -> bool {
        self.motion != crate::scroll::ScrollMotion::default()
    }
}
/// The gap between a dropdown and its control, virtual px.
pub const POPUP_GAP: f32 = 4.0;

/// A dropdown's row height, virtual px.
pub const POPUP_ROW: f32 = 48.0;
/// The most rows a dropdown shows before it scrolls (as many as fit between its control and the screen's edge, up or
/// down, at most these).
pub const POPUP_ROWS: usize = 11;

/// Where a dropdown of `n` options for a control at `at` (target px) goes on a screen `screen` (target px wide and
/// high), `s` target px per virtual px: its box (under the control, or over it when there is more room above and too
/// little below), kept inside the screen, and its row height (target px).
#[must_use]
pub fn popup_rect(at: [f32; 4], n: usize, screen: [f32; 2], s: f32) -> ([f32; 4], f32) {
    let row = POPUP_ROW * s;
    let margin = 8.0 * s;
    #[allow(clippy::cast_precision_loss)]
    let want = n.clamp(1, POPUP_ROWS) as f32 * row;
    let gap = POPUP_GAP * s;
    let below = screen[1] - margin - (at[3] + gap);
    let above = at[1] - gap - margin;
    let up = below < want.min(3.0 * row) && above > below;
    let room = if up { above } else { below }.max(row);
    let h = want.min(room);
    let y0 = if up { at[1] - gap - h } else { at[3] + gap };
    let w = (at[2] - at[0]).min(screen[0] - 2.0 * margin);
    let x0 = at[0].clamp(margin, (screen[0] - margin - w).max(margin));
    ([x0, y0, x0 + w, y0 + h], row)
}

/// Where a dropdown hangs from (target px): its control's box, or for a banner's menu (`banner`) a list 260 px wide
/// under the button, its right edge at the button's.
#[must_use]
pub fn popup_anchor(at: [f32; 4], props: &crate::ops::NodeProps, s: f32) -> [f32; 4] {
    if props.banner { [at[2] - 260.0 * s, at[1], at[2], at[3]] } else { at }
}

/// The option of a dropdown at `p` (target px), its box `r`, rows `row` high, scrolled `scroll` target px; none
/// outside it.
#[must_use]
pub fn popup_row_at(r: [f32; 4], row: f32, scroll: f32, n: usize, p: [f32; 2]) -> Option<usize> {
    if !(p[0] >= r[0] && p[0] < r[2] && p[1] >= r[1] && p[1] < r[3]) || row <= 0.0 {
        return None;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let i = ((p[1] - r[1] + scroll) / row).floor() as usize;
    (i < n).then_some(i)
}

impl Widgets {
    /// The tab a Tabs shows: the mod's `selected`, else the player's, else the first.
    #[must_use]
    pub fn tab_of(&self, k: Key, p: &NodeProps) -> u32 {
        p.selected_index.or_else(|| self.tab.get(&k).copied()).unwrap_or(0)
    }

    /// A List's selection: the player's while the mod's `selected` is what it was when the player moved it, else the
    /// mod's.
    #[must_use]
    pub fn selected_of(&self, k: Key, p: &NodeProps) -> Option<u32> {
        match self.list.get(&k) {
            Some((mine, against)) if *against == p.selected_index => Some(*mine),
            _ => p.selected_index,
        }
    }

    /// Everything of a mod's let go.
    pub fn forget_mod(&mut self, serial: u32) {
        let keep = |k: &Key| k.0 != serial;
        self.scroll.retain(|k, _| keep(k));
        self.at_end.retain(|k, _| keep(k));
        self.tab.retain(|k, _| keep(k));
        self.tab_off.retain(|k, _| keep(k));
        self.list.retain(|k, _| keep(k));
        self.range.retain(|k, _| keep(k));
        self.places.retain(|k, _| keep(k));
        self.closed.retain(|k, _| keep(k));
        self.sizes.retain(|k, _| keep(k));
        self.pending.retain(|k, _| keep(k));
        self.easing.retain(|k, _| keep(k));
        if self.popup.is_some_and(|p| p.key.0 == serial) {
            self.popup = None;
        }
        if self.listening.is_some_and(|k| k.0 == serial) {
            self.listening = None;
        }
        self.drag = None;
    }
}

/// A Slider's value moved by `dir` steps (an arrow), or set from a share of its track (the pointer), kept between
/// its min and max and on its step.
#[must_use]
pub fn slider_value(p: &NodeProps, from: f64, dir: i32, share: Option<f64>) -> f64 {
    let (lo, hi) = (p.min, p.max.max(p.min));
    let step = if p.step > 0.0 { p.step } else { (hi - lo) / 100.0 };
    let v = match share {
        Some(s) => lo + s.clamp(0.0, 1.0) * (hi - lo),
        None => from + f64::from(dir) * step,
    };
    let v = if step > 0.0 { lo + ((v - lo) / step).round() * step } else { v };
    v.clamp(lo, hi)
}

/// A Choice's index moved by `dir`, round at its ends.
#[must_use]
pub fn choice_value(p: &NodeProps, dir: i32) -> f64 {
    let n = i64::try_from(p.options.len()).unwrap_or(0);
    if n == 0 {
        return 0.0;
    }
    #[allow(clippy::cast_possible_truncation)]
    let at = p.value as i64;
    #[allow(clippy::cast_precision_loss)]
    let v = (at + i64::from(dir)).rem_euclid(n) as f64;
    v
}

/// The first and last items of a List that show in a view of `view` px scrolled by `offset`, with `spare` more each
/// way: what the mod is asked to render. The view's, whatever the count: the mod renders those of them it has (a list
/// that grows shows its new rows at once, not a frame after a range moved on by its count).
#[must_use]
pub fn list_range(p: &NodeProps, offset: f32, view: f32, spare: u32) -> (u32, u32) {
    if p.item_size <= 0.0 {
        return (0, 0);
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let first = (offset.max(0.0) / p.item_size).floor() as u32;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let last = ((offset.max(0.0) + view.max(0.0)) / p.item_size).ceil() as u32;
    (first.saturating_sub(spare), last.saturating_add(spare))
}

/// Whether a kind's state block applies by the focus being on it or inside it.
#[must_use]
pub fn takes_states(kind: Kind) -> bool {
    kind.focusable() || kind == Kind::List
}

/// A key's name by its Windows virtual-key code, as a Keybind's value: `key_names::name`, the one table.
#[must_use]
pub fn key_name(vk: u16) -> Option<String> {
    key_names::name(vk)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_slider_steps_and_stays_inside() {
        let p = NodeProps { min: 0.0, max: 10.0, step: 2.0, ..NodeProps::default() };
        assert_eq!(slider_value(&p, 4.0, 1, None), 6.0);
        assert_eq!(slider_value(&p, 10.0, 1, None), 10.0);
        assert_eq!(slider_value(&p, 0.0, 0, Some(0.49)), 4.0);
    }

    #[test]
    fn a_choice_goes_round_and_a_lists_range_has_spare() {
        let p = NodeProps {
            options: Arc::from([Arc::from("a"), Arc::from("b"), Arc::from("c")]),
            value: 0.0,
            ..NodeProps::default()
        };
        assert_eq!(choice_value(&p, -1), 2.0);
        let l = NodeProps { count: 10_000, item_size: 40.0, ..NodeProps::default() };
        assert_eq!(list_range(&l, 400.0, 480.0, 4), (6, 26));
        // (a short list's range is its view's: grown, its new rows show without waiting for a range event)
        let short = NodeProps { count: 1, item_size: 40.0, ..NodeProps::default() };
        assert_eq!(list_range(&short, 0.0, 200.0, 4), (0, 9));
        let empty = NodeProps { count: 0, ..short };
        assert_eq!(list_range(&empty, 0.0, 200.0, 4), (0, 9));
    }

    #[test]
    fn a_dropdown_opens_under_its_control_or_over_it_near_the_bottom() {
        let screen = [1920.0, 1080.0];
        let (r, row) = popup_rect([100.0, 100.0, 640.0, 160.0], 3, screen, 1.0);
        assert_eq!(row, POPUP_ROW);
        assert!(r[1] >= 160.0 && (r[3] - r[1] - 3.0 * row).abs() < 1e-3, "under it, three rows: {r:?}");
        let (r, _) = popup_rect([100.0, 1000.0, 640.0, 1060.0], 20, screen, 1.0);
        assert!(r[3] <= 1000.0 && r[1] >= 0.0, "over it, near the bottom: {r:?}");
        #[allow(clippy::cast_precision_loss)]
        let most = POPUP_ROWS as f32 * POPUP_ROW;
        assert!((r[3] - r[1] - most).abs() < 1e-3, "a long list scrolls: {r:?}");
        // (kept inside the screen's edge)
        let (r, _) = popup_rect([1700.0, 100.0, 2240.0, 160.0], 3, screen, 1.0);
        assert!(r[2] <= 1920.0);
        assert_eq!(popup_row_at([0.0, 0.0, 100.0, 96.0], 48.0, 0.0, 5, [10.0, 50.0]), Some(1));
        assert_eq!(popup_row_at([0.0, 0.0, 100.0, 96.0], 48.0, 48.0, 5, [10.0, 50.0]), Some(2));
        assert_eq!(popup_row_at([0.0, 0.0, 100.0, 96.0], 48.0, 0.0, 5, [10.0, 120.0]), None);
    }

    #[test]
    fn key_names_are_the_old_uis() {
        assert_eq!(key_name(0x75).as_deref(), Some("F6"));
        assert_eq!(key_name(u16::from(b'A')).as_deref(), Some("A"));
        assert_eq!(key_name(0x61).as_deref(), Some("Num1"));
        assert_eq!(key_name(0x07), None);
    }
}
