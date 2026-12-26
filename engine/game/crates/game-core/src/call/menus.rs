//! Calls into the game for the menus' mouse: the focus setter, Key Items' lookups and refresh. Each is made on the
//! game's thread, at a screen's update (the site's context).

use guest::CallOpts;

use crate::call::{self, Caller, GameCallError};
use crate::layout::menus as layout;

/// The game's focus setter on a button: whether it took it (x0's bit 0).
pub fn set_focus(c: &mut impl Caller, screen: u64, button: u64) -> Result<bool, GameCallError> {
    let f = call::fixed(layout::FOCUS_SET, "the menus' focus setter")?;
    Ok(c.call(f, &[screen, button, 0])? & 1 != 0)
}

/// One of the item database's lists (f_80a8f690).
pub fn item_list(c: &mut impl Caller, db: u64, which: u64) -> Result<u64, GameCallError> {
    let f = call::fixed(layout::ITEM_LIST, "the item database's list")?;
    Ok(c.call(f, &[db, which])?)
}

/// An item entry's key, a string (f_8002a520, f_80d666a0(.., 0), f_8002a4c0); 0 when a step gives none.
pub fn item_key(c: &mut impl Caller, entry: u64) -> Result<u64, GameCallError> {
    let mut k = entry;
    for (f, what) in [
        (layout::ITEM_KEY_A, "an item's key"),
        (layout::ITEM_KEY_B, "an item's key"),
        (layout::ITEM_KEY_C, "an item's key"),
    ] {
        let f = call::fixed(f, what)?;
        k = c.call(f, &[k, 0])?;
    }
    Ok(k)
}

/// An item entry's pane's name (f_80a963c0).
pub fn item_pane_name(c: &mut impl Caller, entry: u64) -> Result<u64, GameCallError> {
    let f = call::fixed(layout::ITEM_PANE_NAME, "an item's pane name")?;
    Ok(c.call(f, &[entry, 0])?)
}

/// The pane of a name in a screen's layout (f_8078e2b0).
pub fn layout_pane(c: &mut impl Caller, layout_obj: u64, name: u64) -> Result<u64, GameCallError> {
    let f = call::fixed(layout::LAYOUT_PANE, "a layout's pane by name")?;
    Ok(c.call(f, &[layout_obj, name])?)
}

/// A pane's position in the layout's units (f_8078fcb0: x in s0, y in s1).
pub fn pane_pos(c: &mut impl Caller, pane: u64) -> Result<(f32, f32), GameCallError> {
    let f = call::fixed(layout::PANE_POS, "a pane's position")?;
    let r = c.call_with(f, CallOpts::default(), &[pane, 0])?;
    Ok((r.s0, r.s1))
}

/// Key Items' refresh from its key buffer (f_833fda00(screen, screen + 760)).
pub fn item_refresh(c: &mut impl Caller, screen: u64) -> Result<(), GameCallError> {
    let f = call::fixed(layout::ITEM_REFRESH, "Key Items' refresh")?;
    c.call(f, &[screen, screen.wrapping_add(layout::KEYS_BUFFER)])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_sys::call::CallResult;
    use host_sys::fake;

    #[test]
    fn the_focus_setter_answers_its_bit_0() {
        fake::reset();
        fake::add_function(layout::FOCUS_SET.0, |a| CallResult { x0: a[1] & 3, ..CallResult::default() });
        let mut raw = guest::Ctx::zeroed();
        let mut g = guest::GuestCtx::new(&mut raw);
        assert_eq!(set_focus(&mut g, 1, 3), Ok(true));
        assert_eq!(set_focus(&mut g, 1, 2), Ok(false));
        fake::reset();
        assert_eq!(set_focus(&mut g, 1, 3), Err(GameCallError::NotInBuild("the menus' focus setter")));
    }
}
