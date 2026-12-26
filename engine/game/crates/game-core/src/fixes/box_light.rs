//! A box light taken again from its pool starts neutral (light.boxAcquired).
//!
//! The game keeps its box lights in a pool and hands a freed one to the next owner as it was. A placed light without a
//! parameter resource of its own then kept the previous owner's size and dimming at its new place: ShadowKing's Castle's
//! dark squares. At the site, after the pool's acquire callback and with the pool's and the light's locks still held,
//! before the new owner loads its own parameters, the light's rotation, half extents, the two blend vectors and the
//! dimming are put back to the constructor's (zero, the blend vectors and the dimming 1.0), and its dirty bit 0 set so
//! the game's transform update makes its matrices again. Its identity, owner, position and cached matrices are kept.

use game_sites::{SiteCx, SiteFn};
use guest::GuestCtx;

use crate::layout::fixes::box_light as layout;

/// The light's parameters put back to the constructor's, when `box_` is a box light. `false` when it is not one or
/// cannot be written.
pub fn reset(box_: u64) -> bool {
    if box_ == 0 || layout::VTABLE_FIELD.read(box_) != Some(layout::VTABLE) {
        return false;
    }
    let mut ok = true;
    let mut off = layout::PARAMS_FROM;
    while off < layout::PARAMS_TO {
        ok &= crate::mem::write::<u32>(box_, off, 0);
        off += 4;
    }
    for &off in layout::ONES {
        ok &= crate::mem::write::<u32>(box_, off, 1.0f32.to_bits());
    }
    let dirty = layout::DIRTY.read(box_).unwrap_or(0);
    ok & layout::DIRTY.write(box_, dirty | 1)
}

fn acquired_site(g: &GuestCtx<'_>) -> i32 {
    reset(g.x(layout::BOX_REG));
    0
}

pub(crate) fn on_light_box_acquired(cx: &mut SiteCx<'_, '_>) -> i32 {
    acquired_site(cx.guest())
}

/// This module's engine callbacks, by site (for `engine::install`).
pub(crate) const ENGINE_CALLBACKS: &[(&str, SiteFn)] = &[("light.boxAcquired", on_light_box_acquired)];

#[cfg(test)]
mod tests {
    use super::*;
    use host_sys::fake;

    const BOX: u64 = 0x8000_1000;

    #[test]
    fn a_reused_box_light_starts_neutral_and_keeps_the_rest() {
        fake::reset();
        fake::map(BOX, 0x400);
        fake::write_u64(BOX, layout::VTABLE);
        for off in (8..0x280).step_by(4) {
            fake::write_u32(BOX + off, 0x4120_0000); // 10.0: the last owner's
        }
        fake::write(BOX + 632, &[0x40]);
        assert!(reset(BOX));
        let f = |off: u64| u32::from_le_bytes(fake::read(BOX + off, 4).try_into().unwrap());
        assert_eq!(f(580), 0, "rotation");
        assert_eq!(f(588), 0);
        for off in [592, 596, 600, 628] {
            assert_eq!(f(off), 0x3f80_0000, "+{off}: 1.0");
        }
        assert_eq!(f(604), 0);
        assert_eq!(f(624), 0);
        assert_eq!(f(576), 0x4120_0000, "the position is kept");
        assert_eq!(fake::read(BOX + 632, 1)[0], 0x41, "dirty bit 0 set, the rest kept");
    }

    #[test]
    fn another_object_is_left_alone() {
        fake::reset();
        fake::map(BOX, 0x400);
        fake::write_u64(BOX, layout::VTABLE + 8);
        fake::write_u32(BOX + 580, 7);
        assert!(!reset(BOX));
        assert!(!reset(0));
        assert_eq!(fake::read(BOX + 580, 4), 7u32.to_le_bytes());
    }

    #[test]
    fn every_callback_names_a_site_of_the_def() {
        for (site, _) in ENGINE_CALLBACKS {
            assert!(game_sites::SiteId::by_name(site).is_some(), "{site}");
        }
    }
}
