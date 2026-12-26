//! The performance summary's game part (`game.h`'s `hos_perf_info` and
//! `hos_perf_tracking`): the map line and Hero's pose (`game_core::travel`'s), with the host's version and movie totals.
//! The renderer's thread (`gpu/vk/perf_report.cpp`, through `MkwVkHost`).

use core::ffi::{c_char, c_int};

use crate::options::put_text;

/// The performance summary's place: the map line into `map` (`cap` bytes, `""` while no save is loaded), every movie's
/// totals into `movie`, and Hero's x, y, z and the camera's yaw and pitch into `pose` with `*has_pose` 1 when they are
/// fresh and for that map (0 otherwise). The build's version text (static).
///
/// # Safety
///
/// `map` writable for `cap` bytes (or `cap` 0), `movie` for five numbers, `pose` for five floats, `has_pose` writable;
/// each may be null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hos_perf_info(
    map: *mut c_char,
    cap: c_int,
    movie: *mut i64,
    pose: *mut f32,
    has_pose: *mut c_int,
) -> *const c_char {
    let place = game_core::travel::perf_place();
    let cap = usize::try_from(cap).unwrap_or(0);
    // SAFETY: the caller's contract.
    unsafe { put_text(&place.map, map, cap) };
    let totals = crate::host::movie_stats();
    // SAFETY: the caller's contract.
    unsafe {
        if !movie.is_null() {
            core::ptr::copy_nonoverlapping(totals.as_ptr(), movie, totals.len());
        }
        // (no pose without a map line to say where: an empty buffer holds none)
        let p = place.pose.filter(|_| cap > 0 && !place.map.is_empty());
        if let (Some(p), false) = (p, pose.is_null()) {
            core::ptr::copy_nonoverlapping(p.as_ptr(), pose, p.len());
        }
        if !has_pose.is_null() {
            *has_pose = c_int::from(p.is_some() && !pose.is_null());
        }
    }
    crate::host::version_text()
}

/// Hero's world position, for the renderer's simulated turf around him (#2772: `game.h`'s `game_turf_actor_position`,
/// `MkwVkHost.turf_actor_position`): 1 with x, y, z in `position` while he updates on a map, 0 before play and while he
/// has not been updated for a second. Whatever camera is active. The renderer's thread.
///
/// # Safety
///
/// `position` writable for three floats, or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_turf_actor_position(position: *mut f32) -> c_int {
    let Some(p) = game_core::travel::turf_actor_position() else { return 0 };
    if position.is_null() {
        return 0;
    }
    // SAFETY: the caller's contract.
    unsafe { core::ptr::copy_nonoverlapping(p.as_ptr(), position, p.len()) };
    1
}

/// Whether the opt-in performance sample tracks Hero's pose; off clears it.
#[unsafe(no_mangle)]
pub extern "C" fn hos_perf_tracking(enabled: c_int) {
    game_core::travel::perf_tracking(enabled != 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_no_map_there_is_no_pose() {
        let mut map = [1 as c_char; 16];
        let mut movie = [7i64; 5];
        let mut pose = [0f32; 5];
        let mut has = 9;
        // SAFETY: test: locals of the sizes asked.
        let v = unsafe { hos_perf_info(map.as_mut_ptr(), 16, movie.as_mut_ptr(), pose.as_mut_ptr(), &raw mut has) };
        assert!(!v.is_null());
        assert_eq!(map[0], 0, "no save loaded: no map line");
        assert_eq!(movie, [0; 5]);
        assert_eq!(has, 0);
    }
}
