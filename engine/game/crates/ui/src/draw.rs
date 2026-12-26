//! The draw list: the renderer contract (`gpu/vk/ui_draw.h`, `docs/dev/reference/ui-draw-list.md`).
//!
//! A [`Frame`] is everything a renderer needs to draw the mods' UI for one present, in the target's own pixels: quads
//! (rounded rects with fills, borders and shadows, glyphs, images), triangle meshes (a Canvas's paths, their edges
//! anti-aliased by a fringe), clips, and the batches that say what to draw in which order with which texture. Beside
//! them, what changed of the textures since the last frame the renderer took: the glyph atlas's pages (their dirty
//! rects, with the pixels) and the images (new ones with their pixels, and those let go).
//!
//! Every type here is `#[repr(C)]` and has the same layout as its C twin; [`VERSION`] changes with any of them. A
//! frame never changes once made and owns everything it points to: the renderer reads it until it asks for the next.
//!
//! **Colours** are linear light (Rec. 709 primaries), premultiplied by alpha, 1.0 the paper white: the renderer
//! encodes them for its target (sRGB, or scaled to the paper white's nits for HDR).

/// `MKW_UI_VERSION`: the layout of every struct below.
pub const VERSION: u32 = 11;

/// A quad's kind (`MKW_UI_QUAD_*`).
pub mod quad {
    /// A rounded rect: its fill, and its border inside its edge (`border`'s widths a side, `border_color`).
    pub const SHAPE: u32 = 0;
    /// A rounded rect's shadow: its fill blurred by a Gaussian of `blur` (sigma, px), drawn with an erf.
    pub const SHADOW: u32 = 1;
    /// A glyph's coverage: the texture's red (an R8 page) times `color`.
    pub const MASK: u32 = 2;
    /// A picture (an image, a colour glyph): the texture's RGBA (sampled linear, then premultiplied) times `color`, cut
    /// to the radii.
    pub const IMAGE: u32 = 3;
    /// A radial gradient over the rounded rect: `border_color` at its centre (`uv`'s first two, pixels) fading to
    /// `color` at `uv`'s radii from it, mixed in sRGB encoding and dithered.
    pub const GRADIENT: u32 = 4;
}

/// A batch's kind (`MKW_UI_BATCH_*`).
pub mod batch {
    /// `count` quads from `first`, instanced: each is a [`super::Quad`] drawn as a box of two triangles.
    pub const QUADS: u32 = 0;
    /// `count` indices from `first` into the vertices: triangles of [`super::Vertex`].
    pub const MESH: u32 = 1;
}

/// A root group's kind (`MKW_UI_ROOT_*`): where the renderer draws its batches.
pub mod root {
    /// Over the game's picture: a HUD root, a window.
    pub const SCREEN: u32 = 0;
    /// A World root: over the picture at its point (moved to where the renderer's picture puts that point, scaled about
    /// it, faded by its alpha and its occlusion), or drawn in the scene (occlude "depth").
    pub const WORLD: u32 = 1;
    /// A page the renderer hosts (the Insert menu's body, a mod's settings or debug page): drawn by the host, where it
    /// asked (`MkwUiInput.host_rect`).
    pub const HOSTED: u32 = 2;
    /// The hosted page's top Tabs' titles, drawn by the host in its banner (`MkwUiInput.bar_rect`).
    pub const HOSTED_BAR: u32 = 3;
    /// An engine screen the host draws over its hosted page (`Surface::ScreenOverHost`: the Insert menu's prompts).
    pub const OVER_HOSTED: u32 = 4;
}

/// `MkwUiRoot` (88 bytes): one root's batches (and its slots' fillers'), and how the renderer places them.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RootGroup {
    /// Its first batch.
    pub first: u32,
    /// Its batches.
    pub count: u32,
    /// [`root`].
    pub kind: u32,
    /// A World root's [`crate::ops::occlude`].
    pub occlude: u32,
    /// The mod's serial (high 32 bits) and the root's id: the same root's key from frame to frame.
    pub key: u64,
    /// A World root's point as the UI placed it, pixels (`frac` times the target's size): its batches are drawn about it.
    pub anchor: [f32; 2],
    /// A World root's point on the game's picture, 0 to 1 (the renderer moves `anchor` to where its picture shows it).
    pub frac: [f32; 2],
    /// The root's painted box, pixels: left, top, right, bottom.
    pub rect: [f32; 4],
    /// A World root's point in the world, metres.
    pub point: [f32; 3],
    /// Its `metres` (0: its own size on the screen).
    pub metres: f32,
    /// What its batches are scaled by about `anchor` (a World root's `metres`, smaller the farther it is; else 1).
    pub scale: f32,
    /// Its fade (0 to 1): a World root's by its distance.
    pub alpha: f32,
    /// A World root's metres along the view (farther ones come first).
    pub depth: f32,
    /// Reserved, 0.
    pub pad: u32,
}

/// A texture of a batch (`MkwUiBatch.texture`): 0 none, an atlas page's id with [`PAGE_BIT`], else an image's id.
pub const PAGE_BIT: u32 = 1 << 31;

/// An atlas page's format (`MKW_UI_FORMAT_*`).
pub mod format {
    /// One byte a texel: coverage (glyph masks).
    pub const R8: u32 = 1;
    /// Four: RGBA, straight alpha, sRGB-encoded bytes the renderer samples as linear and premultiplies (colour glyphs,
    /// emoji).
    pub const RGBA8: u32 = 2;
}

/// One quad (`MkwUiQuad`, 112 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Quad {
    /// Its box, pixels: left, top, right, bottom. A shadow's box is the shape's; the renderer grows it by 3 sigma.
    pub rect: [f32; 4],
    /// The texture's part drawn over the box, in texels' fractions: u0, v0, u1, v1 (MASK, IMAGE). A GRADIENT's: its
    /// centre's x and y, then its radius across and down, pixels.
    pub uv: [f32; 4],
    /// Its fill (SHAPE, SHADOW), or what the texture is multiplied by (MASK, IMAGE).
    pub color: [f32; 4],
    /// Its border's colour (SHAPE).
    pub border_color: [f32; 4],
    /// Its corners' radii, pixels: top-left, top-right, bottom-right, bottom-left.
    pub radii: [f32; 4],
    /// Its border's widths, pixels, inside its box: left, top, right, bottom (SHAPE; 0 none). The fill's edge is the
    /// rounded rect inset by them, its radii [`inner_radii`].
    pub border: [f32; 4],
    /// A shadow's sigma, pixels (SHADOW).
    pub blur: f32,
    /// [`quad`].
    pub kind: u32,
    /// The clip it is cut to: an index into [`Frame::clips`] (0: the whole target).
    pub clip: u32,
    /// Reserved, 0.
    pub pad: u32,
}

/// The radii of a rounded rect's inner edge, inset by `border` (left, top, right, bottom): each corner's radius less
/// the wider of the two sides that meet there, at least 0.
#[must_use]
pub fn inner_radii(radii: [f32; 4], border: [f32; 4]) -> [f32; 4] {
    let [l, t, r, b] = border;
    [
        (radii[0] - l.max(t)).max(0.0),
        (radii[1] - r.max(t)).max(0.0),
        (radii[2] - r.max(b)).max(0.0),
        (radii[3] - l.max(b)).max(0.0),
    ]
}

/// `r` inset by `border` (left, top, right, bottom).
#[must_use]
pub fn inset(r: [f32; 4], border: [f32; 4]) -> [f32; 4] {
    [r[0] + border[0], r[1] + border[1], r[2] - border[2], r[3] - border[3]]
}

/// One vertex of a mesh (`MkwUiVertex`, 24 bytes): its place and its colour (the fringe's outer vertices at 0).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vertex {
    /// Pixels.
    pub pos: [f32; 2],
    /// Linear, premultiplied.
    pub color: [f32; 4],
}

/// A clip (`MkwUiClip`, 48 bytes): what a quad or a mesh shows of itself. A pixel shows when it is inside `rect` and
/// inside the rounded rect `round` with `radii` (both pixels; clip 0 is the whole target, all zero).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Clip {
    /// The intersection of every clip it is inside: left, top, right, bottom (a scissor).
    pub rect: [f32; 4],
    /// The innermost rounded clip: left, top, right, bottom (equal to `rect` when it has no radii).
    pub round: [f32; 4],
    /// Its corners: top-left, top-right, bottom-right, bottom-left.
    pub radii: [f32; 4],
}

/// One batch (`MkwUiBatch`): drawn in the order given, each over the last.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Batch {
    /// [`batch`].
    pub kind: u32,
    /// [`PAGE_BIT`]: 0, a page, or an image.
    pub texture: u32,
    /// Its first quad, or index.
    pub first: u32,
    /// How many.
    pub count: u32,
    /// A mesh's clip (a quad carries its own).
    pub clip: u32,
}

/// An atlas page as the frame lists it (`MkwUiPage`): every page live, and the part of it that changed.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page {
    /// Its id (with [`PAGE_BIT`] in a batch's texture). An id is never given to another page while the renderer may
    /// hold it: a page let go is listed in [`Frame::dropped_pages`] first.
    pub id: u32,
    /// [`format`].
    pub format: u32,
    /// Texels across.
    pub width: u32,
    /// Texels down.
    pub height: u32,
    /// What changed since the last frame the renderer took: x, y, width, height (width 0: nothing).
    pub dirty: [u32; 4],
    /// The dirty rect's texels, rows top first, `dirty[2] * bytes a texel` a row (null with no dirty rect). The page
    /// is new to the renderer when its dirty rect is the whole page and `fresh` is 1.
    pub pixels: *const u8,
    /// 1: made since the last frame taken (create the texture), 0: known.
    pub fresh: u32,
    /// Reserved, 0.
    pub pad: u32,
}

/// An image as the frame lists it (`MkwUiImage`): every image live.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Image {
    /// Its id (a batch's texture), never 0 and never with [`PAGE_BIT`], never used again in a run.
    pub id: u32,
    /// Texels across.
    pub width: u32,
    /// Texels down.
    pub height: u32,
    /// 1: new since the last frame taken (upload `rgba`), 0: known (`rgba` null).
    pub fresh: u32,
    /// `width * height * 4` bytes, RGBA8, straight alpha, sRGB-encoded, rows top first (fresh only).
    pub rgba: *const u8,
}

/// One frame of the mods' UI (`MkwUiFrame`): the renderer's from `game_ui_present` until its next call. Its pointers
/// first, then their counts.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct FrameC {
    /// [`VERSION`].
    pub version: u32,
    /// The target it was laid out for, pixels.
    pub width: u32,
    /// Likewise.
    pub height: u32,
    /// 1: the lists are those of the last frame taken (what the renderer uploaded for them may be drawn again), 0: new.
    pub same: u32,
    /// Changes with every new list.
    pub serial: u64,
    /// The quads.
    pub quads: *const Quad,
    /// The meshes' vertices.
    pub vertices: *const Vertex,
    /// The meshes' indices into `vertices`.
    pub indices: *const u32,
    /// The clips, clip 0 the whole target.
    pub clips: *const Clip,
    /// The batches, in order.
    pub batches: *const Batch,
    /// The pages live.
    pub pages: *const Page,
    /// Pages let go since the last frame taken: destroy their textures once no present in flight samples them.
    pub dropped_pages: *const u32,
    /// The images live.
    pub images: *const Image,
    /// Images let go since the last frame taken.
    pub dropped_images: *const u32,
    /// How many quads.
    pub nquads: u32,
    /// Vertices.
    pub nvertices: u32,
    /// Indices.
    pub nindices: u32,
    /// Clips.
    pub nclips: u32,
    /// Batches.
    pub nbatches: u32,
    /// Pages.
    pub npages: u32,
    /// Pages let go.
    pub ndropped_pages: u32,
    /// Images.
    pub nimages: u32,
    /// Images let go.
    pub ndropped_images: u32,
    /// Root groups.
    pub nroots: u32,
    /// The root groups: every batch in one, in order.
    pub roots: *const RootGroup,
}

/// A texture a quad or a mesh samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Texture {
    /// None: a shape, a shadow, a mesh.
    #[default]
    None,
    /// An atlas page, by id.
    Page(u32),
    /// An image, by id.
    Image(u32),
}

impl Texture {
    /// Its number in [`Batch::texture`].
    #[must_use]
    pub fn code(self) -> u32 {
        match self {
            Texture::None => 0,
            Texture::Page(p) => PAGE_BIT | p,
            Texture::Image(i) => i,
        }
    }
}

/// A part of a draw list: one root's, cached until the root changes. Its clips are its own (0 the whole target);
/// [`Frame::push_list`] renumbers them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DrawList {
    /// Quads.
    pub quads: Vec<Quad>,
    /// Mesh vertices.
    pub vertices: Vec<Vertex>,
    /// Mesh indices, into `vertices`.
    pub indices: Vec<u32>,
    /// Clips, the first the whole target.
    pub clips: Vec<Clip>,
    /// Batches.
    pub batches: Vec<Batch>,
    /// The pages and images it samples (so the frame keeps them).
    pub textures: Vec<Texture>,
    /// Batches below it take no more meshes ([`Self::seal`]).
    sealed: usize,
}

impl DrawList {
    /// An empty list (its clip 0 the whole target).
    #[must_use]
    pub fn new() -> Self {
        Self { clips: vec![Clip::default()], ..Self::default() }
    }

    /// Nothing is drawn.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.batches.is_empty()
    }

    /// A clip added: the rounded rect `round` with `radii`, inside `parent` (an index of this list's). Its index.
    pub fn clip(&mut self, parent: u32, round: [f32; 4], radii: [f32; 4]) -> u32 {
        let p = self.clips.get(parent as usize).copied().unwrap_or_default();
        let rect = if parent == 0 { round } else { intersect(p.rect, round) };
        let rounded = radii.iter().any(|r| *r > 0.0);
        let c = if rounded || parent == 0 {
            Clip { rect, round: if rounded { round } else { rect }, radii }
        } else {
            // (a square clip inside a rounded one keeps the rounded one's corners: what of it bites still bites)
            Clip { rect, round: p.round, radii: p.radii }
        };
        let i = u32::try_from(self.clips.len()).unwrap_or(u32::MAX);
        self.clips.push(c);
        i
    }

    /// A quad drawn with `texture`.
    pub fn quad(&mut self, q: Quad, texture: Texture) {
        let at = u32::try_from(self.quads.len()).unwrap_or(u32::MAX);
        self.quads.push(q);
        if texture != Texture::None && !self.textures.contains(&texture) {
            self.textures.push(texture);
        }
        if let Some(b) = self.batches.last_mut()
            && b.kind == batch::QUADS
            && (texture == Texture::None || b.texture == 0 || b.texture == texture.code())
        {
            if texture != Texture::None {
                b.texture = texture.code();
            }
            b.count += 1;
            return;
        }
        self.batches.push(Batch { kind: batch::QUADS, texture: texture.code(), first: at, count: 1, clip: 0 });
    }

    /// Triangles: `vertices` and `indices` into them, cut to `clip`.
    pub fn mesh(&mut self, vertices: &[Vertex], indices: &[u32], clip: u32) {
        if indices.is_empty() {
            return;
        }
        let base = u32::try_from(self.vertices.len()).unwrap_or(u32::MAX);
        let first = u32::try_from(self.indices.len()).unwrap_or(u32::MAX);
        self.vertices.extend_from_slice(vertices);
        self.indices.extend(indices.iter().map(|i| i.saturating_add(base)));
        let count = u32::try_from(indices.len()).unwrap_or(u32::MAX);
        let open = self.batches.len() > self.sealed;
        if let Some(b) = self.batches.last_mut()
            && open
            && b.kind == batch::MESH
            && b.clip == clip
            && b.first + b.count == first
        {
            b.count += count;
            return;
        }
        self.batches.push(Batch { kind: batch::MESH, texture: 0, first, count, clip });
    }
}

/// Where a part of a list starts: its first quad, vertex and clip ([`DrawList::marks`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Marks {
    quads: usize,
    vertices: usize,
    clips: usize,
    batches: usize,
}

/// What a part of a list is moved, scaled and faded by (an animation's: [`crate::anim`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    /// The point it scales about, pixels.
    pub about: [f32; 2],
    /// Its scale.
    pub scale: f32,
    /// Its move after, pixels.
    pub translate: [f32; 2],
    /// Its colours' multiple (premultiplied: all four channels).
    pub alpha: f32,
}

impl Transform {
    /// Nothing done.
    #[must_use]
    pub fn is_none(&self) -> bool {
        (self.scale - 1.0).abs() < 1e-6 && self.translate == [0.0, 0.0] && (self.alpha - 1.0).abs() < 1e-6
    }

    fn point(&self, p: [f32; 2]) -> [f32; 2] {
        let [ax, ay] = self.about;
        [ax + (p[0] - ax) * self.scale + self.translate[0], ay + (p[1] - ay) * self.scale + self.translate[1]]
    }

    /// `r` (left, top, right, bottom) moved and scaled.
    #[must_use]
    pub fn rect(&self, r: [f32; 4]) -> [f32; 4] {
        let a = self.point([r[0], r[1]]);
        let b = self.point([r[2], r[3]]);
        [a[0], a[1], b[0], b[1]]
    }

    fn color(&self, c: [f32; 4]) -> [f32; 4] {
        c.map(|x| x * self.alpha)
    }
}

impl DrawList {
    /// The batches so far closed to more meshes: what is drawn next starts batches of its own (whose clip
    /// [`Self::transform_since_in`] may change).
    pub fn seal(&mut self) {
        self.sealed = self.batches.len();
    }

    /// Where what is drawn next starts.
    #[must_use]
    pub fn marks(&self) -> Marks {
        Marks {
            quads: self.quads.len(),
            vertices: self.vertices.len(),
            clips: self.clips.len(),
            batches: self.batches.len(),
        }
    }

    /// What was drawn since `m` moved, scaled and faded by `t` (its clips made since too; those it is inside before
    /// stay, so a parent's cut still cuts it).
    pub fn transform_since(&mut self, m: Marks, t: &Transform) {
        self.transform_since_in(m, t, 0);
    }

    /// [`Self::transform_since`] for a node drawn inside clip `outer` that was drawn since `m` as if unclipped (clip 0,
    /// so its own clips were not cut before the move): its own clips moved with it and then cut to `outer`, taking its
    /// rounded corners when they have none, and what it drew on clip 0 put on `outer`; as a CSS transform's children
    /// stay inside their parent's `overflow: clip` box, part of them showing at its edges.
    pub fn transform_since_in(&mut self, m: Marks, t: &Transform, outer: u32) {
        if outer != 0 {
            // (what it drew on clip 0 put on `outer` however small the move: a node drawn unclipped)
            for q in self.quads.iter_mut().skip(m.quads) {
                if q.clip == 0 {
                    q.clip = outer;
                }
            }
            for b in self.batches.iter_mut().skip(m.batches) {
                if b.kind == batch::MESH && b.clip == 0 {
                    b.clip = outer;
                }
            }
        }
        if t.is_none() {
            if let Some(o) = self.clips.get(outer as usize).copied().filter(|_| outer != 0) {
                for c in self.clips.iter_mut().skip(m.clips.max(1)) {
                    c.rect = intersect(c.rect, o.rect);
                }
            }
            return;
        }
        let o = if outer == 0 { None } else { self.clips.get(outer as usize).copied() };
        let s = t.scale;
        for q in self.quads.iter_mut().skip(m.quads) {
            q.rect = t.rect(q.rect);
            q.radii = q.radii.map(|r| r * s);
            q.border = q.border.map(|b| b * s);
            q.blur *= s;
            q.color = t.color(q.color);
            q.border_color = t.color(q.border_color);
            if q.kind == quad::GRADIENT {
                let [x, y] = t.point([q.uv[0], q.uv[1]]);
                q.uv = [x, y, q.uv[2] * s, q.uv[3] * s];
            } else if q.kind == quad::SHADOW && q.uv != [0.0; 4] {
                q.uv = t.rect(q.uv);
            }
        }
        for v in self.vertices.iter_mut().skip(m.vertices) {
            v.pos = t.point(v.pos);
            v.color = t.color(v.color);
        }
        for c in self.clips.iter_mut().skip(m.clips.max(1)) {
            c.rect = t.rect(c.rect);
            c.round = t.rect(c.round);
            c.radii = c.radii.map(|r| r * s);
            if let Some(o) = o {
                c.rect = intersect(c.rect, o.rect);
                if c.radii.iter().all(|r| *r <= 0.0) && o.radii.iter().any(|r| *r > 0.0) {
                    c.round = o.round;
                    c.radii = o.radii;
                }
            }
        }
    }
}

/// `a` and `b` (left, top, right, bottom) intersected; empty when they miss.
#[must_use]
pub fn intersect(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let l = a[0].max(b[0]);
    let t = a[1].max(b[1]);
    let r = a[2].min(b[2]).max(l);
    let bt = a[3].min(b[3]).max(t);
    [l, t, r, bt]
}

/// A page of the atlas as a frame has it: what [`Page`] says, with its dirty texels by value.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PageInfo {
    /// [`Page::id`].
    pub id: u32,
    /// [`format`].
    pub format: u32,
    /// Texels across.
    pub width: u32,
    /// Texels down.
    pub height: u32,
    /// What changed since the last frame taken: x, y, width, height (width 0: nothing).
    pub dirty: [u32; 4],
    /// The dirty rect's texels, tightly packed.
    pub pixels: Vec<u8>,
    /// New since the last frame taken.
    pub fresh: bool,
    /// The whole page's texels when `dirty` is a part of it (not for the renderer: a frame it never took merged into a
    /// newer one sends the page whole when the two rects' union is more than the newer one's).
    pub whole: Option<std::sync::Arc<[u8]>>,
}

/// An image as a frame has it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImageInfo {
    /// [`Image::id`].
    pub id: u32,
    /// Texels across.
    pub width: u32,
    /// Texels down.
    pub height: u32,
    /// Its pixels when new since the last frame taken (RGBA8, straight alpha, sRGB-encoded).
    pub fresh: Option<std::sync::Arc<[u8]>>,
}

/// A whole frame: every root's list, and what changed of the textures. Plain data the UI thread makes and hands over
/// whole; [`Frame::view`] gives the renderer its C view.
#[derive(Debug, Clone, Default)]
pub struct Frame {
    /// The target, pixels.
    pub width: u32,
    /// Likewise.
    pub height: u32,
    /// Its lists' serial.
    pub serial: u64,
    /// The lists are those of the last frame taken.
    pub same: bool,
    /// Every root's list, one after another.
    pub list: DrawList,
    /// The pages live, with their dirty rects.
    pub pages: Vec<PageInfo>,
    /// Pages let go since the last frame taken.
    pub dropped_pages: Vec<u32>,
    /// The images live.
    pub images: Vec<ImageInfo>,
    /// Images let go since the last frame taken.
    pub dropped_images: Vec<u32>,
    /// Its roots' groups, in order.
    pub roots: Vec<RootGroup>,
}

/// A frame's C view: [`FrameC`] and the arrays it points to that are not the frame's own. Valid while the frame it
/// was made from lives unchanged; the presents keep the two together (longshot-game's `ui.rs`).
#[derive(Debug)]
pub struct FrameView {
    /// The block the renderer reads.
    pub c: FrameC,
    // (the arrays `c.pages` and `c.images` point into: held, never read here)
    _pages: Vec<Page>,
    _images: Vec<Image>,
}

impl FrameView {
    /// `c`'s address, for the renderer.
    #[must_use]
    pub fn as_ptr(&self) -> *const FrameC {
        &raw const self.c
    }
}

impl Frame {
    /// A root's list appended, its clips and indices renumbered.
    pub fn push_list(&mut self, l: &DrawList) {
        self.push_list_in(l, None);
    }

    /// A root's list appended inside `cut` (pixels: a slot's view), when given: each clip of its own cut to it too.
    pub fn push_list_in(&mut self, l: &DrawList, cut: Option<[f32; 4]>) {
        if self.list.clips.is_empty() {
            self.list.clips.push(Clip::default());
        }
        let clip0 = u32::try_from(self.list.clips.len()).unwrap_or(u32::MAX) - 1;
        let quad0 = u32::try_from(self.list.quads.len()).unwrap_or(u32::MAX);
        let vert0 = u32::try_from(self.list.vertices.len()).unwrap_or(u32::MAX);
        let idx0 = u32::try_from(self.list.indices.len()).unwrap_or(u32::MAX);
        let mut re0 = 0;
        if let Some(r) = cut {
            self.list.clips.push(Clip { rect: r, round: r, radii: [0.0; 4] });
            re0 = clip0 + 1;
        }
        let clip0 = clip0 + u32::from(cut.is_some());
        let re = |c: u32| if c == 0 { re0 } else { c.saturating_add(clip0) };
        self.list.clips.extend(l.clips.iter().skip(1).map(|c| match cut {
            Some(r) => Clip { rect: intersect(c.rect, r), ..*c },
            None => *c,
        }));
        self.list.quads.extend(l.quads.iter().map(|q| Quad { clip: re(q.clip), ..*q }));
        self.list.vertices.extend_from_slice(&l.vertices);
        self.list.indices.extend(l.indices.iter().map(|i| i.saturating_add(vert0)));
        for b in &l.batches {
            let first = b.first.saturating_add(if b.kind == batch::QUADS { quad0 } else { idx0 });
            self.list.batches.push(Batch { first, clip: re(b.clip), ..*b });
        }
        for t in &l.textures {
            if !self.list.textures.contains(t) {
                self.list.textures.push(*t);
            }
        }
    }

    /// The C view of it: valid while `self` lives and is not changed.
    #[must_use]
    pub fn view(&self) -> FrameView {
        let n = |len: usize| u32::try_from(len).unwrap_or(u32::MAX);
        let pages: Vec<Page> = self
            .pages
            .iter()
            .map(|p| Page {
                id: p.id,
                format: p.format,
                width: p.width,
                height: p.height,
                dirty: p.dirty,
                pixels: if p.dirty[2] == 0 { std::ptr::null() } else { p.pixels.as_ptr() },
                fresh: u32::from(p.fresh),
                pad: 0,
            })
            .collect();
        let images: Vec<Image> = self
            .images
            .iter()
            .map(|i| Image {
                id: i.id,
                width: i.width,
                height: i.height,
                fresh: u32::from(i.fresh.is_some()),
                rgba: i.fresh.as_ref().map_or(std::ptr::null(), |p| p.as_ptr()),
            })
            .collect();
        let c = FrameC {
            version: VERSION,
            width: self.width,
            height: self.height,
            same: u32::from(self.same),
            serial: self.serial,
            quads: self.list.quads.as_ptr(),
            vertices: self.list.vertices.as_ptr(),
            indices: self.list.indices.as_ptr(),
            clips: self.list.clips.as_ptr(),
            batches: self.list.batches.as_ptr(),
            pages: pages.as_ptr(),
            dropped_pages: self.dropped_pages.as_ptr(),
            images: images.as_ptr(),
            dropped_images: self.dropped_images.as_ptr(),
            nquads: n(self.list.quads.len()),
            nvertices: n(self.list.vertices.len()),
            nindices: n(self.list.indices.len()),
            nclips: n(self.list.clips.len()),
            nbatches: n(self.list.batches.len()),
            npages: n(pages.len()),
            ndropped_pages: n(self.dropped_pages.len()),
            nimages: n(images.len()),
            ndropped_images: n(self.dropped_images.len()),
            nroots: n(self.roots.len()),
            roots: self.roots.as_ptr(),
        };
        FrameView { c, _pages: pages, _images: images }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_c_twins_keep_their_sizes() {
        assert_eq!(size_of::<Quad>(), 112);
        assert_eq!(size_of::<Vertex>(), 24);
        assert_eq!(size_of::<Clip>(), 48);
        assert_eq!(size_of::<Batch>(), 20);
        assert_eq!(size_of::<Page>(), 48);
        assert_eq!(size_of::<Image>(), 24);
        assert_eq!(size_of::<FrameC>(), 24 + 9 * 8 + 10 * 4 + 8);
        assert_eq!(std::mem::offset_of!(FrameC, roots), 136);
        assert_eq!(size_of::<RootGroup>(), 88);
        assert_eq!(size_of::<crate::input::InputC>(), 168);
        assert_eq!(std::mem::offset_of!(crate::input::InputC, menu_share), 160);
        assert_eq!(std::mem::offset_of!(crate::input::InputC, now_ns), 152);
        assert_eq!(std::mem::offset_of!(crate::input::InputC, menu_unit), 144);
        assert_eq!(std::mem::offset_of!(crate::input::InputC, taken), 136);
        assert_eq!(std::mem::offset_of!(crate::input::InputC, bar_rect), 120);
        assert_eq!(std::mem::offset_of!(crate::input::InputC, host_mod), 104);
        assert_eq!(size_of::<crate::input::OutputC>(), 72);
        assert_eq!(std::mem::offset_of!(crate::input::OutputC, focus), 56);
        assert_eq!(std::mem::offset_of!(crate::input::OutputC, copy), 24);
        assert_eq!(std::mem::offset_of!(crate::input::OutputC, nlabel), 48);
        assert_eq!(std::mem::offset_of!(crate::input::OutputC, cursor), 68);
    }

    #[test]
    fn quads_share_a_batch_until_their_textures_differ() {
        let mut l = DrawList::new();
        l.quad(Quad::default(), Texture::None);
        l.quad(Quad { kind: quad::MASK, ..Quad::default() }, Texture::Page(1));
        l.quad(Quad::default(), Texture::None);
        l.quad(Quad { kind: quad::MASK, ..Quad::default() }, Texture::Page(2));
        assert_eq!(l.batches.len(), 2);
        assert_eq!((l.batches[0].count, l.batches[0].texture), (3, PAGE_BIT | 1));
        assert_eq!((l.batches[1].first, l.batches[1].texture), (3, PAGE_BIT | 2));
    }

    #[test]
    fn a_list_pushed_into_a_frame_has_its_clips_and_indices_moved() {
        let mut a = DrawList::new();
        let c = a.clip(0, [0.0, 0.0, 10.0, 10.0], [0.0; 4]);
        a.quad(Quad { clip: c, ..Quad::default() }, Texture::None);
        a.mesh(&[Vertex::default(); 3], &[0, 1, 2], c);
        let mut f = Frame::default();
        f.push_list(&a);
        f.push_list(&a);
        assert_eq!(f.list.clips.len(), 3);
        assert_eq!(f.list.quads[1].clip, 2);
        assert_eq!(&f.list.indices[3..], &[3, 4, 5]);
        assert_eq!(f.list.batches[3].clip, 2);
        assert_eq!(f.list.batches[3].first, 3);
    }

    #[test]
    fn a_square_clip_inside_a_rounded_one_keeps_its_corners() {
        let mut l = DrawList::new();
        let r = l.clip(0, [0.0, 0.0, 100.0, 100.0], [8.0; 4]);
        let s = l.clip(r, [50.0, -10.0, 200.0, 50.0], [0.0; 4]);
        let c = l.clips[s as usize];
        assert_eq!(c.rect, [50.0, 0.0, 100.0, 50.0]);
        assert_eq!(c.radii, [8.0; 4]);
        assert_eq!(c.round, [0.0, 0.0, 100.0, 100.0]);
    }

    /// A child moved by its translate (a drift) inside an `overflow: clip` box stays cut to that box, part of it showing
    /// at either edge: its own clip moves with it and is cut to the box again (it used to be cut before the move, so
    /// the box's edges moved with the child: whole columns popping in at one end and left showing at the other).
    #[test]
    fn a_moved_childs_clip_stays_inside_its_parents_box() {
        let mut l = DrawList::new();
        let window = l.clip(0, [100.0, 0.0, 200.0, 50.0], [0.0; 4]);
        let m = l.marks();
        // (a canvas 120 px wide from the window's left edge, moved 15 px left)
        let own = l.clip(0, [100.0, 0.0, 220.0, 50.0], [0.0; 4]); // (drawn as if unclipped)
        let t = Transform { about: [160.0, 25.0], scale: 1.0, translate: [-15.0, 0.0], alpha: 1.0 };
        l.transform_since_in(m, &t, window);
        assert_eq!(l.clips[own as usize].rect, [100.0, 0.0, 200.0, 50.0], "the window's edges, both cut");
        // (moved right: what passes the window's right edge cut there, the left edge where the canvas starts now)
        let mut l = DrawList::new();
        let window = l.clip(0, [100.0, 0.0, 200.0, 50.0], [0.0; 4]);
        let m = l.marks();
        let own = l.clip(0, [100.0, 0.0, 220.0, 50.0], [0.0; 4]); // (drawn as if unclipped)
        let t = Transform { about: [160.0, 25.0], scale: 1.0, translate: [30.0, 0.0], alpha: 1.0 };
        l.transform_since_in(m, &t, window);
        assert_eq!(l.clips[own as usize].rect, [130.0, 0.0, 200.0, 50.0]);
    }
}
