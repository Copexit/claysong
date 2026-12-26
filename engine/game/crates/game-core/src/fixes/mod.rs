//! The core fixes: what the game needs to run correctly on a PC. Always on (game/DESIGN.md, "Core and system mods").
//!
//! - [`heap_retry`]: the OptimizeChangeBank thread's allocations tried again in their heap's parents when it is full
//!   (heap.gpuAlloc*, heap.cpuAlloc*, heap.object*, heap.block*), the rest of a build handed to the parent that had
//!   room (heap.restOwn, heap.restEnd).
//! - [`heap_release`]: free memory inside the game's heaps handed back to the system (HOS_GAME_HEAP_RELEASE, off
//!   unless set), from the present's hook; [`heap_survey`]: where the game's pages are, by heap (HOS_GAME_HEAP_SURVEY).
//! - [`barrier`]: the game's job barriers wait for their masks to move instead of sleeping 20 us (barrier.*).
//! - [`high_fps`]: the per-frame steps kept right above 60 fps, and the cloth's time below it (the sound job and the
//!   music, the solver's steps, a horse's jump, a moving floor's carry, Hero's driven body, a jump's takeoff, the
//!   cloth, a song's notes, the steering rate). It also holds what every fix shares: the switches' rule, the
//!   `SpinCell` the sites' multi-word state is kept in, and the clock that follows an input recording.
//! - [`damaged_files`]: the three textures an incomplete dump damages, read from a whole stand-in.
//! - [`tex_compact`]: the texture heap's compaction asked for once a second, not every frame (texture.compactAsk).
//! - [`ocb_hold`]: the neighbouring map the preload thread loads, held while the game's choice only flickers
//!   (preload.choice); its hold is a setting the API sets.
//! - [`box_light`]: a box light taken again from its pool starts neutral, not with the last owner's size and dimming
//!   (light.boxAcquired).
//!
//! Each module's engine callbacks are listed in its `ENGINE_CALLBACKS` (site name, callback), for `engine::install`.
//! Most of their sites are outcome sites on the game's worker threads, reached at high rates: their paths allocate
//! nothing and take no OS lock.

pub mod barrier;
pub mod box_light;
pub mod damaged_files;
pub mod heap_release;
pub mod heap_retry;
pub mod heap_survey;
pub mod high_fps;
pub mod ocb_hold;
pub mod tex_compact;
