//! What the mod's threads share: the planner behind its lock, the numbers the sites read without it, the rows'
//! values published from the main thread, and the present's tick (`host/rx_backend.c`'s `host_wide_sides` and
//! `hos_wide_ui_tick`'s caller), which the renderer's present reaches through `game.h`.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};

use crate::hud::DEFAULT_PLACEMENT;
use crate::panes::GameMem;
use crate::picture;
use crate::settings::WIDE_MENUS_EXTENDED;
use crate::sides::{self, Sides};
use crate::ui::{TickIn, Ui};

static UI: LazyLock<Mutex<Ui>> = LazyLock::new(|| Mutex::new(Ui::new()));

/// The panes remake their transforms while this is above 0 (`hos_wide_ui_force`, read by the sites `ui.calcDirty`
/// and `ui.paneDirty`).
pub(crate) static FORCE: AtomicU32 = AtomicU32::new(0);
/// The menus are placed (Extended): the menu-only sites take the lock only then.
pub(crate) static MENUS_FAST: AtomicBool = AtomicBool::new(false);
/// The UI projection's scale across (`hos_ui_qx`, a float's bits; 0 before the first present).
static QX: AtomicU32 = AtomicU32::new(0);
/// ... and up.
static QY: AtomicU32 = AtomicU32::new(0);

/// The menu sides the last present gave the renderer (its log line at each change).
static TOLD_SIDE: AtomicI32 = AtomicI32::new(0);
/// The mod runs.
pub(crate) static RUNNING: AtomicBool = AtomicBool::new(false);
/// The HUD layout row.
pub(crate) static HUD_LAYOUT: AtomicI64 = AtomicI64::new(0);
/// The Ultrawide menus row.
pub(crate) static WIDE_MENUS: AtomicI64 = AtomicI64::new(1);
/// The custom placements, packed: the hearts and magic, the buttons, the minimap.
pub(crate) static PLACEMENTS: [AtomicI32; 3] =
    [AtomicI32::new(DEFAULT_PLACEMENT), AtomicI32::new(DEFAULT_PLACEMENT), AtomicI32::new(DEFAULT_PLACEMENT)];

/// Runs `f` with the planner, then publishes what the lock-free readers take of it.
pub(crate) fn with_ui<R>(f: impl FnOnce(&mut Ui) -> R) -> R {
    let mut ui: MutexGuard<'_, Ui> = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let r = f(&mut ui);
    FORCE.store(ui.force, Ordering::Relaxed);
    MENUS_FAST.store(ui.shape.menus, Ordering::Release);
    r
}

/// The UI projection's scales: across and up (0 before the first present).
#[must_use]
pub fn ui_scales() -> (f32, f32) {
    (f32::from_bits(QX.load(Ordering::Relaxed)), f32::from_bits(QY.load(Ordering::Relaxed)))
}

/// Whether the panes remake their transforms now.
#[must_use]
pub(crate) fn forced() -> bool {
    FORCE.load(Ordering::Relaxed) != 0
}

/// Each present (`host_wide_sides`, on the presenting thread): the screens kept whole by the Ultrawide menus row (or
/// `forced`: the host's `HOS_WIDE_KEEP`), the HUD's layout planned for the picture's shape, and the menu sides the
/// renderer shows ([`sides::decide`], with `world`: the scene mod's; [`Sides::NONE`] while the mod is off).
#[must_use]
pub fn present(forced: Option<u32>, world: Option<bool>) -> Sides {
    if !RUNNING.load(Ordering::Acquire) {
        return Sides::NONE;
    }
    let ratio = picture::ratio();
    let wide_menus = WIDE_MENUS.load(Ordering::Relaxed);
    let inp = TickIn {
        ratio,
        hud_layout: HUD_LAYOUT.load(Ordering::Relaxed),
        menus_extended: wide_menus == WIDE_MENUS_EXTENDED,
        keep_mask: picture::present_mask(sides::keep_mask(wide_menus), forced, ratio),
        keep_forced: forced.is_some(),
        placements: [0, 1, 2].map(|g| PLACEMENTS[g].load(Ordering::Relaxed)),
    };
    let out = with_ui(|ui| ui.tick(&inp, &GameMem));
    picture::set_keep_mask(out.keep_mask);
    QX.store(out.qx.to_bits(), Ordering::Relaxed);
    QY.store(out.qy.to_bits(), Ordering::Relaxed);
    if let Some(line) = out.line {
        crate::log::say(line);
    }
    let s = sides::decide(wide_menus, picture::margin(), sides::seen_now(world));
    // (each change logged: a report of blurred sides in play says when they came and went)
    if TOLD_SIDE.swap(s.side, Ordering::Relaxed) != s.side {
        crate::log::say(format!("wide ui: ultrawide menu sides {}", if s.side != 0 { "on" } else { "off" }));
    }
    s
}

/// The mod stopped: the panes put back, nothing noted, the screens kept whole and the projection the game's.
pub(crate) fn release() {
    with_ui(|ui| ui.release(&mut GameMem));
    picture::set_keep_mask(picture::KEEP_ALL);
    QX.store(0, Ordering::Relaxed);
    QY.store(0, Ordering::Relaxed);
}
