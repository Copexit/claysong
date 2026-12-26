//! The Insert menu's two questions, the game's own: the Output resolution's live preview (asked of the
//! renderer, which stages it and keeps its clock; kept, put back, or refused before it showed, then set as any change
//! that waits for a restart) and the restart question asked when the player closes the menu with settings a restart
//! applies (Later keeps them for the next start and is not asked again until they change). `claysong/settings-host`
//! drives it each frame and hands its answers in; the renderer is reached through `host_sys::settings_connection`. The state
//! here is plain data, so each branch is checked game-free.

/// The one size the preview takes, from [`PREVIEW_FROM`] (`host/nvn_native.c` nvn_output_preview_request).
pub const PREVIEW_SIZE: (u32, u32) = (1024, 576);
/// The output size the preview starts from.
pub const PREVIEW_FROM: (u32, u32) = (1280, 720);

/// What a kept or refused preview sets: the Output resolution row's value, or the Custom output size field's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// The row's value (the renderer's choice of the size).
    Row(i32),
    /// The field's text (`"1024x576"`).
    Field(String),
}

/// What the menu does next, from a poll or an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Put the preview back (its renderer's revert), nothing set.
    Revert,
    /// Kept: ask the renderer to keep it; when it takes it, set the target (and the size runs now).
    Keep(Target, (u32, u32)),
    /// Refused before it showed: set the target as any change, which waits for a restart.
    Fallback(Target),
    /// Restart now.
    Restart,
    /// Later: the menu closes, these settings not asked for again until they change.
    Later,
}

/// A preview under way.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Pending {
    target: Target,
    size: (u32, u32),
    seconds: i32,
}

/// The menu's questions as the game keeps them.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MenuFlow {
    preview: Option<Pending>,
    /// The size a kept preview runs with now (the start's until one is kept).
    kept: Option<(u32, u32)>,
    /// The settings the player said Later to.
    declined: Option<Vec<String>>,
    /// Whether the renderer holds the menu's close for the restart question now.
    pub held: bool,
    /// Auto (this PC)'s sets this run as last seen ([`Self::auto_set`]).
    auto_seen: u32,
    /// Auto (this PC) set its rows and the menu has not opened since: what a restart applies is its, said Later to.
    auto_later: bool,
}

impl MenuFlow {
    /// Whether a change to `size` is asked as a preview: the one size from the one the game runs at, handheld off,
    /// the size not the environment's, and no preview under way.
    #[must_use]
    pub fn wants_preview(&self, size: (u32, u32), started: (u32, u32), handheld: bool, env_held: bool) -> bool {
        self.preview.is_none()
            && size == PREVIEW_SIZE
            && self.running(started) == PREVIEW_FROM
            && !handheld
            && !env_held
    }

    /// The output size the game runs at: a kept preview's, else the start's.
    #[must_use]
    pub fn running(&self, started: (u32, u32)) -> (u32, u32) {
        self.kept.unwrap_or(started)
    }

    /// The renderer took the preview of `size`, for `target`.
    pub fn start(&mut self, target: Target, size: (u32, u32)) {
        self.preview = Some(Pending { target, size, seconds: -1 });
    }

    /// Whether a preview is under way (asked for, shown, or ending).
    #[must_use]
    pub fn previewing(&self) -> bool {
        self.preview.is_some()
    }

    /// A frame's look at the preview: the renderer's `seconds` (-1 waiting, positive shown, -2 ended, 0 refused) and
    /// whether the menu is open. Ended or closed while it waits: put back; refused before it showed: the fallback.
    pub fn poll(&mut self, seconds: i32, menu_open: bool) -> Option<Effect> {
        let p = self.preview.as_mut()?;
        match seconds {
            -2 => {
                self.preview = None;
                Some(Effect::Revert)
            }
            0 => {
                let target = self.preview.take().map(|p| p.target)?;
                Some(Effect::Fallback(target))
            }
            -1 if !menu_open => {
                self.preview = None;
                Some(Effect::Revert)
            }
            s => {
                p.seconds = s;
                None
            }
        }
    }

    /// The size a kept preview runs with from now (the renderer took the keep).
    pub fn kept(&mut self, size: (u32, u32)) {
        self.kept = Some(size);
    }

    /// A frame's look at Auto (this PC): `count` its sets this run, `pending` what a restart applies now, `menu_open`
    /// whether the menu is open. Auto's rows are set before the player sees them (a first start, the hardware changed):
    /// what a restart applies then is said Later to, so the first close of the menu does not ask for it. Until the menu
    /// opens it follows `pending` (the rows reach the snapshot over a few frames); a change the player makes after
    /// that is asked for as any.
    pub fn auto_set(&mut self, count: u32, pending: &[String], menu_open: bool) {
        if count != self.auto_seen {
            self.auto_seen = count;
            self.auto_later = true;
        }
        if !self.auto_later {
            return;
        }
        if menu_open {
            self.auto_later = false;
        } else if !pending.is_empty() {
            self.declined = Some(pending.to_vec());
        }
    }

    /// Whether closing the menu asks to restart: something a restart applies, not what the player said Later to.
    #[must_use]
    pub fn should_ask(&self, pending: &[String]) -> bool {
        !pending.is_empty() && self.declined.as_deref() != Some(pending)
    }

    /// The question the menu shows: `"keep"` and its seconds while a preview shows, `"restart"` once the player closed
    /// the menu (`close_asked`) with something to ask, else none.
    #[must_use]
    pub fn question(&self, close_asked: bool, pending: &[String]) -> (&'static str, i32) {
        match &self.preview {
            Some(p) if p.seconds > 0 => ("keep", p.seconds),
            _ if close_asked && self.should_ask(pending) => ("restart", 0),
            _ => ("", 0),
        }
    }

    /// The player's answer to the question shown (`yes` the first button): the preview's Keep or No, the restart's
    /// Restart now or Later. `None`: no question waits.
    pub fn answer(&mut self, yes: bool, close_asked: bool, pending: &[String]) -> Option<Effect> {
        if let Some(p) = self.preview.as_ref().filter(|p| p.seconds > 0) {
            let effect = if yes { Effect::Keep(p.target.clone(), p.size) } else { Effect::Revert };
            self.preview = None;
            return Some(effect);
        }
        if !(close_asked && self.should_ask(pending)) {
            return None;
        }
        if yes {
            Some(Effect::Restart)
        } else {
            self.declined = Some(pending.to_vec());
            Some(Effect::Later)
        }
    }
}

/// A size's text, `"WxH"` (the renderer's texts of the Output resolution's values start with it), `None` for none.
#[must_use]
pub fn size_of(text: &str) -> Option<(u32, u32)> {
    let english = text.split('\u{1f}').next().unwrap_or("");
    let (w, rest) = english.split_once('x')?;
    let h: String = rest.chars().take_while(char::is_ascii_digit).collect();
    Some((w.trim().parse().ok()?, h.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn previewing() -> MenuFlow {
        let mut f = MenuFlow::default();
        assert!(f.wants_preview(PREVIEW_SIZE, PREVIEW_FROM, false, false));
        f.start(Target::Row(4), PREVIEW_SIZE);
        f
    }

    #[test]
    fn auto_this_pcs_restart_rows_are_said_later_to_until_the_menu_opens() {
        let rows = |k: &[&str]| k.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let mut f = MenuFlow::default();
        f.auto_set(0, &rows(&["dlss"]), false);
        assert!(f.should_ask(&rows(&["dlss"])), "no Auto yet: a change is asked for");
        f.auto_set(1, &[], false);
        f.auto_set(1, &rows(&["dlss"]), false);
        f.auto_set(1, &rows(&["dlss", "shadow_res"]), false);
        assert!(!f.should_ask(&rows(&["dlss", "shadow_res"])), "Auto's rows, as they reach the snapshot: Later");
        f.auto_set(1, &rows(&["dlss", "shadow_res"]), true);
        assert_eq!(f.question(true, &rows(&["dlss", "shadow_res"])), ("", 0), "the first close asks nothing");
        f.auto_set(1, &rows(&["dlss", "shadow_res", "msaa"]), true);
        assert!(f.should_ask(&rows(&["dlss", "shadow_res", "msaa"])), "the player's own change, once open: asked");
        f.auto_set(2, &rows(&["dlss", "shadow_res", "msaa"]), false);
        assert!(!f.should_ask(&rows(&["dlss", "shadow_res", "msaa"])), "Auto again (the hardware changed): Later");
    }

    #[test]
    fn only_the_one_size_from_the_one_size_is_previewed() {
        let f = MenuFlow::default();
        assert!(!f.wants_preview((1920, 1080), PREVIEW_FROM, false, false), "another size: a restart's");
        assert!(!f.wants_preview(PREVIEW_SIZE, (2048, 1152), false, false), "from another size");
        assert!(!f.wants_preview(PREVIEW_SIZE, PREVIEW_FROM, true, false), "handheld");
        assert!(!f.wants_preview(PREVIEW_SIZE, PREVIEW_FROM, false, true), "the environment's size");
        let f = previewing();
        assert!(!f.wants_preview(PREVIEW_SIZE, PREVIEW_FROM, false, false), "one at a time");
    }

    #[test]
    fn a_shown_preview_is_kept_or_put_back_by_the_answer() {
        let mut f = previewing();
        assert_eq!(f.poll(-1, true), None, "waiting");
        assert_eq!(f.question(false, &[]), ("", 0));
        assert_eq!(f.poll(9, true), None, "shown");
        assert_eq!(f.question(false, &[]), ("keep", 9));
        assert_eq!(f.answer(true, false, &[]), Some(Effect::Keep(Target::Row(4), PREVIEW_SIZE)));
        assert!(!f.previewing());
        f.kept(PREVIEW_SIZE);
        assert_eq!(f.running(PREVIEW_FROM), PREVIEW_SIZE, "the size runs now: no preview back from it");
        assert!(!f.wants_preview(PREVIEW_SIZE, PREVIEW_FROM, false, false));
        let mut f = previewing();
        f.poll(5, true);
        assert_eq!(f.answer(false, false, &[]), Some(Effect::Revert), "No");
    }

    #[test]
    fn a_preview_runs_out_closes_or_is_refused() {
        let mut f = previewing();
        f.poll(3, true);
        assert_eq!(f.poll(-2, true), Some(Effect::Revert), "its time ran out");
        let mut f = previewing();
        assert_eq!(f.poll(-1, false), Some(Effect::Revert), "the menu closed while it waited");
        let mut f = MenuFlow::default();
        f.start(Target::Field("1024x576".into()), PREVIEW_SIZE);
        assert_eq!(f.poll(0, true), Some(Effect::Fallback(Target::Field("1024x576".into()))), "refused: a restart's");
        assert_eq!(f.poll(0, true), None);
    }

    #[test]
    fn the_restart_is_asked_at_the_close_and_later_until_it_changes() {
        let mut f = MenuFlow::default();
        let one = vec!["gpu_device".to_owned()];
        assert!(!f.should_ask(&[]));
        assert!(f.should_ask(&one));
        assert_eq!(f.question(false, &one), ("", 0), "not before the player closes");
        assert_eq!(f.question(true, &one), ("restart", 0));
        assert_eq!(f.answer(false, true, &one), Some(Effect::Later));
        assert!(!f.should_ask(&one), "Later: not asked again");
        let two = vec!["gpu_device".to_owned(), "audio_output".to_owned()];
        assert!(f.should_ask(&two), "until they change");
        assert_eq!(f.answer(true, true, &two), Some(Effect::Restart));
        assert_eq!(f.answer(true, false, &two), None, "no question without the close");
    }

    #[test]
    fn a_size_is_read_from_its_text() {
        assert_eq!(size_of("1024x576"), Some((1024, 576)));
        assert_eq!(size_of("1024x576 (16:9)\u{1f}{\"key\":\"%ux%u\"}"), Some((1024, 576)));
        assert_eq!(size_of("Game's (2048x1152)"), None);
    }
}
