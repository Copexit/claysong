//! The switch table (gpu/vk/switches.def) read at the builder's compile time: parsed here (`game_env::def`, as
//! switches.h's macros take it; a table it cannot read stops the build) and written as Rust for `game_env::switches`.

#[path = "src/game_env/def.rs"]
mod def;

fn main() {
    let manifest = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets it"));
    let path = manifest.join("../../../gpu/vk/switches.def");
    println!("cargo:rerun-if-changed={}", path.display());
    println!("cargo:rerun-if-changed=src/game_env/def.rs");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let entries = def::parse(&text).unwrap_or_else(|e| panic!("gpu/vk/switches.def: {e}"));
    let mut rows = String::from("/// The table's `SW` rows, in its order.\npub static ROWS: &[Row] = &[\n");
    let mut gone = String::from("/// The table's `GONE` rows, in its order.\npub static GONE: &[Gone] = &[\n");
    let mut settings = String::from(
        "/// The table's `SETTING` rows, in its order: a switch and the setting it sets.\npub static SETTINGS: &[(&str, &str)] = &[\n",
    );
    for e in &entries {
        match e {
            def::Entry::Sw { name, kind, ty } => {
                let ty = match ty.as_str() {
                    "bool" => "Bool",
                    "int" => "Int",
                    "float" => "Float",
                    "string" => "String",
                    _ => "Enum",
                };
                rows.push_str(&format!("    Row {{ name: {name:?}, kind: {kind:?}, ty: Type::{ty} }},\n"));
            }
            def::Entry::Gone { name, since, became } => {
                gone.push_str(&format!("    Gone {{ name: {name:?}, since: {since:?}, became: {became:?} }},\n"));
            }
            def::Entry::Setting { name, setting } => settings.push_str(&format!("    ({name:?}, {setting:?}),\n")),
        }
    }
    rows.push_str("];\n");
    gone.push_str("];\n");
    settings.push_str("];\n");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets it")).join("switches_table.rs");
    std::fs::write(&out, rows + &gone + &settings).unwrap_or_else(|e| panic!("{}: {e}", out.display()));
}
