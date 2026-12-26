//! `claysong/audio` (audio.c, ported from untested C): a mod's sounds of its own folder, played plain, at a point of
//! the world, or on an actor (each placed voice's gain and side from the camera every frame), and the game's own sound
//! groups (`setGroupVolume` under the claim `audio.groups`, `duck`). The mix is [`Mixer`]'s, which the host's mixer
//! thread runs ([`Services::audio_mixer`]). A sound loaded `{ stream: true }` is an Ogg Vorbis file kept as it is,
//! each voice of it decoded as it plays ([`audio_mix`]'s streams).

use std::collections::BTreeMap;
use std::sync::Arc;

use game_sites::MainThread;

use crate::bindings::{
    AudioApi, DuckApi, DuckOptions, GroupVolumeOptions, HandleType, PadRouteOptions, PlayOptions, SoundApi,
    SoundEffects, SoundGroup, SoundLoadOptions, SoundState, Vec3, VoiceApi,
};
use crate::call::{CallCx, ModId};
use crate::error::{ApiError, ApiResult};
use crate::journal::LiveKey;
use crate::value::Handle;

use super::Services;
use super::audio_mix::{self, Codec, Mixer, Play, VoiceSet};
use super::slots::Slots;

/// Ducks a mod holds at once.
pub const DUCKS_PER_MOD: usize = 8;

#[derive(Debug, Clone, Copy)]
enum Place {
    At([f64; 3]),
    On(Handle),
}

struct Placed {
    place: Place,
    at: [f64; 3],
    near: f64,
    far: f64,
}

/// The audio service's state: the handles of sounds, voices and ducks, the placed voices, the groups' holder.
pub(crate) struct AudioService {
    pub(crate) mixer: Arc<Mixer>,
    sounds: Slots<(u64, LiveKey)>,
    voices: Slots<u64>,
    ducks: Slots<(u32, LiveKey)>,
    placed: BTreeMap<u64, Placed>,
    groups_holder: Option<ModId>,
    view: Option<([f64; 3], [f64; 3])>,
}

impl Services {
    /// A mod's sounds and voices as the mixer holds them, for a fake game's `game.audio` (`Longshot.exe mod test`):
    /// `{ sounds: [{ path, state, duration, failure }], voices: [{ id, sound, volume, pan, pitch, loop, gain, side,
    /// waiting, at, actor }] }`; `actor` is a placed voice's actor's address, `at` its point.
    pub fn audio_of(&self, main: &MainThread, id: &ModId) -> serde_json::Value {
        use serde_json::json;
        let a = self.audio.borrow();
        let sounds: Vec<serde_json::Value> = a
            .mixer
            .sounds_of(id.as_str())
            .into_iter()
            .map(|(_, path, st)| {
                let (state, duration, failure) = match st {
                    super::audio_mix::SoundState::Loading => ("loading", None, String::new()),
                    super::audio_mix::SoundState::Ready { seconds } => ("ready", seconds, String::new()),
                    super::audio_mix::SoundState::Failed(why) => ("failed", None, why),
                };
                json!({ "path": path, "state": state, "duration": duration, "failure": failure })
            })
            .collect();
        let voices: Vec<serde_json::Value> = a
            .mixer
            .voices_of(id.as_str())
            .into_iter()
            .map(|v| {
                let (at, actor) = match a.placed.get(&v.id).map(|p| p.place) {
                    Some(Place::At(p)) => (json!({ "x": p[0], "y": p[1], "z": p[2] }), serde_json::Value::Null),
                    Some(Place::On(h)) => (
                        serde_json::Value::Null,
                        game_core::actors::find(main, game_core::actors::Handle { id: h.id, generation: h.generation })
                            .map_or(serde_json::Value::Null, |x| json!(x.address)),
                    ),
                    None => (serde_json::Value::Null, serde_json::Value::Null),
                };
                json!({
                    "id": v.id, "sound": v.sound, "volume": v.volume, "pan": v.pan, "pitch": v.pitch, "loop": v.looped,
                    "gain": v.gain, "side": v.side, "waiting": v.waiting, "at": at, "actor": actor,
                })
            })
            .collect();
        json!({ "sounds": sounds, "voices": voices })
    }
}

impl AudioService {
    /// The handles of voices that ended (on their own, or stopped and faded) given back: one look at the mixer.
    fn voices_sweep(&mut self) {
        if self.voices.len() == 0 {
            return;
        }
        let heard = self.mixer.heard_voices();
        self.voices.retain(|v| heard.binary_search(v).is_ok());
    }
}

impl Default for AudioService {
    fn default() -> Self {
        Self {
            mixer: Arc::new(Mixer::default()),
            sounds: Slots::new(HandleType::Sound, audio_mix::SOUNDS_PER_MOD * 8),
            voices: Slots::new(HandleType::Voice, audio_mix::VOICES * 4),
            ducks: Slots::new(HandleType::Duck, audio_mix::DUCKS),
            placed: BTreeMap::new(),
            groups_holder: None,
            view: None,
        }
    }
}

/// A sound's path: a `.wav` or `.ogg` file of the mod's folder, 1 to 255 bytes.
fn sound_path(p: &str) -> ApiResult<bool> {
    if p.is_empty() || p.len() > 255 {
        return Err(ApiError::argument("path is a file of the mod's folder, 1 to 255 bytes: \"sounds/chime.ogg\""));
    }
    if p.starts_with('/') || p.contains('\\') || p.contains(':') {
        return Err(ApiError::argument(format!(
            "path {p:?} is not relative to the mod's folder with '/' between folders"
        )));
    }
    if p.split('/').any(|x| x.is_empty() || x == "." || x == "..") {
        return Err(ApiError::argument(format!(
            "path {p:?} has an empty, \".\" or \"..\" part: name a file inside the mod's folder"
        )));
    }
    let lower = p.to_ascii_lowercase();
    if lower.ends_with(".ogg") {
        Ok(true)
    } else if lower.ends_with(".wav") {
        Ok(false)
    } else {
        Err(ApiError::argument(format!("path {p:?} is not a .wav or .ogg file")))
    }
}

fn effects_of(at: &str, e: Option<&SoundEffects>, p: &mut Play) -> ApiResult<()> {
    let Some(e) = e else { return Ok(()) };
    if let Some(lp) = e.lowpass {
        if !(20.0..=20000.0).contains(&lp) {
            return Err(ApiError::argument(format!("{at}.lowpass is from 20 to 20000 Hz, given {lp}")));
        }
        p.lowpass = lp;
    }
    if let Some(r) = &e.reverb {
        let room = r.room.unwrap_or(0.5);
        let wet = r.wet.unwrap_or(0.3);
        if !(0.0..=1.0).contains(&room) {
            return Err(ApiError::argument(format!("{at}.reverb.room is from 0 to 1, given {room}")));
        }
        if !(0.0..=1.0).contains(&wet) {
            return Err(ApiError::argument(format!("{at}.reverb.wet is from 0 to 1, given {wet}")));
        }
        p.room = room;
        p.wet = wet;
    }
    Ok(())
}

fn play_of(o: &PlayOptions) -> ApiResult<Play> {
    let mut p = Play {
        volume: o.volume.unwrap_or(1.0),
        pan: o.pan.unwrap_or(0.0),
        pitch: o.pitch.unwrap_or(1.0),
        looped: o.r#loop == Some(true),
        ..Play::default()
    };
    if !(0.0..=2.0).contains(&p.volume) {
        return Err(ApiError::argument(format!("options.volume is from 0 to 2, given {}", p.volume)));
    }
    if !(-1.0..=1.0).contains(&p.pan) {
        return Err(ApiError::argument(format!("options.pan is from -1 to 1, given {}", p.pan)));
    }
    if !(0.25..=4.0).contains(&p.pitch) {
        return Err(ApiError::argument(format!("options.pitch is from 0.25 to 4, given {}", p.pitch)));
    }
    effects_of("options.effects", o.effects.as_ref(), &mut p)?;
    Ok(p)
}

fn range_of(o: &PlayOptions) -> ApiResult<(f64, f64)> {
    let (near, far) = (o.near.unwrap_or(2.0), o.far.unwrap_or(50.0));
    if !(0.1..=1000.0).contains(&near) {
        return Err(ApiError::argument(format!("options.near is from 0.1 to 1000 metres, given {near}")));
    }
    if !(far > near && far <= 10000.0) {
        return Err(ApiError::argument(format!(
            "options.far is more than near ({near}) and at most 10000 metres, given {far}"
        )));
    }
    Ok((near, far))
}

fn group_index(g: SoundGroup) -> usize {
    match g {
        SoundGroup::Music => 0,
        SoundGroup::Effects => 1,
        SoundGroup::Voices => 2,
    }
}

impl Services {
    /// The mods' mix, for the host's mixer thread ([`Mixer::mix`], [`Mixer::groups_frame`]).
    #[must_use]
    pub fn audio_mixer(&self) -> Arc<Mixer> {
        Arc::clone(&self.audio.borrow().mixer)
    }

    /// Whether the game's groups are known (the host's audio output says).
    pub(crate) fn audio_groups_known(&self) -> bool {
        self.hosts().audio.is_some_and(|a| a.groups_known())
    }

    fn voice_id(&self, cx: &CallCx<'_>, h: Handle) -> Option<u64> {
        self.audio.borrow().voices.get(cx.mod_id, h).copied()
    }

    fn audio_play(&self, cx: &CallCx<'_>, sound: Handle, place: Option<Place>, o: &PlayOptions) -> ApiResult<Handle> {
        let mut p = play_of(o)?;
        let range = if place.is_some() { Some(range_of(o)?) } else { None };
        if let Some(Place::At(at)) = place
            && !at.iter().all(|c| c.abs() <= 100_000.0)
        {
            return Err(ApiError::argument("the position is more than 100000 m from the world's origin"));
        }
        p.placed = place.is_some();
        let mut a = self.audio.borrow_mut();
        let sid = a.sounds.get(cx.mod_id, sound).map(|(s, _)| *s).ok_or_else(|| ApiError::stale("sound"))?;
        let vid = a.mixer.play(sid, p).map_err(ApiError::limit)?;
        if a.voices.len() >= audio_mix::VOICES * 4 {
            // (handles of voices that ended since the frame's sweep: given back first)
            a.voices_sweep();
        }
        let Some(h) = a.voices.insert(cx.mod_id, vid) else {
            // (started already: stopped, or it would play on with no handle to stop it)
            a.mixer.stop(vid);
            return Err(ApiError::limit("the mods' voices are full"));
        };
        if let (Some(place), Some((near, far))) = (place, range) {
            let at = match place {
                Place::At(at) => at,
                Place::On(_) => a.view.map_or([0.0; 3], |(eye, _)| eye),
            };
            a.placed.insert(vid, Placed { place, at, near, far });
        }
        drop(a);
        if let Ok(main) = cx.main() {
            // (heard from its place from its first audio frame)
            self.audio_place(main);
        }
        Ok(h)
    }

    /// Each frame: the handles of voices that ended given back, and every placed voice's gain and side from where it
    /// is (its actor's position when it is on one).
    pub(crate) fn audio_place(&self, main: &MainThread) {
        let mut a = self.audio.borrow_mut();
        a.voices_sweep();
        if a.placed.is_empty() {
            return;
        }
        match game_core::camera::last() {
            game_core::camera::Last::Live(c) => a.view = Some((c.eye, c.target)),
            game_core::camera::Last::NotLive => a.view = None,
            game_core::camera::Last::Torn => {}
        }
        let mixer = Arc::clone(&a.mixer);
        let view = a.view;
        a.placed.retain(|vid, p| {
            if !mixer.playing(*vid) {
                return false;
            }
            if let Place::On(h) = p.place
                && let Some(pos) =
                    game_core::actors::find(main, game_core::actors::Handle { id: h.id, generation: h.generation })
                        .and_then(|x| x.pos)
            {
                p.at = pos.map(f64::from);
            }
            // (no camera: where it was heard last)
            if let Some((eye, target)) = view {
                let (g, pan) = audio_mix::spatial(eye, target, p.at, p.near, p.far);
                mixer.place(*vid, g, pan);
            }
            true
        });
    }

    fn sound_drop(&self, id: &ModId, h: Handle) -> Option<LiveKey> {
        let mut a = self.audio.borrow_mut();
        let (sid, live) = a.sounds.remove(id, h)?;
        a.mixer.sound_release(sid);
        Some(live)
    }

    fn duck_drop(&self, id: &ModId, h: Handle) -> Option<LiveKey> {
        let mut a = self.audio.borrow_mut();
        let (d, live) = a.ducks.remove(id, h)?;
        a.mixer.duck_remove(d);
        Some(live)
    }

    /// A stopped mod's voices stopped and sounds freed; its groups back to the game's level over a quarter second.
    pub(crate) fn audio_gone(&self, main: &MainThread, id: &ModId) {
        let mut a = self.audio.borrow_mut();
        a.mixer.owner_gone(id.as_str());
        a.voices.remove_owner(id);
        if a.groups_holder.as_ref() == Some(id) {
            for g in 0..audio_mix::GROUPS {
                a.mixer.group_set(g, 1.0, 0.25);
            }
            a.groups_holder = None;
            drop(a);
            self.claims.borrow_mut().release(main, id.as_str(), "audio.groups");
        }
    }
}

impl AudioApi for Services {
    fn load(&self, cx: &mut CallCx<'_>, path: &str, options: &SoundLoadOptions) -> ApiResult<Handle> {
        let main = cx.main()?;
        let ogg = sound_path(path)?;
        if options.stream == Some(true) && !ogg {
            return Err(ApiError::argument(format!("path {path:?}: a streamed sound is an Ogg Vorbis file (.ogg)")));
        }
        let id = cx.mod_id.clone();
        let stream = options.stream == Some(true);
        let limit = if stream { audio_mix::STREAM_FILE_MAX } else { audio_mix::FILE_MAX };
        // (a file too big, or not there, makes a sound that failed, as the C's read on its decoding thread did: the
        // handle is given and its state tells why)
        let read = self.mod_file(&id, path, limit);
        let volume = self
            .manifest(id.as_str())
            .map_or(1.0, |m| self.settings.borrow().sound_volume(&self.storage.borrow(), id.as_str(), m.version));
        let hosts = self.hosts();
        let codec = if stream { Codec::Stream(hosts.streams) } else { Codec::Whole(hosts.decode) };
        let mixer = self.audio_mixer();
        let sid = mixer.load(id.as_str(), path, volume, read, codec).map_err(ApiError::limit)?;
        let h = match self.audio.borrow_mut().sounds.insert(&id, (sid, LiveKey::default())) {
            Some(h) => h,
            None => {
                mixer.sound_release(sid);
                return Err(ApiError::limit("the mods' sounds are full"));
            }
        };
        let owner = id.clone();
        let live = self.live_add(main, &id, format!("a sound ({path})"), move |s, _| {
            s.sound_drop(&owner, h);
        });
        if let Some(x) = self.audio.borrow_mut().sounds.get_mut(&id, h) {
            x.1 = live;
        }
        Ok(h)
    }

    fn set_group_volume(
        &self,
        cx: &mut CallCx<'_>,
        group: SoundGroup,
        gain: f64,
        options: &GroupVolumeOptions,
    ) -> ApiResult<()> {
        let main = cx.main()?;
        let fade = options.fade.unwrap_or(0.0);
        if !(0.0..=1.0).contains(&gain) {
            return Err(ApiError::argument(format!(
                "gain is from 0 (silent) to 1 (as the game plays it), given {gain}"
            )));
        }
        if !(0.0..=audio_mix::GROUP_FADE_MAX).contains(&fade) {
            return Err(ApiError::argument(format!(
                "options.fade is from 0 to {} seconds, given {fade}",
                audio_mix::GROUP_FADE_MAX
            )));
        }
        let holder = self.audio.borrow().groups_holder.clone();
        if holder.as_ref() != Some(cx.mod_id) {
            self.claims.borrow_mut().take(main, cx.mod_id.as_str(), "audio.groups")?;
            self.audio.borrow_mut().groups_holder = Some(cx.mod_id.clone());
        }
        let mut a = self.audio.borrow_mut();
        a.mixer.group_set(group_index(group), gain, fade);
        // (every group as the game plays it: the claim given back)
        if (0..audio_mix::GROUPS).all(|g| (a.mixer.group_target(g) - 1.0).abs() < 1e-9) {
            a.groups_holder = None;
            drop(a);
            self.claims.borrow_mut().release(main, cx.mod_id.as_str(), "audio.groups");
        }
        Ok(())
    }

    fn duck(&self, cx: &mut CallCx<'_>, options: &DuckOptions) -> ApiResult<Handle> {
        let main = cx.main()?;
        let (gain, attack, release) =
            (options.gain.unwrap_or(0.25), options.attack.unwrap_or(0.1), options.release.unwrap_or(0.5));
        if !(0.0..=1.0).contains(&gain) {
            return Err(ApiError::argument(format!("options.gain is from 0 to 1, given {gain}")));
        }
        for (n, v) in [("attack", attack), ("release", release)] {
            if !(0.0..=audio_mix::GROUP_FADE_MAX).contains(&v) {
                return Err(ApiError::argument(format!(
                    "options.{n} is from 0 to {} seconds, given {v}",
                    audio_mix::GROUP_FADE_MAX
                )));
            }
        }
        let id = cx.mod_id.clone();
        let h = {
            let mut a = self.audio.borrow_mut();
            if a.ducks.count_of(&id) >= DUCKS_PER_MOD {
                return Err(ApiError::limit(format!(
                    "a mod holds at most {DUCKS_PER_MOD} ducks at once: release one first"
                )));
            }
            let d = a.mixer.duck_add(gain, attack, release).ok_or_else(|| {
                ApiError::limit(format!("{} ducks stand already (every mod's): release one first", audio_mix::DUCKS))
            })?;
            match a.ducks.insert(&id, (d, LiveKey::default())) {
                Some(h) => h,
                None => {
                    a.mixer.duck_remove(d);
                    return Err(ApiError::limit("the ducks are full"));
                }
            }
        };
        let owner = id.clone();
        let live = self.live_add(main, &id, "a duck of the game's music".into(), move |s, _| {
            s.duck_drop(&owner, h);
        });
        if let Some(x) = self.audio.borrow_mut().ducks.get_mut(&id, h) {
            x.1 = live;
        }
        Ok(h)
    }

    fn route_to_pad(
        &self,
        cx: &mut CallCx<'_>,
        archive: &str,
        asset: &str,
        options: &PadRouteOptions,
    ) -> ApiResult<Handle> {
        self.pad_route_add(cx, archive, asset, options)
    }

    fn play(&self, cx: &mut CallCx<'_>, sound: Handle, options: &PlayOptions) -> ApiResult<Handle> {
        self.audio_play(cx, sound, None, options)
    }

    fn play_at(&self, cx: &mut CallCx<'_>, sound: Handle, position: &Vec3, options: &PlayOptions) -> ApiResult<Handle> {
        self.audio_play(cx, sound, Some(Place::At([position.x, position.y, position.z])), options)
    }

    fn play_on(&self, cx: &mut CallCx<'_>, sound: Handle, actor: Handle, options: &PlayOptions) -> ApiResult<Handle> {
        self.audio_play(cx, sound, Some(Place::On(actor)), options)
    }
}

impl SoundApi for Services {
    fn state(&self, cx: &mut CallCx<'_>, this: Handle) -> ApiResult<SoundState> {
        let a = self.audio.borrow();
        let (sid, _) = a.sounds.get(cx.mod_id, this).ok_or_else(|| ApiError::stale("sound"))?;
        Ok(match a.mixer.sound_state(*sid) {
            Some(audio_mix::SoundState::Ready { .. }) => SoundState::Ready,
            Some(audio_mix::SoundState::Failed(_)) => SoundState::Failed,
            _ => SoundState::Loading,
        })
    }

    fn failure(&self, cx: &mut CallCx<'_>, this: Handle) -> ApiResult<String> {
        let a = self.audio.borrow();
        let (sid, _) = a.sounds.get(cx.mod_id, this).ok_or_else(|| ApiError::stale("sound"))?;
        Ok(match a.mixer.sound_state(*sid) {
            Some(audio_mix::SoundState::Failed(why)) => why,
            _ => String::new(),
        })
    }

    fn duration(&self, cx: &mut CallCx<'_>, this: Handle) -> ApiResult<Option<f64>> {
        let a = self.audio.borrow();
        let (sid, _) = a.sounds.get(cx.mod_id, this).ok_or_else(|| ApiError::stale("sound"))?;
        Ok(match a.mixer.sound_state(*sid) {
            // (a streamed file whose last page says no length: null)
            Some(audio_mix::SoundState::Ready { seconds }) => seconds,
            _ => None,
        })
    }

    fn release(&self, cx: &mut CallCx<'_>, this: Handle) -> ApiResult<()> {
        if let Some(k) = self.sound_drop(cx.mod_id, this) {
            self.live_end(k);
        }
        Ok(())
    }
}

impl VoiceApi for Services {
    fn playing(&self, cx: &mut CallCx<'_>, this: Handle) -> ApiResult<bool> {
        Ok(self.voice_id(cx, this).is_some_and(|v| self.audio.borrow().mixer.playing(v)))
    }

    fn stop(&self, cx: &mut CallCx<'_>, this: Handle) -> ApiResult<()> {
        let mut a = self.audio.borrow_mut();
        // (its handle given back: a stopped voice is not heard again)
        if let Some(v) = a.voices.remove(cx.mod_id, this) {
            a.mixer.stop(v);
            a.placed.remove(&v);
        }
        Ok(())
    }

    fn set_volume(&self, cx: &mut CallCx<'_>, this: Handle, volume: f64) -> ApiResult<bool> {
        if !(0.0..=2.0).contains(&volume) {
            return Err(ApiError::argument(format!("volume is from 0 to 2, given {volume}")));
        }
        Ok(self.voice_id(cx, this).is_some_and(|v| self.audio.borrow().mixer.voice_set(v, VoiceSet::Volume(volume))))
    }

    fn set_pan(&self, cx: &mut CallCx<'_>, this: Handle, pan: f64) -> ApiResult<bool> {
        if !(-1.0..=1.0).contains(&pan) {
            return Err(ApiError::argument(format!("pan is from -1 to 1, given {pan}")));
        }
        Ok(self.voice_id(cx, this).is_some_and(|v| self.audio.borrow().mixer.voice_set(v, VoiceSet::Pan(pan))))
    }

    fn set_pitch(&self, cx: &mut CallCx<'_>, this: Handle, pitch: f64) -> ApiResult<bool> {
        if !(0.25..=4.0).contains(&pitch) {
            return Err(ApiError::argument(format!("pitch is from 0.25 to 4, given {pitch}")));
        }
        Ok(self.voice_id(cx, this).is_some_and(|v| self.audio.borrow().mixer.voice_set(v, VoiceSet::Pitch(pitch))))
    }

    fn set_effects(&self, cx: &mut CallCx<'_>, this: Handle, effects: &SoundEffects) -> ApiResult<bool> {
        let mut probe = Play::default();
        effects_of("effects", Some(effects), &mut probe)?;
        let Some(v) = self.voice_id(cx, this) else { return Ok(false) };
        self.audio.borrow().mixer.voice_effects(v, probe.lowpass, probe.room, probe.wet).map_err(ApiError::limit)
    }

    fn move_to(&self, cx: &mut CallCx<'_>, this: Handle, position: &Vec3) -> ApiResult<bool> {
        let at = [position.x, position.y, position.z];
        if !at.iter().all(|c| c.abs() <= 100_000.0) {
            return Err(ApiError::argument("the position is more than 100000 m from the world's origin"));
        }
        let Some(v) = self.voice_id(cx, this) else { return Ok(false) };
        let mut a = self.audio.borrow_mut();
        if !a.mixer.playing(v) {
            return Ok(false);
        }
        // (a voice of play(): placed from now on, heard as playAt's defaults)
        let p = a.placed.entry(v).or_insert(Placed { place: Place::At(at), at, near: 2.0, far: 50.0 });
        p.place = Place::At(at);
        p.at = at;
        drop(a);
        if let Ok(main) = cx.main() {
            self.audio_place(main);
        }
        Ok(true)
    }
}

impl DuckApi for Services {
    fn release(&self, cx: &mut CallCx<'_>, this: Handle) -> ApiResult<()> {
        if let Some(k) = self.duck_drop(cx.mod_id, this) {
            self.live_end(k);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::call::{CallHost, HeapCharge, HeapCounter, Promise, Settlements};
    use crate::disk::MemDisk;
    use crate::value::{CallbackId, Value};

    struct Host(Arc<Settlements>);

    impl CallHost for Host {
        fn promise(&mut self) -> Promise {
            self.0.promise(1)
        }
        fn call_now(&mut self, _cb: CallbackId) -> ApiResult<Value> {
            Err(ApiError::host("none"))
        }
        fn keep(&mut self, _cb: CallbackId) {}
        fn release(&mut self, _cb: CallbackId) {}
        fn charge(&mut self, bytes: usize) -> Option<HeapCharge> {
            HeapCharge::take(&HeapCounter::new(1 << 20), bytes)
        }
        fn fault(&mut self, _at: &str, _what: &str) {}
    }

    /// Services with mod `a/x`'s folder holding `click.wav` (`frames` frames at 48 kHz), its handle loaded and ready.
    fn with_sound(main: &MainThread, frames: usize) -> (Services, ModId, Handle) {
        host_sys::fake::reset();
        let disk = Arc::new(MemDisk::new());
        disk.put("mods/a/click.wav", audio_mix::decode::tests::wav16(48_000, 1, &vec![8000; frames]));
        let s = Services::for_tests(disk);
        let id = ModId::new("a/x");
        s.set_mod_root(&id, Some("mods/a".into()));
        let mut h = Host(Arc::default());
        let mut cx = CallCx::on_main(main, &id, &mut h);
        let sound = AudioApi::load(&s, &mut cx, "click.wav", &SoundLoadOptions::default()).unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        while SoundApi::state(&s, &mut cx, sound).unwrap() != SoundState::Ready {
            assert!(Instant::now() < end, "the sound did not load");
            std::thread::sleep(Duration::from_millis(1));
        }
        (s, id, sound)
    }

    /// One audio frame (20 ms) mixed: a 10 ms voice has ended after it.
    fn mix(s: &Services) {
        let mut pcm = vec![0i16; 960 * 2];
        s.audio_mixer().mix(&mut pcm, 2);
    }

    #[test]
    fn a_stopped_voice_gives_its_handle_back() {
        let main = MainThread::for_tests();
        let (s, id, sound) = with_sound(&main, 480);
        let mut h = Host(Arc::default());
        let mut cx = CallCx::on_main(&main, &id, &mut h);
        for n in 0..600 {
            let v = AudioApi::play(&s, &mut cx, sound, &PlayOptions::default())
                .unwrap_or_else(|e| panic!("play {n}: {e:?}"));
            VoiceApi::stop(&s, &mut cx, v).unwrap();
            assert_eq!(s.audio.borrow().voices.len(), 0, "play {n}: the stopped voice still holds its handle");
            mix(&s);
        }
    }

    #[test]
    fn voices_that_ended_give_their_handles_back() {
        let main = MainThread::for_tests();
        let (s, id, sound) = with_sound(&main, 480);
        let mut h = Host(Arc::default());
        let mut cx = CallCx::on_main(&main, &id, &mut h);
        for n in 0..600 {
            let v = AudioApi::play(&s, &mut cx, sound, &PlayOptions::default())
                .unwrap_or_else(|e| panic!("play {n}: {e:?}"));
            mix(&s);
            assert!(!VoiceApi::playing(&s, &mut cx, v).unwrap(), "play {n}: a 10 ms sound ended in 20 ms");
        }
        // (each frame's sweep: no handle left of a voice that ended)
        s.audio_place(&main);
        assert_eq!(s.audio.borrow().voices.len(), 0);
    }

    #[test]
    fn sound_paths_are_wav_or_ogg_inside_the_folder() {
        assert_eq!(sound_path("sounds/a.OGG").ok(), Some(true));
        assert_eq!(sound_path("a.wav").ok(), Some(false));
        assert!(sound_path("a.mp3").is_err());
        assert!(sound_path("../a.wav").is_err());
    }

    #[test]
    fn play_options_are_held_to_their_ranges() {
        assert!(play_of(&PlayOptions { volume: Some(3.0), ..PlayOptions::default() }).is_err());
        assert!(play_of(&PlayOptions { pitch: Some(0.1), ..PlayOptions::default() }).is_err());
        let p = play_of(&PlayOptions::default()).unwrap();
        assert!((p.volume - 1.0).abs() < 1e-12 && !p.looped);
    }
}
