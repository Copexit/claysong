//! The game's threads' side of the planner (`host/hos_wide_ui.c`'s `hos_wide_ui_placed`, `hos_wide_ui_size`,
//! `hos_wide_ui_built`): each pane noted as its transform is made, the plan's moves applied to it there, its drawn
//! size widened, and a list widened as its layout is built.
//!
//! A 2D layout pane's final transform is made only when the pane is marked for it; what the plan moves is its
//! translation, and its children follow, since theirs are made from it. The panes' memory is reached through
//! [`PaneMem`]: [`GameMem`] is the game's (over [`crate::wide`]), and the tests give their own.

use crate::layout::{DIRTY_RECT, DIRTY_TRANSFORM};
use crate::wide::{Layout, Pane, guest_is};

use crate::hud::{HudTransform, IDENTITY};
use crate::names::{Class, LayoutKind, Names, Rule};
use crate::ui::{MapMode, PAGE_STRIDE, TYPE_CAPTURE, TYPE_HOST, TYPE_SCISSOR, Ui};

/// A pane's memory, as the planner reads and writes it.
pub trait PaneMem {
    /// The pane's layout (0: none).
    fn layout_of(&self, pane: u64) -> u64;
    /// Its flags word: its type at bits 22-25, its origin at bits 11-17.
    fn flags(&self, pane: u64) -> u32;
    /// Its translation across.
    fn x(&self, pane: u64) -> f32;
    /// Its translation up.
    fn y(&self, pane: u64) -> f32;
    /// Its own width.
    fn w(&self, pane: u64) -> f32;
    /// Its own height.
    fn h(&self, pane: u64) -> f32;
    /// Its transform's across scale.
    fn xx(&self, pane: u64) -> f32;
    /// Its transform's up scale.
    fn yy(&self, pane: u64) -> f32;
    /// Sets its translation across.
    fn set_x(&mut self, pane: u64, v: f32);
    /// Sets its translation up.
    fn set_y(&mut self, pane: u64, v: f32);
    /// Sets its own width.
    fn set_w(&mut self, pane: u64, v: f32);
    /// Multiplies its transform's first `n` floats by `k` (9: the whole 3x3; 3: its across axis).
    fn scale_transform(&mut self, pane: u64, n: u64, k: f32);
    /// Marks it for its rectangle to be made again.
    fn mark_rect(&mut self, pane: u64);
    /// Marks it for its transform to be made again.
    fn mark_transform(&mut self, pane: u64);
    /// Whether it is still one of `layout`'s panes (a layout let go leaves its panes' addresses to others).
    fn alive(&self, pane: u64, layout: u64) -> bool;
    /// Its class by its layout's name and its own, and its layout's name's guest string.
    fn classify(&self, pane: u64, layout: u64) -> (Class, u64);
    /// A layout's panes.
    fn layout_panes(&self, layout: u64) -> Vec<u64>;
}

/// The game's panes, over [`crate::wide`].
#[derive(Debug, Clone, Copy, Default)]
pub struct GameMem;

/// A pane's names as guest strings.
struct GuestNames {
    layout: u64,
    pane: u64,
}

impl Names for GuestNames {
    fn layout_is(&self, name: &str) -> bool {
        guest_is(self.layout, name)
    }
    fn pane_is(&self, name: &str) -> bool {
        guest_is(self.pane, name)
    }
}

impl PaneMem for GameMem {
    fn layout_of(&self, pane: u64) -> u64 {
        Pane(pane).layout().map_or(0, |l| l.0)
    }
    fn flags(&self, pane: u64) -> u32 {
        Pane(pane).flags().unwrap_or(0)
    }
    fn x(&self, pane: u64) -> f32 {
        Pane(pane).x().unwrap_or(0.0)
    }
    fn y(&self, pane: u64) -> f32 {
        Pane(pane).y().unwrap_or(0.0)
    }
    fn w(&self, pane: u64) -> f32 {
        Pane(pane).w().unwrap_or(0.0)
    }
    fn h(&self, pane: u64) -> f32 {
        Pane(pane).h().unwrap_or(0.0)
    }
    fn xx(&self, pane: u64) -> f32 {
        Pane(pane).xx().unwrap_or(0.0)
    }
    fn yy(&self, pane: u64) -> f32 {
        Pane(pane).yy().unwrap_or(0.0)
    }
    fn set_x(&mut self, pane: u64, v: f32) {
        Pane(pane).set_x(v);
    }
    fn set_y(&mut self, pane: u64, v: f32) {
        Pane(pane).set_y(v);
    }
    fn set_w(&mut self, pane: u64, v: f32) {
        Pane(pane).set_w(v);
    }
    fn scale_transform(&mut self, pane: u64, n: u64, k: f32) {
        Pane(pane).scale_transform(n, k);
    }
    fn mark_rect(&mut self, pane: u64) {
        Pane(pane).mark(DIRTY_RECT);
    }
    fn mark_transform(&mut self, pane: u64) {
        Pane(pane).mark(DIRTY_TRANSFORM);
    }
    fn alive(&self, pane: u64, layout: u64) -> bool {
        layout != 0 && Layout(layout).holds(Pane(pane))
    }
    fn classify(&self, pane: u64, layout: u64) -> (Class, u64) {
        if layout == 0 {
            return (Class::default(), 0);
        }
        let l = Layout(layout);
        let names = GuestNames { layout: l.name_ptr().unwrap_or(0), pane: l.pane_name_ptr(Pane(pane)).unwrap_or(0) };
        (Class::of(&names), names.layout)
    }
    fn layout_panes(&self, layout: u64) -> Vec<u64> {
        let l = Layout(layout);
        (0..l.count()).filter_map(|i| l.pane(i).map(|p| p.0)).collect()
    }
}

/// What the HUD screen being updated on this thread says of the map ([`crate::screen`]): which map draws, and the
/// minimap's custom transform.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Scope {
    /// The map that draws (Unscoped outside the map screen's update).
    pub map: MapMode,
    /// The minimap's transform (identity when not placed).
    pub minimap: HudTransform,
}

impl Ui {
    /// A list's width put back as the game made it (only on its layout's thread).
    fn restore_width(&mut self, mem: &mut impl PaneMem, i: usize, pane: u64) {
        let n = &mut self.nodes[i];
        if n.size_set == 0.0 {
            return;
        }
        if n.layout == mem.layout_of(pane) && mem.w(pane) == n.size_set {
            mem.set_w(pane, n.size_game);
            mem.mark_rect(pane);
        }
        n.size_set = 0.0;
    }

    /// A pane's transform just stored (`hos_wide_ui_placed`, the site `ui.panePlaced`): `parent` is the one it was
    /// made from (0: none). A layout's root pane is noted, and so is every pane of the HUD's trees, the loading
    /// fade's and the held layouts': its parent, and its place on the canvas as the game made it, without the moves.
    /// A menu's other panes are not (the plan never looks at them). If the plan moves the pane, its translation is
    /// moved here; a menu's root is made smaller on a narrower screen.
    #[allow(clippy::too_many_lines, reason = "one placing, step by step")]
    pub fn placed(&mut self, mem: &mut impl PaneMem, pane: u64, parent: u64, scope: Scope) {
        if let Some(i) = self.find(pane) {
            let n = &self.nodes[i];
            if !self.shape.menus || !n.in_menu || n.wide <= 1.0 {
                self.restore_width(mem, i, pane);
            }
        }
        if !self.shape.on {
            return; // (off: the transforms are the game's)
        }
        let pn = self.find(parent).map(|p| self.nodes[p]);
        if parent != 0 && !pn.is_some_and(|p| p.layout != 0 && !p.dead && p.tree) {
            // (a menu's pane, or a HUD part in one: not noted. A pane noted before at its address no longer counts)
            if let Some(old) = self.find(pane).filter(|&o| self.nodes[o].layout != 0) {
                self.restore_width(mem, old, pane);
                self.drop_node(old);
            }
            return;
        }
        let Some(i) = self.take(pane) else { return };
        let (inherited, pushed) = pn.map_or((0.0, 0.0), |p| (p.moved, p.pushed));
        let (inherited_y, pushed_y) = pn.map_or((0.0, 0.0), |p| (p.movedy, p.pushedy));
        let flags = mem.flags(pane);
        let custom = self.shape.custom;
        let placed = match pn {
            Some(p) if custom && p.placed.scale > 0.0 => p.placed,
            _ => IDENTITY,
        };
        let stored_x = mem.x(pane);
        let stored_y = mem.y(pane);
        let inverse = if placed.scale == 1.0 { 1.0 } else { 1.0 / placed.scale };
        let x = (stored_x - placed.x) * inverse - inherited;
        let y = (stored_y - placed.y) * inverse - inherited_y;
        let w = mem.w(pane) * mem.xx(pane).abs() * inverse;
        let h = mem.h(pane) * mem.yy(pane).abs() * inverse;
        // (the origin: across 0 left, 1 centre, 2 right; up 0 top, 1 centre, 2 bottom)
        let origin = (flags >> 11) & 0x7f;
        let (ax, ay) = (origin % 3, origin / 3 % 3);
        let layout = mem.layout_of(pane);
        let layout_changed = self.nodes[i].layout != layout;
        if layout_changed || self.nodes[i].reclassify {
            let (class, lname) = mem.classify(pane, layout);
            let n = &mut self.nodes[i];
            n.class = class;
            n.lname = lname;
            n.reclassify = false;
        }
        let menus = self.shape.menus;
        let whole = self.whole_layout(&self.nodes[i]);
        let shape = self.shape;
        let group_plan = self.group_plan;
        let n = &mut self.nodes[i];
        let mode = if n.class.map_layout && scope.map != MapMode::Unscoped {
            scope.map
        } else if let Some(p) = pn {
            p.map_mode
        } else if n.class.map_layout && !layout_changed {
            n.map_mode
        } else {
            MapMode::Unscoped
        };
        if mode != n.map_mode {
            // (the same pane can be drawn by the other map before the next present)
            self.restore_width(mem, i, pane);
            let n = &mut self.nodes[i];
            n.map_mode = mode;
            n.plan = 0.0;
            n.space = 0.0;
            n.plany = 0.0;
            n.wide = 1.0;
            n.tall = 1.0;
            n.in_menu = false;
            n.in_hud = false;
            n.as_menu = false;
        }
        let n = &mut self.nodes[i];
        // (a held layout's panes too, for its groups moved by name; Extended: a menu's root too, and so every pane
        // made from it)
        n.tree = (matches!(n.class.lkind, LayoutKind::Plain | LayoutKind::Page | LayoutKind::Canvas)
            && (parent != 0 || n.class.hud || n.class.fade || (custom && n.class.action_layout) || (menus && !whole)))
            || n.class.lkind == LayoutKind::Held;
        n.parent = parent;
        n.layout = layout;
        n.kind = (flags >> 22) & 0xf;
        n.ox = x;
        n.from = pn.map_or(f32::NAN, |p| p.ox);
        n.x0 = x - match ax {
            1 => w * 0.5,
            2 => w,
            _ => 0.0,
        };
        n.x1 = n.x0 + w;
        n.oy = y;
        n.y1 = y + match ay {
            1 => h * 0.5,
            2 => h,
            _ => 0.0,
        };
        n.y0 = n.y1 - h;
        // (made from a parent moved out: already moved with it)
        let side = if pushed != 0.0 {
            0.0
        } else if n.live_map_anchor() {
            shape.ex
        } else {
            n.plan
        };
        let mut own = side + n.space;
        if n.class.rule == Rule::Strip && parent != 0 {
            // (a strip: the page it shows, or between, at the wider spacing)
            own += (x + inherited - mem.x(parent)) * (2.0 * shape.mex / PAGE_STRIDE);
        }
        n.moved = inherited + own;
        n.pushed = pushed + side;
        if own != 0.0 {
            mem.set_x(pane, stored_x + own * placed.scale);
        }
        if n.in_menu && n.wide > 1.0 && (n.kind == TYPE_HOST || n.kind == TYPE_SCISSOR) {
            // (a menu's list or scissor: its own width, which what is in it is cut off at)
            let now = mem.w(pane);
            if now != n.size_set {
                n.size_game = now;
            }
            n.size_set = n.size_game * n.wide;
            if now != n.size_set {
                mem.set_w(pane, n.size_set);
                mem.mark_rect(pane);
            }
        }
        let up = if pushed_y != 0.0 { 0.0 } else { n.plany };
        n.movedy = inherited_y + up;
        n.pushedy = pushed_y + up;
        if up != 0.0 {
            mem.set_y(pane, stored_y + up * placed.scale);
        }
        n.placed = placed;
        if custom && (n.class.custom_group.is_some() || n.class.minimap_group) {
            let adjust = n.class.custom_group.map_or(scope.minimap, |g| group_plan[g.index()]);
            if adjust.scale > 0.0 && !adjust.is_identity() {
                mem.scale_transform(pane, 9, adjust.scale);
                mem.set_x(pane, mem.x(pane) * adjust.scale + adjust.x);
                mem.set_y(pane, mem.y(pane) * adjust.scale + adjust.y);
                n.placed = adjust.after(placed);
            }
        }
        let map_page =
            n.class.map_layout && (n.map_mode == MapMode::Page || (n.map_mode == MapMode::Unscoped && n.as_menu));
        // (the dungeon's map on the map page: fitted again it was drawn r / (16:9) smaller than the markers the game
        // places over it, off their rooms on 16:10 and narrower, Claysong #2069)
        let fitted_inside = map_page && n.class.fitted_inside;
        if parent == 0
            && (!n.class.hud || map_page)
            && !fitted_inside
            && !whole
            && n.class.lkind != LayoutKind::Held
            && shape.fit != 1.0
        {
            // (a menu's root on a narrower screen: smaller to fit its width, about the canvas's middle; what is in it
            // is made from it)
            mem.scale_transform(pane, 9, shape.fit);
            mem.set_x(pane, mem.x(pane) * shape.fit);
            mem.set_y(pane, mem.y(pane) * shape.fit);
        }
        if n.wide != 1.0 && n.wide > 0.0 && n.kind == TYPE_CAPTURE {
            // (a capture is not drawn by the size's function: its across axis, wider or narrower)
            mem.scale_transform(pane, 3, n.wide);
        }
    }

    /// A pane's size as drawn (`hos_wide_ui_size`, the site `ui.paneSize`): the factors its width and height are
    /// drawn at (`None`: as the game draws it).
    #[must_use]
    pub fn size(&self, pane: u64) -> (Option<f32>, Option<f32>) {
        if !self.shape.on {
            return (None, None);
        }
        let Some(n) = self.find(pane).map(|i| &self.nodes[i]) else { return (None, None) };
        if n.dead || n.kind == TYPE_CAPTURE {
            return (None, None); // (a capture: widened as it is placed)
        }
        // (a list: widened as it is placed)
        let own_width = n.in_menu && n.wide > 1.0 && (n.kind == TYPE_HOST || n.kind == TYPE_SCISSOR);
        let wide = (n.wide != 1.0 && n.wide > 0.0 && !own_width).then_some(n.wide);
        let tall = (n.tall != 1.0 && n.tall > 0.0).then_some(n.tall);
        (wide, tall)
    }

    /// A layout's panes just built (`hos_wide_ui_built`, the site `ui.layoutBuilt`): a list kept at the screen's
    /// width is widened now. It lays out its items by its width as it opens, before it is first placed: widened only
    /// then, its items stayed where the 16:9 width put them, one item off the selection, until the selection moved.
    pub fn built(&mut self, mem: &mut impl PaneMem, layout: u64) {
        if !self.shape.menus {
            return;
        }
        for pane in mem.layout_panes(layout) {
            if !self.widen_kept_list(mem, layout, pane) {
                return;
            }
        }
    }

    /// A list's engine about to be set up (`hos_wide_ui_list_setup`, the site `ui.listSetup`; its layout and its own
    /// pane): a list kept at the screen's width is widened now, before the layout is built. The engine counts its item
    /// slots here from its pane's width, once: counted at 16:9, the item quick select's carousel kept 10 slots, and the
    /// items past them on a wider screen got none and were not drawn (the right side cut off as the selection moved
    /// right).
    pub fn list_setup(&mut self, mem: &mut impl PaneMem, layout: u64, pane: u64) {
        if self.shape.menus {
            self.widen_kept_list(mem, layout, pane);
        }
    }

    /// Pane `pane` of `layout`, a list kept at the screen's width, widened now (once: what an earlier call widened is
    /// put back first). `false` when no node is left for it.
    fn widen_kept_list(&mut self, mem: &mut impl PaneMem, layout: u64, pane: u64) -> bool {
        if (mem.flags(pane) >> 22) & 0xf != TYPE_HOST {
            return true;
        }
        let (class, lname) = mem.classify(pane, layout);
        if class.rule != Rule::KeepWide {
            return true;
        }
        let Some(i) = self.take(pane) else { return false };
        self.restore_width(mem, i, pane);
        let wide = self.shape.mwx;
        let n = &mut self.nodes[i];
        n.class = class;
        n.lname = lname;
        n.reclassify = false;
        n.layout = layout;
        n.kind = TYPE_HOST;
        n.wide = wide;
        n.size_game = mem.w(pane);
        n.size_set = n.size_game * wide;
        mem.set_w(pane, n.size_set);
        true
    }
}

impl Ui {
    /// The mod stops: every pane still noted is put back as the game makes it (a list's width as it was, its
    /// transform made again by the game at its next calculate pass), and nothing is noted any more. From the main
    /// thread, between the game's frames.
    pub fn release(&mut self, mem: &mut impl PaneMem) {
        for i in 0..self.nodes.len() {
            let n = self.nodes[i];
            if n.key == 0 || n.dead || !mem.alive(n.key, n.layout) {
                continue;
            }
            self.restore_width(mem, i, n.key);
            mem.mark_transform(n.key);
        }
        *self = Ui::new();
    }
}

#[cfg(test)]
pub(crate) mod fake {
    //! Panes in a map, for the tests.

    use std::collections::HashMap;

    use super::PaneMem;
    use crate::names::{Class, TextNames};

    /// One fake pane.
    #[derive(Debug, Clone, Default)]
    pub struct FakePane {
        pub layout: u64,
        pub flags: u32,
        pub x: f32,
        pub y: f32,
        pub w: f32,
        pub h: f32,
        pub xx: f32,
        pub yy: f32,
        pub dirty: bool,
        pub layout_name: &'static str,
        pub name: &'static str,
    }

    /// Fake panes by address.
    #[derive(Debug, Default)]
    pub struct FakeMem {
        pub panes: HashMap<u64, FakePane>,
    }

    impl FakeMem {
        /// A drawn pane (type 1) of `layout` named `name`, its origin at its centre, at `x`, `y`, `w` x `h`.
        pub fn add(&mut self, pane: u64, layout: u64, names: (&'static str, &'static str), at: [f32; 4]) {
            let origin = 1 + 3; // (across centre, up centre)
            self.panes.insert(
                pane,
                FakePane {
                    layout,
                    flags: (1 << 22) | (origin << 11),
                    x: at[0],
                    y: at[1],
                    w: at[2],
                    h: at[3],
                    xx: 1.0,
                    yy: 1.0,
                    dirty: false,
                    layout_name: names.0,
                    name: names.1,
                },
            );
        }

        pub fn get(&self, pane: u64) -> &FakePane {
            &self.panes[&pane]
        }

        fn at(&mut self, pane: u64) -> &mut FakePane {
            self.panes.entry(pane).or_default()
        }
    }

    impl PaneMem for FakeMem {
        fn layout_of(&self, pane: u64) -> u64 {
            self.panes.get(&pane).map_or(0, |p| p.layout)
        }
        fn flags(&self, pane: u64) -> u32 {
            self.panes.get(&pane).map_or(0, |p| p.flags)
        }
        fn x(&self, pane: u64) -> f32 {
            self.panes.get(&pane).map_or(0.0, |p| p.x)
        }
        fn y(&self, pane: u64) -> f32 {
            self.panes.get(&pane).map_or(0.0, |p| p.y)
        }
        fn w(&self, pane: u64) -> f32 {
            self.panes.get(&pane).map_or(0.0, |p| p.w)
        }
        fn h(&self, pane: u64) -> f32 {
            self.panes.get(&pane).map_or(0.0, |p| p.h)
        }
        fn xx(&self, pane: u64) -> f32 {
            self.panes.get(&pane).map_or(0.0, |p| p.xx)
        }
        fn yy(&self, pane: u64) -> f32 {
            self.panes.get(&pane).map_or(0.0, |p| p.yy)
        }
        fn set_x(&mut self, pane: u64, v: f32) {
            self.at(pane).x = v;
        }
        fn set_y(&mut self, pane: u64, v: f32) {
            self.at(pane).y = v;
        }
        fn set_w(&mut self, pane: u64, v: f32) {
            self.at(pane).w = v;
        }
        fn scale_transform(&mut self, pane: u64, n: u64, k: f32) {
            let p = self.at(pane);
            p.xx *= k;
            if n >= 9 {
                p.yy *= k;
            }
        }
        fn mark_rect(&mut self, pane: u64) {
            self.at(pane).dirty = true;
        }
        fn mark_transform(&mut self, pane: u64) {
            self.at(pane).dirty = true;
        }
        fn alive(&self, pane: u64, layout: u64) -> bool {
            layout != 0 && self.layout_of(pane) == layout
        }
        fn classify(&self, pane: u64, _layout: u64) -> (Class, u64) {
            let p = self.panes.get(&pane).cloned().unwrap_or_default();
            let names = TextNames { layout: Some(p.layout_name), pane: Some(p.name) };
            (Class::of(&names), p.layout)
        }
        fn layout_panes(&self, layout: u64) -> Vec<u64> {
            let mut v: Vec<u64> = self.panes.iter().filter(|(_, p)| p.layout == layout).map(|(k, _)| *k).collect();
            v.sort_unstable();
            v
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeMem;
    use super::*;
    use crate::hud::DEFAULT_PLACEMENT;
    use crate::ui::TickIn;

    const HUD: u64 = 0x1000;
    const ROOT: u64 = 0x1_0000;
    const HEARTS: u64 = 0x1_00b0;
    const MAP: u64 = 0x1_0160;
    const MIDDLE: u64 = 0x1_0210;

    fn tick(ui: &mut Ui, mem: &FakeMem, ratio: f32, hud_layout: i64) {
        let inp = TickIn {
            ratio,
            hud_layout,
            menus_extended: false,
            keep_mask: 0x1f,
            keep_forced: false,
            placements: [DEFAULT_PLACEMENT; 3],
        };
        ui.tick(&inp, mem);
    }

    /// The HUD's layout: its root across the canvas, the hearts at the top left, the minimap at the bottom right, a
    /// pane in the middle.
    fn hud() -> FakeMem {
        let mut m = FakeMem::default();
        m.add(ROOT, HUD, ("PlayerStatus_00", "RootPane"), [0.0, 0.0, 3840.0, 2160.0]);
        m.add(HEARTS, HUD, ("PlayerStatus_00", "Pa_HeartGauge_00"), [-1700.0, 950.0, 300.0, 100.0]);
        m.add(MAP, HUD, ("PlayerStatus_00", "N_Map_00"), [1600.0, -800.0, 400.0, 400.0]);
        m.add(MIDDLE, HUD, ("PlayerStatus_00", "N_Middle_00"), [0.0, 0.0, 200.0, 100.0]);
        m
    }

    /// One frame of the game placing the HUD's panes, root first.
    fn place(ui: &mut Ui, mem: &mut FakeMem, own: &[(u64, f32, f32)]) {
        for &(p, x, y) in own {
            mem.set_x(p, x);
            mem.set_y(p, y);
        }
        ui.placed(mem, ROOT, 0, Scope::default());
        for p in [HEARTS, MAP, MIDDLE] {
            ui.placed(mem, p, ROOT, Scope::default());
        }
    }

    #[test]
    fn at_16_9_nothing_is_noted_or_moved() {
        let mut ui = Ui::new();
        let mut mem = hud();
        tick(&mut ui, &mem, 0.0, 0);
        place(&mut ui, &mut mem, &[]);
        assert!(!ui.shape().on);
        assert!(ui.node(ROOT).is_none());
        assert_eq!(mem.get(HEARTS).x, -1700.0);
    }

    #[test]
    fn on_an_ultrawide_screen_the_corners_move_out_and_the_middle_stays() {
        let mut ui = Ui::new();
        let mut mem = hud();
        tick(&mut ui, &mem, 21.0 / 9.0, 0);
        assert!(ui.shape().on && ui.shape().ex > 0.0);
        let ex = ui.shape().ex;
        place(&mut ui, &mut mem, &[]);
        assert!(ui.node(HEARTS).is_some_and(|n| n.class.rule == Rule::Left));
        // (the next present plans from what was placed; the frame after applies it)
        tick(&mut ui, &mem, 21.0 / 9.0, 0);
        place(&mut ui, &mut mem, &[(HEARTS, -1700.0, 950.0), (MAP, 1600.0, -800.0), (MIDDLE, 0.0, 0.0)]);
        assert_eq!(mem.get(HEARTS).x, -1700.0 - ex, "the hearts out to the left by name");
        assert_eq!(mem.get(MAP).x, 1600.0 + ex, "the minimap out to the right edge");
        assert_eq!(mem.get(MIDDLE).x, 0.0, "the middle stays");
        assert!(ui.force > 0, "the change has every pane remake its transform");
    }

    #[test]
    fn middle_16_9_moves_nothing() {
        let mut ui = Ui::new();
        let mut mem = hud();
        tick(&mut ui, &mem, 21.0 / 9.0, 1);
        // (the plan runs all the same, the loading fade still spans the wider picture)
        let shape = ui.shape();
        assert!(shape.on && shape.fill_x > 1.0, "wider, Middle 16:9: the loading fade spans the picture");
        assert_eq!((shape.ex, shape.ey), (0.0, 0.0), "wider, Middle 16:9: the HUD in the middle");
        place(&mut ui, &mut mem, &[]);
        tick(&mut ui, &mem, 21.0 / 9.0, 1);
        place(&mut ui, &mut mem, &[(HEARTS, -1700.0, 950.0), (MAP, 1600.0, -800.0), (MIDDLE, 0.0, 0.0)]);
        assert_eq!(mem.get(HEARTS).x, -1700.0);
        assert_eq!(mem.get(MAP).x, 1600.0);
    }

    #[test]
    fn a_narrower_screen_moves_in_and_up_and_down() {
        let mut ui = Ui::new();
        let mut mem = hud();
        tick(&mut ui, &mem, 4.0 / 3.0, 0);
        let (ex, ey) = (ui.shape().ex, ui.shape().ey);
        assert!(ey > 0.0);
        place(&mut ui, &mut mem, &[]);
        tick(&mut ui, &mem, 4.0 / 3.0, 0);
        place(&mut ui, &mut mem, &[(HEARTS, -1700.0, 950.0), (MAP, 1600.0, -800.0), (MIDDLE, 0.0, 0.0)]);
        assert_eq!(mem.get(MAP).x, 1600.0 + ex);
        assert_eq!(mem.get(MAP).y, -800.0 - ey, "the minimap down to the screen's bottom");
        assert_eq!(mem.get(HEARTS).y, 950.0 + ey, "the hearts up to its top");
    }

    #[test]
    fn a_pane_of_a_menu_is_not_noted_and_a_layout_let_go_frees_its_panes() {
        let mut ui = Ui::new();
        let mut mem = hud();
        tick(&mut ui, &mem, 21.0 / 9.0, 0);
        place(&mut ui, &mut mem, &[]);
        assert!(ui.node(MAP).is_some());
        // (the layout let its panes go: they are no longer its)
        mem.panes.get_mut(&MAP).unwrap().layout = 0;
        tick(&mut ui, &mem, 21.0 / 9.0, 0);
        assert!(ui.node(MAP).is_some_and(|n| n.dead));
        // (a new pane takes the dead one's slot)
        mem.add(0x9_0000, 0x2000, ("PlayerStatus_00", "N_New_00"), [0.0; 4]);
        ui.placed(&mut mem, 0x9_0000, 0, Scope::default());
        assert!(ui.node(MAP).is_none(), "its slot went to the new pane");
        assert!(ui.node(0x9_0000).is_some());
        // (a menu's pane: its parent is not noted)
        ui.placed(&mut mem, 0x7_0000, 0x6_0000, Scope::default());
        assert!(ui.node(0x7_0000).is_none());
    }

    #[test]
    fn a_menus_root_is_drawn_smaller_on_a_narrower_screen() {
        let mut ui = Ui::new();
        let mut mem = FakeMem::default();
        mem.add(0x5_0000, 0x3000, ("PauseMenu_00", "RootPane"), [100.0, 0.0, 3840.0, 2160.0]);
        tick(&mut ui, &mem, 4.0 / 3.0, 0);
        let fit = ui.shape().fit;
        assert!(fit < 1.0);
        ui.placed(&mut mem, 0x5_0000, 0, Scope::default());
        assert_eq!(mem.get(0x5_0000).xx, fit);
        assert_eq!(mem.get(0x5_0000).x, 100.0 * fit);
    }

    #[test]
    fn the_map_pages_dungeon_map_is_not_fitted_a_second_time() {
        // (a root of its own, drawn in the page's root, whose fit it takes there: Claysong #2069)
        for ratio in [16.0 / 10.0, 4.0 / 3.0] {
            let mut ui = Ui::new();
            let mut mem = FakeMem::default();
            mem.add(ROOT, HUD, ("MapMenu_00", "RootPane"), [0.0, 0.0, 3840.0, 2160.0]);
            mem.add(MAP, HUD, ("MapMenu_00", "N_DungeonMap_00"), [100.0, 0.0, 60.0, 80.0]);
            tick(&mut ui, &mem, ratio, 0);
            let fit = ui.shape().fit;
            assert!(fit < 1.0);
            let page = Scope { map: MapMode::Page, ..Scope::default() };
            ui.placed(&mut mem, ROOT, 0, page);
            ui.placed(&mut mem, MAP, 0, page);
            assert_eq!(mem.get(ROOT).xx, fit, "the map page fitted with the menus");
            assert_eq!(mem.get(MAP).xx, 1.0, "its dungeon's map by the page's root alone");
            assert_eq!(mem.get(MAP).x, 100.0);
        }
    }

    #[test]
    fn the_size_is_drawn_wider_only_for_a_widened_pane() {
        let mut ui = Ui::new();
        let mut mem = FakeMem::default();
        mem.add(ROOT, HUD, ("Location_00", "RootPane"), [0.0, 0.0, 3840.0, 2160.0]);
        mem.add(HEARTS, HUD, ("Location_00", "P_DecoFrameLT_00"), [0.0, 0.0, 3840.0, 100.0]);
        tick(&mut ui, &mem, 21.0 / 9.0, 0);
        ui.placed(&mut mem, ROOT, 0, Scope::default());
        ui.placed(&mut mem, HEARTS, ROOT, Scope::default());
        tick(&mut ui, &mem, 21.0 / 9.0, 0);
        assert_eq!(ui.size(HEARTS), (None, None), "a wider screen: the title frame's strips reach its sides instead");
        assert!(ui.shape().title_ex > 0.0);
        assert_eq!(ui.size(0xdead), (None, None));
        // (a narrower screen: the frame drawn the screen's width, and its strips' line shorter by the HUD's move)
        tick(&mut ui, &mem, 4.0 / 3.0, 0);
        ui.placed(&mut mem, ROOT, 0, Scope::default());
        ui.placed(&mut mem, HEARTS, ROOT, Scope::default());
        tick(&mut ui, &mem, 4.0 / 3.0, 0);
        let (wx, ex) = (ui.shape().wx, ui.shape().ex);
        assert!(wx < 1.0 && ex < 0.0);
        assert_eq!(ui.size(HEARTS), (Some(wx), None), "a frame corner drawn the screen's width");
        assert_eq!(ui.shape().title_ex, ex);
    }

    #[test]
    fn the_title_frame_reaches_the_pictures_side_unless_middle() {
        let mut ui = Ui::new();
        let mem = FakeMem::default();
        tick(&mut ui, &mem, 32.0 / 9.0, 0);
        assert_eq!(ui.shape().title_ex, 1920.0, "the whole extra half width, past the HUD's reach");
        tick(&mut ui, &mem, 16.0 / 9.0, 0);
        assert_eq!(ui.shape().title_ex, 0.0, "16:9: the game's frame");
        tick(&mut ui, &mem, 21.0 / 9.0, crate::settings::HUD_LAYOUT_MIDDLE);
        assert_eq!(ui.shape().title_ex, 0.0, "Middle 16:9: the game's frame");
    }

    #[test]
    fn a_release_puts_the_lists_back_and_forgets_everything() {
        let mut ui = Ui::new();
        let mut mem = FakeMem::default();
        mem.add(ROOT, HUD, ("PaShortCutSlideList_00", "N_SlideList_00"), [0.0, 0.0, 1000.0, 100.0]);
        mem.panes.get_mut(&ROOT).unwrap().flags = TYPE_HOST << 22;
        let inp = TickIn {
            ratio: 21.0 / 9.0,
            hud_layout: 0,
            menus_extended: true,
            keep_mask: 0x1f,
            keep_forced: false,
            placements: [DEFAULT_PLACEMENT; 3],
        };
        ui.tick(&inp, &mem);
        ui.built(&mut mem, HUD);
        let mwx = ui.shape().mwx;
        assert!(mwx > 1.0);
        assert_eq!(mem.get(ROOT).w, 1000.0 * mwx, "the carousel widened as it is built");
        mem.panes.get_mut(&ROOT).unwrap().dirty = false;
        ui.release(&mut mem);
        assert_eq!(mem.get(ROOT).w, 1000.0, "put back");
        assert!(mem.get(ROOT).dirty);
        assert!(ui.node(ROOT).is_none());
        assert!(!ui.shape().on);
    }

    #[test]
    fn a_list_is_widened_before_its_engine_counts_its_slots_and_once() {
        let mut ui = Ui::new();
        let mut mem = FakeMem::default();
        mem.add(ROOT, HUD, ("PaShortCutSlideList_00", "N_SlideList_00"), [0.0, 0.0, 1000.0, 100.0]);
        mem.panes.get_mut(&ROOT).unwrap().flags = TYPE_HOST << 22;
        let inp = TickIn {
            ratio: 21.0 / 9.0,
            hud_layout: 0,
            menus_extended: true,
            keep_mask: 0x1f,
            keep_forced: false,
            placements: [DEFAULT_PLACEMENT; 3],
        };
        ui.tick(&inp, &mem);
        ui.list_setup(&mut mem, HUD, ROOT);
        let mwx = ui.shape().mwx;
        assert!(mwx > 1.0);
        assert_eq!(mem.get(ROOT).w, 1000.0 * mwx, "widened as its engine is set up");
        ui.built(&mut mem, HUD);
        assert_eq!(mem.get(ROOT).w, 1000.0 * mwx, "built after: widened once, not twice");
    }
}
