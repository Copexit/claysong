//! The services' frame: one call a phase ([`Services::frame`]) that steps every service in the order the C's loader
//! did (loader.c `on_frame`, `on_update`), firing the events of `bindings::EVENTS` in their phase's order, polling
//! game-core's watches and settling the Promises; and the generated `ApiServices`, the services as the thunks reach them.

use game_sites::{MainThread, Phase};

use crate::bindings::{self, ApiServices, EventId, Feature, Frame, Permission};
use crate::call::ModId;
use crate::script::ScriptHost;
use crate::value::ToValue;

use super::Services;
use super::writes::GameUndo;

impl Services {
    /// One phase of the game's frame (the acquire phase, once a game frame on the main thread): every service's step
    /// and every event, in the events' order (`frame` 0, `storage.save.loaded` 1, `update` 2, the items' and actors'
    /// 3 to 11, `settings.changed` 12, `settings.readChanged` 13, `permissions.changed` 14, the actions' and the pointer's 15 to 17,
    /// the game's
    /// moments 20 to 24, the system modules' 25 to 27), the filters at their points, the together step (calls between mods, their events and
    /// registries, the network's and the workers' deliveries), the writes asked this frame, and the frame's end (the
    /// rules' tables, the world's answers,
    /// the placed sounds, the passes and the world layer published). `dt`: the frame's seconds. The loader's own
    /// frame (`Loader::frame`: the Mods tab, starts, switches, the native mods' `frame`) runs before it.
    pub fn frame(&mut self, main: &MainThread, phase: Phase, frame: u64, dt: f64, scripts: &mut dyn ScriptHost) {
        match phase {
            Phase::Acquire => self.acquire(main, frame, dt, scripts),
        }
    }

    /// The frame's `frame` or `update` event, its payload (the frame's number and seconds) made only for a listener.
    fn fire_frame(&mut self, main: &MainThread, scripts: &mut dyn ScriptHost, ev: EventId, dt: f64) {
        if scripts.listened(ev as u16) {
            let payload = Frame { frame: self.frame_no(), dt }.to_value();
            scripts.fire(main, self, ev as u16, &payload, None);
        }
    }

    fn acquire(&mut self, main: &MainThread, frame: u64, dt: f64, scripts: &mut dyn ScriptHost) {
        self.frame_no.set(frame);
        self.log_rings.set_frame(i64::try_from(frame).unwrap_or(i64::MAX));
        game_sites::cost_step!("services.frame_begin", scripts.frame_begin(main, frame));
        // (before any script runs or reads: Hero's life held to a write)
        game_sites::cost_step!("services.writes_frame", self.writes_frame_step(main));
        // (the save's moments: the stores and the journal follow them)
        let on_title = game_core::state::read().map(|s| s.mode == game_core::state::Mode::Title);
        game_sites::cost_step!("services.save_frame", self.save_frame(main, host_sys::time::now_ns(), on_title));
        // (the answers settled since the last frame handed to their scripts)
        game_sites::cost_step!("services.settle", scripts.settle(main, self));
        // (each mod's UI events of the last frame to its onEvents, before the frame event)
        game_sites::cost_step!("services.ui_frame_begin", self.ui_frame_begin(main, scripts));
        game_sites::cost_step!("services.event_frame", self.fire_frame(main, scripts, EventId::GameFrame, dt));
        game_sites::cost_step!("services.text_shown", self.text_shown_step(main, scripts));
        let t = game_sites::cost::begin();
        for ev in self.loaded_events(main) {
            if let Some(n) = super::event_number(ev.path) {
                scripts.fire(main, self, n, &ev.payload, ev.to.as_ref());
            }
        }
        game_sites::cost::end("services.loaded_events", t);
        game_sites::cost_step!("services.timers", self.timers_step(main, dt, scripts));
        game_sites::cost_step!("services.event_update", self.fire_frame(main, scripts, EventId::GameUpdate, dt));
        game_sites::cost_step!("services.items", self.items_step(main, scripts));
        game_sites::cost_step!("services.actors", self.actors_step(main, scripts));
        game_sites::cost_step!("services.hooks", self.hooks_step(main, scripts));
        let t = game_sites::cost::begin();
        for ev in self.changed_events(main) {
            if let Some(n) = super::event_number(ev.path) {
                scripts.fire(main, self, n, &ev.payload, ev.to.as_ref());
            }
        }
        game_sites::cost::end("services.changed_events", t);
        game_sites::cost_step!("services.input", self.input_step(main, scripts));
        game_sites::cost_step!("services.game_events", self.game_events_step(main, scripts));
        // (the system modules' events: the Insert menu's settings, the Mods tab; orders 25 to 28)
        game_sites::cost_step!("services.settings_host", self.settings_host_step(main, scripts));
        game_sites::cost_step!("services.mods_host", self.mods_host_step(main, scripts));
        // (the calls between mods, their answers, events and registries, the network's and the workers' deliveries)
        game_sites::cost_step!("services.together", self.together_step(main, scripts));
        // (each mod's requestFlush once, in load order, after the together step)
        game_sites::cost_step!("services.ui_update_end", self.ui_update_end(main, scripts));
        // (after everything a mod's code ran this frame: the writes, in the order asked; then the journal's undos
        // asked. What an export, an event's listener or a flush asked to write is made in the same frame, as the C's
        // on_update had it)
        game_sites::cost_step!("services.writes_apply", self.writes_apply_step(main));
        game_sites::cost_step!("services.memory", self.memory_step(main));
        game_sites::cost_step!("services.actor_writes", self.actor_writes_step(main));
        let t = game_sites::cost::begin();
        for r in self.journal.get_mut().frame(main, frame, &mut GameUndo { main }) {
            if r.left > 0 || r.waiting > 0 {
                host_sys::log::info(&format!(
                    "mod runtime: {}: undo: {} undone, {} left, {} waiting",
                    r.id, r.undone, r.left, r.waiting
                ));
            }
        }
        game_sites::cost::end("services.journal", t);
        // (the frame's end)
        game_sites::cost_step!("services.rules", self.rules_step(main));
        game_sites::cost_step!("services.title_skip", crate::title_skip::step(&mut game_core::call::OwnThread));
        game_sites::cost_step!("services.world", self.world_step(main));
        game_sites::cost_step!("services.nav", self.nav_step(main));
        game_sites::cost_step!("services.audio_place", self.audio_place(main));
        game_sites::cost_step!("services.gfx", self.gfx_step(main));
        game_sites::cost_step!("services.programs", self.programs_step());
        game_sites::cost_step!("services.ui_frame_end", self.ui_frame_end(main));
        game_sites::cost_step!("services.frame_end", scripts.frame_end(main));
    }
}

impl ApiServices for Services {
    fn granted(&self, mod_id: &ModId, permission: Permission) -> bool {
        self.perms.borrow().has(mod_id.as_str(), permission.name())
    }

    fn has(&self, feature: Feature) -> bool {
        self.feature(feature)
    }

    fn claysong(&self) -> &dyn bindings::ClaysongApi {
        self
    }
    fn log(&self) -> &dyn bindings::LogApi {
        self
    }
    fn game(&self) -> &dyn bindings::GameApi {
        self
    }
    fn game_flags(&self) -> &dyn bindings::GameFlagsApi {
        self
    }
    fn player(&self) -> &dyn bindings::PlayerApi {
        self
    }
    fn storage_save(&self) -> &dyn bindings::StorageSaveApi {
        self
    }
    fn storage_save_flags(&self) -> &dyn bindings::StorageSaveFlagsApi {
        self
    }
    fn storage_saves(&self) -> &dyn bindings::StorageSavesApi {
        self
    }
    fn items(&self) -> &dyn bindings::ItemsApi {
        self
    }
    fn settings(&self) -> &dyn bindings::SettingsApi {
        self
    }
    fn permissions(&self) -> &dyn bindings::PermissionsApi {
        self
    }
    fn dev(&self) -> &dyn bindings::DevApi {
        self
    }
    fn time(&self) -> &dyn bindings::TimeApi {
        self
    }
    fn stats(&self) -> &dyn bindings::StatsApi {
        self
    }
    fn i18n(&self) -> &dyn bindings::I18nApi {
        self
    }
    fn input(&self) -> &dyn bindings::InputApi {
        self
    }
    fn input_pad(&self) -> &dyn bindings::InputPadApi {
        self
    }
    fn input_pointer(&self) -> &dyn bindings::InputPointerApi {
        self
    }
    fn camera(&self) -> &dyn bindings::CameraApi {
        self
    }
    fn rules(&self) -> &dyn bindings::RulesApi {
        self
    }
    fn rules_rewards(&self) -> &dyn bindings::RulesRewardsApi {
        self
    }
    fn rules_skips(&self) -> &dyn bindings::RulesSkipsApi {
        self
    }
    fn rules_actor_life(&self) -> &dyn bindings::RulesActorLifeApi {
        self
    }
    fn rules_prices(&self) -> &dyn bindings::RulesPricesApi {
        self
    }
    fn rules_heals(&self) -> &dyn bindings::RulesHealsApi {
        self
    }
    fn rules_falls(&self) -> &dyn bindings::RulesFallsApi {
        self
    }
    fn rules_rupees(&self) -> &dyn bindings::RulesRupeesApi {
        self
    }
    fn rules_bottles(&self) -> &dyn bindings::RulesBottlesApi {
        self
    }
    fn actors(&self) -> &dyn bindings::ActorsApi {
        self
    }
    fn world(&self) -> &dyn bindings::WorldApi {
        self
    }
    fn nav(&self) -> &dyn bindings::NavApi {
        self
    }
    fn gfx(&self) -> &dyn bindings::GfxApi {
        self
    }
    fn gfx_world(&self) -> &dyn bindings::GfxWorldApi {
        self
    }
    fn gfx_programs(&self) -> &dyn bindings::GfxProgramsApi {
        self
    }
    fn memory(&self) -> &dyn bindings::MemoryApi {
        self
    }
    fn romfs(&self) -> &dyn bindings::RomfsApi {
        self
    }
    fn hooks(&self) -> &dyn bindings::HooksApi {
        self
    }
    fn content(&self) -> &dyn bindings::ContentApi {
        self
    }
    fn content_read(&self) -> &dyn bindings::ContentReadApi {
        self
    }
    fn audio(&self) -> &dyn bindings::AudioApi {
        self
    }
    fn files(&self) -> &dyn bindings::FilesApi {
        self
    }
    fn store(&self) -> &dyn bindings::StoreApi {
        self
    }
    fn damage_rules(&self) -> &dyn bindings::DamageRulesApi {
        self
    }
    fn action(&self) -> &dyn bindings::ActionApi {
        self
    }
    fn pointer_capture(&self) -> &dyn bindings::PointerCaptureApi {
        self
    }
    fn camera_override(&self) -> &dyn bindings::CameraOverrideApi {
        self
    }
    fn game_pause(&self) -> &dyn bindings::GamePauseApi {
        self
    }
    fn effect(&self) -> &dyn bindings::EffectApi {
        self
    }
    fn program_hook(&self) -> &dyn bindings::ProgramHookApi {
        self
    }
    fn world_shape(&self) -> &dyn bindings::WorldShapeApi {
        self
    }
    fn model(&self) -> &dyn bindings::ModelApi {
        self
    }
    fn sound(&self) -> &dyn bindings::SoundApi {
        self
    }
    fn voice(&self) -> &dyn bindings::VoiceApi {
        self
    }
    fn pad_route(&self) -> &dyn bindings::PadRouteApi {
        self
    }
    fn duck(&self) -> &dyn bindings::DuckApi {
        self
    }
    fn settings_host(&self) -> &dyn bindings::SettingsHostApi {
        self
    }
    fn mods_host(&self) -> &dyn bindings::ModsHostApi {
        self
    }
}
