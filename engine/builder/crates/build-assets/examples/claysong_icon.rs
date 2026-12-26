//! Claysong's logo files from one picture, the largest there is: `assets/claysong.png` (the picture fitted in a
//! transparent 512 square, 8-bit RGBA, as the start-up screen's logo reads it) and `assets/claysong.ico` (the picture
//! itself at each of [`icon::SIZES`], each resampled once from it, the way the builder makes an exe's icon). Without a
//! picture, it remakes the `.ico` from the PNG already there. `icon::tests::claysongs_ico_is_its_png` checks the two
//! agree.
//!
//! ```text
//! cargo run -p build-assets --example claysong_icon -- [<picture.png>] [--root <tree>]
//! ```

use build_assets::icon;
use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut root, mut picture) = (PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.."), None);
    let usage = || -> ! {
        eprintln!("usage: claysong_icon [<picture.png>] [--root <tree>]");
        std::process::exit(2);
    };
    while let Some(a) = args.next() {
        match a.as_str() {
            "--root" => root = PathBuf::from(args.next().unwrap_or_else(|| usage())),
            _ if !a.starts_with('-') && picture.is_none() => picture = Some(PathBuf::from(a)),
            _ => usage(),
        }
    }
    let fail = |e: &dyn std::fmt::Display| -> ! {
        eprintln!("claysong_icon: {e}");
        std::process::exit(1);
    };
    let png_path = root.join("assets/claysong.png");
    let im = match picture {
        Some(p) => {
            let bytes = std::fs::read(&p).unwrap_or_else(|e| fail(&format!("{}: {e}", p.display())));
            let im = icon::decode(&bytes, "the picture").unwrap_or_else(|e| fail(&e));
            std::fs::write(&png_path, icon::square(&im, 512).png()).unwrap_or_else(|e| fail(&e));
            im
        }
        None => {
            let bytes = std::fs::read(&png_path).unwrap_or_else(|e| fail(&format!("{}: {e}", png_path.display())));
            icon::decode(&bytes, "assets/claysong.png").unwrap_or_else(|e| fail(&e))
        }
    };
    // (each size from the picture itself: one resampling, not the 512 PNG's again)
    std::fs::write(root.join("assets/claysong.ico"), icon::ico_of(&icon::images_of(&im))).unwrap_or_else(|e| fail(&e));
}
