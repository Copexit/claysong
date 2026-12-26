//! UI's binary-size probe (game/DESIGN.md, "The spike's metrics"): links everything a frame of the game's uses
//! (styles, taffy, parley with its fonts and data, skrifa and zeno, lyon, the draw list). Its size less `ui_size_empty`'s, both
//! built with `--profile game`, is what UI adds to the game; with `--no-default-features`, without parley's
//! dictionary line breaking for CJK and Southeast Asian scripts.

use std::sync::Arc;

use game_ui::core::{Core, Msg};
use game_ui::input::Input;
use game_ui::shadow::{Grants, Shadow};

fn main() {
    let text = std::env::args().nth(1).unwrap_or_else(|| "Hello, フォレストフォーク, غابة".into());
    let batch = serde_json::json!([
        ["style", 1, {"padding": 8, "background": "$surface", "borderRadius": 6}],
        ["create", 1, "Window", {"title": "Size"}], ["create", 2, "Text", {"style": 1}], ["text", 2, text],
        ["create", 3, "Canvas", null], ["draw", 3, [["circle", 10, 10, 8, "$accent", null, 2]]],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["mount", 1, "window", {"focus": true}]
    ]);
    let all = Grants { hud: true, window: true, settings: true, world: true };
    let changes = Shadow::default().commit(&batch, all, &|_| Ok(())).unwrap_or_default();
    let mut core = Core::new();
    core.apply(Msg::Batch { mod_serial: 1, id: Arc::from("size"), name: Arc::from("size"), changes });
    let f = core.tick(&Input::default(), 1920, 1080);
    println!("{}", f.map_or(0, |f| f.list.quads.len()));
}
