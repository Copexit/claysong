//! `claysong/audio`'s `routeToPad` (`audio.pad`): the routes of the game's own sounds to the controller's speaker.
//!
//! A route names sounds by two patterns, over the name of a sound archive of the game's (`Sound/Resource/<archive>.bars.zs`)
//! and the name of a sound in it, and says where they play ([`PadMode`]) and how strongly the pad vibrates meanwhile. The
//! routes are published whole, in the order they were made, to the host ([`PadRouteSink`], `longshot-game`'s
//! `pad_routes`), which reads the player's archives, finds each sound's route by [`route_of`] and plays it on the pad as
//! the route's mode says (`host/audio_source.c`, `host/pad_speaker.c`). The host knows no sound's name: the routes do.
//! Each route has a slot, 1 to [`ROUTES`], stable while it stands: the host's id for it.

use crate::bindings::{HandleType, PadMode, PadRouteApi, PadRouteOptions};
use crate::call::{CallCx, ModId};
use crate::error::{ApiError, ApiResult};
use crate::journal::LiveKey;
use crate::value::Handle;

use super::Services;
use super::slots::Slots;

/// The routes standing at once, every mod's (the host's ids 1 to this).
pub const ROUTES: usize = 64;
/// The routes one mod holds at once.
pub const ROUTES_PER_MOD: usize = 32;
/// A pattern's length, in bytes.
pub const PATTERN_MAX: usize = 512;

/// Names matched whole: alternatives separated by `|`, each with `*` for any run of characters and `?` for one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pattern {
    alternatives: Vec<String>,
}

impl Pattern {
    /// The pattern `text`: an ArgumentError (naming `what`) for an empty one, one longer than [`PATTERN_MAX`], or one
    /// with an empty alternative.
    pub fn parse(what: &str, text: &str) -> ApiResult<Self> {
        if text.is_empty() || text.len() > PATTERN_MAX {
            return Err(ApiError::argument(format!(
                "{what} is a pattern of 1 to {PATTERN_MAX} bytes, given {} bytes",
                text.len()
            )));
        }
        let alternatives: Vec<String> = text.split('|').map(str::to_owned).collect();
        if alternatives.iter().any(String::is_empty) {
            return Err(ApiError::argument(format!("{what} {text:?} has an empty pattern between its '|'")));
        }
        Ok(Self { alternatives })
    }

    /// Whether `name` matches one of its alternatives.
    #[must_use]
    pub fn matches(&self, name: &str) -> bool {
        self.alternatives.iter().any(|p| glob(p.as_bytes(), name.as_bytes()))
    }
}

/// Whether `name` matches `pattern` whole (`*` any run, `?` one byte), by the one-star backtrack: linear for a
/// pattern with one star, at most the pattern's length times the name's in all.
fn glob(pattern: &[u8], name: &[u8]) -> bool {
    let (mut p, mut n) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        match pattern.get(p) {
            Some(b'*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(&c) if c == b'?' || c == name[n] => {
                p += 1;
                n += 1;
            }
            _ => match star {
                Some((sp, sn)) => {
                    p = sp + 1;
                    n = sn + 1;
                    star = Some((sp, sn + 1));
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == b'*')
}

/// A route as the host takes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PadRoute {
    /// Its slot, 1 to [`ROUTES`]: the host's id for it while it stands.
    pub slot: u8,
    /// The mod whose route it is.
    pub owner: String,
    /// The archives' names.
    pub archive: Pattern,
    /// The sounds' names in them.
    pub asset: Pattern,
    /// Where they play: 0 with the rest of the game's sound, 1 the controller alone, 2 both (`host/pad_speaker.h`'s
    /// `HOS_PAD_SPEAKER_*`).
    pub mode: u8,
    /// The pad's vibration while one of them plays there, in percent.
    pub rumble: u8,
}

/// The host's number for a mode.
#[must_use]
pub fn mode_code(m: PadMode) -> u8 {
    match m {
        PadMode::Tv => 0,
        PadMode::Pad => 1,
        PadMode::Both => 2,
    }
}

/// The slot of the first route (in `routes`' order: the order they were made) matching the sound `asset` of the archive
/// `archive`; 0 for none.
#[must_use]
pub fn route_of(routes: &[PadRoute], archive: &str, asset: &str) -> u8 {
    routes.iter().find(|r| r.archive.matches(archive) && r.asset.matches(asset)).map_or(0, |r| r.slot)
}

/// Whether some route may match a sound of the archive `archive` (the host reads only those archives).
#[must_use]
pub fn wants(routes: &[PadRoute], archive: &str) -> bool {
    routes.iter().any(|r| r.archive.matches(archive))
}

/// The routes' state: their handles, and the routes in the order they were made.
pub(crate) struct PadRoutesService {
    handles: Slots<(u8, LiveKey)>,
    routes: Vec<PadRoute>,
}

impl Default for PadRoutesService {
    fn default() -> Self {
        Self { handles: Slots::new(HandleType::PadRoute, ROUTES), routes: Vec::new() }
    }
}

impl PadRoutesService {
    /// The lowest free slot.
    fn free_slot(&self) -> Option<u8> {
        (1..=ROUTES).filter_map(|s| u8::try_from(s).ok()).find(|s| self.routes.iter().all(|r| r.slot != *s))
    }
}

impl Services {
    /// The routes now, in the order they were made (the fake game's and the tests' view).
    #[must_use]
    pub fn pad_routes(&self) -> Vec<PadRoute> {
        self.pad.borrow().routes.clone()
    }

    /// The routes published whole to the host.
    fn pad_publish(&self) {
        let Some(sink) = self.hosts().pad else { return };
        let routes = self.pad.borrow().routes.clone();
        sink.publish(&routes);
    }

    /// `audio.routeToPad`.
    pub(crate) fn pad_route_add(
        &self,
        cx: &mut CallCx<'_>,
        archive: &str,
        asset: &str,
        options: &PadRouteOptions,
    ) -> ApiResult<Handle> {
        let main = cx.main()?;
        let archive = Pattern::parse("archive", archive)?;
        let asset = Pattern::parse("asset", asset)?;
        let mode = mode_code(options.mode.unwrap_or(PadMode::Pad));
        let rumble = options.rumble.unwrap_or(100);
        let rumble = u8::try_from(rumble)
            .ok()
            .filter(|r| *r <= 100)
            .ok_or_else(|| ApiError::argument(format!("options.rumble is from 0 to 100 percent, given {rumble}")))?;
        let id = cx.mod_id.clone();
        let h = {
            let mut p = self.pad.borrow_mut();
            if p.handles.count_of(&id) >= ROUTES_PER_MOD {
                return Err(ApiError::limit(format!(
                    "a mod holds at most {ROUTES_PER_MOD} controller speaker routes: release one first"
                )));
            }
            let slot = p.free_slot().ok_or_else(|| {
                ApiError::limit(format!(
                    "{ROUTES} controller speaker routes stand already (every mod's): release one first"
                ))
            })?;
            let h = p
                .handles
                .insert(&id, (slot, LiveKey::default()))
                .ok_or_else(|| ApiError::limit("the routes are full"))?;
            p.routes.push(PadRoute { slot, owner: id.as_str().to_owned(), archive, asset, mode, rumble });
            h
        };
        let owner = id.clone();
        let live =
            self.live_add(main, &id, "a route of the game's sounds to the controller's speaker".into(), move |s, _| {
                s.pad_drop(&owner, h);
            });
        if let Some(x) = self.pad.borrow_mut().handles.get_mut(&id, h) {
            x.1 = live;
        }
        self.pad_publish();
        Ok(h)
    }

    /// A route taken off: its live effect's key, when it stood.
    fn pad_drop(&self, id: &ModId, h: Handle) -> Option<LiveKey> {
        let live = {
            let mut p = self.pad.borrow_mut();
            let (slot, live) = p.handles.remove(id, h)?;
            p.routes.retain(|r| r.slot != slot);
            live
        };
        self.pad_publish();
        Some(live)
    }
}

impl PadRouteApi for Services {
    fn set_mode(&self, cx: &mut CallCx<'_>, this: Handle, mode: PadMode) -> ApiResult<()> {
        let changed = {
            let mut p = self.pad.borrow_mut();
            let Some(&(slot, _)) = p.handles.get(cx.mod_id, this) else { return Ok(()) };
            let code = mode_code(mode);
            match p.routes.iter_mut().find(|r| r.slot == slot) {
                Some(r) if r.mode != code => {
                    r.mode = code;
                    true
                }
                _ => false,
            }
        };
        if changed {
            self.pad_publish();
        }
        Ok(())
    }

    fn release(&self, cx: &mut CallCx<'_>, this: Handle) -> ApiResult<()> {
        if let Some(k) = self.pad_drop(cx.mod_id, this) {
            self.live_end(k);
        }
        Ok(())
    }
}

/// [`PadRouteSink`] for the tests: the last list published.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct Kept(pub std::sync::Mutex<Vec<PadRoute>>);

#[cfg(test)]
impl super::host::PadRouteSink for Kept {
    fn publish(&self, routes: &[PadRoute]) {
        *self.0.lock().unwrap() = routes.to_vec();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use game_sites::MainThread;

    use super::*;
    use crate::bindings::AudioApi;
    use crate::call::{CallHost, HeapCharge, HeapCounter, Promise, Settlements};
    use crate::disk::MemDisk;
    use crate::services::host::Hosts;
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

    fn pattern(p: &str) -> Pattern {
        Pattern::parse("p", p).unwrap()
    }

    #[test]
    fn a_pattern_matches_whole_names() {
        assert!(pattern("Fox").matches("Fox") && !pattern("Fox").matches("Foxes") && !pattern("Fox").matches("fox"));
        assert!(pattern("Fox*").matches("Fox") && pattern("Fox*").matches("Foxes"));
        assert!(pattern("VO_*_Fox").matches("VO_en_Fox") && !pattern("VO_*_Fox").matches("VO_en_Foxes"));
        assert!(pattern("*Bark*").matches("8wRASE_Bark_02") && !pattern("*Bark*").matches("SE_Bar"));
        assert!(pattern("a?c").matches("abc") && !pattern("a?c").matches("ac"));
        assert!(pattern("*a*b*c").matches("xxaxxbxxbc") && !pattern("*a*b*c").matches("xxaxxbxxbcd"));
        assert!(pattern("Rock*|Leaf").matches("Rock_Big") && pattern("Rock*|Leaf").matches("Leaf"));
        assert!(!pattern("Rock*|Leaf").matches("Leafs"));
        assert!(pattern("*").matches("") && pattern("**").matches("x"));
    }

    #[test]
    fn a_bad_pattern_is_an_argument_error() {
        for bad in ["", "a||b", "|a", &"x".repeat(PATTERN_MAX + 1)] {
            assert!(Pattern::parse("archive", bad).is_err(), "{bad:?}");
        }
        assert!(Pattern::parse("archive", &"x".repeat(PATTERN_MAX)).is_ok());
    }

    #[test]
    fn the_first_route_made_has_a_sound() {
        let r = |slot, archive: &str, asset: &str| PadRoute {
            slot,
            owner: "a/x".into(),
            archive: pattern(archive),
            asset: pattern(asset),
            mode: 1,
            rumble: 100,
        };
        // (made in this order: the narrower first)
        let routes = [r(3, "Npc_Fox", "*SE_Fox_Call*"), r(1, "Npc_Fox|Dm_Fox", "*SE_Fox_*"), r(2, "Rock*", "*")];
        assert_eq!(route_of(&routes, "Npc_Fox", "SE_Fox_Call00"), 3);
        assert_eq!(route_of(&routes, "Npc_Fox", "SE_Fox_Run"), 1);
        assert_eq!(route_of(&routes, "Dm_Fox", "SE_Fox_Run"), 1);
        assert_eq!(route_of(&routes, "Npc_Fox", "BGM_Fox"), 0, "an archive's other sounds: none");
        assert_eq!(route_of(&routes, "Rock_Big", "anything"), 2);
        assert_eq!(route_of(&routes, "Tree", "SE_Fox_Call00"), 0);
        assert!(wants(&routes, "Dm_Fox") && wants(&routes, "Rock") && !wants(&routes, "Tree"));
    }

    fn services() -> (Services, Arc<Kept>) {
        host_sys::fake::reset();
        let s = Services::for_tests(Arc::new(MemDisk::new()));
        let kept = Arc::new(Kept::default());
        s.set_hosts(Hosts { pad: Some(kept.clone()), ..Hosts::default() });
        (s, kept)
    }

    #[test]
    fn routes_are_published_in_their_order_and_released() {
        let main = MainThread::for_tests();
        let (s, kept) = services();
        let id = ModId::new("a/x");
        let mut h = Host(Arc::default());
        let mut cx = CallCx::on_main(&main, &id, &mut h);
        let both = PadRouteOptions { mode: Some(PadMode::Both), rumble: Some(50) };
        let a = AudioApi::route_to_pad(&s, &mut cx, "Npc_Fox", "*", &PadRouteOptions::default()).unwrap();
        let b = AudioApi::route_to_pad(&s, &mut cx, "Rock*", "*Fall*", &both).unwrap();
        let got = kept.0.lock().unwrap().clone();
        assert_eq!(got.iter().map(|r| (r.slot, r.mode, r.rumble)).collect::<Vec<_>>(), [(1, 1, 100), (2, 2, 50)]);
        PadRouteApi::set_mode(&s, &mut cx, a, PadMode::Tv).unwrap();
        assert_eq!(kept.0.lock().unwrap()[0].mode, 0, "a mode change published");
        PadRouteApi::release(&s, &mut cx, a).unwrap();
        PadRouteApi::release(&s, &mut cx, a).unwrap();
        assert_eq!(kept.0.lock().unwrap().iter().map(|r| r.slot).collect::<Vec<_>>(), [2]);
        let c = AudioApi::route_to_pad(&s, &mut cx, "Tree", "*", &PadRouteOptions::default()).unwrap();
        assert_eq!(
            kept.0.lock().unwrap().iter().map(|r| r.slot).collect::<Vec<_>>(),
            [2, 1],
            "the free slot, made last"
        );
        let _ = (b, c);
    }

    #[test]
    fn the_mods_stop_takes_its_routes_off() {
        let main = MainThread::for_tests();
        let (mut s, kept) = services();
        let id = ModId::new("a/x");
        {
            let mut h = Host(Arc::default());
            let mut cx = CallCx::on_main(&main, &id, &mut h);
            AudioApi::route_to_pad(&s, &mut cx, "Npc_Fox", "*", &PadRouteOptions::default()).unwrap();
        }
        assert_eq!(kept.0.lock().unwrap().len(), 1);
        s.mod_stopped(&main, &id);
        assert!(kept.0.lock().unwrap().is_empty(), "every sound back with the rest");
        assert!(s.pad_routes().is_empty());
    }

    #[test]
    fn the_limits_and_arguments_are_checked() {
        let main = MainThread::for_tests();
        let (s, _) = services();
        let id = ModId::new("a/x");
        let mut h = Host(Arc::default());
        let mut cx = CallCx::on_main(&main, &id, &mut h);
        let loud = PadRouteOptions { mode: None, rumble: Some(101) };
        assert!(AudioApi::route_to_pad(&s, &mut cx, "A", "*", &loud).is_err());
        assert!(AudioApi::route_to_pad(&s, &mut cx, "", "*", &PadRouteOptions::default()).is_err());
        for _ in 0..ROUTES_PER_MOD {
            AudioApi::route_to_pad(&s, &mut cx, "A", "*", &PadRouteOptions::default()).unwrap();
        }
        assert!(AudioApi::route_to_pad(&s, &mut cx, "A", "*", &PadRouteOptions::default()).is_err(), "32 a mod");
        let other = ModId::new("b/y");
        let mut h2 = Host(Arc::default());
        let mut cx2 = CallCx::on_main(&main, &other, &mut h2);
        for _ in 0..ROUTES - ROUTES_PER_MOD {
            AudioApi::route_to_pad(&s, &mut cx2, "B", "*", &PadRouteOptions::default()).unwrap();
        }
        let third = ModId::new("c/z");
        let mut h3 = Host(Arc::default());
        let mut cx3 = CallCx::on_main(&main, &third, &mut h3);
        assert!(AudioApi::route_to_pad(&s, &mut cx3, "C", "*", &PadRouteOptions::default()).is_err(), "64 in all");
    }
}
