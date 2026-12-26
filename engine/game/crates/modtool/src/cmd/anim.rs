//! `mod anim <file.gltf|.glb> [--out FILE] [--fps 30] [--loop] [--name NAME]`: a glTF's named animations written as an
//! animation file the game reads ([`crate::anim`]; docs/modding/assets.md, "Making a clip"). `--out` defaults to the
//! glTF's name with `.anim.bfres`; `--name`, the file's name in its header, to that file's name without it. Keep the
//! glTF beside the file under the same name: `mod check` makes the file again from it to see it is the author's own
//! (at 30 frames a second), not a file of the game's.
//!
//! The result (`--output json`): `{"file", "size", "animations": [{"name", "frames", "bones"}]}`.

use std::ffi::OsString;
use std::path::PathBuf;

use serde_json::json;

use crate::anim;
use crate::args::Args;
use crate::cx::BuilderCx;
use crate::error::{Error, Result};
use crate::out::Out;

/// Runs `mod anim`.
pub(crate) fn run(args: &[OsString], _cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("anim", args, &["--loop"], &["--out", "--fps", "--name"])?;
    let [file] = a.at_most("anim", 1)? else {
        return Err(Error::Usage("mod anim: one glTF file (.gltf or .glb)".into()));
    };
    let fps =
        match a.value("--fps") {
            None => 30.0,
            Some(v) => v.parse::<f64>().ok().filter(|f| f.is_finite() && *f > 0.0 && *f <= 240.0).ok_or_else(|| {
                Error::Usage(format!("mod anim: --fps {v}: frames a second, above 0 and at most 240"))
            })?,
        };
    let src = PathBuf::from(file);
    let target = a.value("--out").map_or_else(
        || {
            let lower = file.to_ascii_lowercase();
            let stem = if lower.ends_with(".gltf") || lower.ends_with(".glb") {
                &file[..file.rfind('.').unwrap_or(file.len())]
            } else {
                file.as_str()
            };
            PathBuf::from(format!("{stem}.anim.bfres"))
        },
        PathBuf::from,
    );
    let name = a.value("--name").map_or_else(|| anim::name_of(&target), str::to_owned);
    let anims = anim::read_gltf(&src)
        .and_then(|g| anim::sample_gltf(&g, fps, &src.display().to_string()))
        .map_err(Error::Failed)?;
    let bytes = anim::write_anim_file(&anims, &name, a.has("--loop")).map_err(Error::Failed)?;
    std::fs::write(&target, &bytes).map_err(|e| Error::io(&target, e))?;
    let list: Vec<String> =
        anims.iter().map(|x| format!("{} ({} frames, {} bones)", x.name, x.frames, x.bones())).collect();
    out.line(format!("wrote {}: {}", target.display(), list.join(", ")));
    out.result(json!({
        "file": target.display().to_string(), "size": bytes.len(),
        "animations": anims.iter().map(|x| json!({"name": x.name, "frames": x.frames, "bones": x.bones()}))
            .collect::<Vec<_>>(),
    }));
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::testing::{FakeBuilder, Scratch};

    #[test]
    fn the_examples_gltf_makes_its_file_again() {
        let ex = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/modding/examples/puffed-cucco/anims");
        let s = Scratch::new("anim-cmd");
        let gltf = s.path().join("puff.gltf");
        std::fs::copy(ex.join("puff.gltf"), &gltf).expect("copied");
        let have = std::fs::read(ex.join("puff.anim.bfres")).expect("the example's file");
        let g = gltf.to_string_lossy().into_owned();
        let b = FakeBuilder::new("anim-cmd");
        let (r, text) = b.run(&["anim", &g]);
        assert!(r.is_ok(), "{text}");
        let plain = std::fs::read(s.path().join("puff.anim.bfres")).expect("written");
        let (r, text) = b.run(&["anim", &g, "--loop"]);
        assert!(r.is_ok(), "{text}");
        let looping = std::fs::read(s.path().join("puff.anim.bfres")).expect("written");
        assert!(plain == have || looping == have, "the example's bytes, made again");
        assert!(matches!(b.run(&["anim"]).0, Err(crate::Error::Usage(_))));
        assert!(matches!(b.run(&["anim", &g, "--fps", "0"]).0, Err(crate::Error::Usage(_))));
    }
}
