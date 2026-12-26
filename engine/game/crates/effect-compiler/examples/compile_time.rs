//! How long a cold compile of screen effects takes, as the game's first start after a change pays it:
//! `cargo run --release -p effect-compiler --example compile_time -- <file.glsl>...` prints each file's milliseconds
//! (no cache) and the total.

use std::time::Instant;

fn main() {
    let mut total = 0.0;
    for path in std::env::args().skip(1) {
        let source = match std::fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("{path}: {e}");
                std::process::exit(1);
            }
        };
        let name = path.rsplit('/').next().unwrap_or(&path);
        let t = Instant::now();
        let r = effect_compiler::compile(&source, name);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        total += ms;
        match r {
            Ok(w) => println!("{path}: {ms:.1} ms, {} words", w.len()),
            Err(e) => {
                println!("{path}: {ms:.1} ms, failed:{e}");
                std::process::exit(1);
            }
        }
    }
    println!("total: {total:.1} ms");
}
