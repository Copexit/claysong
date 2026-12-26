//! The hook sites' tables (docs/dev/reference/hooks.md, the format), read and checked: each site's definition joined
//! with where it is in a build, every rule of the format checked before anything is placed, and what the host gives
//! the sites, read from the same rows ([`host`]). The lifter (`sites`) places what this reads; game-sites' `build.rs`
//! makes the game side's slots from it, so both read the tables one way.
//!
//! - [`table`]: the format, one `sites.toml` an owner, each site with its place in each build (`builds.<id>`):
//!   [`parse_rows`], [`for_build`], [`join`], [`check_site`], [`Site`];
//! - [`tables`]: the repository's files ([`Tables`]: the core's and each built-in mod's), and a build's sites read
//!   whole ([`load`]);
//! - [`signature`]: [`Signature`], a few instruction words with masked nibbles or bits;
//! - [`host`]: [`HostList`], what the host gives the sites (a flag and a slot each, the values and tables);
//! - [`snapshot`]: a mod's snapshot's layout; [`rules`]: a mod's rules (`rules.toml`), as written.
//!
//! Nothing here reads the game: it reads the tables' text only.

pub mod host;
pub mod rules;
pub mod signature;
pub mod snapshot;
pub mod table;
pub mod tables;

#[cfg(any(test, feature = "fixtures"))]
pub mod fixtures;

pub use host::{HostList, HostSite, HostValue};
pub use signature::{MAX_WORDS, MaskedWord, Signature};
pub use table::{
    Anchor, AnchorKind, Arg, ArgType, CodeSite, End, Fingerprint, Form, Guard, Kind, Part, RegClass, Returns, Rule,
    RuleUse, Shape, Site, TABLE_TYPE, TableError, Thread, check_site, function_address, ident, is_name, join,
    parse_definitions, table_readers,
};
pub use table::{
    BUILD_ENTRY_KEYS, Row, build_entry, check_row, for_build, found_alone, is_build_key, names_build, parse_rows,
    row_decides_on_worker,
};
pub use tables::{CORE, DEFINITIONS, Folder, LeftOut, Loaded, ReadError, Tables, load};
