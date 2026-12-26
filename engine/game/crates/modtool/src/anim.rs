//! A mod's own animations: a glTF's named animations written as an animation file the game reads (`.anim.bfres`,
//! BFRES 10 of FSKA: the curves only, the mod's own; docs/modding/assets.md, "Making a clip"). The port of the old mod tools'
//! `lib/assets.js` (`readGltf`, `sampleGltf`, `writeAnimFile`), byte for byte: the same glTF makes the same file, so
//! `mod check` can tell an animation of the author's from a file of the game's by making it again from the glTF beside
//! it.
//!
//! The file's layout is the game's own animation files' (docs/dev/reference/assets.md says which parts and how sure):
//! the header `FRES    ` 10.4.0 with no model; skeletal animations (FSKA, 0x50 bytes each: flags 0x2200, quaternion
//! rotations; bones bound by name, the bind index 0xffff) of bone animations (0x38 bytes: base values scale, rotation,
//! translation; curves); curves of 0x30 bytes, frames as 1/32 frames (16 bits), keys floats: a value and its slope a
//! key for scale and translation (Hermite), a quaternion a key for rotation; the names in a string pool, the
//! animations by name in a dictionary (`nn::util::ResDic`'s radix tree) and every pointer in the relocation table.
//! Nothing here comes from the game. Numbers are worked in `f64` and written as `f32`, as the JavaScript did.

use std::collections::HashMap;
use std::path::Path;

use serde_json::Value;

/// The most frames an animation may have (34 s at 30 frames a second).
const FRAMES_MAX: usize = 1023;
/// A glTF's buffers' bytes at most.
const BUFFER_MAX: usize = 256 << 20;

/// A glTF: its JSON and its buffers.
#[derive(Debug)]
pub(crate) struct Gltf {
    json: Value,
    buffers: Vec<Vec<u8>>,
}

/// A `.glb`, or a `.gltf` with its buffers in `data:` URIs or files beside it.
pub(crate) fn read_gltf(file: &Path) -> Result<Gltf, String> {
    let name = file.display();
    let b = std::fs::read(file).map_err(|e| format!("{name}: {e}"))?;
    let (json, bin) = if b.starts_with(b"glTF") {
        let (j, bin) = content::assets::gltf::glb(&b).map_err(|e| format!("{name}: {e}"))?;
        (j.to_vec(), bin.map(<[u8]>::to_vec))
    } else {
        (b, None)
    };
    let json: Value = serde_json::from_slice(&json).map_err(|e| format!("{name}: not JSON: {e}"))?;
    if !json["asset"]["version"].as_str().is_some_and(|v| v.starts_with("2.")) {
        return Err(format!("{name}: not glTF 2.0 (its asset.version)"));
    }
    let mut buffers = Vec::new();
    for (i, buf) in json["buffers"].as_array().map(Vec::as_slice).unwrap_or_default().iter().enumerate() {
        let Some(uri) = buf.get("uri") else {
            let bin =
                bin.as_ref().ok_or_else(|| format!("{name}: buffer {i} has no uri and the file no binary chunk"))?;
            buffers.push(bin.clone());
            continue;
        };
        let uri = uri.as_str().unwrap_or_default();
        if uri.starts_with("data:") && uri.contains(";base64,") {
            buffers.push(content::assets::gltf::data_uri(uri, BUFFER_MAX).map_err(|e| format!("{name}: {e}"))?);
            continue;
        }
        let scheme =
            uri.split_once(':').is_some_and(|(s, _)| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphabetic()));
        if scheme || uri.contains("..") {
            return Err(format!("{name}: buffer {i}'s uri is not a file beside it"));
        }
        let rel = content::assets::gltf::unescape(uri).map_err(|e| format!("{name}: {e}"))?;
        let beside = file.parent().unwrap_or(Path::new(".")).join(rel);
        buffers.push(std::fs::read(&beside).map_err(|e| format!("{}: {e}", beside.display()))?);
    }
    Ok(Gltf { json, buffers })
}

/// An accessor's floats, as lists of its type's components.
fn floats(g: &Gltf, index: &Value, what: &str) -> Result<Vec<Vec<f64>>, String> {
    let a = index.as_u64().and_then(|i| g.json["accessors"].get(usize::try_from(i).ok()?));
    let a = a.ok_or_else(|| format!("{what}: no accessor {index}"))?;
    let k = match a["type"].as_str() {
        Some("SCALAR") => 1,
        Some("VEC3") => 3,
        Some("VEC4") => 4,
        _ => 0,
    };
    if a["componentType"].as_u64() != Some(5126) || k == 0 {
        return Err(format!(
            "{what}: its accessor is not float SCALAR, VEC3 or VEC4 (normalized integers are not read: export floats)"
        ));
    }
    let n = |v: &Value| v.as_u64().and_then(|x| usize::try_from(x).ok());
    let view = a["bufferView"].as_u64().and_then(|i| g.json["bufferViews"].get(usize::try_from(i).ok()?));
    let buf = view.and_then(|v| g.buffers.get(n(&v["buffer"])?));
    let (Some(v), Some(buf)) = (view, buf) else { return Err(format!("{what}: its accessor has no buffer")) };
    let view_at = n(&v["byteOffset"]).unwrap_or(0);
    let stride = n(&v["byteStride"]).unwrap_or(4 * k);
    let start = view_at + n(&a["byteOffset"]).unwrap_or(0);
    let count = n(&a["count"]).unwrap_or(0);
    let end = buf.len().min(view_at.saturating_add(n(&v["byteLength"]).unwrap_or(0)));
    let last = stride.checked_mul(count.saturating_sub(1)).and_then(|x| x.checked_add(start + 4 * k));
    if count < 1 || last.is_none_or(|l| l > end) {
        return Err(format!("{what}: its accessor is past its buffer"));
    }
    Ok((0..count)
        .map(|i| {
            (0..k)
                .map(|c| {
                    let at = start + stride * i + 4 * c;
                    f64::from(f32::from_le_bytes([buf[at], buf[at + 1], buf[at + 2], buf[at + 3]]))
                })
                .collect()
        })
        .collect())
}

/// `Math.hypot`'s sum (V8's: scaled by the largest, the squares summed with Kahan's compensation).
fn hypot(v: &[f64]) -> f64 {
    let max = v.iter().fold(0.0f64, |m, x| m.max(x.abs()));
    if max == 0.0 || !max.is_finite() {
        return max;
    }
    let (mut sum, mut comp) = (0.0f64, 0.0f64);
    for x in v {
        let r = x / max;
        let summand = r * r - comp;
        let pre = sum + summand;
        comp = (pre - sum) - summand;
        sum = pre;
    }
    sum.sqrt() * max
}

/// A quaternion made unit length (`mod skeleton` too), left as it is when its length is 0.
pub(crate) fn normalize(q: &[f64]) -> Vec<f64> {
    let n = hypot(q);
    let n = if n == 0.0 || n.is_nan() { 1.0 } else { n };
    q.iter().map(|x| x / n).collect()
}

fn slerp(a: &[f64], b: &[f64], t: f64) -> Vec<f64> {
    let mut d = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    let bb: Vec<f64> = if d < 0.0 { b.iter().map(|x| -x).collect() } else { b.to_vec() };
    d = d.abs();
    if d > 0.9995 {
        return normalize(&a.iter().zip(&bb).map(|(x, y)| x + (y - x) * t).collect::<Vec<_>>());
    }
    let th = d.acos();
    let s = th.sin();
    a.iter().zip(&bb).map(|(x, y)| (x * ((1.0 - t) * th).sin() + y * (t * th).sin()) / s).collect()
}

/// How a sampler moves between its keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Interp {
    Linear,
    Step,
    Cubic,
}

/// A channel's value at time `t`.
fn sample(times: &[f64], values: &[Vec<f64>], interp: Interp, t: f64, rotation: bool) -> Vec<f64> {
    let cubic = interp == Interp::Cubic;
    let at = |i: usize| if cubic { values[3 * i + 1].clone() } else { values[i].clone() };
    if t <= times[0] {
        return at(0);
    }
    let last = times.len() - 1;
    if t >= times[last] {
        return at(last);
    }
    let mut i = 0;
    while i + 1 < last && times[i + 1] <= t {
        i += 1;
    }
    let dt = times[i + 1] - times[i];
    let u = if dt > 0.0 { (t - times[i]) / dt } else { 0.0 };
    match interp {
        Interp::Step => at(i),
        Interp::Cubic => {
            // (glTF's Hermite: the values and their out- and in-tangents, scaled by the interval)
            let (p0, m0, p1, m1) =
                (&values[3 * i + 1], &values[3 * i + 2], &values[3 * (i + 1) + 1], &values[3 * (i + 1)]);
            let (u2, u3) = (u * u, u * u * u);
            let v: Vec<f64> = (0..p0.len())
                .map(|c| {
                    (2.0 * u3 - 3.0 * u2 + 1.0) * p0[c]
                        + (u3 - 2.0 * u2 + u) * dt * m0[c]
                        + (-2.0 * u3 + 3.0 * u2) * p1[c]
                        + (u3 - u2) * dt * m1[c]
                })
                .collect();
            if rotation { normalize(&v) } else { v }
        }
        Interp::Linear if rotation => slerp(&at(i), &at(i + 1), u),
        Interp::Linear => {
            let (a, b) = (at(i), at(i + 1));
            a.iter().zip(&b).map(|(x, y)| x + (y - x) * u).collect()
        }
    }
}

/// One bone of a sampled animation: its scale, rotation (x, y, z, w) and translation a frame, `None` where the
/// animation leaves it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Bone {
    name: String,
    s: Option<Vec<Vec<f64>>>,
    r: Option<Vec<Vec<f64>>>,
    t: Option<Vec<Vec<f64>>>,
}

/// An animation sampled at every frame.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Anim {
    /// Its name (the game plays it by it).
    pub name: String,
    /// Its frames.
    pub frames: usize,
    bones: Vec<Bone>,
}

impl Anim {
    /// How many bones it moves.
    #[must_use]
    pub fn bones(&self) -> usize {
        self.bones.len()
    }
}

fn name_ok(s: &str, extra: &[u8]) -> bool {
    (1..=127).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || extra.contains(&c))
}

/// Each of a glTF's animations, sampled at `fps` frames a second.
pub(crate) fn sample_gltf(g: &Gltf, fps: f64, file: &str) -> Result<Vec<Anim>, String> {
    let anims = g.json["animations"].as_array().map(Vec::as_slice).unwrap_or_default();
    if anims.is_empty() {
        return Err(format!("{file} has no animations"));
    }
    let mut out = Vec::new();
    for (ai, an) in anims.iter().enumerate() {
        let name = an["name"].as_str().filter(|n| name_ok(n, b".-")).ok_or_else(|| {
            format!(
                "{file}: animation {ai} has no name (letters, digits, _ . -): the game plays an animation by its name"
            )
        })?;
        struct Channel {
            bone: String,
            key: usize,
            times: Vec<f64>,
            values: Vec<Vec<f64>>,
            interp: Interp,
        }
        let mut end = 0.0f64;
        let mut channels = Vec::new();
        for (ci, ch) in an["channels"].as_array().map(Vec::as_slice).unwrap_or_default().iter().enumerate() {
            let what = format!("{file}: animation {name}'s channel {ci}");
            let node = ch["target"]["node"].as_u64().and_then(|i| g.json["nodes"].get(usize::try_from(i).ok()?));
            let bone = node.and_then(|n| n["name"].as_str()).filter(|n| !n.is_empty());
            let bone =
                bone.ok_or_else(|| format!("{what}: its node has no name (the game finds a bone by its name)"))?;
            let path = ch["target"]["path"].as_str().unwrap_or("");
            let key = match path {
                "scale" => 0,
                "rotation" => 1,
                "translation" => 2,
                _ => {
                    return Err(format!(
                        "{what}: {path} is not a bone's translation, rotation or scale (morph weights are not taken)"
                    ));
                }
            };
            let sm = ch["sampler"].as_u64().and_then(|i| an["samplers"].get(usize::try_from(i).ok()?));
            let sm = sm.ok_or_else(|| format!("{what}: no sampler"))?;
            let interp = match sm["interpolation"].as_str().unwrap_or("LINEAR") {
                "LINEAR" => Interp::Linear,
                "STEP" => Interp::Step,
                "CUBICSPLINE" => Interp::Cubic,
                other => return Err(format!("{what}: interpolation {other}")),
            };
            let times: Vec<f64> = floats(g, &sm["input"], &what)?.into_iter().map(|x| x[0]).collect();
            let values = floats(g, &sm["output"], &what)?;
            if values.len() != times.len() * if interp == Interp::Cubic { 3 } else { 1 }
                || values[0].len() != if key == 1 { 4 } else { 3 }
            {
                return Err(format!("{what}: its values do not match its times"));
            }
            if times.windows(2).any(|w| matches!(w[1].partial_cmp(&w[0]), None | Some(std::cmp::Ordering::Less))) {
                return Err(format!("{what}: its times are not in order"));
            }
            end = end.max(times[times.len() - 1]);
            channels.push(Channel { bone: bone.to_owned(), key, times, values, interp });
        }
        let frames = ((end * fps).round() as usize).max(1);
        if frames > FRAMES_MAX {
            return Err(format!(
                "{file}: animation {name} is {frames} frames: at most {FRAMES_MAX} (34 s at 30 frames a second)"
            ));
        }
        let mut bones: Vec<Bone> = Vec::new();
        for c in channels {
            let i = match bones.iter().position(|b| b.name == c.bone) {
                Some(i) => i,
                None => {
                    bones.push(Bone { name: c.bone.clone(), s: None, r: None, t: None });
                    bones.len() - 1
                }
            };
            let b = &mut bones[i];
            let slot = match c.key {
                0 => &mut b.s,
                1 => &mut b.r,
                _ => &mut b.t,
            };
            if slot.is_some() {
                let path = ["scale", "rotation", "translation"][c.key];
                return Err(format!("{file}: animation {name} moves {}'s {path} twice", c.bone));
            }
            let mut v: Vec<Vec<f64>> =
                (0..=frames).map(|f| sample(&c.times, &c.values, c.interp, f as f64 / fps, c.key == 1)).collect();
            if c.key == 1 {
                // (each quaternion on the side of the one before: no turn the long way round between frames)
                for f in 1..=frames {
                    let dot: f64 = v[f].iter().zip(&v[f - 1]).map(|(a, b)| a * b).sum();
                    if dot < 0.0 {
                        v[f] = v[f].iter().map(|x| -x).collect();
                    }
                }
            }
            *slot = Some(v);
        }
        out.push(Anim { name: name.to_owned(), frames, bones });
    }
    Ok(out)
}

// ---- the dictionary's radix tree (nn::util::ResDic) ----

/// Bit `i` of a key: bit `i % 8` of its byte `len - 1 - i / 8` (0 past its start).
fn key_bit(key: &[u8], i: i32) -> u8 {
    let at = key.len() as i64 - 1 - i64::from(i >> 3);
    usize::try_from(at).ok().and_then(|a| key.get(a)).map_or(0, |b| (b >> (i & 7)) & 1)
}

fn first_diff(a: &[u8], b: &[u8]) -> i32 {
    let n = a.len().max(b.len()) * 8;
    (0..n as i32).find(|&i| key_bit(a, i) != key_bit(b, i)).unwrap_or(-1)
}

/// A dictionary's node: the bit it tests, its children.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Node {
    bit: i32,
    left: u16,
    right: u16,
}

/// The nodes of a dictionary of names (node 0 the root, node k + 1 name k).
fn res_dic(names: &[&str]) -> Result<Vec<Node>, String> {
    let mut nodes = vec![Node { bit: -1, left: 0, right: 0 }];
    let mut keys: Vec<&[u8]> = vec![b""];
    let node_no = |n: usize| u16::try_from(n).map_err(|_| "too many names for a dictionary".to_string());
    for (k, name) in names.iter().enumerate() {
        let key = name.as_bytes();
        if names[..k].contains(name) {
            return Err(format!("the name {name} is in the dictionary twice"));
        }
        let child = |nodes: &[Node], n: usize| -> usize {
            let nd = nodes[n];
            usize::from(if n == 0 || key_bit(key, nd.bit) == 0 { nd.left } else { nd.right })
        };
        let (mut prev, mut cur) = (0usize, usize::from(nodes[0].left));
        while nodes[cur].bit > nodes[prev].bit {
            prev = cur;
            cur = child(&nodes, cur);
        }
        let bit = first_diff(keys[cur], key);
        let (mut prev, mut cur) = (0usize, usize::from(nodes[0].left));
        while nodes[cur].bit > nodes[prev].bit && nodes[cur].bit < bit {
            prev = cur;
            cur = child(&nodes, cur);
        }
        let me = node_no(nodes.len())?;
        let cur16 = node_no(cur)?;
        nodes.push(if key_bit(key, bit) == 1 {
            Node { bit, left: cur16, right: me }
        } else {
            Node { bit, left: me, right: cur16 }
        });
        keys.push(key);
        if prev == 0 {
            nodes[0].left = me;
        } else if key_bit(key, nodes[prev].bit) == 1 {
            nodes[prev].right = me;
        } else {
            nodes[prev].left = me;
        }
    }
    Ok(nodes)
}

// ---- the file ----

const SCALE_ONE: u32 = 1 << 24;
const VOLUME_ONE: u32 = 1 << 25;
const ROTATE_ZERO: u32 = 1 << 26;
const TRANSLATE_ZERO: u32 = 1 << 27;

fn constant(v: &[Vec<f64>]) -> bool {
    v.iter().all(|x| x.iter().zip(&v[0]).all(|(c, c0)| (c - c0).abs() < 1e-6))
}

/// The file being written: its bytes, the pointers the relocation table lists, the names to put in the pool.
struct Out {
    b: Vec<u8>,
    ptrs: Vec<usize>,
    str_refs: Vec<(usize, String)>,
}

impl Out {
    fn alloc(&mut self, k: usize, align: usize) -> usize {
        let at = self.b.len().next_multiple_of(align);
        self.b.resize(at + k, 0);
        at
    }
    fn put(&mut self, at: usize, bytes: &[u8]) {
        self.b[at..at + bytes.len()].copy_from_slice(bytes);
    }
    fn u16(&mut self, at: usize, v: u16) {
        self.put(at, &v.to_le_bytes());
    }
    fn u32(&mut self, at: usize, v: u32) {
        self.put(at, &v.to_le_bytes());
    }
    fn f32(&mut self, at: usize, v: f64) {
        self.put(at, &(v as f32).to_le_bytes());
    }
    fn ptr(&mut self, at: usize, v: usize) {
        self.put(at, &(v as u64).to_le_bytes());
        self.ptrs.push(at);
    }
    fn str(&mut self, at: usize, s: &str) {
        self.str_refs.push((at, s.to_owned()));
        self.ptrs.push(at);
    }
}

fn u32_of(n: usize) -> Result<u32, String> {
    u32::try_from(n).map_err(|_| "the animation file is past 4 GiB".to_string())
}

/// One curve: the bit its flag is, its offset in the bone's values, and its keys (values, or quaternions).
struct Curve {
    bit: u32,
    off: u32,
    v: Option<Vec<f64>>,
    q: Option<Vec<Vec<f64>>>,
}

/// The animation file (not compressed) of sampled animations, named `name` in its header.
pub(crate) fn write_anim_file(anims: &[Anim], name: &str, looping: bool) -> Result<Vec<u8>, String> {
    if anims.is_empty() || anims.len() > 4096 {
        return Err("an animation file holds 1 to 4096 animations".into());
    }
    let mut o = Out { b: Vec::new(), ptrs: Vec::new(), str_refs: Vec::new() };
    o.alloc(0xf0, 8);
    o.put(0, b"FRES    ");
    o.u32(8, 0x000a_0400);
    o.u16(0xc, 0xfeff);
    o.b[0xe] = 3;
    o.str(0x20, name);
    let fska = o.alloc(0x50 * anims.len(), 8);
    o.ptr(0x58, fska);
    o.u16(0xe2, anims.len() as u16);
    for (ai, an) in anims.iter().enumerate() {
        let a = fska + 0x50 * ai;
        o.put(a, b"FSKA");
        o.u32(a + 4, 0x2200 | if looping { 4 } else { 0 }); // (quaternion rotations, Maya's scale, looping or not)
        o.str(a + 8, &an.name);
        o.str(a + 0x10, "");
        let nb = an.bones.len();
        if nb == 0 || nb > 1024 {
            return Err(format!("animation {}: 1 to 1024 bones", an.name));
        }
        let bind = o.alloc(2 * nb, 8);
        o.b[bind..bind + 2 * nb].fill(0xff); // (bound by name when it plays)
        o.ptr(a + 0x20, bind);
        let bone_at = o.alloc(0x38 * nb, 8);
        o.ptr(a + 0x28, bone_at);
        let (mut curves, mut baked) = (0u32, 0u32);
        for (bi, bone) in an.bones.iter().enumerate() {
            let p = bone_at + 0x38 * bi;
            if !name_ok(&bone.name, b".:-") {
                return Err(format!("animation {}: the bone name {} is not one", an.name, bone.name));
            }
            o.str(p, &bone.name);
            // (its base values: only those the glTF gives, packed scale, rotation, translation)
            let mut vals = Vec::new();
            if let Some(s) = &bone.s {
                vals.extend_from_slice(&s[0]);
            }
            if let Some(r) = &bone.r {
                vals.extend(normalize(&r[0]));
            }
            if let Some(t) = &bone.t {
                vals.extend_from_slice(&t[0]);
            }
            let base = o.alloc(4 * vals.len(), 8);
            for (i, x) in vals.iter().enumerate() {
                o.f32(base + 4 * i, *x);
            }
            o.ptr(p + 0x10, base);
            // (the curves: scale x, y, z, the rotation, translation x, y, z; each only where it moves)
            let mut list = Vec::new();
            let column = |v: &[Vec<f64>], c: usize| -> Vec<f64> { v.iter().map(|x| x[c]).collect() };
            if let Some(s) = &bone.s {
                for c in 0..3 {
                    let col = column(s, c);
                    if !constant(&col.iter().map(|x| vec![*x]).collect::<Vec<_>>()) {
                        list.push(Curve { bit: 6 + c as u32, off: 4 + 4 * c as u32, v: Some(col), q: None });
                    }
                }
            }
            if let Some(r) = &bone.r
                && !constant(r)
            {
                list.push(Curve { bit: 12, off: 0x20, v: None, q: Some(r.iter().map(|q| normalize(q)).collect()) });
            }
            if let Some(t) = &bone.t {
                for c in 0..3 {
                    let col = column(t, c);
                    if !constant(&col.iter().map(|x| vec![*x]).collect::<Vec<_>>()) {
                        list.push(Curve { bit: 13 + c as u32, off: 0x10 + 4 * c as u32, v: Some(col), q: None });
                    }
                }
            }
            let mut flags = (if bone.s.is_some() { 0x08 } else { 0 })
                | (if bone.r.is_some() { 0x10 } else { 0 })
                | (if bone.t.is_some() { 0x20 } else { 0 });
            for c in &list {
                flags |= 1 << c.bit;
            }
            let moves = |bit0: u32, n: u32| list.iter().any(|c| c.bit >= bit0 && c.bit < bit0 + n);
            if let Some(s) = &bone.s
                && !moves(6, 3)
                && s[0].iter().all(|x| *x == 1.0)
            {
                flags |= SCALE_ONE | VOLUME_ONE;
            }
            if let Some(r) = &bone.r
                && !moves(12, 1)
                && normalize(&r[0]) == [0.0, 0.0, 0.0, 1.0]
            {
                flags |= ROTATE_ZERO;
            }
            if let Some(t) = &bone.t
                && !moves(13, 3)
                && t[0].iter().all(|x| *x == 0.0)
            {
                flags |= TRANSLATE_ZERO;
            }
            o.u32(p + 0x28, flags);
            o.b[p + 0x2c] = 3;
            o.b[p + 0x2d] = 4;
            o.b[p + 0x2e] = list.len() as u8;
            o.b[p + 0x2f] = (if bone.s.is_some() { 3 } else { 0 }) + (if bone.r.is_some() { 4 } else { 0 });
            o.u32(p + 0x30, curves);
            if !list.is_empty() {
                let cur = o.alloc(0x30 * list.len(), 8);
                o.ptr(p + 8, cur);
                for (k, c) in list.iter().enumerate() {
                    let h = cur + 0x30 * k;
                    let n = an.frames + 1;
                    let fr = o.alloc(2 * n, 8);
                    for f in 0..n {
                        o.put(fr + 2 * f, &((f * 32) as i16).to_le_bytes()); // (1/32 frames)
                    }
                    o.ptr(h, fr);
                    let keys = o.alloc(if c.q.is_some() { 16 } else { 8 } * n, 8);
                    for f in 0..n {
                        if let Some(q) = &c.q {
                            for (i, x) in q[f].iter().enumerate() {
                                o.f32(keys + 16 * f + 4 * i, *x);
                            }
                        } else if let Some(v) = &c.v {
                            // (a value and its slope a frame: the mean of the slopes beside it, the ends' own)
                            let slope = if f == 0 {
                                v[1] - v[0]
                            } else if f == n - 1 {
                                v[f] - v[f - 1]
                            } else {
                                (v[f + 1] - v[f - 1]) / 2.0
                            };
                            o.f32(keys + 8 * f, v[f]);
                            o.f32(keys + 8 * f + 4, slope);
                        }
                    }
                    o.ptr(h + 8, keys);
                    o.u16(h + 0x10, if c.q.is_some() { 0x4081 } else { 0x4001 }); // (frames 16-bit, keys float)
                    o.u16(h + 0x12, n as u16);
                    o.u32(h + 0x14, c.off);
                    o.f32(h + 0x18, 0.0);
                    o.f32(h + 0x1c, an.frames as f64);
                    baked += 16 * n as u32;
                }
            }
            curves += list.len() as u32;
        }
        o.u32(a + 0x40, an.frames as u32);
        o.u32(a + 0x44, curves);
        o.u32(a + 0x48, baked); // (UNCONFIRMED: the game's rule for this size is not known; an upper bound)
        o.u16(a + 0x4c, nb as u16);
    }
    // the dictionary of the animations by name (a BFRES's dictionaries have no magic)
    let names: Vec<&str> = anims.iter().map(|a| a.name.as_str()).collect();
    let nodes = res_dic(&names)?;
    let dic = o.alloc(8 + 16 * nodes.len(), 8);
    o.u32(dic + 4, anims.len() as u32);
    for (i, nd) in nodes.iter().enumerate() {
        o.put(dic + 8 + 16 * i, &nd.bit.to_le_bytes());
        o.u16(dic + 12 + 16 * i, nd.left);
        o.u16(dic + 14 + 16 * i, nd.right);
        o.str(dic + 16 + 16 * i, if i == 0 { "" } else { names[i - 1] });
    }
    o.ptr(0x60, dic);
    // the string pool: an empty string in its count's padding, then each name once
    let pool = o.alloc(0x18, 8);
    o.put(pool, b"_STR");
    let mut strings: HashMap<String, usize> = HashMap::from([(String::new(), pool + 0x14)]);
    let refs = o.str_refs.clone();
    for (_, s) in &refs {
        if strings.contains_key(s) {
            continue;
        }
        let at = o.alloc(2 + s.len() + 1, 2);
        o.u16(at, u16::try_from(s.len()).map_err(|_| "a name too long".to_string())?);
        o.put(at + 2, s.as_bytes());
        strings.insert(s.clone(), at);
    }
    let pool_end = (o.b.len() + 1) & !1;
    o.alloc(0, 2);
    o.u32(pool + 0x10, u32_of(strings.len() - 1)?);
    for (at, s) in &refs {
        let v = strings[s];
        o.put(*at, &(v as u64).to_le_bytes());
    }
    o.u32(0x10, u32_of(strings[name] + 2)?);
    o.u16(0x16, u16::try_from(pool).map_err(|_| "the animation file is too large".to_string())?);
    o.ptr(0xd0, pool + 0x14);
    o.u32(0xd8, u32_of(pool_end - pool)?);
    // the relocation table: one section of every pointer (and the game's five empty ones after it), a pointer an entry
    let count = o.ptrs.len();
    let rlt = o.alloc(0x10 + 6 * 0x18 + 8 * count, 8);
    o.put(pool + 8, &((rlt - pool) as u64).to_le_bytes());
    o.put(rlt, b"_RLT");
    let rlt32 = u32_of(rlt)?;
    o.u32(rlt + 4, rlt32);
    o.u32(rlt + 8, 6);
    let mut ptrs = o.ptrs.clone();
    ptrs.sort_unstable();
    o.u32(rlt + 0x18, 0); // (section 0: from the start to the table, every entry)
    o.u32(rlt + 0x1c, rlt32);
    o.u32(rlt + 0x20, 0);
    o.u32(rlt + 0x24, u32_of(count)?);
    for k in 1..6 {
        let s = rlt + 0x10 + 0x18 * k;
        o.u32(s + 8, rlt32);
        o.u32(s + 0x10, u32_of(count)?);
    }
    for (i, at) in ptrs.iter().enumerate() {
        let e = rlt + 0x10 + 6 * 0x18 + 8 * i;
        o.u32(e, u32_of(*at)?);
        o.u16(e + 4, 1);
        o.b[e + 6] = 1;
    }
    o.u32(0x18, rlt32);
    let len = u32_of(o.b.len())?;
    o.u32(0x1c, len);
    Ok(o.b)
}

/// The name a file's animations take by default: its file's name without `.anim.bfres` (or `.anim.bfres.zs`).
#[must_use]
pub(crate) fn name_of(out: &Path) -> String {
    let base = out.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let base = base.strip_suffix(".zs").unwrap_or(&base);
    base.strip_suffix(".anim.bfres").unwrap_or(base).to_owned()
}

/// Whether the `.anim.bfres` at `path` is the author's own: `mod anim`'s output of the glTF beside it (the same
/// name, `.gltf` or `.glb`), made again here byte for byte (30 frames a second, looping or not, named by its file).
/// Then it holds only the author's curves, nothing of the game's. The glTF's name when it is.
#[must_use]
pub(crate) fn authored(path: &Path) -> Option<String> {
    let file = path.file_name()?.to_str()?;
    let stem_len = file.len().checked_sub(".anim.bfres".len())?;
    if !file.get(stem_len..)?.eq_ignore_ascii_case(".anim.bfres") {
        return None;
    }
    let stem = &file[..stem_len];
    let have = std::fs::read(path).ok()?;
    for ext in [".gltf", ".glb"] {
        let src = path.with_file_name(format!("{stem}{ext}"));
        if !src.is_file() {
            continue;
        }
        let anims = read_gltf(&src).and_then(|g| sample_gltf(&g, 30.0, &src.display().to_string())).ok()?;
        for looping in [false, true] {
            if write_anim_file(&anims, stem, looping).ok()? == have {
                return Some(format!("{stem}{ext}"));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/modding/examples/puffed-cucco/anims")
    }

    #[test]
    fn the_examples_animation_is_made_again_byte_for_byte() {
        let g = read_gltf(&example().join("puff.gltf")).expect("the glTF");
        let anims = sample_gltf(&g, 30.0, "puff.gltf").expect("its animations");
        let made = write_anim_file(&anims, "puff", true).expect("written");
        let have = std::fs::read(example().join("puff.anim.bfres")).expect("the example's file");
        let other = write_anim_file(&anims, "puff", false).expect("written");
        assert!(made == have || other == have, "neither looping nor not makes the example's bytes");
        assert_eq!(authored(&example().join("puff.anim.bfres")).as_deref(), Some("puff.gltf"));
        // (the game's reader takes it)
        assert!(content::assets::anim_check(&have, None).is_ok());
    }

    #[test]
    fn the_dictionary_of_one_and_of_several() {
        let one = res_dic(&["Wait"]).expect("one");
        assert_eq!(one.len(), 2);
        assert_eq!(one[0].left, 1);
        let many = res_dic(&["Wait", "Walk", "Run", "Jump"]).expect("several");
        assert_eq!(many.len(), 5);
        assert!(res_dic(&["A", "A"]).is_err());
    }

    #[test]
    fn a_gltf_without_animations_or_a_version_is_refused() {
        let s = crate::testing::Scratch::new("anim-bad");
        let p = s.write("a.gltf", r#"{"asset": {"version": "2.0"}}"#);
        let g = read_gltf(&p).expect("read");
        assert!(sample_gltf(&g, 30.0, "a.gltf").expect_err("none").contains("has no animations"));
        let p = s.write("b.gltf", r#"{"asset": {"version": "1.0"}}"#);
        assert!(read_gltf(&p).is_err());
        assert_eq!(name_of(Path::new("x/puff.anim.bfres.zs")), "puff");
    }
}
