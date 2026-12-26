//! The generated traits of the services the first pass ported, wired as thin calls: `claysong/storage` (the `Store`
//! interface of each scope, `storage.save.slot`, `storage.save.flags`), `claysong/settings` and
//! `claysong/permissions`.

use std::sync::Arc;

use crate::bindings::{
    PermissionsApi, SaveProfile, SaveStart, SettingsApi, StorageSaveApi, StorageSaveFlagsApi, StorageSavesApi,
    StoreApi, StoreBinding, TitleSkip,
};
use crate::call::{CallCx, Context, Promise};
use crate::error::{ApiError, ApiResult};
use crate::manifest::ModManifest;
use crate::storage::{Scope, Storage};
use crate::value::Json;
use serde_json::Value as J;

use super::Services;

fn scope_of(b: StoreBinding) -> Scope {
    match b {
        StoreBinding::StorageGlobal => Scope::Global,
        StoreBinding::StorageProfile => Scope::Profile,
        StoreBinding::StorageSave => Scope::Save,
    }
}

/// A stored value's JSON text as a value (`null` for none).
fn json_or_null(text: Option<Arc<str>>) -> ApiResult<Json> {
    match text {
        Some(t) => Json::parse(&t),
        None => Ok(Json::null()),
    }
}

impl Services {
    /// The calling mod's manifest: `ContextError` when it has none (a call from a mod the loader does not know).
    pub(crate) fn manifest_of(&self, cx: &CallCx<'_>) -> ApiResult<Arc<ModManifest>> {
        self.manifest(cx.mod_id.as_str()).ok_or_else(|| ApiError::context("the mod is not running"))
    }

    fn storage_mut(&self) -> std::cell::RefMut<'_, Storage> {
        self.storage.borrow_mut()
    }
}

impl StoreApi for Services {
    fn get(&self, cx: &mut CallCx<'_>, binding: StoreBinding, key: &str) -> ApiResult<Json> {
        let main = cx.main()?;
        let text = self.storage.borrow().get(main, cx.mod_id.as_str(), scope_of(binding), key)?;
        json_or_null(text)
    }

    fn has(&self, cx: &mut CallCx<'_>, binding: StoreBinding, key: &str) -> ApiResult<bool> {
        let main = cx.main()?;
        self.storage.borrow().has(main, cx.mod_id.as_str(), scope_of(binding), key)
    }

    fn set(&self, cx: &mut CallCx<'_>, binding: StoreBinding, key: &str, value: &Json) -> ApiResult<()> {
        let main = cx.main()?;
        self.storage_mut().set(main, cx.mod_id.as_str(), scope_of(binding), key, value.as_str())
    }

    fn remove(&self, cx: &mut CallCx<'_>, binding: StoreBinding, key: &str) -> ApiResult<()> {
        let main = cx.main()?;
        self.storage_mut().remove(main, cx.mod_id.as_str(), scope_of(binding), key)
    }

    fn keys(&self, cx: &mut CallCx<'_>, binding: StoreBinding) -> ApiResult<Vec<String>> {
        let main = cx.main()?;
        self.storage.borrow().keys(main, cx.mod_id.as_str(), scope_of(binding))
    }

    fn used_bytes(&self, cx: &mut CallCx<'_>, binding: StoreBinding) -> ApiResult<i64> {
        let main = cx.main()?;
        self.storage.borrow().used_bytes(main, cx.mod_id.as_str(), scope_of(binding))
    }

    fn data_version(&self, cx: &mut CallCx<'_>, binding: StoreBinding) -> ApiResult<i64> {
        let main = cx.main()?;
        self.storage.borrow().data_version(main, cx.mod_id.as_str(), scope_of(binding))
    }

    fn set_data_version(&self, cx: &mut CallCx<'_>, binding: StoreBinding, version: i64) -> ApiResult<()> {
        let main = cx.main()?;
        self.storage_mut().set_data_version(main, cx.mod_id.as_str(), scope_of(binding), version)
    }
}

impl StorageSaveApi for Services {
    fn slot(&self, cx: &mut CallCx<'_>) -> ApiResult<Option<i64>> {
        let main = cx.main()?;
        Ok(self.storage.borrow().slot(main).map(i64::from))
    }
}

impl StorageSaveFlagsApi for Services {
    fn get(&self, cx: &mut CallCx<'_>, name: &str) -> ApiResult<i64> {
        let main = cx.main()?;
        let m = self.manifest_of(cx)?;
        self.storage.borrow().flag_get(main, cx.mod_id.as_str(), &m, name)
    }

    fn has(&self, cx: &mut CallCx<'_>, name: &str) -> ApiResult<bool> {
        let m = self.manifest_of(cx)?;
        Ok(Storage::flag_has(&m, name))
    }

    fn set(&self, cx: &mut CallCx<'_>, name: &str, value: i64) -> ApiResult<()> {
        let main = cx.main()?;
        let m = self.manifest_of(cx)?;
        self.storage_mut().flag_set(main, cx.mod_id.as_str(), &m, name, value)
    }

    fn names(&self, cx: &mut CallCx<'_>) -> ApiResult<Vec<String>> {
        let m = self.manifest_of(cx)?;
        Ok(Storage::flag_names(&m))
    }
}

impl Services {
    /// Whether a mod's content stage may declare flags of the game's own save (`content.flag`'s `saved: true`, a
    /// patch's bool64 flags): it holds `save.flags`, and the run plays in a profile of its own that is marked not
    /// vanilla-compatible, as `api::profiles` chose it at `game_init` (spec 9.6). The content stage passes the same
    /// rule to [`Services::content_begin`]'s `allow_saved` (the grant, and [`Services::plays_in_flags_profile`]), so
    /// a game started without the profile never writes such a flag into the player's own saves.
    #[must_use]
    pub fn saved_flags_allowed(&self, id: &str) -> bool {
        self.plays_in_flags_profile(id)
            && self.manifest(id).is_some_and(|m| crate::profiles::ProfileMod::of(&m).save_flags)
    }

    /// Whether the run plays in a profile of `id`'s own that is not vanilla-compatible (the content stage's half of
    /// [`Services::saved_flags_allowed`]: its services hold no manifests, and the mod's grant says the rest).
    #[must_use]
    pub fn plays_in_flags_profile(&self, id: &str) -> bool {
        let saves = self.saves.borrow();
        let p = &saves.profile;
        p.folder.is_some() && !p.vanilla_compatible && p.owners.contains_key(id)
    }
}

impl StorageSavesApi for Services {
    fn profile(&self, cx: &mut CallCx<'_>, name: &str) -> ApiResult<bool> {
        // ("": the mod's base profile)
        let name = Some(name).filter(|n| !n.is_empty());
        let m = self.manifest_of(cx)?;
        if !crate::profiles::ProfileMod::of(&m).own_profile() {
            return Err(ApiError::context(
                "the mod plays in the player's own saves: declare saves = \"separate\" in mod.toml for profiles of \
                 its own",
            ));
        }
        if let Some(n) = name {
            crate::profiles::check_name(n).map_err(ApiError::argument)?;
        }
        let id = cx.mod_id.as_str();
        let run = self.saves.borrow();
        let (Some(base), Some(dir)) = (run.base.as_deref(), run.dir()) else {
            return Err(ApiError::context("the game has no saves folder in this run"));
        };
        let (mut names, newer) = crate::profiles::read_names(&*self.disk, base);
        if newer {
            return Err(ApiError::context(format!(
                "{} is a newer Claysong's, kept as it is: the name cannot be changed here",
                crate::profiles::NAMES_FILE
            )));
        }
        let changed = match name {
            Some(n) => names.insert(id.to_owned(), n.to_owned()).as_deref() != Some(n),
            None => names.remove(id).is_some(),
        };
        // (a small file, on a call a mod makes when the player picks a seed: written at once, whole or not at all)
        let text = crate::profiles::names_text(&names);
        if changed
            && !(self.disk.make_dirs(&dir)
                && self.disk.write_atomic(&dir.join(crate::profiles::NAMES_FILE), text.as_bytes()))
        {
            return Err(ApiError::context("the profile's name could not be written to the saves folder"));
        }
        let now = run.profile.owners.get(id).cloned().flatten();
        Ok(run.profile.owners.contains_key(id) && now.as_deref() == name)
    }

    fn current(&self, cx: &mut CallCx<'_>) -> ApiResult<SaveProfile> {
        let run = self.saves.borrow();
        let p = &run.profile;
        Ok(SaveProfile {
            id: p.id().to_owned(),
            separate: p.folder.is_some(),
            vanilla_compatible: p.vanilla_compatible,
            name: p.owners.get(cx.mod_id.as_str()).cloned().flatten(),
        })
    }
    fn start(&self, _cx: &mut CallCx<'_>) -> ApiResult<SaveStart> {
        Ok(crate::save_start::start_here())
    }
    fn title_skip(&self, _cx: &mut CallCx<'_>) -> ApiResult<TitleSkip> {
        Ok(crate::title_skip::state())
    }
}

impl Services {
    /// `settings.get("<mod>:<id>")`: another mod's setting the mod's `reads` lists, read only; null while that mod
    /// does not run (or declares no such setting now).
    fn setting_of_other(&self, cx: &CallCx<'_>, m: &ModManifest, read: &str) -> ApiResult<Json> {
        if !m.reads.iter().any(|r| r == read) {
            return Err(ApiError::new(
                crate::error::ErrorClass::UnknownName,
                format!(
                    "settings.get(\"{read}\"): another mod's setting is read only when mod.toml's \"reads\" lists it"
                ),
            ));
        }
        if !self.perms.borrow().has(cx.mod_id.as_str(), "settings.read") {
            return Err(ApiError::permission("settings.read"));
        }
        let Some((other, key)) = read.split_once(':') else { return Json::parse("null") };
        let text = match self.manifest(other) {
            Some(om) => self.settings.borrow().other_value(&self.storage.borrow(), other, Some(&om), key),
            None => self.settings.borrow().other_value(&self.storage.borrow(), other, None, key),
        };
        Json::parse(text.as_deref().unwrap_or("null"))
    }
}

impl SettingsApi for Services {
    fn get(&self, cx: &mut CallCx<'_>, id: &str) -> ApiResult<Json> {
        let m = self.manifest_of(cx)?;
        if id.contains(':') {
            return self.setting_of_other(cx, &m, id);
        }
        let text = if cx.context == Context::Content {
            // (the content stage: before the game, no main thread; read only)
            self.settings.borrow().value(&self.storage.borrow(), cx.mod_id.as_str(), &m, id)?
        } else {
            let main = cx.main()?;
            self.settings.borrow().get(main, &self.storage.borrow(), cx.mod_id.as_str(), &m, id)?
        };
        Json::parse(&text)
    }

    fn set(&self, cx: &mut CallCx<'_>, id: &str, value: &Json) -> ApiResult<()> {
        let main = cx.main()?;
        let m = self.manifest_of(cx)?;
        let v = value.to_value()?;
        let mut storage = self.storage.borrow_mut();
        self.settings.borrow_mut().set(main, &mut storage, cx.mod_id.as_str(), &m, id, &v)
    }

    fn set_hints(&self, cx: &mut CallCx<'_>, id: &str, hints: &Json) -> ApiResult<()> {
        cx.main()?;
        let m = self.manifest_of(cx)?;
        let hints = match hints.to_value()? {
            J::Null => None,
            J::Array(a) => Some(
                a.iter()
                    .map(|h| match h.as_str() {
                        Some(t)
                            if t.len() <= crate::manifest::setting::HELP_MAX
                                && !t.bytes().any(|c| c < 0x20 || c == 0x7f) =>
                        {
                            Ok(t.to_owned())
                        }
                        _ => Err(ApiError::argument(format!(
                            "setHints(\"{id}\"): a hint is text of at most {} bytes, with no control character",
                            crate::manifest::setting::HELP_MAX
                        ))),
                    })
                    .collect::<ApiResult<Vec<String>>>()?,
            ),
            _ => return Err(ApiError::argument(format!("setHints(\"{id}\"): a list of texts, or null"))),
        };
        self.settings.borrow_mut().script_set_hints(cx.mod_id.as_str(), &m, id, hints.as_deref())
    }

    fn set_locked(&self, cx: &mut CallCx<'_>, id: &str, why: &Json) -> ApiResult<()> {
        cx.main()?;
        let m = self.manifest_of(cx)?;
        let why = match why.to_value()? {
            J::Null => None,
            J::String(w) => Some(w),
            _ => return Err(ApiError::argument(format!("setLocked(\"{id}\"): why is a text, or null"))),
        };
        self.settings.borrow_mut().script_set_locked(cx.mod_id.as_str(), &m, id, why.as_deref())
    }
}

impl PermissionsApi for Services {
    fn has(&self, cx: &mut CallCx<'_>, permission: &str) -> ApiResult<bool> {
        Ok(self.perms.borrow().has(cx.mod_id.as_str(), permission))
    }

    fn request(&self, cx: &mut CallCx<'_>, permission: &str, promise: Promise) -> ApiResult<()> {
        let main = cx.main()?;
        let m = self.manifest_of(cx)?;
        self.perms.borrow_mut().request(main, cx.mod_id.as_str(), &m, permission, promise)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    use game_sites::MainThread;

    use super::*;
    use crate::call::{CallHost, HeapCharge, HeapCounter, ModId};
    use crate::disk::{Disk, MemDisk};
    use crate::error::ErrorClass;
    use crate::manifest::{Reader, parse};
    use crate::profiles::{self, ProfileMod, Run};
    use crate::value::{CallbackId, Value};

    /// The content stage's half of save.flags: a mod's saved flags only in its own profile that is not
    /// vanilla-compatible; the player's saves (the default profile), or a profile it does not own, never.
    #[test]
    fn saved_flags_go_only_into_the_mods_own_profile() {
        use crate::profiles::Profile;
        let services = Services::for_tests(Arc::new(MemDisk::new()));
        assert!(!services.plays_in_flags_profile("mooki/chests"), "the player's own saves");
        let mut owners = BTreeMap::new();
        owners.insert("mooki/chests".to_owned(), None);
        let profile = Profile { folder: Some("mooki~chests".into()), owners, vanilla_compatible: false };
        services.set_saves(Run { base: Some("/u".into()), profile: profile.clone() });
        assert!(services.plays_in_flags_profile("mooki/chests"));
        assert!(!services.plays_in_flags_profile("other/mod"), "a profile it does not own");
        services.set_saves(Run { base: Some("/u".into()), profile: Profile { vanilla_compatible: true, ..profile } });
        assert!(!services.plays_in_flags_profile("mooki/chests"), "a vanilla-compatible profile");
    }

    struct Host(Arc<HeapCounter>);

    impl CallHost for Host {
        fn promise(&mut self) -> Promise {
            unreachable!("no call here makes a promise")
        }
        fn call_now(&mut self, _cb: CallbackId) -> ApiResult<Value> {
            Err(ApiError::host("none"))
        }
        fn keep(&mut self, _cb: CallbackId) {}
        fn release(&mut self, _cb: CallbackId) {}
        fn charge(&mut self, bytes: usize) -> Option<HeapCharge> {
            HeapCharge::take(&self.0, bytes)
        }
        fn fault(&mut self, _at: &str, _what: &str) {}
    }

    fn man(id: &str, saves: &str, perms: &str) -> Arc<ModManifest> {
        let t = format!(
            "{{\"id\":\"{id}\",\"name\":\"M\",\"version\":\"1.0.0\",\"api\":\"0.1\",\"runtime\":\"js\",\"entry\":\"m.js\",\
             \"saves\":\"{saves}\",\"permissions\":[{perms}]}}"
        );
        Arc::new(parse(t.as_bytes(), Reader::Player).unwrap())
    }

    /// Services over a disk with these mods, playing in the profile their manifests choose with the names on the disk.
    fn services(disk: &Arc<MemDisk>, mods: &[(&str, &str, &str)]) -> Services {
        let mut s = Services::for_tests(Arc::clone(disk) as Arc<dyn Disk>);
        let base = Path::new("/u");
        let mut pm = Vec::new();
        for (id, saves, perms) in mods {
            let m = man(id, saves, perms);
            pm.push(ProfileMod::of(&m));
            s.set_manifest(&ModId::new(*id), Some(m));
        }
        let (names, _) = profiles::read_names(&**disk, base);
        s.set_saves(Run { base: Some(base.into()), profile: profiles::choose(&pm, &names) });
        s
    }

    fn call<R>(s: &Services, id: &str, f: impl FnOnce(&Services, &mut CallCx<'_>) -> R) -> R {
        let main = MainThread::for_tests();
        let me = ModId::new(id);
        let mut host = Host(HeapCounter::new(1 << 20));
        let mut cx = CallCx::on_main(&main, &me, &mut host);
        f(s, &mut cx)
    }

    #[test]
    fn a_separate_mod_names_its_profile_for_the_next_start() {
        let disk = Arc::new(MemDisk::new());
        let mods = [("a/rando", "separate", ""), ("b/shared", "shared", "")];
        let s = services(&disk, &mods);
        let cur = call(&s, "a/rando", StorageSavesApi::current).unwrap();
        assert_eq!((cur.id.as_str(), cur.separate, cur.vanilla_compatible), ("a~rando", true, true));
        assert_eq!(cur.name, None);
        // (a seed's name: kept on the disk, not the profile of this run)
        assert_eq!(call(&s, "a/rando", |s, cx| s.profile(cx, "seed-12")), Ok(false));
        assert_eq!(call(&s, "a/rando", |s, cx| s.profile(cx, "")), Ok(true), "its base: the one playing now");
        assert_eq!(call(&s, "a/rando", |s, cx| s.profile(cx, "seed-12")), Ok(false));
        let names = profiles::read_names(&*disk, Path::new("/u")).0;
        assert_eq!(names, BTreeMap::from([("a/rando".to_owned(), "seed-12".to_owned())]));
        // (the next start plays in it)
        let s = services(&disk, &mods);
        let cur = call(&s, "a/rando", StorageSavesApi::current).unwrap();
        assert_eq!((cur.id.as_str(), cur.name.as_deref()), ("a~rando@seed-12", Some("seed-12")));
        assert_eq!(call(&s, "a/rando", |s, cx| s.profile(cx, "seed-12")), Ok(true));
        // (the shared mod sees the same profile, and has none of its own to name)
        let cur = call(&s, "b/shared", StorageSavesApi::current).unwrap();
        assert_eq!((cur.id.as_str(), cur.name), ("a~rando@seed-12", None));
        let e = call(&s, "b/shared", |s, cx| s.profile(cx, "x")).unwrap_err();
        assert_eq!(e.class, ErrorClass::Context);
        let e = call(&s, "a/rando", |s, cx| s.profile(cx, "../up")).unwrap_err();
        assert_eq!(e.class, ErrorClass::Argument);
    }

    #[test]
    fn the_players_own_saves_are_the_default_profile() {
        let disk = Arc::new(MemDisk::new());
        let s = services(&disk, &[("b/shared", "shared", "\"storage\"")]);
        let cur = call(&s, "b/shared", StorageSavesApi::current).unwrap();
        assert_eq!((cur.id.as_str(), cur.separate, cur.vanilla_compatible), ("default", false, true));
        assert!(disk.list(Path::new("/u/save")).is_none(), "nothing of a profile written beside the player's saves");
    }

    #[test]
    fn saved_flags_are_allowed_only_in_a_profile_that_is_not_vanilla_compatible() {
        let disk = Arc::new(MemDisk::new());
        let s = services(&disk, &[("f/flags", "shared", "\"save.flags\""), ("b/shared", "shared", "")]);
        let cur = call(&s, "f/flags", StorageSavesApi::current).unwrap();
        assert_eq!((cur.id.as_str(), cur.vanilla_compatible), ("f~flags", false));
        assert!(s.saved_flags_allowed("f/flags"));
        assert!(!s.saved_flags_allowed("b/shared"), "it does not hold save.flags");
        // (a game whose profile was not chosen, as a test's: the player's own saves, never a flag of a mod's)
        s.set_saves(Run::default());
        assert!(!s.saved_flags_allowed("f/flags"));
    }
}
