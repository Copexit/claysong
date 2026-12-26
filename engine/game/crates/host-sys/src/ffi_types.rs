//! The C records, function types and constants `host/game_host.h`'s declarations take ([`crate::ffi`], generated from
//! the header), each laid out as the host's header that defines it says (`game_call.h`, `input_movie.h`, `romfs.h`,
//! `game_host.h`, `mod_watch.h`).

use core::ffi::{c_char, c_int, c_void};

/// `GameCallMore` of `host/game_call.h`: what a call made as the game's own code makes it adds (x8, LR, the float
/// results).
#[repr(C)]
#[derive(Debug)]
pub struct GameCallMore {
    /// Whether `x8` is given.
    pub set_x8: c_int,
    /// AAPCS64's indirect result: the address the callee writes a returned record to.
    pub x8: u64,
    /// Whether `lr` is given.
    pub set_lr: c_int,
    /// The return address the callee sees.
    pub lr: u64,
    /// Not null: the callee's s0 (the low 32 bits of v0) after the call.
    pub s0: *mut f32,
    /// Not null: the callee's s1 after the call.
    pub s1: *mut f32,
}

/// One player camera update of an input recording's (`MovieCam` of `host/input_movie.h`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MovieCam {
    /// The camera's update, counted.
    pub n: u32,
    /// The frame it is in.
    pub f: u32,
    /// Whether the native mouse camera was on.
    pub native: u8,
    /// Whether the game left the camera free.
    pub free: u8,
    /// Whether the player's own stick turned it.
    pub held: u8,
    /// Whether the mouse turned it.
    pub moved: u8,
    /// The degrees taken off the yaw.
    pub dyaw: f32,
    /// The degrees added to the pitch.
    pub dpitch: f32,
    /// The camera's update within frame `f`.
    pub i: u32,
}

/// One menu choice of an input recording's (`MovieMenu` of `host/input_movie.h`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct MovieMenu {
    /// The frame it is at.
    pub f: u32,
    /// 1 a focus change, 2 an item choice.
    pub kind: u8,
    /// Whether a replay took it.
    pub used: u8,
    /// The menu screen.
    pub screen: u64,
    /// A focus change's button.
    pub button: u64,
    /// An item choice's key, NUL-ended.
    pub key: [c_char; 64],
}

const _: () = {
    assert!(core::mem::offset_of!(MovieMenu, screen) == 8);
    assert!(core::mem::offset_of!(MovieMenu, key) == 24);
    assert!(core::mem::size_of::<MovieMenu>() == 88);
};

/// A file of the host's RomFS index, opened (`HosRomfsFile` of `host/romfs.h`).
#[repr(C)]
pub struct HosRomfsFile {
    _opaque: [u8; 0],
}

/// What `hos_romfs_list` calls for each entry of a folder (`HosRomfsVisit`).
pub type HosRomfsVisit = unsafe extern "C" fn(arg: *mut c_void, name: *const c_char, is_dir: c_int, size: u64);

/// The controller as the game reads it, for the mods (`HosPad` of `host/game_host.h`): the HID's button bits (A 0, B 1,
/// X 2, Y 3, LS 4, RS 5, L 6, R 7, ZL 8, ZR 9, Plus 10, Minus 11, Left 12, Up 13, Right 14, Down 15) and the sticks,
/// -32767 to 32767 an axis, y up.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HosPad {
    /// 1 when a controller is connected.
    pub connected: i32,
    /// The buttons held, the HID's bits.
    pub buttons: u32,
    /// Left x, left y, right x, right y.
    pub stick: [i32; 4],
}

const _: () = assert!(core::mem::size_of::<HosPad>() == 24);

/// One event of the mods' network engine (`HosNetEvent` of `host/game_host.h`): its strings and bytes are the host's,
/// copied out and given back with `hos_net_event_free`.
#[repr(C)]
#[derive(Debug)]
pub struct HosNetEvent {
    /// `HOS_NET_EV_*`: 1 opened, 2 data, 3 closed.
    pub kind: c_int,
    /// The game's number of the connection.
    pub conn: u32,
    /// `HOS_NET_OK` (0) or `HOS_NET_E_*`.
    pub result: c_int,
    /// (opened, a fetch) the HTTP status.
    pub status: c_int,
    /// (closed, a WebSocket) the close code, 1006 when not closed cleanly.
    pub code: c_int,
    /// (data) a binary message.
    pub binary: c_int,
    /// (opened) the URL after redirects, or null.
    pub url: *mut c_char,
    /// (opened, a fetch) `"name: value\n"` lines, names lower case, or null.
    pub headers: *mut c_char,
    /// (opened, a WebSocket) the protocol the server chose, or null.
    pub protocol: *mut c_char,
    /// (closed) the close reason, or what failed, or null.
    pub reason: *mut c_char,
    /// (data) the bytes.
    pub data: *mut u8,
    /// Their length.
    pub len: usize,
}
