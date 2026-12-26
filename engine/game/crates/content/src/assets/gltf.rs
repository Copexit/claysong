//! A mod's glTF 2.0 model (`.glb`, or `.gltf` with its `.bin` and images beside it) read into one static mesh the
//! world layer draws (`claysong/gfx`'s `model`, the spec's 10.1): every triangle of the default scene, each node's
//! transform applied, with its base colour (the material's factor and its PNG texture).
//!
//! The file is untrusted input: every offset, stride, count and index is checked before it is used, with checked
//! arithmetic, and every size is capped ([`Limits`]); nothing here panics on any input. What is read:
//!
//! - a binary `.glb` (its JSON chunk and its one BIN chunk) or a `.gltf` (JSON), whose buffers and images are the
//!   GLB's BIN chunk, a `data:` URI in base64, or a file beside it (the caller's `external` reads it, inside the mod's
//!   folder);
//! - the scene `scene` names (else the first; with none, every node that is no node's child), its nodes' `matrix` or
//!   translation, rotation and scale, down the hierarchy (a node met twice is refused: no cycle);
//! - each mesh's primitives drawn as triangles (`mode` 4; points, lines, strips and fans are left out), `POSITION`
//!   (floats), `NORMAL` (floats; a primitive without them gets each triangle's own), the base colour texture's
//!   `TEXCOORD_n` (floats, or normalised bytes or shorts), and `indices` (bytes, shorts or ints);
//! - each material's `pbrMetallicRoughness.baseColorFactor` and `baseColorTexture` (a PNG; a JPEG is refused, saying
//!   so), `alphaMode` and `alphaCutoff`.
//!
//! Not read: skins, animations and morph targets (the model is drawn in its rest pose), the other PBR inputs
//! (metallic, roughness, normal, occlusion, emissive), vertex colours, samplers (the renderer repeats and filters
//! linearly), cameras and lights. A file that requires an extension (`extensionsRequired`) or has a sparse accessor
//! is refused: what it means cannot be drawn without it.

use std::collections::HashMap;

use serde_json::Value;

use super::png;

/// The caps a model is read within.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Bytes of every buffer and image file together (the `.glb` itself, `.bin` files, images).
    pub file_bytes: usize,
    /// Triangles the model comes to.
    pub triangles: usize,
    /// Vertices it comes to.
    pub vertices: usize,
    /// Distinct textures.
    pub textures: usize,
    /// A texture's side, in pixels.
    pub side: u32,
    /// Nodes walked (each mesh placement one).
    pub nodes: usize,
    /// Its parts (primitives drawn).
    pub parts: usize,
    /// What it holds once read: [`Model::bytes`].
    pub bytes: usize,
}

impl Default for Limits {
    /// The world layer's: the spec's 200,000 triangles and 64 MB a mod.
    fn default() -> Self {
        Self {
            file_bytes: 64 << 20,
            triangles: 200_000,
            vertices: 600_000,
            textures: 16,
            side: 2048,
            nodes: 4096,
            parts: 1024,
            bytes: 64 << 20,
        }
    }
}

/// One vertex: its position (metres), its normal (unit length), its texture coordinate.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[repr(C)]
pub struct Vertex {
    /// Where, in the model's space with its nodes' transforms applied.
    pub position: [f32; 3],
    /// Its normal, unit length.
    pub normal: [f32; 3],
    /// Its base colour texture's coordinate (0, 0 its top left).
    pub uv: [f32; 2],
}

/// How a part's alpha is taken (glTF's `alphaMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AlphaMode {
    /// Opaque: alpha is ignored.
    #[default]
    Opaque,
    /// Drawn where alpha is at least the cutoff, not drawn elsewhere.
    Mask,
    /// Blended over what is behind it.
    Blend,
}

/// A run of the model's triangles with one material.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Part {
    /// Its first index in [`Model::indices`] (a multiple of 3).
    pub first: u32,
    /// Its indices (a multiple of 3).
    pub count: u32,
    /// Its base colour factor, linear RGBA 0 to 1.
    pub color: [f32; 4],
    /// Its base colour texture: an index into [`Model::textures`].
    pub texture: Option<u32>,
    /// How its alpha is taken.
    pub alpha: AlphaMode,
    /// [`AlphaMode::Mask`]'s cutoff.
    pub cutoff: f32,
}

/// A model read whole: its vertices, its triangles by part, its textures.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Model {
    /// Its vertices.
    pub vertices: Vec<Vertex>,
    /// Its triangles, three indices into `vertices` each, counter-clockwise from the front.
    pub indices: Vec<u32>,
    /// Its parts, in the file's order.
    pub parts: Vec<Part>,
    /// Its base colour textures, RGBA8 in sRGB.
    pub textures: Vec<png::Image>,
    /// The least corner of its bounds (0 for a model with no triangle).
    pub min: [f32; 3],
    /// The greatest corner.
    pub max: [f32; 3],
    /// Primitives left out (not triangles).
    pub skipped: usize,
}

impl Model {
    /// Its triangles.
    #[must_use]
    pub fn triangles(&self) -> usize {
        self.indices.len() / 3
    }

    /// The bytes it holds: its vertices, indices and textures' pixels.
    #[must_use]
    pub fn bytes(&self) -> usize {
        let tex: usize = self.textures.iter().map(|t| t.rgba.len()).sum();
        self.vertices.len() * size_of::<Vertex>() + self.indices.len() * 4 + tex
    }
}

/// What reads a file a URI names: its path relative to the model's folder, and the bytes it may have at most.
pub type External<'f> = dyn FnMut(&str, usize) -> Result<Vec<u8>, String> + 'f;

/// Why a model cannot be read: what is wrong, in words for the mod's author.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct GltfError(pub String);

fn err<T>(why: impl Into<String>) -> Result<T, GltfError> {
    Err(GltfError(why.into()))
}

/// The model of a `.glb` or `.gltf` file's bytes. `external` reads a file a URI names (relative to the model's own
/// folder, as written in the file, percent-escapes decoded), at most the bytes it is given; it is the caller's to keep
/// it inside the mod's folder.
///
/// # Errors
/// What is wrong with the file, or a cap it is over.
pub fn read(data: &[u8], external: &mut External<'_>, limits: &Limits) -> Result<Model, GltfError> {
    if data.len() > limits.file_bytes {
        return err(format!("{} bytes: a model is at most {} with its files", data.len(), limits.file_bytes));
    }
    let (json, bin) = if data.starts_with(b"glTF") { glb(data)? } else { (data, None) };
    let doc: Value = serde_json::from_slice(json).map_err(|e| GltfError(format!("not glTF: its JSON: {e}")))?;
    let mut r = Reader { doc: &doc, limits, files: data.len(), buffers: Vec::new(), images: HashMap::new() };
    r.check_asset()?;
    r.load_buffers(bin, external)?;
    r.model(external)
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// A GLB's JSON chunk and its BIN chunk (`mod anim` reads a glTF's animations with it too).
///
/// # Errors
/// A header or chunk that is not a GLB's.
pub fn glb(data: &[u8]) -> Result<(&[u8], Option<&[u8]>), GltfError> {
    const JSON: u32 = 0x4E4F_534A;
    const BIN: u32 = 0x004E_4942;
    let (Some(version), Some(length)) = (le32(data, 4), le32(data, 8)) else {
        return err("a GLB shorter than its header");
    };
    if version != 2 {
        return err(format!("a GLB of version {version}: only glTF 2.0 is read"));
    }
    let length = usize::try_from(length).unwrap_or(usize::MAX);
    let Some(data) = data.get(..length) else { return err("a GLB shorter than its header says") };
    let mut at = 12usize;
    let (mut json, mut bin) = (None, None);
    while at < data.len() {
        let (Some(len), Some(ty)) = (le32(data, at), le32(data, at + 4)) else {
            return err("a GLB chunk's header runs past the file");
        };
        let start = at + 8;
        let Some(body) = usize::try_from(len).ok().and_then(|l| data.get(start..start.checked_add(l)?)) else {
            return err("a GLB chunk runs past the file");
        };
        match ty {
            JSON if json.is_none() && at == 12 => json = Some(body),
            BIN if bin.is_none() && json.is_some() => bin = Some(body),
            JSON | BIN => return err("a GLB's chunks are its JSON first, then at most one BIN"),
            _ => {} // (an unknown chunk: skipped, as the format says)
        }
        // (chunks are 4-byte aligned)
        at = start + body.len().next_multiple_of(4);
    }
    match json {
        Some(j) => Ok((j, bin)),
        None => err("a GLB with no JSON chunk"),
    }
}

/// `data:<mime>;base64,<data>`'s bytes, at most about `cap`.
///
/// # Errors
/// A URI that is not base64 data, or over `cap`.
pub fn data_uri(uri: &str, cap: usize) -> Result<Vec<u8>, GltfError> {
    let Some((head, body)) = uri.split_once(',') else { return err("a data: URI without its data") };
    if !head.ends_with(";base64") {
        return err("a data: URI that is not base64");
    }
    if body.len() / 4 * 3 > cap {
        return err(format!("a data: URI over the {cap} bytes the model has left"));
    }
    base64(body).ok_or_else(|| GltfError("a data: URI that is not base64".into()))
}

fn base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes().take_while(|c| *c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        acc = (acc << 6 | u32::from(v)) & 0xFF_FFFF;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits & 0xFF) as u8);
        }
    }
    Some(out)
}

/// A relative URI with its percent-escapes decoded.
///
/// # Errors
/// A bad `%`-escape, or bytes that are not UTF-8.
pub fn unescape(uri: &str) -> Result<String, GltfError> {
    let b = uri.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while let Some(&c) = b.get(i) {
        if c == b'%' {
            let hex = b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok());
            let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) else {
                return err("a URI with a bad %-escape");
            };
            out.push(v);
            i += 3;
        } else {
            out.push(c);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| GltfError("a URI that is not UTF-8".into()))
}

/// An index field of an object: a whole number, not negative.
fn index(v: &Value, key: &str) -> Result<Option<usize>, GltfError> {
    match v.get(key) {
        None => Ok(None),
        Some(x) => match x.as_u64().and_then(|n| usize::try_from(n).ok()) {
            Some(n) => Ok(Some(n)),
            None => err(format!("{key} is not an index")),
        },
    }
}

fn floats<const N: usize>(v: &Value, key: &str) -> Result<Option<[f32; N]>, GltfError> {
    let Some(x) = v.get(key) else { return Ok(None) };
    let bad = || GltfError(format!("{key} is not {N} numbers"));
    let a = x.as_array().filter(|a| a.len() == N).ok_or_else(bad)?;
    let mut out = [0f32; N];
    for (o, e) in out.iter_mut().zip(a) {
        let f = e.as_f64().ok_or_else(bad)? as f32;
        if !f.is_finite() {
            return Err(bad());
        }
        *o = f;
    }
    Ok(Some(out))
}

/// A column-major 4x4.
type Mat4 = [f32; 16];
const IDENTITY: Mat4 = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

fn mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut o = [0f32; 16];
    for c in 0..4 {
        for r in 0..4 {
            o[c * 4 + r] = (0..4).map(|k| a[k * 4 + r] * b[c * 4 + k]).sum();
        }
    }
    o
}

/// A node's own transform: its `matrix`, or its translation, rotation (a unit quaternion) and scale.
fn local(node: &Value) -> Result<Mat4, GltfError> {
    if let Some(m) = floats::<16>(node, "matrix")? {
        return Ok(m);
    }
    let t = floats::<3>(node, "translation")?.unwrap_or([0.0; 3]);
    let [x, y, z, w] = floats::<4>(node, "rotation")?.unwrap_or([0.0, 0.0, 0.0, 1.0]);
    let s = floats::<3>(node, "scale")?.unwrap_or([1.0; 3]);
    let n = (x * x + y * y + z * z + w * w).sqrt();
    let (x, y, z, w) = if n > 1e-6 { (x / n, y / n, z / n, w / n) } else { (0.0, 0.0, 0.0, 1.0) };
    let r = [
        1.0 - 2.0 * (y * y + z * z),
        2.0 * (x * y + z * w),
        2.0 * (x * z - y * w),
        2.0 * (x * y - z * w),
        1.0 - 2.0 * (x * x + z * z),
        2.0 * (y * z + x * w),
        2.0 * (x * z + y * w),
        2.0 * (y * z - x * w),
        1.0 - 2.0 * (x * x + y * y),
    ];
    Ok([
        r[0] * s[0],
        r[1] * s[0],
        r[2] * s[0],
        0.0,
        r[3] * s[1],
        r[4] * s[1],
        r[5] * s[1],
        0.0,
        r[6] * s[2],
        r[7] * s[2],
        r[8] * s[2],
        0.0,
        t[0],
        t[1],
        t[2],
        1.0,
    ])
}

fn det3(m: &Mat4) -> f32 {
    m[0] * (m[5] * m[10] - m[9] * m[6]) - m[4] * (m[1] * m[10] - m[9] * m[2]) + m[8] * (m[1] * m[6] - m[5] * m[2])
}

/// The normals' matrix: the inverse transpose of the upper 3x3 (column-major 3x3), up to a scale.
fn normal_matrix(m: &Mat4) -> [f32; 9] {
    // (the cofactor matrix is the inverse transpose times the determinant: its scale is taken out by normalising)
    let a = |c: usize, r: usize| m[c * 4 + r];
    let cof = |c0: usize, c1: usize, r0: usize, r1: usize| a(c0, r0) * a(c1, r1) - a(c1, r0) * a(c0, r1);
    let s = if det3(m) < 0.0 { -1.0 } else { 1.0 };
    [
        s * cof(1, 2, 1, 2),
        -s * cof(1, 2, 0, 2),
        s * cof(1, 2, 0, 1),
        -s * cof(0, 2, 1, 2),
        s * cof(0, 2, 0, 2),
        -s * cof(0, 2, 0, 1),
        s * cof(0, 1, 1, 2),
        -s * cof(0, 1, 0, 2),
        s * cof(0, 1, 0, 1),
    ]
}

fn normalize(v: [f32; 3]) -> Option<[f32; 3]> {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    (n > 1e-12 && n.is_finite()).then(|| [v[0] / n, v[1] / n, v[2] / n])
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

struct Reader<'a> {
    doc: &'a Value,
    limits: &'a Limits,
    /// Bytes of files read so far.
    files: usize,
    buffers: Vec<Vec<u8>>,
    /// Images decoded, by their index in `images`: their index in the model's textures.
    images: HashMap<usize, u32>,
}

/// An accessor's component type.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Comp {
    I8,
    U8,
    I16,
    U16,
    U32,
    F32,
}

impl Comp {
    fn of(code: u64) -> Option<Self> {
        Some(match code {
            5120 => Comp::I8,
            5121 => Comp::U8,
            5122 => Comp::I16,
            5123 => Comp::U16,
            5125 => Comp::U32,
            5126 => Comp::F32,
            _ => return None,
        })
    }

    fn size(self) -> usize {
        match self {
            Comp::I8 | Comp::U8 => 1,
            Comp::I16 | Comp::U16 => 2,
            Comp::U32 | Comp::F32 => 4,
        }
    }
}

/// An accessor's elements, located and checked.
struct Elements<'b> {
    bytes: &'b [u8],
    comp: Comp,
    normalized: bool,
    count: usize,
    stride: usize,
}

impl Elements<'_> {
    /// Component `k` of element `i` as a float (normalised integers to 0..1 or -1..1, others as they are).
    fn get(&self, i: usize, k: usize) -> f32 {
        // (located by `accessor`: every element's every component is inside `bytes`; a miss reads 0, never panics)
        let at = i * self.stride + k * self.comp.size();
        let b = |n: usize| self.bytes.get(at + n).copied().unwrap_or(0);
        match self.comp {
            Comp::F32 => f32::from_le_bytes([b(0), b(1), b(2), b(3)]),
            Comp::U32 => u32::from_le_bytes([b(0), b(1), b(2), b(3)]) as f32,
            Comp::U16 => {
                let v = f32::from(u16::from_le_bytes([b(0), b(1)]));
                if self.normalized { v / 65535.0 } else { v }
            }
            Comp::I16 => {
                let v = f32::from(i16::from_le_bytes([b(0), b(1)]));
                if self.normalized { (v / 32767.0).max(-1.0) } else { v }
            }
            Comp::U8 => {
                let v = f32::from(b(0));
                if self.normalized { v / 255.0 } else { v }
            }
            Comp::I8 => {
                let v = f32::from(b(0) as i8);
                if self.normalized { (v / 127.0).max(-1.0) } else { v }
            }
        }
    }

    /// Element `i` as an index (an integer accessor's).
    fn index(&self, i: usize) -> u32 {
        let at = i * self.stride;
        let b = |n: usize| self.bytes.get(at + n).copied().unwrap_or(0);
        match self.comp {
            Comp::U8 => u32::from(b(0)),
            Comp::U16 => u32::from(u16::from_le_bytes([b(0), b(1)])),
            _ => u32::from_le_bytes([b(0), b(1), b(2), b(3)]),
        }
    }
}

impl<'a> Reader<'a> {
    fn list(&self, key: &str) -> &'a [Value] {
        self.doc.get(key).and_then(Value::as_array).map_or(&[], Vec::as_slice)
    }

    fn item(&self, key: &str, i: usize) -> Result<&'a Value, GltfError> {
        self.list(key).get(i).ok_or_else(|| GltfError(format!("{key}[{i}]: there is none")))
    }

    fn check_asset(&self) -> Result<(), GltfError> {
        let version = self.doc.get("asset").and_then(|a| a.get("version")).and_then(Value::as_str);
        match version {
            Some(v) if v.starts_with("2.") => {}
            Some(v) => return err(format!("glTF {}: only glTF 2.0 is read", v.chars().take(16).collect::<String>())),
            None => return err("not glTF: no asset.version"),
        }
        if let Some(req) = self.doc.get("extensionsRequired").and_then(Value::as_array)
            && !req.is_empty()
        {
            let names: Vec<String> =
                req.iter().take(8).map(|e| e.as_str().unwrap_or("?").chars().take(64).collect()).collect();
            return err(format!("it requires extensions this reader does not have ({})", names.join(", ")));
        }
        Ok(())
    }

    /// A file a URI names, counted against the caps.
    fn file(&mut self, uri: &str, external: &mut External<'_>) -> Result<Vec<u8>, GltfError> {
        let left = self.limits.file_bytes.saturating_sub(self.files);
        let bytes = if uri.starts_with("data:") {
            data_uri(uri, left)?
        } else {
            let rel = unescape(uri)?;
            external(&rel, left)
                .map_err(|why| GltfError(format!("{}: {why}", rel.chars().take(200).collect::<String>())))?
        };
        if bytes.len() > left {
            return err(format!("its files come to more than the {} bytes a model may have", self.limits.file_bytes));
        }
        self.files += bytes.len();
        Ok(bytes)
    }

    fn load_buffers(&mut self, bin: Option<&[u8]>, external: &mut External<'_>) -> Result<(), GltfError> {
        for (i, b) in self.list("buffers").iter().enumerate() {
            let Some(len) = index(b, "byteLength")? else { return err(format!("buffers[{i}] has no byteLength")) };
            let bytes = match b.get("uri") {
                None => match bin {
                    Some(bin) if i == 0 => bin.to_vec(),
                    _ => return err(format!("buffers[{i}] has no uri and is not the GLB's BIN chunk")),
                },
                Some(u) => {
                    let u = u.as_str().ok_or_else(|| GltfError(format!("buffers[{i}].uri is not a string")))?;
                    self.file(u, external)?
                }
            };
            if bytes.len() < len {
                return err(format!("buffers[{i}]: {} bytes, fewer than its byteLength {len}", bytes.len()));
            }
            self.buffers.push(bytes);
        }
        Ok(())
    }

    /// A buffer view's bytes and its stride (0: none given).
    fn view(&self, i: usize) -> Result<(&[u8], usize), GltfError> {
        let v = self.item("bufferViews", i)?;
        let Some(b) = index(v, "buffer")? else { return err(format!("bufferViews[{i}] has no buffer")) };
        let buf = self.buffers.get(b).ok_or_else(|| GltfError(format!("bufferViews[{i}]: no buffers[{b}]")))?;
        let off = index(v, "byteOffset")?.unwrap_or(0);
        let Some(len) = index(v, "byteLength")? else { return err(format!("bufferViews[{i}] has no byteLength")) };
        let bytes = off
            .checked_add(len)
            .and_then(|end| buf.get(off..end))
            .ok_or_else(|| GltfError(format!("bufferViews[{i}] runs past its buffer")))?;
        let stride = index(v, "byteStride")?.unwrap_or(0);
        if stride != 0 && !(4..=252).contains(&stride) {
            return err(format!("bufferViews[{i}]: a byteStride of {stride}"));
        }
        Ok((bytes, stride))
    }

    /// Accessor `i`, its type one of `comps` components (1 to 4), its component type one of `types`.
    fn accessor(&self, i: usize, comps: usize, types: &[Comp]) -> Result<Elements<'_>, GltfError> {
        let a = self.item("accessors", i)?;
        let what = |s: &str| GltfError(format!("accessors[{i}]: {s}"));
        if a.get("sparse").is_some() {
            return Err(what("a sparse accessor (not read)"));
        }
        let comp = a
            .get("componentType")
            .and_then(Value::as_u64)
            .and_then(Comp::of)
            .ok_or_else(|| what("no componentType"))?;
        if !types.contains(&comp) {
            return Err(what("a component type this attribute cannot have"));
        }
        let ty = a.get("type").and_then(Value::as_str).unwrap_or("");
        let n = match ty {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            _ => 0,
        };
        if n != comps {
            return Err(what(&format!("of type {:.8}, not the {comps} components wanted", ty)));
        }
        let count = index(a, "count")?.ok_or_else(|| what("no count"))?;
        let normalized = a.get("normalized").and_then(Value::as_bool).unwrap_or(false);
        let elem = comp.size() * comps;
        let Some(view) = index(a, "bufferView")? else {
            return Err(what("no bufferView (an accessor of zeros: not read)"));
        };
        let (bytes, stride) = self.view(view)?;
        let stride = if stride == 0 { elem } else { stride };
        if stride < elem {
            return Err(what("a stride shorter than its element"));
        }
        let off = index(a, "byteOffset")?.unwrap_or(0);
        if !off.is_multiple_of(comp.size()) {
            return Err(what("a byteOffset not aligned to its component"));
        }
        // (the last element's end: off + stride * (count - 1) + elem, inside the view)
        let end = match count.checked_sub(1) {
            None => off,
            Some(last) => stride
                .checked_mul(last)
                .and_then(|s| s.checked_add(off))
                .and_then(|s| s.checked_add(elem))
                .ok_or_else(|| what("too large"))?,
        };
        let bytes = bytes.get(off..end).ok_or_else(|| what("runs past its buffer view"))?;
        Ok(Elements { bytes, comp, normalized, count, stride })
    }

    /// The model's texture of a glTF texture index: its image decoded once.
    fn texture(&mut self, t: usize, external: &mut External<'_>, model: &mut Model) -> Result<Option<u32>, GltfError> {
        let tex = self.item("textures", t)?;
        let Some(src) = index(tex, "source")? else { return Ok(None) };
        if let Some(&k) = self.images.get(&src) {
            return Ok(Some(k));
        }
        if model.textures.len() >= self.limits.textures {
            return err(format!("more than {} textures", self.limits.textures));
        }
        let img = self.item("images", src)?;
        let bytes = match (img.get("uri").and_then(Value::as_str), index(img, "bufferView")?) {
            (Some(u), _) => self.file(u, external)?,
            (None, Some(v)) => self.view(v)?.0.to_vec(),
            (None, None) => return err(format!("images[{src}] has neither a uri nor a bufferView")),
        };
        if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) || img.get("mimeType").and_then(Value::as_str) == Some("image/jpeg") {
            return err(format!("images[{src}] is a JPEG: save the model's textures as PNG"));
        }
        let decoded =
            png::decode_rgba(&bytes, self.limits.side).map_err(|e| GltfError(format!("images[{src}]: {e}")))?;
        let k = u32::try_from(model.textures.len()).unwrap_or(u32::MAX);
        model.textures.push(decoded);
        if model.bytes() > self.limits.bytes {
            return err(format!("more than {} bytes once read", self.limits.bytes));
        }
        self.images.insert(src, k);
        Ok(Some(k))
    }

    /// The roots of the scene drawn.
    fn roots(&self) -> Result<Vec<usize>, GltfError> {
        let scenes = self.list("scenes");
        if scenes.is_empty() {
            // (no scene: every node that is no node's child)
            let mut child = vec![false; self.list("nodes").len()];
            for n in self.list("nodes") {
                for c in n.get("children").and_then(Value::as_array).map_or(&[][..], Vec::as_slice) {
                    if let Some(c) = c.as_u64().and_then(|c| usize::try_from(c).ok()).and_then(|c| child.get_mut(c)) {
                        *c = true;
                    }
                }
            }
            return Ok(child.iter().enumerate().filter(|(_, c)| !**c).map(|(i, _)| i).collect());
        }
        let s = index(self.doc, "scene")?.unwrap_or(0);
        let scene = scenes.get(s).ok_or_else(|| GltfError(format!("scene {s}: there is none")))?;
        let mut out = Vec::new();
        for n in scene.get("nodes").and_then(Value::as_array).map_or(&[][..], Vec::as_slice) {
            out.push(
                n.as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or_else(|| GltfError("a scene's node is not an index".into()))?,
            );
        }
        Ok(out)
    }

    fn model(&mut self, external: &mut External<'_>) -> Result<Model, GltfError> {
        let mut model = Model::default();
        let nodes = self.list("nodes");
        let mut seen = vec![false; nodes.len()];
        let mut stack: Vec<(usize, Mat4)> = self.roots()?.into_iter().rev().map(|n| (n, IDENTITY)).collect();
        let mut walked = 0usize;
        while let Some((n, parent)) = stack.pop() {
            let node = nodes.get(n).ok_or_else(|| GltfError(format!("nodes[{n}]: there is none")))?;
            match seen.get_mut(n) {
                Some(s) if !*s => *s = true,
                _ => return err(format!("nodes[{n}] is met twice (a node has one parent, and no cycle)")),
            }
            walked += 1;
            if walked > self.limits.nodes {
                return err(format!("more than {} nodes", self.limits.nodes));
            }
            let m = mul(&parent, &local(node)?);
            if let Some(mesh) = index(node, "mesh")? {
                self.mesh(mesh, &m, external, &mut model)?;
            }
            let children = node.get("children").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
            for c in children.iter().rev() {
                let c = c
                    .as_u64()
                    .and_then(|c| usize::try_from(c).ok())
                    .ok_or_else(|| GltfError(format!("nodes[{n}]: a child that is not an index")))?;
                stack.push((c, m));
            }
        }
        if !model.vertices.is_empty() {
            let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            for v in &model.vertices {
                for ((l, h), p) in lo.iter_mut().zip(&mut hi).zip(v.position) {
                    *l = l.min(p);
                    *h = h.max(p);
                }
            }
            (model.min, model.max) = (lo, hi);
        }
        Ok(model)
    }

    /// Mesh `i`'s triangles at the transform `m`, added to the model.
    #[allow(clippy::too_many_lines)]
    fn mesh(&mut self, i: usize, m: &Mat4, external: &mut External<'_>, model: &mut Model) -> Result<(), GltfError> {
        let mesh = self.item("meshes", i)?;
        let nm = normal_matrix(m);
        let flip = det3(m) < 0.0;
        let prims = mesh.get("primitives").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
        for (p, prim) in prims.iter().enumerate() {
            let at = |s: &str| GltfError(format!("meshes[{i}].primitives[{p}]: {s}"));
            if index(prim, "mode")?.unwrap_or(4) != 4 {
                model.skipped += 1;
                continue;
            }
            let attrs = prim.get("attributes").ok_or_else(|| at("no attributes"))?;
            let pos = index(attrs, "POSITION")?.ok_or_else(|| at("no POSITION"))?;
            // (the material: its base colour, texture and alpha)
            let mut part =
                Part { first: 0, count: 0, color: [1.0; 4], texture: None, alpha: AlphaMode::Opaque, cutoff: 0.5 };
            let mut uv_set = 0usize;
            if let Some(mi) = index(prim, "material")? {
                let mat = self.item("materials", mi)?;
                if let Some(pbr) = mat.get("pbrMetallicRoughness") {
                    if let Some(c) = floats::<4>(pbr, "baseColorFactor")? {
                        part.color = c.map(|v| v.clamp(0.0, 1.0));
                    }
                    if let Some(t) = pbr.get("baseColorTexture") {
                        let Some(ti) = index(t, "index")? else { return Err(at("a baseColorTexture with no index")) };
                        uv_set = index(t, "texCoord")?.unwrap_or(0);
                        part.texture = self.texture(ti, external, model)?;
                    }
                }
                part.alpha = match mat.get("alphaMode").and_then(Value::as_str) {
                    None | Some("OPAQUE") => AlphaMode::Opaque,
                    Some("MASK") => AlphaMode::Mask,
                    Some("BLEND") => AlphaMode::Blend,
                    Some(_) => return Err(at("an alphaMode that is not OPAQUE, MASK or BLEND")),
                };
                if let Some(c) = mat.get("alphaCutoff") {
                    part.cutoff =
                        c.as_f64().filter(|c| c.is_finite() && *c >= 0.0).ok_or_else(|| at("a bad alphaCutoff"))?
                            as f32;
                }
            }
            let positions = self.accessor(pos, 3, &[Comp::F32])?;
            let n = positions.count;
            let normals = match index(attrs, "NORMAL")? {
                Some(a) => Some(self.accessor(a, 3, &[Comp::F32])?),
                None => None,
            };
            let uvs = match (part.texture, index(attrs, &format!("TEXCOORD_{uv_set}"))?) {
                (Some(_), Some(a)) => Some(self.accessor(a, 2, &[Comp::F32, Comp::U8, Comp::U16])?),
                (Some(_), None) => return Err(at(&format!("a texture with no TEXCOORD_{uv_set}"))),
                (None, _) => None,
            };
            for e in normals.iter().chain(uvs.iter()) {
                if e.count != n {
                    return Err(at("attributes of different counts"));
                }
                if e.comp != Comp::F32 && !e.normalized {
                    return Err(at("texture coordinates of integers that are not normalized"));
                }
            }
            // (its triangles counted before any is read: over the cap, refused, never cut short)
            let indices = match index(prim, "indices")? {
                Some(a) => Some(self.accessor(a, 1, &[Comp::U8, Comp::U16, Comp::U32])?),
                None => None,
            };
            let count = indices.as_ref().map_or(n, |e| e.count);
            if model.triangles().saturating_add(count / 3) > self.limits.triangles {
                return err(format!("more than {} triangles", self.limits.triangles));
            }
            let mut tri: Vec<u32> = match &indices {
                Some(e) => {
                    let mut out = Vec::with_capacity(count);
                    for k in 0..count {
                        let ix = e.index(k);
                        if usize::try_from(ix).ok().is_none_or(|ix| ix >= n) {
                            return Err(at(&format!("an index {ix} past its {n} vertices")));
                        }
                        out.push(ix);
                    }
                    out
                }
                None => (0..u32::try_from(count).map_err(|_| at("too many vertices"))?).collect(),
            };
            tri.truncate(tri.len() - tri.len() % 3);
            if model.parts.len() >= self.limits.parts {
                return err(format!("more than {} parts (primitives)", self.limits.parts));
            }
            // (its vertices, at the node's transform; without normals, a triangle's own: its vertices apart)
            let base = model.vertices.len();
            let vertex = |k: usize| -> Vertex {
                let p = [positions.get(k, 0), positions.get(k, 1), positions.get(k, 2)];
                let mut v = Vertex::default();
                for r in 0..3 {
                    v.position[r] = m[r] * p[0] + m[4 + r] * p[1] + m[8 + r] * p[2] + m[12 + r];
                }
                if let Some(nr) = &normals {
                    let q = [nr.get(k, 0), nr.get(k, 1), nr.get(k, 2)];
                    let w = [0, 1, 2].map(|r| nm[r] * q[0] + nm[3 + r] * q[1] + nm[6 + r] * q[2]);
                    v.normal = normalize(w).unwrap_or([0.0, 1.0, 0.0]);
                }
                if let Some(uv) = &uvs {
                    v.uv = [uv.get(k, 0), uv.get(k, 1)];
                }
                v
            };
            let added = if normals.is_some() { n } else { tri.len() };
            if base + added > self.limits.vertices {
                return err(format!("more than {} vertices", self.limits.vertices));
            }
            let first = model.indices.len();
            if normals.is_some() {
                model.vertices.extend((0..n).map(vertex));
                for t in tri.as_chunks::<3>().0 {
                    let [a, b, c] = t.map(|x| x + base as u32);
                    model.indices.extend(if flip { [a, c, b] } else { [a, b, c] });
                }
            } else {
                for t in tri.as_chunks::<3>().0 {
                    let mut vs = t.map(|x| vertex(x as usize));
                    if flip {
                        vs.swap(1, 2);
                    }
                    let face =
                        normalize(cross(sub(vs[1].position, vs[0].position), sub(vs[2].position, vs[0].position)))
                            .unwrap_or([0.0, 1.0, 0.0]);
                    for mut v in vs {
                        v.normal = face;
                        let ix = u32::try_from(model.vertices.len()).unwrap_or(u32::MAX);
                        model.vertices.push(v);
                        model.indices.push(ix);
                    }
                }
            }
            if model.vertices.iter().skip(base).any(|v| !v.position.iter().all(|c| c.is_finite())) {
                return Err(at("a position that is not a finite number"));
            }
            let count = model.indices.len() - first;
            if count > 0 {
                part.first = u32::try_from(first).unwrap_or(u32::MAX);
                part.count = u32::try_from(count).unwrap_or(u32::MAX);
                model.parts.push(part);
            }
            if model.bytes() > self.limits.bytes {
                return err(format!("more than {} bytes once read", self.limits.bytes));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A GLB of the JSON and the BIN.
    pub(crate) fn make_glb(json: &str, bin: &[u8]) -> Vec<u8> {
        let mut j = json.as_bytes().to_vec();
        while !j.len().is_multiple_of(4) {
            j.push(b' ');
        }
        let mut b = bin.to_vec();
        while !b.len().is_multiple_of(4) {
            b.push(0);
        }
        let total = 12 + 8 + j.len() + if b.is_empty() { 0 } else { 8 + b.len() };
        let mut out = Vec::new();
        out.extend_from_slice(b"glTF");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(j.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
        out.extend_from_slice(&j);
        if !b.is_empty() {
            out.extend_from_slice(&(b.len() as u32).to_le_bytes());
            out.extend_from_slice(&0x004E_4942u32.to_le_bytes());
            out.extend_from_slice(&b);
        }
        out
    }

    fn f32s(v: &[f32]) -> Vec<u8> {
        v.iter().flat_map(|f| f.to_le_bytes()).collect()
    }

    /// One triangle with normals and a node moved by (10, 0, 0), its indices u16.
    fn triangle(extra_node: &str, material: &str) -> Vec<u8> {
        let mut bin = f32s(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        bin.extend(f32s(&[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]));
        bin.extend([0u16, 1, 2, 0].iter().flat_map(|i| i.to_le_bytes()));
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],
            "nodes":[{{"mesh":0,"translation":[10,0,0]{extra_node}}}],
            "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"NORMAL":1}},"indices":2{material}}}]}}],
            "materials":[{{"pbrMetallicRoughness":{{"baseColorFactor":[1,0.5,0.25,1]}},"alphaMode":"MASK","alphaCutoff":0.3}}],
            "buffers":[{{"byteLength":80}}],
            "bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":36}},{{"buffer":0,"byteOffset":36,"byteLength":36}},
                           {{"buffer":0,"byteOffset":72,"byteLength":8}}],
            "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}},
                         {{"bufferView":1,"componentType":5126,"count":3,"type":"VEC3"}},
                         {{"bufferView":2,"componentType":5123,"count":3,"type":"SCALAR"}}]}}"#
        );
        make_glb(&json, &bin)
    }

    fn no_files(_: &str, _: usize) -> Result<Vec<u8>, String> {
        Err("no file".into())
    }

    #[test]
    fn a_glb_triangle_is_read_at_its_nodes_place_with_its_material() {
        let m = read(&triangle("", r#","material":0"#), &mut no_files, &Limits::default()).unwrap();
        assert_eq!(m.triangles(), 1);
        assert_eq!(m.indices, [0, 1, 2]);
        assert_eq!(m.vertices[1].position, [11.0, 0.0, 0.0]);
        assert_eq!(m.vertices[0].normal, [0.0, 0.0, 1.0]);
        assert_eq!((m.min, m.max), ([10.0, 0.0, 0.0], [11.0, 1.0, 0.0]));
        let p = m.parts[0];
        assert_eq!(
            (p.first, p.count, p.color, p.alpha, p.texture),
            (0, 3, [1.0, 0.5, 0.25, 1.0], AlphaMode::Mask, None)
        );
        assert!((p.cutoff - 0.3).abs() < 1e-6);
    }

    #[test]
    fn a_mirroring_node_turns_its_triangles_round() {
        let m = read(&triangle(r#","scale":[-1,1,1]"#, ""), &mut no_files, &Limits::default()).unwrap();
        assert_eq!(m.indices, [0, 2, 1], "a negative scale keeps the front counter-clockwise");
        assert_eq!(m.vertices[1].position, [9.0, 0.0, 0.0]);
        assert_eq!(m.vertices[0].normal, [0.0, 0.0, 1.0]);
    }

    #[test]
    fn caps_and_bad_files_are_refused_never_a_panic() {
        let glb = triangle("", "");
        let small = Limits { triangles: 0, ..Limits::default() };
        assert!(read(&glb, &mut no_files, &small).unwrap_err().0.contains("triangles"));
        let exact = Limits { triangles: 1, ..Limits::default() };
        assert_eq!(read(&glb, &mut no_files, &exact).unwrap().triangles(), 1, "a model at the cap is read");
        // every truncation of the file, and every byte flipped, is an error or a model: never a panic
        for n in 0..glb.len() {
            let _ = read(&glb[..n], &mut no_files, &Limits::default());
        }
        for k in 0..glb.len() {
            let mut b = glb.clone();
            b[k] ^= 0xA5;
            let _ = read(&b, &mut no_files, &Limits::default());
        }
        assert!(read(b"{}", &mut no_files, &Limits::default()).unwrap_err().0.contains("asset.version"));
        let req = br#"{"asset":{"version":"2.0"},"extensionsRequired":["KHR_draco_mesh_compression"]}"#;
        assert!(read(req, &mut no_files, &Limits::default()).unwrap_err().0.contains("KHR_draco"));
    }

    #[test]
    fn an_index_past_the_vertices_and_a_node_cycle_are_refused() {
        let mut bin = f32s(&[0.0; 9]);
        bin.extend([0u16, 1, 7, 0].iter().flat_map(|i| i.to_le_bytes()));
        let json = r#"{"asset":{"version":"2.0"},"nodes":[{"mesh":0,"children":[1]},{"children":[0]}],
            "scenes":[{"nodes":[0]}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0},"indices":1}]}],
            "buffers":[{"byteLength":44}],
            "bufferViews":[{"buffer":0,"byteLength":36},{"buffer":0,"byteOffset":36,"byteLength":8}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"},
                         {"bufferView":1,"componentType":5123,"count":3,"type":"SCALAR"}]}"#;
        let e = read(&make_glb(json, &bin), &mut no_files, &Limits::default()).unwrap_err();
        assert!(e.0.contains("index 7"), "{e}");
        let cyc = json.replace("[0, 1, 7, 0]", "").replace(r#""indices":1"#, r#""mode":0"#);
        let e = read(&make_glb(&cyc, &bin), &mut no_files, &Limits::default()).unwrap_err();
        assert!(e.0.contains("met twice"), "{e}");
    }

    #[test]
    fn a_gltf_reads_its_bin_beside_it_and_a_data_uri() {
        let bin = f32s(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
        let json = r#"{"asset":{"version":"2.0"},"nodes":[{"mesh":0}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
            "buffers":[{"byteLength":36,"uri":"my%20mesh.bin"}],
            "bufferViews":[{"buffer":0,"byteLength":36}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}]}"#;
        let mut asked = Vec::new();
        let m = read(
            json.as_bytes(),
            &mut |rel, _| {
                asked.push(rel.to_owned());
                Ok(bin.clone())
            },
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(asked, ["my mesh.bin"]);
        assert_eq!(m.triangles(), 1);
        // (no normals: the triangle's own, its winding's: (1,0,0) x (0,0,1) = (0,-1,0))
        assert_eq!(m.vertices[0].normal, [0.0, -1.0, 0.0]);
        assert_eq!(base64("AAAAAAAAgD8").unwrap(), f32s(&[0.0, 1.0]));
        let inline = json.replace(
            "my%20mesh.bin",
            "data:application/octet-stream;base64,AAAAAAAAAAAAAAAAAACAPwAAAAAAAAAAAAAAAAAAAAAAAIA/",
        );
        assert_eq!(
            read(inline.as_bytes(), &mut no_files, &Limits::default()).unwrap().vertices[2].position,
            [0.0, 0.0, 1.0]
        );
    }
}
