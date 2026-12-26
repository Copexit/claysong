//! Which features this game build has (`has()`, a manifest's `requires`): the host's own services always, the game's
//! by what `game-core` found in the build (services.c's `modrt_service_has`, services_game.c's `modrt_game_has`,
//! services_input.c's `modrt_input_game_has`).
//!
//! A feature is matched by its schema name, so a name the schema adds and nothing here knows is absent until a service
//! says it is there. A namespace's feature is false whenever its members all are; a member's is false whenever its
//! namespace's is (the generated thunks check the member's alone).

use game_core::actors::Features as Actors;

use crate::bindings::{Feature, FeatureKind};

use super::host::Drawn;

use super::Services;

/// Features that are here, but Preview: built and tested without the game, absent until a game run shows them
/// (services_game.c kept them false the same way). A camera rig's `collide` casts its rays as `world.ray` does (run in
/// the game: here), its rig's own run still to come.
const PREVIEW_ABSENT: [&str; 2] = ["game.textShown", "camera.override.collide"];

fn state_has(bit: u32) -> bool {
    game_core::state::features() & bit == bit
}

fn player_has(bit: u32) -> bool {
    game_core::player::features() & bit == bit
}

fn actors_have(f: Actors) -> bool {
    game_core::actors::features().contains(f)
}

fn scale_has(k: game_core::rules::ScaleKind) -> bool {
    game_core::rules::scale_features().contains(&k)
}

impl Services {
    /// Whether this game build has the feature (the generated thunks' `has`).
    #[must_use]
    pub fn feature(&self, f: Feature) -> bool {
        if is_stage_declaration(f.name()) && !self.content_staged() {
            return false;
        }
        if self.removed_feature(f.name()) {
            return false;
        }
        let previews = self.previews_on.borrow();
        named_with(f.name(), f.kind(), self.audio_groups_known(), self.hosts().drawn, &previews)
    }

    /// Preview features a fake game has (`Longshot.exe mod test`, a test's `allowTextShown`): here, as a game run that
    /// showed them would make them. Never the game's own: its previews are absent until a run shows them.
    pub fn set_previews_on(&self, names: Vec<String>) {
        *self.previews_on.borrow_mut() = names;
    }

    /// Features this game lacks whatever it has, as a build lacks a feature whose hook site is not placed yet: a fake
    /// game's (`Longshot.exe mod test`, a test's `game.removeFeature`). A namespace's members go with it.
    pub fn set_removed_features(&self, names: Vec<String>) {
        *self.removed_features.borrow_mut() = names;
    }

    fn removed_feature(&self, name: &str) -> bool {
        self.removed_features
            .borrow()
            .iter()
            .any(|r| name == r || (name.starts_with(r.as_str()) && name[r.len()..].starts_with('.')))
    }
}

/// The names of the features this game build has, given whether the audio mix knows the game's groups and what the
/// renderer draws: what the loader's resolve is given at the start, before the services are made (`Hosts::audio`'s
/// `groups_known`, `Hosts::drawn`). The content stage's declarations are among them: the game runs every loading
/// mod's content module at the start (`Loader::content_stage`), so a manifest that requires one is met.
#[must_use]
pub fn present(audio_groups: bool, drawn: Drawn) -> Vec<String> {
    Feature::ALL
        .iter()
        .filter(|f| named(f.name(), f.kind(), audio_groups, drawn))
        .map(|f| f.name().to_owned())
        .collect()
}

/// A content stage's declaration (`content.item`, `content.patch`, ...; not `content.read`, the game's data, read
/// without a stage). `has()` answers yes once a content stage has begun this session (one runs now, or one's
/// declarations were added: the game runs the stage at the start, `Loader::content_stage`); in a session where no mod
/// had content, no.
fn is_stage_declaration(name: &str) -> bool {
    name.starts_with("content.") && name != "content.read" && !name.starts_with("content.read.")
}

/// Whether the renderer draws what the feature of that name asks of it (true for one that asks nothing of it).
fn drawn_for(name: &str, drawn: Drawn) -> bool {
    match name {
        "permissions.request" => drawn.prompts,
        "gfx.effect" | "gfx.outputEffect" => drawn.effects,
        "gfx.model" | "gfx.world.model" => drawn.world && drawn.models,
        _ if name == "gfx.world" || name.starts_with("gfx.world.") => drawn.world,
        _ if name == "gfx.programs" || name.starts_with("gfx.programs.") => drawn.programs,
        _ => true,
    }
}

/// The hook sites a feature works through, any one of them enough (a feature its build's site table places none of
/// is absent: its functions may be in the build, but no hook calls them). Empty: it needs none of these.
fn sites_of(name: &str) -> &'static [&'static str] {
    let member = |prefix: &str| name == prefix || name.starts_with(prefix) && name[prefix.len()..].starts_with('.');
    match name {
        _ if member("rules.damageTaken") || member("rules.damageDealt") => &["rules.lifeHit"],
        _ if member("rules.actorLife") => &["rules.lifeInitMax", "rules.lifeInit"],
        _ if member("rules.heals") => &["rules.heal"],
        _ if member("rules.falls") => &["rules.fall"],
        _ if member("rules.rupees") => &["rules.rupees"],
        _ if member("rules.rewards") => &["rewards.drop", "rewards.dropOther", "rewards.gift"],
        _ if member("rules.prices") => &["rules.price", "rules.priceOther"],
        _ if member("rules.bottles") => &["rules.bottle"],
        "actors.setLife" | "actors.damage" | "actors.setPosition" | "actors.setRotation" | "actors.setVelocity"
        | "actors.setVisible" => &["actors.write"],
        "actors.attach" | "actors.detach" | "actors.attached" => &["actors.bind"],
        "actors.answer" => &["actors.answers.isDead", "actors.answers.isThrown", "actors.answers.isPutAway"],
        "actors.light" => &["actors.lights"],
        "actors.pose" | "actors.poseBone" | "actors.setPose" | "actors.clearPose" => {
            &["actors.pose", "actors.poseInline", "actors.poseLoop", "actors.poseCall", "actors.poseCallOther"]
        }
        "actors.freeze" => &["actors.hold"],
        "actors.play" | "actors.expression" | "actors.setAnimVar" | "actors.stopAnimation" => &["actors.animate"],
        "actors.setAnimRate" | "actors.clearAnimRate" => &["actors.animAdvance"],
        "actors.setAnimationRules" | "actors.clearAnimationRules" | "actors.animated" => &["actors.animPlay"],
        // (the spawner works from Hero's update, player.update: not the actors' own site)
        "actors.spawn" | "actors.remove" | "actors.despawn" => &[],
        _ if member("actors") => &["actors.update"],
        "items.checked" | "items.grant" | "items.pending" | "items.remove" => &["items.pouchAdd"],
        "items.granted" => &["items.pouchAdded"],
        "camera.override.near" | "camera.setFovScale" => &["camera.lens"],
        "camera.override.drivePlayerFacing" => &["camera.update"],
        "camera.override.roll" => &["camera.view"],
        "camera.override.lens" => &["camera.lens", "jitter.viewRows", "jitter.viewRowX", "jitter.viewRowY"],
        "camera.override.collide" => &["physics.stepped", "physics.steppedOther"],
        "game.songPlayed" => &["clayflute.melody"],
        _ => &[],
    }
}

/// Whether the feature of that name and kind is here (`audio_groups`: the audio mix knows the game's groups;
/// `drawn`: what the renderer draws).
fn named(name: &str, kind: FeatureKind, audio_groups: bool, drawn: Drawn) -> bool {
    named_with(name, kind, audio_groups, drawn, &[])
}

/// [`named`], with the preview features in `previews` here.
fn named_with(name: &str, kind: FeatureKind, audio_groups: bool, drawn: Drawn, previews: &[String]) -> bool {
    use game_core::state::field as st;
    if (PREVIEW_ABSENT.contains(&name) && !previews.iter().any(|p| p == name)) || !drawn_for(name, drawn) {
        return false;
    }
    let sites = sites_of(name);
    if !sites.is_empty() && !sites.iter().any(|s| game_sites::placed(s)) {
        return false;
    }
    if let Some(own) = host_own(name) {
        return own;
    }
    // (a Preview feature a fake game shows, its sites placed: there, as a game run that showed it would make it)
    if PREVIEW_ABSENT.contains(&name) && previews.iter().any(|p| p == name) {
        return true;
    }
    let items = game_core::items::features();
    let rules = game_core::rules::features();
    match name {
        "game.flags"
        | "game.flags.get"
        | "game.flags.has"
        | "game.flags.placement"
        | "game.flagChanged"
        | "game.paused"
        | "game.songPlayed" => true,
        "game.state" | "game.after" | "game.saveWriting" => state_has(st::MODE),
        "game.state.timeOfDay" => state_has(st::TIME_OF_DAY),
        "game.mapLoading" | "game.mapLoaded" => state_has(st::LOADING | st::MAP),
        "game.flags.set" => game_core::locations::Location::flags_setBool.func().is_some(),
        "game.pause" => state_has(st::MODE) && game_core::pause::features() & game_core::pause::feature::HOLD != 0,
        "player" | "player.state" => player_has(game_core::player::field::PRESENT),
        "player.state.position" => player_has(game_core::player::field::POS),
        "player.state.velocity" => player_has(game_core::player::field::VEL),
        "player.state.life" => player_has(game_core::player::field::LIFE),
        "player.state.maxLife" => player_has(game_core::player::field::MAX_LIFE),
        "player.state.rupees" => player_has(game_core::player::field::RUPEES),
        "player.state.maxRupees" => player_has(game_core::player::field::WALLET),
        "player.state.skulltulas" => player_has(game_core::player::field::TOKENS),
        "player.state.heartPieces" => player_has(game_core::player::field::PIECES),
        "player.set" => {
            use game_core::player::field as p;
            player_has(p::LIFE | p::MAX_LIFE | p::RUPEES)
        }
        "player.setPosition" => player_has(game_core::player::field::PRESENT) && actors_have(Actors::WRITE_POS),
        "player.provideStat" => player_has(game_core::player::field::PIECES),
        "player.setAge" | "world" | "world.destinations" | "world.travel" | "world.states" | "world.state"
        | "world.setState" => true,
        // (the closest-point call, the manager's variable and the update's site found in this build: game_core::nav)
        "nav" | "nav.closest" => game_core::nav::features() & game_core::nav::CLOSEST != 0,
        // (the query, its filter and both step sites found in this build: game_core::rays)
        "world.ray" => game_core::rays::features() & game_core::rays::ON != 0,
        // (and the game's every-hit ray query: its constructor, its hit list's vtable and clear)
        "world.rayAll" => game_core::rays::features() & game_core::rays::ALL != 0,
        "world.sphereCast"
        | "world.sphereCastAll"
        | "world.capsuleCast"
        | "world.capsuleCastAll"
        | "world.boxCast"
        | "world.boxCastAll"
        | "world.overlapSphere"
        | "world.overlapCapsule"
        | "world.overlapBox" => game_core::rays::features() & game_core::rays::SHAPES != 0,
        "items" => items.checked || items.granted || items.give || items.held,
        "items.checked" => items.checked,
        "items.granted" => items.granted,
        "items.grant" | "items.pending" | "items.remove" => items.give,
        "items.held" => items.held,
        "items.registerUsable" | "items.isSelected" | "items.setUsableCount" => game_core::equipment::available(),
        "content.item.independentSlot" => game_core::equipment::independent_slots_available(),
        "rules" | "rules.remove" => rules.damage || rules.spawn,
        "rules.damageTaken" | "rules.damageTaken.add" | "rules.damageDealt" | "rules.damageDealt.add" => rules.damage,
        "rules.actorLife" | "rules.actorLife.add" => rules.spawn,
        "rules.skips" | "rules.skips.add" => true,
        "rules.rewards" | "rules.rewards.add" => game_core::rewards::features(),
        "rules.heals" | "rules.heals.add" => scale_has(game_core::rules::ScaleKind::Heal),
        "rules.falls" | "rules.falls.add" => scale_has(game_core::rules::ScaleKind::Fall),
        "rules.rupees" | "rules.rupees.add" => scale_has(game_core::rules::ScaleKind::Rupees),
        "rules.bottles" | "rules.bottles.add" => game_core::rewards::bottles_features(),
        "rules.prices" | "rules.prices.add" => game_core::rewards::prices_features(),
        "actors"
        | "actors.list"
        | "actors.info"
        | "actors.alive"
        | "actors.spawned"
        | "actors.removed"
        | "actors.lifted"
        | "actors.thrown"
        | "actors.dropped"
        | "actors.lifted.lifter" => actors_have(Actors::LIST),
        "actors.died" => actors_have(Actors::LIFE),
        "actors.setLife" => actors_have(Actors::WRITE_LIFE),
        "actors.damage" => actors_have(Actors::DAMAGE),
        "actors.setPosition" => actors_have(Actors::WRITE_POS),
        "actors.setRotation" => actors_have(Actors::WRITE_ROT),
        "actors.setVelocity" => actors_have(Actors::WRITE_VEL),
        "actors.setVisible" => actors_have(Actors::WRITE_SHOWN),
        "actors.light" => actors_have(Actors::LIGHT),
        "actors.info.target" => actors_have(Actors::LIST | Actors::TARGET),
        "actors.info.behaviour" => actors_have(Actors::LIST | Actors::BEHAVIOUR),
        "actors.attach" | "actors.detach" | "actors.attached" => {
            game_core::attach::features() && actors_have(Actors::LIST)
        }
        "actors.answer" => game_core::queries::features() != 0 && actors_have(Actors::LIST),
        "actors.pose" | "actors.poseBone" | "actors.setPose" | "actors.clearPose" => {
            game_core::pose::features().pose && actors_have(Actors::LIST)
        }
        "actors.freeze" => game_core::pose::features().hold && actors_have(Actors::LIST),
        "actors.animation" | "actors.faceNames" => game_core::anim::features().read && actors_have(Actors::LIST),
        "actors.play" | "actors.expression" | "actors.setAnimVar" | "actors.stopAnimation" => {
            game_core::anim::features().ask && actors_have(Actors::LIST)
        }
        "actors.setAnimRate" | "actors.clearAnimRate" => game_core::anim::features().rate && actors_have(Actors::LIST),
        "actors.setAnimationRules" | "actors.clearAnimationRules" | "actors.animated" => {
            game_core::anim::features().hook && actors_have(Actors::LIST)
        }
        "actors.damaged" => actors_have(Actors::LIFE) && rules.damage,
        "actors.spawn" | "actors.remove" => game_core::spawn::features().spawn && actors_have(Actors::LIST),
        "actors.despawn" => game_core::spawn::features().despawn && actors_have(Actors::LIST),
        "camera" | "camera.state" | "camera.state.fov" | "camera.override" => state_has(st::MODE),
        // (the core's lens: through camera.lens, above)
        "camera.setFovScale" => state_has(st::MODE),
        // (a rig's options: each through its site, above)
        "camera.override.near" => state_has(st::MODE),
        // (the view site writes a rolled view's matrix; the lens is put on the projection's rows at the jitter sites)
        "camera.override.roll" | "camera.override.lens" => state_has(st::MODE),
        // (and the view site, where the game's own view shows how its camera's yaw turns the view)
        "camera.override.drivePlayerFacing" => state_has(st::MODE) && game_sites::placed("camera.view"),
        "camera.override.collide" => state_has(st::MODE) && game_core::rays::features() & game_core::rays::ON != 0,
        "camera.follow" => state_has(st::MODE) && actors_have(Actors::LIST),
        "audio.setGroupVolume" | "audio.duck" => audio_groups,
        "net" | "net.connect" | "net.fetch" => host_sys::net::available(host_sys::net::Kind::WebSocket),
        "ipc" | "ipc.connect" => host_sys::net::available(host_sys::net::Kind::Ipc),
        // (a namespace or a module the lists above do not name: here when one of its members is)
        _ if matches!(kind, FeatureKind::Namespace | FeatureKind::Module) => {
            let prefix = format!("{name}.");
            Feature::ALL
                .iter()
                .filter(|f| f.name().starts_with(&prefix) && !matches!(f.kind(), FeatureKind::Namespace))
                .any(|f| named_with(f.name(), f.kind(), audio_groups, drawn, previews))
        }
        _ => false,
    }
}

/// The host's own services, in every build: `Some(true)`; `None` for one the game decides.
fn host_own(name: &str) -> Option<bool> {
    const OWN: [&str; 25] = [
        "log",
        "game",
        "game.frame",
        "game.update",
        "settings",
        "permissions",
        "dev",
        "time",
        "stopping",
        "mods",
        "worker",
        "gfx",
        "content",
        "files",
        "memory",
        "romfs",
        "hooks",
        "storage",
        "input",
        "ui",
        "audio",
        "settingsHost",
        "modsHost",
        "i18n",
        "stats",
    ];
    const OWN_PREFIXES: [&str; 19] = [
        "log.",
        "settings.",
        "permissions.",
        "dev.",
        "time.",
        "gfx.",
        "content.",
        "files.",
        "memory.",
        "romfs.",
        "hooks.",
        "storage.",
        "input.",
        "ui.",
        "audio.",
        "settingsHost.",
        "modsHost.",
        "i18n.",
        "stats.",
    ];
    if name == "has" || OWN.contains(&name) {
        return Some(true);
    }
    // Independent item slots depend on the build's inventory sites, the audio groups on the mix.
    if matches!(name, "content.item.independentSlot" | "audio.setGroupVolume" | "audio.duck") {
        return None;
    }
    // (a saved flag of the content stage: Preview until a run shows a save keeping one)
    if name == "content.flag.saved" {
        return Some(false);
    }
    // (texture packs and recipes: the game side reads them at the start (api::textures) and the renderer replaces at
    // upload, in every build)
    if name == "gfx.textures" {
        return Some(true);
    }
    OWN_PREFIXES.iter().any(|p| name.starts_with(p)).then_some(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hosts_own_services_are_always_here_and_preview_ones_absent() {
        assert_eq!(host_own("log.info"), Some(true));
        assert_eq!(host_own("files.textSync"), Some(true));
        assert_eq!(host_own("content.flag.saved"), Some(false));
        assert_eq!(host_own("gfx.textures"), Some(true), "texture packs and recipes");
        assert_eq!(host_own("audio.duck"), None);
        assert_eq!(host_own("actors.list"), None);
        assert!(PREVIEW_ABSENT.contains(&"game.textShown"));
        // (the rays, run in the game: here when the build has the query and its step sites, which the stand-in has not)
        assert!(!PREVIEW_ABSENT.contains(&"world.ray"));
        assert!(!named("world.ray", FeatureKind::Function, false, Drawn::default()));
        assert!(!named("world.rayAll", FeatureKind::Function, false, Drawn::default()));
    }

    /// What the renderer does not draw in this build is absent, so `has()` says so and the calls throw
    /// NotAvailableError rather than wait for ever: a mod's shader effects, the world layer, the permission prompt.
    /// A member whose hook sites the build's site table does not place is absent, whatever functions the build has:
    /// the stand-in's build has no site table.
    #[test]
    fn a_member_whose_sites_are_not_placed_is_absent() {
        host_sys::fake::reset();
        host_sys::fake::set_build("t", "00112233445566778899aabbccddeeff00112233");
        assert_eq!(sites_of("rules.heals.add"), ["rules.heal"]);
        assert_eq!(sites_of("actors.setLife"), ["actors.write"]);
        assert!(sites_of("actors.spawn").is_empty() && sites_of("log.info").is_empty());
        for name in ["rules.heals", "rules.damageTaken.add", "actors.setLife", "actors.list", "items.grant"] {
            assert!(!named(name, FeatureKind::Function, false, Drawn::default()), "{name}");
        }
    }

    #[test]
    fn a_content_declaration_is_absent_until_a_stage_begins() {
        assert!(is_stage_declaration("content.item") && is_stage_declaration("content.patch"));
        assert!(!is_stage_declaration("content.read") && !is_stage_declaration("content.read.row"));
        assert!(present(false, Drawn::default()).iter().any(|n| n == "content.item"), "the game runs the stage");
        let services = Services::for_tests(std::sync::Arc::new(crate::disk::MemDisk::new()));
        let item = Feature::ALL.iter().find(|f| f.name() == "content.item").unwrap();
        assert!(!services.feature(*item), "no stage began");
        let id = crate::call::ModId::new("me/a");
        services.content_added(&id, content::plan::Content::new("me/a", "en"));
        assert!(services.feature(*item), "a stage's declarations were added");
    }

    /// What a host's renderer does not draw (`Drawn::default()`: the tests' services) is absent, so `has()` says so and
    /// the calls throw NotAvailableError rather than wait for ever. The game's own renderer draws the prompt
    /// (`longshot-game`'s `hosts::drawn`).
    #[test]
    fn what_no_renderer_draws_is_absent() {
        let services = Services::for_tests(std::sync::Arc::new(crate::disk::MemDisk::new()));
        for name in ["gfx.effect", "gfx.outputEffect", "gfx.world", "permissions.request"] {
            let f = Feature::ALL.iter().find(|f| f.name() == name).unwrap_or_else(|| panic!("{name} is a feature"));
            assert!(!services.feature(*f), "{name}");
        }
        let log = Feature::ALL.iter().find(|f| f.name() == "log").unwrap();
        assert!(services.feature(*log));
    }

    /// A renderer that draws the world layer's shapes but not its models has `gfx.world` and not `gfx.model` or
    /// `gfx.world.model`; one that draws both has all three.
    #[test]
    fn models_are_there_only_where_the_renderer_draws_them() {
        let names = |drawn: Drawn| {
            let p = present(false, drawn);
            ["gfx.world", "gfx.world.line", "gfx.model", "gfx.world.model"].map(|n| p.iter().any(|x| x == n))
        };
        assert_eq!(names(Drawn { world: true, ..Drawn::default() }), [true, true, false, false]);
        assert_eq!(names(Drawn { world: true, models: true, ..Drawn::default() }), [true; 4]);
        assert_eq!(names(Drawn { models: true, ..Drawn::default() }), [false; 4]);
    }
}
