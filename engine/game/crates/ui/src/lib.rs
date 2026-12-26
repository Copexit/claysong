//! The mods' UI in Rust (UI, `claysong/ui`; game/DESIGN.md, "The mods' UI in Rust"): the ops a mod's
//! reconciler commits checked whole, its trees, its styles resolved, laid out by taffy, its text shaped by parley and
//! rasterised by zeno from skrifa's outlines into an atlas, its widgets' behaviour and the one focus model, and each root's draw list, the
//! renderer's contract ([`draw`], `docs/dev/reference/ui-draw-list.md`).
//!
//! - The main thread: [`ops`] (the wire format) and [`shadow`] (a mod's tree as far as checking a batch needs).
//! - The UI thread: [`core::Core`] (synchronous: the tests and `mod test` drive it) inside [`thread::UiThread`].
//! - The parts: [`style`], [`anim`], [`doc`], [`layout`], [`text`], [`atlas`], [`canvas`], [`icons`], [`paint`], [`widgets`],
//!   [`nav`], [`input`], [`events`].

pub mod anim;
pub mod atlas;
pub mod canvas;
pub mod caps;
pub mod core;
pub mod doc;
pub mod draw;
pub mod events;
pub mod icons;
pub mod input;
pub mod layout;
pub mod menu_layout;
pub mod nav;
pub mod ops;
pub mod paint;
pub mod scroll;
pub mod shadow;
pub mod style;
pub mod text;
pub mod thread;
pub mod widgets;

#[cfg(feature = "reference")]
pub mod reference;

// (the libraries a resolved style is made of, for the crates that read one: game/DESIGN.md, "Styles")
pub use parley;
pub use taffy;
