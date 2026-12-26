//! A laid-out root to its draw list (the renderer's contract, [`crate::draw`]): each node's shadow, fill, border and
//! corners, its kind's own look (a Text's glyphs, a Slider's track, a window's title bar ...), clips for what
//! scrolls and what asks to be cut, opacity carried down, all in target pixels. Beside the list, what the input acts on
//! next: each control's place ([`Hit`]), a List's items that show, the sizes `onLayout` asked for.

use std::sync::Arc;

use std::collections::HashMap;

use crate::anim::{Look, NodeAnim, prop};
use crate::atlas::Atlas;
use crate::doc::ModDoc;
use crate::draw::{DrawList, Quad, Texture, Transform, quad};
use crate::layout::{Laid, RootLayout, TAB_STRIP, TITLE_BAR, TextCache};
use crate::ops::{Action, Fit, Kind, NodeProps, want};
use crate::style::{Color, ColorToken, Direction, Theme};
use crate::text::{self, Editor, Fonts, TextAlign, TextStyle};
use crate::widgets::{Key, Widgets, list_range};

/// A control the input can reach, where it was drawn.
#[derive(Debug, Clone)]
pub struct Hit {
    /// Its mod's serial.
    pub serial: u32,
    /// Its mod's node id.
    pub id: u32,
    /// Its kind.
    pub kind: Kind,
    /// Its box, target px: left, top, right, bottom.
    pub rect: [f32; 4],
    /// What of it shows (its Scrolls' views): empty when none.
    pub visible: [f32; 4],
    /// Its props.
    pub props: Arc<NodeProps>,
    /// The Scrolls and Lists it scrolls in, innermost first (a slot filler's: then its slot's).
    pub scrollers: Vec<Key>,
}

impl Hit {
    /// A Section's title (the kit's: its `focusKey` starts "@section:"): a page's or a tab's focus starts at its first
    /// row, not at the title over it.
    #[must_use]
    pub fn is_section_title(&self) -> bool {
        is_section_title(&self.props)
    }

    /// Over a page's rows, not one of them: a Section's title, a page's Back ("@back").
    #[must_use]
    pub fn is_heading(&self) -> bool {
        self.is_section_title() || self.props.focus_key.as_deref() == Some("@back")
    }
}

fn is_section_title(p: &NodeProps) -> bool {
    p.focus_key.as_deref().is_some_and(|k| k.starts_with("@section:"))
}

/// A Slot as painted: its id, its box and what of it shows (pixels), the Scrolls it is in, and whether it is inert.
pub type SlotPlace = (u32, [f32; 4], [f32; 4], Vec<Key>, bool);

/// What a root painted, besides its list.
#[derive(Debug, Default)]
pub struct Painted {
    /// The draw list.
    pub list: DrawList,
    /// Its controls, the Scrolls and Lists and Canvases too, in paint order (the last on top).
    pub hits: Vec<Hit>,
    /// Each List's items that show: (its id, first, last).
    pub ranges: Vec<(u32, u32, u32)>,
    /// Each node with `onLayout`: its id and size, virtual px.
    pub sizes: Vec<(u32, [f32; 2])>,
    /// Each Scroll's and List's view and content heights, virtual px (to hold its offset to its ends).
    pub extents: Vec<(u32, [f32; 2], [f32; 2])>,
    /// Each Slot: its id, its box and what of it shows (pixels), and the Scrolls it is in.
    pub slots: Vec<SlotPlace>,
    /// Each `page` shown, and the Scroll it is in (or is; none: none of this root's).
    pub pages: Vec<(Arc<str>, Option<Key>)>,
    /// The top Tabs' titles drawn in the host's banner (`PaintCx::bar`; empty: none), a list of their own.
    pub bar: DrawList,
    /// Each Tabs' titles' scroll as painted (its id, virtual px), kept for the next paint ([`tab_cells`]).
    pub tab_offs: Vec<(u32, f32)>,
}

/// What painting reads.
pub struct PaintCx<'a> {
    /// The theme.
    pub theme: &'a Theme,
    /// The fonts.
    pub fonts: &'a mut Fonts,
    /// The glyphs.
    pub atlas: &'a mut Atlas,
    /// The Texts' layouts.
    pub texts: &'a mut TextCache,
    /// Target px per virtual px.
    pub scale: f32,
    /// Where the root's top-left is, target px.
    pub origin: [f32; 2],
    /// The behaviour state.
    pub widgets: &'a Widgets,
    /// The control with the focus (its id), and whether its ring shows (the controller's, the keys').
    pub focus: Option<(u32, bool)>,
    /// The focused control's row (its nearest `focusRow` Box), in the keys' and the pad's mode: the focus's highlight
    /// is drawn on it instead of on the control.
    pub focus_row: Option<u32>,
    /// That row holds more than one control: it is lit faintly, the focused control's ring drawn too.
    pub row_multi: bool,
    /// The TextInput being typed into, and its editor.
    pub editor: Option<(u32, &'a mut Editor)>,
    /// The caret shows this present.
    pub caret_on: bool,
    /// The controller's glyphs (`MkwUiInput.glyphs`).
    pub glyphs: u32,
    /// The window's title (its mod's name with the window's), when the root is a window.
    pub title: Option<String>,
    /// The hosted page's top Tabs (its id) and the host's banner (target px): its titles are drawn there, into
    /// [`Painted::bar`], and its hit is the banner.
    pub bar: Option<(u32, [f32; 4])>,
    /// The root fills a Slot in an `inert` Box: its controls take no focus and no pointer.
    pub inert: bool,
    /// The host's banner action's place (target px): a `banner` Choice is drawn there, into [`Painted::bar`].
    pub banner: Option<[f32; 4]>,
    /// The nodes animating, by their keys: what each shows now.
    pub looks: &'a HashMap<Key, NodeAnim>,
    /// The control under the pointer (its id), and the tab title under it when it is a Tabs.
    pub hover: Option<(u32, Option<usize>)>,
    /// The last input was the pointer: a Choice shows as a dropdown (no arrows), else as the keys' and the pad's
    /// switcher.
    pub pointer: bool,
    /// The Choice open as a dropdown in this root, its list drawn over everything: its id, its list's scroll (virtual
    /// px), the screen's size and the pointer (target px).
    pub popup: Option<PopupPaint>,
}

/// An open dropdown as painted: its Choice's id, its list's scroll (virtual px), the screen's size (target px) and its
/// cursor's row.
#[derive(Debug, Clone, Copy)]
pub struct PopupPaint {
    /// The Choice.
    pub id: u32,
    /// Its list's scroll, virtual px.
    pub scroll: f32,
    /// The screen, target px.
    pub screen: [f32; 2],
    /// The cursor's row (the keys' and the pad's, or the one under the pointer).
    pub cursor: usize,
}

/// The launcher's sand: a Choice's chevrons, a dropdown's scrollbar.
fn sand(theme: &Theme) -> [f32; 4] {
    theme.color(Color::Token(ColorToken::Sand))
}

fn fade(c: [f32; 4], a: f32) -> [f32; 4] {
    [c[0] * a, c[1] * a, c[2] * a, c[3] * a]
}

struct P<'a, 'b> {
    cx: &'b mut PaintCx<'a>,
    doc: &'b ModDoc,
    lay: &'b RootLayout,
    kids: Vec<Vec<usize>>,
    out: Painted,
    /// How many `inert` Boxes it is inside: their controls are drawn, and take no focus and no pointer.
    inert: u32,
    /// The open dropdown met while painting, drawn after everything else: its paint, its Choice's box and props.
    popups: Vec<(PopupPaint, [f32; 4], Arc<NodeProps>)>,
}

fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> [f32; 4] {
    [x0, y0, x1, y1]
}

impl P<'_, '_> {
    /// Nothing shows in clip `clip` (a shut Section's rows).
    fn cut_away(&self, clip: u32) -> bool {
        clip != 0
            && self.out.list.clips.get(clip as usize).is_some_and(|c| c.rect[2] <= c.rect[0] || c.rect[3] <= c.rect[1])
    }

    /// A rounded rect: its fill, and its border (`border.0` the widths, left, top, right, bottom) inside its edge.
    fn shape(&mut self, r: [f32; 4], fill: [f32; 4], radii: [f32; 4], border: ([f32; 4], [f32; 4]), clip: u32) {
        if fill[3] <= 0.0 && (border.0.iter().all(|w| *w <= 0.0) || border.1[3] <= 0.0) || self.cut_away(clip) {
            return;
        }
        self.out.list.quad(
            Quad {
                rect: r,
                color: fill,
                border_color: border.1,
                border: border.0,
                radii,
                kind: quad::SHAPE,
                clip,
                ..Quad::default()
            },
            Texture::None,
        );
    }

    #[allow(clippy::too_many_arguments)] // (a label's text, box, font, colour and clip: the widgets' one way to draw a line)
    fn label(&mut self, s: &str, r: [f32; 4], size: f32, weight: f32, color: [f32; 4], align: TextAlign, clip: u32) {
        if s.is_empty() || color[3] <= 0.0 || self.cut_away(clip) {
            return;
        }
        let st = TextStyle {
            size,
            weight,
            line_height: 1.2,
            align,
            wrap: false,
            max_lines: Some(1),
            ..TextStyle::default()
        };
        let scale = self.cx.scale;
        let mut l = text::layout(self.cx.fonts, s, &st, scale);
        let w = (r[2] - r[0]) / scale;
        l.break_lines(Some(w.max(0.0)));
        let (_, h) = l.size();
        let y = r[1] + ((r[3] - r[1]) - h * scale) * 0.5;
        text::paint(&l, [r[0], y.round()], r[2] - r[0], color, clip, self.cx.atlas, &mut self.out.list);
    }

    /// A built-in icon by its name in `r` (target px; its shorter side, centred).
    fn icon(&mut self, name: &str, r: [f32; 4], color: [f32; 4], clip: u32) {
        if let Some(i) = crate::icons::icon(name) {
            crate::icons::paint(i, r, color, clip, &mut self.out.list);
        }
    }

    /// A `banner` Choice: its icon in the host's banner at `a`, lit as a tab's title is (the focus's ring with the keys
    /// and the pad, a faint fill under the pointer or while its menu is open), its hit there; its menu hangs under it.
    fn banner_menu(&mut self, id: u32, a: [f32; 4], props: &Arc<NodeProps>) {
        let s = self.cx.scale;
        let theme = self.cx.theme;
        let col = |t: ColorToken| theme.color(Color::Token(t));
        std::mem::swap(&mut self.out.list, &mut self.out.bar);
        let open = self.cx.popup.is_some_and(|pp| pp.id == id);
        let focused = self.cx.focus.is_some_and(|(f, ring)| f == id && ring);
        let hovered = self.cx.pointer && self.cx.hover.is_some_and(|(h, _)| h == id);
        let g = 2.0 * s;
        let cell = rect(a[0] + g, a[1] + g, a[2] - g, a[3] - g);
        let rr = [theme.size(crate::style::SizeToken::Radius) * s; 4];
        if open || hovered {
            self.shape(cell, col(ColorToken::Hover), rr, ([0.0; 4], [0.0; 4]), 0);
        }
        if focused {
            self.shape(cell, [0.0; 4], rr, ([2.0 * s; 4], col(ColorToken::Focus)), 0);
        }
        let k = 22.0 * s;
        let (cx, cy) = ((a[0] + a[2]) * 0.5, (a[1] + a[3]) * 0.5);
        let ink = col(if focused || hovered || open { ColorToken::InkBright } else { ColorToken::Muted });
        if let Some(i) = props.icon {
            crate::icons::paint(
                usize::from(i),
                rect(cx - k * 0.5, cy - k * 0.5, cx + k * 0.5, cy + k * 0.5),
                ink,
                0,
                &mut self.out.list,
            );
        }
        std::mem::swap(&mut self.out.list, &mut self.out.bar);
        self.out.hits.push(Hit {
            serial: self.doc.serial,
            id,
            kind: Kind::Choice,
            rect: a,
            visible: a,
            props: Arc::clone(props),
            scrollers: Vec::new(),
        });
        if let Some(pp) = self.cx.popup.filter(|pp| pp.id == id) {
            self.popups.push((pp, a, Arc::clone(props)));
        }
    }

    /// The open dropdown over everything (unclipped), the launcher's: its options in a raised list under its Choice
    /// (`at`, target px), the one chosen filled with the focus's colour and checked, the cursor's lit with the shared
    /// highlight (strong for the keys and the pad, faint under the pointer), scrolled when long, its scrollbar then.
    fn popup(&mut self, pp: PopupPaint, at: [f32; 4], props: &NodeProps) {
        let theme = self.cx.theme;
        let s = self.cx.scale;
        let col = |t: ColorToken| theme.color(Color::Token(t));
        let n = props.options.len();
        let (r, row) = crate::widgets::popup_rect(crate::widgets::popup_anchor(at, props, s), n, pp.screen, s);
        let radius = theme.size(crate::style::SizeToken::Radius) * s;
        // (its shadow under it, analytic and dithered: no banding; then the list, a fine edge on it)
        self.out.list.quad(
            Quad {
                rect: rect(r[0], r[1] + 4.0 * s, r[2], r[3] + 4.0 * s),
                color: col(ColorToken::Shade),
                radii: [radius; 4],
                blur: 9.0 * s,
                kind: quad::SHADOW,
                clip: 0,
                ..Quad::default()
            },
            Texture::None,
        );
        self.shape(r, col(ColorToken::SurfaceRaised), [radius; 4], ([1.0f32.max(s); 4], col(ColorToken::Border)), 0);
        let cut = self.out.list.clip(0, r, [radius; 4]);
        let scroll = pp.scroll * s;
        #[allow(clippy::cast_possible_truncation)]
        let at_value = usize::try_from(props.value as i64).ok();
        let none = ([0.0; 4], [0.0; 4]);
        let edge = fade(col(ColorToken::Focus), if self.cx.pointer { 0.45 } else { 1.0 });
        let pad = 14.0 * s;
        for (i, o) in props.options.iter().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            let y = r[1] + i as f32 * row - scroll;
            if y + row < r[1] || y > r[3] {
                continue;
            }
            let cell = rect(r[0], y, r[2], y + row);
            let chosen = at_value == Some(i);
            // (a line between two rows, none beside the chosen one)
            if i > 0 && !chosen && at_value != Some(i - 1) {
                self.shape(
                    rect(cell[0], y - 0.5 * s, cell[2], y + 0.5 * s),
                    col(ColorToken::Border),
                    [0.0; 4],
                    none,
                    cut,
                );
            }
            // (its fill and highlight follow its place in the list: the popup's corners where it meets them, square
            //  elsewhere)
            let corners = corners_in(cell, r, radius);
            if chosen {
                self.shape(cell, col(ColorToken::Focus), corners, none, cut);
            } else if pp.cursor == i {
                self.shape(cell, crate::style::rgba8(59, 44, 32, 255), corners, none, cut);
            }
            if pp.cursor == i {
                self.shape(cell, [0.0; 4], corners, ([2.0 * s; 4], edge), cut);
            }
            let mark = row * 0.4;
            let text = rect(cell[0] + pad, cell[1], cell[2] - pad - mark - pad * 0.5, cell[3]);
            let ink = col(if chosen { ColorToken::AccentInk } else { ColorToken::Ink });
            let o = o.to_string();
            self.label(&o, text, 24.0, if chosen { 700.0 } else { 400.0 }, ink, TextAlign::Start, cut);
            if chosen {
                let m = rect(cell[2] - pad - mark, cell[1], cell[2] - pad, cell[3]);
                self.icon("check", m, col(ColorToken::AccentInk), cut);
            }
        }
        // (its scrollbar, every Scroll's (scrollbar_thumb): with the pointer, dragged as theirs are)
        #[allow(clippy::cast_precision_loss)]
        let all = n as f32 * row / s;
        if self.cx.pointer
            && let Some(t) = scrollbar_thumb(r, (r[3] - r[1]) / s, all, pp.scroll, s)
        {
            self.shape(t, fade(sand(theme), 0.5), [(t[2] - t[0]) * 0.5; 4], none, cut);
        }
    }

    /// A node and its children, moved and scaled as its `translate` and `scale` say (an animation's now, if it
    /// animates).
    fn node(&mut self, i: usize, shift: [f32; 2], alpha: f32, clip: u32, scrollers: &[Key]) {
        let Some(n) = self.lay.nodes.get(i) else { return };
        let look = self.cx.looks.get(&(self.doc.serial, n.id)).map(|a| a.out);
        let vis = &n.computed.visual;
        let (tr, sc) = look.map_or((vis.translate, vis.scale), |l| (l.translate(), l.scale()));
        if tr == [0.0, 0.0] && (sc - 1.0).abs() < 1e-6 {
            self.body(i, shift, alpha, clip, scrollers, look);
            return;
        }
        let (s, o, v) = (self.cx.scale, self.cx.origin, n.rect);
        let about = [o[0] + (v[0] - shift[0] + v[2] * 0.5) * s, o[1] + (v[1] - shift[1] + v[3] * 0.5) * s];
        let t = Transform { about, scale: sc, translate: [tr[0] * s, tr[1] * s], alpha: 1.0 };
        self.out.list.seal();
        let (marks, hits, slots) = (self.out.list.marks(), self.out.hits.len(), self.out.slots.len());
        // (drawn unclipped, then moved, then cut to the clip it is in: its own clips cut after the move, not before)
        self.body(i, shift, alpha, 0, scrollers, look);
        self.out.list.transform_since_in(marks, &t, clip);
        for h in self.out.hits.iter_mut().skip(hits) {
            h.rect = t.rect(h.rect);
            h.visible = t.rect(h.visible);
            if let Some(c) = self.out.list.clips.get(clip as usize)
                && clip != 0
            {
                h.visible = crate::draw::intersect(h.visible, c.rect);
            }
        }
        // (its slots' visible parts moved too, and cut to the clip it is in, as its hits')
        let cut = self.out.list.clips.get(clip as usize).filter(|_| clip != 0).map(|c| c.rect);
        for sl in self.out.slots.iter_mut().skip(slots) {
            sl.2 = t.rect(sl.2);
            if let Some(c) = cut {
                sl.2 = crate::draw::intersect(sl.2, c);
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    fn body(&mut self, i: usize, shift: [f32; 2], alpha: f32, clip: u32, scrollers: &[Key], look: Option<Look>) {
        let Some(n) = self.lay.nodes.get(i).cloned() else { return };
        let Laid { id, kind, rect: v, computed: c, inh, props, border, padding, .. } = n;
        let value = |p: usize, own: [f32; 4]| look.map_or(own, |l| l.0[p]);
        if c.layout.display == taffy::style::Display::None {
            return;
        }
        let s = self.cx.scale;
        let o = self.cx.origin;
        let x0 = o[0] + (v[0] - shift[0]) * s;
        let y0 = o[1] + (v[1] - shift[1]) * s;
        let r = rect(x0, y0, x0 + v[2] * s, y0 + v[3] * s);
        if kind == Kind::Choice
            && props.banner
            && let Some(a) = self.cx.banner
        {
            self.banner_menu(id, a, &props);
            return;
        }
        let a = alpha * look.map_or(c.visual.opacity, |l| l.opacity());
        if a <= 0.0 {
            return;
        }
        let rtl = inh.direction == Direction::Rtl;
        let radii = c.visual.radius.map(|x| x * s);
        let theme = self.cx.theme;
        let key: Key = (self.doc.serial, id);
        if props.want & want::LAYOUT != 0 {
            self.out.sizes.push((id, [v[2], v[3]]));
        }
        if let Some(p) = &props.page {
            let scroll = if kind == Kind::Scroll { Some(key) } else { scrollers.first().copied() };
            self.out.pages.push((Arc::clone(p), scroll));
        }
        // (its shadow, then its fill and border)
        if let Some((sh, col)) = c.visual.shadow {
            let dx = sh.x * s;
            let sp = sh.spread * s;
            self.out.list.quad(
                Quad {
                    rect: rect(r[0] + dx - sp, r[1] + sh.y * s - sp, r[2] + dx + sp, r[3] + sh.y * s + sp),
                    // (cut out under the box, as CSS's is: a partly clear card shows the game through it, not its shadow)
                    uv: r,
                    color: fade(col, a),
                    radii,
                    blur: sh.blur * 0.5 * s,
                    kind: quad::SHADOW,
                    clip,
                    ..Quad::default()
                },
                Texture::None,
            );
        }
        // (its border's widths, taffy's left, right, top, bottom, as the quad's left, top, right, bottom)
        let bw = [border[0] * s, border[2] * s, border[1] * s, border[3] * s];
        let (fill, edge) =
            (value(prop::BACKGROUND, c.visual.background), value(prop::BORDER_COLOR, c.visual.border_color));
        if let Some((g, centre)) = c.visual.gradient {
            // (its fill is the gradient's outer colour: one quad, then the border alone)
            let reach = (g.radius * s).max(1.0);
            self.out.list.quad(
                Quad {
                    rect: r,
                    uv: [r[0] + (r[2] - r[0]) * g.x, r[1] + (r[3] - r[1]) * g.y, reach, reach],
                    color: fade(fill, a),
                    border_color: fade(centre, a),
                    radii,
                    kind: quad::GRADIENT,
                    clip,
                    ..Quad::default()
                },
                Texture::None,
            );
            self.shape(r, [0.0; 4], radii, (bw, fade(edge, a)), clip);
        } else {
            self.shape(r, fade(fill, a), radii, (bw, fade(edge, a)), clip);
        }
        let ink = fade(value(prop::COLOR, inh.color), a);
        let accent = fade(c.visual.accent, a);
        let inside = rect(r[0] + bw[0], r[1] + bw[1], r[2] - bw[2], r[3] - bw[3]);
        // (the focus shows as `:focus-visible` does: in the keys' and the pad's mode, never after a click (a pointer's
        //  focus is its hover's look); a TextInput's always, as it is typed into)
        //  In the keys' and the pad's mode the focus's target is its row when it has one (`focusRow`): the row lit whole,
        //  label and control; the pointer's hover is the control's alone, and only in the pointer's mode)
        let row_lit = self.cx.focus_row == Some(id) && self.cx.focus.is_some_and(|(_, ring)| ring);
        let focused = self.cx.focus.is_some_and(|(f, ring)| {
            f == id && (ring && (self.cx.focus_row.is_none() || self.cx.row_multi) || kind == Kind::TextInput && !ring)
        }) || row_lit;
        // (a Section's title, and a control that is its own row (`focusRow` on it: a checkbox's whole row), show the
        //  pointer by their fill alone: their outline is the keys' and the pad's)
        let hovered = self.cx.pointer
            && self.cx.hover.is_some_and(|(h, _)| h == id)
            && !props.disabled
            && !is_section_title(&props)
            && !props.focus_row;
        // (one highlight for the focus and the pointer, on the control's own box: the focus's colour, strong with the
        //  focus, faint under the pointer; the focus wins where they meet)
        let highlight = fade(theme.color(Color::Token(ColorToken::Focus)), a * if focused { 1.0 } else { 0.45 });
        let col = |t: ColorToken| fade(theme.color(Color::Token(t)), a);
        if self.inert == 0 && (kind.focusable() || matches!(kind, Kind::Scroll | Kind::List | Kind::Canvas)) {
            let mut visible = r;
            for sid in scrollers {
                if let Some(h) = self.out.hits.iter().find(|h| (h.serial, h.id) == *sid) {
                    visible = crate::draw::intersect(visible, h.visible);
                }
            }
            self.out.hits.push(Hit {
                serial: self.doc.serial,
                id,
                kind,
                rect: r,
                visible,
                props: Arc::clone(&props),
                scrollers: scrollers.to_vec(),
            });
        }
        let input = matches!(kind, Kind::Slider | Kind::Choice | Kind::Keybind | Kind::TextInput);
        // (an input with no fill or border of its own sits in a well: sunken, bordered, its border the focus colour
        // while it has the focus, so every input reads as one at a glance)
        let well = input && fill[3] <= 0.0 && bw.iter().all(|w| *w <= 0.0);
        if well {
            let wr = if radii.iter().all(|x| *x <= 0.0) {
                [theme.size(crate::style::SizeToken::Radius) * s; 4]
            } else {
                radii
            };
            // (its edge the highlight's: the focus's colour with the focus, the same faint under the pointer)
            let edge = if focused || hovered { highlight } else { col(ColorToken::Border) };
            self.shape(r, col(ColorToken::SurfaceSunken), wr, ([2.0 * s; 4], edge), clip);
        }
        // (the hosted page's top Tabs: their titles in the banner's room, the group's span their hit)
        let bar_cells = self.cx.bar.filter(|b| kind == Kind::Tabs && b.0 == id).map(|b| {
            let room = bar_room(b.1, s);
            let sel = usize::try_from(self.cx.widgets.tab_of(key, &props)).unwrap_or(0);
            let prev = self.cx.widgets.tab_off.get(&key).copied().unwrap_or(0.0);
            let (cells, off) = tab_cells(self.cx.fonts, &props.options, sel, room, s, true, rtl, prev);
            self.out.tab_offs.push((id, off));
            let x0 = cells.iter().map(|c| c[0]).fold(f32::INFINITY, f32::min).max(room[0]);
            let x1 = cells.iter().map(|c| c[1]).fold(f32::NEG_INFINITY, f32::max).min(room[1]);
            (cells, rect(x0, b.1[1], x1.max(x0), b.1[3]))
        });
        let bar = bar_cells.as_ref().map(|c| c.1);
        if let (Some(b), Some(h)) = (bar, self.out.hits.last_mut().filter(|h| h.id == id)) {
            (h.rect, h.visible) = (b, b);
        } else if kind == Kind::Tabs
            && let Some(h) = self.out.hits.last_mut().filter(|h| h.id == id)
        {
            // (a Tabs is its strip of titles, not its panel: the focus and the pointer stop on the titles alone)
            let strip = rect(inside[0], inside[1], inside[2], (inside[1] + TAB_STRIP * s).min(inside[3]));
            h.visible = crate::draw::intersect(h.visible, strip);
            h.rect = strip;
        }
        match kind {
            Kind::Text => {
                if let Some(e) = self.cx.texts.get(&(self.doc.serial, id)).filter(|_| !self.cut_away(clip)) {
                    let padx = padding[0] * s;
                    let pady = padding[2] * s;
                    text::paint(
                        &e.layout,
                        [inside[0] + padx, (inside[1] + pady).round()],
                        inside[2] - inside[0] - (padding[0] + padding[1]) * s,
                        ink,
                        clip,
                        self.cx.atlas,
                        &mut self.out.list,
                    );
                }
            }
            Kind::Image | Kind::Icon if kind == Kind::Image || props.src.is_some() => {
                // (an Icon of an item: the game's picture of it, in the icon's square)
                let img = props.src.as_ref().and_then(|src| self.doc.images.get(src));
                let fit = if kind == Kind::Icon { Fit::Contain } else { props.fit };
                let tint = props.tint.map_or([a, a, a, a], |t| fade(theme.color(t), a));
                match img {
                    Some(im) if im.width > 0 && im.height > 0 => {
                        #[allow(clippy::cast_precision_loss)]
                        let (iw, ih) = (im.width as f32, im.height as f32);
                        let (bw, bh) = (r[2] - r[0], r[3] - r[1]);
                        let (dw, dh) = match fit {
                            Fit::Fill => (bw, bh),
                            Fit::None => (iw * s, ih * s),
                            Fit::Contain | Fit::Cover => {
                                let k =
                                    if fit == Fit::Contain { (bw / iw).min(bh / ih) } else { (bw / iw).max(bh / ih) };
                                (iw * k, ih * k)
                            }
                        };
                        let dx = r[0] + (bw - dw) * 0.5;
                        let dy = r[1] + (bh - dh) * 0.5;
                        let cut = self.out.list.clip(clip, r, radii);
                        self.out.list.quad(
                            Quad {
                                rect: rect(dx, dy, dx + dw, dy + dh),
                                uv: [0.0, 0.0, 1.0, 1.0],
                                color: tint,
                                radii,
                                kind: quad::IMAGE,
                                clip: cut,
                                ..Quad::default()
                            },
                            Texture::Image(im.id),
                        );
                    }
                    // (its place while it loads, or when it cannot be read; an item's icon an empty place)
                    _ if kind == Kind::Icon => {}
                    _ => self.shape(r, col(ColorToken::SurfaceSunken), radii, ([0.0; 4], [0.0; 4]), clip),
                }
            }
            Kind::Slot => {
                let mut visible = r;
                for sk in scrollers {
                    if let Some(h) = self.out.hits.iter().find(|h| (h.serial, h.id) == *sk) {
                        visible = crate::draw::intersect(visible, h.visible);
                    }
                }
                if let Some(c) = self.out.list.clips.get(clip as usize)
                    && clip != 0
                {
                    visible = crate::draw::intersect(visible, c.rect);
                }
                self.out.slots.push((id, r, visible, scrollers.to_vec(), self.inert > 0));
            }
            Kind::Icon => {
                if let Some(ix) = props.icon {
                    let ink = props.tint.map_or(ink, |t| fade(theme.color(t), a));
                    let first = self.out.list.vertices.len();
                    crate::icons::paint(usize::from(ix), r, ink, clip, &mut self.out.list);
                    let turn = look.map_or(c.visual.rotate, |l| l.rotate());
                    if turn != 0.0 {
                        let (sin, cos) = turn.to_radians().sin_cos();
                        let (mx, my) = ((r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5);
                        for v in self.out.list.vertices.iter_mut().skip(first) {
                            let (x, y) = (v.pos[0] - mx, v.pos[1] - my);
                            v.pos = [mx + x * cos - y * sin, my + x * sin + y * cos];
                        }
                    }
                }
            }
            Kind::Slider => {
                let span = if props.max > props.min { props.max - props.min } else { 1.0 };
                let value = self.cx.widgets.pending.get(&key).copied().unwrap_or(props.value);
                #[allow(clippy::cast_possible_truncation)]
                let share = (((value - props.min) / span).clamp(0.0, 1.0)) as f32;
                let h = r[3] - r[1];
                let th = (h * 0.2).max(2.0);
                let mid = (r[1] + r[3]) * 0.5;
                let pad = h * 0.4;
                // (its value's text at its end: its own text of the step, or the number and its unit)
                let text = slider_text(&props, value);
                let room = if text.is_some() { (r[2] - r[0]) * 0.3 } else { 0.0 };
                let [tr0, tr1] = slider_track(r, text.is_some(), rtl);
                if let Some(t) = &text {
                    let tb =
                        if rtl { rect(r[0], r[1], r[0] + room, r[3]) } else { rect(r[2] - room, r[1], r[2], r[3]) };
                    // (its end, so the values of the rows line up on their last digit)
                    let tb = if rtl {
                        rect(tb[0] + pad, tb[1], tb[2], tb[3])
                    } else {
                        rect(tb[0], tb[1], tb[2] - pad, tb[3])
                    };
                    self.label(
                        t,
                        tb,
                        inh.font_size,
                        400.0,
                        ink,
                        if rtl { TextAlign::Start } else { TextAlign::End },
                        clip,
                    );
                }
                let track = rect(tr0, mid - th * 0.5, tr1, mid + th * 0.5);
                let tw = track[2] - track[0];
                let at = if rtl { track[2] - tw * share } else { track[0] + tw * share };
                self.shape(track, col(ColorToken::Border), [th * 0.5; 4], ([0.0; 4], [0.0; 4]), clip);
                let fill =
                    if rtl { rect(at, track[1], track[2], track[3]) } else { rect(track[0], track[1], at, track[3]) };
                self.shape(fill, accent, [th * 0.5; 4], ([0.0; 4], [0.0; 4]), clip);
                let k = h * 0.22;
                self.shape(rect(at - k, mid - k, at + k, mid + k), accent, [k; 4], ([0.0; 4], [0.0; 4]), clip);
            }
            Kind::Choice => {
                #[allow(clippy::cast_possible_truncation)]
                let at = props.value as i64;
                let idx = usize::try_from(at).unwrap_or(0);
                let t = props.options.get(idx).map_or("", |o| &**o).to_string();
                // (each end a square as tall as the control, its chevron in its middle; the value between them, inside
                //  their room, centred and cut with an ellipsis to the room left. The pointer's look: a dropdown, its
                //  one chevron (down) at the end, the arrows gone)
                let h = r[3] - r[1];
                let mark = (inh.font_size * 0.9 * s).min(h * 0.5);
                let (pad, end) = (h * 0.5 - mark * 0.5, mark * 0.5);
                let cell = |x: f32| rect(x - end, r[1] + h * 0.5 - end, x + end, r[1] + h * 0.5 + end);
                let (lx, rx) = (r[0] + h * 0.5, r[2] - h * 0.5);
                let chev = fade(sand(theme), a);
                if self.cx.pointer {
                    // (its chevron at the end (the left, right to left), the value from the start, 16 in)
                    let lead = 16.0 * s;
                    let (at, text) = if rtl {
                        (lx, rect(lx + end + pad, r[1], r[2] - lead, r[3]))
                    } else {
                        (rx, rect(r[0] + lead, r[1], rx - end - pad, r[3]))
                    };
                    self.icon("chevron-down", cell(at), chev, clip);
                    self.label(&t, text, inh.font_size, inh.font_weight, ink, TextAlign::Start, clip);
                } else {
                    let (a, b) =
                        if rtl { ("chevron-right", "chevron-left") } else { ("chevron-left", "chevron-right") };
                    self.icon(a, cell(lx), chev, clip);
                    self.icon(b, cell(rx), chev, clip);
                    self.label(
                        &t,
                        rect(lx + end + pad, r[1], rx - end - pad, r[3]),
                        inh.font_size,
                        inh.font_weight,
                        ink,
                        TextAlign::Center,
                        clip,
                    );
                }
                if let Some(pp) = self.cx.popup.filter(|pp| pp.id == id) {
                    self.popups.push((pp, r, Arc::clone(&props)));
                }
            }
            Kind::Keybind => {
                let waiting = self.cx.widgets.listening == Some(key);
                let t =
                    if waiting { "Press a key".to_string() } else { props.text.as_deref().unwrap_or("-").to_string() };
                if !well {
                    self.shape(inside, col(ColorToken::SurfaceSunken), radii, ([0.0; 4], [0.0; 4]), clip);
                }
                self.label(
                    &t,
                    inside,
                    inh.font_size,
                    700.0,
                    if waiting { accent } else { ink },
                    TextAlign::Center,
                    clip,
                );
            }
            Kind::TextInput => {
                if !well {
                    self.shape(inside, col(ColorToken::SurfaceSunken), radii, ([0.0; 4], [0.0; 4]), clip);
                }
                let cut = self.out.list.clip(clip, inside, radii);
                let pad = 12.0 * s;
                let tr = rect(inside[0] + pad, inside[1], inside[2] - pad, inside[3]);
                let editing = matches!(&self.cx.editor, Some((e, _)) if *e == id);
                if editing {
                    let caret = if self.cx.caret_on { Some(accent) } else { None };
                    let sel = fade(theme.color(Color::Token(ColorToken::Selected)), 0.45 * a);
                    let top = tr[1] + ((tr[3] - tr[1]) - inh.font_size * 1.3 * s).max(0.0) * 0.5;
                    if let Some((_, ed)) = self.cx.editor.as_mut() {
                        ed.paint(
                            [tr[0], top.round()],
                            tr[2] - tr[0],
                            ink,
                            caret,
                            sel,
                            cut,
                            self.cx.atlas,
                            &mut self.out.list,
                        );
                    }
                } else {
                    let value = props.text.as_deref().unwrap_or("");
                    let (t, c2) = if value.is_empty() {
                        (props.placeholder.as_deref().unwrap_or(""), col(ColorToken::Muted))
                    } else {
                        (value, ink)
                    };
                    let t = t.to_string();
                    self.label(
                        &t,
                        tr,
                        inh.font_size,
                        inh.font_weight,
                        c2,
                        TextAlign::Center, // (editing, the caret's line starts at the start; at rest, a value is centred as a Choice's)
                        cut,
                    );
                }
            }
            Kind::ButtonPrompt => {
                let t = prompt_text(props.action, props.key_name.as_deref(), self.cx.glyphs);
                // (its style's cap when it gives a fill (drawn above with its box), its text in its ink at its size; else a
                //  light cap of its own: a sunken fill and a fine edge)
                if fill[3] > 0.0 {
                    self.label(t, r, inh.font_size, 700.0, ink, TextAlign::Center, clip);
                } else {
                    let cap = col(ColorToken::SurfaceSunken);
                    let edge = col(ColorToken::Border);
                    self.shape(r, cap, [(r[3] - r[1]) * 0.25; 4], ([1.0f32.max(s); 4], edge), clip);
                    self.label(t, r, inh.font_size * 0.8, 700.0, ink, TextAlign::Center, clip);
                }
            }
            Kind::Canvas => {
                if let Some(d) = self.doc.nodes.get(&id).and_then(|n| n.draw.clone()) {
                    let cut = self.out.list.clip(clip, r, radii);
                    let images = &self.doc.images;
                    let image = |src: &str| images.get(src).map(|i| (i.id, i.width, i.height));
                    crate::canvas::paint(
                        &d,
                        [r[0], r[1]],
                        s,
                        cut,
                        ink,
                        theme,
                        self.cx.fonts,
                        self.cx.atlas,
                        &image,
                        &mut self.out.list,
                    );
                }
            }
            Kind::Window => {
                let bar = rect(r[0], r[1], r[2], r[1] + TITLE_BAR * s);
                let top_radii = [radii[0], radii[1], 0.0, 0.0];
                self.shape(bar, col(ColorToken::SurfaceRaised), top_radii, ([0.0; 4], [0.0; 4]), clip);
                let pad = 18.0 * s;
                let title =
                    self.cx.title.clone().or_else(|| props.title.as_deref().map(str::to_string)).unwrap_or_default();
                let tb = rect(bar[0] + pad, bar[1], bar[2] - bar[3] + bar[1] - pad, bar[3]);
                self.label(&title, tb, 27.0, 700.0, col(ColorToken::InkBright), TextAlign::Start, clip);
                let close = rect(bar[2] - (bar[3] - bar[1]), bar[1], bar[2], bar[3]);
                self.label("\u{00D7}", close, 32.0, 400.0, col(ColorToken::Muted), TextAlign::Center, clip);
            }
            Kind::Tabs => {
                let tab = self.cx.widgets.tab_of(key, &props);
                // (the hosted page's top Tabs: its titles across the host's banner, in a list of their own, unclipped)
                let (inside, strip, clip) = match bar {
                    Some(b) => (b, b[3] - b[1], 0),
                    None => (inside, TAB_STRIP * s, clip),
                };
                if let Some(b) = bar {
                    std::mem::swap(&mut self.out.list, &mut self.out.bar);
                    // (the tab keys' caps either side, as the menu's own banner shows them)
                    let caps = if self.cx.glyphs == 0 { ["Q", "E"] } else { ["LB", "RB"] };
                    // (a one-letter cap square, a longer one wider)
                    let ch = 32.0 * s;
                    let (cw, room) = (if caps[0].chars().count() == 1 { ch } else { 44.0 * s }, 16.0 * s);
                    let my = (b[1] + b[3]) * 0.5;
                    for (i, cap) in caps.into_iter().enumerate() {
                        let x = if i == 0 { b[0] - room - cw } else { b[2] + room };
                        let r = rect(x, my - ch * 0.5, x + cw, my + ch * 0.5);
                        self.shape(
                            r,
                            col(ColorToken::SurfaceSunken),
                            [6.0 * s; 4],
                            ([1.0f32.max(s); 4], col(ColorToken::Border)),
                            0,
                        );
                        self.label(cap, r, 18.0, 700.0, ink, TextAlign::Center, 0);
                    }
                }
                let sel = usize::try_from(tab).unwrap_or(0);
                let cells = match &bar_cells {
                    Some((c, _)) => c.clone(),
                    None => {
                        let prev = self.cx.widgets.tab_off.get(&key).copied().unwrap_or(0.0);
                        let (cells, off) =
                            tab_cells(self.cx.fonts, &props.options, sel, [inside[0], inside[2]], s, false, rtl, prev);
                        self.out.tab_offs.push((id, off));
                        cells
                    }
                };
                // (cut to their strip: a group wider than it scrolls, the selected title in view)
                let clip = self.out.list.clip(clip, rect(inside[0], inside[1], inside[2], inside[1] + strip), [0.0; 4]);
                let rr = [theme.size(crate::style::SizeToken::RadiusTab) * s; 4];
                for (k, t) in props.options.iter().enumerate() {
                    let Some(c) = cells.get(k) else { continue };
                    let cell = tab_button(theme, *c, [inside[1], inside[1] + strip], s);
                    let on = usize::try_from(tab).ok() == Some(k);
                    let lit = self.cx.hover.is_some_and(|(h, t)| h == id && t == Some(k));
                    // (the launcher's tabs: buttons, the selected one filled, the one under the pointer sunken; the
                    //  Tabs with the focus: the focus's edge round the selected title's, not its panel)
                    let fill = if on {
                        col(ColorToken::Tab)
                    } else if lit {
                        col(ColorToken::TabHover)
                    } else {
                        [0.0; 4]
                    };
                    let ring = if on && focused { 4.0 * s } else { 0.0 };
                    self.shape(cell, fill, rr, ([ring; 4], col(ColorToken::Focus)), clip);
                    let tc = col(if on { ColorToken::Ink } else { ColorToken::Sand });
                    let t = t.to_string();
                    self.label(&t, cell, TAB_TEXT, if on { 700.0 } else { 400.0 }, tc, TextAlign::Center, clip);
                }
                if bar.is_some() {
                    std::mem::swap(&mut self.out.list, &mut self.out.bar);
                }
            }
            _ => {}
        }
        // (the highlight on any other control's own box (a well's is its edge, above; a Tabs' its title's), over its
        //  fill, under its children)
        if (focused || hovered) && kind.focusable() && kind != Kind::Tabs && !well {
            self.shape(r, [0.0; 4], radii, ([2.0 * s; 4], highlight), clip);
        }
        if row_lit {
            // (the row the focus is in: a faint fill and the focus's edge round it all)
            let rr = if radii.iter().all(|x| *x <= 0.0) {
                [theme.size(crate::style::SizeToken::Radius) * s; 4]
            } else {
                radii
            };
            let edge = if self.cx.row_multi { [0.0; 4] } else { highlight };
            self.shape(r, col(ColorToken::Hover), rr, ([2.0 * s; 4], edge), clip);
        }
        // (its children: cut to it when it scrolls or asks, moved by its scroll)
        let scrolls = matches!(kind, Kind::Scroll | Kind::List);
        let mut cut = clip;
        let mut shift2 = shift;
        let mut inner = scrollers.to_vec();
        if scrolls || c.clips() || kind == Kind::Window {
            cut = self.out.list.clip(clip, inside, crate::draw::inner_radii(radii, bw));
        }
        if scrolls {
            let off = self.cx.widgets.scroll.get(&key).copied().unwrap_or([0.0; 2]);
            shift2 = [shift[0] + off[0], shift[1] + off[1]];
            inner.insert(0, key);
            if let Some(h) = self.out.hits.iter_mut().rev().find(|h| h.id == id) {
                h.visible = crate::draw::intersect(h.visible, inside);
            }
            let content = if kind == Kind::List {
                #[allow(clippy::cast_precision_loss)]
                let all = props.count as f32 * props.item_size;
                [v[2], all]
            } else {
                self.lay.nodes.get(i).map_or([v[2], v[3]], |l| l.content)
            };
            self.out.extents.push((id, [v[2], v[3]], content));
            if kind == Kind::List {
                let (f, l) = list_range(&props, off[1], v[3], 4);
                self.out.ranges.push((id, f, l));
            }
        }
        let kids = self.kids.get(i).cloned().unwrap_or_default();
        if kind == Kind::Compare {
            // (before on the divider's start side, after on the other: each cut to its side; the divider over both)
            #[allow(clippy::cast_possible_truncation)]
            let at = inside[0] + (inside[2] - inside[0]) * (props.value.clamp(0.0, 1.0) as f32);
            let sides = [rect(inside[0], inside[1], at, inside[3]), rect(at, inside[1], inside[2], inside[3])];
            for (n, k) in kids.into_iter().take(2).enumerate() {
                let side = self.out.list.clip(cut, sides[n], [0.0; 4]);
                self.node(k, shift2, a, side, &inner);
            }
            let w = 2.0 * s;
            self.shape(
                rect(at - w * 0.5, inside[1], at + w * 0.5, inside[3]),
                accent,
                [0.0; 4],
                ([0.0; 4], [0.0; 4]),
                cut,
            );
            let k = 10.0 * s;
            let my = (inside[1] + inside[3]) * 0.5;
            self.shape(rect(at - k, my - k, at + k, my + k), accent, [k; 4], ([0.0; 4], [0.0; 4]), cut);
            return;
        }
        self.inert += u32::from(props.inert);
        for k in kids {
            self.node(k, shift2, a, cut, &inner);
        }
        self.inert -= u32::from(props.inert);
        // (a Scroll's or List's scrollbar, the launcher's: thin, sand at half, at its end; with the pointer only (the
        //  keys and the pad scroll by the focus), dragged 1:1 (Core's Drag::Scroll))
        if scrolls && self.cx.pointer {
            let off = self.cx.widgets.scroll.get(&key).map_or(0.0, |o| o[1]);
            if let Some(&(_, view, content)) = self.out.extents.iter().rev().find(|e| e.0 == id)
                && let Some(t) = scrollbar_thumb(inside, view[1], content[1], off, s)
            {
                self.shape(t, fade(sand(theme), 0.5 * a), [(t[2] - t[0]) * 0.5; 4], ([0.0; 4], [0.0; 4]), cut);
            }
        }
    }
}

/// A scrollbar's thumb (target px) in a Scroll's box `inside`, its view and content heights and its offset (virtual
/// px); none when it does not scroll. Its track is the box's end, 12 px wide; its thumb as tall as the view's share.
#[must_use]
pub fn scrollbar_thumb(inside: [f32; 4], view: f32, content: f32, off: f32, s: f32) -> Option<[f32; 4]> {
    if content <= view + 0.5 || view <= 0.0 {
        return None;
    }
    let track = scrollbar_track(inside, s);
    let th = track[3] - track[1];
    let h = (th * view / content).max(24.0 * s).min(th);
    let y = track[1] + (th - h) * (off / (content - view)).clamp(0.0, 1.0);
    let w = 6.0 * s;
    let x = track[2] - 3.0 * s - w;
    Some([x, y, x + w, y + h])
}

/// A scrollbar's track (target px): the box's end, 12 px wide, inset 8 px top and bottom (the thumb never touches
/// the scroll's edges; its travel and a drag's mapping are this track's).
#[must_use]
pub fn scrollbar_track(inside: [f32; 4], s: f32) -> [f32; 4] {
    [inside[2] - 12.0 * s, inside[1] + 8.0 * s, inside[2], inside[3] - 8.0 * s]
}

/// A Slider's track, left and right (target px), in its box `r`: inset by the thumb's room at each end, its value's
/// text (`text`) taking the end's 30%. The thumb's centre is at `left + (right - left) * share`: a drag maps the
/// pointer by the same span, so the thumb stays under it ([`slider_share`]).
#[must_use]
pub fn slider_track(r: [f32; 4], text: bool, rtl: bool) -> [f32; 2] {
    let pad = (r[3] - r[1]) * 0.4;
    let room = if text { (r[2] - r[0]) * 0.3 } else { 0.0 };
    if rtl { [r[0] + pad + room, r[2] - pad] } else { [r[0] + pad, r[2] - pad - room] }
}

/// The share of a Slider's range whose thumb's centre is at `x` (its track `t`), 0 to 1.
#[must_use]
pub fn slider_share(t: [f32; 2], x: f32, rtl: bool) -> f64 {
    let share = f64::from(((x - t[0]) / (t[1] - t[0]).max(1.0)).clamp(0.0, 1.0));
    if rtl { 1.0 - share } else { share }
}

/// A Slider's value as it shows it: its `options`' text of the step it is at, else the number (times its `scale`, with
/// the scale's decimals) with its `unit`; none with neither.
#[must_use]
pub fn slider_text(p: &NodeProps, value: f64) -> Option<String> {
    if !p.options.is_empty() {
        let step = if p.step > 0.0 { p.step } else { 1.0 };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let i = (((value - p.min) / step).round().max(0.0)) as usize;
        return p.options.get(i.min(p.options.len() - 1)).map(|t| t.to_string());
    }
    let unit = p.unit.as_deref()?;
    let n = match p.scale.and_then(|k| crate::ops::decimals(k).map(|d| (k, d))) {
        Some((k, d)) => format!("{:.d$}", value * k),
        None if (value - value.round()).abs() < 1e-9 => format!("{value:.0}"),
        None => format!("{value:.2}"),
    };
    Some(if unit.is_empty() { n } else { format!("{n} {unit}") })
}

/// What a ButtonPrompt shows for its action and the controller's glyphs (0 keyboard, 1 Xbox, 2 PlayStation, 3
/// Switch, 4 Steam Deck): a key cap's text until the glyph fonts are wired (game/DESIGN.md, open questions).
#[must_use]
pub fn prompt_text(a: Action, key: Option<&str>, glyphs: u32) -> &str {
    let pad = glyphs != 0;
    match a {
        Action::Confirm => {
            if !pad {
                "Enter"
            } else if glyphs == 2 {
                "\u{2715}"
            } else {
                "A"
            }
        }
        Action::Back => {
            if !pad {
                "Esc"
            } else if glyphs == 2 {
                "\u{25CB}"
            } else {
                "B"
            }
        }
        Action::UpDown => "\u{2195}",
        Action::LeftRight => "\u{2194}",
        Action::Tabs => {
            if pad {
                "LB RB"
            } else {
                "Q E"
            }
        }
        Action::Compact => {
            if !pad {
                key.unwrap_or("Right Shift")
            } else if glyphs == 2 {
                "\u{25B3}"
            } else {
                "Y"
            }
        }
        Action::Key => key.unwrap_or("?"),
    }
}

/// A tab title's text size and the room either side of it (virtual px), at most and at least.
const TAB_TEXT: f32 = 24.0;
/// (14 of the launcher's px and half the gap)
const TAB_PAD: f32 = 21.5;
/// The room between two tabs, virtual px.
const TAB_GAP: f32 = 5.0;
const TAB_PAD_MIN: f32 = 8.0;

/// A tab's button (target px) in its cell `c` (its left and right) of the strip `y` (its top and bottom): the theme's
/// `$tab` high, or less where the strip is low (always lower than the strip), in its middle; half the gap between
/// two tabs kept clear at each side.
#[must_use]
pub fn tab_button(theme: &Theme, c: [f32; 2], y: [f32; 2], s: f32) -> [f32; 4] {
    let tall = (theme.size(crate::style::SizeToken::Tab) * s).min((y[1] - y[0]) * 0.8);
    let top = (y[0] + y[1] - tall) * 0.5;
    let g = TAB_GAP * 0.5 * s;
    rect(c[0] + g, top.round(), c[1] - g, (top + tall).round())
}

/// Where the tab titles may go in a banner `b` (target px): across it, room left for the tab keys' caps either side.
#[must_use]
pub fn bar_room(b: [f32; 4], s: f32) -> [f32; 2] {
    [b[0] + 72.0 * s, (b[2] - 72.0 * s).max(b[0] + 72.0 * s)]
}

/// Each tab title's cell along `span` (target px, x0..x1), and the group's scroll (virtual px): its text's width (bold,
/// as it shows selected, so a cell keeps its width) and even room either side, less room (down to [`TAB_PAD_MIN`])
/// when they would pass the strip. The group centred when `centre` and it fits, else from the strip's start; when it
/// still passes the strip, scrolled by `prev` (the last paint's) while the `selected` title shows whole there, else as
/// little more as shows it whole: no title moves as the tab changes, unless it must. Right to left: from the end.
#[allow(clippy::too_many_arguments)] // (the titles, their strip and its place: one call for the paint and the pointer)
pub fn tab_cells(
    fonts: &mut Fonts,
    titles: &[Arc<str>],
    selected: usize,
    span: [f32; 2],
    s: f32,
    centre: bool,
    rtl: bool,
    prev: f32,
) -> (Vec<[f32; 2]>, f32) {
    let st = TextStyle {
        size: TAB_TEXT,
        weight: 700.0,
        line_height: 1.2,
        wrap: false,
        max_lines: Some(1),
        ..TextStyle::default()
    };
    let texts: Vec<f32> = titles
        .iter()
        .map(|t| {
            let mut l = text::layout(fonts, t, &st, s);
            l.break_lines(None);
            l.size().0 * s
        })
        .collect();
    let room = (span[1] - span[0]).max(0.0);
    let text: f32 = texts.iter().sum();
    #[allow(clippy::cast_precision_loss)]
    let gaps = 2.0 * texts.len().max(1) as f32 * s;
    let pad = ((room - text) / gaps).clamp(TAB_PAD_MIN, TAB_PAD);
    let widths: Vec<f32> = texts.iter().map(|w| w + 2.0 * pad * s).collect();
    let total: f32 = widths.iter().sum();
    let mut off = 0.0;
    let start = if total <= room + 0.01 {
        if centre { ((room - total) * 0.5).max(0.0) } else { 0.0 }
    } else {
        let before: f32 = widths.iter().take(selected).sum();
        let end = before + widths.get(selected).copied().unwrap_or(0.0);
        let o = (prev * s).clamp(0.0, total - room);
        let o = o.min(before).max(end - room);
        off = o / s.max(f32::EPSILON);
        -o
    };
    let mut x = start;
    let cells = widths
        .iter()
        .map(|w| {
            let c = [x, x + w];
            x += w;
            if rtl { [span[1] - c[1], span[1] - c[0]] } else { [span[0] + c[0], span[0] + c[1]] }
        })
        .collect();
    (cells, off)
}

/// `lay` (a root of `doc`) painted.
pub fn paint_root(lay: &RootLayout, doc: &ModDoc, cx: &mut PaintCx<'_>) -> Painted {
    let mut kids = vec![Vec::new(); lay.nodes.len()];
    for (i, n) in lay.nodes.iter().enumerate() {
        if let Some(k) = kids.get_mut(n.parent) {
            k.push(i);
        }
    }
    let inert = u32::from(cx.inert);
    let mut p = P {
        cx,
        doc,
        lay,
        kids,
        out: Painted { list: DrawList::new(), bar: DrawList::new(), ..Painted::default() },
        inert,
        popups: Vec::new(),
    };
    if !lay.nodes.is_empty() {
        p.node(0, [0.0; 2], 1.0, 0, &[]);
    }
    for (pp, at, props) in std::mem::take(&mut p.popups) {
        p.popup(pp, at, &props);
    }
    p.out
}

/// The corners (top-left, top-right, bottom-right, bottom-left) of a row `cell` in a rounded box `outer` of corner
/// `radius`: the box's where the row meets its top or its bottom edge, square elsewhere (a list's first row, its last,
/// both for one row alone).
#[must_use]
pub fn corners_in(cell: [f32; 4], outer: [f32; 4], radius: f32) -> [f32; 4] {
    let top = if (cell[1] - outer[1]).abs() < 0.5 { radius } else { 0.0 };
    let bottom = if (cell[3] - outer[3]).abs() < 0.5 { radius } else { 0.0 };
    [top, top, bottom, bottom]
}

#[cfg(test)]
mod corner_tests {
    #[test]
    fn a_rows_corners_follow_its_place_in_the_list() {
        let outer = [0.0, 0.0, 100.0, 90.0];
        assert_eq!(super::corners_in([0.0, 0.0, 100.0, 30.0], outer, 10.0), [10.0, 10.0, 0.0, 0.0], "first");
        assert_eq!(super::corners_in([0.0, 30.0, 100.0, 60.0], outer, 10.0), [0.0; 4], "middle");
        assert_eq!(super::corners_in([0.0, 60.0, 100.0, 90.0], outer, 10.0), [0.0, 0.0, 10.0, 10.0], "last");
        assert_eq!(super::corners_in(outer, outer, 10.0), [10.0; 4], "one alone");
    }
}
