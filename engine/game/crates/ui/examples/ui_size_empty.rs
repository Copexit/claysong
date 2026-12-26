//! The baseline of `ui_size`: the same program's start and JSON, without UI.

fn main() {
    let text = std::env::args().nth(1).unwrap_or_default();
    let v = serde_json::json!([["text", 2, text]]);
    println!("{}", v.as_array().map_or(0, Vec::len));
}
