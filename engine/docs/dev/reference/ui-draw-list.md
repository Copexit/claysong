# UI's draw list: the renderer contract

The UI is the mods' UI in Rust (`claysong/ui`; [game/DESIGN.md](../../../game/DESIGN.md),
"The mods' UI in Rust"). The game side does everything a UI does: the trees, the styles, the layout, the text, the
widgets, the focus. What it hands a renderer each present is one **frame**: a list of primitives in the target's own
pixels, and what changed of the textures they sample. This page is that frame's contract, complete enough that a second
renderer (another graphics API, a capture tool, a test) can draw it in about a day. The C types are `gpu/vk/ui_draw.h`,
their Rust twins `game/crates/ui/src/draw.rs` and `input.rs` (each side tests the same sizes and offsets). The
**executable spec** is the reference CPU renderer, `game/crates/ui/src/reference.rs`, which draws every pixel with the
formulas below (the crate's snapshot tests and `mod test`'s `game.ui.snapshot()` draw with it): where this page and it
disagree, say so, and fix one.

**Today's drawer** (`gpu/vk/vk_ui.cpp`) draws the frame on the renderer's painter (`gpu/vk/vk_paint.h`, pipelines of its
own: `shaders/paint.vert` with `paint.frag`, a vertex colour times a texel, and with `paint_gradient.frag` for a
GRADIENT, per pixel; straight-alpha blending), inside the overlays' frame, as convex polygons with a pixel's
anti-aliased fringe: a shape is its rounded rect (each corner its own radius) filled inside its border's inner edge, its
border the band between the two edges (each side its own width), a shadow per pixel (the Gaussian in closed form below,
dithered: no bands, any blur the same cost), a glyph its page's part, an image a rounded polygon of its texture, a mesh its triangles. A clip is its
scissor (`rect`), and its rounded part (`round`, `radii`) by tessellation: what reaches one of its corners is cut to it
as a polygon (Sutherland-Hodgman, the texture's place and the colours carried along; a border's band piece by piece,
unfringed). The colours are made the painter's (sRGB, straight alpha), so the HDR, sRGB and Colour vision paths are the
overlays' own. A coverage page is an R8 texture seen as white with its coverage as alpha; a colour page or image an
RGBA8 one (sRGB for an sRGB target). It is an approximation of this contract on purpose: an SDF drawer with the formulas
below may replace the tessellation later, against the same frames.

`MKW_UI_VERSION` is 10 (2: a border's width a side; 3: the output's copy, label, help, Back and close, the root groups, the hosted page's input; 4: the input's `bar_rect`, the hosted page's banner group; 5: the input's `taken`; 6: the output's `focus`; 7: the input's `menu_unit` and `menu_safe`; 8: the GRADIENT quad; 9: the input's `now_ns`; 10: the output's `cursor`). It changes with any struct or rule below; a renderer draws nothing of a frame whose `version` is
not its own.

## Getting a frame

```c
const struct MkwUiFrame *game_ui_present(const struct MkwUiInput *in, uint32_t width, uint32_t height,
                                           struct MkwUiOutput *out);   /* game/game.h; MkwVkHost.ui_present */
```

- **Once a present, one call at a time.** The thread may change from one present to the next (the renderer presents
  the start-up screen from a paint thread of its own, then the game's frames from others, under one lock). It hands this present's input (copied before it returns) and
  the target's size to the game side's UI thread, and returns the newest frame that thread has finished: usually laid
  out from the last present's input (the UI thread works beside the renderer, a present behind at most), or NULL when
  there is nothing to draw (the switch off, no mod has mounted anything).
- **The frame is the renderer's until its next call**, then goes back to the game side. Everything it points to lives as
  long and never changes. Nothing is to be freed by the renderer.
- `*out` says what the UI asks of the renderer, as of that frame (below, [Input](#input-and-what-the-ui-asks)).
- `game_ui_theme(int)` (the Menu theme: 0 Modern dark, 1 Classic) and `game_ui_font(bytes, len)` (a font the renderer
  can read, copied: the game's own menu font from the player's files) are any thread's. The game side has Atkinson Hyperlegible Next and Libertinus of
  its own; a renderer that has no other font calls neither.

## The frame

| `MkwUiFrame` | |
|---|---|
| `version` | `MKW_UI_VERSION` |
| `width`, `height` | the target it was laid out for, pixels. A resize on its way: draw it at this size into the target's top-left, cut to the target (the next frame has the new size) |
| `same` | 1: its lists (quads, vertices, indices, clips, batches) are those of the last frame taken. A renderer that uploaded them may draw what it uploaded again; the pointers still point to the whole lists, so one that keeps nothing draws them as given |
| `serial` | changes with every new list (a renderer may key its uploads by it) |
| `quads`, `nquads` | [quads](#quads) |
| `vertices`, `nvertices`, `indices`, `nindices` | [meshes](#meshes) |
| `clips`, `nclips` | [clips](#clips), clip 0 the whole target |
| `batches`, `nbatches` | [batches](#batches): what to draw, in order |
| `pages`, `npages`, `dropped_pages`, `ndropped_pages` | the atlas's [pages](#pages-and-images) live, and those let go |
| `images`, `nimages`, `dropped_images`, `ndropped_images` | the [images](#pages-and-images) live, and those let go |

**Coordinates** are the target's pixels, x right and y down from its top-left corner; a pixel's centre is at `+0.5`.
Every rect is `left, top, right, bottom`. **Colours** are four floats: linear light with Rec. 709 primaries,
**premultiplied** by alpha, 1.0 the paper white (an SDR display's white; an HDR display shows it at the player's paper
white). Every colour of the frame is already multiplied by the opacity of the nodes it is inside.

### Root groups

`MkwUiRoot { first, count, kind, occlude, key, anchor, frac, rect, point, metres, scale, alpha, depth, pad }` (88
bytes): every batch is in one group, the groups in order (`nroots` 0: draw the batches as they are, as one).

- `MKW_UI_ROOT_SCREEN` (0): a HUD root or a window, drawn over the picture as it is.
- `MKW_UI_ROOT_WORLD` (1): a World root, painted with its point at `anchor` (`frac` times the frame's size). Draw it
  moved so that point is at `frac` of the renderer's own picture (letterboxed to the game's aspect), scaled by `scale`
  about it, its alpha times `alpha` and its occlusion's factor: `occlude` `HIDE` or `FADE` test the scene's depth at
  its point (`point`, `depth`; the Vulkan renderer's `vk_world_depth.h`), eased; `DEPTH` draws it in the scene (the
  world layer's labels, `rect`'s pixels into a cell of their atlas, `metres` high in the world or as high as it is
  drawn); `NONE` draws it anyway. Farther ones come first. `key` is the same root's from frame to frame.
- `MKW_UI_ROOT_HOSTED` (2): the page the renderer asked to host (`host_*` of the input), drawn by the host where it
  asked (the Insert menu's body), not with the rest.
- `MKW_UI_ROOT_HOSTED_BAR` (3): that page's top Tabs' titles (the first Tabs down its Boxes from its root), with the
  tab keys' caps either side, when the input gave a `bar_rect`: drawn by the host in its banner, after the page and
  outside its clip (the Insert menu's own tabs' place). The page then lays that Tabs out with no strip of its own, and
  the titles are clicked there.

### Batches

`MkwUiBatch { kind, texture, first, count, clip }`. Draw the batches in their order, each over what was drawn before.

- `MKW_UI_BATCH_QUADS` (0): `count` quads from `quads[first]`, in their order. Each quad carries its own clip.
- `MKW_UI_BATCH_MESH` (1): `count` indices from `indices[first]`, three a triangle, into `vertices`; cut to `clip`.
- `texture`: what the batch's quads sample. 0 none; `MKW_UI_PAGE_BIT | id` an atlas page; any other value an image's
  id. Quads that sample nothing (shapes, shadows) are in batches of any texture. A mesh samples nothing.
- A batch never reaches past its list's end; a renderer that finds one may skip it.

### Quads

`MkwUiQuad` (112 bytes): `rect`, `uv`, `color`, `border_color`, `radii` (top-left, top-right, bottom-right,
bottom-left), `border` (the widths: left, top, right, bottom), `blur`, `kind`, `clip`, `pad`.

| `kind` | Draws |
|---|---|
| `SHAPE` (0) | the rounded rect `rect` with `radii`: `color` inside its border's inner edge, and the border between the two edges in `border_color`, each side `border`'s width (all 0: none). The inner edge is `rect` inset by the widths, each corner's radius less the wider of its two sides (at least 0). Edges anti-aliased over a pixel |
| `SHADOW` (1) | the rounded rect blurred by a Gaussian of sigma `blur` px, in `color`. `rect` is the shape's own: draw over `rect` grown by 3 sigma. `uv` (not all 0) is the box it belongs to, whose rounded rect (its corners `radii`), a pixel in from its edge, shows none of it (CSS's box-shadow: a partly clear box shows what is behind it). `blur` under 0.25: drawn as a SHAPE with no border |
| `MASK` (2) | a glyph: the texture's first channel (an R8 page's coverage) at `uv` over `rect`, times `color`. `rect` is the glyph's texels, placed on whole pixels: no edge to anti-alias |
| `IMAGE` (3) | a picture (an image, a colour glyph): the texture's RGBA (straight alpha, sampled as linear, then premultiplied: `rgb * a`) at `uv` over `rect`, times `color` componentwise, cut to `radii` |
| `GRADIENT` (4) | a radial gradient over the rounded rect `rect` with `radii`: `border_color` at its centre (`uv`'s first two numbers, pixels) fading to `color` at its radii (`uv`'s last two, across and down) and beyond. The two are mixed **sRGB-encoded** by `(1 - t^2)^2` (`t` the distance from the centre in radii, at most 1) and **dithered** (below), so a wide, faint one shows no bands on an 8-bit target |

`uv` otherwise maps `rect`'s corners to the texture (`u0, v0` at the top-left, normalised): sample at `mix(uv.xy, uv.zw,
t)` where `t` is the pixel's place in `rect`, from 0 to 1, clamped.

A GRADIENT's colour, before its clip. The noise is added to the value the target stores, so it is worked out in the
target's own encoding and by its own step (1/255 on an 8-bit image, 1/1023 on a 10-bit one; on HDR10 after PQ; on an
sRGB view before going back to linear, which the view encodes again):

```glsl
const float t2 = dot((p - uv.xy) / uv.zw, (p - uv.xy) / uv.zw), u = max(1.0 - t2, 0.0);
// (outer, centre: color and border_color sRGB-encoded, still premultiplied)
const vec4 m = mix(outer, centre, u * u);
const float noise = fract(52.982918 * fract(dot(floor(p), vec2(0.06711056, 0.00583715)))) - 0.5;   // (Jimenez's)
const vec3 stored = encode_for_target(m.rgb / m.a) + noise * step;
```

The reference functions (GLSL, for a GPU drawer; `reference.rs` has them in Rust):

```glsl
// The signed distance from p to the rounded rect r with radii (tl, tr, br, bl): negative inside
float sd_round_rect(vec2 p, vec4 r, vec4 radii) {
    const vec2 c = (r.xy + r.zw) * 0.5, h = max((r.zw - r.xy) * 0.5, vec2(0.0));
    const vec2 d = p - c;
    float k = d.x < 0.0 ? (d.y < 0.0 ? radii.x : radii.w) : (d.y < 0.0 ? radii.y : radii.z);
    k = clamp(k, 0.0, min(h.x, h.y));
    const vec2 q = abs(d) - h + k;
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2(0.0))) - k;
}
float coverage(float sd) { return clamp(0.5 - sd, 0.0, 1.0); }

// A shape: the border's band over the fill (border: left, top, right, bottom)
vec4 inner_radii(vec4 radii, vec4 b) {
    return max(radii - vec4(max(b.x, b.y), max(b.z, b.y), max(b.z, b.w), max(b.x, b.w)), vec4(0.0));
}
const float outer = coverage(sd_round_rect(p, rect, radii));
const vec4 in_rect = rect + vec4(border.xy, -border.zw);
const float inner = any(greaterThan(border, vec4(0.0))) ? coverage(sd_round_rect(p, in_rect, inner_radii(radii, border))) : outer;
c = color * inner + border_color * max(outer - inner, 0.0);
```

The shadow is Evan Wallace's rounded box shadow ("Fast rounded rectangle shadows", 2015, public domain): exact across
(the erf of a Gaussian), four samples along, the corner's radius the radius of the quadrant the pixel is in:

```glsl
vec2 erf2(vec2 x) {   // (an approximation good to 5e-4)
    const vec2 s = sign(x), a = abs(x);
    vec2 y = 1.0 + (0.278393 + (0.230389 + 0.078108 * (a * a)) * a) * a;
    y *= y;
    return s - s / (y * y);
}
float gaussian(float x, float sigma) { return exp(-(x * x) / (2.0 * sigma * sigma)) / (2.5066282746 * sigma); }
float shadow_x(float x, float y, float sigma, float corner, vec2 half_size) {
    const float delta = min(half_size.y - corner - abs(y), 0.0);
    const float curved = half_size.x - corner + sqrt(max(0.0, corner * corner - delta * delta));
    const vec2 integral = 0.5 + 0.5 * erf2((x + vec2(-curved, curved)) * (0.7071067812 / sigma));
    return integral.y - integral.x;
}
float shadow(vec4 r, vec2 p, float sigma, float corner) {
    const vec2 center = (r.xy + r.zw) * 0.5, half_size = max((r.zw - r.xy) * 0.5, vec2(0.0));
    p -= center;
    corner = min(corner, min(half_size.x, half_size.y));
    const float low = p.y - half_size.y, high = p.y + half_size.y;
    const float start = clamp(-3.0 * sigma, low, high), end = clamp(3.0 * sigma, low, high);
    const float step = (end - start) / 4.0;
    float y = start + step * 0.5, value = 0.0;
    for (int i = 0; i < 4; i++) {
        value += shadow_x(p.x, p.y - y, sigma, corner, half_size) * gaussian(y, sigma) * step;
        y += step;
    }
    return value;
}
```

A renderer that has a box-shadow or blur primitive of its own may use it: what is drawn is "this rounded rect, blurred by
this sigma". The reference renderer uses the four-sample formula above (`reference.rs` `shadow`).

### Meshes

`MkwUiVertex { pos[2], color[4] }` (24 bytes): a Canvas's paths, filled and stroked, made triangles by the game side
(lyon). Their edges are anti-aliased already: each edge has a fringe a pixel wide whose outer vertices have a colour of
0, so a renderer draws the triangles as they are, interpolating the colours, with no multisampling. Winding is either.

### Clips

`MkwUiClip { rect[4], round[4], radii[4] }` (48 bytes). A pixel at `p` of a quad or mesh with clip `i` shows
`clip_cover(i, p)` of itself:

```glsl
float clip_cover(uint i, vec2 p) {
    if (i == 0u || i >= nclips) return 1.0;   // (0: the whole target)
    if (p.x < rect.x || p.y < rect.y || p.x >= rect.z || p.y >= rect.w) return 0.0;   // (a scissor)
    if (radii == vec4(0.0)) return 1.0;
    return coverage(sd_round_rect(p, round, radii));
}
```

`rect` is the intersection of every clip the node is inside; `round` with `radii` is the **innermost rounded** clip
alone (a square clip inside a rounded one keeps the rounded one's). So this is exact for any nest of square clips with at
most one rounded clip that bites, and an approximation where two rounded clips' corners both cut the same pixels (the
outer one's corners are then its scissor's square corners): a scrolled list in a rounded window in a rounded card. The UI
never asks for more than that today.

### Pages and images

The glyph atlas is pages of texels the game side rasterises into (zeno, from skrifa's outlines); images are a mod's pictures, decoded by the
game side.

`MkwUiPage { id, format, width, height, dirty[4], pixels, fresh, pad }` (48 bytes): every page live, each frame.

- `format`: `MKW_UI_FORMAT_R8` (coverage, a byte a texel: glyph masks) or `MKW_UI_FORMAT_RGBA8` (straight-alpha RGBA,
  sRGB-encoded bytes: colour glyphs). Sample R8 as UNORM, RGBA8 as sRGB (so it reads linear).
- `fresh` 1: new since the last frame taken; make its texture. Its dirty rect is then the whole page.
- `dirty` (`x, y, width, height`; width 0 nothing): what changed since the **last frame taken**, whatever frames the
  renderer did not take in between (their changes are in it). `pixels` is that rect's texels, tightly packed, rows top
  first; upload it, nothing else. A page whose dirty rect is empty is uploaded no more.
- `dropped_pages`: pages let go since the last frame taken. An id is never given again while a renderer may hold it: a
  page let go is listed here first, and no batch of this frame samples it. Destroy its texture once no present in flight
  samples it (`vk_ui.cpp`: the painter's texture release, `ui::user_texture_release`, destroyed some presents later).

`MkwUiImage { id, width, height, fresh, rgba }` (24 bytes): every image live. `fresh` 1: upload `rgba` (`width *
height * 4` bytes, RGBA8, straight alpha, sRGB-encoded, rows top first); 0: known, `rgba` NULL. An image's id is never 0,
never has the page bit, and is never used again in a run. `dropped_images` as pages'.

A batch whose texture the renderer has not got (a page that came without its pixels: a renderer started late) may be
drawn with a white texel or skipped; say so in the log once.

## Drawing it

- **Where**: over the game's picture, after frame generation (each presented image, a made one too), under the Insert
  menu (`gpu/vk/vk_menu.cpp` `menu_record`: UI drawn first in the overlays' frame). Load the
  target, store it.
- **Blending**: premultiplied over, `ONE, ONE_MINUS_SRC_ALPHA` for colour; keep the target's alpha (`ZERO, ONE`): the
  window image's alpha means nothing there. (Today's drawer: the painter's straight-alpha blending, its colours made straight.)
- **Encoding**, after the clip, from the premultiplied linear colour `c` (straight `s = c.rgb / c.a`, encoded, multiplied
  by `c.a` again):

  | Target | Write |
  |---|---|
  | an sRGB format (its view encodes) | `c` as it is |
  | a UNORM SDR image | `s` sRGB-encoded (the transfer function, `1.055 * s^(1/2.4) - 0.055` above 0.0031308) |
  | HDR10 (PQ, Rec. 2020) | `s` to Rec. 2020 (the matrix of `vk_paint.cpp` `hdr10_of`), times the paper white's nits / 10000, PQ-encoded (ST 2084) |
  | scRGB (FP16, 1.0 = 80 nits) | `c` times the paper white's nits / 80 (no renderer of ours has one yet) |

  The paper white is the HDR mod's (its `hdr_paper_white` setting, 80 to 400 nits). Blending happens in the target's
  encoding (gamma, or PQ), as the old overlays' did; an sRGB view blends in linear light.
- **Headless** (no window): the UI is ticked with no input at the shots' size and drawn into each shot as the overlays are
  (`menu_record_image`).

## Input, and what the UI asks

`MkwUiInput` (136 bytes, `gpu/vk/ui_draw.h`) is the renderer's input of one present: `flags` (`MKW_UI_IN_*`:
the Insert menu open, the pointer in the window, the last input the controller's, Shift, Ctrl, the hosted page's
input), `pointer` (the target's pixels), `buttons`, `pressed`, `released` (`MKW_UI_BUTTON_*`), `nav` (the menu's
actions this present, `MKW_UI_NAV_*`: the arrows and the D-pad, confirm and back as the player's A and B are bound,
the shoulders, Delete (the keyboard's tab and page keys are `keys`: `Core::menu_keys`, `page_keys`); a held one repeated as the menu repeats it), `wheel`, `dt`, `glyphs` (the
controller's face for prompts), `keys` (Windows key codes pressed), `text` (typed UTF-8), `compose` and
`host_rect`, `host_mod` and `host_surface` (the page the renderer hosts this present: a mod's settings page, 1, or debug
page, 2, laid into that rect; `bar_rect` its banner, all 0 none: `MKW_UI_ROOT_HOSTED_BAR`), `compose_caret` (an input method's composition, UTF-8, its caret in bytes: the Vulkan renderer's from
`MkwVkHost.text_compose`, version 66, which the window's thread fills from SDL's text editing events or Windows'
`WM_IME_COMPOSITION`), `menu_unit` and `menu_safe` (with `host_surface` 1: the Insert menu's unit, pixels per point of a 720-line window at its Menu size, and the edge it keeps clear; the game side lays out the menu's frame by them, an engine screen under the hosted page), `taken` (with `MKW_UI_IN_TAKEN`: the `serial` of the last frame whose texture changes the
renderer took).

- While the **Insert menu is open** the renderer sets `MKW_UI_IN_MENU_OPEN` and gives nothing else, unless the page it
  hosts shows: then `MKW_UI_IN_HOSTED` too, and the menu's keys, controller, typed text and pointer are the page's.
- The keys, the controller and typed text are given **only while the last `out` said `MKW_UI_OUT_FOCUS`** (and not
  `PASS_INPUT`), taken from the window's queue so neither the game nor the menu sees them (F1 and Insert stay the
  menu's). While `MKW_UI_OUT_TEXT`, they come from the window's text input (characters into `text`, editing keys into
  `keys`, Ctrl+A, Ctrl+C and Ctrl+X among them; Ctrl+V pastes) and its text input is on; the input method's windows
  are placed by `ime_rect` (`MkwVkHost.text_area`), and the field draws the composition itself.
- The pointer is given whenever it is over the window; `MKW_UI_OUT_POINTER_OVER` says a click there is the UI's.

`MkwUiOutput { flags, ncopy, ime_rect, copy, label, help, nlabel, nhelp, focus, nfocus, cursor }` (72 bytes): `MKW_UI_OUT_FOCUS` (the game
gets no input: `ui_captures_input` says so), `TEXT` (a field is typed into; `ime_rect` its caret), `PASS_INPUT`
(the focused window leaves the game its keys and controller), `POINTER_OVER`, `ANIMATING` (tick again even with no
input), `COPY` (the player copied or cut a field's selection: put `copy`, `ncopy` bytes of UTF-8, on the system's
clipboard, `MkwVkHost.clipboard_put`; said once), `POINTER` and `PAD` (the last input was the pointer, or the
controller: the Insert menu's controller bar shows in the controller's alone; every present while it holds). `BACK` and `CLOSE` are the hosted page's, once each: Back it did not take, a `@close` control pressed (the menu closes). `label` and `help` are the focused control's own (its `label` and
`help` props, UTF-8, NULL none), for a host that shows them (the Insert menu's help box). `focus` names the focused control for a host's status (the control bridge's `overlays.focus`): its `label`, else a Tabs' shown title, else its `focusKey`. The texts live until the next
`game_ui_present`. `cursor` is the system cursor's shape for what is under the pointer, every present
(`MKW_UI_CURSOR_*`: 0 the arrow, `POINTER` a hand where a click does something, `TEXT` an I-beam over a text field, the
resize and move shapes while a slider, a divider or a window is dragged; a node's `cursor` prop over its kind's; the
arrow in the keys' and the controller's mode and with the pointer away). The renderer hands it to `MkwVkHost.cursor` when
it changes; the host's window thread sets it while the cursor shows over the window (`SDL_SetCursor`, `WM_SETCURSOR`).

## Idle frames

A tree that does not change costs about nothing on both sides: the UI thread does no work, and the frame it returns is
the last one with `same` 1, no dirty rect, no fresh image and nothing dropped. The Vulkan renderer then uploads nothing
and records the batches again from the buffers it filled last (a ring of `kPresentSlotsMax + 2` places, the one written
next never one a present in flight reads).

A frame's texture changes (fresh pages and images, dirty rects, drops) are handed over until the renderer says, by
the input's `taken`, that it took them: a present with no draw (headless, where only the shots draw) loses none. A frame
held untaken keeps them; a newer one carries them forward (a page dirtied in both sent whole, `fresh`). A new frame's
`serial` is always above the last one's, so `taken` names one frame.

## A renderer's checklist

1. Call `game_ui_present` once a present, never two at once; draw nothing when it returns NULL or a frame of
   another `version`.
2. Drop the frame's `dropped_pages` and `dropped_images` (destroy them once no present in flight samples them).
3. For each page: `fresh`, make its texture (R8 UNORM or RGBA8 sRGB); a non-empty `dirty` rect, copy `pixels` into it.
   For each fresh image, make its texture (RGBA8 sRGB) and copy `rgba`. Nothing else is uploaded. Take a frame's
   changes once (by its `serial`), and give that serial back as `taken` with `MKW_UI_IN_TAKEN` at the next present.
4. `same` 0: copy the quads, clips, vertices and indices where the GPU reads them (never over what a present in flight
   reads); `same` 1: draw what you copied last.
5. One pass over the target, loading it; for each batch in order: quads instanced (a box of two triangles each, grown by
   a pixel for SHAPE, IMAGE and GRADIENT and by `3 * blur + 1` for SHADOW, not at all for MASK) with the batch's
   texture, or the mesh's triangles; in the fragment: the kind's colour ([Quads](#quads)), times `clip_cover`, encoded
   for the target, blended premultiplied over.
6. Hand the input over as [Input](#input-and-what-the-ui-asks) says, and follow `out`'s flags.
7. Check it against the reference renderer's pictures (`game/crates/ui` snapshot tests, `reference.rs`) side by side: a box with a border and radii, a shadow, a line of Latin, CJK and Arabic text, a clipped scroll, a Canvas.
