//! The game's message boxes, which the builder shows for it: the sandboxed game runs no program (SDL's boxes on
//! Wayland run zenity). The game asks over the channel (build_driver::channel's `message_box`).

/// The most message boxes a run of the game has the builder show: a game that asks for more is said no, so a
/// hostile one cannot bury the desktop in them.
pub const MAX: u32 = 3;

/// A game's message box as the builder shows it: its title always the game's (`Claysong: ...`), its text at most
/// 4 KiB, neither with a NUL or another control character but a line's end. `None` refused.
#[must_use]
pub fn text(title: &str, text: &str) -> Option<(String, String)> {
    let bad =
        |s: &str, keep_lines: bool| s.chars().any(|c| c.is_control() && !(keep_lines && matches!(c, '\n' | '\t')));
    if title.len() > 128 || text.is_empty() || text.len() > 4096 || bad(title, false) || bad(text, true) {
        return None;
    }
    let title = title.strip_prefix("Claysong").map_or(title, |t| t.trim_start_matches([':', ' ']));
    let title = if title.is_empty() { "Claysong".to_owned() } else { format!("Claysong: {title}") };
    Some((title, text.to_owned()))
}

/// The message box shown (SDL3's `SDL_ShowSimpleMessageBox`, a warning's, until it is closed): whether it was.
#[must_use]
pub fn show(title: &str, text: &str) -> bool {
    crate::pads::sdl_message_box(title, text)
}

#[cfg(test)]
mod tests {
    use super::text;

    #[test]
    fn a_game_s_message_box_is_always_the_game_s() {
        assert_eq!(text("graphics card", "a\nb").unwrap().0, "Claysong: graphics card");
        assert_eq!(text("Claysong", "t").unwrap().0, "Claysong");
        assert_eq!(text("Claysong: out of memory", "t").unwrap().0, "Claysong: out of memory");
        assert!(text("t", "").is_none() && text("t", &"x".repeat(4097)).is_none());
        assert!(text("a\nb", "t").is_none() && text("t", "a\u{1b}[2J").is_none());
        assert!(text(&"t".repeat(129), "t").is_none());
    }
}
