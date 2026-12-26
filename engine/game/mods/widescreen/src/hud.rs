//! The HUD layout row's Custom placement (#1855): the hearts and magic, the buttons and the minimap each moved and
//! resized by the player, as one affine transform a group (`host/hos_wide_ui.c`'s `HudTransform`, `place_axis`,
//! `hud_transform`).
//!
//! A group's placement is three numbers, its rows' values: across and up in percent of the picture (-15 to 15), and
//! its size in percent (75 to 125). They travel packed in one word, as the menu packed them for the host
//! ([`pack_placement`]).

/// A group's move and size: a pane's transform is scaled by `scale` and moved by `x`, `y` (canvas units).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct HudTransform {
    /// The size, 1 the game's (0: none set).
    pub scale: f32,
    /// The move across.
    pub x: f32,
    /// The move up.
    pub y: f32,
}

/// No move, the game's size.
pub const IDENTITY: HudTransform = HudTransform { scale: 1.0, x: 0.0, y: 0.0 };

impl HudTransform {
    /// Whether it changes nothing.
    #[must_use]
    pub fn is_identity(&self) -> bool {
        self.scale == 1.0 && self.x == 0.0 && self.y == 0.0
    }

    /// This transform applied after `inner`: what a pane made from one placed by `inner` has.
    #[must_use]
    pub fn after(&self, inner: HudTransform) -> HudTransform {
        HudTransform {
            scale: inner.scale * self.scale,
            x: inner.x * self.scale + self.x,
            y: inner.y * self.scale + self.y,
        }
    }
}

/// A group's placement left as the game has it: no move, 100% (`HOS_HUD_DEFAULT_PLACEMENT`).
pub const DEFAULT_PLACEMENT: i32 = pack_placement(0, 0, 100);

/// A group's placement packed in one word: across and up in percent biased by 16, six bits each, then the size in
/// percent.
#[must_use]
pub const fn pack_placement(x: i32, y: i32, scale: i32) -> i32 {
    (x + 16) | ((y + 16) << 6) | (scale << 12)
}

/// Along one axis: the move that puts a group spanning `lo` to `hi`, scaled by `scale`, `offset` of the picture's
/// size from its own place, kept inside the usable picture (`half` canvas units each way) whenever it fits. Negative
/// offsets move left or down.
#[must_use]
pub fn place_axis(offset: f32, scale: f32, lo: f32, hi: f32, half: f32) -> f32 {
    let center = (lo + hi) * 0.5;
    let half_group = (hi - lo) * 0.5 * scale;
    let limit = (half * 0.99 - half_group).max(0.0);
    (center + 2.0 * half * offset).max(-limit).min(limit) - scale * center
}

/// A group's transform for its packed placement, the group spanning `x0`..`x1` and `y0`..`y1` on the canvas, the
/// picture `half_x` and `half_y` canvas units each way: [`IDENTITY`] for the default placement, a group with no
/// bounds, or a placement out of the rows' ranges.
#[must_use]
#[allow(clippy::cast_precision_loss, reason = "small whole numbers")]
pub fn hud_transform(packed: i32, x0: f32, x1: f32, y0: f32, y1: f32, half_x: f32, half_y: f32) -> HudTransform {
    if packed == DEFAULT_PLACEMENT || !x0.is_finite() || !x1.is_finite() || !y0.is_finite() || !y1.is_finite() {
        return IDENTITY;
    }
    let x = ((packed & 63) - 16) as f32 / 100.0;
    let y = (((packed >> 6) & 63) - 16) as f32 / 100.0;
    let scale = (packed >> 12) as f32 / 100.0;
    if x.abs() > 0.15 || y.abs() > 0.15 || !(0.75..=1.25).contains(&scale) {
        return IDENTITY;
    }
    HudTransform { scale, x: place_axis(x, scale, x0, x1, half_x), y: place_axis(y, scale, y0, y1, half_y) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_placement_is_the_menus() {
        assert_eq!(DEFAULT_PLACEMENT, 16 | (16 << 6) | (100 << 12));
        assert_eq!(hud_transform(DEFAULT_PLACEMENT, 0.0, 10.0, 0.0, 10.0, 1920.0, 1080.0), IDENTITY);
    }

    #[test]
    fn a_group_with_no_bounds_or_out_of_range_stays() {
        let p = pack_placement(5, 0, 100);
        assert_eq!(hud_transform(p, f32::INFINITY, f32::NEG_INFINITY, 0.0, 1.0, 1920.0, 1080.0), IDENTITY);
        assert_eq!(hud_transform(pack_placement(20, 0, 100), 0.0, 1.0, 0.0, 1.0, 1920.0, 1080.0), IDENTITY);
        assert_eq!(hud_transform(pack_placement(0, 0, 130), 0.0, 1.0, 0.0, 1.0, 1920.0, 1080.0), IDENTITY);
    }

    #[test]
    fn a_group_moves_by_its_share_of_the_picture_and_stays_on_it() {
        // (a group at the canvas's middle, 200 wide: 10% right is 384 units on a 3840 canvas)
        let t = hud_transform(pack_placement(10, 0, 100), -100.0, 100.0, -50.0, 50.0, 1920.0, 1080.0);
        assert!((t.x - 384.0).abs() < 1e-3, "{t:?}");
        assert_eq!(t.y, 0.0);
        // (a group at the right edge pushed further right: kept inside the picture)
        let t = hud_transform(pack_placement(15, 0, 100), 1700.0, 1900.0, -50.0, 50.0, 1920.0, 1080.0);
        let right = 1900.0 + t.x;
        assert!(right <= 1920.0 * 0.99 + 1e-3, "{right}");
        // (scaled about the canvas's origin, then moved back to its own centre)
        let t = hud_transform(pack_placement(0, 0, 125), 100.0, 300.0, 0.0, 0.0, 1920.0, 1080.0);
        assert_eq!(t.scale, 1.25);
        assert!((t.x - (200.0 - 1.25 * 200.0)).abs() < 1e-3);
    }

    #[test]
    fn transforms_compose() {
        let a = HudTransform { scale: 2.0, x: 10.0, y: 0.0 };
        let b = HudTransform { scale: 0.5, x: 4.0, y: 2.0 };
        assert_eq!(a.after(b), HudTransform { scale: 1.0, x: 18.0, y: 4.0 });
        assert!(IDENTITY.is_identity());
    }
}
