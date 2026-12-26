//! The HUD laid out for the picture's shape (`host/hos_wide_ui.c`): at its 16:9 size, what sits at a side or corner of
//! its 16:9 canvas moved out (or in) to the screen's, as a layout made for that shape would place it; panes spanning
//! the canvas drawn the screen's width. The pane planner is ozwaldorf's ("Extended" ultrawide menus,
//! <https://upstream.invalid/NotRexed/Upstream/pull/2843>), here for the HUD's layouts on every shape, both ways and up and
//! down. The menus are not moved (on a narrower screen they are drawn smaller to fit), except with the Ultrawide menus
//! row at Extended on a wider screen: their layouts are planned as the HUD's are, by the screen's whole extra width,
//! with the pause menu's pages spaced wider apart and its background drawn in three pieces, and the lists kept at the
//! screen's width widened as they are built.
//!
//! [`Ui`] holds it all: the panes noted as the game's threads place them ([`crate::panes`]), the shape's numbers of
//! the last present ([`Ui::tick`]), and the plan made from them ([`Ui::plan`] here), which those threads apply as
//! they place the panes again. One lock guards it.
//!
//! The plan (each present) walks the HUD's noted panes as a tree, parts' own layouts included, with how far each one's
//! contents reach across (as the ultrawide UI romfs mod's `rules.py` does from the layout files): a pane spanning the
//! canvas is widened; one touching an edge, or the panes on one side of their parent together when they reach an edge
//! or sit far out, move to that side; a container across the centre is looked into; what is off the canvas or wider
//! than it (a scrolling strip) is left alone. Up and down the same, when the HUD is drawn smaller ([`Ui::visit_y`]).

use std::collections::HashMap;

use crate::layout::{CANVAS_HALF, CANVAS_HALF_Y};
use crate::wide::{HUD_FULL, HUD_MAX, UiShape};

use crate::hud::{DEFAULT_PLACEMENT, HudTransform, IDENTITY, hud_transform};
use crate::names::{Class, Group, LayoutKind, Rule};
use crate::panes::PaneMem;
use crate::picture::{KEEP_LOADING_FADE, KEEP_SYSTEM_OVERLAY};

/// The most panes noted at once.
pub const NODES: usize = 1 << 16;

/// A pane's type: a null pane (groups others, draws nothing).
pub const TYPE_NULL: u32 = 0;
/// ... a scissor (clips what is in it).
pub const TYPE_SCISSOR: u32 = 4;
/// ... a capture (not drawn by the size's function: its across axis is scaled instead).
pub const TYPE_CAPTURE: u32 = 5;
/// ... a part (another layout's panes).
pub const TYPE_PART: u32 = 6;
/// ... a host of other layouts (a list).
pub const TYPE_HOST: u32 = 7;

/// A group centred further up or down than this sits at the top or bottom.
const SIDE_Y: f32 = 620.0;
/// A pane within this of an edge is anchored to it.
const EDGE_NEAR: f32 = 150.0;
/// A pane within this of both edges spans the canvas.
const EDGE_TOL: f32 = 40.0;
/// A group centred further out than this sits at a side.
const SIDE: f32 = 1100.0;
/// A pane with less than this share across the centre belongs to one side.
const CROSS: f32 = 0.25;
/// Wider panes count by their origin only: glows, hit boxes, backdrops.
const SIZE_CAP: f32 = 960.0;
/// The pause menu's pages along their strips.
pub(crate) const PAGE_STRIDE: f32 = 4280.0;
/// How deep the plan looks into a tree.
const DEPTH: u32 = 48;
/// How far up a pane's ancestors are followed.
const CLIMB: usize = 64;
/// The layouts showing their map page at most.
const TAB_LAYOUTS: usize = 16;
/// 16:9.
const GAME: f32 = 16.0 / 9.0;
/// No node.
const NONE: usize = usize::MAX;

/// Which map a pane is drawn by: `UIMapMenuScreen` runs both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MapMode {
    /// Not inside the map screen's update.
    #[default]
    Unscoped,
    /// The minimap.
    Minimap,
    /// The pause menu's map page.
    Page,
}

/// A pane noted, by its guest address: what it is, where the game made it, and what the plan does with it.
#[derive(Debug, Clone, Copy, Default)]
pub struct Node {
    /// The pane (0: a slot never used).
    pub key: u64,
    /// Its parent when it was placed (0: none).
    pub parent: u64,
    /// Its layout (0: gone).
    pub layout: u64,
    /// Its layout's name's guest string, to tell layouts apart in the log.
    pub lname: u64,
    /// Its rectangle across without the moves.
    pub x0: f32,
    /// ...
    pub x1: f32,
    /// Its origin across without the moves.
    pub ox: f32,
    /// How far the plan moves it across (its own move).
    pub plan: f32,
    /// How far its page moves along a pause menu strip.
    pub space: f32,
    /// How far its stored transform was moved, its own and its ancestors' together.
    pub moved: f32,
    /// The side moves among `moved`.
    pub pushed: f32,
    /// Its rectangle up and down (y up, as the canvas).
    pub y0: f32,
    /// ...
    pub y1: f32,
    /// Its origin up and down.
    pub oy: f32,
    /// How far the plan moves it up.
    pub plany: f32,
    /// As `moved`, up.
    pub movedy: f32,
    /// As `pushed`, up.
    pub pushedy: f32,
    /// A list's own width as the game made it.
    pub size_game: f32,
    /// ... and the wider one written over it (0: none).
    pub size_set: f32,
    /// Its drawn width times this (0 or 1: as the game draws it).
    pub wide: f32,
    /// Its drawn height times this.
    pub tall: f32,
    /// Its parent's origin when it was placed (NaN: its parent was not noted): its place in it.
    pub from: f32,
    /// The custom transform its children inherit.
    pub placed: HudTransform,
    /// Its type (`TYPE_*`).
    pub kind: u32,
    /// What it is to the plan, by name.
    pub class: Class,
    /// The map that drew it.
    pub map_mode: MapMode,
    /// Classed again at its next placing.
    pub reclassify: bool,
    /// Its root layout is the HUD's, as the plan last saw it.
    pub in_hud: bool,
    /// Its root layout is a menu's and the menus are placed (Extended).
    pub in_menu: bool,
    /// The panes made from it are noted (a HUD tree's, the loading fade's, a held layout's, a placed menu's).
    pub tree: bool,
    /// A HUD root drawn as a menu's (the map page): set by the plan.
    pub as_menu: bool,
    /// Its layout let it go: its slot goes to the next new pane.
    pub dead: bool,
    in_free: bool,
}

impl Node {
    fn fresh(key: u64) -> Self {
        Node { key, ..Node::default() }
    }

    /// Whether it draws (neither a null pane nor a part).
    #[must_use]
    pub fn drawn(&self) -> bool {
        self.kind != TYPE_NULL && self.kind != TYPE_PART
    }

    /// The minimap's panes that move as one across, whatever they show.
    #[must_use]
    pub fn live_map_anchor(&self) -> bool {
        self.map_mode == MapMode::Minimap && (self.class.minimap_group || self.class.rule == Rule::KeepOrigin)
    }
}

/// The shape's numbers as the last present made them.
#[derive(Debug, Clone, Copy)]
pub struct Shape {
    /// The plan runs: something moves.
    pub on: bool,
    /// The custom placement moves a group.
    pub custom: bool,
    /// The canvas units a HUD side pane moves out (below 0: in).
    pub ex: f32,
    /// The same up and down.
    pub ey: f32,
    /// A spanning HUD pane's width factor.
    pub wx: f32,
    /// A menu's root is drawn this much smaller to fit a narrower screen.
    pub fit: f32,
    /// The loading fade's spanning pane drawn this much wider ...
    pub fill_x: f32,
    /// ... and taller.
    pub fill_y: f32,
    /// The canvas units a menu's side pane moves out (Extended).
    pub mex: f32,
    /// A spanning menu pane's width factor.
    pub mwx: f32,
    /// The menus are placed as the HUD is (Extended, on a wider screen).
    pub menus: bool,
    /// The system overlay's layout is planned as a menu's.
    pub overlay: bool,
    /// The loading fade's screen is not kept whole: its spanning pane is drawn over the whole picture.
    pub fade_planned: bool,
    /// ... and on a narrower screen its icon is placed as the HUD's.
    pub fade_icon_planned: bool,
    /// The canvas units the area title card's large frame reaches out on each side, drawn in strips
    /// ([`crate::title`]): the picture's whole extra half width on a wider screen, the HUD's move on a narrower one; 0
    /// with the HUD layout at Middle 16:9 (the game's frame).
    pub title_ex: f32,
}

/// How far the area title card's large frame reaches out on each side for a picture of ratio `r`, `ex` the HUD's side
/// move: the whole extra half width on a wider screen (even where the HUD stays nearer the middle), the HUD's move on a
/// narrower one.
#[must_use]
pub fn title_reach(r: f32, ex: f32) -> f32 {
    if r > GAME * 1.001 { CANVAS_HALF * (r / GAME - 1.0) } else { ex }
}

impl Default for Shape {
    fn default() -> Self {
        Shape {
            on: false,
            custom: false,
            ex: 0.0,
            ey: 0.0,
            wx: 1.0,
            fit: 1.0,
            fill_x: 1.0,
            fill_y: 1.0,
            mex: 0.0,
            mwx: 1.0,
            menus: false,
            overlay: false,
            title_ex: 0.0,
            fade_planned: false,
            fade_icon_planned: false,
        }
    }
}

/// What a present gives the tick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TickIn {
    /// The picture's ratio (0: 16:9).
    pub ratio: f32,
    /// The HUD layout row (0 Screen's edges, 1 Middle 16:9, 2 Custom).
    pub hud_layout: i64,
    /// Ultrawide menus is Extended.
    pub menus_extended: bool,
    /// The screens kept whole, as the present gives them.
    pub keep_mask: u32,
    /// The keep mask is forced by the host's switch: it stands.
    pub keep_forced: bool,
    /// The custom placements, packed: the hearts and magic, the buttons, the minimap.
    pub placements: [i32; 3],
}

/// What the tick hands back.
#[derive(Debug, Clone, PartialEq)]
pub struct TickOut {
    /// The screens kept whole now.
    pub keep_mask: u32,
    /// Every 2D screen not kept whole draws with the UI projection's across row times this (0: the game's).
    pub qx: f32,
    /// ... and its up row times this.
    pub qy: f32,
    /// The log's line when the shape changed.
    pub line: Option<String>,
}

/// The plan's work, one entry a node.
#[derive(Debug, Default)]
struct Scratch {
    first_child: Vec<usize>,
    next_sibling: Vec<usize>,
    parent_of: Vec<usize>,
    space_new: Vec<f32>,
    scissor_move: Vec<f32>,
    scissor_mixed: Vec<bool>,
    ext_lo: Vec<f32>,
    ext_hi: Vec<f32>,
    ext_ylo: Vec<f32>,
    ext_yhi: Vec<f32>,
    plan_new: Vec<f32>,
    plany_new: Vec<f32>,
    wide_new: Vec<f32>,
    tall_new: Vec<f32>,
    rest: Vec<f32>,
    ext_done: Vec<bool>,
    ext_ydone: Vec<bool>,
    rest_done: Vec<bool>,
    as_menu_new: Vec<bool>,
}

impl Scratch {
    fn reset(&mut self, n: usize) {
        fn fill<T: Copy>(v: &mut Vec<T>, n: usize, x: T) {
            v.clear();
            v.resize(n, x);
        }
        fill(&mut self.first_child, n, NONE);
        fill(&mut self.next_sibling, n, NONE);
        fill(&mut self.parent_of, n, NONE);
        for v in [
            &mut self.space_new,
            &mut self.scissor_move,
            &mut self.ext_lo,
            &mut self.ext_hi,
            &mut self.ext_ylo,
            &mut self.ext_yhi,
            &mut self.plan_new,
            &mut self.plany_new,
            &mut self.rest,
        ] {
            fill(v, n, 0.0);
        }
        fill(&mut self.wide_new, n, 1.0);
        fill(&mut self.tall_new, n, 1.0);
        for v in [
            &mut self.scissor_mixed,
            &mut self.ext_done,
            &mut self.ext_ydone,
            &mut self.rest_done,
            &mut self.as_menu_new,
        ] {
            fill(v, n, false);
        }
    }
}

/// The planner's state: the panes noted, the shape, the custom groups' plan.
#[derive(Debug)]
pub struct Ui {
    pub(crate) nodes: Vec<Node>,
    index: HashMap<u64, usize>,
    free: Vec<usize>,
    told_full: bool,
    pub(crate) shape: Shape,
    /// Changes whenever the menus start or stop being placed: a split background of before is not drawn.
    pub(crate) menu_generation: u32,
    /// The panes remake their transforms while this is above 0 (counted down a present).
    pub(crate) force: u32,
    group_placement: [i32; 3],
    viewport: (f32, f32),
    pub(crate) group_plan: [HudTransform; 3],
    /// The minimap's placement, packed.
    pub(crate) minimap_placement: i32,
    last: Option<[u32; 14]>,
    last_map_placement: i32,
    tab_layouts: Vec<u64>,
    s: Scratch,
}

impl Default for Ui {
    fn default() -> Self {
        Self::new()
    }
}

impl Ui {
    /// Nothing noted, the game's shape.
    #[must_use]
    pub fn new() -> Self {
        Ui {
            nodes: Vec::new(),
            index: HashMap::new(),
            free: Vec::new(),
            told_full: false,
            shape: Shape::default(),
            menu_generation: 0,
            force: 0,
            group_placement: [DEFAULT_PLACEMENT; 3],
            viewport: (CANVAS_HALF, CANVAS_HALF_Y),
            group_plan: [IDENTITY; 3],
            minimap_placement: DEFAULT_PLACEMENT,
            last: None,
            last_map_placement: DEFAULT_PLACEMENT,
            tab_layouts: Vec::new(),
            s: Scratch::default(),
        }
    }

    /// The shape's numbers now.
    #[must_use]
    pub fn shape(&self) -> &Shape {
        &self.shape
    }

    /// The node of a pane, by its address: a dead one too.
    #[must_use]
    pub fn node(&self, key: u64) -> Option<&Node> {
        self.find(key).map(|i| &self.nodes[i])
    }

    pub(crate) fn find(&self, key: u64) -> Option<usize> {
        if key == 0 { None } else { self.index.get(&key).copied() }
    }

    /// The pane's node: its own (fresh again if it was let go), else a slot a let-go pane had, else a new one (a menu
    /// opened again puts its panes at new addresses: the old ones' slots are used again). `None` when all
    /// [`NODES`] are taken.
    pub(crate) fn take(&mut self, key: u64) -> Option<usize> {
        if let Some(i) = self.find(key) {
            if self.nodes[i].dead {
                let in_free = self.nodes[i].in_free;
                self.nodes[i] = Node { in_free, ..Node::fresh(key) };
            }
            return Some(i);
        }
        while let Some(i) = self.free.pop() {
            self.nodes[i].in_free = false;
            if !self.nodes[i].dead {
                continue; // (taken back by its own pane since)
            }
            self.index.remove(&self.nodes[i].key);
            self.nodes[i] = Node::fresh(key);
            self.index.insert(key, i);
            return Some(i);
        }
        if self.nodes.len() < NODES {
            self.nodes.push(Node::fresh(key));
            self.index.insert(key, self.nodes.len() - 1);
            return Some(self.nodes.len() - 1);
        }
        if !self.told_full {
            self.told_full = true;
            crate::log::say(format!("wide ui: no slot for pane {key:x} ({NODES} taken)"));
        }
        None
    }

    fn mark_dead(&mut self, i: usize) {
        let n = &mut self.nodes[i];
        n.dead = true;
        if !n.in_free {
            n.in_free = true;
            self.free.push(i);
        }
    }

    /// A pane let go: drawn as the game makes it, its slot free for another.
    pub(crate) fn drop_node(&mut self, i: usize) {
        let n = &mut self.nodes[i];
        n.plan = 0.0;
        n.plany = 0.0;
        n.wide = 1.0;
        n.tall = 1.0;
        n.layout = 0;
        self.mark_dead(i);
    }

    /// Whether a node's layout is drawn over the whole picture (never made smaller).
    pub(crate) fn whole_layout(&self, n: &Node) -> bool {
        n.class.whole || (n.class.overlay && !self.shape.overlay)
    }

    // ---- each present ----

    /// One present (`hos_wide_ui_tick`): the scales and moves for the picture's shape, and the plan.
    pub fn tick(&mut self, inp: &TickIn, mem: &impl PaneMem) -> TickOut {
        let r = inp.ratio;
        let custom = inp.hud_layout == crate::settings::HUD_LAYOUT_CUSTOM;
        let moves = inp.hud_layout != crate::settings::HUD_LAYOUT_MIDDLE;
        let ui = UiShape::of(r, moves, HUD_MAX, HUD_FULL, inp.menus_extended);
        let mut keep_mask = inp.keep_mask;
        // (the system overlay's screen is squeezed with the others where the menus are placed; a mask forced by the
        // switch stands, and the overlay's layout is planned as its bit says)
        if ui.menus && !inp.keep_forced {
            keep_mask &= !KEEP_SYSTEM_OVERLAY;
        }
        let overlay = (ui.menus || (r > 0.0 && r < GAME * 0.999)) && keep_mask & KEEP_SYSTEM_OVERLAY == 0;
        let fade_free = keep_mask & KEEP_LOADING_FADE == 0;
        let title_ex = if moves { title_reach(r, ui.ex) } else { 0.0 };
        if custom {
            self.viewport = (
                if ui.qx > 0.0 { CANVAS_HALF / ui.qx } else { CANVAS_HALF },
                if ui.qy > 0.0 { CANVAS_HALF_Y / ui.qy } else { CANVAS_HALF_Y },
            );
            self.group_placement = [inp.placements[0], inp.placements[1], inp.placements[1]];
        }
        let map_placement = if custom { inp.placements[2] } else { DEFAULT_PLACEMENT };
        self.minimap_placement = map_placement;
        let place_groups = custom
            && (self.group_placement[Group::Health.index()] != DEFAULT_PLACEMENT
                || self.group_placement[Group::Items.index()] != DEFAULT_PLACEMENT);
        let transform = place_groups || map_placement != DEFAULT_PLACEMENT;
        let on = transform
            || ui.ex != 0.0
            || ui.ey != 0.0
            || ui.fit != 1.0
            || ui.fill_x != 1.0
            || ui.fill_y != 1.0
            || ui.menus;
        let flag = |b: bool| if b { 1.0f32 } else { 0.0 };
        let now = [
            ui.ex,
            ui.ey,
            ui.fit,
            flag(on),
            r,
            ui.fill_x,
            ui.fill_y,
            flag(fade_free),
            flag(transform),
            flag(place_groups),
            flag(ui.menus),
            ui.mex,
            flag(overlay),
            title_ex,
        ]
        .map(f32::to_bits);
        let mut line = None;
        if self.last != Some(now) {
            if self.shape.menus != ui.menus {
                self.menu_generation = self.menu_generation.wrapping_add(1);
            }
            self.shape = Shape {
                on,
                custom: transform,
                ex: ui.ex,
                ey: ui.ey,
                wx: ui.wx(),
                fit: ui.fit,
                fill_x: ui.fill_x,
                fill_y: ui.fill_y,
                mex: ui.mex,
                mwx: ui.mwx(),
                menus: ui.menus,
                overlay,
                fade_planned: fade_free,
                fade_icon_planned: fade_free && r > 0.0 && r < GAME * 0.999,
                title_ex,
            };
            self.group_plan = [IDENTITY; 3];
            // (a list's width stays noted until its layout's thread puts it back)
            for n in &mut self.nodes {
                n.plan = 0.0;
                n.space = 0.0;
                n.plany = 0.0;
                n.wide = 1.0;
                n.tall = 1.0;
                n.in_menu = false;
                n.in_hud = false;
                n.as_menu = false;
                n.reclassify = true;
            }
            // (a few frames: the layouts not drawn this frame catch up when they are)
            self.force = 3;
            let hud = if ui.qy > 0.0 { ui.qy * 100.0 } else { 100.0 };
            let menus = if ui.qy > 0.0 { ui.qy * ui.fit * 100.0 } else { 100.0 };
            line = Some(format!(
                "wide ui: picture {r:.4}: the HUD at {hud:.0}% of its 16:9 size, its sides moved {:.0} and its top and \
                 bottom {:.0} canvas units; the menus at {menus:.0}%",
                ui.ex, ui.ey
            ));
            self.last = Some(now);
        } else if self.force > 0 {
            self.force -= 1;
        }
        if map_placement != self.last_map_placement {
            self.last_map_placement = map_placement;
            self.force = 3;
        }
        if on {
            self.plan(place_groups, mem);
        }
        TickOut { keep_mask, qx: ui.qx, qy: ui.qy, line }
    }

    // ---- the plan ----

    fn in_tab(&self, layout: u64) -> bool {
        self.tab_layouts.contains(&layout)
    }

    /// A page's own canvas: its root, the pane whose parent is in another layout.
    fn canvas_root(&self, i: usize) -> bool {
        let n = &self.nodes[i];
        let p = self.s.parent_of[i];
        n.class.lkind == LayoutKind::Canvas && p != NONE && self.nodes[p].layout != n.layout
    }

    /// How far a pane is from its place at rest: a page's canvas root at the canvas's origin (the strip sliding it
    /// in, or a page away), a sliding pane where its parent is, what is in them with them. Each pane counts from its
    /// parent as they were when it was placed: the game's threads place a frame's panes while the plan reads them.
    fn rest_of(&mut self, i: usize, depth: usize) -> f32 {
        if self.s.rest_done[i] || depth > CLIMB {
            return self.s.rest[i];
        }
        let n = self.nodes[i];
        let p = self.s.parent_of[i];
        let at = if self.canvas_root(i) {
            0.0
        } else if p != NONE {
            let up = self.nodes[p].ox - self.rest_of(p, depth + 1);
            if n.class.rule == Rule::Slide {
                up
            } else {
                up + n.ox - if n.from.is_nan() { self.nodes[p].ox } else { n.from }
            }
        } else {
            n.ox
        };
        self.s.rest[i] = n.ox - at;
        self.s.rest_done[i] = true;
        self.s.rest[i]
    }

    /// How far a pane and what is in it reach across: its origin, its own rectangle when it is drawn and not wider
    /// than [`SIZE_CAP`], and its children's (as `rules.py`'s extents).
    fn extents(&mut self, i: usize, depth: u32) {
        if self.s.ext_done[i] {
            return;
        }
        let n = self.nodes[i];
        let r = self.s.rest[i];
        let (mut lo, mut hi) = (n.ox - r, n.ox - r);
        if n.drawn() && n.x1 - n.x0 < SIZE_CAP {
            lo = lo.min(n.x0 - r);
            hi = hi.max(n.x1 - r);
        }
        if depth < DEPTH {
            // (the sibling links walked in place: no list made for each pane, every frame)
            let mut next = self.s.first_child[i];
            while next != NONE {
                let c = next;
                next = self.s.next_sibling[c];
                self.extents(c, depth + 1);
                lo = lo.min(self.s.ext_lo[c]);
                hi = hi.max(self.s.ext_hi[c]);
            }
        }
        self.s.ext_lo[i] = lo;
        self.s.ext_hi[i] = hi;
        self.s.ext_done[i] = true;
    }

    /// The same up and down (without the slides: those are across).
    fn extents_y(&mut self, i: usize, depth: u32) {
        if self.s.ext_ydone[i] {
            return;
        }
        let n = self.nodes[i];
        let (mut lo, mut hi) = (n.oy, n.oy);
        if n.drawn() && n.y1 - n.y0 < SIZE_CAP {
            lo = lo.min(n.y0);
            hi = hi.max(n.y1);
        }
        if depth < DEPTH {
            // (the sibling links walked in place: no list made for each pane, every frame)
            let mut next = self.s.first_child[i];
            while next != NONE {
                let c = next;
                next = self.s.next_sibling[c];
                self.extents_y(c, depth + 1);
                lo = lo.min(self.s.ext_ylo[c]);
                hi = hi.max(self.s.ext_yhi[c]);
            }
        }
        self.s.ext_ylo[i] = lo;
        self.s.ext_yhi[i] = hi;
        self.s.ext_ydone[i] = true;
    }

    /// Moves a pane out to a side (`side` -1 left, 1 right): the HUD's distance, or the menus'.
    fn push(&mut self, i: usize, side: f32) {
        let by = if self.nodes[i].in_menu { self.shape.mex } else { self.shape.ex };
        self.s.plan_new[i] = side * by;
    }

    /// A pane spanning the canvas: drawn the screen's width; what is in it is placed as usual.
    fn widen(&mut self, i: usize, depth: u32) {
        let n = self.nodes[i];
        let mid = (n.x0 + n.x1) * 0.5 - self.s.rest[i];
        if n.drawn() && mid * mid < 1.0 {
            self.s.wide_new[i] = if n.in_menu { self.shape.mwx } else { self.shape.wx };
        }
        self.visit(i, depth + 1);
    }

    /// `rules.py`'s `plan_layout` visit: each child of `p` by how far it and its contents reach.
    #[allow(clippy::too_many_lines, reason = "one walk, as rules.py has it")]
    fn visit(&mut self, p: usize, depth: u32) {
        if depth > DEPTH {
            return;
        }
        let e = CANVAS_HALF;
        let mut group = [[0usize; 64]; 2];
        let mut glen = [0usize; 2];
        let mut glo = [f32::INFINITY; 2];
        let mut ghi = [f32::NEG_INFINITY; 2];
        // (the sibling links walked in place: no list made for each pane, every frame)
        let mut next = self.s.first_child[p];
        while next != NONE {
            let c = next;
            next = self.s.next_sibling[c];
            let n = self.nodes[c];
            if n.live_map_anchor() {
                continue;
            }
            let r = self.s.rest[c];
            let (ox, x0, x1) = (n.ox - r, n.x0 - r, n.x1 - r);
            let rule = n.class.rule;
            if rule == Rule::KeepWide {
                self.s.wide_new[c] = self.shape.mwx; // (only in a menu)
            }
            // (the map page's: kept over the map)
            if (rule == Rule::KeepOrigin && n.in_menu && ox.abs() < 1.0)
                || (rule == Rule::KeepTab
                    && (n.map_mode == MapMode::Page || (n.map_mode == MapMode::Unscoped && self.in_tab(n.layout))))
            {
                continue;
            }
            // (placed by code, by hand, or by name: below)
            if matches!(n.class.lkind, LayoutKind::World | LayoutKind::Whole | LayoutKind::Held | LayoutKind::Page)
                || matches!(
                    rule,
                    Rule::Keep
                        | Rule::KeepWide
                        | Rule::Grow
                        | Rule::Left
                        | Rule::Right
                        | Rule::Strip
                        | Rule::Pages
                        | Rule::Split
                )
            {
                continue;
            }
            if rule == Rule::KeepLook {
                self.visit(c, depth + 1);
                continue;
            }
            // (the title card's frame: across, its strips reach the picture's sides on a wider screen; the plan still
            // places it up and down)
            if matches!(rule, Rule::TitleFrameLeft | Rule::TitleFrameRight) && self.shape.ex > 0.0 {
                continue;
            }
            if matches!(rule, Rule::Widen | Rule::TitleFrameLeft | Rule::TitleFrameRight) {
                self.widen(c, depth);
                continue;
            }
            // (a part at the canvas's origin: its own layout's panes)
            if n.kind == TYPE_PART && ox.abs() < 1.0 {
                self.visit(c, depth + 1);
                continue;
            }
            self.extents(c, 0);
            let (mut lo, mut hi) = (self.s.ext_lo[c], self.s.ext_hi[c]);
            let leaf = self.s.first_child[c] == NONE;
            if n.drawn() {
                if x0 <= -e + EDGE_TOL && x1 >= e - EDGE_TOL {
                    self.widen(c, depth);
                    continue;
                }
                if leaf {
                    lo = lo.min(x0);
                    hi = hi.max(x1);
                }
            }
            // (off the canvas, or a strip)
            if lo >= e || hi <= -e || (hi - lo > 2.5 * e && ox.abs() > 1.0) {
                continue;
            }
            lo = lo.max(-e - EDGE_NEAR);
            hi = hi.min(e + EDGE_NEAR);
            if lo <= -e + EDGE_TOL && hi >= e - EDGE_TOL {
                self.visit(c, depth + 1);
                continue;
            }
            if lo < 0.0 && hi > 0.0 && (-lo).min(hi) > CROSS * (hi - lo) {
                let near_hi = hi >= e - EDGE_NEAR;
                let near_lo = lo <= -e + EDGE_NEAR;
                if near_hi != near_lo && (leaf || hi - lo < e) {
                    self.push(c, if near_hi { 1.0 } else { -1.0 });
                } else {
                    self.visit(c, depth + 1);
                }
                continue;
            }
            // (a centred container)
            if lo == 0.0
                || hi == 0.0
                || (lo < 0.0 && hi > 0.0 && ((lo + hi).abs() * 0.5 < EDGE_NEAR || (!leaf && ox.abs() < 1.0)))
            {
                self.visit(c, depth + 1);
                continue;
            }
            let s = usize::from(lo + hi >= 0.0);
            if glen[s] < 64 {
                group[s][glen[s]] = c;
                glen[s] += 1;
            }
            glo[s] = glo[s].min(lo);
            ghi[s] = ghi[s].max(hi);
        }
        for s in 0..2 {
            if glen[s] == 0 {
                continue;
            }
            let outer = if s == 1 { ghi[s] } else { -glo[s] };
            let out = outer >= e - EDGE_NEAR || (glo[s] + ghi[s]).abs() * 0.5 >= SIDE;
            for &k in &group[s][..glen[s]] {
                if out {
                    self.push(k, if s == 1 { 1.0 } else { -1.0 });
                } else {
                    self.visit(k, depth + 1);
                }
            }
        }
    }

    /// Up and down, for a HUD drawn smaller than its 16:9 size: what sits at the top or bottom of the canvas, or a
    /// group far up or down, moves out to the screen's top or bottom; a container across the middle is looked into.
    fn visit_y(&mut self, p: usize, depth: u32) {
        if depth > DEPTH {
            return;
        }
        let e = CANVAS_HALF_Y;
        // (the sibling links walked in place: no list made for each pane, every frame)
        let mut next = self.s.first_child[p];
        while next != NONE {
            let c = next;
            next = self.s.next_sibling[c];
            let n = self.nodes[c];
            if n.class.lkind != LayoutKind::Plain || n.class.rule == Rule::Keep {
                continue;
            }
            if n.kind == TYPE_PART && n.oy.abs() < 1.0 {
                self.visit_y(c, depth + 1);
                continue;
            }
            self.extents_y(c, 0);
            if self.s.ext_ylo[c] >= e || self.s.ext_yhi[c] <= -e {
                continue; // (off the canvas)
            }
            let lo = self.s.ext_ylo[c].max(-e - EDGE_NEAR);
            let hi = self.s.ext_yhi[c].min(e + EDGE_NEAR);
            if (lo <= -e + EDGE_TOL && hi >= e - EDGE_TOL)
                || (lo < 0.0 && hi > 0.0 && (-lo).min(hi) > CROSS * (hi - lo))
            {
                self.visit_y(c, depth + 1);
                continue;
            }
            let up = lo + hi >= 0.0;
            if (if up { hi } else { -lo }) >= e - EDGE_NEAR || (lo + hi).abs() * 0.5 >= SIDE_Y {
                self.s.plany_new[c] = if up { self.shape.ey } else { -self.shape.ey };
            } else {
                self.visit_y(c, depth + 1);
            }
        }
    }

    /// The custom placement's groups: each one's bounds as the plan places it, and its transform. Whether one
    /// changed by half a unit or more (an animation's sub-pixel moves do not dirty every layout each present).
    fn custom_groups(&mut self, used: &[usize]) -> bool {
        let mut left = [f32::INFINITY; 3];
        let mut right = [f32::NEG_INFINITY; 3];
        let mut bottom = [f32::INFINITY; 3];
        let mut top = [f32::NEG_INFINITY; 3];
        for &i in used {
            let n = self.nodes[i];
            let Some(group) = n.class.custom_group else { continue };
            let g = group.index();
            if n.layout == 0 || self.group_placement[g] == DEFAULT_PLACEMENT {
                continue;
            }
            self.extents(i, 0);
            self.extents_y(i, 0);
            // (the outermost ancestor's move)
            let (mut dx, mut dy) = (0.0, 0.0);
            let mut a = i;
            for _ in 0..CLIMB {
                if a == NONE {
                    break;
                }
                if self.s.plan_new[a] != 0.0 {
                    dx = self.s.plan_new[a];
                }
                if self.s.plany_new[a] != 0.0 {
                    dy = self.s.plany_new[a];
                }
                a = self.s.parent_of[a];
            }
            left[g] = left[g].min(self.s.ext_lo[i] + dx);
            right[g] = right[g].max(self.s.ext_hi[i] + dx);
            bottom[g] = bottom[g].min(self.s.ext_ylo[i] + dy);
            top[g] = top[g].max(self.s.ext_yhi[i] + dy);
        }
        let mut changed = false;
        for g in 0..3 {
            let next = hud_transform(
                self.group_placement[g],
                left[g],
                right[g],
                bottom[g],
                top[g],
                self.viewport.0,
                self.viewport.1,
            );
            let old = &mut self.group_plan[g];
            if next.scale != old.scale || (next.x - old.x).abs() >= 0.5 || (next.y - old.y).abs() >= 0.5 {
                *old = next;
                changed = true;
            }
        }
        changed
    }

    /// The plan (each present while something moves): every noted pane's move, width and height from the trees as
    /// the game's threads last placed them. `custom`: the custom placement moves a group.
    #[allow(clippy::too_many_lines, reason = "the plan's steps in their order")]
    pub(crate) fn plan(&mut self, custom: bool, mem: &impl PaneMem) {
        let count = self.nodes.len();
        self.s.reset(count);
        let used: Vec<usize> = (0..count).filter(|&i| self.nodes[i].key != 0).collect();
        let live = |n: &Node| n.key != 0 && n.layout != 0;
        if self.shape.on {
            for &i in &used {
                if !mem.alive(self.nodes[i].key, self.nodes[i].layout) {
                    // (gone: not part of any tree; its slot free for another pane)
                    self.nodes[i].layout = 0;
                    self.mark_dead(i);
                    continue;
                }
                let p = self.find(self.nodes[i].parent).filter(|&p| self.nodes[p].layout != 0);
                let Some(p) = p.filter(|&p| p != i) else { continue };
                self.s.parent_of[i] = p;
                self.s.next_sibling[i] = self.s.first_child[p];
                self.s.first_child[p] = i;
            }
            for &i in &used {
                if live(&self.nodes[i]) {
                    self.rest_of(i, 0);
                }
            }
            // (the layouts showing their map page: one of their KeepOrigin panes at the canvas's origin)
            self.tab_layouts.clear();
            for &i in &used {
                let n = self.nodes[i];
                if live(&n)
                    && n.map_mode == MapMode::Unscoped
                    && n.class.rule == Rule::KeepOrigin
                    && (n.ox - self.s.rest[i]).abs() < 1.0
                    && !self.in_tab(n.layout)
                    && self.tab_layouts.len() < TAB_LAYOUTS
                {
                    self.tab_layouts.push(n.layout);
                }
            }
            // (a HUD's pane: its root layout is one of the HUD's, not showing the map page)
            for &i in &used {
                if !live(&self.nodes[i]) {
                    continue;
                }
                let mut top = i;
                for _ in 0..CLIMB {
                    if self.s.parent_of[top] == NONE {
                        break;
                    }
                    top = self.s.parent_of[top];
                }
                let root = self.nodes[top];
                let as_menu = root.class.map_layout
                    && (root.map_mode == MapMode::Page
                        || (root.map_mode == MapMode::Unscoped && self.in_tab(root.layout)));
                self.s.as_menu_new[top] = as_menu;
                let in_hud = (root.class.hud && !as_menu) || (root.class.fade && self.shape.fade_icon_planned);
                // (a menu's pane, Extended: its root is not the HUD's, held, placed from the world or kept whole.
                // The loading fade's is: its screen is squeezed with the menus)
                let in_menu = self.shape.menus
                    && !in_hud
                    && (!self.whole_layout(&root) || root.class.fade)
                    && root.class.lkind != LayoutKind::Held
                    && root.class.lkind != LayoutKind::World
                    && (!root.class.hud || as_menu);
                self.nodes[i].in_hud = in_hud;
                self.nodes[i].in_menu = in_menu;
            }
            // (the roots: a HUD layout's root pane, each walked as the canvas's root; a menu's when they are placed)
            for &i in &used {
                let n = self.nodes[i];
                if live(&n)
                    && (n.in_hud || n.in_menu)
                    && self.s.parent_of[i] == NONE
                    && n.class.lkind != LayoutKind::World
                    && n.class.lkind != LayoutKind::Whole
                {
                    self.visit(i, 0);
                    if self.shape.ey != 0.0 && n.in_hud {
                        self.visit_y(i, 0);
                    }
                }
            }
            // (a page's own canvas, from its root)
            if self.shape.menus {
                for &i in &used {
                    if live(&self.nodes[i]) && self.nodes[i].in_menu && self.canvas_root(i) {
                        self.visit(i, 0);
                    }
                }
            }
            // (by name: moved out, unless an ancestor already is; preview panels grown by the screen's extra width)
            for &i in &used {
                let n = self.nodes[i];
                if !live(&n) || !(n.in_hud || n.in_menu) {
                    continue;
                }
                if n.class.rule == Rule::Grow && n.x1 > n.x0 {
                    self.s.wide_new[i] = (n.x1 - n.x0 + 2.0 * self.shape.mex) / (n.x1 - n.x0);
                }
                if !matches!(n.class.rule, Rule::Left | Rule::Right) {
                    continue;
                }
                let mut moved = false;
                let mut a = self.s.parent_of[i];
                for _ in 0..CLIMB {
                    if a == NONE || moved {
                        break;
                    }
                    moved = self.s.plan_new[a] != 0.0;
                    a = self.s.parent_of[a];
                }
                if !moved {
                    self.push(i, if n.class.rule == Rule::Left { -1.0 } else { 1.0 });
                }
            }
            // (a scissor clips what is in it: it moves with its contents when they move out one way, else they are
            // cut off at its old edge)
            for &i in &used {
                if self.s.plan_new[i] == 0.0 {
                    continue;
                }
                let mut a = self.s.parent_of[i];
                for _ in 0..CLIMB {
                    if a == NONE || self.s.plan_new[a] != 0.0 {
                        break;
                    }
                    if self.nodes[a].kind == TYPE_SCISSOR {
                        if self.s.scissor_move[a] == 0.0 {
                            self.s.scissor_move[a] = self.s.plan_new[i];
                        } else if self.s.scissor_move[a] != self.s.plan_new[i] {
                            self.s.scissor_mixed[a] = true;
                        }
                        break;
                    }
                    a = self.s.parent_of[a];
                }
            }
            for &i in &used {
                let n = self.nodes[i];
                if self.s.scissor_move[i] != 0.0 && !self.s.scissor_mixed[i] && n.layout != 0 && (n.in_hud || n.in_menu)
                {
                    self.s.plan_new[i] = self.s.scissor_move[i];
                }
            }
            // (the pause menu's pages spaced wider: a pane along a strip, or in a pane of one whose children are
            // pages' too, by its page, the nearest to its place along the strip, as menu.py's plan_plus_menu)
            if self.shape.menus {
                for &i in &used {
                    let n = self.nodes[i];
                    let p = self.s.parent_of[i];
                    if !live(&n) || !n.in_menu || p == NONE {
                        continue;
                    }
                    let strip = if self.nodes[p].class.rule == Rule::Strip {
                        Some(p)
                    } else {
                        let pp = self.s.parent_of[p];
                        (self.nodes[p].class.rule == Rule::Pages
                            && pp != NONE
                            && self.nodes[pp].class.rule == Rule::Strip)
                            .then_some(pp)
                    };
                    if let Some(s) = strip {
                        self.s.space_new[i] = ((n.ox - self.nodes[s].ox) / PAGE_STRIDE).round() * 2.0 * self.shape.mex;
                    }
                }
            }
            // (a held layout's group at the canvas's right edge: in to the screen's side only where that is inside
            // the canvas)
            if self.shape.ex < 0.0 {
                for &i in &used {
                    let n = self.nodes[i];
                    if live(&n) && n.class.lkind == LayoutKind::Held && n.class.rule == Rule::HeldRight {
                        self.push(i, 1.0);
                    }
                }
            }
            // (the loading fade: its pane across the whole canvas, drawn over the whole picture)
            for &i in &used {
                let n = self.nodes[i];
                if self.shape.fade_planned
                    && live(&n)
                    && n.class.fade
                    && n.drawn()
                    && n.x0 <= -CANVAS_HALF + EDGE_TOL
                    && n.x1 >= CANVAS_HALF - EDGE_TOL
                {
                    self.s.wide_new[i] = self.shape.fill_x;
                    self.s.tall_new[i] = self.shape.fill_y;
                }
            }
        }
        let mut changed = custom && self.custom_groups(&used);
        for &i in &used {
            let s = &self.s;
            let n = &mut self.nodes[i];
            if n.plan == s.plan_new[i]
                && n.space == s.space_new[i]
                && n.wide == s.wide_new[i]
                && n.tall == s.tall_new[i]
                && n.plany == s.plany_new[i]
                && n.as_menu == s.as_menu_new[i]
            {
                continue;
            }
            n.plan = s.plan_new[i];
            n.space = s.space_new[i];
            n.wide = s.wide_new[i];
            n.tall = s.tall_new[i];
            n.plany = s.plany_new[i];
            n.as_menu = s.as_menu_new[i];
            changed = true;
        }
        if changed && self.force < 2 {
            self.force = 2;
        }
    }
}
