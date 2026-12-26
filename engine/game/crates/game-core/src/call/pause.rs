//! Calls into the game for pause: the pause manager's request and release, and the event action that shows or hides a
//! render layer.

use crate::call::{self, Caller, GameCallError};
use crate::locations::Location;

/// The pause manager's request of a pause type, by its name's hash: x0 says whether its count was 0.
pub fn request(caller: &mut impl Caller, type_hash: u32) -> Result<u64, GameCallError> {
    call::at(caller, Location::pause_request, &[u64::from(type_hash)])
}

/// The pause manager's release of a pause type: x0 says whether its count is 0 again.
pub fn release(caller: &mut impl Caller, type_hash: u32) -> Result<u64, GameCallError> {
    call::at(caller, Location::pause_release, &[u64::from(type_hash)])
}

/// The event action `OneShotSetLayerVisible`'s execute, given the event's parameters at `event` (laid out as
/// `layout::pause::EVENT_*`), and running on the stack at `event` (so the parameters lie above its frame).
pub fn layer_set_visible(caller: &mut impl Caller, event: u64) -> Result<u64, GameCallError> {
    call::at_sp(caller, Location::pause_layerSetVisible, event, &[event])
}
