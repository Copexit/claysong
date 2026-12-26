//! The songs: where the player's game lists its actors (no guest memory here: a file of the RomFS, and the shape of
//! the table in it).

/// The folder of the game's tables.
pub const TABLE_DIR: &str = "RSDB";
/// The actor table's name: this, a number, then [`ACTOR_TABLE_SUFFIX`]; the last by name is the one read.
pub const ACTOR_TABLE_PREFIX: &str = "ActorInfo.Product.";
/// ... and its end (every table's).
pub const ACTOR_TABLE_SUFFIX: &str = ".rstbl.byml.zs";
/// The event table's name: this, a number, then [`ACTOR_TABLE_SUFFIX`] (its rows: the events, by name).
pub const EVENT_TABLE_PREFIX: &str = "EventSetting.Product.";
/// A table file's name is shorter than this (the C's buffer).
pub const TABLE_NAME_MAX: usize = 200;
/// The table is at most this big, decompressed.
pub const TABLE_MAX: usize = 64 << 20;
/// A song is an item actor named so.
pub const SONG_PREFIX: &str = "Item_Melody_";
/// The most songs kept.
pub const SONGS_MAX: usize = 32;
/// The key every row of a table has, a string: the row's name.
pub const ROW_ID: &str = "__RowId";
/// A table has at most this many rows.
pub const ROWS_MAX: u32 = 1 << 20;

// ---- the BYML document a table is (host/byml.h has the format) ----

/// The header's size: magic, version, the key table's offset, the string table's, the root's.
pub const BYML_HEADER: usize = 16;
/// The oldest and newest versions read.
pub const BYML_VERSIONS: core::ops::RangeInclusive<u32> = 2..=7;
/// A node's type byte: a string (its value an index in the string table).
pub const BYML_STRING: u8 = 0xa0;
/// ... an array.
pub const BYML_ARRAY: u8 = 0xc0;
/// ... a dictionary.
pub const BYML_DICT: u8 = 0xc1;
/// ... a string table.
pub const BYML_STRING_TABLE: u8 = 0xc2;
