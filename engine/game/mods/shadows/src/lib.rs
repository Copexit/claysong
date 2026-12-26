//! Shadows, a system mod: the sun's shadow maps at the game's own larger sizes, and the nearest one kept steady near
//! Hero.
//!
//! The game's side of both is [`hooks`], at the mod's own sites (`sites.toml`); this crate is the mod around it: its settings, and handlers on
//! the three sites (`shadow.cascadeSize`, `shadow.fitBasis`, `shadow.fitBox`), which are not outcome sites, so the
//! mod owns them itself (`hooks.unsafe`). Each handler is journaled: turning the mod off takes them away, and the game
//! fits and sizes its shadows as it shipped from the next frame (nothing is left written: the size is a register, the
//! basis rows and the box are the game's own values of that frame).
//!
//! **Shadow resolution** (`shadow_resolution`, the old `HOS_OPT_SHADOW_RES` 56): Auto, Game's, High (2200) or Highest
//! (3072). The handlers read the resolved size from an atomic the main thread stores at each change.
//!
//! **Steady sun shadows** (`shadow_steady_fit`, new): where the steady fit of the nearest cascade runs: Off, With
//! Highest (the default) or Always.
//!
//! **Wide pictures** (issue 2274, [`wide`] and [`splits`]): Highest is the game's 3072 at 16:9 and grows with a wider picture
//! (5120 at 32:9) when the render targets' pool was given room for it at boot (host/nn_applet.c), and the sun's
//! cascade splits move (cascade 0 ends at 15 m at 16:9, 12 m at 32:9; cascade 1 at 45 m) at a fourth site,
//! `shadow.fitSplits`. The switches `HOS_SHADOW_RES` and `HOS_SHADOW_SPLITS` (gpu/vk/switches.def), read at start,
//! keep the game's or force others.
//!
//! **The renderer's part** ([`draw`], `gfx.programs`): the tree-shadow mask evened out over frames
//! (`tree_shadow_smoothing`, `tree_shadow_radius`; was `RX_VK_MASK_BLEND` and `RX_VK_MASK_RADIUS`), and a depth bias on
//! the characters' shadow maps (`character_shadow_bias`, was `RX_VK_SHADOW_BIAS`) and the sun's (`sun_shadow_bias`, was
//! `RX_VK_CASCADE_BIAS`). Settings for the run alone, set with `LONGSHOT_SET=system/shadows:<key>=<value>`.

pub mod draw;
pub mod hooks;
pub mod layout;
pub mod splits;
pub mod wide;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use api::error::ApiResult;
use api::mods::{Mod, ModCx, ModError};
use api::settings::SettingValue;
use api::value::Handle;
use game_sites::SiteCx;
use guest::GuestCtx;
use hooks::{self as game, CascadeSize, FitMode, ShadowRes, SteadyFit};
use splits::SplitFit;
use wide::ResSwitch;

/// The mod's id.
pub const ID: &str = "system/shadows";

/// Shadow resolution's key (the menu row's).
pub const RESOLUTION: &str = "shadow_resolution";
/// Steady sun shadows' key.
pub const STEADY: &str = "shadow_steady_fit";

/// Tree shadow smoothing's key: the mask's history share in percent (0 off).
pub const MASK_BLEND: &str = "tree_shadow_smoothing";
/// Its history's bound's key.
pub const MASK_RADIUS: &str = "tree_shadow_radius";
/// The characters' shadow bias's key.
pub const CHARACTER_BIAS: &str = "character_shadow_bias";
/// The sun's shadow bias's key.
pub const SUN_BIAS: &str = "sun_shadow_bias";
/// The settings [`draw`] reads.
pub const DRAW_KEYS: [&str; 4] = [MASK_BLEND, MASK_RADIUS, CHARACTER_BIAS, SUN_BIAS];

/// `HOS_OPT_SHADOW_RES`, the row's old number. Not the row's legacy id: the old renderer answered it with the size
/// resolved (0 the game's, 1 2200, 2 3072), not the row's choice, and no input movie holds it (host/input_movie.c's
/// `MOVIE_OPTION_IDS`), so nothing maps one onto the other.
pub const LEGACY_RESOLUTION: u16 = 56;

/// The sites the mod's handlers use.
pub const SITES: [&str; 4] = ["shadow.cascadeSize", "shadow.fitSplits", "shadow.fitBasis", "shadow.fitBox"];

/// The lines kept for the log between two frames (the fit notes a few a minute; the rest are dropped).
pub const NOTES_KEPT: usize = 32;

/// The memory tier the renderer chose (its quality preset's, or Auto's for this PC): 1 Minimum (4 GB), 2 Low (6 GB),
/// 3 Balanced (8 GB), 4 High (12 GB) and up.
pub type Tier = u8;

/// Shadow resolution's Auto for a memory tier (`menu_shadow_res`'s): the game's on Minimum and Low, where 113 MB is a
/// lot, High on Balanced, Highest from High up; High for a tier not known.
#[must_use]
pub fn auto_resolution(tier: Option<Tier>) -> ShadowRes {
    match tier {
        Some(1 | 2) => ShadowRes::Game,
        Some(t) if t >= 4 => ShadowRes::Highest,
        _ => ShadowRes::High,
    }
}

/// The size the row's choice draws at (0 Auto, 1 Game's, 2 High, 3 Highest; anything else Auto, as the menu read it).
#[must_use]
pub fn resolution(choice: i64, tier: Option<Tier>) -> ShadowRes {
    resolution_with(choice, tier, None)
}

/// [`resolution`], a render-target recipe's size for `sunShadow` standing in for Auto (`recipe`: its level, 0 the
/// game's 1600, 1 2200, 2 3072; docs/modding/textures.md#recipes). A size the player chose wins.
#[must_use]
pub fn resolution_with(choice: i64, tier: Option<Tier>, recipe: Option<usize>) -> ShadowRes {
    match (choice, recipe) {
        (1, _) => ShadowRes::Game,
        (2, _) => ShadowRes::High,
        (3, _) => ShadowRes::Highest,
        (_, Some(level)) => ShadowRes::from_choice(i32::try_from(level).unwrap_or(0)),
        _ => auto_resolution(tier),
    }
}

/// The level a mod's render-target recipe gave the sun's shadows (`api::textures`), `None` when none sizes them.
#[must_use]
pub fn recipe_level() -> Option<usize> {
    api::textures::target_level(api::textures::SUN_SHADOW).map(|(level, _)| level)
}

/// The fit's mode for Steady sun shadows' choice (0 Off, 1 With Highest, 2 Always; anything else the default).
#[must_use]
pub fn fit_mode(choice: i64) -> FitMode {
    match choice {
        0 => FitMode::Off,
        2 => FitMode::Always,
        _ => FitMode::Highest,
    }
}

/// The memory tier for Auto: the one the renderer's Quality preset or Auto picked (`menu_shadow_res` read the same),
/// `None` before it knows one.
#[must_use]
pub fn memory_tier() -> Option<Tier> {
    // (the renderer's status: LsRendererStatus.memory_tier, 0 not known yet)
    let tier = host_sys::settings_connection::status().map_or(0, |s| i32::from(s.memory_tier));
    Tier::try_from(tier).ok().filter(|&t| t > 0)
}

fn res_code(r: ShadowRes) -> u8 {
    match r {
        ShadowRes::Game => 0,
        ShadowRes::High => 1,
        ShadowRes::Highest => 2,
    }
}

fn res_of(code: u8) -> ShadowRes {
    ShadowRes::from_choice(i32::from(code))
}

fn mode_code(m: FitMode) -> u8 {
    match m {
        FitMode::Off => 0,
        FitMode::Highest => 1,
        FitMode::Always => 2,
    }
}

/// What the handlers share with the main thread: the resolved settings (stored by the main thread, read with one load
/// at each hit), the steady fit's state (behind a lock its two handlers take once each, after
/// [`game::sun_cascade0`], which reads guest memory alone), and the lines the fit asks to log.
#[derive(Debug)]
pub struct Shared {
    res: AtomicU8,
    mode: AtomicU8,
    fit: Mutex<SteadyFit>,
    notes: Mutex<VecDeque<String>>,
    /// `HOS_SHADOW_RES`, read at start.
    res_switch: ResSwitch,
    /// The wide size last logged (0 none yet).
    told: AtomicU32,
    /// Last logged `HOS_P2_SHADOW_RES` value.
    p2_res_logged: AtomicU32,
    /// The moved splits' state.
    splits: Mutex<SplitFit>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    /// The game's size, fit and splits until the settings are read.
    #[must_use]
    pub fn new() -> Self {
        Self::with_switches(ResSwitch::Menu, [0.0, 0.0])
    }

    /// [`Shared::new`], with `HOS_SHADOW_RES` read and the splits to move to ([`splits::wanted`]).
    #[must_use]
    pub fn with_switches(res_switch: ResSwitch, split_want: [f64; 2]) -> Self {
        Self {
            res: AtomicU8::new(res_code(ShadowRes::Game)),
            mode: AtomicU8::new(mode_code(FitMode::Off)),
            fit: Mutex::new(SteadyFit::new()),
            notes: Mutex::new(VecDeque::new()),
            res_switch,
            told: AtomicU32::new(0),
            p2_res_logged: AtomicU32::new(0),
            splits: Mutex::new(SplitFit::new(split_want)),
        }
    }

    /// The settings resolved, from now on.
    pub fn set(&self, res: ShadowRes, mode: FitMode) {
        self.res.store(res_code(res), Ordering::Relaxed);
        self.mode.store(mode_code(mode), Ordering::Relaxed);
    }

    /// The size now.
    #[must_use]
    pub fn res(&self) -> ShadowRes {
        res_of(self.res.load(Ordering::Relaxed))
    }

    /// The fit's mode now.
    #[must_use]
    pub fn mode(&self) -> FitMode {
        match self.mode.load(Ordering::Relaxed) {
            0 => FitMode::Off,
            2 => FitMode::Always,
            _ => FitMode::Highest,
        }
    }

    fn note(&self, lines: impl IntoIterator<Item = String>) {
        let mut q = lock(&self.notes);
        for l in lines {
            if q.len() < NOTES_KEPT {
                q.push_back(l);
            }
        }
    }

    /// The lines to log since the last call.
    pub fn take_notes(&self) -> Vec<String> {
        lock(&self.notes).drain(..).collect()
    }

    /// `shadow.cascadeSize`: the sun's cascades raised to the size (Highest's grown for a wide picture when the
    /// render targets' pool has room for it).
    pub fn cascade_size(&self, g: &mut GuestCtx<'_>) {
        self.cascade_size_with(g, host_sys::info::shadow_res_granted());
    }

    /// [`Shared::cascade_size`], with the pool's room `granted` (0 none).
    pub fn cascade_size_with(&self, g: &mut GuestCtx<'_>, granted: u32) {
        let p2_res = host_sys::info::p2_shadow_res();
        let size = if p2_res >= 128 {
            let rounded = p2_res.min(layout::SIZE_HIGHEST) & !7;
            if self.p2_res_logged.swap(rounded, Ordering::Relaxed) != rounded {
                self.note([format!("shadow: HOS_P2_SHADOW_RES={rounded}")]);
            }
            Some(CascadeSize::Set(rounded))
        } else {
            if self.p2_res_logged.swap(0, Ordering::Relaxed) != 0 {
                self.note(["shadow: HOS_P2_SHADOW_RES=0 (restored)".to_owned()]);
            }
            CascadeSize::of(self.res(), self.res_switch, granted)
        };
        if let Some(CascadeSize::Raise(n)) = size
            && n > layout::SIZE_HIGHEST
            && self.told.swap(n, Ordering::Relaxed) != n
        {
            self.note([format!(
                "shadow: the sun's cascades are {n} texels a side on Highest, for the picture's shape"
            )]);
        }
        game::cascade_size(g, size);
    }

    /// `shadow.fitSplits`: the sun's cascade splits moved in its view's array, at the cascade fit's start.
    pub fn fit_splits(&self, g: &mut GuestCtx<'_>) {
        let view = g.x(layout::FIT_SPLITS_REG);
        let want_cascades = host_sys::info::p2_shadow_cascades();
        let mut w8 = g.w(layout::FIT_SPLITS_COUNT_REG);
        let note = lock(&self.splits).fit_with_cascades(view, want_cascades, &mut w8);
        if want_cascades > 0 || note.is_some() {
            g.set_x(layout::FIT_SPLITS_COUNT_REG, u64::from(w8));
        }
        self.note(note);
    }

    /// `shadow.fitBasis`: the sun's cascade 0's basis rows made the carried ones.
    pub fn fit_basis(&self, g: &mut GuestCtx<'_>) {
        let mode = self.mode();
        if mode == FitMode::Off {
            return;
        }
        let cascade = g.x(layout::FIT_BASIS_REG);
        let Some(size) = game::sun_cascade0(cascade) else { return };
        let notes = lock(&self.fit).basis(cascade, size, mode);
        self.note(notes.iter().map(game::FitNote::line));
    }

    /// `shadow.fitBox`: the sun's cascade 0's box made the steady square, written back when it changed.
    pub fn fit_box(&self, g: &mut GuestCtx<'_>) {
        let mode = self.mode();
        if mode == FitMode::Off {
            return;
        }
        let cascade = g.x(layout::FIT_BOX_REG);
        let Some(size) = game::sun_cascade0(cascade) else { return };
        let mut b = game::fit_box_bounds(g);
        let (changed, notes) = lock(&self.fit).fit_box(cascade, size, mode, &mut b);
        if changed {
            game::set_fit_box_bounds(g, b);
        }
        self.note(notes.iter().map(game::FitNote::line));
    }
}

impl Default for Shared {
    fn default() -> Self {
        Self::new()
    }
}

/// Shadows.
#[derive(Debug)]
pub struct Shadows {
    shared: Arc<Shared>,
    /// The renderer's hooks made for the settings ([`draw::requests`]).
    hooks: Vec<Handle>,
}

impl Shadows {
    /// The mod, not started.
    #[must_use]
    pub fn new() -> Self {
        Self { shared: Arc::new(Shared::new()), hooks: Vec::new() }
    }

    fn draw_settings(cx: &mut ModCx<'_>) -> ApiResult<draw::DrawSettings> {
        let s = cx.settings();
        let int = |v: SettingValue| match v {
            SettingValue::Int(i) => i,
            _ => 0,
        };
        let text = |v: SettingValue| match v {
            SettingValue::Text(t) => t,
            _ => String::new(),
        };
        Ok(draw::DrawSettings {
            mask_blend: int(s.get(MASK_BLEND)?),
            mask_radius: int(s.get(MASK_RADIUS)?),
            character_bias: text(s.get(CHARACTER_BIAS)?),
            sun_bias: text(s.get(SUN_BIAS)?),
        })
    }

    /// The renderer's hooks made again for the settings now (the ones before released).
    fn rehook(&mut self, cx: &mut ModCx<'_>) -> ApiResult<()> {
        let settings = Self::draw_settings(cx)?;
        let (requests, notes) = draw::requests(&settings);
        for line in notes {
            cx.api.log(api::services::LogLevel::Warn, &line);
        }
        let mut gfx = cx.api.gfx();
        for h in self.hooks.drain(..) {
            gfx.release_hook(h);
        }
        let mut refused = Vec::new();
        for r in requests {
            let made = match &r {
                draw::Request::History { program, options } => gfx.blend_history(program, options),
                draw::Request::Pipeline(options) => gfx.override_pipeline(options),
            };
            match made {
                Ok(h) => self.hooks.push(h),
                Err(e) => refused.push(format!("shadows: {r:?} not hooked: {e}")),
            }
        }
        // (no renderer that takes program hooks: the shadows draw as the game asks)
        for line in refused {
            cx.api.log(api::services::LogLevel::Info, &line);
        }
        Ok(())
    }

    /// The switches `HOS_SHADOW_RES` and `HOS_SHADOW_SPLITS`, read at start (the latter with the picture's shape),
    /// and the lines they log.
    fn switches() -> (Shared, Vec<String>) {
        let res_text = host_sys::paths::switch("HOS_SHADOW_RES");
        let res = ResSwitch::parse(res_text.as_deref());
        let (want, split_line) =
            splits::wanted(host_sys::paths::switch("HOS_SHADOW_SPLITS").as_deref(), host_sys::info::wide_out());
        let lines =
            res.log_line(res_text.as_deref().unwrap_or("")).into_iter().chain(split_line.lines().map(str::to_owned));
        (Shared::with_switches(res, want), lines.collect())
    }

    fn read_settings(&self, cx: &mut ModCx<'_>) -> ApiResult<()> {
        let int = |v: SettingValue| match v {
            SettingValue::Int(i) => i,
            _ => 0,
        };
        let res = resolution_with(int(cx.settings().get(RESOLUTION)?), memory_tier(), recipe_level());
        let mode = fit_mode(int(cx.settings().get(STEADY)?));
        self.shared.set(res, mode);
        Ok(())
    }

    fn handle(&self, cx: &mut ModCx<'_>, site: &str, run: fn(&Shared, &mut GuestCtx<'_>)) -> Result<(), ModError> {
        let shared = Arc::clone(&self.shared);
        let f = move |scx: &mut SiteCx<'_, '_>| -> i32 {
            let answer = scx.next();
            run(&shared, scx.guest());
            answer
        };
        // (kept on until the mod stops: the journal takes it off)
        let _on = cx.api.site_handler(site, 0, Arc::new(f))?;
        Ok(())
    }
}

impl Default for Shadows {
    fn default() -> Self {
        Self::new()
    }
}

impl Mod for Shadows {
    fn start(&mut self, cx: &mut ModCx<'_>) -> Result<(), ModError> {
        cx.api.require(api::bindings::Permission::HooksUnsafe)?;
        self.hooks.clear();
        // (a fit carried from an earlier run of the mod would start from rows the game no longer holds)
        let (shared, lines) = Self::switches();
        self.shared = Arc::new(shared);
        for line in lines {
            cx.api.log(api::services::LogLevel::Info, &line);
        }
        self.read_settings(cx)?;
        self.handle(cx, SITES[0], Shared::cascade_size)?;
        self.handle(cx, SITES[1], Shared::fit_splits)?;
        self.handle(cx, SITES[2], Shared::fit_basis)?;
        self.handle(cx, SITES[3], Shared::fit_box)?;
        self.rehook(cx)?;
        Ok(())
    }

    fn frame(&mut self, cx: &mut ModCx<'_>) {
        for line in self.shared.take_notes() {
            cx.api.log(api::services::LogLevel::Info, &line);
        }
    }

    fn setting_changed(&mut self, cx: &mut ModCx<'_>, key: &str) {
        if key == RESOLUTION || key == STEADY {
            // (a setting that cannot be read keeps the values before)
            let _ = self.read_settings(cx);
        } else if DRAW_KEYS.contains(&key) {
            // (a setting that cannot be read keeps the hooks before)
            let _ = self.rehook(cx);
        }
    }
}

api::native_mod!(Shadows::new(), keys: [RESOLUTION, STEADY, MASK_BLEND, MASK_RADIUS, CHARACTER_BIAS, SUN_BIAS]);

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use api::ModId;
    use api::disk::MemDisk;
    use api::perms::Grants;
    use api::services::Services;
    use game_sites::{MainThread, SiteId};
    use host_sys::fake;

    use super::*;
    use api::settings::Store;

    #[test]
    fn auto_follows_the_memory_tier_as_the_menu_did() {
        assert_eq!(resolution(0, Some(1)), ShadowRes::Game);
        assert_eq!(resolution(0, Some(2)), ShadowRes::Game);
        assert_eq!(resolution(0, Some(3)), ShadowRes::High);
        assert_eq!(resolution(0, Some(4)), ShadowRes::Highest);
        assert_eq!(resolution(0, Some(6)), ShadowRes::Highest);
        assert_eq!(resolution(0, None), ShadowRes::High, "a tier not known: the middle");
        assert_eq!(resolution(1, Some(6)), ShadowRes::Game, "the row's own choice over the tier");
        assert_eq!(resolution(2, None), ShadowRes::High);
        assert_eq!(resolution(3, Some(1)), ShadowRes::Highest);
        assert_eq!(resolution(9, Some(4)), ShadowRes::Highest, "past the last: Auto");
    }

    #[test]
    fn a_render_target_recipe_stands_in_for_auto_and_the_players_choice_wins() {
        assert_eq!(resolution_with(0, Some(1), Some(2)), ShadowRes::Highest, "a recipe's 3072 over the tier's Auto");
        assert_eq!(resolution_with(0, Some(6), Some(0)), ShadowRes::Game, "a recipe's 1600, even on a large card");
        assert_eq!(resolution_with(9, None, Some(1)), ShadowRes::High);
        assert_eq!(resolution_with(1, Some(6), Some(2)), ShadowRes::Game, "the player's choice wins");
        assert_eq!(resolution_with(3, None, Some(0)), ShadowRes::Highest);
        assert_eq!(resolution_with(0, Some(3), None), ShadowRes::High, "no recipe: Auto");
        assert_eq!(recipe_level(), None, "no recipe read in a test");
    }

    #[test]
    fn the_steady_choices_are_the_old_switchs() {
        assert_eq!(fit_mode(0), FitMode::Off);
        assert_eq!(fit_mode(1), FitMode::Highest);
        assert_eq!(fit_mode(2), FitMode::Always);
        assert_eq!(fit_mode(7), FitMode::Highest);
        let SettingValue::Int(d) = manifest().settings[1].default else { panic!("a choice") };
        assert_eq!(fit_mode(d), FitMode::default(), "the default is the unset switch's");
    }

    #[test]
    fn the_shared_values_round_trip() {
        let s = Shared::new();
        assert_eq!((s.res(), s.mode()), (ShadowRes::Game, FitMode::Off));
        for r in [ShadowRes::Game, ShadowRes::High, ShadowRes::Highest] {
            for m in [FitMode::Off, FitMode::Highest, FitMode::Always] {
                s.set(r, m);
                assert_eq!((s.res(), s.mode()), (r, m));
            }
        }
    }

    #[test]
    fn the_cascade_handler_raises_the_suns_size() {
        fake::reset();
        fake::map(0x9100_0000, 0x10);
        fake::write_u64(0x9100_0000, layout::SUN_SHADOW_VTABLE);
        let mut raw = guest::Ctx::zeroed();
        raw.x[layout::SHADOW_REG] = 0x9100_0000;
        raw.x[layout::SIZE_REG] = 1600;
        let mut g = GuestCtx::new(&mut raw);
        let s = Shared::new();
        s.cascade_size(&mut g);
        assert_eq!(g.w(layout::SIZE_REG), 1600, "Game's: unchanged");
        s.set(ShadowRes::Highest, FitMode::Off);
        s.cascade_size(&mut g);
        assert_eq!(g.w(layout::SIZE_REG), 3072, "no room in the pool: the game's highest");
        s.cascade_size_with(&mut g, 5120);
        assert_eq!(g.w(layout::SIZE_REG), 5120, "a 32:9 picture's, with the pool's room");
        assert_eq!(s.take_notes().len(), 1, "said once");
        s.cascade_size_with(&mut g, 5120);
        assert!(s.take_notes().is_empty());
        let off = Shared::with_switches(ResSwitch::Off, [0.0, 0.0]);
        off.set(ShadowRes::Highest, FitMode::Off);
        g.set_x(layout::SIZE_REG, 1600);
        off.cascade_size_with(&mut g, 5120);
        assert_eq!(g.w(layout::SIZE_REG), 3072, "HOS_SHADOW_RES=0");
    }

    #[test]
    fn the_fit_handlers_leave_anything_but_the_suns_cascade_alone() {
        fake::reset();
        let mut raw = guest::Ctx::zeroed();
        raw.x[layout::FIT_BOX_REG] = 0x9200_0000;
        let mut g = GuestCtx::new(&mut raw);
        g.set_vreg_f32(5, -3.0);
        let s = Shared::new();
        s.set(ShadowRes::Highest, FitMode::Always);
        s.fit_basis(&mut g);
        s.fit_box(&mut g);
        assert_eq!(g.vreg_f32(5), -3.0, "no scene: the game's box");
        assert!(s.take_notes().is_empty());
    }

    #[test]
    fn the_notes_are_kept_up_to_a_bound() {
        let s = Shared::new();
        s.note((0..100).map(|i| i.to_string()));
        assert_eq!(s.take_notes().len(), NOTES_KEPT);
        assert!(s.take_notes().is_empty());
    }

    #[test]
    fn it_does_not_start_without_its_permission() {
        fake::reset();
        let main = MainThread::for_tests();
        let mut services = Services::for_tests(Arc::new(MemDisk::new()));
        let id = ModId::new(ID);
        let mut cx = services.cx(&main, &id, Grants::default());
        let mut m = Shadows::new();
        assert!(matches!(m.start(&mut cx), Err(ModError::Api(_))));
    }

    #[test]
    fn its_rows_keys_and_sites() {
        let s = manifest().settings;
        assert_eq!(s[0].key, RESOLUTION);
        assert_eq!(s[0].legacy_id, None, "56 was a resolved size, not the row's choice");
        assert_eq!(s[1].key, STEADY);
        // (the two rows the player keeps in the options file; the bias and smoothing knobs are the run's, never saved)
        assert!(s[..2].iter().all(|d| d.store == Store::Options));
        assert!(s[2..].iter().all(|d| d.store == Store::Run), "the tuning knobs are kept for the run alone");
        for site in SITES {
            let id = SiteId::by_name(site).expect("in the site tables");
            assert!(!id.is_outcome(), "{site}: a mod may handle it");
        }
        assert_eq!(manifest().sites.as_ref(), SITES);
    }
}
