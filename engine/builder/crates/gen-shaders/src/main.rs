//! `gen-shaders`: Claysong's own shaders compiled, or checked (the `gen_shaders` library; `mise run shaders`).

use gen_shaders::Set;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "usage: gen-shaders [all|fsr3|host|builtin|mods] [--check] [--pinned] [--glslang <exe>]
                   [--spirv-val <exe>] [--root <tree>]

  all (the default)  every set, then gen/shaders/STAMP; nothing is written when STAMP says the outputs are current
  --check            compile twice and compare, writing nothing
  --glslang          glslang's program (default: the PATH's glslangValidator, then glslang)
  --pinned           without --glslang: only the version tools.lock pins (CLAYSONG_GLSLANG, the tree's
                     toolchain/glslang, the PATH's); none: exit status 3
  --spirv-val        with --check: validate each FSR 3.1 module with it
  --root             the tree (default: the current folder)";

/// `--pinned`'s exit status when there is none.
const NO_PINNED: u8 = 3;

fn main() -> ExitCode {
    let (mut sets, mut check, mut only_pinned) = (Set::ALL.to_vec(), false, false);
    let (mut glslang, mut spirv_val, mut root) = (None, None, PathBuf::from("."));
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().unwrap_or_else(|| usage(&format!("{arg} needs a value")));
        match arg.as_str() {
            "all" => sets = Set::ALL.to_vec(),
            "--check" => check = true,
            "--pinned" => only_pinned = true,
            "--glslang" => glslang = Some(value()),
            "--spirv-val" => spirv_val = Some(value()),
            "--root" => root = value().into(),
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            name => match Set::ALL.into_iter().find(|s| s.name() == name) {
                Some(set) => sets = vec![set],
                None => usage(&format!("{name}: no such set or option")),
            },
        }
    }
    let program = |name: &str| gen_shaders::on_path(name).unwrap_or_else(|| usage(&format!("no program {name}")));
    let glslang = match (glslang, only_pinned) {
        (Some(name), _) => program(&name),
        (None, true) => match gen_shaders::pinned(&root) {
            Some(g) => g,
            None => {
                let version = gen_shaders::pinned_version(&root).unwrap_or_else(|| "in tools.lock".into());
                eprintln!("gen-shaders: no glslang {version} (mise run tools)");
                return ExitCode::from(NO_PINNED);
            }
        },
        (None, false) => gen_shaders::any_glslang()
            .unwrap_or_else(|| usage("glslang not found; pass --glslang with its executable path")),
    };
    match run(&root, &glslang, &sets, check, spirv_val.map(|v| program(&v)).as_deref()) {
        Ok(said) => {
            println!("{said}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("gen-shaders: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(root: &Path, glslang: &Path, sets: &[Set], check: bool, spirv_val: Option<&Path>) -> Result<String, String> {
    if check {
        let n = gen_shaders::check(root, glslang, sets, spirv_val)?;
        return Ok(format!("{n} shaders compile, the same bytes twice"));
    }
    Ok(match gen_shaders::make(root, glslang, sets)? {
        0 => "gen/shaders: current (STAMP)".into(),
        n => format!("wrote {n} shaders"),
    })
}

fn usage(why: &str) -> ! {
    eprintln!("gen-shaders: {why}\n{USAGE}");
    std::process::exit(2)
}
