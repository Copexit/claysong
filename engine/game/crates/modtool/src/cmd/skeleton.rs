//! `mod skeleton --model <ModelProjectName>.<FmdbName> [--out FILE]`: a model's skeleton from the player's own game as
//! a glTF, to animate against (docs/modding/assets.md, "Making a clip"; the port of the old tools' `skeletonOf` and
//! `skeletonGltf` of `lib/assets.js`): a node a bone, with its name, its children and its rest pose (translation,
//! rotation, scale), and no mesh. The model is read where the builder has the game's files (`mod data`'s way), with
//! `content`'s reader of a model file.
//!
//! The file is made of the game's model, so it is the player's alone: `--out` must end in `.skeleton.gltf`, which `mod
//! pack` and the store leave out ([`crate::files`]). The default is `<model>.skeleton.gltf` here.
//!
//! The result (`--output json`): `{"file", "bones"}`.

use std::ffi::OsString;
use std::path::PathBuf;

use content::assets::bfres::{Bone, Rotation};
use serde_json::{Value, json};

use crate::args::Args;
use crate::cx::BuilderCx;
use crate::error::{Error, Result};
use crate::out::Out;

/// The end every skeleton's file name has, which keeps it out of a package.
const SUFFIX: &str = ".skeleton.gltf";

/// Runs `mod skeleton`.
pub(crate) fn run(args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("skeleton", args, &[], &["--model", "--out"])?;
    a.at_most("skeleton", 0)?;
    let model = a.value("--model").ok_or_else(|| {
        Error::Usage(
            "mod skeleton: --model <ModelProjectName>.<FmdbName> (the copied actor's ModelInfo, as \
             read.component(actor, \"ModelInfo\") gives it)"
                .into(),
        )
    })?;
    if model.is_empty()
        || model.starts_with('.')
        || !model.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
    {
        return Err(Error::Usage(format!(
            "mod skeleton --model {model}: not a model's name (<ModelProjectName>.<FmdbName>)"
        )));
    }
    let target = PathBuf::from(a.value("--out").map_or_else(|| format!("{model}{SUFFIX}"), str::to_owned));
    let name = target.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if !name.ends_with(SUFFIX) || name.len() == SUFFIX.len() {
        return Err(Error::Usage(format!(
            "mod skeleton --out {}: the file's name ends in {SUFFIX}, so it is never packed (it is your game's)",
            target.display()
        )));
    }
    let rel = format!("Model/{model}.bfres.zs");
    let romfs = super::data::open_romfs(cx)?;
    if !romfs.has(&rel) {
        return Err(Error::Failed(format!(
            "the game has no {rel} (a model is named \"<ModelProjectName>.<FmdbName>\")"
        )));
    }
    let raw = romfs.read(&rel).map_err(|e| Error::Failed(format!("{rel}: it cannot be read ({e})")))?;
    let bytes = super::data::decoder(romfs.as_ref())?
        .unpack(&raw, &rel)
        .map_err(|e| Error::Failed(format!("{rel}: it does not decompress ({e})")))?;
    let bones = content::assets::bfres::skeleton(&bytes).map_err(|e| Error::Failed(format!("{rel}: {e}")))?;
    let doc = gltf(&bones);
    let text = serde_json::to_string_pretty(&doc).map_err(|e| Error::Failed(e.to_string()))? + "\n";
    super::pack::write_whole(&target, text.as_bytes())?;
    out.line(format!(
        "wrote {}: {} bones (made of your own game's model: never commit or ship it)",
        target.display(),
        bones.len()
    ));
    out.result(json!({"file": target.display().to_string(), "bones": bones.len()}));
    Ok(())
}

/// Euler angles (x, y, z, radians) as a quaternion, `R = Rz Ry Rx` (the old tools' order: UNCONFIRMED as the game's,
/// docs/dev/reference/assets.md).
fn euler_xyz_to_quat(x: f64, y: f64, z: f64) -> [f64; 4] {
    let (sx, cx) = (x / 2.0).sin_cos();
    let (sy, cy) = (y / 2.0).sin_cos();
    let (sz, cz) = (z / 2.0).sin_cos();
    [sx * cy * cz - cx * sy * sz, cx * sy * cz + sx * cy * sz, cx * cy * sz - sx * sy * cz, cx * cy * cz + sx * sy * sz]
}

/// The skeleton as a glTF's JSON: a node a bone; the bones with no parent are the scene's.
pub(crate) fn gltf(bones: &[Bone]) -> Value {
    let f = |v: &[f32]| v.iter().map(|&x| f64::from(x)).collect::<Vec<f64>>();
    let mut nodes: Vec<Value> = bones
        .iter()
        .map(|b| {
            let rotation = match b.rotation {
                Rotation::Euler([x, y, z]) => euler_xyz_to_quat(f64::from(x), f64::from(y), f64::from(z)).to_vec(),
                Rotation::Quaternion(q) => crate::anim::normalize(&f(&q)),
            };
            json!({"name": b.name, "translation": f(&b.translation), "rotation": rotation, "scale": f(&b.scale)})
        })
        .collect();
    let mut roots = Vec::new();
    for (i, b) in bones.iter().enumerate() {
        match b.parent {
            Some(p) => {
                if let Some(Value::Object(n)) = nodes.get_mut(p) {
                    let kids = n.entry("children").or_insert_with(|| json!([]));
                    if let Value::Array(k) = kids {
                        k.push(json!(i));
                    }
                }
            }
            None => roots.push(i),
        }
    }
    json!({
        "asset": {
            "version": "2.0",
            "generator": "Longshot.exe mod skeleton (made of your own game's model: never ship it)",
        },
        "scene": 0,
        "scenes": [{"nodes": roots}],
        "nodes": nodes,
    })
}

#[cfg(test)]
mod tests {
    use crate::testing::{FakeBuilder, Scratch};

    /// A made-up game with one made-up model: a root and a head.
    fn fake_game(v: &Scratch) {
        let mut b = content::assets::bfres::make::bfres("Body", "Fake.Body", &["Tex"], &["Root", "Head"], 0);
        b[0x270 + 0x22..0x270 + 0x24].copy_from_slice(&0xFFFFu16.to_le_bytes());
        b[0x270 + 0x48..0x270 + 0x4C].copy_from_slice(&1f32.to_le_bytes());
        b[0x2C8 + 0x48..0x2C8 + 0x4C].copy_from_slice(&2f32.to_le_bytes());
        b[0x2C8 + 0x50..0x2C8 + 0x54].copy_from_slice(&3f32.to_le_bytes());
        v.write("romfs/Model/Fake.Body.bfres.zs", build_assets::zs::compress(&b));
    }

    #[test]
    fn the_skeleton_of_a_made_up_model() {
        let v = Scratch::new("skeleton");
        fake_game(&v);
        let mut b = FakeBuilder::new("skeleton");
        b.version_dir = Some(v.path().to_path_buf());
        let out = v.path().join("mine/Fake.Body.skeleton.gltf");
        std::fs::create_dir_all(v.path().join("mine")).expect("a folder");
        let (r, text) = b.run(&["skeleton", "--model", "Fake.Body", "--out", &out.to_string_lossy()]);
        assert!(r.is_ok(), "{text}");
        assert!(text.contains("2 bones"), "{text}");
        let g: serde_json::Value = serde_json::from_slice(&std::fs::read(&out).expect("written")).expect("JSON");
        assert_eq!(g["asset"]["version"], "2.0");
        assert_eq!(g["scenes"][0]["nodes"], serde_json::json!([0]));
        assert_eq!(g["nodes"][0]["name"], "Root");
        assert_eq!(g["nodes"][0]["children"], serde_json::json!([1]));
        assert_eq!(g["nodes"][0]["rotation"], serde_json::json!([0.0, 0.0, 0.0, 1.0]));
        assert_eq!(g["nodes"][1]["rotation"], serde_json::json!([0.0, 0.0, 0.0, 1.0]), "a quaternion made unit");
        assert_eq!(g["nodes"][1]["translation"], serde_json::json!([0.0, 3.0, 0.0]));
        assert!(!crate::files::ships("Fake.Body.skeleton.gltf"));

        let (r, _) = b.run(&["skeleton", "--model", "Fake.Body", "--out", &v.path().join("x.gltf").to_string_lossy()]);
        assert!(matches!(r, Err(crate::Error::Usage(_))), "a name that would ship");
        assert!(matches!(b.run(&["skeleton", "--model", "../x"]).0, Err(crate::Error::Usage(_))));
        assert!(matches!(b.run(&["skeleton"]).0, Err(crate::Error::Usage(_))));
        let (r, text) = b.run(&["skeleton", "--model", "No.Such", "--out", &out.to_string_lossy()]);
        assert!(matches!(r, Err(crate::Error::Failed(_))), "{text}");
    }
}
