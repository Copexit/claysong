//! Heart protection: Hero keeps his life through a hit (the Cheats mod's Debug row, input movies, the test runs'
//! switch: `crate::debug::hearts_protected`), at the two places the game writes his life, the hook sites
//! `player.lifeHit` and `player.lifeWrite` (the core's engine callbacks:
//! `crate::engine`). Damage taken, the mod that scaled the same writes, is TypeScript over a last damage rule now
//! (`rules.damageTaken`, `crate::rules`); this is the part of it that every user of the hearts' protection shares.
//!
//! Life is in quarter hearts. The damage site hands over the whole hit, before the game clamps the new life at zero,
//! as the mods' damage rules made it (`crate::rules::hit`). Healing and a hit of 0 (the game holding a life above its
//! maximum to it) are left as the game had them.

use guest::GuestCtx;

use crate::layout::heart_protection as layout;

/// The life Hero is left with: `old` before the hit, `next` as the game would write it, `hit` the damage. Healing
/// (`next` not below `old`) and a hit of 0 keep the game's; any other hit keeps the old life.
#[must_use]
pub fn kept_life(old: u32, next: u32, hit: u32) -> u32 {
    if next >= old || hit == 0 { next } else { old }
}

/// A life write that lowers Hero's own life (x19 the actor, x13 its life field: the pointer at +7184, plus 8): w12,
/// the new life, becomes [`kept_life`]'s.
fn life_write(g: &mut GuestCtx<'_>, hit: u32) {
    let (old, next) = (g.w(layout::OLD_REG), g.w(layout::NEW_REG));
    if next >= old {
        return;
    }
    let actor = g.x(layout::ACTOR_REG);
    if !crate::session::is_player(actor) {
        return;
    }
    let Some(life) = layout::ACTOR_LIFE.read(actor) else { return };
    if g.x(layout::FIELD_REG) != life.wrapping_add(layout::LIFE_VALUE_AT) {
        return;
    }
    g.set_w(layout::NEW_REG, kept_life(old, next, hit));
}

/// `player.lifeHit` (`hos_site_life_hit`): the hit is x9, whole, before the game clamped the life at 0, as the mods'
/// damage rules made it (`rules.lifeHit`, the site before this one at the same instruction, may have changed w12).
pub fn life_hit(g: &mut GuestCtx<'_>) {
    let hit = crate::rules::hit(g.x(layout::ACTOR_REG), g.w(layout::OLD_REG), g.w(layout::HIT_REG));
    life_write(g, hit);
}

/// `player.lifeWrite` (`hos_site_life_write`): the hit is what the write takes off.
pub fn life_written(g: &mut GuestCtx<'_>) {
    let hit = g.w(layout::OLD_REG).wrapping_sub(g.w(layout::NEW_REG));
    life_write(g, hit);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::session as player;
    use host_sys::fake;

    #[test]
    fn a_hit_keeps_the_life_and_healing_is_the_games() {
        assert_eq!(kept_life(12, 8, 4), 12, "a hit");
        assert_eq!(kept_life(12, 0, u32::MAX), 12, "a lethal one");
        assert_eq!(kept_life(8, 12, 0), 12, "healing is never changed");
        assert_eq!(kept_life(16, 12, 0), 12, "a life held to its maximum");
    }

    #[test]
    fn only_his_own_life_field_is_kept() {
        fake::reset();
        let (actor, res, life) = (0x9000_0000u64, 0x9000_0100u64, 0x9000_0200u64);
        fake::map(actor, 0x2000);
        fake::write_u64(actor, player::PLAYER_VTABLE);
        fake::write_u64(actor + player::PLAYER_RESOURCE.offset(), res);
        fake::write(res + player::RESOURCE_NAME_HEAD.offset(), b"Player\0");
        fake::write_u64(actor + layout::ACTOR_LIFE.offset(), life);
        let mut raw = guest::Ctx::zeroed();
        raw.x[19] = actor;
        raw.x[11] = 12;
        raw.x[12] = 8;
        raw.x[13] = life + 4;
        let mut g = GuestCtx::new(&mut raw);
        life_written(&mut g);
        assert_eq!(g.w(12), 8, "another field");
        g.set_x(13, life + layout::LIFE_VALUE_AT);
        life_written(&mut g);
        assert_eq!(g.w(12), 12, "his life kept");
    }
}
