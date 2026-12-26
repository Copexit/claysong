//! `vslot` sites (docs/dev/reference/hooks.md#vslot-sites): a virtual method's slot in a vtable, hooked at run time
//! by a host thunk in the slot. Nothing is written into the lifted code: the build checks each such site of the
//! build's table against the image and the lift, and hands the game its slot's address as a named location
//! (`vslot.<site name>` in `gen/locations.c`). At its start the game (`game_sites::vslot`) puts a host call's address
//! in each slot whose site it has a line for; a virtual call through the slot then runs the site's chain on the
//! caller's thread and calls the method the slot held.
//!
//! What the build checks: the slot (the vtable's address plus 8 bytes a method) lies in main's data, outside its
//! code, and holds the address of a function the lift found (the image as relocated and bound); a location's
//! `function`, when given, is that function. A slot that does not hold stops the lift naming the site, as a signature
//! not found does.

use crate::named::{Named, NamedKind, main_data};
use crate::table::{Kind, Site};
use cfg::plan::Plan;
use image::Image;

/// The prefix of a vslot site's named location.
pub const PREFIX: &str = "vslot.";

/// Each vslot site of `sites` checked against the image and the lift: its slot's address as a named location
/// (`vslot.<name>`), or a line naming each site that does not hold.
pub fn locate(sites: &[Site], image: &Image, plan: &Plan) -> Result<Vec<Named>, Vec<String>> {
    let data = main_data(image);
    let mut out = Vec::new();
    let mut bad = Vec::new();
    for s in sites {
        let Kind::Vslot { function, vtable, slot } = s.kind else { continue };
        let Some(at) = slot.checked_mul(8).and_then(|o| vtable.checked_add(o)) else {
            bad.push(format!("  {}: its slot {slot} of the vtable at {vtable:#x} is past any address", s.name));
            continue;
        };
        if !data.iter().any(|r| r.start <= at && at.saturating_add(8) <= r.end) {
            bad.push(format!("  {}: its slot at {at:#x} is not in main's data", s.name));
            continue;
        }
        let Some(target) = image.read(at, 8).map(|b| u64::from_le_bytes(b.try_into().unwrap_or_default())) else {
            bad.push(format!("  {}: its slot at {at:#x} is not in the image", s.name));
            continue;
        };
        if !plan.functions.contains_key(&target) {
            bad.push(format!(
                "  {}: its slot at {at:#x} holds {target:#x}, which is not a function the lift found",
                s.name
            ));
            continue;
        }
        if let Some(f) = function.filter(|&f| f != target) {
            bad.push(format!("  {}: its slot holds f_{target:08x}, the table names f_{f:08x}", s.name));
            continue;
        }
        out.push(Named { name: format!("{PREFIX}{}", s.name), kind: NamedKind::Data, address: at });
    }
    if bad.is_empty() { Ok(out) } else { Err(bad) }
}
