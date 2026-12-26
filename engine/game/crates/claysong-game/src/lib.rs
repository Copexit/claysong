//! `game/game.h`'s functions, `extern "C"`: what the game side gives the host and the renderer (game/DESIGN.md).
//!
//! This crate wires the others together: it starts the game side (`game_init`), runs its frame, and exports each
//! function the host's and the renderer's C call, each a thin layer over the crate that owns the work. It also
//! holds the native system mods' registry ([`registry`], generated from `game/mods/*` by its build).
//!
//! - [`runtime`]: the services, the loader and the script engine, made at the first acquire phase and stepped there;
//! - [`hosts`], [`host`], [`post`], [`world`], [`reader`], [`packages`]: what the services and the loader
//!   are given of the host and the renderer;
//! - [`options`], [`menu`]: the options file's game lines and the Insert menu's game rows;
//! - [`mods_host`]: the Mods tab's side of the game (the loader's rows and edits, the keys the mods bind); [`mods_store`]: its Get
//!   mods page; [`builder_connection`]: the channel to the builder that started the game, which the mod operations and a
//!   restart through the builder (`game_restart_via_builder`, [`rebuild`]) go over;
//! - [`net`]: the build's system mods' IPC endpoints, for the network engine (`game_system_ipc`);
//! - [`control`], [`control_mods`]: the control bridge's game commands and mod commands;
//! - [`cheats`]: the live input's `!cheat` and an input movie's cheat action;
//! - [`run_set`]: `LONGSHOT_SET`, any mod's setting set for one run;
//! - [`input`]: the flight shortcut, the frame's numbers, the input movie's hooks;
//! - [`perf`]: the performance summary's map line and pose;
//! - [`sysmods`]: Sprint and Walk's reads, the widescreen picture, its present tick and the HUD's toggle and screens;
//! - [`romfs`], [`tables`], [`layout`], [`modtool`]: the RomFS layers and the damaged files, the inline sites' tables,
//!   the game folder's layout, `claysong --version` and `--help`;
//! - [`mod_tests`]: the game's test mode (`--mod-tests`): its start's switches, each mod's tests, the results and the
//!   exit;
#![allow(unsafe_code)]

pub mod builder_connection;
pub mod cheats;
pub mod control;
pub mod control_mods;
pub mod engine_rules;
pub mod engine_text;
pub mod game_language;
pub mod host;
pub mod hosts;
pub mod input;
pub mod inspect;
pub mod layout;
pub mod menu;
pub mod menu_fallback;
pub mod mod_tests;
pub mod mods_host;
pub mod mods_store;
pub mod modtool;
pub mod net;
pub mod options;
pub mod options_store;
pub mod pad_routes;
pub mod perf;
pub mod post;
pub mod programs;
pub mod prompts;
pub mod reader;
pub mod rebuild;
pub mod registry;
pub mod romfs;
pub mod run_set;
pub mod runtime;
pub mod safe_start;
pub mod save_notes;
pub mod screens;
pub mod settings_file;
pub mod settings_now;
pub mod switches;
pub mod sysmods;
pub mod tables;
pub mod textures;
pub mod ui;
pub mod world;

use core::ffi::c_int;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Installs the built-in mods' engine callbacks on their outcome sites (`game_core::engine::MOD_OUTCOME_SITES`,
/// [`registry::NATIVE_ENGINE`]): nothing may set a handler there at run time, so each is installed at start after the
/// core's, whether its mod runs or not, and reads what the mod sets while it runs. Each callback whose site this build
/// has.
fn install_native_engine() {
    for &(site, f) in registry::NATIVE_ENGINE.iter().flat_map(|l| l.iter()) {
        if let Some(id) = game_sites::SiteId::by_name(site) {
            game_sites::chain::install_engine(id, game_sites::Handler::Fn(f));
        }
    }
}

static STARTED: AtomicBool = AtomicBool::new(false);

/// The game side made: the core's engine callbacks installed on their sites, the host's parts worked out, the mods
/// found (the loader's scan: the list, the resolve, the Mods tab's first rows), their content modules run (the content
/// stage) and their RomFS layers published with the files made of their parts (patches, member files, new packs), and
/// the mod runtime's step added to the acquire phase (the runtime itself is made at its first run, on the game's main
/// thread, and starts the mods the scan chose). Once, on the host's main thread, after the RomFS index is read and
/// before the guest's first instruction, so the mods' files are served from the game's first read. 1, or 0 when it
/// was made before.
#[unsafe(no_mangle)]
pub extern "C" fn game_init() -> c_int {
    if host_sys::FAKE {
        // (a check build's staticlib, the stand-in host unified in: it would run the game on no host at all)
        eprintln!(
            "claysong: this game side was built with host-sys's stand-in host (the feature `fake`, unified in by a \
             workspace-wide cargo command): it cannot run the game. Build it alone: cargo build -p longshot-rs"
        );
        std::process::abort();
    }
    if STARTED.swap(true, Ordering::AcqRel) {
        return 0;
    }
    game_core::engine::install(game_core::engine::Wiring { save_request: save_notes::request });
    install_native_engine();
    // (the vslot sites: a thunk in each one's vtable slot, before the guest's first instruction)
    let hooked = game_sites::vslot::install(&host_sys::locations::resolved());
    if !hooked.is_empty() {
        host_sys::log::info(&format!("game: vslot sites hooked in their slots: {}", hooked.join(", ")));
    }
    game_sites::chain::set_clash_handler(Some(hosts::log_clash));
    let game_dir = host_sys::paths::dir(host_sys::paths::Dir::Game).unwrap_or_else(|| std::path::PathBuf::from("."));
    let hosts = hosts::hosts();
    let mut loader = api::loader::Loader::new(runtime::loader_config(&game_dir, &hosts));
    // (the builder's channel, held for the run: with it the Mods tab's switches and order are its set_mods)
    if builder_connection::start().is_some() {
        loader.set_list_sink(Box::new(mods_store::set_mods));
    }
    loader.scan();
    host_sys::start::mark(c"mods_found");
    // (the game languages the mods add, before the host reads the game's language: the language chosen, a mod's,
    // is played in its base, and its mod's texts go into the base's text archive below)
    game_language::publish(&loader);
    api::game_languages::set_active(&host_sys::info::game_language_id());
    // (the game owns the options file, read here before the renderer starts: the host hands the renderer
    // the first snapshot when it loads it, and the renderer reads its lines from the game's. After the game languages
    // the mods add, so the Game language row's value of one is its place after the game's, at the start too)
    settings_now::open();
    settings_now::say_run_set();
    // (CLAYSONG_SIMPLIFIED_RENDERING: the app's switch; nothing in the engine reads it yet, said so the log tells the truth)
    let simple = host_sys::paths::switch("CLAYSONG_SIMPLIFIED_RENDERING").is_some_and(|v| v.trim() == "1");
    host_sys::log::info(&format!("game: simplified rendering {} (not read by the renderer)", if simple { "on" } else { "off" }));
    // (the save profile before the game reads a save: a mod's own keeps the player's saves unopened)
    let saves = runtime::choose_saves(&loader);
    // (the title skip before the game reads its title graph: Skip title screen's row, or the launcher's slot)
    runtime::arm_title_skip(&loader);
    // (the mods' ExeFS patches built in behind switches: set as their mods are at this start)
    switches::apply(&loader, &game_dir);
    // (the mods' content modules, before the layers: their outputs are served as the mods' own files)
    let rom = content::merge::HostRom::new();
    runtime::content_stage(&mut loader, &rom, &saves);
    loader.publish_layers(
        &content::layers::LAYERS,
        Some(&rom),
        Some((&content::restbl::HostSizes, &game_dir.join("modcache"))),
    );
    // (hot reload: the layers rebuilt while the game runs, from the same RomFS)
    loader.set_layers_host(Box::new(runtime::HotLayers { rom, saves: saves.clone() }));
    // (texture packs and recipes: over the layers just published, before the renderer's first upload)
    textures::start(&game_dir, &loader.texture_packs());
    mods_host::set_tab(loader.tab());
    runtime::prepare(runtime::Start { hosts, game_dir, loader, saves });
    game_sites::phase::add(
        game_sites::Phase::Acquire,
        runtime::ORDER,
        Arc::new(|main, frame| {
            // (the live input's !cheat first: the Cheats mod's command, whether the runtime is made or not)
            cheats::take_live();
            runtime::frame(main, frame);
        }),
    );
    host_sys::log::info(&format!("game: the game side is made ({} native system mods)", registry::NATIVE_MODS.len()));
    1
}

/// The host is quitting: the mods' stores written. Any thread.
#[unsafe(no_mangle)]
pub extern "C" fn game_shutdown() {
    runtime::shutdown();
    settings_now::flush();
    // (HOS_CLOTH_DECLINES: the cloth's last counts in the log)
    cloth::end();
    // (HOS_NATIVE_OCC_RASTER=check: the compares' last counts in the log)
    occ_raster::end();
}

/// Frees memory the game side handed to the host or the renderer (a JSON answer of the control bridge's).
///
/// # Safety
///
/// `p` must be null or a pointer this crate returned as one to free with `game_free`, not freed before.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_free(p: *mut core::ffi::c_void) {
    if !p.is_null() {
        // SAFETY: the caller's contract: p is a CString this crate turned into a raw pointer (into_raw).
        drop(unsafe { std::ffi::CString::from_raw(p.cast()) });
    }
}

#[cfg(test)]
mod native_engine_tests {
    use super::registry::NATIVE_ENGINE;

    #[test]
    fn the_mods_engine_callbacks_are_their_outcome_sites() {
        let mut ours: Vec<&str> = NATIVE_ENGINE.iter().flat_map(|l| l.iter()).map(|(s, _)| *s).collect();
        ours.sort_unstable();
        let mut want = game_core::engine::MOD_OUTCOME_SITES.to_vec();
        want.sort_unstable();
        assert_eq!(ours, want, "game_core::engine::MOD_OUTCOME_SITES");
    }
}
