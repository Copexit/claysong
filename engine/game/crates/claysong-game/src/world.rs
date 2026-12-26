//! The mods' world layer (`gfx.world`): the shapes the gfx service publishes, as a list the renderer draws in the scene
//! (`game.h`'s `game_world_draws`). Each shape keeps its kind: the renderer makes a box's edges and a circle's segments
//! (`gpu/vk/world_list.h`, into the primitives `gpu/vk/world_layer.h` draws, `gpu/vk/vk_world_layer.cpp`).
//!
//! The mods' models are a list of their own (`game_world_models`), published with the shapes, the same generation: each
//! names its mesh (`GameModelMesh`: vertices, triangles, parts with their base colour, textures), which the renderer
//! copies once by its id.
//!
//! Published whole, as the post-process passes are: valid until the generation has changed twice.

use core::ffi::c_char;
use std::ffi::CString;
use std::sync::{Arc, Mutex, PoisonError};

use api::services::host::{WorldDraw, WorldDrawShape, WorldMesh, WorldSink};
use content::assets::gltf::{AlphaMode, Vertex};

/// A world shape (`GameWorldDraw.shape`): a line from `a` to `b`.
pub const GAME_WORLD_LINE: u32 = 1;
/// An axis-aligned box from `a` (its least corner) to `b`.
pub const GAME_WORLD_BOX: u32 = 2;
/// A circle on the ground plane at `a`, of `radius`.
pub const GAME_WORLD_CIRCLE: u32 = 3;
/// A billboard at `a`: its text, or its image.
pub const GAME_WORLD_BILLBOARD: u32 = 4;

/// `GameWorldDraw` of `game.h`.
#[repr(C)]
#[derive(Debug)]
pub struct GameWorldDraw {
    id: u64,
    shape: u32,
    occlude: u32,
    a: [f32; 3],
    b: [f32; 3],
    radius: f32,
    width: f32,
    size: f32,
    max_distance: f32,
    fade: f32,
    color: [f32; 4],
    background: [f32; 4],
    pixels: i32,
    text: *const c_char,
    image: *const u8,
    image_w: u32,
    image_h: u32,
    image_id: u64,
}

/// `GameWorldList` of `game.h`.
#[repr(C)]
#[derive(Debug)]
pub struct GameWorldList {
    generation: u64,
    count: u32,
    draws: *const GameWorldDraw,
}

/// A model part's alpha mode (`GameModelPart.alpha`): opaque.
pub const GAME_MODEL_OPAQUE: u32 = 0;
/// Drawn where its alpha is at least the cutoff.
pub const GAME_MODEL_MASK: u32 = 1;
/// Blended.
pub const GAME_MODEL_BLEND: u32 = 2;

/// `GameModelPart` of `game.h`.
#[repr(C)]
#[derive(Debug)]
pub struct GameModelPart {
    first: u32,
    count: u32,
    color: [f32; 4],
    texture: i32,
    alpha: u32,
    cutoff: f32,
}

/// `GameModelTexture` of `game.h`.
#[repr(C)]
#[derive(Debug)]
pub struct GameModelTexture {
    width: u32,
    height: u32,
    rgba: *const u8,
}

/// `GameModelMesh` of `game.h`.
#[repr(C)]
#[derive(Debug)]
pub struct GameModelMesh {
    id: u64,
    vertex_count: u32,
    index_count: u32,
    part_count: u32,
    texture_count: u32,
    vertices: *const f32,
    indices: *const u32,
    parts: *const GameModelPart,
    textures: *const GameModelTexture,
}

/// `GameWorldModel` of `game.h`.
#[repr(C)]
#[derive(Debug)]
pub struct GameWorldModel {
    id: u64,
    mesh: *const GameModelMesh,
    transform: [f32; 12],
    color: [f32; 4],
    occlude: u32,
    max_distance: f32,
    fade: f32,
}

/// `GameWorldModelList` of `game.h`.
#[repr(C)]
#[derive(Debug)]
pub struct GameWorldModelList {
    generation: u64,
    count: u32,
    models: *const GameWorldModel,
}

/// A mesh as `game.h` lays it out, over the `WorldMesh` it holds.
struct Mesh {
    c: Box<GameModelMesh>,
    _parts: Vec<GameModelPart>,
    _textures: Vec<GameModelTexture>,
    _held: Arc<WorldMesh>,
}

fn mesh_of(m: &Arc<WorldMesh>) -> Mesh {
    let md = &m.model;
    let parts: Vec<GameModelPart> = md
        .parts
        .iter()
        .map(|p| GameModelPart {
            first: p.first,
            count: p.count,
            color: p.color,
            texture: p.texture.and_then(|t| i32::try_from(t).ok()).unwrap_or(-1),
            alpha: match p.alpha {
                AlphaMode::Opaque => GAME_MODEL_OPAQUE,
                AlphaMode::Mask => GAME_MODEL_MASK,
                AlphaMode::Blend => GAME_MODEL_BLEND,
            },
            cutoff: p.cutoff,
        })
        .collect();
    let textures: Vec<GameModelTexture> = md
        .textures
        .iter()
        .map(|t| GameModelTexture { width: t.width, height: t.height, rgba: t.rgba.as_ptr() })
        .collect();
    let n = |x: usize| u32::try_from(x).unwrap_or(0);
    let c = Box::new(GameModelMesh {
        id: m.id,
        vertex_count: n(md.vertices.len()),
        index_count: n(md.indices.len()),
        part_count: n(parts.len()),
        texture_count: n(textures.len()),
        // (a Vertex is 8 floats, repr(C): position, normal, uv)
        vertices: md.vertices.as_ptr().cast::<f32>(),
        indices: md.indices.as_ptr(),
        parts: parts.as_ptr(),
        textures: textures.as_ptr(),
    });
    Mesh { c, _parts: parts, _textures: textures, _held: Arc::clone(m) }
}

const _: () = assert!(size_of::<Vertex>() == 32, "game.h's GameModelMesh: 8 floats a vertex");

struct Published {
    list: GameWorldList,
    models: GameWorldModelList,
    _draws: Vec<GameWorldDraw>,
    _held: Vec<WorldDraw>,
    _texts: Vec<CString>,
    _models: Vec<GameWorldModel>,
    _meshes: Vec<Mesh>,
}

// SAFETY: a published list is never written again; its pointers point into its own Vecs and the images' Arcs its
// shapes hold, which live as long as it.
unsafe impl Send for Published {}
// SAFETY: as Send.
unsafe impl Sync for Published {}

struct Lists {
    current: Arc<Published>,
    /// The list before `current`, only held: a pointer the renderer took from it stays valid one generation more.
    _before: Option<Arc<Published>>,
}

static LISTS: Mutex<Option<Lists>> = Mutex::new(None);

fn make(generation: u64, shapes: &[WorldDraw]) -> Arc<Published> {
    let held = shapes.to_vec();
    let mut texts = Vec::new();
    let mut draws = Vec::with_capacity(held.len());
    let mut models = Vec::new();
    let mut meshes: Vec<Mesh> = Vec::new();
    for d in &held {
        if let WorldDrawShape::Model { mesh, transform } = &d.shape {
            // (each mesh laid out once a list, however many shapes draw it)
            let k = match meshes.iter().position(|m| m.c.id == mesh.id) {
                Some(k) => k,
                None => {
                    meshes.push(mesh_of(mesh));
                    meshes.len() - 1
                }
            };
            models.push(GameWorldModel {
                id: d.id,
                mesh: &raw const *meshes[k].c,
                transform: *transform,
                color: d.color,
                occlude: u32::from(d.occlude),
                max_distance: d.max_distance,
                fade: d.fade,
            });
            continue;
        }
        let mut g = GameWorldDraw {
            id: d.id,
            shape: 0,
            occlude: u32::from(d.occlude),
            a: [0.0; 3],
            b: [0.0; 3],
            radius: 0.0,
            width: d.width,
            size: 0.0,
            max_distance: d.max_distance,
            fade: d.fade,
            color: d.color,
            background: [0.0; 4],
            pixels: 0,
            text: core::ptr::null(),
            image: core::ptr::null(),
            image_w: 0,
            image_h: 0,
            image_id: 0,
        };
        match &d.shape {
            WorldDrawShape::Line(a, b) => (g.shape, g.a, g.b) = (GAME_WORLD_LINE, *a, *b),
            WorldDrawShape::Box(a, b) => (g.shape, g.a, g.b) = (GAME_WORLD_BOX, *a, *b),
            WorldDrawShape::Circle { center, radius } => {
                (g.shape, g.a, g.radius) = (GAME_WORLD_CIRCLE, *center, *radius)
            }
            WorldDrawShape::Billboard { at, text, image, background, size, pixels } => {
                g.shape = GAME_WORLD_BILLBOARD;
                g.a = *at;
                g.background = *background;
                g.size = *size;
                g.pixels = i32::from(*pixels);
                if let Some(t) = text {
                    let c = CString::new(t.replace('\0', "")).unwrap_or_default();
                    g.text = c.as_ptr();
                    texts.push(c);
                }
                if let Some(img) = image {
                    (g.image, g.image_w, g.image_h, g.image_id) = (img.rgba.as_ptr(), img.width, img.height, img.id);
                }
            }
            WorldDrawShape::Model { .. } => continue, // (above)
        }
        draws.push(g);
    }
    let list = GameWorldList { generation, count: u32::try_from(draws.len()).unwrap_or(0), draws: draws.as_ptr() };
    let model_list =
        GameWorldModelList { generation, count: u32::try_from(models.len()).unwrap_or(0), models: models.as_ptr() };
    Arc::new(Published {
        list,
        models: model_list,
        _draws: draws,
        _held: held,
        _texts: texts,
        _models: models,
        _meshes: meshes,
    })
}

/// The shapes to draw from the next frame on (the gfx service, main thread).
pub fn publish(shapes: &[WorldDraw]) {
    let mut g = LISTS.lock().unwrap_or_else(PoisonError::into_inner);
    let generation = g.as_ref().map_or(1, |l| l.current.list.generation + 1);
    let new = make(generation, shapes);
    let before = g.take().map(|l| l.current);
    *g = Some(Lists { current: new, _before: before });
}

/// The world layer's shapes to draw this frame. Any thread; valid until the generation changes twice.
#[unsafe(no_mangle)]
pub extern "C" fn game_world_draws() -> *const GameWorldList {
    let mut g = LISTS.lock().unwrap_or_else(PoisonError::into_inner);
    let l = g.get_or_insert_with(|| Lists { current: make(0, &[]), _before: None });
    &raw const l.current.list
}

/// The world layer's models to draw this frame, the shapes' generation. Any thread; valid until the generation changes
/// twice.
#[unsafe(no_mangle)]
pub extern "C" fn game_world_models() -> *const GameWorldModelList {
    let mut g = LISTS.lock().unwrap_or_else(PoisonError::into_inner);
    let l = g.get_or_insert_with(|| Lists { current: make(0, &[]), _before: None });
    &raw const l.current.models
}

/// The gfx service's sink of the world layer.
#[derive(Debug, Default, Clone, Copy)]
pub struct Sink;

impl WorldSink for Sink {
    fn publish(&self, shapes: &[WorldDraw]) {
        publish(shapes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The layout `game.h`'s `GameWorldDraw` has on a 64-bit target, which the renderer's fixture checks too
    /// (`tests/test_gfx_world.py`).
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn a_draw_is_laid_out_as_game_h_says() {
        use core::mem::{offset_of, size_of};
        assert_eq!(size_of::<GameWorldDraw>(), 128);
        assert_eq!(offset_of!(GameWorldDraw, a), 16);
        assert_eq!(offset_of!(GameWorldDraw, color), 60);
        assert_eq!(offset_of!(GameWorldDraw, pixels), 92);
        assert_eq!(offset_of!(GameWorldDraw, text), 96);
        assert_eq!(offset_of!(GameWorldDraw, image_id), 120);
        assert_eq!(size_of::<GameWorldList>(), 24);
        assert_eq!(size_of::<GameModelPart>(), 36);
        assert_eq!(size_of::<GameModelTexture>(), 16);
        assert_eq!(size_of::<GameModelMesh>(), 56);
        assert_eq!(offset_of!(GameModelMesh, vertices), 24);
        assert_eq!(size_of::<GameWorldModel>(), 96);
        assert_eq!(offset_of!(GameWorldModel, transform), 16);
        assert_eq!(offset_of!(GameWorldModel, color), 64);
        assert_eq!(offset_of!(GameWorldModel, occlude), 80);
        assert_eq!(size_of::<GameWorldModelList>(), 24);
    }

    /// A model reaches its own list, its mesh laid out once however many shapes draw it, with its parts' colours,
    /// textures and alpha; the shapes' list does not have it.
    #[test]
    fn models_reach_their_own_list_each_mesh_once() {
        use content::assets::gltf::{Model, Part};
        let model = Model {
            vertices: vec![Vertex::default(); 3],
            indices: vec![0, 1, 2],
            parts: vec![Part {
                first: 0,
                count: 3,
                color: [1.0, 0.5, 0.0, 1.0],
                texture: Some(0),
                alpha: AlphaMode::Blend,
                cutoff: 0.5,
            }],
            textures: vec![content::assets::png::Image { width: 1, height: 1, rgba: vec![255, 0, 0, 255] }],
            ..Model::default()
        };
        let mesh = Arc::new(WorldMesh { id: 77, model, charge: None });
        let shape = |id: u64| WorldDraw {
            id,
            shape: WorldDrawShape::Model { mesh: Arc::clone(&mesh), transform: [1.0; 12] },
            color: [1.0; 4],
            width: 2.0,
            occlude: 1,
            max_distance: 60.0,
            fade: 12.0,
        };
        let p = make(5, &[shape(1), shape(2)]);
        assert_eq!((p.list.count, p.models.count, p.models.generation), (0, 2, 5));
        assert_eq!(p._meshes.len(), 1, "one mesh for both");
        assert_eq!(p._models[0].mesh, p._models[1].mesh);
        let m = &*p._meshes[0].c;
        assert_eq!((m.id, m.vertex_count, m.index_count, m.part_count, m.texture_count), (77, 3, 3, 1, 1));
        let part = &p._meshes[0]._parts[0];
        assert_eq!((part.texture, part.alpha, part.color), (0, GAME_MODEL_BLEND, [1.0, 0.5, 0.0, 1.0]));
        assert_eq!(p._models[1].occlude, 1);
    }

    /// A billboard's image reaches the list with its pixels and the id the renderer keeps its texture by.
    #[test]
    fn a_billboards_image_reaches_the_list_with_its_id() {
        let rgba: std::sync::Arc<[u8]> = vec![255u8; 2 * 3 * 4].into();
        let shapes = [WorldDraw {
            id: 9,
            shape: WorldDrawShape::Billboard {
                at: [1.0, 2.0, 3.0],
                text: None,
                image: Some(api::services::host::WorldImage { id: 42, rgba: rgba.clone(), width: 2, height: 3 }),
                background: [0.0; 4],
                size: 0.5,
                pixels: false,
            },
            color: [1.0; 4],
            width: 1.0,
            occlude: 0,
            max_distance: 60.0,
            fade: 12.0,
        }];
        let p = make(1, &shapes);
        let d = &p._draws[0];
        assert_eq!((d.shape, d.image_id, d.image_w, d.image_h), (GAME_WORLD_BILLBOARD, 42, 2, 3));
        assert_eq!(d.image, rgba.as_ptr(), "the list holds the image's own pixels");
        assert!(d.text.is_null());
    }

    #[test]
    fn a_billboards_text_and_a_circles_radius_reach_the_list() {
        let shapes = [
            WorldDraw {
                id: 1,
                shape: WorldDrawShape::Circle { center: [1.0, 2.0, 3.0], radius: 4.0 },
                color: [1.0; 4],
                width: 2.0,
                occlude: 1,
                max_distance: 0.0,
                fade: 0.0,
            },
            WorldDraw {
                id: 2,
                shape: WorldDrawShape::Billboard {
                    at: [0.0; 3],
                    text: Some("hi".into()),
                    image: None,
                    background: [0.0; 4],
                    size: 1.0,
                    pixels: true,
                },
                color: [1.0; 4],
                width: 1.0,
                occlude: 2,
                max_distance: 50.0,
                fade: 10.0,
            },
        ];
        let p = make(3, &shapes);
        assert_eq!(p.list.count, 2);
        assert_eq!(p._draws[0].shape, GAME_WORLD_CIRCLE);
        assert!((p._draws[0].radius - 4.0).abs() < f32::EPSILON);
        // SAFETY: test: the published list owns its text.
        assert_eq!(unsafe { core::ffi::CStr::from_ptr(p._draws[1].text) }.to_str().unwrap(), "hi");
        assert_eq!(p._draws[1].pixels, 1);
    }
}
