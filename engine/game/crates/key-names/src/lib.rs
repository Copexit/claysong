//! The keys' names, one table for every reader: a Keybind's name of a Windows virtual key (what a keybind setting and a
//! binding keep: `"F6"`, `"A"`, `"PageUp"`, `"MouseRight"`), the key a name stands for, and the name the Controls grid
//! shows (a text the menu translates: `"Page Up"`, `"Right click"`). The UI's Keybind (`game-ui`), the manifest's check
//! of a keybind's key (`api`), the host's key reads (`host-sys`) and the renderer (it is sent codes, never names) all
//! take it from here.
//!
//! Beside the named ones: `A` to `Z` and `0` to `9` (their own codes), `F1` to `F24`, `Num0` to `Num9`.

/// One named key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Named {
    /// Its Windows virtual-key code.
    pub vk: u16,
    /// Its name as a Keybind gives it and a setting keeps it.
    pub name: &'static str,
    /// Its name as the Controls grid shows it (`None`: `Key %d`, its number).
    pub shown: Option<&'static str>,
}

const fn k(vk: u16, name: &'static str, shown: Option<&'static str>) -> Named {
    Named { vk, name, shown }
}

/// The keys named by a word or a sign (the mouse's buttons too: a binding may be one).
pub const NAMED: [Named; 44] = [
    k(0x01, "MouseLeft", Some("Left click")),
    k(0x02, "MouseRight", Some("Right click")),
    k(0x04, "MouseMiddle", Some("Middle click")),
    k(0x05, "Mouse4", Some("Mouse 4")),
    k(0x06, "Mouse5", Some("Mouse 5")),
    k(0x08, "Backspace", Some("Backspace")),
    k(0x09, "Tab", Some("Tab")),
    k(0x0D, "Enter", Some("Enter")),
    k(0x10, "Shift", Some("Shift")),
    k(0x11, "Ctrl", Some("Ctrl")),
    k(0x12, "Alt", Some("Alt")),
    k(0x14, "CapsLock", Some("Caps Lock")),
    k(0x20, "Space", Some("Space")),
    k(0x21, "PageUp", Some("Page Up")),
    k(0x22, "PageDown", Some("Page Down")),
    k(0x23, "End", Some("End")),
    k(0x24, "Home", Some("Home")),
    k(0x25, "Left", Some("Left")),
    k(0x26, "Up", Some("Up")),
    k(0x27, "Right", Some("Right")),
    k(0x28, "Down", Some("Down")),
    k(0x2E, "Delete", None),
    k(0x6A, "Num*", Some("Num *")),
    k(0x6B, "Num+", Some("Num +")),
    k(0x6D, "Num-", Some("Num -")),
    k(0x6E, "Num.", Some("Num .")),
    k(0x6F, "Num/", Some("Num /")),
    k(0xA0, "LShift", Some("Left Shift")),
    k(0xA1, "RShift", Some("Right Shift")),
    k(0xA2, "LCtrl", Some("Left Ctrl")),
    k(0xA3, "RCtrl", Some("Right Ctrl")),
    k(0xA4, "LAlt", Some("Left Alt")),
    k(0xA5, "RAlt", Some("Right Alt")),
    k(0xBA, ";", Some(";")),
    k(0xBB, "=", Some("=")),
    k(0xBC, ",", Some(",")),
    k(0xBD, "-", Some("-")),
    k(0xBE, ".", Some(".")),
    k(0xBF, "/", Some("/")),
    k(0xC0, "`", Some("`")),
    k(0xDB, "[", Some("[")),
    k(0xDC, "\\", Some("\\")),
    k(0xDD, "]", Some("]")),
    k(0xDE, "'", Some("'")),
];

/// The mouse's buttons by the UI's button bits (left 1, right 2, middle 4): their codes.
pub const MOUSE: [(u32, u16); 3] = [(1, 0x01), (2, 0x02), (4, 0x04)];

/// A key's name as a Keybind gives it (`"A"`, `"F5"`, `"Num3"`, `"LShift"`, `"MouseRight"`), `None` for a code with
/// none.
#[must_use]
pub fn name(vk: u16) -> Option<String> {
    let c = u8::try_from(vk).ok()?;
    if c.is_ascii_uppercase() || c.is_ascii_digit() {
        return Some(char::from(c).to_string());
    }
    if (0x70..=0x87).contains(&c) {
        return Some(format!("F{}", c - 0x6F));
    }
    if (0x60..=0x69).contains(&c) {
        return Some(format!("Num{}", c - 0x60));
    }
    NAMED.iter().find(|n| n.vk == vk).map(|n| n.name.to_owned())
}

/// The code of a key's name ([`name`]'s), `None` for a name that is none.
#[must_use]
pub fn vk(name: &str) -> Option<u16> {
    let b = name.as_bytes();
    match b {
        [] => None,
        [c] if c.is_ascii_uppercase() || c.is_ascii_digit() => Some(u16::from(*c)),
        [b'F', d @ b'1'..=b'9', rest @ ..] => {
            let n = match rest {
                [] => u16::from(d - b'0'),
                [e @ b'0'..=b'9'] => u16::from(d - b'0') * 10 + u16::from(e - b'0'),
                _ => return None,
            };
            (1..=24).contains(&n).then_some(0x6F + n)
        }
        [b'N', b'u', b'm', d @ b'0'..=b'9'] => Some(0x60 + u16::from(d - b'0')),
        _ => NAMED.iter().find(|n| n.name == name).map(|n| n.vk),
    }
}

/// Whether `name` is a key's name.
#[must_use]
pub fn is_name(name: &str) -> bool {
    vk(name).is_some()
}

/// A key's name as the Controls grid shows it (`"F7"`, `"Num 3"`, `"Page Up"`, `"Left click"`), `None` for one with no
/// name of its own (shown `Key %d`).
#[must_use]
pub fn shown(vk: u16) -> Option<String> {
    let c = u8::try_from(vk).ok()?;
    if c.is_ascii_uppercase() || c.is_ascii_digit() {
        return Some(char::from(c).to_string());
    }
    if (0x70..=0x87).contains(&c) {
        return Some(format!("F{}", c - 0x6F));
    }
    if (0x60..=0x69).contains(&c) {
        return Some(format!("Num {}", c - 0x60));
    }
    NAMED.iter().find(|n| n.vk == vk).and_then(|n| n.shown).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_is_its_keys_and_back() {
        for code in 1..=0xFEu16 {
            if let Some(n) = name(code) {
                assert_eq!(vk(&n), Some(code), "{n}");
            }
        }
        for n in NAMED {
            assert_eq!(name(n.vk).as_deref(), Some(n.name));
        }
        assert_eq!(vk("F24"), Some(0x87));
        assert_eq!((vk("F25"), vk("F0"), vk("a"), vk("")), (None, None, None, None));
    }

    #[test]
    fn the_keys_a_keybind_could_not_name_have_names() {
        // (B13: Shift, Ctrl, Alt, Caps Lock and the mouse's buttons, some of them defaults)
        for (code, n) in [
            (0x10, "Shift"),
            (0x11, "Ctrl"),
            (0x12, "Alt"),
            (0x14, "CapsLock"),
            (0x01, "MouseLeft"),
            (0x02, "MouseRight"),
        ] {
            assert_eq!(name(code).as_deref(), Some(n));
        }
        assert_eq!(shown(0x02).as_deref(), Some("Right click"));
        assert_eq!(shown(0x63).as_deref(), Some("Num 3"));
        assert_eq!(shown(0xA1).as_deref(), Some("Right Shift"));
        assert_eq!(shown(0x07), None);
    }
}
