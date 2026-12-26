//! The output size at its sites (game/sites/sites.toml's `output.*`): the Insert menu's Output resolution (the host's
//! `hos_output_size`, 2560 x 1440 as the game ships) in the window's and the frame's sizes, the 3D's largest size
//! scaled with it, and the render targets' GPU pool (`hos_rt_pool_size`, the host's policy with the sun shadows' room)
//! with the "Graphics" heap that holds it grown by as much. These were the builder's hand patches
//! (builder/crates/edits' `patches.rs`); each callback does what its patch's code did, over the same host values. The
//! native output's deferred rebuild (`output.nativeRebuild`) stays the host's C (host/nvn_native.c holds its state):
//! [`crate::engine`] installs it.
//!
//! Without the output's change (2560 x 1440 and the game's own pool), every callback leaves the game's values as they
//! are.

use game_sites::{SiteCx, SiteFn};

use crate::layout::output as layout;

/// The output's size.
fn output() -> (u32, u32) {
    host_sys::features::output_size()
}

/// How much the pool grows by for this output (wrapping as the patch's 64-bit subtract did).
fn growth() -> u64 {
    pool_growth(host_sys::features::rt_pool_size(layout::POOL))
}

/// `pool - POOL`: the pool's growth from the shipped size.
#[must_use]
pub fn pool_growth(pool: u64) -> u64 {
    pool.wrapping_sub(layout::POOL)
}

/// Whether the output differs from the shipped 2560 x 1440.
#[must_use]
pub fn resized(out: (u32, u32)) -> bool {
    out != layout::SHIPPED
}

/// The display size as nnMain's x8 holds it: the width, the height in the high 32 bits.
#[must_use]
pub fn window_size(out: (u32, u32)) -> u64 {
    u64::from(out.0) | u64::from(out.1) << 32
}

/// A size `v` of the shipped `shipped` scaled to the output's `out` (32-bit, as the game's registers: `v * out /
/// shipped`, the product wrapping).
#[must_use]
pub fn scaled(v: u32, out: u32, shipped: u32) -> u32 {
    v.wrapping_mul(out) / shipped
}

/// The 3D's largest size as a float constant's bits: 3/4 of the output's side (`(float)(uint64_t)(out * 3 / 4)`).
#[must_use]
pub fn three_quarters_bits(out: u32) -> u32 {
    ((out.wrapping_mul(3) / 4) as f32).to_bits()
}

fn scene_1to1() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("HOS_SCENE_1TO1").ok().and_then(|v| v.parse::<i32>().ok()).is_some_and(|v| v != 0)
    })
}

/// Optional 3D scene scale percentage (20..=100) when `HOS_NATIVE_HUD=1`: the HUD stays at the output's size.
fn native_hud_scene_pct() -> Option<u32> {
    static PCT: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    *PCT.get_or_init(|| {
        let on = std::env::var("HOS_NATIVE_HUD").ok().and_then(|v| v.parse::<i32>().ok()).is_some_and(|v| v != 0)
            || std::env::var("RX_VK_DIRECT_NATIVE_OUT").ok().and_then(|v| v.parse::<i32>().ok()).is_some_and(|v| v != 0);
        if !on {
            return None;
        }
        let p = std::env::var("HOS_SCREEN_SCALE_PCT").ok().and_then(|v| v.parse::<u32>().ok()).unwrap_or(40);
        Some(p.clamp(20, 100))
    })
}

fn scaled_scene_dim(out: u32, pct: u32) -> u32 {
    ((out.wrapping_mul(pct) / 100) & !7).max(64)
}

/// The 3D's largest size as a float constant's bits: 1:1 with the output when `one_to_one`, else 3/4.
#[must_use]
pub fn scene_constant_bits(out: u32, one_to_one: bool) -> u32 {
    if one_to_one { (out as f32).to_bits() } else { three_quarters_bits(out) }
}

/// The Graphics heap's size, grown by the pool's `growth`; any other module heap's as it is.
#[must_use]
pub fn graphics_heap(size: u64, growth: u64) -> u64 {
    if size == layout::GRAPHICS_HEAP || size == layout::GRAPHICS_HEAP_KEPT { size.wrapping_add(growth) } else { size }
}

/// A module heap's use as its budget (`budget`, the configured size) is charged with it: the Graphics heap's counts as
/// the shipped one (less the growth), when it is more than the growth.
#[must_use]
pub fn heap_use(budget: u64, used: u64, growth: u64) -> u64 {
    let graphics = budget == layout::GRAPHICS_HEAP || budget == layout::GRAPHICS_HEAP_KEPT;
    if graphics && used > growth { used - growth } else { used }
}

/// The heap made of what the Graphics heap can still give: its shipped size, the growth taken off when it has more.
#[must_use]
pub fn after_graphics_heap(size: u64, growth: u64) -> u64 {
    if size > growth { size - growth } else { size }
}

/// `output.windowSize` (after nnMain's movk): the output's size in the framework's create argument.
fn on_window_size(cx: &mut SiteCx<'_, '_>) -> i32 {
    cx.guest().set_x(layout::WINDOW_SIZE_REG, window_size(output()));
    0
}

/// Whether `HOS_HANDHELD_NATIVE_RES=1` lifts the guest handheld 1920x1080 display-max clamp.
fn handheld_native_res() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("HOS_HANDHELD_NATIVE_RES")
            .ok()
            .and_then(|v| v.parse::<i32>().ok())
            .is_some_and(|v| v != 0)
    })
}

/// `output.displayList` (after f_810a7b70 keeps its config): the docked size list's first entry the output's, when it
/// is the shipped 2560 wide and the output differs.
fn on_display_list(cx: &mut SiteCx<'_, '_>) -> i32 {
    let out = output();
    let config = cx.guest().x(layout::DISPLAY_CONFIG_REG);
    if resized(out) && layout::DISPLAY_FIRST_WIDTH.read(config) == Some(layout::SHIPPED.0) {
        let _ = layout::DISPLAY_FIRST_WIDTH.write(config, out.0);
        let _ = layout::DISPLAY_FIRST_HEIGHT.write(config, out.1);
        let _ = layout::DISPLAY_HANDHELD_FIRST_WIDTH.write(config, out.0);
        let _ = layout::DISPLAY_HANDHELD_FIRST_HEIGHT.write(config, out.1);
        if handheld_native_res()
            && crate::mem::read::<u32>(layout::HANDHELD_MAX_WIDTH_ADDR, 0) == Some(1920)
            && crate::mem::read::<u32>(layout::HANDHELD_MAX_HEIGHT_ADDR, 0) == Some(1080)
        {
            let _ = crate::mem::write(layout::HANDHELD_MAX_WIDTH_ADDR, 0, out.0.max(1920));
            let _ = crate::mem::write(layout::HANDHELD_MAX_HEIGHT_ADDR, 0, out.1.max(1080));
        }
    }
    0
}

/// `output.sceneSize` (after the ldp of BaseResolution): the 3D's largest size scaled with the output (or 1:1 / native HUD pct).
fn on_scene_size(cx: &mut SiteCx<'_, '_>) -> i32 {
    let out = output();
    if let Some(pct) = native_hud_scene_pct() {
        let g = cx.guest();
        g.set_x(layout::SCENE_WIDTH_REG, u64::from(scaled_scene_dim(out.0, pct)));
        g.set_x(layout::SCENE_HEIGHT_REG, u64::from(scaled_scene_dim(out.1, pct)));
    } else if scene_1to1() {
        let g = cx.guest();
        g.set_x(layout::SCENE_WIDTH_REG, u64::from(out.0));
        g.set_x(layout::SCENE_HEIGHT_REG, u64::from(out.1));
    } else if resized(out) {
        let g = cx.guest();
        let (w, h) = (g.w(layout::SCENE_WIDTH_REG), g.w(layout::SCENE_HEIGHT_REG));
        g.set_x(layout::SCENE_WIDTH_REG, u64::from(scaled(w, out.0, layout::SHIPPED.0)));
        g.set_x(layout::SCENE_HEIGHT_REG, u64::from(scaled(h, out.1, layout::SHIPPED.1)));
    }
    0
}

/// `output.sceneWidth` (after `mov w8, #1920.0`): 3/4 of the output's width (or 1:1 / native HUD pct).
fn on_scene_width(cx: &mut SiteCx<'_, '_>) -> i32 {
    let bits = if let Some(pct) = native_hud_scene_pct() {
        (scaled_scene_dim(output().0, pct) as f32).to_bits()
    } else {
        scene_constant_bits(output().0, scene_1to1())
    };
    cx.guest().set_x(layout::SCENE_CONSTANT_REG, u64::from(bits));
    0
}

/// `output.sceneHeight` (after `mov w8, #1080.0`): 3/4 of the output's height (or 1:1 / native HUD pct).
fn on_scene_height(cx: &mut SiteCx<'_, '_>) -> i32 {
    let bits = if let Some(pct) = native_hud_scene_pct() {
        (scaled_scene_dim(output().1, pct) as f32).to_bits()
    } else {
        scene_constant_bits(output().1, scene_1to1())
    };
    cx.guest().set_x(layout::SCENE_CONSTANT_REG, u64::from(bits));
    0
}

/// `output.rtPool` (before the graphics config's pool is read): the host's pool for this output, where the config
/// holds the shipped one.
fn on_rt_pool(cx: &mut SiteCx<'_, '_>) -> i32 {
    let config = cx.guest().x(layout::POOL_CONFIG_REG);
    if layout::POOL_SIZE.read(config) == Some(layout::POOL) {
        let _ = layout::POOL_SIZE.write(config, host_sys::features::rt_pool_size(layout::POOL));
    }
    0
}

/// `output.graphicsHeap` (before a module heap is made): the Graphics heap grown by as much as the pool.
fn on_graphics_heap(cx: &mut SiteCx<'_, '_>) -> i32 {
    let g = cx.guest();
    let size = g.x(layout::HEAP_SIZE_REG);
    if size == layout::GRAPHICS_HEAP || size == layout::GRAPHICS_HEAP_KEPT {
        g.set_x(layout::HEAP_SIZE_REG, graphics_heap(size, growth()));
    }
    0
}

/// `output.graphicsHeapUse` (before a module heap's use is taken off its budget): the Graphics heap's use as shipped.
fn on_graphics_heap_use(cx: &mut SiteCx<'_, '_>) -> i32 {
    let g = cx.guest();
    let (budgets, index) = (g.x(layout::BUDGETS_REG), g.x(layout::BUDGET_INDEX_REG));
    let Some(budget) = crate::mem::read::<u64>(budgets.wrapping_add(index.wrapping_shl(3)), 0) else { return 0 };
    let used = g.x(layout::HEAP_SIZE_REG);
    g.set_x(layout::HEAP_SIZE_REG, heap_use(budget, used, growth()));
    0
}

/// `output.afterGraphicsHeap` (before the heap of what the Graphics heap can still give is made): its shipped size.
fn on_after_graphics_heap(cx: &mut SiteCx<'_, '_>) -> i32 {
    let g = cx.guest();
    let size = g.x(layout::HEAP_SIZE_REG);
    g.set_x(layout::HEAP_SIZE_REG, after_graphics_heap(size, growth()));
    0
}

/// The output size's engine callbacks, by site (`output.nativeRebuild`, the host's C, is in [`crate::engine`]).
pub(crate) const ENGINE_CALLBACKS: &[(&str, SiteFn)] = &[
    ("output.windowSize", on_window_size),
    ("output.displayList", on_display_list),
    ("output.sceneSize", on_scene_size),
    ("output.sceneWidth", on_scene_width),
    ("output.sceneHeight", on_scene_height),
    ("output.rtPool", on_rt_pool),
    ("output.graphicsHeap", on_graphics_heap),
    ("output.graphicsHeapUse", on_graphics_heap_use),
    ("output.afterGraphicsHeap", on_after_graphics_heap),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shipped_output_changes_nothing() {
        assert!(!resized((2560, 1440)));
        assert!(resized((3840, 2160)) && resized((2560, 1080)));
        assert_eq!(window_size((2560, 1440)), 0x0000_05a0_0000_0a00, "nnMain's own mov and movk");
        assert_eq!(three_quarters_bits(2560), 1920.0f32.to_bits());
        assert_eq!(three_quarters_bits(1440), 1080.0f32.to_bits());
        assert_eq!(three_quarters_bits(2560), 0x44f0_0000, "the game's mov w8, #0x44f00000");
        assert_eq!(three_quarters_bits(1440), 0x4487_0000, "the game's mov w8, #0x44870000");
        // (the game's own pool: no growth, every heap as it is)
        let none = pool_growth(layout::POOL);
        assert_eq!(none, 0);
        for size in [layout::GRAPHICS_HEAP, layout::GRAPHICS_HEAP_KEPT, 0x100_0000] {
            assert_eq!(graphics_heap(size, none), size);
            assert_eq!(after_graphics_heap(size, none), size);
            assert_eq!(heap_use(layout::GRAPHICS_HEAP, size, none), size);
        }
    }

    #[test]
    fn a_4k_output_scales_the_3d_and_grows_the_graphics_heap_by_the_pool() {
        let out = (3840, 2160);
        assert_eq!(window_size(out), 2160 << 32 | 3840);
        // (BaseResolution, 3/4 of 2560 x 1440, to 3/4 of the output's)
        assert_eq!((scaled(1920, out.0, 2560), scaled(1080, out.1, 1440)), (2880, 1620));
        assert_eq!(three_quarters_bits(out.0), 2880.0f32.to_bits());
        // (32-bit, as the registers: the product wraps as the patch's multiply did)
        assert_eq!(scaled(u32::MAX, 2, 1), u32::MAX - 1);
        let grown = 900 << 20;
        let g = pool_growth(grown);
        assert_eq!(g, grown - layout::POOL);
        assert_eq!(graphics_heap(layout::GRAPHICS_HEAP, g), layout::GRAPHICS_HEAP + g);
        assert_eq!(graphics_heap(layout::GRAPHICS_HEAP_KEPT, g), layout::GRAPHICS_HEAP_KEPT + g);
        assert_eq!(graphics_heap(0x1000, g), 0x1000, "another module's heap");
        // (the Graphics heap's use charged as shipped; another module's, or a use below the growth, as it is)
        assert_eq!(heap_use(layout::GRAPHICS_HEAP_KEPT, g + 5, g), 5);
        assert_eq!(heap_use(layout::GRAPHICS_HEAP, g, g), g);
        assert_eq!(heap_use(0x1000, g + 5, g), g + 5);
        assert_eq!(after_graphics_heap(g + 7, g), 7);
        assert_eq!(after_graphics_heap(g, g), g);
    }

    #[test]
    fn every_callback_names_a_site() {
        for (site, _) in ENGINE_CALLBACKS {
            assert!(game_sites::SiteId::by_name(site).is_some(), "{site}");
        }
        assert!(game_sites::SiteId::by_name("output.nativeRebuild").is_some());
        assert!(game_sites::SiteId::by_name("hud.screenUpdate").is_none(), "a wrap site has no flag or slot");
    }
}
