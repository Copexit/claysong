//! The player's settings file's lines (`settings.toml`, which `longshot-game`'s `settings_file` writes as one table per
//! mod), as the game side reads and writes them: the settings kept there (`Store::Options`).
//!
//! `longshot-game` implements [`OptionsFile`] over it; the native sides read the values from its snapshot, never a line.
//! Each line is `key=text`, the game side's values written in these forms:
//!
//! | Setting | Text |
//! |---|---|
//! | toggle | `1` or `0` (`true` and `false` read too) |
//! | choice, slider | the whole number |
//! | number | the number, shortest form |
//! | text, colour | the text as it is (a colour `#rrggbb`) |
//! | keybind | `<key>` or `<key>+<pad>`, `+<pad>` for a button alone, empty for none |

use std::collections::BTreeMap;
use std::sync::Mutex;

/// The options file's lines, by key. Any thread (the menu's sets them too).
pub trait OptionsFile: Send + Sync {
    /// The text after `key=`, `None` when the file has no such line.
    fn line(&self, key: &str) -> Option<String>;
    /// The line set (made when missing), and the file written again at the renderer's next write.
    fn set_line(&self, key: &str, text: &str);
    /// The mod whose setting `key`'s line is: the file keeps each mod's lines under its id (`settings.toml`). A file
    /// that groups nothing leaves it.
    fn owned_by(&self, _key: &str, _mod_id: &str) {}
    /// Whether the run sets `key`'s line over the file (`--set`, `--settings`, `LONGSHOT_SET`): its row is locked,
    /// [`SET_BY_RUN`] saying why.
    fn set_by_run(&self, _key: &str) -> bool {
        false
    }
}

/// Why a row the run sets is locked.
pub const SET_BY_RUN: &str = "Set by the command line (--set, --settings or LONGSHOT_SET) for this run: not saved.";

/// An options file in memory, for tests and for a run with none.
#[derive(Debug, Default)]
pub struct MemOptions {
    lines: Mutex<BTreeMap<String, String>>,
}

impl MemOptions {
    /// A file of these lines.
    #[must_use]
    pub fn with(lines: &[(&str, &str)]) -> Self {
        Self { lines: Mutex::new(lines.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()) }
    }
}

impl OptionsFile for MemOptions {
    fn line(&self, key: &str) -> Option<String> {
        self.lines.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(key).cloned()
    }

    fn set_line(&self, key: &str, text: &str) {
        self.lines.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(key.to_owned(), text.to_owned());
    }
}
