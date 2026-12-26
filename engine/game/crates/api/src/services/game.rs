//! The services that read the game (services_game.c): `game.state`, `game.flags.get`/`has`/`placement`, `player.state`
//! and the numbers mods give it (`player.provideStat`); and the
//! game's moments (game_events.c, text_shown.c): `game.mapLoading`, `mapLoaded`, `saveWriting`, `flagChanged`,
//! `paused`, `songPlayed` and the filter `game.textShown`, polled once a frame while a mod listens; and the content
//! flags bound to the songs (`content.flag`'s `bind: "clayflute.sung"`), handed to the game side as they change.
//!
//! Every read is bounded (game-core's), made on the main thread at the acquire phase, and carries the frame it was made in.
//! With no listener every watch is off and nothing of the game is read.

use std::borrow::Cow;
use std::collections::BTreeSet;

use game_sites::MainThread;

use crate::bindings::{
    Age, EventId, FilterId, FlagChange, GameApi, GameFlagsApi, GameMode, GamePaused, GameState, MapLoaded, MapLoading,
    PlayerApi, PlayerChanges, PlayerStat, PlayerState, SaveWriting, Song, SongPlayed, SongSource, TextShown, Vec3,
};
use crate::call::{CallCx, ModId, Promise};
use crate::error::{ApiError, ApiResult, ErrorClass};
use crate::journal::LiveKey;
use crate::script::ScriptHost;
use crate::value::{CallbackId, FromValue, Handle, Json, ToValue, Value};

use super::Services;

/// A watched flag's name, at most this many bytes (`FLAG_NAME`).
pub const FLAG_NAME: usize = 256;

/// The game's moments' state between frames.
#[derive(Default)]
pub(crate) struct GameEvents {
    /// The flags watched, by name and hash, in the order the listeners named them.
    names: Vec<(String, u32)>,
    told_full: bool,
    /// The pause as the last frame saw it: `None` with no baseline (nothing listened).
    paused_seen: Option<(bool, bool)>,
    /// The texts' sites are on.
    texts_on: bool,
    /// The flags bound to `"clayflute.sung"` as last handed to the game side.
    song_binds: Vec<u32>,
}

/// Placements' flags `game.flags.placement` keeps where it found, at most (a read after the first is one entry).
const PLACEMENT_CURSORS: usize = 64;

/// The numbers the mods give (`player.provideStat`): each mod's, in the order given, the last the one used.
#[derive(Default)]
pub(crate) struct Provided {
    heart_containers: Vec<(ModId, Option<i32>, LiveKey)>,
    /// Where each placement's flag was found (`game.flags.placement`), the latest read last.
    cursors: Vec<(u64, game_core::flags::Bool64Cursor)>,
}

impl Provided {
    /// The count the game side uses: the last given.
    fn publish(&self) {
        game_core::travel::set_heart_containers_taken(self.heart_containers.last().and_then(|(_, v, _)| *v));
    }
}

/// The game's hash of a flag's name.
#[must_use]
pub fn flag_hash(name: &str) -> u32 {
    game_core::flags::hash(name.as_bytes())
}

/// A flag's name as a mod gives it to `game.flags` and `flagChanged`: a game name as it is, or one of a mod's content
/// flags by its id, as the runtime takes a mod's content (`":Seen"` the calling mod's own, `"owner/name:Seen"` another
/// mod's), as its game name: the mod's word, a dot and the id, as `content.flag` names it ([`content::plan::word`]).
/// `None`: a name with a `:` that names no flag (no id after it, an id that is not a declaration's, no mod for `":id"`).
#[must_use]
pub fn flag_name<'a>(caller: &ModId, name: &'a str) -> Option<Cow<'a, str>> {
    let Some((owner, id)) = name.split_once(':') else { return Some(Cow::Borrowed(name)) };
    // (a mod's tests run as "tests:<id>", for that mod: its ":id" is the mod's, as `script::testing` names it)
    let caller = caller.as_str().strip_prefix("tests:").unwrap_or(caller.as_str());
    let owner = if owner.is_empty() { caller } else { owner };
    (!owner.is_empty() && content::plan::id_ok(id)).then(|| Cow::Owned(format!("{}.{id}", content::plan::word(owner))))
}

/// The `UnknownNameError` of a name with a `:` that names no content flag.
fn no_flag(name: &str) -> ApiError {
    ApiError::new(
        ErrorClass::UnknownName,
        format!(
            "no flag named {name:?} in this game build (\":id\" names one of your mod's content flags, \"<mod>:id\" \
             another mod's)"
        ),
    )
}

/// A number flag of that name: `Ok(Some)` its value, `Ok(None)` none, `Err` the game's flags are not made yet.
fn flag_value(hash: u32) -> Result<Option<i64>, ()> {
    game_core::watch::flag_value(hash).map_err(|_| ())
}

fn vec3(v: [f32; 3]) -> Vec3 {
    Vec3 { x: f64::from(v[0]), y: f64::from(v[1]), z: f64::from(v[2]) }
}

impl Services {
    /// The game's mode as the API names it: a mod's pause makes play read paused.
    #[must_use]
    pub fn game_mode(&self) -> GameMode {
        let Some(s) = game_core::state::read() else { return GameMode::Title };
        match s.mode {
            game_core::state::Mode::Loading => GameMode::Loading,
            game_core::state::Mode::Play if self.pause_held() => GameMode::Paused,
            game_core::state::Mode::Play => GameMode::Play,
            game_core::state::Mode::Paused => GameMode::Paused,
            game_core::state::Mode::Movie => GameMode::Movie,
            game_core::state::Mode::Title => GameMode::Title,
        }
    }

    /// The frame being run (the acquire phase's number).
    #[must_use]
    pub fn frame_no(&self) -> i64 {
        i64::try_from(self.frame_no.get()).unwrap_or(i64::MAX)
    }

    /// `on()` of `game.flagChanged` checked by the service (the script's host asks before it keeps the listener): a
    /// name too long or empty, one this build lacks, or one flag more than the game watches, all mods together. A flag
    /// named by its id (`":Seen"`, [`flag_name`]) is kept as its game name: `Some` is the filter the host keeps in place
    /// of the one given, so the event's flag (its game name) matches it.
    pub fn flag_watch_refused(
        &self,
        id: &ModId,
        filter: &Value,
        watched: &[(ModId, Option<Value>)],
    ) -> ApiResult<Option<Value>> {
        let Some(Value::String(given)) = filter.field("flag") else { return Ok(None) };
        if given.is_empty() || given.len() > FLAG_NAME {
            return Err(ApiError::argument(format!(
                "claysong/game flagChanged.on(): a flag's name is 1 to {FLAG_NAME} bytes (this one is {})",
                given.len()
            )));
        }
        let Some(name) = flag_name(id, given) else {
            return Err(ApiError::unknown_name("flags", given));
        };
        let kept = match &name {
            Cow::Borrowed(_) => None,
            Cow::Owned(n) => match filter {
                Value::Record(f) => Some(Value::Record(
                    f.iter()
                        .map(|(k, v)| (k.clone(), if k == "flag" { Value::String(n.clone()) } else { v.clone() }))
                        .collect(),
                )),
                _ => None,
            },
        };
        let name: &str = &name;
        if name.is_empty() || name.len() > FLAG_NAME {
            return Err(ApiError::argument(format!(
                "claysong/game flagChanged.on(): a flag's name is 1 to {FLAG_NAME} bytes (this one is {})",
                name.len()
            )));
        }
        let h = flag_hash(name);
        // (the game's flags not made yet: not known, taken)
        if let Ok(None) = flag_value(h) {
            return Err(ApiError::unknown_name("flags", name));
        }
        let mut distinct = BTreeSet::new();
        let mut found = false;
        for (_, f) in watched {
            if let Some(Value::String(n)) = f.as_ref().and_then(|f| f.field("flag")) {
                let g = flag_hash(n);
                found |= g == h;
                distinct.insert(g);
            }
        }
        if !found && distinct.len() >= game_core::watch::FLAGS_MAX {
            return Err(ApiError::limit(format!(
                "claysong/game flagChanged.on(): {} flags are watched already, all mods together",
                game_core::watch::FLAGS_MAX
            )));
        }
        Ok(kept)
    }

    /// The game's moments of this frame (after `dev.reloading` and `stopping`): the watches set from the
    /// running mods' listeners, then polled, and what they saw fired in order.
    pub(crate) fn game_events_step(&mut self, main: &MainThread, scripts: &mut dyn ScriptHost) {
        // (a listener looked for first, with no list made: most frames no mod listens to most of them)
        let listens = |s: &Services, ev: EventId| -> Vec<(ModId, Option<Value>)> {
            if !scripts.listened(ev as u16) {
                return Vec::new();
            }
            scripts_subs(&*scripts, ev).into_iter().filter(|(id, _)| s.holds(id, "state.read")).collect()
        };
        let maps =
            !listens(self, EventId::GameMapLoading).is_empty() || !listens(self, EventId::GameMapLoaded).is_empty();
        let maps = maps && self.feature_by_name("game.mapLoading");
        let saves = !listens(self, EventId::GameSaveWriting).is_empty() && self.feature_by_name("game.saveWriting");
        let pauses = !listens(self, EventId::GamePaused).is_empty();
        let songs = !listens(self, EventId::GameSongPlayed).is_empty() && self.feature_by_name("game.songPlayed");
        if songs != game_core::clayflute::watch_on() {
            game_core::clayflute::watch(songs);
        }
        // (the running mods' flags bound to the songs: set by the game side as each is recognised, before its flow goes
        // on; handed over when they change)
        let binds = self.content_binds("clayflute.sung");
        if binds != self.game_events.borrow().song_binds {
            game_core::clayflute::binds(&binds);
            self.game_events.borrow_mut().song_binds = binds;
        }
        let mut names: Vec<(String, u32)> = Vec::new();
        let mut full = false;
        for (_, f) in listens(self, EventId::GameFlagChanged) {
            let Some(Value::String(n)) = f.as_ref().and_then(|f| f.field("flag")) else { continue };
            if names.iter().any(|(m, _)| m == n) {
                continue;
            }
            if names.len() == game_core::watch::FLAGS_MAX || n.len() > FLAG_NAME {
                full = true;
                continue;
            }
            names.push((n.clone(), flag_hash(n)));
        }
        {
            let mut ev = self.game_events.borrow_mut();
            if full && !ev.told_full {
                ev.told_full = true;
                host_sys::log::warn(&format!(
                    "script runtime: more than {} flags named by flagChanged listeners: the first {} are watched",
                    game_core::watch::FLAGS_MAX,
                    game_core::watch::FLAGS_MAX
                ));
            }
            ev.names.clone_from(&names);
        }
        // (the reload of the map follows the loads too, with no listener: `reload`)
        let maps = maps || super::reload::RELOAD.watching();
        if maps != game_core::watch::maps_on(main) {
            game_core::watch::maps(main, maps);
        }
        if saves != game_core::watch::saves_on() {
            game_core::watch::saves(saves);
        }
        let hashes: Vec<u32> = {
            let mut seen = BTreeSet::new();
            names.iter().map(|(_, h)| *h).filter(|h| seen.insert(*h)).collect()
        };
        if !hashes.is_empty() || game_core::watch::flags_count(main) > 0 {
            game_core::watch::flags_set(main, &hashes);
        }
        let frame = self.frame_no();
        if maps {
            for e in game_core::watch::maps_poll(main) {
                match &e {
                    game_core::watch::MapEvent::Loading { .. } => {
                        super::reload::RELOAD.map_loading(&content::layers::LAYERS);
                    }
                    game_core::watch::MapEvent::Loaded { map, .. } => super::reload::RELOAD.map_loaded(map),
                }
                let (id, payload) = match e {
                    game_core::watch::MapEvent::Loading { from } => (
                        EventId::GameMapLoading,
                        MapLoading { frame, from: (!from.is_empty()).then_some(from) }.to_value(),
                    ),
                    game_core::watch::MapEvent::Loaded { map, from } => (
                        EventId::GameMapLoaded,
                        MapLoaded { frame, map, from: (!from.is_empty()).then_some(from) }.to_value(),
                    ),
                };
                scripts.fire(main, self, id as u16, &payload, None);
            }
        }
        if saves {
            // (each request its own event: two in a frame, two)
            for _ in 0..game_core::watch::saves_take() {
                scripts.fire(main, self, EventId::GameSaveWriting as u16, &SaveWriting { frame }.to_value(), None);
            }
        }
        if !hashes.is_empty() {
            for c in game_core::watch::flags_poll(main) {
                // (a payload names the flag as its listener did: two names of one hash are each told)
                for (name, _) in names.iter().filter(|(_, h)| *h == c.hash) {
                    let p = FlagChange { frame, flag: name.clone(), value: c.value, previous: c.previous };
                    scripts.fire(main, self, EventId::GameFlagChanged as u16, &p.to_value(), None);
                }
            }
        }
        if pauses {
            let game = game_core::pause::types().is_some_and(|held| held & game_core::pause::MENU_TYPES != 0);
            let by_mod = self.pause_held();
            let was = self.game_events.borrow().paused_seen;
            if let Some((g, m)) = was
                && (g != game || m != by_mod)
            {
                let p = GamePaused { frame, paused: game || by_mod, game, r#mod: by_mod };
                scripts.fire(main, self, EventId::GamePaused as u16, &p.to_value(), None);
            }
            self.game_events.borrow_mut().paused_seen = Some((game, by_mod));
        } else {
            // (no listener: nothing read; the next listener's first frame is a baseline)
            self.game_events.borrow_mut().paused_seen = None;
        }
        if songs {
            for s in game_core::clayflute::take() {
                let Some(&song) = Song::ALL.get(usize::from(s.song)) else { continue };
                // (SongSource's order: buttons, microphone)
                let source = SongSource::ALL[usize::from(s.sung)];
                let p = SongPlayed { frame, song, source };
                scripts.fire(main, self, EventId::GameSongPlayed as u16, &p.to_value(), None);
            }
        }
    }

    /// `game.textShown`: while a running mod filters it, each text a message box opened since is made a draft (its
    /// tags as content's text names them), run through the filters in load order, and a changed text handed back to
    /// the game; a cancel shows an empty text.
    pub(crate) fn text_shown_step(&mut self, main: &MainThread, scripts: &mut dyn ScriptHost) {
        let want = !self.running.get_mut().is_empty()
            && scripts.filter_subscribed(FilterId::GameTextShown as u16) > 0
            && game_core::texts::features() & game_core::texts::ON != 0
            && self.feature_by_name("game.textShown");
        let on = self.game_events.get_mut().texts_on;
        if want != on {
            game_core::texts::watch(main, want);
            self.game_events.get_mut().texts_on = want;
        }
        if !want {
            return;
        }
        let tags = content::text::Tags::game();
        while let Some(seen) = game_core::texts::take(main) {
            let tagged = content::text::tags::tagged_text(&seen.text, content::text::Encoding::Utf8, tags);
            let draft = TextShown {
                frame: self.frame_no(),
                file: seen.file.clone(),
                label: seen.label.clone(),
                text: tagged.clone(),
            };
            let len = u32::try_from(seen.text.len()).unwrap_or(u32::MAX);
            let Some(out) = scripts.filter(main, self, FilterId::GameTextShown as u16, draft.to_value()) else {
                game_core::texts::replace(main, seen.hash, len, b"");
                continue;
            };
            let Ok(d) = TextShown::from_value(&out, "the draft") else { continue };
            if d.text == tagged {
                continue;
            }
            match content::text::tags::encode(content::text::Encoding::Utf8, &d.text, tags) {
                Err(e) => host_sys::log::warn(&format!(
                    "game.textShown: the text of {}:{} is shown as the game has it: its tags do not read ({e})",
                    seen.file, seen.label
                )),
                Ok(mut bytes) => {
                    bytes.pop(); // (its terminator)
                    if bytes.len() >= game_core::texts::TEXT_MAX {
                        host_sys::log::warn(&format!(
                            "game.textShown: the text of {}:{} is shown as the game has it: the filters made it {} bytes, past {}",
                            seen.file,
                            seen.label,
                            bytes.len(),
                            game_core::texts::TEXT_MAX - 1
                        ));
                    } else if !game_core::texts::replace(main, seen.hash, len, &bytes) {
                        host_sys::log::warn(&format!(
                            "game.textShown: the text of {}:{} is shown as the game has it: {} changed texts wait already",
                            seen.file,
                            seen.label,
                            game_core::texts::POOL
                        ));
                    }
                }
            }
        }
        game_core::texts::frame(main);
    }

    /// Whether the feature of that schema name is in this build.
    pub fn feature_by_name(&self, name: &str) -> bool {
        crate::bindings::Feature::by_name(name).is_some_and(|f| self.feature(f))
    }
}

/// The live subscriptions of an event, from the script host.
fn scripts_subs(scripts: &dyn ScriptHost, ev: EventId) -> Vec<(ModId, Option<Value>)> {
    scripts.subscriptions(ev as u16)
}

impl Services {
    /// `game.state()`'s value now (a native mod's through [`super::ModApi::game_state`]).
    #[must_use]
    pub fn game_state_now(&self) -> GameState {
        let s = game_core::state::read();
        let mode = self.game_mode();
        let s = s.unwrap_or_default();
        GameState {
            frame: self.frame_no(),
            mode,
            // (the game's names are ASCII; anything else: nothing)
            map: s.map.filter(|m| !m.is_empty() && m.is_ascii()),
            age: s.child.map(|c| if c { Age::Child } else { Age::Adult }),
            time_of_day: s.hours.filter(|h| (0.0..24.0).contains(h)),
            // (the game's own flag, at the title too: a save's load from the file select, before there is a map)
            loading: s.loading == Some(true),
        }
    }
}

impl GameApi for Services {
    fn state(&self, _cx: &mut CallCx<'_>) -> ApiResult<GameState> {
        Ok(self.game_state_now())
    }

    fn after(&self, cx: &mut CallCx<'_>, seconds: f64, r#fn: CallbackId) -> ApiResult<()> {
        self.timer_add(cx, seconds, r#fn, true, false)
    }

    fn pause(&self, cx: &mut CallCx<'_>) -> ApiResult<Handle> {
        self.game_pause(cx)
    }
}

impl Services {
    /// A mod's count taken away (it gave another, or stopped): its live effect's key, if it had one.
    fn provided_give(&self, id: &ModId) -> Option<LiveKey> {
        let mut p = self.provided.borrow_mut();
        let at = p.heart_containers.iter().position(|(m, _, _)| m == id)?;
        let (_, _, key) = p.heart_containers.remove(at);
        p.publish();
        Some(key)
    }
}

impl GameFlagsApi for Services {
    fn get(&self, cx: &mut CallCx<'_>, name: &str) -> ApiResult<i64> {
        let name = &*flag_name(cx.mod_id, name).ok_or_else(|| no_flag(name))?;
        match flag_value(flag_hash(name)) {
            Ok(Some(v)) => Ok(v),
            Err(()) => Err(ApiError::new(
                ErrorClass::UnknownName,
                "the game's flags are not made yet (flags.has says false until they are)",
            )),
            Ok(None) => {
                Err(ApiError::new(ErrorClass::UnknownName, format!("no flag named {name:?} in this game build")))
            }
        }
    }

    fn has(&self, cx: &mut CallCx<'_>, name: &str) -> ApiResult<bool> {
        Ok(flag_name(cx.mod_id, name).is_some_and(|n| matches!(flag_value(flag_hash(&n)), Ok(Some(_)))))
    }

    fn set(&self, cx: &mut CallCx<'_>, name: &str, value: i64) -> ApiResult<bool> {
        let name = flag_name(cx.mod_id, name).ok_or_else(|| no_flag(name))?;
        self.flag_set(cx, &name, value)
    }

    fn placement(&self, _cx: &mut CallCx<'_>, id: &str) -> ApiResult<Option<bool>> {
        let Some(key) = super::rules::placement_id(id) else {
            let shown: String = id.chars().take(40).collect();
            return Err(ApiError::argument(format!(
                "{shown:?} is no placement id (16 hex digits, 0x before them or not)"
            )));
        };
        let Some(data) = game_core::flags::GameData::current() else { return Ok(None) };
        let mut p = self.provided.borrow_mut();
        let mut cursor = match p.cursors.iter().position(|(k, _)| *k == key) {
            Some(i) => p.cursors.remove(i).1,
            None => game_core::flags::Bool64Cursor::default(),
        };
        let done = data.bool64(key, &mut cursor);
        if p.cursors.len() >= PLACEMENT_CURSORS {
            p.cursors.remove(0);
        }
        p.cursors.push((key, cursor));
        Ok(done)
    }
}

impl PlayerApi for Services {
    fn state(&self, _cx: &mut CallCx<'_>) -> ApiResult<Option<PlayerState>> {
        let p = game_core::player::read();
        if !p.present {
            return Ok(None);
        }
        Ok(Some(PlayerState {
            frame: self.frame_no(),
            position: vec3(p.pos.unwrap_or_default()),
            velocity: vec3(p.vel.unwrap_or_default()),
            life: p.life.unwrap_or(0),
            max_life: p.max_life.unwrap_or(0),
            rupees: p.rupees.unwrap_or(0),
            max_rupees: p.wallet.unwrap_or(0),
            skulltulas: p.tokens,
            heart_pieces: p.pieces,
        }))
    }

    fn set(&self, cx: &mut CallCx<'_>, changes: &PlayerChanges) -> ApiResult<bool> {
        self.player_set(cx, changes)
    }

    fn set_position(&self, cx: &mut CallCx<'_>, position: &Vec3) -> ApiResult<bool> {
        let Some(hero) = game_core::player::actor() else { return Ok(false) };
        self.actor_write_position(cx, hero, position)
    }

    fn set_age(&self, cx: &mut CallCx<'_>, age: &str, promise: Promise) -> ApiResult<()> {
        self.travel_age(cx, age, promise)
    }

    fn provide_stat(&self, cx: &mut CallCx<'_>, stat: PlayerStat, value: &Json) -> ApiResult<()> {
        let main = cx.main()?;
        let PlayerStat::HeartContainers = stat;
        let top = game_core::travel::HEART_CONTAINERS;
        let value = match value.to_value()? {
            serde_json::Value::Null => None,
            v => match v.as_i64().and_then(|n| i32::try_from(n).ok()) {
                Some(n) if (0..=top).contains(&n) => Some(n),
                _ => {
                    let shown: String = value.as_str().chars().take(40).collect();
                    return Err(ApiError::argument(format!(
                        "the boss heart containers taken are a whole number from 0 to {top}, or null; given {shown}"
                    )));
                }
            },
        };
        let id = cx.mod_id.clone();
        // (the mod's earlier value goes; the new one is the last given)
        let key = match self.provided_give(&id) {
            Some(key) => key,
            None => {
                let owner = id.clone();
                self.live_add(main, &id, "a count of the heart containers (player.provideStat)".into(), move |s, _| {
                    s.provided_give(&owner);
                })
            }
        };
        let mut p = self.provided.borrow_mut();
        p.heart_containers.push((id, value, key));
        p.publish();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The FNV-1a 32 of `s`, written out here: what `content.flag` names a mod's flags by.
    fn fnv32(s: &str) -> u32 {
        s.bytes().fold(0x811c_9dc5, |h, c| (h ^ u32::from(c)).wrapping_mul(0x0100_0193))
    }

    #[test]
    fn a_flag_is_named_by_its_game_name_or_a_mods_content_flag_by_its_id() {
        let me = ModId::new("features/flags");
        assert_eq!(flag_name(&me, "PlayerStatus.Life").as_deref(), Some("PlayerStatus.Life"));
        assert!(matches!(flag_name(&me, "PlayerStatus.Life"), Some(Cow::Borrowed(_))), "a game name is not copied");
        let own = format!("M{:08x}.Seen", fnv32("features/flags"));
        assert_eq!(flag_name(&me, ":Seen").as_deref(), Some(own.as_str()), "\":Seen\": the mod's own, as content.flag");
        let other = format!("M{:08x}.Seen", fnv32("other/mod"));
        assert_eq!(flag_name(&me, "other/mod:Seen").as_deref(), Some(other.as_str()), "\"other/mod:Seen\": that mod's");
        for bad in [":9Seen", ":", "a:b:c", ":A234567890123456789012345", ":Se-en"] {
            assert_eq!(flag_name(&me, bad), None, "{bad:?} names no content flag");
        }
        assert_eq!(flag_name(&ModId::new(""), ":Seen"), None, "\":id\" with no mod");
        assert_eq!(
            flag_name(&ModId::new("tests:features/flags"), ":Seen").as_deref(),
            Some(own.as_str()),
            "a mod's tests name its flags as the mod does"
        );
    }
}
